//! A saved strategy at work on the Practice account, through the running
//! host: the engine is the real one, and a local server stands in for
//! Upstox's candles.

mod support;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::codes::OrderType;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::listing::ContractTerms;
use flinttrade_core::practice::PracticeConfig;
use flinttrade_engine::contracts::ContractListings;
use flinttrade_engine::live::{DecisionModel, Proposal, Verdict};
use flinttrade_engine::market::Exchange;
use flinttrade_engine::{Engine, InProcess, Market, Request, Services, TickFeed};
use flinttrade_feed::listed::Listed;
use flinttrade_host::history::History;
use flinttrade_host::listed::ListedBook;
use flinttrade_host::prices::hub::Clock;
use flinttrade_host::strategy_runs::StrategyRuns;
use flinttrade_host::{Host, bind_loopback};
use flinttrade_store::strategies::StrategiesDb;
use flinttrade_strategy::code;
use flinttrade_view::engine::StrategyRun;
use serde_json::{Value, json};
use support::send;
use support::session::{session, signed_in_workspace};
use time::macros::{date, time};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::watch;

/// Buys when a five-minute candle closes above its opening, and sells when
/// one closes below.
const RULES: &str = r#"strategy("Up", candle="5m", holding="overnight")
units = setting(1, min=1, max=100)

def on_candle():
    if close > open:
        buy(units=units)
    if close < open:
        close_position()
"#;

/// The same entry, with a stop five rupees below it.
const STOPPED: &str = r#"strategy("Stopped", candle="5m", holding="overnight")

def on_candle():
    if close > open and position == 0:
        buy(units=1, stop=5)
"#;

/// Buys on every rising candle until it has lost five rupees in a day.
const LIMITED: &str = r#"strategy("Limited", candle="5m", holding="overnight")
exits(day_loss=5)

def on_candle():
    if close > open and position == 0:
        buy(units=1)
"#;

/// Buys when its candle and the index's closed at the same price, which the
/// stand-in gives when it has both.
const WITH_INDEX: &str = r#"strategy("Index", candle="5m", holding="overnight")

index = other("NSE_INDEX:Nifty 50", "5m", close)

def on_candle():
    if index == close and position == 0:
        buy(units=1)
"#;

/// Buys the call nearest the index's price, with a stop five rupees below
/// its own price, and a put that is not listed.
const CHOOSES: &str = r#"strategy("Calls", candle="5m", holding="overnight")

def on_candle():
    if close > open and position == 0:
        buy(lots=1, option=call(0, "month"), stop=5, id="call")
        buy(lots=1, option=put(0, "month"), id="put")
"#;

const INDEX: (&str, &str) = ("NSE_INDEX", "NIFTY");
const SHARE: (&str, &str) = ("NSE", "ITC");
/// Seventy-five units a lot.
const OPTION: (&str, &str) = ("NFO", "NIFTY29DEC2626000CE");

/// The time, moved by hand.
#[derive(Clone)]
struct Now(Arc<Mutex<IstDateTime>>);

impl Now {
    fn get(&self) -> IstDateTime {
        *self.0.lock().expect("clock")
    }

    fn set(&self, minute: u8, second: u8) {
        *self.0.lock().expect("clock") = at(minute, second);
    }
}

/// Friday 18 December 2026, `minute` past nine.
fn at(minute: u8, second: u8) -> IstDateTime {
    IstDateTime::new(
        date!(2026 - 12 - 18),
        time!(9:00) + time::Duration::seconds(i64::from(minute) * 60 + i64::from(second)),
    )
}

impl Clock for Now {
    fn now(&self) -> IstDateTime {
        self.get()
    }
}

impl flinttrade_engine::Clock for Now {
    fn now(&self) -> IstDateTime {
        self.get()
    }

    fn monotonic(&self) -> Decimal {
        Decimal::from(self.get().unix_millis() / 1_000)
    }
}

struct Open;

impl Market for Open {
    fn session_open(&self, _exchange: &str, _symbol: &str, _at: IstDateTime) -> bool {
        true
    }

    fn trading_day(&self, _exchange: &str, _on: time::Date) -> Option<bool> {
        Some(true)
    }
}

struct Listing;

impl ContractListings for Listing {
    fn terms(&self, exchange: &str, symbol: &str, _: IstDateTime) -> Option<ContractTerms> {
        ((exchange, symbol) == OPTION).then_some(ContractTerms {
            lot_size: 75,
            freeze: None,
        })
    }

    fn key(&self, exchange: &str, symbol: &str, _: IstDateTime) -> Option<String> {
        let known = [(SHARE, "NSE_EQ|INE154A01025"), (OPTION, "NSE_FO|40001")];
        let mut known = known.into_iter();
        let found = known.find(|(contract, _)| *contract == (exchange, symbol));
        found.map(|(_, key)| key.to_owned())
    }

    /// Not the 0.05 most options move in.
    fn price_step(&self, exchange: &str, symbol: &str, _: IstDateTime) -> Option<Decimal> {
        ((exchange, symbol) == OPTION).then(|| Decimal::new(10, 2))
    }
}

/// Whether the broker's prices can be had.
struct Feed(Arc<Mutex<bool>>);

impl TickFeed for Feed {
    fn subscribe(&self, _: &str, _: &str, instrument: Option<&str>) -> bool {
        assert!(
            matches!(instrument, Some("NSE:INE154A01025" | "NFO:40001")),
            "{instrument:?}"
        );
        *self.0.lock().expect("feed")
    }
}

/// Admits everything until it is told to deny, and keeps what it was asked.
struct Model {
    asked: Arc<Mutex<Vec<Proposal>>>,
    deny: Arc<AtomicBool>,
    down: Arc<AtomicBool>,
}

impl DecisionModel for Model {
    fn admit(&self, proposal: &Proposal) -> Verdict {
        self.asked.lock().expect("model").push(proposal.clone());
        Verdict {
            allow: !self.deny.load(Ordering::Relaxed),
            reason: "Not today.".to_owned(),
            applied_quantity: proposal.quantity,
            max_quantity: None,
        }
    }

    fn is_down(&self) -> bool {
        self.down.load(Ordering::Relaxed)
    }
}

/// Today's minutes as Upstox gives them, the newest first; earlier days
/// have none.
type Rows = Arc<Mutex<Vec<Value>>>;

/// An index's candles are not there while `behind` says so.
async fn upstox(rows: Rows, behind: Arc<AtomicBool>) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut ask = [0; 4096];
            let count = stream.read(&mut ask).await.unwrap_or(0);
            let ask = String::from_utf8_lossy(&ask[..count]).into_owned();
            let candles = if ask.contains("intraday") {
                let mut rows = rows.lock().expect("rows").clone();
                if ask.contains("NSE_INDEX") && behind.load(Ordering::SeqCst) {
                    rows.drain(..5);
                }
                rows
            } else {
                Vec::new()
            };
            let body = json!({"status": "success", "data": {"candles": candles}}).to_string();
            let answer = format!(
                "HTTP/1.1 200 X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(answer.as_bytes()).await;
        }
    });
    addr
}

/// The day's file, with a share and an option.
fn listed() -> ListedBook {
    let file = json!([{
        "segment": "NSE_INDEX", "instrument_type": "INDEX", "name": "Nifty 50",
        "trading_symbol": "NIFTY", "instrument_key": "NSE_INDEX|Nifty 50",
    }, {
        "segment": "NSE_EQ", "isin": "INE154A01025", "name": "ITC LTD", "trading_symbol": "ITC",
        "instrument_key": "NSE_EQ|INE154A01025",
    }, {
        "segment": "NSE_FO", "instrument_type": "CE", "instrument_key": "NSE_FO|40001",
        "underlying_symbol": "NIFTY", "underlying_key": "NSE_INDEX|Nifty 50",
        "expiry": 1_798_568_999_000_i64, "strike_price": 26000.0, "lot_size": 75, "tick_size": 5.0,
    }]);
    let file = Listed::from_upstox(file.to_string().as_bytes()).expect("file");
    let book = ListedBook::default();
    book.load(Exchange::Nse, at(0, 0).date(), file);
    book
}

struct Rig {
    addr: SocketAddr,
    engine: Arc<Engine>,
    now: Now,
    rows: Rows,
    behind: Arc<AtomicBool>,
    feed: Arc<Mutex<bool>>,
    asked: Arc<Mutex<Vec<Proposal>>>,
    deny: Arc<AtomicBool>,
    down: Arc<AtomicBool>,
    strategy: i64,
    trades: (&'static str, &'static str),
    _shutdown: watch::Sender<bool>,
}

/// The host at 09:21, after one candle that closed up.
async fn host(workspace: &Path, rules: &str) -> Rig {
    host_for(workspace, rules, SHARE).await
}

async fn host_for(workspace: &Path, rules: &str, trades: (&'static str, &'static str)) -> Rig {
    let strategy = StrategiesDb::open(&workspace.join("strategies.db"))
        .and_then(|mut db| db.create(&code::read(rules).expect("the strategy"), None, 1))
        .expect("saved");
    let now = Now(Arc::new(Mutex::new(at(21, 0))));
    let feed = Arc::new(Mutex::new(true));
    let asked = Arc::default();
    let deny = Arc::default();
    let down = Arc::default();
    let mut services = Services::new(Box::new(now.clone()));
    services.market = Box::new(Open);
    services.contracts = Box::new(Listing);
    services.feed = Box::new(Feed(Arc::clone(&feed)));
    services.decision = Box::new(Model {
        asked: Arc::clone(&asked),
        deny: Arc::clone(&deny),
        down: Arc::clone(&down),
    });
    let engine = Arc::new(Engine::new(services, PracticeConfig::default()).expect("engine"));
    let rows: Rows = Arc::default();
    let behind = Arc::default();
    let server = upstox(Arc::clone(&rows), Arc::clone(&behind)).await;
    let history = History::new(
        &format!("http://{server}"),
        Arc::new(listed()),
        Arc::new(now.clone()),
        workspace,
    )
    .expect("history");
    let runs = StrategyRuns::new(
        Arc::clone(&engine),
        Arc::new(history),
        workspace,
        Arc::new(now.clone()),
    );
    let listener = bind_loopback(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (shutdown, receiver) = watch::channel(false);
    let host = Host::new(None, SocketAddr::from(([127, 0, 0, 1], 9))).with_strategy_runs(runs);
    tokio::spawn(host.serve(listener, receiver));
    let rig = Rig {
        addr,
        engine,
        now,
        rows,
        behind,
        feed,
        asked,
        deny,
        down,
        strategy,
        trades,
        _shutdown: shutdown,
    };
    rig.candle(15, true);
    rig
}

impl Rig {
    /// Five minutes from `minute` past nine that close up or down.
    fn candle(&self, minute: u8, up: bool) {
        let mut rows = self.rows.lock().expect("rows");
        for step in 0..5 {
            let price = 100 + if up { step } else { 4 - step };
            let (open, close) = if up {
                (price, price + 1)
            } else {
                (price + 1, price)
            };
            let time = format!("2026-12-18T09:{:02}:00+05:30", minute + step);
            rows.insert(0, json!([time, open, price + 1, price, close, 10, 0]));
        }
    }

    fn tick(&self, price: i64) {
        let _ = self.engine.on_tick(
            self.trades.0,
            self.trades.1,
            Decimal::from(price),
            self.now.get(),
        );
    }

    async fn ask(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let bearer = format!("Bearer {}", session("practice", false, "desk"));
        let path = format!("/api/v1/strategy-runs{path}");
        let headers = [("Authorization", bearer.as_str())];
        send(self.addr, method, &path, &headers, body).await
    }

    fn body(&self, more: &Value) -> Value {
        let mut body =
            json!({"id": self.strategy, "exchange": self.trades.0, "symbol": self.trades.1});
        let into = body.as_object_mut().expect("object");
        into.extend(more.as_object().expect("object").clone());
        body
    }

    async fn start(&self) -> u64 {
        let (status, answer) = self.ask("POST", "", &self.body(&json!({}))).await;
        assert_eq!(status, 202, "{answer}");
        let run = answer["data"]["id"].as_u64().expect("id");
        self.until(run, "running", |shown| shown["state"] == "running")
            .await;
        run
    }

    async fn shown(&self, run: u64) -> Value {
        let (status, answer) = self.ask("GET", &format!("/{run}"), &json!({})).await;
        assert_eq!(status, 200, "{answer}");
        // Whatever it says, the desk can read.
        let read = serde_json::from_value::<StrategyRun>(answer["data"].clone());
        let read = read.unwrap_or_else(|error| panic!("{error}: {answer}"));
        let orders = answer["data"]["orders"].as_array().map_or(0, Vec::len);
        assert_eq!(read.orders.len(), orders);
        answer["data"].clone()
    }

    async fn until(&self, run: u64, what: &str, is_so: impl Fn(&Value) -> bool) -> Value {
        let mut shown = Value::Null;
        for _ in 0..500 {
            shown = self.shown(run).await;
            if is_so(&shown) {
                return shown;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("never {what}: {shown}");
    }

    async fn record(&self) -> Value {
        let path = format!("/record/{}", self.strategy);
        let (status, answer) = self.ask("GET", &path, &json!({})).await;
        assert_eq!(status, 200, "{answer}");
        answer["data"]["versions"].clone()
    }

    fn orders(&self) -> usize {
        self.engine
            .with_state(|state| state.practice.book.orders.len())
    }

    fn held(&self) -> i64 {
        self.engine.with_state(|state| {
            let positions = state.practice.book.positions.iter();
            positions.map(|position| position.net_qty).sum()
        })
    }

    /// Time enough for a strategy at work to have done something.
    async fn a_while(&self) {
        tokio::time::sleep(Duration::from_millis(900)).await;
    }

    /// Starts it and lets it buy on the second candle.
    async fn bought(&self) -> u64 {
        let run = self.start().await;
        self.candle(20, true);
        self.now.set(25, 3);
        self.until(run, "at 09:25", |s| {
            s["last_candle"]
                .as_str()
                .is_some_and(|t| t.contains("09:20"))
        })
        .await;
        self.tick(106);
        self.until(run, "bought", |s| s["position"]["units"] == "1")
            .await;
        assert_eq!(self.held(), 1);
        run
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn it_trades_on_practice_from_the_next_finished_candle() {
    let dir = signed_in_workspace();
    let rig = host(dir.path(), RULES).await;
    rig.tick(105);
    let run = rig.start().await;
    rig.a_while().await;
    assert_eq!(rig.orders(), 0, "the candle before it started asks nothing");

    rig.candle(20, true);
    rig.now.set(25, 3);
    rig.tick(106);
    let shown = rig
        .until(run, "bought", |s| s["position"]["units"] == "1")
        .await;
    assert_eq!(shown["position"]["side"], "buy");
    assert_eq!(shown["orders"][0]["state"], "filled", "{shown}");
    assert_eq!(shown["orders"][0]["price"], "106.11", "Practice's own fill");
    let asked = rig.asked.lock().expect("model")[0].clone();
    assert_eq!(asked.source, "automation");
    assert!(asked.note.contains("Up"), "{}", asked.note);

    rig.candle(25, false);
    rig.now.set(30, 3);
    rig.tick(101);
    let shown = rig.until(run, "sold", |s| s["position"].is_null()).await;
    assert_eq!(shown["orders"][0]["reason"], "close", "{shown}");
    assert_eq!((rig.orders(), rig.held()), (2, 0));
}

/// The index's candle comes seconds after its own, and the rules see both.
#[tokio::test(flavor = "multi_thread")]
async fn a_candle_waits_for_the_other_instruments() {
    let workspace = signed_in_workspace();
    let rig = host(workspace.path(), WITH_INDEX).await;
    rig.tick(105);
    let run = rig.start().await;
    rig.behind.store(true, Ordering::SeqCst);
    rig.candle(20, false);
    rig.now.set(25, 3);
    rig.a_while().await;
    let shown = rig.shown(run).await;
    let last = shown["last_candle"].as_str().expect("one");
    assert!(last.contains("09:15"), "{shown}");
    rig.behind.store(false, Ordering::SeqCst);
    // The second wait for a candle that is not there is eight seconds.
    rig.now.set(25, 12);
    rig.until(run, "at 09:25", |s| {
        s["last_candle"]
            .as_str()
            .is_some_and(|t| t.contains("09:20"))
    })
    .await;
    rig.tick(106);
    rig.until(run, "bought", |s| s["position"]["units"] == "1")
        .await;
    // One that never comes is not waited for.
    rig.behind.store(true, Ordering::SeqCst);
    rig.candle(25, true);
    rig.now.set(30, 32);
    rig.until(run, "at 09:30", |s| {
        s["last_candle"]
            .as_str()
            .is_some_and(|t| t.contains("09:25"))
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_option_it_chooses_has_its_own_price_and_stop() {
    let dir = signed_in_workspace();
    let rig = host_for(dir.path(), CHOOSES, INDEX).await;
    let run = rig.start().await;
    rig.candle(20, true);
    rig.now.set(25, 3);
    let (exchange, symbol) = OPTION;
    let tick = |price: i64| {
        let price = Decimal::from(price);
        let _ = rig.engine.on_tick(exchange, symbol, price, rig.now.get());
    };
    let shown = rig
        .until(run, "refused", |s| s["orders"][0]["state"] == "refused")
        .await;
    assert_eq!(shown["orders"][0]["code"], "no_such_option", "{shown}");
    tick(200);
    let shown = rig
        .until(run, "bought", |s| s["legs"][0]["units"] == "75")
        .await;
    assert_eq!(shown["legs"][0]["symbol"], symbol, "{shown}");
    assert_eq!(shown["orders"][0]["symbol"], symbol, "{shown}");
    assert!(shown["position"].is_null(), "{shown}");
    assert_eq!(shown["product"], "NRML");
    tick(190);
    let shown = rig
        .until(run, "sold", |s| s["orders"][0]["reason"] == "stop")
        .await;
    assert_eq!(shown["legs"], json!([]), "{shown}");
    assert_eq!(
        (rig.orders(), shown["state"].as_str()),
        (2, Some("running"))
    );

    let record = rig.record().await;
    let (kept, trade) = (&record[0], &record[0]["trades"][0]);
    assert_eq!(kept["symbol"], INDEX.1, "{record}");
    assert_eq!(trade["symbol"], symbol, "{record}");
    assert_ne!(trade["charges"], "0", "{record}");
    assert_eq!(kept["score"]["trades"], 1, "{record}");
    assert_eq!(kept["score"]["refused"]["no_such_option"], 1, "{record}");
}

#[tokio::test(flavor = "multi_thread")]
async fn it_closes_at_its_stop_between_candles() {
    let dir = signed_in_workspace();
    let rig = host(dir.path(), STOPPED).await;
    let run = rig.bought().await;
    rig.now.set(26, 0);
    rig.tick(102);
    rig.a_while().await;
    assert_eq!(rig.held(), 1);
    rig.tick(100);
    let shown = rig.until(run, "sold", |s| s["position"].is_null()).await;
    assert_eq!(shown["orders"][0]["reason"], "stop", "{shown}");
    assert_eq!((rig.held(), shown["state"].as_str()), (0, Some("running")));
}

#[tokio::test(flavor = "multi_thread")]
async fn its_own_loss_limit_closes_it_and_ends_its_day() {
    let dir = signed_in_workspace();
    let rig = host(dir.path(), LIMITED).await;
    let run = rig.bought().await;
    rig.tick(100);
    rig.a_while().await;
    assert_eq!(rig.held(), 1, "limits are looked at when a candle ends");
    rig.candle(25, false);
    rig.now.set(30, 3);
    rig.tick(100);
    rig.until(run, "sold", |s| s["position"].is_null()).await;
    assert_eq!((rig.orders(), rig.held()), (2, 0));

    rig.candle(30, true);
    rig.now.set(35, 3);
    rig.tick(106);
    let shown = rig
        .until(run, "skipped", |s| s["orders"][0]["state"] == "skipped")
        .await;
    assert_eq!(shown["orders"][0]["code"], "lost_too_much", "{shown}");
    assert_eq!(rig.orders(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn once_stopped_it_sends_nothing_more() {
    let dir = signed_in_workspace();
    let rig = host(dir.path(), RULES).await;
    let run = rig.bought().await;
    let (status, answer) = rig.ask("POST", &format!("/{run}/stop"), &json!({})).await;
    assert_eq!(status, 200, "{answer}");
    let shown = &answer["data"];
    assert_eq!(
        (&shown["state"], &shown["reason"]),
        (&json!("stopped"), &json!("user"))
    );
    assert_eq!(shown["position"]["units"], "1", "it says what is left open");
    let orders = rig.orders();
    rig.candle(25, false);
    rig.now.set(30, 3);
    rig.tick(90);
    rig.a_while().await;
    assert_eq!((rig.orders(), rig.held()), (orders, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_can_close_what_it_holds() {
    let dir = signed_in_workspace();
    let rig = host(dir.path(), RULES).await;
    let run = rig.bought().await;
    let (status, answer) = rig
        .ask("POST", &format!("/{run}/stop"), &json!({"close": true}))
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["data"]["position"], Value::Null, "{answer}");
    assert_eq!(rig.held(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_kill_switch_stops_it_for_good() {
    let dir = signed_in_workspace();
    let rig = host(dir.path(), RULES).await;
    let run = rig.bought().await;
    rig.engine
        .with_state(|state| state.kill.switch.activate("test"));
    let shown = rig.until(run, "stopped", |s| s["state"] == "stopped").await;
    assert_eq!(shown["reason"], "kill_switch");
    let (status, answer) = rig.ask("POST", "", &rig.body(&json!({}))).await;
    assert_eq!(
        (status, &answer["error"]),
        (409, &json!("kill_switch_active"))
    );

    rig.engine
        .with_state(|state| state.kill = flinttrade_engine::kill::KillState::default());
    let orders = rig.orders();
    rig.candle(25, false);
    rig.now.set(30, 3);
    rig.tick(90);
    rig.a_while().await;
    assert_eq!(rig.shown(run).await["state"], "stopped");
    assert_eq!(rig.orders(), orders);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_starts_none_by_itself() {
    let dir = signed_in_workspace();
    let first = host(dir.path(), RULES).await;
    first.bought().await;
    drop(first);
    let again = host(dir.path(), RULES).await;
    again.candle(20, true);
    again.now.set(25, 3);
    again.tick(106);
    again.a_while().await;
    let (status, answer) = again.ask("GET", "", &json!({})).await;
    assert_eq!((status, &answer["data"]["runs"]), (200, &json!([])));
    assert_eq!(again.orders(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn it_lets_go_of_what_someone_else_closed() {
    let dir = signed_in_workspace();
    let rig = host(dir.path(), STOPPED).await;
    let run = rig.bought().await;
    rig.engine.with_state(|state| {
        for position in &mut state.practice.book.positions {
            position.net_qty = 0;
        }
    });
    let orders = rig.orders();
    let shown = rig.until(run, "let go", |s| s["position"].is_null()).await;
    assert_eq!(shown["orders"][0]["state"], "closed_elsewhere", "{shown}");
    rig.now.set(26, 0);
    rig.tick(90);
    rig.a_while().await;
    assert_eq!(rig.orders(), orders, "it does not sell what is not there");
}

#[tokio::test(flavor = "multi_thread")]
async fn it_does_not_turn_into_someone_elses_position() {
    let dir = signed_in_workspace();
    let rig = host(dir.path(), RULES).await;
    let run = rig.bought().await;
    rig.engine.with_state(|state| {
        for position in &mut state.practice.book.positions {
            position.net_qty = -5;
        }
    });
    rig.until(run, "let go", |s| s["position"].is_null()).await;
    let orders = rig.orders();
    rig.candle(25, true);
    rig.now.set(30, 3);
    rig.tick(107);
    let shown = rig
        .until(run, "refused", |s| s["orders"][0]["state"] == "refused")
        .await;
    assert_eq!(shown["orders"][0]["code"], "other_position", "{shown}");
    assert_eq!(rig.orders(), orders);
}

#[tokio::test(flavor = "multi_thread")]
async fn it_says_why_it_does_not_start() {
    let dir = signed_in_workspace();
    let rig = host(dir.path(), RULES).await;
    for (status, code, more) in [
        (400, "run_invalid", json!({"mode": "live"})),
        (400, "run_invalid", json!({"product": "X"})),
        (400, "run_invalid", json!({"money": "0"})),
        (400, "bad_setting", json!({"settings": {"units": 0}})),
        (404, "strategy_not_found", json!({"id": 9})),
        (404, "contract_unknown", json!({"symbol": "NOSUCH"})),
        (
            404,
            "contract_unknown",
            json!({"exchange": "NSE_INDEX", "symbol": "NIFTY"}),
        ),
    ] {
        let (got, answer) = rig.ask("POST", "", &rig.body(&more)).await;
        assert_eq!(
            (got, &answer["error"]),
            (status, &json!(code)),
            "{more} {answer}"
        );
    }
    *rig.feed.lock().expect("feed") = false;
    let (status, answer) = rig.ask("POST", "", &rig.body(&json!({}))).await;
    assert_eq!(
        (status, &answer["error"]),
        (409, &json!("prices_unavailable"))
    );
    *rig.feed.lock().expect("feed") = true;
    rig.start().await;
    let (status, answer) = rig.ask("POST", "", &rig.body(&json!({}))).await;
    assert_eq!((status, &answer["error"]), (409, &json!("already_running")));
    assert_eq!(rig.ask("GET", "/9", &json!({})).await.0, 404);
    assert_eq!(rig.ask("PUT", "/1", &json!({})).await.0, 405);
    let path = "/api/v1/strategy-runs";
    for method in ["GET", "POST"] {
        assert_eq!(send(rig.addr, method, path, &[], &json!({})).await.0, 401);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_signal_opens_nothing_and_is_shown() {
    let dir = signed_in_workspace();
    let rig = host(dir.path(), RULES).await;
    let run = rig.start().await;
    // The computer slept, and wakes 16 minutes after the candle.
    rig.candle(20, true);
    rig.now.set(41, 3);
    rig.tick(106);
    let shown = rig
        .until(run, "refused", |s| s["orders"][0]["state"] == "refused")
        .await;
    assert_eq!(shown["orders"][0]["code"], "too_late", "{shown}");
    rig.a_while().await;
    assert_eq!(rig.orders(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_order_the_engine_refuses_is_shown_with_its_reason() {
    let dir = signed_in_workspace();
    let rig = host(dir.path(), RULES).await;
    let (_, answer) = rig
        .ask(
            "POST",
            "",
            &rig.body(&json!({"settings": {"units": 90}, "product": "MIS"})),
        )
        .await;
    let run = answer["data"]["id"].as_u64().expect("id");
    rig.until(run, "running", |s| s["state"] == "running").await;
    rig.deny.store(true, Ordering::Relaxed);
    rig.candle(20, true);
    rig.now.set(25, 3);
    rig.tick(106);
    let shown = rig
        .until(run, "refused", |s| s["orders"][0]["state"] == "refused")
        .await;
    assert_eq!(shown["orders"][0]["message"], "Not today.", "{shown}");
    assert_eq!(
        (rig.orders(), shown["state"].as_str()),
        (0, Some("running"))
    );
}

/// No option is traded at market, so its orders go out as limits near the
/// price: the entry, the stop and the close alike.
#[tokio::test]
async fn an_option_is_traded_with_limits() {
    let home = signed_in_workspace();
    let rules = STOPPED.replace("units=1", "units=75");
    let rig = host_for(home.path(), &rules, OPTION).await;
    let run = rig.start().await;
    rig.candle(20, true);
    rig.now.set(25, 3);
    rig.until(run, "at 09:25", |s| {
        s["last_candle"]
            .as_str()
            .is_some_and(|t| t.contains("09:20"))
    })
    .await;
    rig.tick(106);
    rig.until(run, "bought", |s| s["position"]["units"] == "75")
        .await;
    rig.now.set(25, 40);
    rig.tick(100);
    let shown = rig
        .until(run, "stopped out", |s| s["position"].is_null())
        .await;
    assert_eq!(rig.held(), 0, "{shown}");
    let sent = rig.engine.with_state(|state| {
        let orders = state.practice.book.orders.iter();
        orders
            .map(|order| (order.order_type, order.price))
            .collect::<Vec<_>>()
    });
    // 3% past 106 is 109.18, and the contract moves in steps of 0.10.
    let limit = |paise| (OrderType::Limit, Decimal::new(paise, 2));
    assert_eq!(sent, [limit(10910), limit(9700)]);
}

/// A limit the rules work out is rarely on the contract's price step, and the
/// engine takes no other. It is moved to the step before it, never past it.
#[tokio::test]
async fn a_limit_from_the_rules_goes_out_on_the_contracts_price_step() {
    let home = signed_in_workspace();
    let rules = STOPPED.replace("units=1", "units=75, limit=106.17");
    let rig = host_for(home.path(), &rules, OPTION).await;
    let run = rig.start().await;
    rig.candle(20, true);
    rig.now.set(25, 3);
    rig.until(run, "at 09:25", |s| {
        s["last_candle"]
            .as_str()
            .is_some_and(|t| t.contains("09:20"))
    })
    .await;
    rig.tick(106);
    rig.until(run, "bought", |s| s["position"]["units"] == "75")
        .await;
    let sent = rig
        .engine
        .with_state(|state| state.practice.book.orders[0].price);
    assert_eq!(sent, Decimal::new(10610, 2));
}

/// Sells first when a candle closes below its opening.
const SHORT: &str = r#"strategy("Down", candle="5m", holding="overnight")

def on_candle():
    if close > open:
        buy(units=1)
    elif close < open:
        sell(units=1)
"#;

/// The codes of a start's warnings, and the answer without `understood`.
fn warned((status, answer): (u16, Value)) -> Vec<String> {
    assert_eq!(status, 409, "{answer}");
    assert_eq!(answer["error"], "start_warnings", "{answer}");
    let warnings = answer["warnings"].as_array().expect("warnings");
    warnings
        .iter()
        .map(|warning| warning["code"].as_str().expect("a code").to_owned())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_without_a_decision_model_is_warned_about_first() {
    let dir = signed_in_workspace();
    let rig = host(dir.path(), RULES).await;
    rig.down.store(true, Ordering::Relaxed);
    let answer = rig.ask("POST", "", &rig.body(&json!({}))).await;
    assert_eq!(warned(answer), ["decision_model_down"]);
    let (_, all) = rig.ask("GET", "", &json!({})).await;
    assert_eq!(all["data"]["runs"], json!([]), "nothing started");

    let understood = json!({"understood": ["decision_model_down"]});
    let (status, answer) = rig.ask("POST", "", &rig.body(&understood)).await;
    assert_eq!(status, 202, "{answer}");
    let run = answer["data"]["id"].as_u64().expect("id");
    rig.until(run, "running", |s| s["state"] == "running").await;
    let (_, all) = rig.ask("GET", "", &json!({})).await;
    let listed = &all["data"]["runs"][0];
    assert_eq!(listed["problem"], "decision_model_down", "{all}");
    rig.down.store(false, Ordering::Relaxed);
    assert_eq!(rig.shown(run).await["problem"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_on_a_share_already_held_is_warned_about_first() {
    let dir = signed_in_workspace();
    let rig = host(dir.path(), RULES).await;
    let run = rig.bought().await;
    rig.ask("POST", &format!("/{run}/stop"), &json!({})).await;
    let (status, answer) = rig.ask("POST", "", &rig.body(&json!({}))).await;
    let warning = json!({"code": "position_held", "side": "buy", "units": "1"});
    assert_eq!(answer["warnings"], json!([warning]), "{answer}");
    assert_eq!(warned((status, answer)), ["position_held"]);
    // Intraday, it is another position.
    let (status, answer) = rig
        .ask("POST", "", &rig.body(&json!({"product": "MIS"})))
        .await;
    assert_eq!(status, 202, "{answer}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_short_seller_is_told_that_delivery_cannot_be_sold_first() {
    let dir = signed_in_workspace();
    let rig = host(dir.path(), SHORT).await;
    let answer = rig.ask("POST", "", &rig.body(&json!({}))).await;
    assert_eq!(warned(answer), ["no_short_in_delivery"]);
    let (status, answer) = rig
        .ask("POST", "", &rig.body(&json!({"product": "MIS"})))
        .await;
    assert_eq!(status, 202, "{answer}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_shows_what_each_did_last() {
    let dir = signed_in_workspace();
    let rig = host(dir.path(), RULES).await;
    let run = rig.start().await;
    rig.deny.store(true, Ordering::Relaxed);
    rig.candle(20, true);
    rig.now.set(25, 3);
    rig.tick(106);
    rig.until(run, "refused", |s| s["orders"][0]["state"] == "refused")
        .await;
    let (_, all) = rig.ask("GET", "", &json!({})).await;
    assert_eq!(all["data"]["runs"][0]["last_order"]["state"], "refused");
    assert_eq!(all["data"]["runs"][0]["orders"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_it_did_stays_in_its_record() {
    let dir = signed_in_workspace();
    let rig = host(dir.path(), STOPPED).await;
    assert_eq!(rig.record().await, json!([]), "none has run yet");
    let run = rig.bought().await;
    rig.now.set(26, 0);
    rig.tick(100);
    rig.until(run, "sold", |s| s["position"].is_null()).await;

    let record = rig.record().await;
    let (kept, trade) = (&record[0], &record[0]["trades"][0]);
    assert_eq!(
        (kept["version"].as_i64(), record[1].is_null()),
        (Some(1), true)
    );
    assert_eq!(kept["symbol"], rig.trades.1);
    assert_eq!(trade["reason"], "stop", "{record}");
    assert_eq!(kept["score"]["trades"], 1);
    assert_eq!(kept["score"]["wins"], 0);
    let number = |value: &Value| {
        value
            .as_str()
            .expect("text")
            .parse::<Decimal>()
            .expect("number")
    };
    let charged = rig
        .engine
        .with_state(|state| state.practice.book.total_charges());
    assert_eq!(number(&trade["charges"]), charged);
    assert!(charged > Decimal::ZERO);
    let moved = number(&trade["exit"]) - number(&trade["entry"]);
    assert_eq!(number(&trade["result"]), moved - charged);

    let (status, _) = rig.ask("GET", "/record/nothing", &json!({})).await;
    assert_eq!(status, 404);
    let (status, _) = rig.ask("POST", "/record/1", &json!({})).await;
    assert_eq!(status, 405);
}

#[tokio::test(flavor = "multi_thread")]
async fn its_record_has_what_the_user_closed_and_what_was_refused() {
    let dir = signed_in_workspace();
    let rig = host(dir.path(), RULES).await;
    let run = rig.bought().await;
    let close = json!({
        "exchange": rig.trades.0, "symbol": rig.trades.1, "product": "CNC", "action": "SELL",
        "quantity": "1", "order_type": "MARKET", "strategy": "mine", "exit_only": true,
        "note": "I have seen enough of this one for today.",
    });
    let mut headers = http::HeaderMap::new();
    let practice = http::HeaderValue::from_static("practice");
    headers.insert("X-FlintTrade-Mode", practice);
    let (path, body) = ("/api/v1/orders/place", close.to_string().into_bytes());
    let mut asked = Request::new(http::Method::POST, path, headers, body, "desk");
    asked.in_process = Some(InProcess::PracticeStrategy);
    let answer = rig.engine.handle(&asked);
    assert!(answer.status.is_success(), "{:?}", answer.body);
    rig.until(run, "let go", |s| s["position"].is_null()).await;
    let record = rig.record().await;
    let trade = &record[0]["trades"][0];
    assert_eq!(trade["reason"], "closed_elsewhere", "{record}");
    assert!(trade["result"].is_string(), "its price is known: {record}");

    rig.deny.store(true, Ordering::Relaxed);
    rig.candle(25, true);
    rig.now.set(30, 3);
    rig.tick(107);
    rig.until(run, "refused", |s| s["orders"][0]["state"] == "refused")
        .await;
    let record = rig.record().await;
    assert_eq!(
        record[0]["score"]["refused"]["decision_model_denied"], 1,
        "{record}"
    );
}
