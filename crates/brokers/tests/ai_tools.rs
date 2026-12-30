//! The AI order tools end to end: the AI policy, the five layers and the
//! gate, the router and a mock broker that counts what reaches it. Real
//! gate contexts; nothing reaches a network or a model.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::future::Future;
use std::pin::pin;
use std::str::FromStr;
use std::task::{Context, Poll, Waker};

use flinttrade_brokers::ai_tools::{
    AiBook, AiDesk, ReadFailed, TOOL_NAMES, ToolOutcome, call_tool, tool_specs,
};
use flinttrade_brokers::live::LiveBand;
use flinttrade_brokers::router::{AccountAcls, WriteRouter};
use flinttrade_brokers::{Broker, GatedCancel, GatedModify, GatedPlace, PlaceAck, WriteError};
use flinttrade_core::ai_orders::{AI_ACTOR_ID, AiOrderPolicy, AiSettings, AiSource, Instrument};
use flinttrade_core::brokers::{Broker as BrokerId, OrderStatus};
use flinttrade_core::codes::{Exchange, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::safety::algo_tag::AlgoTagGuard;
use flinttrade_core::safety::gate::{ActorType, GateSecret, Mode, RequestIdentity};
use flinttrade_core::safety::kill::KillSwitch;
use flinttrade_core::safety::mtm::{DEFAULT_DAILY_LOSS_LIMIT, MtmLatches};
use flinttrade_core::safety::rate::OrderRateLimiter;
use flinttrade_core::safety::{MarketContext, OrderCheckInputs, SafetyConfig, daily};
use flinttrade_core::session::Calendar;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use time::macros::{date, time};

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

/// Polls a future that never waits: the mocks answer at once.
fn run<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    match future.as_mut().poll(&mut context) {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("a mock future waited"),
    }
}

fn d(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap()
}

/// A broker that records each write that reaches it.
#[derive(Default)]
struct MockBroker {
    places: RefCell<Vec<(String, String, String, String)>>,
    modifies: RefCell<Vec<String>>,
    cancels: RefCell<Vec<String>>,
}

impl Broker for MockBroker {
    fn id(&self) -> BrokerId {
        BrokerId::Upstox
    }

    fn supports_algo_tag(&self) -> bool {
        false
    }

    fn read_only(&self) -> bool {
        false
    }

    async fn place(&self, order: GatedPlace, _tag: &str) -> Result<PlaceAck, WriteError> {
        let fields = order.fields();
        self.places.borrow_mut().push((
            fields.symbol.clone(),
            fields.quantity.clone(),
            fields.price.clone(),
            fields.pricetype.clone(),
        ));
        Ok(PlaceAck {
            order_ids: vec![format!("AI-{}", self.places.borrow().len())],
        })
    }

    async fn modify(&self, order: GatedModify) -> Result<(), WriteError> {
        self.modifies.borrow_mut().push(order.order_id().to_owned());
        Ok(())
    }

    async fn cancel(&self, order: GatedCancel) -> Result<(), WriteError> {
        self.cancels.borrow_mut().push(order.order_id().to_owned());
        Ok(())
    }

    async fn exiting_units(&self, _: &str, _: &str, _: &str, _: Side) -> Result<i64, WriteError> {
        Ok(0)
    }
    async fn net_position(&self, _: &str, _: &str, _: &str) -> Result<i64, WriteError> {
        Ok(1)
    }

    async fn order_status(&self, _: &str) -> Result<OrderStatus, WriteError> {
        Err(WriteError::ReadInvalid)
    }
}

impl MockBroker {
    fn writes(&self) -> usize {
        self.places.borrow().len() + self.modifies.borrow().len() + self.cancels.borrow().len()
    }
}

struct Book {
    pnl: Option<Decimal>,
    placed_today: u64,
}

impl Default for Book {
    fn default() -> Self {
        Self {
            pnl: Some(Decimal::ZERO),
            placed_today: 0,
        }
    }
}

impl AiBook for Book {
    fn lot_size(&self, exchange: &str, symbol: &str) -> Option<u64> {
        match (exchange, symbol) {
            ("NSE", "RELIANCE") => Some(1),
            ("NFO", "NIFTY28JAN2726000CE") => Some(65),
            _ => None,
        }
    }

    fn last_price(&self, exchange: &str, _symbol: &str) -> Option<Decimal> {
        match exchange {
            "NSE" => Some(d("2500")),
            "NFO" => Some(d("120")),
            _ => None,
        }
    }

    fn ai_orders_today(&self, _exchange: &str, _symbol: &str) -> u64 {
        self.placed_today
    }

    fn ai_day_pnl(&self) -> Option<Decimal> {
        self.pnl
    }

    async fn positions(&self) -> Result<Value, ReadFailed> {
        Ok(json!([{"symbol": "RELIANCE", "exchange": "NSE", "quantity": "1"}]))
    }

    async fn orders(&self) -> Result<Value, ReadFailed> {
        Err(ReadFailed)
    }
}

fn policy(enabled: bool) -> AiOrderPolicy {
    AiOrderPolicy::new(AiSettings {
        enabled,
        instruments: BTreeSet::from([
            Instrument {
                exchange: Exchange::Nse,
                symbol: "RELIANCE".to_owned(),
            },
            Instrument {
                exchange: Exchange::Nfo,
                symbol: "NIFTY28JAN2726000CE".to_owned(),
            },
        ]),
        products: BTreeSet::from([
            flinttrade_core::codes::Product::Mis,
            flinttrade_core::codes::Product::Nrml,
        ]),
        ..AiSettings::default()
    })
    .unwrap()
}

fn now() -> IstDateTime {
    IstDateTime::new(date!(2026 - 12 - 21), time!(10:30))
}

/// The pieces an `AiDesk` borrows.
struct World {
    policy: AiOrderPolicy,
    safety: SafetyConfig,
    kill_switch: KillSwitch,
    acls: AccountAcls,
    mtm: MtmLatches,
    calendar: Calendar,
    request: RequestIdentity,
    secret: GateSecret,
    incarnation: Option<&'static str>,
    account_pnl: Decimal,
    /// The next call's gate bytes; each call takes fresh ones unless
    /// `replay` holds them.
    seed: Cell<u8>,
    replay: bool,
}

impl World {
    fn new(enabled: bool) -> Self {
        Self {
            policy: policy(enabled),
            safety: SafetyConfig::default(),
            kill_switch: KillSwitch::new(),
            acls: {
                let mut acls = AccountAcls::new();
                acls.set("upstox", "A1", [AI_ACTOR_ID]);
                acls
            },
            mtm: MtmLatches::default(),
            calendar: Calendar::default(),
            request: RequestIdentity {
                jti: "jti-ai".to_owned(),
                actor_type: ActorType::Agent,
                actor_id: AI_ACTOR_ID.to_owned(),
                mode: Mode::Live,
                intent_source: Some(AiSource::Codex.code().to_owned()),
                external_nonce_hash: None,
            },
            secret: GateSecret::new(&[5; 32]).unwrap(),
            incarnation: Some("backend-1"),
            account_pnl: Decimal::ZERO,
            seed: Cell::new(1),
            replay: false,
        }
    }

    fn desk(&self) -> AiDesk<'_> {
        let seed = self.seed.get();
        if !self.replay {
            self.seed.set(seed.wrapping_add(1));
        }
        AiDesk {
            policy: &self.policy,
            source: AiSource::Codex,
            safety: &self.safety,
            kill_switch: &self.kill_switch,
            acls: &self.acls,
            mtm: &self.mtm,
            mtm_loss_limit: DEFAULT_DAILY_LOSS_LIMIT,
            inputs: OrderCheckInputs {
                price_guard: flinttrade_core::safety::order::PriceGuard::BadSide,
                selector: "upstox:A1",
                ltp: None,
                positions: &[],
                waiting: 0,
                used_margin: Decimal::ZERO,
                total_balance: d("1000000"),
                net_delta: 0.0,
                net_vega: 0.0,
                daily_pnl: Some(self.account_pnl),
                starting_capital: Some(d("1000000")),
                daily_state: daily::StoredState::Missing,
                daily_latch_faulted: false,
                market: MarketContext {
                    calendar: &self.calendar,
                    at: now(),
                    expiry_calendar: None,
                    risk_increasing: true,
                },
            },
            request: &self.request,
            adapter_id: "upstox",
            account_id: "A1",
            secret: &self.secret,
            backend_incarnation: self.incarnation,
            gate_bytes: [seed; 18],
            now: now(),
            monotonic: d("1000"),
        }
    }
}

fn router() -> WriteRouter {
    WriteRouter::new(
        AlgoTagGuard::new(Vec::<(
            String,
            flinttrade_core::safety::algo_tag::AlgoTagConfig,
        )>::new()),
        OrderRateLimiter::new(Vec::<(String, Option<Decimal>)>::new()),
        LiveBand::l1_default(),
    )
}

fn buy() -> Value {
    json!({
        "symbol": "RELIANCE",
        "exchange": "NSE",
        "action": "BUY",
        "product": "MIS",
        "pricetype": "LIMIT",
        "price": "2510.5",
        "lots": 1,
    })
}

fn with(mut args: Value, key: &str, value: Value) -> Value {
    args[key] = value;
    args
}

fn call(
    world: &World,
    router: &mut WriteRouter,
    broker: &MockBroker,
    book: &Book,
    tool: &str,
    args: &Value,
) -> ToolOutcome {
    run(call_tool(router, broker, book, &world.desk(), tool, args))
}

fn refusal(outcome: &ToolOutcome) -> Option<(&'static str, &'static str)> {
    Some((
        outcome.result.refusal_step()?.code(),
        outcome.result.refusal_code()?,
    ))
}

// ---------------------------------------------------------------------------
// The tools
// ---------------------------------------------------------------------------

#[test]
fn five_tools_with_strict_schemas() {
    let specs = tool_specs();
    let names: Vec<&str> = specs.iter().map(|spec| spec.name).collect();
    assert_eq!(names, TOOL_NAMES);
    assert_eq!(
        names,
        [
            "place_order",
            "modify_order",
            "cancel_order",
            "get_positions",
            "get_orders"
        ]
    );
    for spec in &specs {
        let schema = &spec.input_schema;
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(spec.to_json()["name"], spec.name);
    }
    let place = &specs[0].input_schema;
    assert_eq!(
        place["required"],
        json!([
            "symbol",
            "exchange",
            "action",
            "product",
            "pricetype",
            "price",
            "lots"
        ])
    );
    // The model is never offered a market order.
    assert_eq!(
        place["properties"]["pricetype"]["enum"],
        json!(["LIMIT", "SL"])
    );
    assert_eq!(place["properties"]["price"]["type"], "string");
}

#[test]
fn a_passing_order_reaches_the_broker_exactly_once() {
    let world = World::new(true);
    let (mut router, broker, book) = (router(), MockBroker::default(), Book::default());
    let outcome = call(&world, &mut router, &broker, &book, "place_order", &buy());
    assert_eq!(refusal(&outcome), None, "{:?}", outcome.result);
    assert!(outcome.placed);
    assert_eq!(
        outcome.result.to_json(),
        json!({"status": "ok", "tool": "place_order", "data": {"order_ids": ["AI-1"]}})
    );
    // L4 froze the day's capital on the first check: the caller stores it.
    assert_eq!(
        outcome.daily_effect.and_then(|effect| effect.freeze),
        Some(d("1000000"))
    );
    assert_eq!(
        *broker.places.borrow(),
        vec![(
            "RELIANCE".to_owned(),
            "1".to_owned(),
            "2510.5".to_owned(),
            "LIMIT".to_owned()
        )]
    );
    assert_eq!(broker.writes(), 1);
}

#[test]
fn an_option_goes_in_whole_lots() {
    let world = World::new(true);
    let (mut router, broker, book) = (router(), MockBroker::default(), Book::default());
    let args = json!({
        "symbol": "NIFTY28JAN2726000CE", "exchange": "NFO", "action": "BUY",
        "product": "NRML", "pricetype": "LIMIT", "price": "121", "lots": 1,
    });
    let outcome = call(&world, &mut router, &broker, &book, "place_order", &args);
    assert_eq!(refusal(&outcome), None, "{:?}", outcome.result);
    assert_eq!(broker.places.borrow()[0].1, "65");
}

#[test]
fn ai_off_refuses_everything() {
    let world = World::new(false);
    let (mut router, broker, book) = (router(), MockBroker::default(), Book::default());
    for (tool, args) in [
        ("place_order", buy()),
        (
            "modify_order",
            with(buy(), "order_id", json!("250101000000001")),
        ),
        ("cancel_order", json!({"order_id": "250101000000001"})),
        ("get_positions", json!({})),
        ("get_orders", json!({})),
    ] {
        let outcome = call(&world, &mut router, &broker, &book, tool, &args);
        assert_eq!(refusal(&outcome), Some(("policy", "ai_disabled")), "{tool}");
    }
    assert_eq!(broker.writes(), 0);
}

#[test]
fn the_loss_cap_at_exactly_half_refuses() {
    // The account's cap: the tighter of the MTM breaker's 50,000 and the
    // 3 % pause of 10 lakh, 30,000. The AI's limit is half: 15,000.
    let world = World::new(true);
    let (mut router, broker) = (router(), MockBroker::default());
    let at = |pnl: &str| Book {
        pnl: Some(d(pnl)),
        placed_today: 0,
    };
    let outcome = call(
        &world,
        &mut router,
        &broker,
        &at("-15000"),
        "place_order",
        &buy(),
    );
    assert_eq!(refusal(&outcome), Some(("policy", "ai_daily_loss_limit")));
    assert_eq!(
        outcome.result.to_json()["detail"],
        json!({"pnl": "-15000", "limit": "15000"})
    );
    let over = call(
        &world,
        &mut router,
        &broker,
        &at("-15000.01"),
        "place_order",
        &buy(),
    );
    assert_eq!(refusal(&over), Some(("policy", "ai_daily_loss_limit")));
    let unread = Book {
        pnl: None,
        placed_today: 0,
    };
    let outcome = call(&world, &mut router, &broker, &unread, "place_order", &buy());
    assert_eq!(
        refusal(&outcome),
        Some(("policy", "ai_loss_cap_unavailable"))
    );
    assert_eq!(broker.writes(), 0);

    let inside = call(
        &world,
        &mut router,
        &broker,
        &at("-14999.99"),
        "place_order",
        &buy(),
    );
    assert_eq!(refusal(&inside), None);
    assert_eq!(broker.writes(), 1);
}

#[test]
fn the_lot_limit_holds() {
    let world = World::new(true);
    let (mut router, broker, book) = (router(), MockBroker::default(), Book::default());
    let outcome = call(
        &world,
        &mut router,
        &broker,
        &book,
        "place_order",
        &with(buy(), "lots", json!(2)),
    );
    assert_eq!(refusal(&outcome), Some(("policy", "ai_lots_above_limit")));
    assert_eq!(
        outcome.result.to_json()["detail"],
        json!({"lots": 2, "limit": 1})
    );
    let unknown = with(buy(), "symbol", json!("NOLOT"));
    let outcome = call(&world, &mut router, &broker, &book, "place_order", &unknown);
    assert_eq!(
        refusal(&outcome),
        Some(("policy", "ai_instrument_not_allowed"))
    );
    let after_five = Book {
        pnl: Some(Decimal::ZERO),
        placed_today: 5,
    };
    let outcome = call(
        &world,
        &mut router,
        &broker,
        &after_five,
        "place_order",
        &buy(),
    );
    assert_eq!(refusal(&outcome), Some(("policy", "ai_symbol_order_limit")));
    assert_eq!(broker.writes(), 0);
}

#[test]
fn a_market_order_on_live_is_refused() {
    let world = World::new(true);
    let (mut router, broker, book) = (router(), MockBroker::default(), Book::default());
    let market = with(
        with(buy(), "pricetype", json!("MARKET")),
        "price",
        json!("0"),
    );
    let outcome = call(&world, &mut router, &broker, &book, "place_order", &market);
    assert_eq!(refusal(&outcome), Some(("router", "live_market_order")));
    let stop_market = with(buy(), "pricetype", json!("SL-M"));
    let outcome = call(
        &world,
        &mut router,
        &broker,
        &book,
        "place_order",
        &stop_market,
    );
    assert_eq!(refusal(&outcome), Some(("router", "live_market_order")));
    // A limit outside the Live band is refused too: L1 sees it first.
    let far = with(buy(), "price", json!("3000"));
    let outcome = call(&world, &mut router, &broker, &book, "place_order", &far);
    assert_eq!(refusal(&outcome), Some(("safety", "price_outside_band")));
    assert_eq!(broker.writes(), 0);
}

#[test]
fn an_mtm_latch_refuses_ai_orders_at_the_router() {
    let mut world = World::new(true);
    world.mtm.latch("upstox:A1", None);
    let (mut router, broker, book) = (router(), MockBroker::default(), Book::default());
    let outcome = call(&world, &mut router, &broker, &book, "place_order", &buy());
    let (step, code) = refusal(&outcome).expect("refused");
    assert_eq!(step, "router");
    assert!(code.starts_with("mtm_breaker"), "{code}");
    assert_eq!(broker.writes(), 0);
}

#[test]
fn the_kill_switch_refuses() {
    let mut world = World::new(true);
    world.kill_switch.activate("owner");
    let (mut router, broker, book) = (router(), MockBroker::default(), Book::default());
    for (tool, args) in [
        ("place_order", buy()),
        (
            "modify_order",
            with(buy(), "order_id", json!("250101000000001")),
        ),
        ("cancel_order", json!({"order_id": "250101000000001"})),
    ] {
        let outcome = call(&world, &mut router, &broker, &book, tool, &args);
        assert_eq!(
            refusal(&outcome),
            Some(("safety", "kill_switch_active")),
            "{tool}"
        );
        assert_eq!(
            outcome.result.to_json()["detail"],
            json!({"layer": "L5_KILL"})
        );
    }
    // Exits too: only the kill switch's own emergency writes run.
    let exit = with(
        with(buy(), "action", json!("SELL")),
        "exit_only",
        json!(true),
    );
    let outcome = call(&world, &mut router, &broker, &book, "place_order", &exit);
    assert_eq!(refusal(&outcome), Some(("safety", "kill_switch_active")));
    assert_eq!(broker.writes(), 0);
}

#[test]
fn a_layers_refusal_reaches_the_tool_result() {
    // The account is down 3 % of its opening capital: L4 pauses it, though
    // the AI's own P&L is flat.
    let mut world = World::new(true);
    world.account_pnl = d("-30000");
    let (mut router, broker, book) = (router(), MockBroker::default(), Book::default());
    let outcome = call(&world, &mut router, &broker, &book, "place_order", &buy());
    assert_eq!(refusal(&outcome), Some(("safety", "daily_loss_pause")));
    let json = outcome.result.to_json();
    assert_eq!(json["status"], "refused");
    assert_eq!(json["retry_safe"], false);
    assert_eq!(json["detail"], json!({"layer": "L4_PNL"}));
    // The latch L4 decided on comes back for the caller to store.
    assert_eq!(
        outcome.daily_effect.and_then(|effect| effect.latch),
        Some(daily::Latch::Pause)
    );
    assert_eq!(broker.writes(), 0);
}

#[test]
fn the_gate_refuses_without_the_lease() {
    let mut world = World::new(true);
    world.incarnation = None;
    let (mut router, broker, book) = (router(), MockBroker::default(), Book::default());
    let outcome = call(&world, &mut router, &broker, &book, "place_order", &buy());
    assert_eq!(
        refusal(&outcome),
        Some(("gate", "backend_lease_unavailable"))
    );
    assert_eq!(broker.writes(), 0);
}

#[test]
fn a_replayed_context_is_refused() {
    let mut world = World::new(true);
    world.replay = true;
    let (mut router, broker, book) = (router(), MockBroker::default(), Book::default());
    let first = call(&world, &mut router, &broker, &book, "place_order", &buy());
    assert_eq!(refusal(&first), None);
    // The same gate id again: the router has consumed it.
    let again = call(&world, &mut router, &broker, &book, "place_order", &buy());
    assert_eq!(refusal(&again), Some(("router", "gate_already_consumed")));
    assert!(!again.placed);
    assert_eq!(broker.writes(), 1);
}

#[test]
fn another_request_is_not_the_ais() {
    let mut world = World::new(true);
    world.request.intent_source = Some(AiSource::Studio.code().to_owned());
    let (mut router, broker, book) = (router(), MockBroker::default(), Book::default());
    let outcome = call(&world, &mut router, &broker, &book, "place_order", &buy());
    assert_eq!(refusal(&outcome), Some(("policy", "ai_not_bound")));
    world.request.intent_source = Some(AiSource::Codex.code().to_owned());
    world.request.actor_type = ActorType::Human;
    let outcome = call(
        &world,
        &mut router,
        &broker,
        &book,
        "get_positions",
        &json!({}),
    );
    assert_eq!(refusal(&outcome), Some(("policy", "ai_not_bound")));
    assert_eq!(broker.writes(), 0);
}

#[test]
fn modify_and_cancel_reach_the_broker_once() {
    let world = World::new(true);
    let (mut router, broker, book) = (router(), MockBroker::default(), Book::default());
    let change = with(
        with(buy(), "order_id", json!("250101000000001")),
        "price",
        json!("2495"),
    );
    let outcome = call(&world, &mut router, &broker, &book, "modify_order", &change);
    assert_eq!(refusal(&outcome), None, "{:?}", outcome.result);
    assert!(!outcome.placed);
    let outcome = call(
        &world,
        &mut router,
        &broker,
        &book,
        "cancel_order",
        &json!({"order_id": "250101000000001"}),
    );
    assert_eq!(refusal(&outcome), None, "{:?}", outcome.result);
    assert_eq!(
        *broker.modifies.borrow(),
        vec!["250101000000001".to_owned()]
    );
    assert_eq!(*broker.cancels.borrow(), vec!["250101000000001".to_owned()]);
    // A modify to a market order is refused on Live.
    let market = with(
        with(change, "pricetype", json!("MARKET")),
        "price",
        json!("0"),
    );
    let outcome = call(&world, &mut router, &broker, &book, "modify_order", &market);
    assert_eq!(refusal(&outcome), Some(("router", "live_market_order")));
    assert_eq!(broker.writes(), 2);
}

#[test]
fn arguments_are_read_again() {
    let world = World::new(true);
    let (mut router, broker, book) = (router(), MockBroker::default(), Book::default());
    let bad = |args: Value| {
        let mut router = self::router();
        let outcome = call(&world, &mut router, &broker, &book, "place_order", &args);
        assert_eq!(refusal(&outcome).map(|(step, _)| step), Some("arguments"));
        outcome.result.to_json()["detail"]["argument"].clone()
    };
    assert_eq!(bad(with(buy(), "price", json!(2510.5))), "price");
    assert_eq!(bad(with(buy(), "price", json!("2510.5e0"))), "price");
    assert_eq!(bad(with(buy(), "price", json!("-1"))), "price");
    assert_eq!(bad(with(buy(), "lots", json!(0))), "lots");
    assert_eq!(bad(with(buy(), "lots", json!(1.5))), "lots");
    assert_eq!(bad(with(buy(), "lots", json!("1"))), "lots");
    assert_eq!(
        bad(with(buy(), "strategy", json!("Flint"))),
        "unknown_argument"
    );
    assert_eq!(bad(with(buy(), "exit_only", json!("yes"))), "exit_only");
    assert_eq!(bad(json!(["RELIANCE"])), "arguments");
    let mut missing = buy();
    missing.as_object_mut().unwrap().remove("symbol");
    assert_eq!(bad(missing), "symbol");
    // The order id is not a place's argument.
    assert_eq!(bad(with(buy(), "order_id", json!("1"))), "unknown_argument");
    let cancel = call(
        &world,
        &mut router,
        &broker,
        &book,
        "cancel_order",
        &json!({}),
    );
    assert_eq!(refusal(&cancel), Some(("arguments", "bad_arguments")));
    let unknown = call(
        &world,
        &mut router,
        &broker,
        &book,
        "place_market_order",
        &buy(),
    );
    assert_eq!(refusal(&unknown), Some(("tool", "unknown_tool")));
    assert_eq!(broker.writes(), 0);
}

#[test]
fn reads() {
    let world = World::new(true);
    let (mut router, broker, book) = (router(), MockBroker::default(), Book::default());
    let positions = call(
        &world,
        &mut router,
        &broker,
        &book,
        "get_positions",
        &Value::Null,
    );
    assert_eq!(
        positions.result.to_json()["data"],
        json!([{"symbol": "RELIANCE", "exchange": "NSE", "quantity": "1"}])
    );
    let orders = call(
        &world,
        &mut router,
        &broker,
        &book,
        "get_orders",
        &json!({}),
    );
    assert_eq!(refusal(&orders), Some(("read", "read_failed")));
    let extra = call(
        &world,
        &mut router,
        &broker,
        &book,
        "get_orders",
        &json!({"all": true}),
    );
    assert_eq!(refusal(&extra), Some(("arguments", "bad_arguments")));
    assert_eq!(broker.writes(), 0);
}
