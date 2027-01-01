//! The agent at work on the Practice account, through the running host: the
//! engine is the real one, a local server stands in for Upstox's candles,
//! and the AI model answers what the test tells it to.

mod support;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::listing::ContractTerms;
use flinttrade_core::practice::PracticeConfig;
use flinttrade_engine::contracts::ContractListings;
use flinttrade_engine::live::{DecisionModel, Proposal, Verdict};
use flinttrade_engine::market::Exchange;
use flinttrade_engine::{Engine, Market, Services, TickFeed};
use flinttrade_feed::listed::Listed;
use flinttrade_host::agent_runs::{AgentRuns, ChatHost, Unanswered};
use flinttrade_host::history::History;
use flinttrade_host::listed::ListedBook;
use flinttrade_host::prices::hub::Clock;
use flinttrade_host::{Host, bind_loopback};
use flinttrade_studio::api::ChatRequest;
use flinttrade_view::agent::{AgentEvent, AgentRun, AgentState};
use serde_json::{Value, json};
use support::send;
use support::session::{session, signed_in_workspace};
use time::macros::{date, time};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::watch;

const SHARE: (&str, &str) = ("NSE", "ITC");
/// The options nearest to an index at 105, of the expiry after the 22nd's.
const CALL: (&str, &str) = ("NFO", "NIFTY22DEC26100CE");
const PUT: (&str, &str) = ("NFO", "NIFTY22DEC26100PE");
const LOT: i64 = 65;

/// The time, moved by hand.
#[derive(Clone)]
struct Now(Arc<Mutex<IstDateTime>>);

impl Now {
    fn get(&self) -> IstDateTime {
        *self.0.lock().expect("clock")
    }

    fn set(&self, minute: u16, second: u8) {
        *self.0.lock().expect("clock") = at(minute, second);
    }
}

/// Friday 18 December 2026, `minute` past nine.
fn at(minute: u16, second: u8) -> IstDateTime {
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
    fn terms(&self, exchange: &str, _: &str, _: IstDateTime) -> Option<ContractTerms> {
        (exchange == "NFO").then(|| ContractTerms {
            lot_size: LOT.unsigned_abs(),
            freeze: Some(1_800),
        })
    }

    fn key(&self, exchange: &str, symbol: &str, _: IstDateTime) -> Option<String> {
        let key = match (exchange, symbol) {
            SHARE => "NSE_EQ|INE154A01025",
            CALL => "NSE_FO|1001",
            PUT => "NSE_FO|1000",
            _ => return None,
        };
        Some(key.to_owned())
    }
}

/// Whether the broker's prices can be had.
struct Feed(Arc<Mutex<bool>>);

impl TickFeed for Feed {
    fn subscribe(&self, _: &str, _: &str, instrument: Option<&str>) -> bool {
        assert!(
            matches!(
                instrument,
                Some("NSE:INE154A01025" | "NFO:1001" | "NFO:1000")
            ),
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

async fn upstox(rows: Rows) -> SocketAddr {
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
                rows.lock().expect("rows").clone()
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

/// The day's file, with one share and two options on NIFTY.
fn listed() -> ListedBook {
    let option = |kind: &str, key: &str| {
        json!({
            "segment": "NSE_FO", "instrument_type": kind, "underlying_symbol": "NIFTY",
            "underlying_key": "NSE_INDEX|Nifty 50", "strike_price": 100, "lot_size": LOT,
            "tick_size": 5, "instrument_key": key,
            "expiry": IstDateTime::new(date!(2026 - 12 - 22), time!(23:59:59)).unix_millis(),
        })
    };
    let file = json!([
        {
            "segment": "NSE_EQ", "isin": "INE154A01025", "name": "ITC LTD",
            "trading_symbol": "ITC", "instrument_key": "NSE_EQ|INE154A01025",
        },
        option("CE", "NSE_FO|1001"),
        option("PE", "NSE_FO|1000"),
    ]);
    let file = Listed::from_upstox(file.to_string().as_bytes()).expect("file");
    let book = ListedBook::default();
    book.load(Exchange::Nse, at(0, 0).date(), file);
    book
}

/// The chat model: gives `says`, and keeps what it was asked.
#[derive(Default)]
struct Chat {
    says: Mutex<Option<(&'static str, &'static str)>>,
    asked: Mutex<Vec<ChatRequest>>,
    gone: AtomicBool,
}

impl ChatHost for Chat {
    fn models(&self) -> Result<Vec<String>, Unanswered> {
        if self.gone.load(Ordering::Relaxed) {
            return Err(Unanswered::NotConnected);
        }
        Ok(vec!["small-model".to_owned()])
    }

    fn chat(&self, asked: &ChatRequest, _: Duration) -> Result<String, Unanswered> {
        self.asked.lock().expect("chat").push(asked.clone());
        let says = self.says.lock().expect("chat");
        let (action, reason) = says.ok_or(Unanswered::NoAnswer)?;
        // The one the question is about; the other is passed over.
        let said = json!({"action": action, "reason": reason});
        let name = if action == "RISE" || action == "FALL" {
            "NIFTY"
        } else {
            "ITC"
        };
        Ok(json!({name: said}).to_string())
    }
}

struct Rig {
    addr: SocketAddr,
    engine: Arc<Engine>,
    now: Now,
    feed: Arc<Mutex<bool>>,
    asked: Arc<Mutex<Vec<Proposal>>>,
    deny: Arc<AtomicBool>,
    down: Arc<AtomicBool>,
    chat: Arc<Chat>,
    _shutdown: watch::Sender<bool>,
}

/// The host at 09:21, with five minutes of rising candles.
async fn host(workspace: &Path) -> Rig {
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
    let rows = (0..5).rev().map(|step| {
        let time = format!("2026-12-18T09:{}:00+05:30", 15 + step);
        json!([time, 100 + step, 102 + step, 100 + step, 101 + step, 10, 0])
    });
    let server = upstox(Arc::new(Mutex::new(rows.collect()))).await;
    let history = History::new(
        &format!("http://{server}"),
        Arc::new(listed()),
        Arc::new(now.clone()),
        workspace,
    )
    .expect("history");
    let chat = Arc::new(Chat::default());
    *chat.says.lock().expect("chat") = Some(("HOLD", "Nothing stands out."));
    let agent = AgentRuns::open(
        Arc::clone(&engine),
        Arc::new(history),
        Arc::clone(&chat) as Arc<dyn ChatHost>,
        workspace,
        Arc::new(now.clone()),
    )
    .expect("the record");
    let listener = bind_loopback(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (shutdown, receiver) = watch::channel(false);
    let host = Host::new(None, SocketAddr::from(([127, 0, 0, 1], 9))).with_agent_runs(agent);
    tokio::spawn(host.serve(listener, receiver));
    let rig = Rig {
        addr,
        engine,
        now,
        feed,
        asked,
        deny,
        down,
        chat,
        _shutdown: shutdown,
    };
    rig.tick(105);
    rig
}

impl Rig {
    fn tick(&self, price: i64) {
        let _ = self
            .engine
            .on_tick(SHARE.0, SHARE.1, Decimal::from(price), self.now.get());
    }

    /// The next price, at another time.
    fn later(&self, minute: u16, second: u8, price: i64) {
        self.now.set(minute, second);
        self.tick(price);
    }

    fn option_ticks(&self, (exchange, symbol): (&str, &str), price: i64) {
        let price = Decimal::from(price);
        let _ = self.engine.on_tick(exchange, symbol, price, self.now.get());
    }

    /// Starts it on NIFTY's options, whose call is at 200 and put at 150.
    async fn start_options(&self, more: &Value) {
        self.option_ticks(CALL, 200);
        self.option_ticks(PUT, 150);
        let mut body = json!({
            "trades": "index_options", "symbols": ["NIFTY"], "max_position_size": 1,
            "stop_loss_pct": 20.0, "take_profit_pct": 40.0,
        });
        let into = body.as_object_mut().expect("object");
        into.extend(more.as_object().expect("object").clone());
        self.start(&body).await;
    }

    fn says(&self, action: &'static str, reason: &'static str) {
        *self.chat.says.lock().expect("chat") = Some((action, reason));
    }

    async fn ask(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let bearer = format!("Bearer {}", session("practice", false, "desk"));
        let path = format!("/api/v1/ai/agent/{path}");
        let headers = [("Authorization", bearer.as_str())];
        send(self.addr, method, &path, &headers, body).await
    }

    async fn start_with(&self, more: &Value) -> (u16, Value) {
        let mut body = json!({
            "mode": "practice", "symbols": ["ITC"], "exchange": "NSE", "product": "MIS",
            "max_position_size": 10, "stop_loss_pct": 2.0, "take_profit_pct": 4.0,
            "daily_stop_loss": -10000.0, "max_trades_per_symbol": 5,
            "entry_rationale": "Buy strength.",
        });
        let into = body.as_object_mut().expect("object");
        into.extend(more.as_object().expect("object").clone());
        self.ask("POST", "start", &body).await
    }

    async fn start(&self, more: &Value) {
        let (status, answer) = self.start_with(more).await;
        assert_eq!(status, 202, "{answer}");
    }

    async fn state(&self) -> AgentState {
        let (status, answer) = self.ask("GET", "status", &json!({})).await;
        assert_eq!(status, 200, "{answer}");
        serde_json::from_value(answer["data"].clone())
            .unwrap_or_else(|error| panic!("{error}: {answer}"))
    }

    async fn until(&self, what: &str, is_so: impl Fn(&AgentState) -> bool) -> AgentState {
        let mut state = AgentState::default();
        for _ in 0..500 {
            state = self.state().await;
            if is_so(&state) {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("never {what}: {state:?}\n{:#?}", self.events().await);
    }

    async fn events(&self) -> Vec<AgentEvent> {
        let (_, answer) = self.ask("GET", "practice/runs", &json!({})).await;
        let runs: Vec<AgentRun> = serde_json::from_value(answer["data"].clone()).expect("the runs");
        let path = format!("practice/runs/{}/events?after=0&limit=1000", runs[0].run_id);
        let (_, answer) = self.ask("GET", &path, &json!({})).await;
        serde_json::from_value(answer["data"].clone()).expect("the record")
    }

    async fn recorded(&self, kind: &str) -> Vec<Value> {
        let events = self.events().await.into_iter();
        let of_kind = events.filter(|event| event.kind == kind);
        of_kind.map(|event| event.data).collect()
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

    async fn a_while(&self) {
        tokio::time::sleep(Duration::from_millis(900)).await;
    }

    /// Starts it, and lets the model buy.
    async fn bought(&self, more: &Value) {
        self.says("BUY", "The price rose five minutes in a row.");
        self.start(more).await;
        self.until("bought", |s| s.position_details.contains_key("ITC"))
            .await;
        assert_eq!(self.held(), 10);
        self.says("HOLD", "Nothing stands out.");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn it_buys_what_the_model_chooses_and_says_why() {
    let dir = signed_in_workspace();
    let rig = host(dir.path()).await;
    assert_eq!(rig.state().await.status, "idle");
    rig.bought(&json!({})).await;
    let state = rig.until("looked", |s| s.cycle_count == 1).await;
    assert_eq!((state.mode.as_str(), state.enabled), ("practice", true));
    assert_eq!(state.status, "running");
    let held = &state.position_details["ITC"];
    let entry = held.entry_price.expect("a price");
    assert_eq!((held.action.as_str(), held.quantity), ("BUY", 10));
    assert!(held.stop_loss.expect("a stop") < entry);
    assert!(held.take_profit.expect("a target") > entry);
    assert_eq!(state.trade_counts["ITC"], 1);

    // The decision model had its say, with the model's own reason.
    let asked = rig.asked.lock().expect("model")[0].clone();
    assert_eq!(asked.source, "automation");
    assert!(asked.note.contains("rose five minutes"), "{}", asked.note);
    let question = rig.chat.asked.lock().expect("chat")[0].clone();
    assert_eq!(question.model, "small-model");
    assert!(question.messages[1].content.contains("Buy strength."));

    let results = rig.recorded("dispatch_result").await;
    assert_eq!(results[0]["response"]["status"], "COMPLETE");
    assert_eq!(results[0]["by"], "model");
    assert_eq!(rig.recorded("dispatch_intent").await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn it_asks_once_a_minute_and_the_opposite_answer_closes() {
    let dir = signed_in_workspace();
    let rig = host(dir.path()).await;
    rig.bought(&json!({})).await;
    rig.a_while().await;
    assert_eq!(rig.chat.asked.lock().expect("chat").len(), 1);
    rig.says("SELL", "The rise has ended.");
    rig.later(22, 1, 106);
    let state = rig.until("sold", |s| s.position_details.is_empty()).await;
    assert_eq!((rig.held(), rig.orders()), (0, 2));
    assert!(state.daily_pnl.expect("a result") > Decimal::ZERO);
}

#[tokio::test(flavor = "multi_thread")]
async fn its_stop_and_target_close_between_two_looks() {
    for (price, why) in [(100, "stop_loss"), (112, "take_profit")] {
        let dir = signed_in_workspace();
        let rig = host(dir.path()).await;
        rig.bought(&json!({})).await;
        rig.later(21, 20, price);
        rig.until("closed", |s| s.position_details.is_empty()).await;
        assert_eq!(rig.held(), 0);
        let results = rig.recorded("dispatch_result").await;
        assert_eq!(results[1]["reason"], why, "{results:?}");
        assert_eq!(results[1]["by"], "rule");
        assert_eq!(rig.chat.asked.lock().expect("chat").len(), 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn at_its_loss_for_the_day_it_closes_all_and_opens_nothing() {
    let dir = signed_in_workspace();
    let rig = host(dir.path()).await;
    rig.bought(&json!({"daily_stop_loss": -10, "stop_loss_pct": 50}))
        .await;
    rig.later(21, 20, 103);
    let state = rig.until("closed", |s| s.position_details.is_empty()).await;
    assert!(state.stop_loss_hit);
    rig.says("BUY", "It is cheap now.");
    rig.later(23, 0, 103);
    rig.a_while().await;
    assert_eq!((rig.held(), rig.orders()), (0, 2));
    assert_eq!(rig.state().await.status, "running");
}

#[tokio::test(flavor = "multi_thread")]
async fn it_closes_before_the_session_ends_and_waits() {
    let dir = signed_in_workspace();
    let rig = host(dir.path()).await;
    rig.bought(&json!({})).await;
    rig.later(6 * 60 + 18, 0, 106);
    let state = rig.until("waiting", |s| s.status == "waiting").await;
    assert!(state.position_details.is_empty());
    assert_eq!((rig.held(), rig.orders()), (0, 2));
    assert_eq!(rig.recorded("session_flat").await.len(), 1);
    rig.says("BUY", "It rises.");
    rig.later(6 * 60 + 19, 0, 106);
    rig.a_while().await;
    assert_eq!(rig.orders(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn stopped_it_closes_what_it_holds() {
    let dir = signed_in_workspace();
    let rig = host(dir.path()).await;
    rig.bought(&json!({})).await;
    let square_off = json!({"square_off": true});
    let (status, answer) = rig.ask("POST", "stop", &square_off).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["data"]["status"], "stopped", "{answer}");
    assert_eq!(rig.held(), 0);
    rig.says("BUY", "It rises.");
    rig.later(23, 0, 106);
    rig.a_while().await;
    assert_eq!(rig.orders(), 2);
    assert_eq!(rig.ask("POST", "stop", &square_off).await.0, 404);
    rig.start(&json!({})).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_position_it_cannot_close_is_named() {
    let dir = signed_in_workspace();
    let rig = host(dir.path()).await;
    rig.bought(&json!({})).await;
    // The prices stopped coming.
    rig.now.set(21, 50);
    let (_, answer) = rig.ask("POST", "stop", &json!({})).await;
    assert_eq!(answer["data"]["status"], "failed", "{answer}");
    let left = answer["data"]["stop_failure"].as_str().expect("words");
    assert!(left.contains("ITC"), "{left}");
    assert_eq!(rig.held(), 10);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_kill_switch_ends_it() {
    let dir = signed_in_workspace();
    let rig = host(dir.path()).await;
    rig.bought(&json!({})).await;
    rig.engine
        .with_state(|state| state.kill.switch.activate("test"));
    rig.until("over", |s| s.status == "stopped" || s.status == "failed")
        .await;
    assert_eq!(rig.recorded("safety_brake").await.len(), 1);
    assert_eq!(rig.start_with(&json!({})).await.0, 409);
}

#[tokio::test(flavor = "multi_thread")]
async fn its_own_limits_hold_the_model_back() {
    let dir = signed_in_workspace();
    let rig = host(dir.path()).await;
    rig.bought(&json!({"max_trades_per_symbol": 1})).await;
    rig.says("BUY", "It rises still.");
    rig.later(22, 1, 106);
    rig.until("looked twice", |s| s.cycle_count == 2).await;
    assert_eq!(rig.orders(), 1);
    let looks = rig.recorded("cycle_finished").await;
    assert_eq!(looks[1]["actions"]["ITC"]["order"]["status"], "blocked");
    rig.says("SELL", "It falls.");
    rig.later(23, 2, 106);
    rig.until("sold", |s| s.position_details.is_empty()).await;
    let asked = rig.chat.asked.lock().expect("chat").len();
    rig.later(24, 3, 106);
    rig.a_while().await;
    // No entry left and nothing held: there is nothing to ask.
    assert_eq!(rig.chat.asked.lock().expect("chat").len(), asked);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_an_answer_it_keeps_its_stops_and_asks_again() {
    let dir = signed_in_workspace();
    let rig = host(dir.path()).await;
    rig.bought(&json!({"model_call_limit": 3})).await;
    *rig.chat.says.lock().expect("chat") = None;
    rig.later(22, 1, 106);
    for _ in 0..100 {
        if !rig.recorded("model_unavailable").await.is_empty() {
            break;
        }
        rig.a_while().await;
    }
    assert_eq!(rig.state().await.status, "running");
    rig.later(23, 2, 106);
    rig.until("asked 3 times", |s| {
        s.model_usage.model_calls_used == Some(3)
    })
    .await;
    rig.later(24, 3, 106);
    rig.a_while().await;
    assert_eq!(rig.chat.asked.lock().expect("chat").len(), 3);
    assert_eq!(rig.recorded("model_limit_exhausted").await.len(), 1);
    rig.later(24, 9, 100);
    rig.until("stopped out", |s| s.position_details.is_empty())
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_order_the_decision_model_refuses_is_recorded() {
    let dir = signed_in_workspace();
    let rig = host(dir.path()).await;
    rig.deny.store(true, Ordering::Relaxed);
    rig.says("BUY", "It rises.");
    rig.start(&json!({})).await;
    rig.until("looked", |s| s.cycle_count == 1).await;
    let results = rig.recorded("dispatch_result").await;
    assert_eq!(results[0]["response"]["message"], "Not today.");
    assert_eq!(rig.orders(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn it_lets_go_of_what_someone_else_closed() {
    let dir = signed_in_workspace();
    let rig = host(dir.path()).await;
    rig.bought(&json!({})).await;
    rig.engine.with_state(|state| {
        for position in &mut state.practice.book.positions {
            position.net_qty = 0;
        }
    });
    rig.until("let go", |s| s.position_details.is_empty()).await;
    rig.later(21, 30, 90);
    rig.a_while().await;
    assert_eq!(rig.orders(), 1, "it does not sell what is not there");
    let gone = rig.recorded("closed_elsewhere").await;
    assert_eq!(gone, [json!({"symbol": "ITC", "quantity": 10})]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_ends_the_run_and_starts_none() {
    let dir = signed_in_workspace();
    let first = host(dir.path()).await;
    first.bought(&json!({})).await;
    drop(first);
    let again = host(dir.path()).await;
    let state = again.state().await;
    assert_eq!(state.status, "failed");
    assert!(state.error.contains("was closed"), "{}", state.error);
    assert!(state.position_details.is_empty());
    again.later(23, 0, 106);
    again.a_while().await;
    assert_eq!(again.orders(), 0);
    again.start(&json!({})).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn it_says_why_it_does_not_start() {
    let dir = signed_in_workspace();
    let rig = host(dir.path()).await;
    for (status, words, more) in [
        (400, "Practice only", json!({"mode": "live"})),
        (400, "within the day", json!({"product": "CNC"})),
        (400, "Name 1 to", json!({"symbols": []})),
        (400, "NOSUCH", json!({"symbols": ["NOSUCH"]})),
        (400, "unknown field", json!({"leverage": 5})),
        (409, "not loaded", json!({"model": "other"})),
    ] {
        let (got, answer) = rig.start_with(&more).await;
        let said = answer["message"].as_str().unwrap_or_default();
        assert_eq!(got, status, "{more} {answer}");
        assert!(said.contains(words), "{more} {answer}");
    }
    *rig.feed.lock().expect("feed") = false;
    assert_eq!(rig.start_with(&json!({})).await.0, 409);
    *rig.feed.lock().expect("feed") = true;
    rig.down.store(true, Ordering::Relaxed);
    assert_eq!(rig.start_with(&json!({})).await.0, 409);
    rig.down.store(false, Ordering::Relaxed);
    rig.chat.gone.store(true, Ordering::Relaxed);
    assert_eq!(rig.start_with(&json!({})).await.0, 409);
    rig.chat.gone.store(false, Ordering::Relaxed);
    rig.start(&json!({})).await;
    assert_eq!(rig.start_with(&json!({})).await.0, 409, "one at a time");

    let events = "practice/runs/none/events";
    assert_eq!(rig.ask("GET", events, &json!({})).await.0, 404);
    for (method, path) in [("GET", "status"), ("POST", "start"), ("POST", "stop")] {
        let path = format!("/api/v1/ai/agent/{path}");
        assert_eq!(send(rig.addr, method, &path, &[], &json!({})).await.0, 401);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn its_first_look_waits_for_the_first_price() {
    let dir = signed_in_workspace();
    let rig = host(dir.path()).await;
    rig.now.set(21, 45);
    rig.says("BUY", "It rises.");
    rig.start(&json!({})).await;
    rig.a_while().await;
    assert_eq!(rig.recorded("data_unavailable").await.len(), 0);
    rig.tick(105);
    rig.until("bought", |s| s.position_details.contains_key("ITC"))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_share_without_a_price_is_named_and_not_asked_about() {
    let dir = signed_in_workspace();
    let rig = host(dir.path()).await;
    rig.now.set(21, 45);
    rig.start(&json!({})).await;
    rig.now.set(21, 56);
    rig.until("looked", |s| s.cycle_count == 1).await;
    let lacked = rig.recorded("data_unavailable").await;
    assert_eq!(lacked, [json!({"symbol": "ITC", "lacks": "price"})]);
    assert!(rig.chat.asked.lock().expect("chat").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn expecting_a_fall_it_buys_one_lot_of_a_put() {
    let workspace = signed_in_workspace();
    let rig = host(workspace.path()).await;
    rig.says("FALL", "It closed under its average.");
    rig.start_options(&json!({})).await;
    let state = rig
        .until("bought", |s| s.position_details.contains_key(PUT.1))
        .await;
    let held = &state.position_details[PUT.1];
    assert_eq!((held.action.as_str(), held.quantity), ("BUY", LOT));
    assert_eq!(rig.held(), LOT);
    assert_eq!(state.trade_counts["NIFTY"], 1);
    let sent = rig.recorded("dispatch_result").await;
    assert_eq!(sent[0]["view"], "FALL");
    assert_eq!(sent[0]["index"], "NIFTY");
    let question = rig.chat.asked.lock().expect("chat")[0].messages[1]
        .content
        .clone();
    assert!(question.contains("NIFTY: last price 105"), "{question}");
    let note = rig.asked.lock().expect("model")[0].clone();
    assert!(
        format!("{note:?}").contains("expects NIFTY to fall"),
        "{note:?}"
    );

    // The put's own price is what its stop and target follow.
    rig.now.set(21, 30);
    rig.option_ticks(PUT, 215);
    rig.until("sold at its target", |s| s.position_details.is_empty())
        .await;
    assert_eq!(rig.held(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_opposite_view_sells_the_option_and_buys_no_other_at_once() {
    let workspace = signed_in_workspace();
    let rig = host(workspace.path()).await;
    rig.says("RISE", "Five rising minutes.");
    rig.start_options(&json!({"max_trades_per_symbol": 1}))
        .await;
    rig.until("bought", |s| s.position_details.contains_key(CALL.1))
        .await;
    rig.says("FALL", "It turned.");
    rig.now.set(22, 1);
    rig.option_ticks(CALL, 205);
    rig.option_ticks(PUT, 145);
    rig.until("sold", |s| s.position_details.is_empty()).await;
    rig.now.set(22, 30);
    rig.a_while().await;
    assert_eq!((rig.held(), rig.orders()), (0, 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lot_whose_stop_would_pass_the_days_loss_is_not_bought() {
    let workspace = signed_in_workspace();
    let rig = host(workspace.path()).await;
    rig.says("RISE", "Five rising minutes.");
    // At its stop a lot loses 200 x 20% x 65.
    rig.start_options(&json!({"daily_stop_loss": -2_599.0}))
        .await;
    rig.until("looked", |s| s.cycle_count > 0).await;
    let looks = rig.recorded("cycle_finished").await;
    let order = &looks[0]["actions"]["NIFTY"]["order"];
    assert_eq!(order["status"], "blocked", "{order}");
    let why = order["reason"].as_str().expect("why");
    assert!(
        why.contains("would lose ₹2600, more than the ₹2599 left"),
        "{why}"
    );
    assert_eq!(rig.orders(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_index_whose_candles_stopped_is_not_asked_about() {
    let workspace = signed_in_workspace();
    let rig = host(workspace.path()).await;
    rig.now.set(40, 0);
    rig.says("RISE", "Five rising minutes.");
    rig.start_options(&json!({})).await;
    rig.until("running", |s| s.status == "running").await;
    let mut lacked = Vec::new();
    for _ in 0..20 {
        lacked = rig.recorded("data_unavailable").await;
        if !lacked.is_empty() {
            break;
        }
        rig.a_while().await;
    }
    let wants = json!({"symbol": "NIFTY", "lacks": "candles"});
    assert_eq!(lacked.first(), Some(&wants), "{:#?}", rig.events().await);
    assert!(rig.chat.asked.lock().expect("chat").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_days_options_it_does_not_start() {
    let workspace = signed_in_workspace();
    let rig = host(workspace.path()).await;
    let plan = json!({"trades": "index_options", "symbols": ["SENSEX"], "max_position_size": 1});
    let (status, answer) = rig.start_with(&plan).await;
    assert_eq!(status, 409, "{answer}");
    let why = answer["message"].as_str().expect("why");
    assert!(why.contains("SENSEX options has not come"), "{why}");
}
