//! Schedules, scan alerts, the day's report and the jobs through the running
//! host: the engine is the real one, and a local server stands in for Upstox
//! and NSE's archive.

#[path = "support/feed.rs"]
mod feed;
mod support;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use feed::{TOKEN, rig};
use flinttrade_core::Decimal;
use flinttrade_core::codes::Product;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::listing::ContractTerms;
use flinttrade_core::practice::{PracticeConfig, PracticePosition};
use flinttrade_engine::contracts::ContractListings;
use flinttrade_engine::live::{DecisionModel, Proposal, Verdict};
use flinttrade_engine::market::Exchange;
use flinttrade_engine::{Engine, Market, Services, TickFeed};
use flinttrade_feed::listed::Listed;
use flinttrade_host::automation::{Automation, Parts};
use flinttrade_host::history::History;
use flinttrade_host::link::{AccessToken, AccountRef, FeedCredential};
use flinttrade_host::listed::ListedBook;
use flinttrade_host::prices::hub::Clock;
use flinttrade_host::strategy_runs::StrategyRuns;
use flinttrade_host::{Host, bind_loopback};
use flinttrade_store::strategies::StrategiesDb;
use flinttrade_strategy::code;
use serde_json::{Value, json};
use support::send;
use support::session::{session, signed_in_workspace};
use time::macros::{date, time};
use time::{Date, Duration, Time};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::watch;

const RULES: &str = r#"strategy("Up", candle="5m", holding="overnight")

def on_candle():
    if close > open:
        buy(units=1)
"#;

/// Friday 18 December 2026.
const TODAY: Date = date!(2026 - 12 - 18);
const SCHEDULES: &str = "/api/v1/automation/schedules";
const SCANS: &str = "/v1/scan-alerts";
const JOBS: &str = "/api/v1/cron/jobs";

fn at(time: Time) -> IstDateTime {
    IstDateTime::new(TODAY, time)
}

/// What the outside world does, changed by each test.
#[derive(Clone)]
struct World(Arc<Mutex<IstDateTime>>, Arc<Switches>);

#[derive(Default)]
struct Switches {
    holiday: AtomicBool,
    no_prices: AtomicBool,
    model_down: AtomicBool,
}

impl World {
    fn get(&self) -> IstDateTime {
        *self.0.lock().expect("clock")
    }

    fn set(&self, to: IstDateTime) {
        *self.0.lock().expect("clock") = to;
    }
}

impl Clock for World {
    fn now(&self) -> IstDateTime {
        self.get()
    }
}

impl flinttrade_engine::Clock for World {
    fn now(&self) -> IstDateTime {
        self.get()
    }

    fn monotonic(&self) -> Decimal {
        Decimal::from(self.get().unix_millis() / 1_000)
    }
}

impl Market for World {
    fn session_open(&self, exchange: &str, _symbol: &str, at: IstDateTime) -> bool {
        self.trading_day(exchange, at.date()) == Some(true)
            && (time!(9:15)..time!(15:30)).contains(&at.time())
    }

    fn trading_day(&self, _exchange: &str, on: Date) -> Option<bool> {
        let is_weekend = on.weekday().number_days_from_monday() > 4;
        Some(!is_weekend && !(on == TODAY && self.1.holiday.load(Ordering::Relaxed)))
    }
}

impl TickFeed for World {
    fn subscribe(&self, _: &str, _: &str, _: Option<&str>) -> bool {
        !self.1.no_prices.load(Ordering::Relaxed)
    }
}

impl DecisionModel for World {
    fn admit(&self, proposal: &Proposal) -> Verdict {
        Verdict {
            allow: true,
            reason: String::new(),
            applied_quantity: proposal.quantity,
            max_quantity: None,
        }
    }

    fn is_down(&self) -> bool {
        self.1.model_down.load(Ordering::Relaxed)
    }
}

struct Listing;

impl ContractListings for Listing {
    fn terms(&self, _: &str, _: &str, _: IstDateTime) -> Option<ContractTerms> {
        None
    }

    fn key(&self, _: &str, symbol: &str, _: IstDateTime) -> Option<String> {
        let number: usize = symbol.strip_prefix('S')?.parse().ok()?;
        (number < 60).then(|| key(number))
    }
}

fn isin(number: usize) -> String {
    format!("INE{number:04}01010")
}

fn key(number: usize) -> String {
    format!("NSE_EQ|{}", isin(number))
}

/// Upstox's candles and quotes by key, and NSE's files by name.
#[derive(Default)]
struct Outside {
    days: Mutex<BTreeMap<String, Vec<Value>>>,
    minutes: Mutex<BTreeMap<String, Vec<Value>>>,
    quotes: Mutex<BTreeMap<String, Value>>,
    files: Mutex<BTreeMap<String, String>>,
    /// Asks for patience instead of giving candles.
    busy: AtomicBool,
}

impl Outside {
    fn answer(&self, path: &str) -> (u16, String) {
        let path = path.replace("%7C", "|");
        if let Some(keys) = path.strip_prefix("/v3/market-quote/quotes?instrument_key=") {
            let quotes = self.quotes.lock().expect("quotes");
            let mut data = serde_json::Map::new();
            for key in keys.split(',') {
                if let Some(quote) = quotes.get(key) {
                    data.insert(key.to_owned(), quote.clone());
                }
            }
            return (200, json!({"status": "success", "data": data}).to_string());
        }
        if let Some(rest) = path.strip_prefix("/v3/historical-candle/") {
            if self.busy.load(Ordering::Relaxed) {
                return (429, String::new());
            }
            let is_today = rest.starts_with("intraday/");
            let rest = rest.strip_prefix("intraday/").unwrap_or(rest);
            let mut parts = rest.split('/');
            let key = parts.next().unwrap_or_default();
            let rows = match (parts.next(), is_today) {
                (Some("days"), false) => &self.days,
                (Some("minutes"), true) => &self.minutes,
                _ => return (200, candles(&[])),
            };
            let rows = rows.lock().expect("rows").get(key).cloned();
            return (200, candles(&rows.unwrap_or_default()));
        }
        let name = path.rsplit('/').next().unwrap_or_default();
        let files = self.files.lock().expect("files");
        let found = files.get(name).cloned();
        found.map_or((404, String::new()), |file| (200, file))
    }
}

fn candles(rows: &[Value]) -> String {
    json!({"status": "success", "data": {"candles": rows}}).to_string()
}

async fn serve(outside: Arc<Outside>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut ask = Vec::new();
            while !ask.ends_with(b"\r\n\r\n") {
                if stream.read_buf(&mut ask).await.unwrap_or(0) == 0 {
                    break;
                }
            }
            let ask = String::from_utf8_lossy(&ask).into_owned();
            let path = ask.split(' ').nth(1).unwrap_or_default();
            let (status, body) = outside.answer(path);
            let answer = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(answer.as_bytes()).await;
        }
    });
    format!("http://{addr}")
}

struct Running {
    addr: SocketAddr,
    automation: Automation,
    engine: Arc<Engine>,
    world: World,
    outside: Arc<Outside>,
    prices: feed::Rig,
    strategy: i64,
    _shutdown: watch::Sender<bool>,
}

/// The host at nine in the morning, with the shares S0 to S59. S0 has a
/// future.
async fn host(workspace: &Path) -> Running {
    let strategies = StrategiesDb::open(&workspace.join("strategies.db"));
    let mut strategies = strategies.expect("strategies");
    let kept = strategies.list().expect("list");
    let strategy = kept.first().map_or_else(
        || {
            let rules = code::read(RULES).expect("the strategy");
            strategies.create(&rules, None, 1).expect("saved")
        },
        |kept| kept.id,
    );
    let prices = rig();
    let world = World(
        Arc::new(Mutex::new(at(time!(9:00)))),
        Arc::new(Switches::default()),
    );
    let mut services = Services::new(Box::new(world.clone()));
    services.market = Box::new(world.clone());
    services.contracts = Box::new(Listing);
    services.feed = Box::new(world.clone());
    services.decision = Box::new(world.clone());
    let engine = Arc::new(Engine::new(services, PracticeConfig::default()).expect("engine"));
    let outside = Arc::new(Outside::default());
    let base = serve(Arc::clone(&outside)).await;
    let mut file: Vec<Value> = (0..60)
        .map(|n| {
            json!({"segment": "NSE_EQ", "isin": isin(n), "name": format!("Share {n}"),
                "trading_symbol": format!("S{n}"), "instrument_key": key(n)})
        })
        .collect();
    file.push(json!({
        "segment": "NSE_FO", "instrument_type": "FUT", "instrument_key": "NSE_FO|1",
        "underlying_symbol": "S0", "underlying_key": key(0), "lot_size": 10, "tick_size": 5,
        "expiry": 1_800_000_000_000_i64, "trading_symbol": "S0 FUT",
    }));
    let book = Arc::new(ListedBook::default());
    let listed = Listed::from_upstox(json!(file).to_string().as_bytes()).expect("file");
    book.load(Exchange::Nse, TODAY, listed);
    let clock: Arc<dyn Clock> = Arc::new(world.clone());
    let history = History::new(&base, Arc::clone(&book), Arc::clone(&clock), workspace);
    let history = Arc::new(history.expect("history"));
    let runs = StrategyRuns::new(
        Arc::clone(&engine),
        Arc::clone(&history),
        workspace,
        Arc::clone(&clock),
    );
    let parts = Parts {
        engine: Arc::clone(&engine),
        runs: runs.clone(),
        history,
        book,
        prices: Arc::clone(&prices.service),
        market: Arc::new(world.clone()),
        accounts: None,
        clock,
    };
    let automation = Automation::open(workspace, parts, (&base, &base)).expect("automation");
    let listener = bind_loopback(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (shutdown, receiver) = watch::channel(false);
    let host = Host::alone(None)
        .with_strategy_runs(runs)
        .with_automation(automation.clone());
    tokio::spawn(host.serve(listener, receiver));
    Running {
        addr,
        automation,
        engine,
        world,
        outside,
        prices,
        strategy,
        _shutdown: shutdown,
    }
}

impl Running {
    async fn ask(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let bearer = format!("Bearer {}", session("practice", false, "desk"));
        let headers = [("Authorization", bearer.as_str())];
        send(self.addr, method, path, &headers, body).await
    }

    /// What `path` answers with a success.
    async fn get(&self, path: &str) -> Value {
        let (status, answer) = self.ask("GET", path, &json!({})).await;
        assert_eq!(status, 200, "{answer}");
        answer["data"].clone()
    }

    async fn look(&self, time: Time) {
        self.world.set(at(time));
        self.automation.look().await;
    }

    async fn scan(&self, time: Time) {
        self.world.set(at(time));
        self.automation.scan().await;
    }

    fn schedule(&self, more: &Value) -> Value {
        let mut body = json!({"strategy": self.strategy, "exchange": "NSE", "symbol": "S1",
            "start": "09:20", "stop": "15:10", "close": true});
        for (name, value) in more.as_object().expect("object") {
            body[name] = value.clone();
        }
        body
    }

    async fn add_schedule(&self, more: &Value) -> Value {
        let (status, answer) = self.ask("POST", SCHEDULES, &self.schedule(more)).await;
        assert_eq!(status, 201, "{answer}");
        answer["data"]["schedule"].clone()
    }

    /// The only schedule.
    async fn kept(&self) -> Value {
        self.get(SCHEDULES).await["schedules"][0].clone()
    }

    async fn runs(&self) -> Vec<Value> {
        let data = self.get("/api/v1/strategy-runs").await;
        data["runs"].as_array().expect("runs").clone()
    }

    /// Each notice's title and body, the newest first.
    async fn notices(&self) -> Vec<(String, String)> {
        let data = self.get("/api/v1/automation/notices").await;
        let text = |notice: &Value, name: &str| notice[name].as_str().expect("text").to_owned();
        let all = data["notices"].as_array().expect("notices");
        all.iter()
            .map(|one| (text(one, "title"), text(one, "body")))
            .collect()
    }

    async fn sign_in(&self) {
        let account = AccountRef::parse("upstox/main").expect("account");
        let credential = FeedCredential {
            token: AccessToken::new(TOKEN),
            user: String::new(),
            expires_at: 4_102_444_800,
        };
        *self.prices.link.kept.lock().expect("kept") = Some(vec![(account, credential)]);
        self.prices.service.open_kept().await;
    }

    /// Twenty weekdays at 100 before today, and today's minutes at `now`.
    fn share(&self, number: usize, now: u32) {
        let mut days = Vec::new();
        let mut day = TODAY;
        while days.len() < 20 {
            day -= Duration::DAY;
            if day.weekday().number_days_from_monday() < 5 {
                days.push(json!([
                    format!("{day}T00:00:00+05:30"),
                    100,
                    101,
                    99,
                    100,
                    1000,
                    0
                ]));
            }
        }
        self.outside
            .days
            .lock()
            .expect("days")
            .insert(key(number), days);
        // The newest first.
        let minutes = (15..45).rev().map(|minute| {
            let time = format!("{TODAY}T09:{minute}:00+05:30");
            json!([time, now, now, now, now, 10, 0])
        });
        self.outside
            .minutes
            .lock()
            .expect("minutes")
            .insert(key(number), minutes.collect());
    }

    fn quote(&self, number: usize, last: u32, day: Date) {
        let traded = IstDateTime::new(day, time!(9:40)).unix_millis();
        let quote = json!({
            "instrument_token": key(number), "last_price": last, "prev_close_price": 100,
            "ohlc": {"open": last, "high": last, "low": 90}, "volume": 5000,
            "last_trade_time": traded.to_string(),
        });
        let mut quotes = self.outside.quotes.lock().expect("quotes");
        quotes.insert(key(number), quote);
    }

    async fn add_scan(&self, more: &Value) -> i64 {
        let mut body = json!({
            "name": "Up ten", "enabled": true, "universe": "custom", "symbols": ["S1", "S2"],
            "every_minutes": 5, "cooldown_minutes": 60,
            "conditions": [{"indicator": "gap_up", "operator": "above", "value": 10}],
        });
        for (name, value) in more.as_object().expect("object") {
            body[name] = value.clone();
        }
        let (status, answer) = self.ask("POST", SCANS, &body).await;
        assert_eq!(status, 201, "{answer}");
        answer["data"]["alert"]["id"].as_i64().expect("id")
    }

    async fn scanned(&self, id: i64) -> Value {
        self.get(&format!("{SCANS}/{id}")).await["alert"].clone()
    }
}

// ---- Schedules ----

#[tokio::test(flavor = "multi_thread")]
async fn a_schedule_starts_its_strategy_once_and_stops_it() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    let made = host.add_schedule(&json!({})).await;
    assert_eq!(
        (&made["name"], &made["enabled"]),
        (&json!("Up"), &json!(true))
    );
    host.look(time!(9:19:50)).await;
    assert!(host.runs().await.is_empty());

    host.look(time!(9:20)).await;
    let runs = host.runs().await;
    assert_eq!((runs.len(), &runs[0]["symbol"]), (1, &json!("S1")));
    assert_eq!(host.kept().await["run"], runs[0]["id"]);
    assert_eq!(host.notices().await[0].0, "Up on S1 started");
    host.look(time!(9:20:10)).await;
    assert_eq!(host.runs().await.len(), 1, "once");

    // What it started stops at its time, switched off or not.
    let id = &made["id"];
    let off = format!("{SCHEDULES}/{id}/disable");
    assert_eq!(host.ask("POST", &off, &json!({})).await.0, 200);
    host.look(time!(15:10)).await;
    let run = &host.runs().await[0];
    assert_eq!(
        (&run["state"], &run["reason"]),
        (&json!("stopped"), &json!("user"))
    );
    let kept = host.kept().await;
    assert_eq!(
        (&kept["run"], &kept["last"]["over"]),
        (&Value::Null, &json!(true))
    );
    let notices = host.notices().await;
    assert_eq!(
        (notices.len(), notices[0].0.as_str()),
        (2, "Up on S1 stopped")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_holiday_starts_nothing_and_says_nothing() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    host.add_schedule(&json!({})).await;
    host.world.1.holiday.store(true, Ordering::Relaxed);
    host.look(time!(9:20)).await;
    host.look(time!(11:00)).await;
    assert!(host.runs().await.is_empty());
    assert!(host.notices().await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_warning_nobody_accepted_stops_the_start() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    host.world.1.model_down.store(true, Ordering::Relaxed);
    host.add_schedule(&json!({})).await;
    let accepted = json!({"symbol": "S2", "understood": ["decision_model_down"]});
    host.add_schedule(&accepted).await;
    host.look(time!(9:20)).await;
    let runs = host.runs().await;
    assert_eq!((runs.len(), &runs[0]["symbol"]), (1, &json!("S2")));
    let last = &host.kept().await["last"];
    assert_eq!(
        (&last["started"], &last["reason"]),
        (&json!(false), &json!("decision_model_down"))
    );
    let notices = host.notices().await;
    assert!(
        notices
            .iter()
            .any(|(title, body)| title == "Up on S1 was not started"
                && body.contains("did not accept")),
        "{notices:?}"
    );
    host.look(time!(9:21)).await;
    assert_eq!(host.runs().await.len(), 1, "not tried again that day");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_kill_switch_ended_stays_ended_that_day() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    host.add_schedule(&json!({})).await;
    host.add_schedule(&json!({"symbol": "S2", "start": "10:00"}))
        .await;
    host.look(time!(9:20)).await;
    host.engine
        .with_state(|state| state.kill.switch.activate("test"));
    for _ in 0..200 {
        if host.runs().await[0]["state"] == "stopped" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    host.look(time!(9:21)).await;
    let (title, body) = host.notices().await[0].clone();
    assert_eq!(title, "Up on S1 ended early");
    assert!(body.contains("kill switch"), "{body}");

    // Turned off again, it still keeps schedules quiet until tomorrow.
    host.engine
        .with_state(|state| state.kill = flinttrade_engine::kill::KillState::default());
    host.look(time!(10:00)).await;
    assert_eq!(host.runs().await.len(), 1);
    assert_eq!(host.notices().await[0].0, "Up on S2 was not started");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_starts_nothing_again_and_says_so() {
    let dir = signed_in_workspace();
    let first = host(dir.path()).await;
    first.add_schedule(&json!({})).await;
    first.look(time!(9:20)).await;
    drop(first);

    let host = host(dir.path()).await;
    host.look(time!(9:22)).await;
    assert!(host.runs().await.is_empty());
    let (title, body) = host.notices().await[0].clone();
    assert_eq!(title, "Up on S1 ended early");
    assert!(body.contains("FlintTrade stopped"), "{body}");
    assert_eq!(host.kept().await["last"]["reason"], "restarted");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_waits_a_few_minutes_for_prices() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    host.add_schedule(&json!({})).await;
    host.add_schedule(&json!({"symbol": "S2", "start": "10:00"}))
        .await;
    host.world.1.no_prices.store(true, Ordering::Relaxed);
    host.look(time!(9:20)).await;
    assert_eq!(host.kept().await["waits_for"], "prices_unavailable");
    host.world.1.no_prices.store(false, Ordering::Relaxed);
    host.look(time!(9:25)).await;
    assert_eq!(host.runs().await.len(), 1);

    host.world.1.no_prices.store(true, Ordering::Relaxed);
    host.look(time!(10:09)).await;
    host.look(time!(10:10)).await;
    let (title, body) = host.notices().await[0].clone();
    assert_eq!(title, "Up on S2 was not started");
    assert!(body.contains("Live prices"), "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_changed_while_it_waits_for_prices_still_starts_that_day() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    let id = host.add_schedule(&json!({})).await["id"].clone();
    let path = format!("{SCHEDULES}/{id}");
    host.world.1.no_prices.store(true, Ordering::Relaxed);
    host.look(time!(9:20)).await;
    host.world.set(at(time!(9:22)));
    let changed = host.schedule(&json!({"money": "50000"}));
    assert_eq!(host.ask("PUT", &path, &changed).await.0, 200);
    host.world.1.no_prices.store(false, Ordering::Relaxed);
    host.look(time!(9:23)).await;
    assert_eq!(host.runs().await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_switched_off_while_it_waits_waits_no_more() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    let id = host.add_schedule(&json!({})).await["id"].clone();
    host.world.1.no_prices.store(true, Ordering::Relaxed);
    host.look(time!(9:20)).await;
    for act in ["disable", "enable"] {
        host.world.set(at(time!(9:22)));
        let path = format!("{SCHEDULES}/{id}/{act}");
        let (_, answer) = host.ask("POST", &path, &json!({})).await;
        assert_eq!(answer["data"]["schedule"]["waits_for"], Value::Null);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_left_out_gives_its_own_reason() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    host.add_schedule(&json!({})).await;
    host.world.1.no_prices.store(true, Ordering::Relaxed);
    host.look(time!(9:20)).await;
    host.engine
        .with_state(|state| state.kill.switch.activate("test"));
    host.look(time!(9:23)).await;
    let (title, body) = host.notices().await[0].clone();
    assert_eq!(title, "Up on S1 was not started");
    assert!(body.contains("kill switch"), "{body}");
    assert_eq!(host.kept().await["last"]["reason"], "kill_switch_active");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kill_switch_turned_off_before_the_open_keeps_nothing_back() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    host.add_schedule(&json!({})).await;
    let yesterday = IstDateTime::new(TODAY - Duration::DAY, time!(14:00));
    host.world.set(yesterday);
    host.engine
        .with_state(|state| state.kill.switch.activate("test"));
    host.automation.look().await;
    host.look(time!(0:01)).await;
    host.engine
        .with_state(|state| state.kill = flinttrade_engine::kill::KillState::default());
    host.look(time!(9:20)).await;
    assert_eq!(host.runs().await.len(), 1, "{:?}", host.notices().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_that_failed_on_a_share_still_starts_on_another() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    host.outside.busy.store(true, Ordering::Relaxed);
    host.add_schedule(&json!({})).await;
    host.add_schedule(&json!({"symbol": "S2", "start": "10:00"}))
        .await;
    host.look(time!(9:20)).await;
    for _ in 0..500 {
        if host.runs().await[0]["state"] == "failed" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    host.look(time!(9:21)).await;
    assert_eq!(host.notices().await[0].0, "Up on S1 ended early");
    host.look(time!(10:00)).await;
    assert_eq!(host.notices().await[0].0, "Up on S2 started");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_late_start_is_told_and_not_made() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    host.add_schedule(&json!({})).await;
    host.look(time!(11:00)).await;
    assert!(host.runs().await.is_empty());
    assert!(
        host.notices().await[0]
            .1
            .contains("not running at the start time")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_schedule_is_checked_changed_and_deleted() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    let id = host.add_schedule(&json!({})).await["id"].clone();
    for (more, status) in [
        (json!({}), 409),
        (json!({"symbol": "S2", "start": "16:00"}), 400),
        (json!({"symbol": "S2", "strategy": 99}), 400),
        (json!({"symbol": "NOSUCH"}), 400),
        (json!({"symbol": "S2", "understood": ["anything"]}), 400),
    ] {
        let (got, answer) = host.ask("POST", SCHEDULES, &host.schedule(&more)).await;
        assert_eq!(got, status, "{more}: {answer}");
        assert!(answer["message"].is_string(), "{answer}");
    }
    let one = format!("{SCHEDULES}/{id}");
    let (status, answer) = host
        .ask("PUT", &one, &host.schedule(&json!({"days": ["mon"]})))
        .await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["data"]["schedule"]["days"], json!(["mon"]));
    host.look(time!(9:20)).await;
    assert!(host.runs().await.is_empty(), "a Friday");

    host.world.set(at(time!(9:30)));
    let body = host.schedule(&json!({"start": "09:40"}));
    assert_eq!(host.ask("PUT", &one, &body).await.0, 200);
    host.look(time!(9:40)).await;
    assert_eq!(host.ask("DELETE", &one, &json!({})).await.0, 409, "at work");
    assert_eq!(host.ask("PUT", &one, &body).await.0, 409, "at work");
    host.look(time!(15:10)).await;
    assert_eq!(host.ask("DELETE", &one, &json!({})).await.0, 200);
    assert_eq!(host.ask("DELETE", &one, &json!({})).await.0, 404);
    assert_eq!(
        send(host.addr, "GET", SCHEDULES, &[], &json!({})).await.0,
        401
    );
}

// ---- Scan alerts ----

#[tokio::test(flavor = "multi_thread")]
async fn a_scan_tells_of_a_match_once_until_it_has_been_quiet() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    host.share(1, 112);
    host.share(2, 103);
    let id = host.add_scan(&json!({})).await;
    host.scan(time!(9:10)).await;
    assert_eq!(host.scanned(id).await["last_run_ms"], Value::Null, "closed");

    host.scan(time!(9:45)).await;
    let shown = host.scanned(id).await;
    assert_eq!(shown["problem"], Value::Null, "{shown}");
    assert_eq!(
        (&shown["checked"], &shown["matched"]),
        (&json!(2), &json!(1))
    );
    let told = vec![(
        "Scan alert: Up ten".to_owned(),
        "1 new match at 09:45 IST: S1 ₹112.00 (+12.00%).".to_owned(),
    )];
    assert_eq!(host.notices().await, told);

    host.scan(time!(9:47)).await;
    host.scan(time!(9:50)).await;
    assert_eq!(host.notices().await.len(), 1, "still quiet about it");
    host.scan(time!(10:46)).await;
    assert_eq!(host.notices().await.len(), 2);
    let jobs = host.get(JOBS).await;
    assert_eq!(jobs["jobs"][0]["run_count"], 3, "{jobs}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_signed_in_broker_gives_the_day_so_far() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    host.sign_in().await;
    for number in 1..4 {
        host.share(number, 100);
    }
    host.quote(1, 120, TODAY);
    // Not traded today: yesterday's move is no news.
    host.quote(2, 150, TODAY - Duration::DAY);
    let symbols = json!({"symbols": ["S1", "S2", "S3", "GONE"]});
    let id = host.add_scan(&symbols).await;
    host.scan(time!(9:45)).await;
    let shown = host.scanned(id).await;
    assert_eq!(
        (&shown["checked"], &shown["matched"]),
        (&json!(1), &json!(1))
    );
    assert_eq!(shown["problem"], "Not listed on NSE: GONE.");
    let jobs = host.get(JOBS).await;
    assert_eq!(jobs["jobs"][0]["error_count"], 0, "the run was made");
    assert!(host.notices().await[0].1.contains("S1 ₹120.00 (+20.00%)"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_scan_runs_at_the_next_look() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    host.share(1, 105);
    let id = host
        .add_scan(&json!({"symbols": ["S1"], "every_minutes": 60}))
        .await;
    host.scan(time!(9:45)).await;
    assert_eq!(host.scanned(id).await["matched"], 0);
    host.scan(time!(9:46)).await;
    let jobs = host.get(JOBS).await;
    assert_eq!(jobs["jobs"][0]["run_count"], 1, "not due");

    let change = json!({"conditions":
        [{"indicator": "gap_up", "operator": "above", "value": 4}]});
    let path = format!("{SCANS}/{id}");
    assert_eq!(host.ask("PUT", &path, &change).await.0, 200);
    host.scan(time!(9:47)).await;
    assert_eq!(host.scanned(id).await["matched"], 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_busy_source_holds_up_a_scan_once_and_not_for_each_share() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    host.outside.busy.store(true, Ordering::Relaxed);
    let symbols: Vec<String> = (1..11).map(|n| format!("S{n}")).collect();
    let id = host.add_scan(&json!({"symbols": symbols})).await;
    let began = std::time::Instant::now();
    host.scan(time!(9:45)).await;
    assert!(began.elapsed().as_secs() < 40, "{:?}", began.elapsed());
    let shown = host.scanned(id).await;
    let problem = shown["problem"].as_str().expect("told");
    assert!(problem.contains("Too many prices"), "{problem}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_index_with_a_few_shares_more_than_its_name_says_is_scanned() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    let rows: Vec<String> = (1..52)
        .map(|n| format!("Share {n},Things,S{n},EQ,{}", isin(n)))
        .collect();
    let file = format!(
        "Company Name,Industry,Symbol,Series,ISIN Code\n{}",
        rows.join("\n")
    );
    let name = "ind_nifty50list.csv".to_owned();
    host.outside.files.lock().expect("files").insert(name, file);
    let more = json!({"universe": "nifty50", "symbols": [], "timeframe": "5m"});
    let id = host.add_scan(&more).await;
    host.scan(time!(9:45)).await;
    assert_eq!(host.scanned(id).await["problem"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_index_is_scanned_by_nses_own_list() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    let id = host
        .add_scan(&json!({"universe": "nifty50", "symbols": []}))
        .await;
    host.scan(time!(9:45)).await;
    let problem = host.scanned(id).await["problem"].clone();
    assert!(
        problem
            .as_str()
            .is_some_and(|text| text.contains("NSE's list")),
        "{problem}"
    );

    let rows: Vec<String> = (1..6)
        .map(|n| format!("Share {n},Things,S{n},EQ,{}", isin(n)))
        .collect();
    let file = format!(
        "Company Name,Industry,Symbol,Series,ISIN Code\n{}",
        rows.join("\n")
    );
    let name = "ind_nifty50list.csv".to_owned();
    host.outside.files.lock().expect("files").insert(name, file);
    for number in 1..7 {
        host.share(number, 112);
    }
    host.scan(time!(9:50)).await;
    let shown = host.scanned(id).await;
    assert_eq!(
        (&shown["checked"], &shown["matched"]),
        (&json!(5), &json!(5)),
        "{shown}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn shorter_candles_are_scanned_and_kept_to_a_short_list() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    host.share(1, 112);
    let conditions = json!([{"indicator": "volume_spike", "operator": "above", "value": 0.5,
        "params": {"avg_period": 3}}]);
    let more = json!({"timeframe": "5m", "symbols": ["S1", "S2"], "conditions": conditions});
    let id = host.add_scan(&more).await;
    host.scan(time!(9:45)).await;
    let shown = host.scanned(id).await;
    assert_eq!(
        (&shown["checked"], &shown["matched"]),
        (&json!(1), &json!(1)),
        "{shown}"
    );

    for (change, word) in [
        (json!({"universe": "nifty200", "symbols": []}), "50 shares"),
        (json!({"timeframe": "7m"}), "Candles must be"),
        (json!({"every_minutes": 1}), "every"),
    ] {
        let path = format!("{SCANS}/{id}");
        let (status, answer) = host.ask("PUT", &path, &change).await;
        assert_eq!(status, 400, "{answer}");
        let message = answer["message"].as_str().expect("message").to_lowercase();
        assert!(message.contains(&word.to_lowercase()), "{message}");
        assert!(answer["errors"].is_array());
    }
    let path = format!("{SCANS}/{id}");
    assert_eq!(host.ask("DELETE", &path, &json!({})).await.0, 200);
    let (status, answer) = host.ask("GET", &path, &json!({})).await;
    assert_eq!(
        (status, &answer["message"]),
        (404, &json!(format!("Scan alert {id} not found.")))
    );
}

// ---- The report, the warnings and the jobs ----

/// The Practice account Python left in the store's tests: it traded on
/// Monday 21 December 2026.
fn with_practice(root: &Path) {
    let kept =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../store/tests/fixtures/practice/state.sqlite");
    std::fs::create_dir_all(root.join("sandbox")).expect("folder");
    std::fs::copy(kept, root.join("sandbox/state.sqlite")).expect("copy");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_report_is_told_once_after_the_close() {
    let dir = signed_in_workspace();
    with_practice(dir.path());
    let host = host(dir.path()).await;
    host.look(time!(15:45)).await;
    assert!(host.notices().await.is_empty(), "nothing was traded");

    let monday = |time| IstDateTime::new(date!(2026 - 12 - 21), time);
    host.world.set(monday(time!(15:44)));
    host.automation.look().await;
    assert!(host.notices().await.is_empty());
    host.world.set(monday(time!(15:45)));
    host.automation.look().await;
    host.automation.look().await;
    let notices = host.notices().await;
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].0.contains("21 Dec"), "{notices:?}");

    let report = host.get("/api/v1/automation/report?day=2026-12-21").await;
    let side = &report["sides"][0];
    assert_eq!(
        (&side["account"], &side["fills"]),
        (&json!("practice"), &json!(6)),
        "{report}"
    );
    assert_eq!(side["trades"], 1);
    assert_eq!(
        side["charges"],
        Value::Null,
        "one fill's charges are not known"
    );
    let (status, _) = host
        .ask("GET", "/api/v1/automation/report?day=monday", &json!({}))
        .await;
    assert_eq!(status, 400);
}

/// Moves the account's fills of 21 December to `time` that day.
fn traded_at(root: &Path, time: Time) {
    let at = IstDateTime::new(date!(2026 - 12 - 21), time);
    #[allow(clippy::cast_precision_loss)]
    let seconds = (at.unix_millis() / 1_000) as f64;
    rusqlite::Connection::open(root.join("sandbox/state.sqlite"))
        .and_then(|db| db.execute("UPDATE trades SET traded_at = ?1", [seconds]))
        .expect("moved");
}

#[tokio::test(flavor = "multi_thread")]
async fn evening_trades_are_told_at_night() {
    let dir = signed_in_workspace();
    with_practice(dir.path());
    let host = host(dir.path()).await;
    let look = async |time| {
        host.world
            .set(IstDateTime::new(date!(2026 - 12 - 21), time));
        host.automation.look().await;
        host.notices().await.len()
    };
    traded_at(dir.path(), time!(19:30));
    assert_eq!(look(time!(15:45)).await, 1);
    assert_eq!(look(time!(23:57)).await, 1);
    assert_eq!(look(time!(23:58)).await, 2);
    assert_eq!(look(time!(23:59)).await, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_day_without_evening_trades_is_told_once_also_by_the_next_morning() {
    let dir = signed_in_workspace();
    with_practice(dir.path());
    traded_at(dir.path(), time!(10:30));
    let host = host(dir.path()).await;
    for (day, time) in [
        (date!(2026 - 12 - 22), time!(8:00)),
        (date!(2026 - 12 - 22), time!(8:01)),
    ] {
        host.world.set(IstDateTime::new(day, time));
        host.automation.look().await;
        assert_eq!(host.notices().await.len(), 1);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_report_that_could_not_be_read_is_tried_again() {
    let dir = signed_in_workspace();
    std::fs::create_dir_all(dir.path().join("sandbox")).expect("folder");
    std::fs::write(dir.path().join("sandbox/state.sqlite"), "not a database").expect("written");
    let host = host(dir.path()).await;
    let day = date!(2026 - 12 - 21);
    for time in [time!(15:45), time!(15:45:10)] {
        host.world.set(IstDateTime::new(day, time));
        host.automation.look().await;
    }
    let job = host.get(JOBS).await["jobs"][1].clone();
    assert_eq!(job["error_count"], 1, "counted once: {job}");
    assert!(job["problem"].is_string(), "{job}");
    std::fs::remove_file(dir.path().join("sandbox/state.sqlite")).expect("removed");
    with_practice(dir.path());
    host.world.set(IstDateTime::new(day, time!(15:46)));
    host.automation.look().await;
    assert_eq!(host.notices().await.len(), 1);
    let job = host.get(JOBS).await["jobs"][1].clone();
    assert_eq!(job["problem"], Value::Null, "{job}");
}

fn held(symbol: &str, product: Product, units: i64) -> PracticePosition {
    PracticePosition {
        symbol: symbol.to_owned(),
        exchange: "NSE".to_owned(),
        product,
        net_qty: units,
        avg_price: Decimal::ONE_HUNDRED,
        buy_qty: units.unsigned_abs(),
        buy_value: Decimal::ONE_HUNDRED,
        sell_qty: 0,
        sell_value: Decimal::ZERO,
        realised_pnl: Decimal::ZERO,
        unrealised_pnl: Decimal::ZERO,
        price_source: None,
        last_mark: None,
        unit_margin: None,
        updated_at: at(time!(9:30)),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn intraday_positions_are_warned_of_before_they_are_closed() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    host.engine.with_state(|state| {
        let positions = &mut state.practice.book.positions;
        positions.push(held("S1", Product::Mis, 5));
        positions.push(held("S2", Product::Mis, 0));
        positions.push(held("S3", Product::Cnc, 5));
    });
    host.look(time!(15:09)).await;
    assert!(host.notices().await.is_empty());
    host.look(time!(15:10)).await;
    host.look(time!(15:10:10)).await;
    let told = (
        "Practice closes your intraday positions at 15:20".to_owned(),
        "S1.".to_owned(),
    );
    assert_eq!(host.notices().await, vec![told]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paused_job_waits_and_is_kept_paused() {
    let dir = signed_in_workspace();
    let first = host(dir.path()).await;
    let pause = format!("{JOBS}/scan_alert_job/pause");
    let (status, answer) = first.ask("POST", &pause, &json!({})).await;
    assert_eq!(status, 200, "{answer}");
    let unknown = format!("{JOBS}/other/pause");
    assert_eq!(first.ask("POST", &unknown, &json!({})).await.0, 404);
    drop(first);

    let host = host(dir.path()).await;
    assert_eq!(host.get(JOBS).await["jobs"][0]["status"], "PAUSED");
    host.share(1, 112);
    host.share(2, 112);
    let id = host.add_scan(&json!({})).await;
    host.scan(time!(9:45)).await;
    assert_eq!(host.scanned(id).await["last_run_ms"], Value::Null);
    let resume = format!("{JOBS}/scan_alert_job/resume");
    assert_eq!(host.ask("POST", &resume, &json!({})).await.0, 200);
    host.scan(time!(9:46)).await;
    assert_eq!(host.scanned(id).await["matched"], 2);
}
