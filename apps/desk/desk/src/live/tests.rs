//! The live feed without a network: frames built from flinttrade-feed's
//! proto types, a fake engine, a fake transport and a fake clock.

use std::collections::{BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::decode::{Frame, decode_frame};
use flinttrade_feed::price::Ticks;
use flinttrade_feed::proto::{Feed, FeedResponse, Ltpc, RequestMode, Type, feed::FeedUnion};
use flinttrade_view::engine::{FeedInstruments, VaultAccounts};
use flinttrade_view::model::Feed as FeedWord;
use prost::Message as _;
use time::{Date, Month, Time};
use zeroize::Zeroizing;

use super::book::{KeyBook, tests::engine_answer};
use super::prices::{LivePrices, STALE_AFTER, feed_word};
use super::source::{
    ACCOUNTS_STEP, Account, Accounts, Connection, Control, Ended, EngineFailure, EngineSide, Event,
    Incoming, OpenError, Pilot, Stage, Transport, Wake, closed_wait, next_backoff, run,
};
use super::{ended_notice, pick_account, stage_notice};
use crate::instrument::Instrument;

const INDEX: &str = "NSE_INDEX|Nifty 50";
const FUTURE: &str = "NSE_FO|49229";
const CALL_26000: &str = "NSE_FO|50112";
const PUT_25950: &str = "NSE_FO|50111";

fn d(text: &str) -> Decimal {
    text.parse().expect("decimal")
}

/// Monday 14 December 2026 at `h:m:s` IST.
fn at(h: u8, m: u8, s: u8) -> IstDateTime {
    on(14, h, m, s)
}

fn on(day: u8, h: u8, m: u8, s: u8) -> IstDateTime {
    IstDateTime::new(
        Date::from_calendar_date(2026, Month::December, day).expect("day"),
        Time::from_hms(h, m, s).expect("time"),
    )
}

fn ltpc(ltp: f64, traded: IstDateTime, cp: f64) -> Feed {
    Feed {
        feed_union: Some(FeedUnion::Ltpc(Ltpc {
            ltp,
            ltt: traded.unix_millis(),
            ltq: 75,
            cp,
            iep: None,
            cts_vwap: None,
        })),
        request_mode: RequestMode::Ltpc as i32,
    }
}

/// One encoded frame, as Upstox sends it.
fn bytes(kind: Type, sent: IstDateTime, feeds: &[(&str, Feed)]) -> Vec<u8> {
    FeedResponse {
        r#type: kind as i32,
        feeds: feeds
            .iter()
            .map(|(key, feed)| ((*key).to_owned(), feed.clone()))
            .collect(),
        current_ts: sent.unix_millis(),
        market_info: None,
    }
    .encode_to_vec()
}

fn ticks() -> Ticks {
    let mut ticks = Ticks::nse_fno();
    ticks
        .set(INDEX, flinttrade_feed::price::INDEX_TICK)
        .expect("tick");
    ticks
}

fn frame(kind: Type, sent: IstDateTime, feeds: &[(&str, Feed)]) -> Frame {
    decode_frame(&bytes(kind, sent, feeds), &ticks())
        .expect("decodes")
        .expect("a frame")
}

fn live() -> LivePrices {
    let mut live = LivePrices::default();
    live.set_book(KeyBook::from_engine(&engine_answer()));
    live
}

#[test]
fn a_snapshot_gives_exact_prices_and_previous_closes() {
    let mut live = live();
    assert!(!live.has_prices());
    let snapshot = frame(
        Type::InitialFeed,
        at(10, 0, 0),
        &[
            (INDEX, ltpc(26_010.4, at(9, 59, 59), 25_901.15)),
            (FUTURE, ltpc(26_102.35, at(9, 59, 58), 25_990.0)),
            (CALL_26000, ltpc(181.1, at(9, 59, 57), 166.05)),
            // A key the desk did not ask for is ignored.
            ("NSE_FO|1", ltpc(1.0, at(9, 59, 57), 1.0)),
        ],
    );
    live.apply(&snapshot, at(10, 0, 0));
    assert!(live.has_prices());
    let future = live.live_quote(Instrument::Future).expect("future");
    assert_eq!(future.last, d("26102.35"));
    assert_eq!(future.prev_close, Some(d("25990")));
    let call = live
        .quote(Instrument::Call { strike: 26_000 })
        .expect("call");
    assert_eq!(call.last, d("181.10"));
    assert_eq!(call.change(), Some(d("15.05")));
    assert_eq!(call.change_pct(), Some(d("9.06")));
    assert_eq!(live.index().expect("index").last, d("26010.40"));
    // No price yet for a strike nobody sent, and none for a test stock.
    assert_eq!(live.quote(Instrument::Put { strike: 25_950 }), None);
    assert_eq!(live.quote(Instrument::Stock { index: 0 }), None);
    // At the money on the 50-point grid, from the future.
    assert_eq!(live.atm_strike(), Some(26_100));
    // A snapshot only sets where the volume starts: no candle yet.
    let series = live.series(Instrument::Future).expect("series");
    assert!(series.candles.is_empty());
    assert!((series.last - 26_102.35).abs() < 1e-9);
}

#[test]
fn live_frames_build_one_minute_candles_for_the_chart() {
    let mut live = live();
    let mut tick = |price: f64, when: IstDateTime| {
        let update = frame(
            Type::LiveFeed,
            when,
            &[(FUTURE, ltpc(price, when, 25_990.0))],
        );
        live.apply(&update, when);
    };
    tick(26_100.05, at(10, 0, 5));
    tick(26_110.0, at(10, 0, 30));
    tick(26_095.5, at(10, 0, 59));
    tick(26_101.0, at(10, 1, 2));
    let series = live.series(Instrument::Future).expect("series");
    // The closed minute and the one being built.
    assert_eq!(series.candles.len(), 2);
    let first = series.candles[0];
    assert_eq!(first.time, at(10, 0, 0));
    assert!((first.open - 26_100.05).abs() < 1e-9);
    assert!((first.high - 26_110.0).abs() < 1e-9);
    assert!((first.low - 26_095.5).abs() < 1e-9);
    assert!((first.close - 26_095.5).abs() < 1e-9);
    assert_eq!(series.candles[1].time, at(10, 1, 0));
    assert_eq!(series.bar_seconds, 60);
    // The building minute closes on the clock as well.
    live.close_through(at(10, 2, 0));
    assert_eq!(
        live.series(Instrument::Future)
            .expect("series")
            .candles
            .len(),
        2
    );
    // Prices before the open make no candle.
    let mut early = self::live();
    let before = frame(
        Type::LiveFeed,
        at(9, 0, 0),
        &[(FUTURE, ltpc(26_000.0, at(9, 0, 0), 25_990.0))],
    );
    early.apply(&before, at(9, 0, 0));
    assert!(
        early
            .series(Instrument::Future)
            .expect("series")
            .candles
            .is_empty()
    );
    assert_eq!(
        early.live_quote(Instrument::Future).map(|q| q.last),
        Some(d("26000"))
    );
}

#[test]
fn a_new_days_book_drops_options_it_no_longer_lists() {
    let mut live = live();
    let snapshot = frame(
        Type::InitialFeed,
        at(10, 0, 0),
        &[
            (FUTURE, ltpc(26_102.35, at(9, 59, 58), 25_990.0)),
            (PUT_25950, ltpc(40.0, at(9, 59, 57), 41.0)),
        ],
    );
    live.apply(&snapshot, at(10, 0, 0));
    let mut next = engine_answer();
    next.options.contracts.retain(|c| c.strike != "25950");
    live.set_book(KeyBook::from_engine(&next));
    assert!(live.quote(Instrument::Future).is_some());
    assert_eq!(live.quote(Instrument::Put { strike: 25_950 }), None);
}

#[test]
fn the_top_bar_says_live_stale_last_or_none() {
    let now = at(10, 0, 0);
    let recent = Some(at(9, 59, 50));
    let old = Some(at(9, 58, 0));
    assert_eq!(
        feed_word(None, None, false, now, true),
        FeedWord::NotConnected
    );
    assert_eq!(
        feed_word(Some(Stage::Streaming), recent, true, now, true),
        FeedWord::Live
    );
    assert_eq!(
        feed_word(Some(Stage::Streaming), old, true, now, true),
        FeedWord::Stale
    );
    assert!(STALE_AFTER < Duration::from_secs(120));
    assert_eq!(
        feed_word(Some(Stage::Retrying), recent, true, now, true),
        FeedWord::Stale
    );
    assert_eq!(
        feed_word(Some(Stage::Connecting), None, false, now, true),
        FeedWord::NotConnected
    );
    // After the close the last prices stay, never read as stale.
    assert_eq!(
        feed_word(Some(Stage::Closed), old, true, at(16, 0, 0), false),
        FeedWord::Closed
    );
    assert_eq!(
        feed_word(Some(Stage::Streaming), old, true, at(16, 0, 0), false),
        FeedWord::Closed
    );
    // Stopped for a sign-in with prices kept: stale in the session.
    assert_eq!(feed_word(None, old, true, now, true), FeedWord::Stale);
    assert_eq!(
        feed_word(Some(Stage::OtherBrokerOnly), None, false, now, true),
        FeedWord::NotConnected
    );
}

fn accounts(json: serde_json::Value) -> VaultAccounts {
    serde_json::from_value(json).expect("accounts")
}

#[test]
fn the_primary_upstox_account_with_a_session_is_read() {
    let now = at(10, 0, 0);
    let later = now.unix_millis() / 1000 + 3_600;
    let earlier = now.unix_millis() / 1000 - 60;
    let read = pick_account(
        &accounts(serde_json::json!({"accounts": [
            {"adapter_id": "dhan", "account_id": "D1", "has_session": true},
            {"adapter_id": "upstox", "account_id": "U1", "has_session": true, "expires_at": later},
            {"adapter_id": "upstox", "account_id": "U2", "has_session": true, "is_primary": true,
             "expires_at": later},
        ]})),
        now,
    );
    assert_eq!(
        read,
        Accounts::Upstox(Account {
            adapter: "upstox".to_owned(),
            account: "U2".to_owned(),
            session: Some(later.to_string()),
        })
    );
    // Signed out, past its end, or waiting for a fresh sign-in.
    for upstox in [
        serde_json::json!({"adapter_id": "upstox", "account_id": "U1", "has_session": false}),
        serde_json::json!({"adapter_id": "upstox", "account_id": "U1", "has_session": true,
                           "expires_at": earlier}),
        serde_json::json!({"adapter_id": "upstox", "account_id": "U1", "has_session": true,
                           "needs_relogin": true}),
    ] {
        assert_eq!(
            pick_account(&accounts(serde_json::json!({"accounts": [upstox]})), now),
            Accounts::UpstoxSignedOut
        );
    }
    assert_eq!(
        pick_account(
            &accounts(serde_json::json!({"accounts": [
                {"adapter_id": "dhan", "account_id": "D1", "has_session": true}
            ]})),
            now
        ),
        Accounts::OtherBrokerOnly
    );
    assert_eq!(
        pick_account(&accounts(serde_json::json!({"accounts": []})), now),
        Accounts::NoBroker
    );
}

#[test]
fn notices_say_what_to_do_in_plain_words() {
    use flinttrade_view::words::prices as w;
    let other = stage_notice(Some(Stage::Connecting), Stage::OtherBrokerOnly).expect("notice");
    assert_eq!(other.body, w::UPSTOX_ONLY);
    // Said once, not on every look.
    assert!(stage_notice(Some(Stage::OtherBrokerOnly), Stage::OtherBrokerOnly).is_none());
    assert!(stage_notice(Some(Stage::Streaming), Stage::Retrying).is_some());
    assert!(stage_notice(Some(Stage::Connecting), Stage::Retrying).is_none());
    assert_eq!(
        ended_notice(Ended::SignInAgain).expect("notice").body,
        w::SIGN_IN_AGAIN
    );
    assert!(ended_notice(Ended::EngineGone).is_none());
}

#[test]
fn backoff_doubles_to_a_minute_and_closed_waits_reach_the_open() {
    let mut wait = None;
    let mut seen = Vec::new();
    for _ in 0..8 {
        let next = next_backoff(wait);
        seen.push(next.as_secs());
        wait = Some(next);
    }
    assert_eq!(seen, [1, 2, 4, 8, 16, 32, 60, 60]);
    // Ten minutes before the open: wait ten minutes.
    assert_eq!(closed_wait(at(9, 5, 0)), Duration::from_secs(10 * 60));
    // Saturday night: at most half an hour at a time.
    assert_eq!(closed_wait(on(19, 22, 0, 0)), Duration::from_secs(30 * 60));
}

// The state machine, with fakes.

#[derive(Default)]
struct Calls {
    accounts: usize,
    instruments: usize,
    addresses: Vec<String>,
    opened: Vec<String>,
    sent: Vec<String>,
    closed: usize,
}

type Shared = Arc<Mutex<Calls>>;

struct FakeEngine {
    calls: Shared,
    accounts: VecDeque<Result<Accounts, EngineFailure>>,
}

fn upstox(session: &str) -> Accounts {
    Accounts::Upstox(Account {
        adapter: "upstox".to_owned(),
        account: "U1".to_owned(),
        session: Some(session.to_owned()),
    })
}

impl EngineSide for FakeEngine {
    fn accounts(&mut self) -> Result<Accounts, EngineFailure> {
        let mut calls = self.calls.lock().expect("calls");
        calls.accounts += 1;
        // The last answer repeats.
        if self.accounts.len() > 1 {
            self.accounts.pop_front().expect("answer")
        } else {
            self.accounts.front().cloned().expect("answer")
        }
    }

    fn instruments(&mut self, _: &Account) -> Result<FeedInstruments, EngineFailure> {
        self.calls.lock().expect("calls").instruments += 1;
        Ok(engine_answer())
    }

    fn address(&mut self, _: &Account) -> Result<Zeroizing<String>, EngineFailure> {
        let mut calls = self.calls.lock().expect("calls");
        let address = format!(
            "wss://feed.example.invalid/feeds?code=one-time-{}",
            calls.addresses.len() + 1
        );
        calls.addresses.push(address.clone());
        Ok(Zeroizing::new(address))
    }
}

struct FakeConn {
    calls: Shared,
    incoming: VecDeque<Incoming>,
}

impl Connection for FakeConn {
    fn send(&mut self, frame: Vec<u8>) -> std::io::Result<()> {
        let text = String::from_utf8(frame).expect("json");
        self.calls.lock().expect("calls").sent.push(text);
        Ok(())
    }

    fn next(&mut self, _: Duration) -> Incoming {
        self.incoming.pop_front().unwrap_or(Incoming::Quiet)
    }

    fn close(&mut self) {
        self.calls.lock().expect("calls").closed += 1;
    }
}

struct FakeTransport {
    calls: Shared,
    opens: VecDeque<Result<Vec<Incoming>, OpenError>>,
}

impl Transport for FakeTransport {
    type Conn = FakeConn;

    fn open(&mut self, address: &str) -> Result<FakeConn, OpenError> {
        self.calls
            .lock()
            .expect("calls")
            .opened
            .push(address.to_owned());
        let incoming = self.opens.pop_front().unwrap_or(Err(OpenError::NoAnswer))?;
        Ok(FakeConn {
            calls: self.calls.clone(),
            incoming: incoming.into(),
        })
    }
}

/// The clock moves a second each time the feed looks for orders, and by
/// the wait itself each time it waits. Orders arrive at given looks.
struct FakePilot {
    now: IstDateTime,
    looks: usize,
    orders: VecDeque<(usize, Control)>,
    waits: Vec<Duration>,
    max_waits: usize,
    events: Vec<Event>,
}

impl FakePilot {
    fn new(now: IstDateTime) -> Self {
        Self {
            now,
            looks: 0,
            orders: VecDeque::new(),
            waits: Vec::new(),
            max_waits: 6,
            events: Vec::new(),
        }
    }

    fn stop_at(mut self, look: usize) -> Self {
        self.orders.push_back((look, Control::Stop));
        self
    }

    fn advance(&mut self, by: Duration) {
        self.now = IstDateTime::from_offset(
            self.now.as_offset() + time::Duration::seconds(by.as_secs().cast_signed()),
        );
    }

    fn stages(&self) -> Vec<Stage> {
        self.events
            .iter()
            .filter_map(|e| match e {
                Event::Stage(stage) => Some(*stage),
                _ => None,
            })
            .collect()
    }

    fn frames(&self) -> usize {
        self.events
            .iter()
            .filter(|e| matches!(e, Event::Frame(..)))
            .count()
    }

    fn ended(&self) -> Vec<Ended> {
        self.events
            .iter()
            .filter_map(|e| match e {
                Event::Ended(why) => Some(*why),
                _ => None,
            })
            .collect()
    }
}

impl Pilot for FakePilot {
    fn now(&self) -> IstDateTime {
        self.now
    }

    fn wait(&mut self, wait: Duration) -> Wake {
        self.waits.push(wait);
        self.advance(wait);
        if self.waits.len() > self.max_waits {
            return Wake::Gone;
        }
        Wake::Timeout
    }

    fn poll(&mut self) -> Option<Control> {
        self.looks += 1;
        self.advance(Duration::from_secs(1));
        match self.orders.front() {
            Some((look, _)) if *look <= self.looks => self.orders.pop_front().map(|(_, c)| c),
            _ => None,
        }
    }

    fn emit(&mut self, event: Event) {
        self.events.push(event);
    }
}

fn snapshot_bytes() -> Vec<u8> {
    bytes(
        Type::InitialFeed,
        at(10, 0, 0),
        &[
            (INDEX, ltpc(26_010.4, at(9, 59, 59), 25_901.15)),
            (FUTURE, ltpc(26_102.35, at(9, 59, 58), 25_990.0)),
        ],
    )
}

fn feed(
    accounts: Vec<Result<Accounts, EngineFailure>>,
    opens: Vec<Result<Vec<Incoming>, OpenError>>,
) -> (Shared, FakeEngine, FakeTransport) {
    let calls: Shared = Arc::default();
    let engine = FakeEngine {
        calls: calls.clone(),
        accounts: accounts.into(),
    };
    let transport = FakeTransport {
        calls: calls.clone(),
        opens: opens.into(),
    };
    (calls, engine, transport)
}

fn watching() -> BTreeSet<Instrument> {
    [Instrument::Future, Instrument::Call { strike: 26_000 }]
        .into_iter()
        .collect()
}

#[test]
fn it_connects_subscribes_reads_and_closes_when_practice_ends() {
    let (calls, engine, transport) = feed(
        vec![Ok(upstox("s1"))],
        vec![Ok(vec![Incoming::Frame(snapshot_bytes()), Incoming::Quiet])],
    );
    let mut pilot = FakePilot::new(at(10, 0, 0)).stop_at(4);
    run(engine, transport, watching(), &mut pilot);
    let calls = calls.lock().expect("calls");
    assert_eq!(calls.instruments, 1);
    assert_eq!(calls.addresses.len(), 1);
    assert_eq!(calls.opened, calls.addresses);
    // One subscribe, in ltpc, to the index, the future and the call.
    assert_eq!(calls.sent.len(), 1);
    let sub: serde_json::Value = serde_json::from_str(&calls.sent[0]).expect("json");
    assert_eq!(sub["method"], "sub");
    assert_eq!(sub["data"]["mode"], "ltpc");
    assert_eq!(
        sub["data"]["instrumentKeys"],
        serde_json::json!([FUTURE, CALL_26000, INDEX])
    );
    assert_eq!(calls.closed, 1);
    assert_eq!(pilot.stages(), [Stage::Connecting, Stage::Streaming]);
    assert!(matches!(pilot.events[0], Event::Book(_)));
    assert_eq!(pilot.frames(), 1);
    assert!(pilot.ended().is_empty());
}

#[test]
fn every_reconnect_asks_for_a_fresh_address() {
    let (calls, engine, transport) = feed(
        vec![Ok(upstox("s1"))],
        vec![
            Ok(vec![Incoming::Frame(snapshot_bytes()), Incoming::Closed]),
            Ok(vec![Incoming::Quiet]),
        ],
    );
    let mut pilot = FakePilot::new(at(10, 0, 0)).stop_at(8);
    run(engine, transport, watching(), &mut pilot);
    let calls = calls.lock().expect("calls");
    assert_eq!(calls.addresses.len(), 2);
    assert_ne!(calls.addresses[0], calls.addresses[1]);
    assert_eq!(calls.opened, calls.addresses);
    // The keys are read once for the day, not per connection.
    assert_eq!(calls.instruments, 1);
    assert_eq!(
        pilot.stages(),
        [
            Stage::Connecting,
            Stage::Streaming,
            Stage::Retrying,
            Stage::Connecting,
            Stage::Streaming
        ]
    );
    assert_eq!(pilot.waits, [Duration::from_secs(1)]);
    assert_eq!(calls.closed, 2);
}

#[test]
fn a_401_stops_reconnecting_until_a_new_sign_in() {
    // Upstox refuses: no second connection while the session is the same.
    let (calls, engine, transport) =
        feed(vec![Ok(upstox("s1"))], vec![Err(OpenError::Unauthorised)]);
    let mut pilot = FakePilot::new(at(10, 0, 0));
    run(engine, transport, watching(), &mut pilot);
    {
        let calls = calls.lock().expect("calls");
        assert_eq!(calls.opened.len(), 1);
        assert!(calls.accounts > 2, "it keeps looking at the accounts");
    }
    assert_eq!(pilot.ended(), [Ended::SignInAgain]);
    assert!(pilot.waits.iter().all(|w| *w == ACCOUNTS_STEP));

    // After a new sign-in the account's session changes and it connects.
    let (calls, engine, transport) = feed(
        vec![Ok(upstox("s1")), Ok(upstox("s1")), Ok(upstox("s2"))],
        vec![Err(OpenError::Unauthorised), Ok(vec![Incoming::Quiet])],
    );
    let mut pilot = FakePilot::new(at(10, 0, 0)).stop_at(6);
    run(engine, transport, watching(), &mut pilot);
    assert_eq!(calls.lock().expect("calls").opened.len(), 2);
    assert_eq!(pilot.ended(), [Ended::SignInAgain]);
    assert_eq!(pilot.stages().last(), Some(&Stage::Streaming));
}

#[test]
fn a_signed_out_upstox_account_says_so_once_and_opens_nothing() {
    let (calls, engine, transport) = feed(vec![Ok(Accounts::UpstoxSignedOut)], vec![]);
    let mut pilot = FakePilot::new(at(10, 0, 0));
    run(engine, transport, watching(), &mut pilot);
    assert_eq!(pilot.ended(), [Ended::SignInAgain]);
    let calls = calls.lock().expect("calls");
    assert!(calls.opened.is_empty() && calls.addresses.is_empty());
}

#[test]
fn another_broker_only_says_prices_come_from_upstox() {
    let (calls, engine, transport) = feed(vec![Ok(Accounts::OtherBrokerOnly)], vec![]);
    let mut pilot = FakePilot::new(at(10, 0, 0));
    run(engine, transport, watching(), &mut pilot);
    assert!(pilot.stages().iter().all(|s| *s == Stage::OtherBrokerOnly));
    assert!(pilot.waits.iter().all(|w| *w == ACCOUNTS_STEP));
    assert!(calls.lock().expect("calls").opened.is_empty());
}

#[test]
fn an_engine_session_that_ends_ends_the_feed() {
    let (calls, engine, transport) = feed(vec![Err(EngineFailure::Gone)], vec![]);
    let mut pilot = FakePilot::new(at(10, 0, 0));
    run(engine, transport, watching(), &mut pilot);
    assert_eq!(pilot.ended(), [Ended::EngineGone]);
    assert_eq!(calls.lock().expect("calls").accounts, 1);
}

#[test]
fn a_stop_while_waiting_ends_at_once() {
    let (_calls, engine, transport) = feed(vec![Ok(upstox("s1"))], vec![]);
    let mut pilot = FakePilot::new(at(10, 0, 0)).stop_at(1);
    run(engine, transport, watching(), &mut pilot);
    assert!(pilot.events.is_empty());
}

#[test]
fn closed_markets_read_the_snapshot_once_then_wait_for_the_open() {
    // Saturday afternoon, no prices yet.
    let (calls, engine, transport) = feed(
        vec![Ok(upstox("s1"))],
        vec![Ok(vec![Incoming::Frame(snapshot_bytes())])],
    );
    let mut pilot = FakePilot::new(on(19, 14, 0, 0));
    pilot.max_waits = 3;
    run(engine, transport, watching(), &mut pilot);
    let calls = calls.lock().expect("calls");
    assert_eq!(calls.opened.len(), 1, "no reconnects while closed");
    assert_eq!(calls.closed, 1);
    assert_eq!(pilot.frames(), 1);
    assert_eq!(pilot.stages().last(), Some(&Stage::Closed));
    assert!(pilot.waits.iter().all(|w| *w >= Duration::from_secs(60)));
}

#[test]
fn a_closed_market_with_nothing_to_read_still_waits_for_the_open() {
    let (calls, engine, transport) = feed(vec![Ok(upstox("s1"))], vec![Err(OpenError::NoAnswer)]);
    let mut pilot = FakePilot::new(on(19, 14, 0, 0));
    pilot.max_waits = 4;
    run(engine, transport, watching(), &mut pilot);
    assert_eq!(calls.lock().expect("calls").opened.len(), 1);
}

#[test]
fn a_new_watch_subscribes_to_what_was_added() {
    let (calls, engine, transport) = feed(vec![Ok(upstox("s1"))], vec![Ok(vec![])]);
    let mut pilot = FakePilot::new(at(10, 0, 0)).stop_at(5);
    let more: BTreeSet<Instrument> = [
        Instrument::Future,
        Instrument::Call { strike: 26_000 },
        Instrument::Put { strike: 25_950 },
    ]
    .into_iter()
    .collect();
    pilot.orders.push_front((3, Control::Watch(more)));
    run(engine, transport, watching(), &mut pilot);
    let calls = calls.lock().expect("calls");
    assert_eq!(calls.sent.len(), 2);
    let added: serde_json::Value = serde_json::from_str(&calls.sent[1]).expect("json");
    assert_eq!(added["method"], "sub");
    assert_eq!(
        added["data"]["instrumentKeys"],
        serde_json::json!([PUT_25950])
    );
    assert_ne!(
        serde_json::from_str::<serde_json::Value>(&calls.sent[0]).expect("json")["guid"],
        added["guid"]
    );
}

#[test]
fn a_frame_that_is_not_a_feed_message_opens_the_feed_again() {
    let (calls, engine, transport) = feed(
        vec![Ok(upstox("s1"))],
        vec![
            Ok(vec![Incoming::Frame(vec![0xff, 0xff, 0xff])]),
            Ok(vec![]),
        ],
    );
    let mut pilot = FakePilot::new(at(10, 0, 0)).stop_at(6);
    run(engine, transport, watching(), &mut pilot);
    assert_eq!(calls.lock().expect("calls").opened.len(), 2);
}
