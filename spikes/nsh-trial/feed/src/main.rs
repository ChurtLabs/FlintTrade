//! The NSH trial's market tape.
//!
//! A seeded random walk drives a NIFTY-like future, with the desk's own
//! numbers (24,000 start, 14% a year, 50-point strikes, 20 each side, the
//! same IV smile), and the core's Black-76 prices the chain on every step.
//! Every price leaves this process as an exact decimal string on the 0.05
//! step: it is snapped as a whole number of ticks, never sent as a float.
//! IV and delta are ratios, not money, and go as numbers.
//!
//! `nsh-trial-feed --port 7311 --script bench` listens on
//! `ws://127.0.0.1:7311`. A client that asks for `/chain` gets option-chain
//! snapshots; `/positions` gets the phone screen's positions with P&L. The
//! `bench` script is the measurement run that every screen gets:
//!
//! | phase  | seconds | updates a second | what it stands for                  |
//! |--------|---------|------------------|-------------------------------------|
//! | warm   | 5       | 4                | start-up, not measured              |
//! | steady | 20      | 4                | a broker chain feed on a normal day |
//! | burst  | 20      | 50               | expiry-day open, every strike moving |
//! | tail   | 5       | 4                | calm again                          |
//!
//! Each message carries its phase, so the screens record frames per phase.
//! After the last phase the server sends `{"done":true}` and closes.
//!
//! Nothing here talks to a broker or places an order.

use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use flinttrade_core::Decimal;
use flinttrade_core::codes::OptionKind;
use flinttrade_core::options::RiskFreeRate;
use flinttrade_core::options::black76::Black76;
use serde_json::{Value, json};
use tungstenite::handshake::server::{Request, Response};
use tungstenite::{Message, accept_hdr};

const START_PRICE: f64 = 24_000.0;
const WALK_VOL: f64 = 0.14;
const SESSION_SECONDS: f64 = 22_500.0;
const SECONDS_PER_YEAR: f64 = 252.0 * SESSION_SECONDS;
const STRIKE_STEP: f64 = 50.0;
const STRIKES_EACH_SIDE: i64 = 20;
const LOT: i64 = 75;
/// Ticks in one rupee: prices move in steps of 0.05.
const TICKS_PER_RUPEE: f64 = 20.0;
/// Three trading days to expiry at the start, as the desk's weekly chain.
const START_YEARS: f64 = 3.0 / 252.0;
const RATE: f64 = 0.065;

/// One phase of a script: a name, how long, how many updates a second.
#[derive(Clone, Copy, Debug)]
struct Phase {
    name: &'static str,
    seconds: u64,
    per_second: u64,
}

const BENCH: [Phase; 4] = [
    Phase { name: "warm", seconds: 5, per_second: 4 },
    Phase { name: "steady", seconds: 20, per_second: 4 },
    Phase { name: "burst", seconds: 20, per_second: 50 },
    Phase { name: "tail", seconds: 5, per_second: 4 },
];

/// A short script for checking a screen by eye: steady for ten minutes.
const WATCH: [Phase; 1] = [Phase { name: "steady", seconds: 600, per_second: 4 }];

/// A small, seeded generator (SplitMix64), as the desk's feed uses, so every
/// run of the trial draws the same market.
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn uniform(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn normal(&mut self) -> f64 {
        let u1 = self.uniform().max(1e-12);
        let u2 = self.uniform();
        (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
    }
}

/// A price as an exact decimal on the 0.05 step: the float from the model
/// becomes a whole number of ticks first, and only that integer becomes the
/// decimal, so no float digits leak into the number.
fn price(value: f64) -> Decimal {
    let ticks = (value * TICKS_PER_RUPEE).round().max(1.0) as i64;
    Decimal::new(ticks * 5, 2)
}

fn smile(forward: f64, strike: f64) -> f64 {
    let m = (strike / forward).ln();
    0.13 + 1.8 * m * m - 0.15 * m
}

/// The made-up market: the future, the time left and open interest.
struct Market {
    rng: Rng,
    future: f64,
    years: f64,
    rate: RiskFreeRate,
    /// Open interest in lots, calls then puts, by strike offset.
    oi: Vec<(i64, i64)>,
}

impl Market {
    fn new(seed: u64) -> Self {
        let mut rng = Rng(seed);
        let oi = (-STRIKES_EACH_SIDE..=STRIKES_EACH_SIDE)
            .map(|offset| {
                let base = 160_000.0 / (1.0 + 0.04 * (offset * offset) as f64);
                let call = base * (1.0 + 0.25 * rng.uniform()) * if offset > 0 { 1.3 } else { 0.8 };
                let put = base * (1.0 + 0.25 * rng.uniform()) * if offset < 0 { 1.3 } else { 0.8 };
                (call as i64, put as i64)
            })
            .collect();
        let rate = RiskFreeRate::new(
            RATE,
            time::Date::from_calendar_date(2026, time::Month::January, 1)
                .unwrap_or(time::Date::MIN),
        )
        .unwrap_or_else(|_| unreachable_rate());
        Self { rng, future: START_PRICE, years: START_YEARS, rate, oi }
    }

    /// One market second.
    fn step(&mut self) {
        let sigma = WALK_VOL / SECONDS_PER_YEAR.sqrt();
        self.future *= (sigma * self.rng.normal()).exp();
        self.years = (self.years - 1.0 / SECONDS_PER_YEAR).max(1e-6);
        for (call, put) in &mut self.oi {
            let move_by = |rng: &mut Rng| ((rng.uniform() - 0.48) * 40.0) as i64;
            *call = (*call + move_by(&mut self.rng)).max(0);
            *put = (*put + move_by(&mut self.rng)).max(0);
        }
    }

    fn atm(&self) -> f64 {
        (self.future / STRIKE_STEP).round() * STRIKE_STEP
    }

    fn side(&self, kind: OptionKind, strike: f64, oi_lots: i64) -> Value {
        let iv = smile(self.future, strike);
        let (ltp, delta) = match Black76::new(kind, self.future, strike, self.years, self.rate) {
            Ok(option) => (
                option.price(iv).unwrap_or_else(|_| option.intrinsic()),
                option.greeks(iv).map_or(0.0, |g| g.delta),
            ),
            Err(_) => (0.0, 0.0),
        };
        json!({
            "ltp": price(ltp).to_string(),
            "iv": (iv * 10_000.0).round() / 10_000.0,
            "d": (delta * 10_000.0).round() / 10_000.0,
            "oi": oi_lots * LOT,
        })
    }

    fn chain(&self) -> Value {
        let atm = self.atm();
        let rows: Vec<Value> = (-STRIKES_EACH_SIDE..=STRIKES_EACH_SIDE)
            .zip(&self.oi)
            .map(|(offset, (call_oi, put_oi))| {
                let strike = atm + offset as f64 * STRIKE_STEP;
                json!({
                    "k": Decimal::from(strike as i64).to_string(),
                    "c": self.side(OptionKind::Call, strike, *call_oi),
                    "p": self.side(OptionKind::Put, strike, *put_oi),
                })
            })
            .collect();
        json!({
            "future": price(self.future).to_string(),
            "atm": Decimal::from(atm as i64).to_string(),
            "rows": rows,
        })
    }

    /// The phone screen's positions: four short-dated option positions and
    /// the future, with P&L worked out in exact decimals here.
    fn positions(&self) -> Value {
        let atm = self.atm();
        // (label, kind or none for the future, strike offset, quantity, average price)
        let book: [(&str, Option<OptionKind>, f64, i64, &str); 5] = [
            ("CE", Some(OptionKind::Call), 0.0, -150, "128.40"),
            ("PE", Some(OptionKind::Put), 0.0, -150, "131.15"),
            ("CE", Some(OptionKind::Call), 300.0, 150, "22.05"),
            ("PE", Some(OptionKind::Put), -300.0, 150, "24.90"),
            ("FUT", None, 0.0, 75, "23988.00"),
        ];
        let mut total = Decimal::ZERO;
        let rows: Vec<Value> = book
            .iter()
            .map(|(label, kind, offset, qty, avg)| {
                let strike = atm + offset;
                let ltp = match kind {
                    Some(kind) => {
                        let iv = smile(self.future, strike);
                        Black76::new(*kind, self.future, strike, self.years, self.rate)
                            .ok()
                            .and_then(|o| o.price(iv).ok())
                            .map_or(Decimal::ZERO, price)
                    }
                    None => price(self.future),
                };
                let avg: Decimal = avg.parse().unwrap_or(Decimal::ZERO);
                let pnl = (ltp - avg) * Decimal::from(*qty);
                total += pnl;
                let symbol = if kind.is_some() {
                    format!("NIFTY {} {label}", strike as i64)
                } else {
                    "NIFTY FUT".to_owned()
                };
                json!({
                    "symbol": symbol,
                    "qty": qty,
                    "avg": avg.to_string(),
                    "ltp": ltp.to_string(),
                    "pnl": pnl.round_dp(2).to_string(),
                })
            })
            .collect();
        json!({ "positions": rows, "total": total.round_dp(2).to_string() })
    }
}

#[allow(clippy::panic)]
fn unreachable_rate() -> RiskFreeRate {
    panic!("6.5% is a valid rate")
}

fn now_micros() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_micros())
}

/// Plays `script` to one client: every update is one market second.
fn play(mut socket: tungstenite::WebSocket<TcpStream>, path: &str, script: &[Phase], seed: u64) {
    let mut market = Market::new(seed);
    let positions = path.starts_with("/positions");
    let start = Instant::now();
    let mut seq: u64 = 0;
    let mut due = start;
    for phase in script {
        let gap = Duration::from_micros(1_000_000 / phase.per_second.max(1));
        let ends = due + Duration::from_secs(phase.seconds);
        while due < ends {
            let now = Instant::now();
            if due > now {
                thread::sleep(due - now);
            }
            market.step();
            let mut body = if positions { market.positions() } else { market.chain() };
            if let Value::Object(map) = &mut body {
                map.insert("seq".into(), json!(seq));
                map.insert("phase".into(), json!(phase.name));
                map.insert("sent_us".into(), json!(now_micros().to_string()));
            }
            if socket.send(Message::text(body.to_string())).is_err() {
                return;
            }
            seq += 1;
            due += gap;
        }
    }
    let _ = socket.send(Message::text(r#"{"done":true}"#));
    let _ = socket.close(None);
    // Let the close finish; the client may already be gone.
    let _ = socket.flush();
    eprintln!("{path}: {seq} updates in {:.1} s", start.elapsed().as_secs_f64());
}

fn main() {
    let mut port = 7311_u16;
    let mut script: &[Phase] = &BENCH;
    let mut seed = 20_261_218_u64;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--port" => port = args.next().and_then(|v| v.parse().ok()).unwrap_or(port),
            "--seed" => seed = args.next().and_then(|v| v.parse().ok()).unwrap_or(seed),
            "--script" => {
                script = match args.next().as_deref() {
                    Some("watch") => &WATCH,
                    _ => &BENCH,
                }
            }
            "--dump" => {
                // One chain snapshot and one positions message, for fixtures.
                let mut market = Market::new(seed);
                market.step();
                println!("{}", market.chain());
                println!("{}", market.positions());
                return;
            }
            other => eprintln!("ignored argument {other}"),
        }
    }
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!("cannot listen on 127.0.0.1:{port}: {e}");
            std::process::exit(2);
        }
    };
    eprintln!("listening on ws://127.0.0.1:{port} (/chain, /positions)");
    for stream in listener.incoming() {
        let stream = match stream {
            Ok(s) => s,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => {
                eprintln!("accept: {e}");
                continue;
            }
        };
        let _ = stream.set_nodelay(true);
        thread::spawn(move || {
            let mut path = String::from("/chain");
            let callback = |req: &Request, resp: Response| {
                path = req.uri().path().to_owned();
                Ok(resp)
            };
            match accept_hdr(stream, callback) {
                Ok(socket) => play(socket, &path, script, seed),
                Err(e) => eprintln!("handshake: {e}"),
            }
        });
    }
}
