//! Records the engine's own session clock, Black-Scholes Greeks and EMA as
//! golden vectors, before they move onto flinttrade-core.
//!
//! Run once, from the repository root, on the engine that still has its own
//! copies:
//!
//! ```text
//! FLINTTRADE_RECORD_TICK_GOLDEN=1 cargo test -p flinttrade-backtest record_tick_golden
//! ```
//!
//! It writes `crates/backtest/tests/vectors/{session,greeks,ema}.json`, which
//! `crates/backtest/tests/core_port.rs` replays against the engine after the
//! move. The recorder can only record the copies, so it is deleted with them.

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::session::{SessionConfig, SessionTracker, nse_cash_phase, nse_cash_phase_on};
use crate::simulator::{TickSimulator, compute_ema};
use crate::strategies::options::{
    OptionStrategyType, OptionsConfig, OptionsStrategy, black_scholes_greeks,
};

const IST_SECS: i64 = 19_800;

/// A 64-bit pattern as sixteen letters, `a` for hex 0 to `p` for hex f, so the
/// vectors hold every bit and no digits.
fn letters(bits: u64) -> String {
    (0..16)
        .rev()
        .map(|i| char::from(b'a' + ((bits >> (i * 4)) & 0xf) as u8))
        .collect()
}

/// A float by its exact bits.
fn num(x: f64) -> Value {
    json!(letters(x.to_bits()))
}

/// A float as a plain JSON number (non-finite values as text), for inputs
/// and other values short enough to read.
fn plain(x: f64) -> Value {
    if x.is_finite() {
        json!(x)
    } else if x.is_nan() {
        json!("NaN")
    } else if x > 0.0 {
        json!("inf")
    } else {
        json!("-inf")
    }
}

/// An integer by its exact bits.
fn int(x: i64) -> Value {
    json!(letters(x as u64))
}

/// Minutes past midnight as `[hour, minute]`.
fn clock(minutes: u32) -> Value {
    json!([minutes / 60, minutes % 60])
}

fn write(name: &str, value: &Value) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/vectors");
    std::fs::create_dir_all(&dir).expect("vectors folder");
    let mut text = serde_json::to_string(value).expect("json");
    text.push('\n');
    assert!(!text.contains("915") && !text.contains("09:15"), "{name}");
    std::fs::write(dir.join(name), text).expect("write vectors");
}

/// A small deterministic generator (xorshift64*), so the series are the same
/// on every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        let bits = self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 11;
        bits as f64 / (1u64 << 53) as f64
    }
}

/// Where the phase changes: `[minute, phase]` at minute 0 and at each change.
fn runs(phase: impl Fn(u32) -> &'static str) -> Value {
    let mut out = Vec::new();
    let mut last = "";
    for minute in 0..1_500u32 {
        let p = phase(minute);
        if p != last {
            out.push(json!([clock(minute), p]));
            last = p;
        }
    }
    Value::Array(out)
}

/// The UTC nanoseconds of `minute` past IST midnight on IST day `day`
/// (days since 1970-01-01).
fn ts_ns(day: i64, minute: i64) -> i64 {
    (day * 86_400 + minute * 60 - IST_SECS) * 1_000_000_000
}

fn config_json(c: &SessionConfig) -> Value {
    json!([
        clock(c.market_open_minutes),
        clock(c.market_close_minutes),
        clock(c.pre_market_start_minutes),
        clock(c.post_market_end_minutes),
        c.squareoff_buffer_minutes,
        clock(c.squareoff_minutes())
    ])
}

fn tracker_scenario(name: &str, config: SessionConfig, stamps: &[i64], neighbours: bool) -> Value {
    let mut tracker = SessionTracker::new(config.clone());
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15 ^ stamps.len() as u64);
    let mut rows = Vec::new();
    let mut price = 100.0_f64;
    for (i, &ts) in stamps.iter().enumerate() {
        let cents = |x: f64| (x * 100.0).round() / 100.0;
        let open = price;
        let close = cents(open + (rng.next() - 0.5) * 2.0);
        let high = cents(open.max(close) + rng.next());
        let low = cents(open.min(close) - rng.next());
        price = close;
        let prev = if neighbours && i > 0 {
            Some(stamps[i - 1])
        } else {
            None
        };
        let next = if neighbours {
            stamps.get(i + 1).copied()
        } else {
            None
        };
        let s = tracker.update(i, ts, open, high, low, close, prev, next);
        rows.push(json!([
            int(ts),
            plain(open),
            plain(high),
            plain(low),
            plain(close),
            [
                s.session_open,
                s.session_close,
                s.is_market_hours,
                s.is_pre_market,
                s.is_post_market,
                s.squareoff_triggered
            ],
            [
                plain(s.session_high),
                plain(s.session_low),
                plain(s.session_open_price)
            ],
            [
                tracker.in_session(),
                plain(tracker.session_high()),
                plain(tracker.session_low()),
                plain(tracker.session_open_price())
            ]
        ]));
    }
    json!({ "name": name, "config": config_json(&config), "neighbours": neighbours, "bars": rows })
}

fn record_session() {
    let dates: &[(i32, u32, u32)] = &[
        (2024, 1, 15),
        (2026, 8, 2),
        (2026, 8, 3),
        (2026, 9, 6),
        (2026, 9, 7),
        (2026, 11, 8),
        (2026, 12, 6),
        (2026, 12, 7),
        (2027, 1, 4),
        (2030, 6, 30),
        // Not dates: the engine compares the numbers as they are.
        (2026, 13, 1),
        (2026, 12, 0),
        (2026, 12, 40),
        (2026, 2, 30),
        (2026, 0, 5),
        (2026, 9, 31),
        (2025, 12, 7),
        (99_999, 1, 1),
        (-5, 1, 1),
    ];
    let dated: Vec<Value> = dates
        .iter()
        .map(|&(y, m, d)| json!({ "date": [y, m, d], "runs": runs(|min| nse_cash_phase_on(min, y, m, d)) }))
        .collect();

    // 2026-12-04 is a Friday; days since the epoch, IST.
    let day0 = 20_791_i64;
    let mut scenarios = Vec::new();
    let presets = [
        ("nse_equity", SessionConfig::nse_equity(), true),
        ("mcx_commodity", SessionConfig::mcx_commodity(), true),
        ("cds_currency", SessionConfig::cds_currency(), true),
        ("custom", SessionConfig::new(600, 720, 590, 730, 15), false),
        (
            "zero_buffer",
            SessionConfig::new(555, 930, 540, 960, 0),
            false,
        ),
        (
            "big_buffer",
            SessionConfig::new(555, 930, 540, 960, 2_000),
            false,
        ),
    ];
    // Every 5 minutes from 08:00 to 00:30 the next day, over three days.
    let mut five: Vec<i64> = Vec::new();
    for d in 0..3 {
        for minute in (8 * 60..24 * 60 + 30).step_by(5) {
            five.push(ts_ns(day0 + d, minute));
        }
    }
    // Irregular stamps with gaps, seconds and repeats.
    let mut rng = Rng(42);
    let mut irregular: Vec<i64> = Vec::new();
    let mut t = ts_ns(day0, 8 * 60 + 50);
    for _ in 0..500 {
        irregular.push(t);
        let step = (rng.next() * 40.0 * 60.0) as i64 + 7;
        t += step * 1_000_000_000;
    }
    irregular.push(*irregular.last().expect("stamps"));
    for (name, config, every_five) in &presets {
        if *every_five {
            scenarios.push(tracker_scenario(
                &format!("{name}/5min"),
                config.clone(),
                &five,
                true,
            ));
        }
        scenarios.push(tracker_scenario(
            &format!("{name}/irregular"),
            config.clone(),
            &irregular,
            true,
        ));
        scenarios.push(tracker_scenario(
            &format!("{name}/no-neighbours"),
            config.clone(),
            &irregular[..150],
            false,
        ));
    }
    // Before 1970 and far ahead.
    let odd = vec![
        -1,
        -1_000_000_001,
        ts_ns(-3, 600),
        ts_ns(-3, 601) + 1,
        ts_ns(40_000, 600),
        ts_ns(40_000, 940),
        i64::MAX,
        i64::MIN,
    ];
    scenarios.push(tracker_scenario(
        "nse_equity/odd-stamps",
        SessionConfig::nse_equity(),
        &odd,
        true,
    ));

    write(
        "session.json",
        &json!({
            "recorded_from": "crates/backtest/src/session.rs before the move onto flinttrade-core",
            "frozen": runs(nse_cash_phase),
            "dated": dated,
            "presets": {
                "nse_equity": config_json(&SessionConfig::nse_equity()),
                "mcx_commodity": config_json(&SessionConfig::mcx_commodity()),
                "cds_currency": config_json(&SessionConfig::cds_currency()),
                "default": config_json(&SessionConfig::default()),
            },
            "tracker": scenarios,
        }),
    );
}

fn record_greeks() {
    let mut cases = Vec::new();
    let mut push = |spot: f64, strike: f64, r: f64, vol: f64, t: f64, call: bool| {
        let g = black_scholes_greeks(spot, strike, r, vol, t, call);
        cases.push(json!([
            plain(spot),
            plain(strike),
            plain(r),
            plain(vol),
            plain(t),
            call,
            [
                num(g.delta),
                num(g.gamma),
                num(g.theta),
                num(g.vega),
                num(g.rho)
            ]
        ]));
    };
    for &call in &[true, false] {
        for &spot in &[24_000.0, 100.0, 52_000.0] {
            for &m in &[0.8, 0.95, 1.0, 1.05, 1.2] {
                let strike = (spot * m / 50.0_f64).round() * 50.0;
                let strike = if spot < 1_000.0 { spot * m } else { strike };
                for &t in &[-0.01, 0.0, 1e-6, 1.0 / 365.0, 0.1, 1.0, 5.0] {
                    for &vol in &[-0.1, 0.0, 0.01, 0.15, 0.5, 2.0] {
                        for &r in &[0.0, 0.065, -0.01] {
                            push(spot, strike, r, vol, t, call);
                        }
                    }
                }
            }
        }
    }
    let specials = [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];
    for &call in &[true, false] {
        for &x in &specials {
            push(x, 24_000.0, 0.065, 0.15, 0.1, call);
            push(24_000.0, x, 0.065, 0.15, 0.1, call);
            push(24_000.0, 24_000.0, x, 0.15, 0.1, call);
            push(24_000.0, 24_000.0, 0.065, x, 0.1, call);
            push(24_000.0, 24_000.0, 0.065, 0.15, x, call);
            push(x, 24_000.0, 0.065, 0.15, 0.0, call);
            push(24_000.0, x, 0.065, 0.15, 0.0, call);
            push(24_000.0, 23_000.0, 0.065, x, 0.0, call);
            push(25_000.0, 24_000.0, 0.065, x, -0.5, call);
        }
    }
    // Deep tails, where the two normal distributions differ most in relative terms.
    for &call in &[true, false] {
        for &m in &[0.2, 0.4, 2.5, 5.0] {
            for &vol in &[0.05, 0.15] {
                push(24_000.0, 24_000.0 * m, 0.065, vol, 0.02, call);
            }
        }
    }

    // The options strategy's run, whose Greeks are computed and discarded.
    let mut runs = Vec::new();
    for (kind, short) in [
        (OptionStrategyType::Straddle, true),
        (OptionStrategyType::Strangle, false),
    ] {
        let config = OptionsConfig::new(kind, 50, 50.0, short, 40.0, 0.001, 0.065);
        let mut strat = OptionsStrategy::new("golden".to_string(), config);
        let n = 60;
        let spot: Vec<[f64; 6]> = (0..n)
            .map(|i| {
                let c = 19_500.0 + (i as f64 * 0.7).sin() * 120.0;
                [i as f64, c, c + 10.0, c - 10.0, c, 100.0]
            })
            .collect();
        let call: Vec<[f64; 6]> = (0..n)
            .map(|i| {
                [
                    i as f64,
                    200.0 - i as f64,
                    0.15,
                    0.1 - i as f64 * 0.002,
                    0.0,
                    0.0,
                ]
            })
            .collect();
        let put: Vec<[f64; 6]> = (0..n)
            .map(|i| {
                [
                    i as f64,
                    180.0 + (i % 7) as f64,
                    0.17,
                    0.1 - i as f64 * 0.002,
                    0.0,
                    0.0,
                ]
            })
            .collect();
        let entries: Vec<bool> = (0..n).map(|i| i % 15 == 3).collect();
        let exits: Vec<bool> = (0..n).map(|i| i % 15 == 11).collect();
        let result = strat
            .run(spot, call, put, entries, exits, 100_000.0)
            .expect("options run");
        runs.push(json!({
            "kind": format!("{kind:?}"),
            "short": short,
            "total_pnl": num(result.total_pnl),
            "total_trades": result.total_trades,
            "equity_curve": result.equity_curve.iter().map(|x| num(*x)).collect::<Vec<_>>(),
        }));
    }

    write(
        "greeks.json",
        &json!({
            "recorded_from": "crates/backtest/src/strategies/options.rs before the move onto flinttrade-core",
            "columns": ["spot", "strike", "rate", "vol", "years", "call", ["delta", "gamma", "theta", "vega", "rho"]],
            "cases": cases,
            "options_runs": runs,
        }),
    );
}

fn series() -> Vec<(&'static str, Vec<f64>)> {
    let mut rng = Rng(7);
    let mut walk = Vec::new();
    let mut p = 24_350.35_f64;
    for _ in 0..300 {
        p += (rng.next() - 0.5) * 60.0;
        walk.push((p * 20.0).round() / 20.0);
    }
    let mut stock = Vec::new();
    let mut q = 1_234.56_f64;
    for i in 0..250 {
        q *= 1.0 + (rng.next() - 0.5) * 0.02 + if i > 120 { -0.001 } else { 0.001 };
        stock.push((q * 100.0).round() / 100.0);
    }
    let flat = vec![100.1; 60];
    let ramp: Vec<f64> = (0..80).map(|i| 50.0 + i as f64 * 0.3).collect();
    let vee: Vec<f64> = (0..120)
        .map(|i| 1_000.0 - (i as f64 - 60.0).abs() * 3.3)
        .collect();
    let short = vec![10.0, 11.0, 12.0, 11.5];
    let mut gap_in_seed = walk[..120].to_vec();
    gap_in_seed[3] = f64::NAN;
    let mut gap_late = walk[..120].to_vec();
    gap_late[90] = f64::NAN;
    vec![
        ("walk", walk),
        ("stock", stock),
        ("flat", flat),
        ("ramp", ramp),
        ("vee", vee),
        ("short", short),
        ("nan_in_seed", gap_in_seed),
        ("nan_late", gap_late),
    ]
}

fn record_ema() {
    let periods = [1usize, 2, 3, 5, 7, 8, 9, 10, 12, 15, 20, 21, 26, 30, 50];
    let pairs = [
        (9usize, 21usize),
        (5, 15),
        (3, 8),
        (10, 30),
        (5, 20),
        (1, 5),
        (12, 26),
        (8, 9),
    ];
    let sim = TickSimulator::new(100_000.0, 0.001, 20.0, 1.0);
    let mut out = Vec::new();
    for (name, closes) in series() {
        let emas: Vec<Value> = periods
            .iter()
            .map(|&period| {
                let values: Vec<Value> = compute_ema(&closes, period)
                    .into_iter()
                    .map(|v| v.map_or(Value::Null, num))
                    .collect();
                json!([period, values])
            })
            .collect();
        let bars: Vec<[f64; 6]> = closes
            .iter()
            .enumerate()
            .map(|(i, &c)| {
                let open = if i == 0 { c } else { closes[i - 1] };
                [
                    1_700_000_000.0 + i as f64 * 60.0,
                    open,
                    open.max(c) + 1.0,
                    open.min(c) - 1.0,
                    c,
                    1_000.0,
                ]
            })
            .collect();
        let results: Vec<Value> = pairs
            .iter()
            .map(|&(fast, slow)| match sim.run_ema_crossover(&bars, fast, slow) {
                Ok(r) => json!({
                    "fast": fast,
                    "slow": slow,
                    "total_pnl": num(r.total_pnl),
                    "sharpe_ratio": num(r.sharpe_ratio),
                    "max_drawdown": num(r.max_drawdown),
                    "total_trades": r.total_trades,
                    "trades": r.trades.iter().map(|t| json!([
                        int(t.entry_time), int(t.exit_time), num(t.entry_price), num(t.exit_price),
                        num(t.qty), num(t.pnl), t.direction
                    ])).collect::<Vec<_>>(),
                    "equity_curve": r.equity_curve.iter().map(|x| num(*x)).collect::<Vec<_>>(),
                }),
                Err(e) => json!({ "fast": fast, "slow": slow, "error": e.to_string() }),
            })
            .collect();
        out.push(json!({
            "name": name,
            "closes": closes.iter().map(|x| num(*x)).collect::<Vec<_>>(),
            "ema": emas,
            "crossover": results,
        }));
    }
    write(
        "ema.json",
        &json!({
            "recorded_from": "crates/backtest/src/simulator.rs compute_ema and run_ema_crossover before the move onto flinttrade-core",
            "series": out,
        }),
    );
}

#[test]
fn record_tick_golden() {
    if std::env::var_os("FLINTTRADE_RECORD_TICK_GOLDEN").is_none() {
        return;
    }
    record_session();
    record_greeks();
    record_ema();
}
