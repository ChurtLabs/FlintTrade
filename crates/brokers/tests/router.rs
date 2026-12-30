//! The router's write sequence over the Upstox adapter and a mock transport:
//! real gate contexts, every guard, and the requests that would go out.
//! Nothing reaches a network.

use std::cell::RefCell;
use std::future::Future;
use std::pin::pin;
use std::str::FromStr;
use std::task::{Context, Poll, Waker};

use flinttrade_brokers::live::LiveBand;
use flinttrade_brokers::router::{
    AccountAcls, KEPT_OPERATION, RouterRefusal, WriteCall, WriteLatches, WriteRouter,
};
use flinttrade_brokers::transport::{Method, Request, Response, Transport, TransportError};
use flinttrade_brokers::upstox::{InstrumentResolver, UpstoxAdapter, UpstoxSession};
use flinttrade_brokers::{AccessToken, Broker, PlaceAck, WriteError};
use flinttrade_core::brokers::{Broker as BrokerId, BrokerErrorKind, OrderStatus};
use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::safety::algo_tag::AlgoTagGuard;
use flinttrade_core::safety::gate::{
    ActorType, Boundary, GateOptions, GateOrder, GateSecret, Minting, Mode, Payload,
    RequestIdentity, SafetyContext, Value, gate_order,
};
use flinttrade_core::safety::kill::KillSwitch;
use flinttrade_core::safety::mtm::MtmLatches;
use flinttrade_core::safety::rate::OrderRateLimiter;
use rust_decimal::Decimal;
use serde_json::{Value as Json, json};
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

#[derive(Default)]
struct Mock {
    sent: RefCell<Vec<Request>>,
    answers: RefCell<Vec<(&'static str, Response)>>,
}

impl Mock {
    fn answer(&self, path: &'static str, status: u16, body: &Json) {
        self.answers.borrow_mut().push((
            path,
            Response {
                status,
                reason: String::new(),
                body: body.to_string(),
            },
        ));
    }

    fn sent(&self) -> Vec<Request> {
        self.sent.borrow().clone()
    }
}

impl Transport for &Mock {
    async fn send(
        &self,
        token: &AccessToken,
        request: &Request,
    ) -> Result<Response, TransportError> {
        assert_eq!(token.expose_secret(), "made-up-token");
        self.sent.borrow_mut().push(request.clone());
        let answers = self.answers.borrow();
        let found = answers
            .iter()
            .rev()
            .find(|(path, _)| *path == request.path)
            .map(|(_, response)| response.clone());
        found.ok_or(TransportError::Failed)
    }
}

struct Keys;

impl InstrumentResolver for Keys {
    fn instrument_key(&self, _symbol: &str, exchange: &str) -> Option<String> {
        match exchange {
            "NSE" => Some("NSE_EQ|INE000A01011".to_owned()),
            "NFO" => Some("NSE_FO|43919".to_owned()),
            _ => None,
        }
    }
}

fn adapter(mock: &Mock, read_only: bool) -> UpstoxAdapter<&Mock, Keys> {
    let session = UpstoxSession::new(AccessToken::new("made-up-token".to_owned()), read_only);
    UpstoxAdapter::new(mock, Keys, session)
}

fn secret() -> GateSecret {
    GateSecret::new(&[7; 32]).unwrap()
}

const INCARNATION: &str = "backend-1";

fn now() -> IstDateTime {
    IstDateTime::new(date!(2026 - 12 - 21), time!(10:30))
}

fn request(mode: Mode) -> RequestIdentity {
    RequestIdentity {
        jti: "jti-1".to_owned(),
        actor_type: ActorType::Agent,
        actor_id: "agent-1".to_owned(),
        mode,
        intent_source: None,
        external_nonce_hash: None,
    }
}

fn options() -> GateOptions {
    GateOptions {
        account_id: "A1".to_owned(),
        ..GateOptions::default()
    }
}

fn mint(
    payload: &Payload,
    identity: &RequestIdentity,
    adapter_id: &str,
    seed: u8,
) -> SafetyContext {
    let secret = secret();
    let minting = Minting {
        secret: &secret,
        backend_incarnation: Some(INCARNATION),
        gate_bytes: [seed; 18],
        now: now(),
    };
    gate_order(payload, identity, adapter_id, &options(), &minting).unwrap()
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

fn d(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap()
}

struct Call {
    secret: GateSecret,
    identity: RequestIdentity,
    adapter_id: &'static str,
    last_price: Option<Decimal>,
    shares: i64,
    monotonic: Decimal,
    kill_switch: KillSwitch,
    mtm: MtmLatches,
    acls: AccountAcls,
}

impl Call {
    fn live() -> Self {
        Self {
            secret: secret(),
            identity: request(Mode::Live),
            adapter_id: "upstox",
            last_price: Some(d("2500")),
            shares: 0,
            monotonic: d("1000"),
            kill_switch: KillSwitch::new(),
            mtm: MtmLatches::new(),
            acls: listed(),
        }
    }

    fn write_call(&self) -> WriteCall<'_> {
        WriteCall {
            latches: WriteLatches {
                kill_switch: &self.kill_switch,
                mtm: &self.mtm,
            },
            acls: &self.acls,
            request: &self.identity,
            adapter_id: self.adapter_id,
            account_id: "A1",
            boundary: Boundary {
                secret: &self.secret,
                backend_incarnation: Some(INCARNATION),
                now: now(),
            },
            monotonic: self.monotonic,
            today: date!(2026 - 12 - 21),
            last_price: self.last_price,
            shares: self.shares,
        }
    }
}

/// The test actor listed for `upstox:A1`.
fn listed() -> AccountAcls {
    let mut acls = AccountAcls::new();
    acls.set("upstox", "A1", ["agent-1"]);
    acls
}

fn limit_order() -> GateOrder {
    let mut order = GateOrder::new("RELIANCE", "BUY");
    order.pricetype = "LIMIT".into();
    order.price = "2510.5".into();
    order.quantity = "10".into();
    order
}

fn place(
    router: &mut WriteRouter,
    broker: &impl Broker,
    order: &GateOrder,
    call: &Call,
    seed: u8,
) -> Result<PlaceAck, RouterRefusal> {
    let payload = order.payload();
    let context = mint(&payload, &call.identity, call.adapter_id, seed);
    run(router.place(broker, context, payload, &call.write_call()))
}

fn body(request: &Request) -> Json {
    serde_json::from_str(request.body.as_deref().unwrap()).unwrap()
}

const ACK: fn() -> Json = || json!({"status": "success", "data": {"order_id": "250101000000001"}});

// ---------------------------------------------------------------------------
// Place
// ---------------------------------------------------------------------------

#[test]
fn a_live_limit_inside_the_band_is_placed() {
    let mock = Mock::default();
    mock.answer("/v3/order/place", 200, &ACK());
    let broker = adapter(&mock, false);
    let mut router = router();
    let ack = place(&mut router, &broker, &limit_order(), &Call::live(), 1).unwrap();
    assert_eq!(ack.order_ids, vec!["250101000000001".to_owned()]);
    let sent = mock.sent();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].method, Method::Post);
    assert_eq!(sent[0].path, "/v3/order/place");
    assert_eq!(
        body(&sent[0]),
        json!({
            "instrument_token": "NSE_EQ|INE000A01011", "quantity": 10, "product": "I",
            "validity": "DAY", "price": 2510.5, "order_type": "LIMIT",
            "transaction_type": "BUY", "disclosed_quantity": 0, "trigger_price": 0,
            "is_amo": false, "slice": false, "tag": ""
        })
    );
    // The exact decimal goes out, never a float's digits.
    assert!(
        sent[0]
            .body
            .as_deref()
            .unwrap()
            .contains("\"price\":2510.5,")
    );
}

#[test]
fn a_gate_id_is_spent_once() {
    let mock = Mock::default();
    mock.answer("/v3/order/place", 200, &ACK());
    let broker = adapter(&mock, false);
    let mut router = router();
    let call = Call::live();
    place(&mut router, &broker, &limit_order(), &call, 2).unwrap();
    let again = place(&mut router, &broker, &limit_order(), &call, 2);
    assert_eq!(again.map_err(|r| r.code()), Err("gate_already_consumed"));
    assert_eq!(mock.sent().len(), 1);
}

#[test]
fn a_context_for_another_order_does_not_verify() {
    let mock = Mock::default();
    let broker = adapter(&mock, false);
    let mut router = router();
    let call = Call::live();
    let signed = limit_order();
    let context = mint(&signed.payload(), &call.identity, "upstox", 3);
    let mut other = limit_order();
    other.quantity = "1000".into();
    let refused = run(router.place(&broker, context, other.payload(), &call.write_call()));
    assert_eq!(refused.map_err(|r| r.code()), Err("verification_failed"));
    assert!(mock.sent().is_empty());
}

#[test]
fn live_market_orders_are_refused_before_anything_is_sent() {
    let mock = Mock::default();
    mock.answer("/v3/order/place", 200, &ACK());
    let broker = adapter(&mock, false);
    let mut router = router();
    for (seed, kind) in [(10, "MARKET"), (11, "SL-M")] {
        let mut order = limit_order();
        order.pricetype = kind.into();
        let refused = place(&mut router, &broker, &order, &Call::live(), seed);
        assert_eq!(
            refused.map_err(|r| r.code()),
            Err("live_market_order"),
            "{kind}"
        );
    }
    assert!(mock.sent().is_empty());
}

#[test]
fn live_limits_need_a_last_price_and_the_band() {
    let mock = Mock::default();
    mock.answer("/v3/order/place", 200, &ACK());
    let broker = adapter(&mock, false);
    let mut router = router();
    let mut call = Call::live();
    call.last_price = None;
    let refused = place(&mut router, &broker, &limit_order(), &call, 12);
    assert_eq!(
        refused.map_err(|r| r.code()),
        Err("live_no_reference_price")
    );
    let mut far = limit_order();
    far.price = "2700".into();
    let refused = place(&mut router, &broker, &far, &Call::live(), 13);
    assert_eq!(
        refused.map_err(|r| r.code()),
        Err("live_price_outside_band")
    );
    let mut edge = limit_order();
    edge.price = "2625".into();
    assert!(place(&mut router, &broker, &edge, &Call::live(), 14).is_ok());
    assert_eq!(mock.sent().len(), 1);
}

#[test]
fn practice_requests_never_reach_the_broker() {
    let mock = Mock::default();
    let broker = adapter(&mock, false);
    let mut router = router();
    let mut call = Call::live();
    call.identity = request(Mode::Practice);
    let refused = place(&mut router, &broker, &limit_order(), &call, 15);
    assert_eq!(refused.map_err(|r| r.code()), Err("practice_mode"));
    assert!(mock.sent().is_empty());
}

#[test]
fn an_adapter_under_another_ones_name_is_locked() {
    let mut router = router();
    let mut call = Call::live();
    call.adapter_id = BrokerId::KotakNeo.code();
    let mock = Mock::default();
    let refused = place(
        &mut router,
        &adapter(&mock, false),
        &limit_order(),
        &call,
        17,
    );
    assert_eq!(refused.map_err(|r| r.code()), Err("broker_locked"));
    assert!(mock.sent().is_empty());
}

#[test]
fn a_read_only_session_is_refused_before_the_gate() {
    let mock = Mock::default();
    mock.answer("/v3/order/place", 200, &ACK());
    let mut router = router();
    let refused = place(
        &mut router,
        &adapter(&mock, true),
        &limit_order(),
        &Call::live(),
        18,
    );
    assert_eq!(refused.map_err(|r| r.code()), Err("read_only_session"));
    // The gate id was not consumed: a fresh context with the same id goes.
    assert!(
        place(
            &mut router,
            &adapter(&mock, false),
            &limit_order(),
            &Call::live(),
            18
        )
        .is_ok()
    );
}

#[test]
fn an_order_the_rules_cannot_read_is_refused() {
    let mock = Mock::default();
    let mut router = router();
    let mut order = limit_order();
    order.exchange = "NSE_INDEX".into();
    order.symbol = "NIFTY 50".into();
    let refused = place(
        &mut router,
        &adapter(&mock, false),
        &order,
        &Call::live(),
        19,
    );
    assert_eq!(refused.map_err(|r| r.code()), Err("order_not_readable"));
    assert!(mock.sent().is_empty());
}

/// Upstox counts ten a second over every exchange, so its own budget is
/// reached before the cap for one exchange.
#[test]
fn the_eleventh_write_in_a_second_is_refused() {
    let mock = Mock::default();
    mock.answer("/v3/order/place", 200, &ACK());
    let broker = adapter(&mock, false);
    let mut router = router();
    for seed in 20..30 {
        place(&mut router, &broker, &limit_order(), &Call::live(), seed).unwrap();
    }
    let refused = place(&mut router, &broker, &limit_order(), &Call::live(), 30);
    assert_eq!(refused.map_err(|r| r.code()), Err("order_budget_exceeded"));
    assert_eq!(mock.sent().len(), 10);
    let mut later = Call::live();
    later.monotonic = d("1001");
    assert!(place(&mut router, &broker, &limit_order(), &later, 31).is_ok());
}

fn positions(quantity: i64) -> Json {
    json!({"status": "success", "data": [{
        "instrument_token": "NSE_EQ|INE000A01011", "trading_symbol": "RELIANCE",
        "exchange": "NSE", "product": "I", "quantity": quantity,
        "overnight_quantity": 0, "day_buy_quantity": quantity.max(0),
        "day_sell_quantity": (-quantity).max(0)
    }]})
}

fn exit_order(quantity: &str) -> GateOrder {
    let mut order = limit_order();
    order.action = "SELL".into();
    order.quantity = quantity.into();
    order.exit_only = true;
    order
}

/// The day's orders: one to sell, with `filled` of `quantity` done.
fn waiting(product: &str, side: &str, status: &str, quantity: i64, filled: i64) -> Json {
    json!({"status": "success", "data": [{
        "order_id": "250101000000009", "instrument_token": "NSE_EQ|INE000A01011",
        "trading_symbol": "RELIANCE", "exchange": "NSE", "product": product,
        "transaction_type": side, "order_type": "SL", "status": status,
        "quantity": quantity, "filled_quantity": filled, "price": 2300, "trigger_price": 2310
    }]})
}

const ORDERS: &str = "/v2/order/retrieve-all";

fn no_orders() -> Json {
    json!({"status": "success", "data": []})
}

#[test]
fn an_exit_leaves_room_for_the_exits_already_waiting() {
    let sent_for = |orders: &Json, seed: u8| {
        let mock = Mock::default();
        mock.answer("/v3/order/place", 200, &ACK());
        mock.answer(ORDERS, 200, orders);
        mock.answer("/v2/portfolio/short-term-positions", 200, &positions(40));
        let placed = place(
            &mut router(),
            &adapter(&mock, false),
            &exit_order("40"),
            &Call::live(),
            seed,
        );
        placed.map(|_| body(mock.sent().last().unwrap())["quantity"].clone())
    };
    let part = waiting("I", "SELL", "trigger pending", 30, 5);
    assert_eq!(sent_for(&part, 100).unwrap(), 15);
    let whole = waiting("I", "SELL", "open", 40, 0);
    assert_eq!(
        sent_for(&whole, 101).map_err(|r| r.code()),
        Err("exit_already_waiting")
    );
    // Not an exit of this position: over, the other way, or another product.
    for (seed, other) in [
        (102, waiting("I", "SELL", "cancelled", 40, 0)),
        (103, waiting("I", "BUY", "open", 40, 0)),
        (104, waiting("D", "SELL", "open", 40, 0)),
    ] {
        assert_eq!(sent_for(&other, seed).unwrap(), 40);
    }
    // Orders that can't be read prove nothing.
    let unread = json!({"status": "error"});
    assert_eq!(
        sent_for(&unread, 105).map_err(|r| r.code()),
        Err("position_unreadable")
    );
}

#[test]
fn an_exit_is_cut_to_the_open_position() {
    let mock = Mock::default();
    mock.answer("/v3/order/place", 200, &ACK());
    mock.answer(ORDERS, 200, &no_orders());
    mock.answer("/v2/portfolio/short-term-positions", 200, &positions(40));
    let mut router = router();
    place(
        &mut router,
        &adapter(&mock, false),
        &exit_order("100"),
        &Call::live(),
        40,
    )
    .unwrap();
    let sent = mock.sent();
    // The orders first, so an exit that fills in between is never missed.
    assert_eq!(sent[0].path, ORDERS);
    assert_eq!(sent[1].path, "/v2/portfolio/short-term-positions");
    assert_eq!(body(&sent[2])["quantity"], 40);
    assert_eq!(body(&sent[2])["slice"], true);
    assert_eq!(body(&sent[2])["transaction_type"], "SELL");
}

#[test]
fn shares_of_earlier_days_can_be_sold_as_an_exit() {
    let sent_for = |product: &str, shares: i64, orders: &Json, seed: u8| {
        let mock = Mock::default();
        mock.answer("/v3/order/place", 200, &ACK());
        mock.answer(ORDERS, 200, orders);
        let none = json!({"status": "success", "data": []});
        mock.answer("/v2/portfolio/short-term-positions", 200, &none);
        let mut order = exit_order("40");
        order.product = product.into();
        let mut call = Call::live();
        call.shares = shares;
        let placed = place(&mut router(), &adapter(&mock, false), &order, &call, seed);
        placed
            .map(|_| body(mock.sent().last().unwrap())["quantity"].clone())
            .map_err(|refused| refused.code())
    };
    assert_eq!(sent_for("CNC", 25, &no_orders(), 110), Ok(json!(25)));
    let part = waiting("D", "SELL", "open", 15, 0);
    assert_eq!(sent_for("CNC", 25, &part, 111), Ok(json!(10)));
    // Shares that are owned close no other product's position.
    for (seed, product, shares) in [(112, "CNC", 0), (113, "MIS", 25)] {
        let refused = sent_for(product, shares, &no_orders(), seed);
        assert_eq!(refused, Err("exit_position_closed"));
    }
}

#[test]
fn a_protective_stop_placed_as_an_exit_can_be_moved() {
    let mock = Mock::default();
    mock.answer("/v3/order/place", 200, &ACK());
    mock.answer("/v3/order/modify", 200, &ACK());
    mock.answer(ORDERS, 200, &no_orders());
    mock.answer("/v2/portfolio/short-term-positions", 200, &positions(40));
    let broker = adapter(&mock, false);
    let mut router = router();
    let call = Call::live();
    let stop = |quantity: &str, seed: u8| {
        let payload = op_payload(&[
            ("_op", text("modify")),
            ("order_id", text("250101000000001")),
            ("symbol", text("RELIANCE")),
            ("exchange", text("NSE")),
            ("pricetype", text("SL")),
            ("trigger_price", text("2450")),
            ("price", text("2200")),
            ("exit_only", Value::Bool(true)),
            ("quantity", text(quantity)),
        ]);
        (mint(&payload, &call.identity, "upstox", seed), payload)
    };
    // The change's own word is not enough.
    let (context, payload) = stop("40", 90);
    let refused = run(router.modify(&broker, context, payload, &call.write_call()));
    assert_eq!(
        refused.map_err(|r| r.code()),
        Err("live_price_outside_band")
    );

    let mut order = exit_order("100");
    order.pricetype = "SL".into();
    order.trigger_price = "2400".into();
    order.price = "2150".into();
    place(&mut router, &broker, &order, &call, 91).unwrap();
    let (context, payload) = stop("40", 92);
    run(router.modify(&broker, context, payload, &call.write_call())).unwrap();
    // More units than the exit was cut to is no exit.
    let (context, payload) = stop("41", 93);
    let refused = run(router.modify(&broker, context, payload, &call.write_call()));
    assert_eq!(
        refused.map_err(|r| r.code()),
        Err("live_price_outside_band")
    );
}

#[test]
fn an_exit_with_no_open_position_is_refused() {
    let mock = Mock::default();
    mock.answer("/v3/order/place", 200, &ACK());
    let mut router = router();
    for (seed, net) in [(41, 0), (42, -40)] {
        mock.answer(ORDERS, 200, &no_orders());
        mock.answer("/v2/portfolio/short-term-positions", 200, &positions(net));
        let refused = place(
            &mut router,
            &adapter(&mock, false),
            &exit_order("10"),
            &Call::live(),
            seed,
        );
        assert_eq!(
            refused.map_err(|r| r.code()),
            Err("exit_position_closed"),
            "net {net}"
        );
    }
    assert!(mock.sent().iter().all(|r| r.path != "/v3/order/place"));
}

#[test]
fn an_options_exit_finds_its_position_by_upstoxs_key() {
    let mock = Mock::default();
    mock.answer("/v3/order/place", 200, &ACK());
    let row = |key: &str, name: &str, quantity: i64| {
        json!({
            "instrument_token": key, "trading_symbol": name, "exchange": "NFO",
            "product": "D", "quantity": quantity
        })
    };
    // Upstox writes the contract its own way.
    let both = json!({"status": "success", "data": [
        row("NSE_FO|43920", "NIFTY 24550 CE 29 DEC 26", 650),
        row("NSE_FO|43919", "NIFTY 24500 CE 29 DEC 26", 65),
    ]});
    mock.answer(ORDERS, 200, &no_orders());
    mock.answer("/v2/portfolio/short-term-positions", 200, &both);
    let mut order = exit_order("130");
    order.symbol = "NIFTY29DEC2624500CE".into();
    order.exchange = "NFO".into();
    order.product = "NRML".into();
    order.price = "100".into();
    let mut call = Call::live();
    call.last_price = Some(d("100"));
    place(&mut router(), &adapter(&mock, false), &order, &call, 44).unwrap();
    let sent = mock.sent();
    assert_eq!(body(&sent[2])["quantity"], 65);
    assert_eq!(body(&sent[2])["instrument_token"], "NSE_FO|43919");
}

#[test]
fn an_exit_whose_position_cannot_be_read_is_not_sent() {
    let mock = Mock::default();
    mock.answer("/v3/order/place", 200, &ACK());
    mock.answer(
        "/v2/portfolio/short-term-positions",
        200,
        &json!({"status": "error"}),
    );
    let mut router = router();
    let refused = place(
        &mut router,
        &adapter(&mock, false),
        &exit_order("10"),
        &Call::live(),
        43,
    );
    assert_eq!(refused.map_err(|r| r.code()), Err("position_unreadable"));
}

#[test]
fn a_broker_refusal_is_classified() {
    let mock = Mock::default();
    mock.answer(
        "/v3/order/place",
        400,
        &json!({"status": "error", "errors": [{"errorCode": "UDAPI100013", "message": "Insufficient funds"}]}),
    );
    let mut router = router();
    let refused = place(
        &mut router,
        &adapter(&mock, false),
        &limit_order(),
        &Call::live(),
        44,
    );
    let Err(RouterRefusal::Broker(WriteError::Broker {
        kind, broker_code, ..
    })) = refused
    else {
        panic!("{refused:?}");
    };
    assert_eq!(kind, BrokerErrorKind::InsufficientFunds);
    assert_eq!(broker_code, "UDAPI100013");
}

#[test]
fn an_unreadable_acknowledgement_is_not_a_success() {
    let mock = Mock::default();
    mock.answer(
        "/v3/order/place",
        200,
        &json!({"status": "success", "data": {}}),
    );
    let mut router = router();
    let refused = place(
        &mut router,
        &adapter(&mock, false),
        &limit_order(),
        &Call::live(),
        45,
    );
    assert_eq!(refused.map_err(|r| r.code()), Err("ack_invalid"));
}

// ---------------------------------------------------------------------------
// Modify and cancel
// ---------------------------------------------------------------------------

fn op_payload(fields: &[(&str, Value)]) -> Payload {
    Payload::new(
        fields
            .iter()
            .map(|(key, value)| ((*key).to_owned(), value.clone()))
            .collect(),
    )
}

fn text(value: &str) -> Value {
    Value::Text(value.to_owned())
}

#[test]
fn a_live_modify_goes_as_a_banded_limit() {
    let mock = Mock::default();
    mock.answer("/v3/order/modify", 200, &ACK());
    let broker = adapter(&mock, false);
    let mut router = router();
    let call = Call::live();
    let payload = op_payload(&[
        ("_op", text("modify")),
        ("order_id", text("250101000000001")),
        ("_requested_change_fields", Value::List(vec![text("price")])),
        ("symbol", text("RELIANCE")),
        ("exchange", text("NSE")),
        ("pricetype", text("LIMIT")),
        ("price", text("2490")),
        ("quantity", text("10")),
    ]);
    let context = mint(&payload, &call.identity, "upstox", 50);
    run(router.modify(&broker, context, payload, &call.write_call())).unwrap();
    let sent = mock.sent();
    assert_eq!(sent[0].method, Method::Put);
    assert_eq!(
        body(&sent[0]),
        json!({"order_id": "250101000000001", "order_type": "LIMIT", "quantity": 10,
               "price": 2490, "trigger_price": 0, "validity": "DAY"})
    );

    let market = op_payload(&[
        ("_op", text("modify")),
        ("order_id", text("250101000000001")),
        ("pricetype", text("MARKET")),
    ]);
    let context = mint(&market, &call.identity, "upstox", 51);
    let refused = run(router.modify(&broker, context, market, &call.write_call()));
    assert_eq!(refused.map_err(|r| r.code()), Err("live_market_order"));
    assert_eq!(mock.sent().len(), 1);
}

#[test]
fn changes_to_one_order_are_warned_about_and_then_refused() {
    let mock = Mock::default();
    mock.answer("/v3/order/modify", 200, &ACK());
    let broker = adapter(&mock, false);
    let mut router = router();
    let call = Call::live();
    for change in 1..=26_u8 {
        let payload = op_payload(&[
            ("_op", text("modify")),
            ("order_id", text("250101000000001")),
            ("symbol", text("RELIANCE")),
            ("exchange", text("NSE")),
            ("pricetype", text("LIMIT")),
            ("price", text("2490")),
        ]);
        let context = mint(&payload, &call.identity, "upstox", 100 + change);
        let mut write = call.write_call();
        write.monotonic += Decimal::from(change);
        let answer = run(router.modify(&broker, context, payload, &write));
        if change == 26 {
            assert_eq!(
                answer.map_err(|r| r.code()),
                Err("modification_cap_reached")
            );
        } else {
            let note = answer.unwrap().map(|note| note.rule_id);
            assert_eq!(
                note,
                (change >= 20).then_some("modifications-build-up"),
                "{change}"
            );
        }
    }
    assert_eq!(mock.sent().len(), 25);
}

#[test]
fn a_commodity_or_currency_quantity_is_never_sent() {
    let mock = Mock::default();
    mock.answer("/v3/order/modify", 200, &ACK());
    let broker = adapter(&mock, false);
    let mut router = router();
    let call = Call::live();
    for (seed, exchange) in [
        (70, "MCX"),
        (71, "NCDEX"),
        (72, "NCO"),
        (73, " mcx "),
        (77, "CDS"),
        (78, "BCD"),
    ] {
        let order = GateOrder {
            exchange: exchange.to_owned(),
            ..limit_order()
        };
        let refused = place(&mut router, &broker, &order, &call, seed);
        assert_eq!(
            refused.map_err(|r| r.code()),
            Err("quantity_unit_unproven"),
            "{exchange}"
        );
    }

    let modify = |exchange: Option<&str>, quantity: Option<&str>, seed: u8| {
        let mut fields = vec![
            ("_op", text("modify")),
            ("order_id", text("250101000000001")),
            ("symbol", text("CRUDEOIL18JAN27FUT")),
            ("pricetype", text("LIMIT")),
            ("price", text("2490")),
        ];
        fields.extend(exchange.map(|exchange| ("exchange", text(exchange))));
        fields.extend(quantity.map(|quantity| ("quantity", text(quantity))));
        let payload = op_payload(&fields);
        (mint(&payload, &call.identity, "upstox", seed), payload)
    };
    // On a commodity, or on an exchange nobody named.
    for (seed, exchange) in [(74, Some("MCX")), (75, None)] {
        let (context, payload) = modify(exchange, Some("10"), seed);
        let refused = run(router.modify(&broker, context, payload, &call.write_call()));
        assert_eq!(
            refused.map_err(|r| r.code()),
            Err("quantity_unit_unproven"),
            "{exchange:?}"
        );
    }
    assert!(mock.sent().is_empty());
    // A new price alone carries no quantity.
    let (context, payload) = modify(Some("MCX"), None, 76);
    run(router.modify(&broker, context, payload, &call.write_call())).unwrap();
}

#[test]
fn a_place_payload_cannot_modify() {
    let mock = Mock::default();
    let mut router = router();
    let call = Call::live();
    let payload = limit_order().payload();
    let context = mint(&payload, &call.identity, "upstox", 52);
    let refused = run(router.modify(&adapter(&mock, false), context, payload, &call.write_call()));
    assert_eq!(refused.map_err(|r| r.code()), Err("payload_invalid"));
}

#[test]
fn cancels() {
    let mock = Mock::default();
    mock.answer("/v3/order/gtt/cancel", 200, &ACK());
    mock.answer("/v3/order/cancel", 200, &ACK());
    let broker = adapter(&mock, false);
    let mut router = router();
    let call = Call::live();
    let cancel = |order_id: &str, seed: u8, extra: Option<(&str, Value)>| {
        let mut fields = vec![("_op", text("cancel")), ("order_id", text(order_id))];
        fields.extend(extra);
        let payload = op_payload(&fields);
        (mint(&payload, &call.identity, "upstox", seed), payload)
    };
    let (context, payload) = cancel("250101000000001", 60, None);
    run(router.cancel(&broker, context, payload, &call.write_call())).unwrap();
    let sent = mock.sent();
    assert_eq!(sent[0].method, Method::Delete);
    assert_eq!(
        sent[0].query,
        vec![("order_id", "250101000000001".to_owned())]
    );

    let (context, payload) = cancel("GTT-C1", 61, None);
    run(router.cancel(&broker, context, payload, &call.write_call())).unwrap();
    assert_eq!(mock.sent()[1].path, "/v3/order/gtt/cancel");

    let (context, payload) = cancel("250101000000001", 62, Some(("variety", text("regular"))));
    let refused = run(router.cancel(&broker, context, payload, &call.write_call()));
    assert_eq!(refused.map_err(|r| r.code()), Err("payload_invalid"));

    let (context, payload) = cancel("25 01", 63, None);
    let refused = run(router.cancel(&broker, context, payload, &call.write_call()));
    assert_eq!(refused.map_err(|r| r.code()), Err("bad_order_id"));
    assert_eq!(mock.sent().len(), 2);
}

#[test]
fn a_cancel_needs_no_last_price() {
    let mock = Mock::default();
    mock.answer("/v3/order/cancel", 200, &ACK());
    let mut router = router();
    let mut call = Call::live();
    call.last_price = None;
    let payload = op_payload(&[("_op", text("cancel")), ("order_id", text("7"))]);
    let context = mint(&payload, &call.identity, "upstox", 64);
    assert!(
        run(router.cancel(&adapter(&mock, false), context, payload, &call.write_call())).is_ok()
    );
}

// ---------------------------------------------------------------------------
// Reads a write needs
// ---------------------------------------------------------------------------

#[test]
fn order_status_after_a_place() {
    let mock = Mock::default();
    let broker = adapter(&mock, false);
    mock.answer(
        "/v2/order/details",
        200,
        &json!({"status": "success", "data": {"status": "open", "quantity": 10, "filled_quantity": 4}}),
    );
    assert_eq!(
        run(broker.order_status("250101000000001")),
        Ok(OrderStatus::PartiallyFilled)
    );
    mock.answer(
        "/v2/order/details",
        200,
        &json!({"status": "success", "data": {"status": "complete", "quantity": 10, "filled_quantity": 10}}),
    );
    assert_eq!(
        run(broker.order_status("250101000000001")),
        Ok(OrderStatus::Complete)
    );
    mock.answer(
        "/v2/order/details",
        200,
        &json!({"status": "success", "data": {"status": "weird"}}),
    );
    assert_eq!(run(broker.order_status("1")), Err(WriteError::ReadInvalid));
    assert_eq!(
        mock.sent()[0].query,
        vec![("order_id", "250101000000001".to_owned())]
    );
}

// ---------------------------------------------------------------------------
// Write latches (ORDER_SAFETY.md: Layer 5 blocks ordinary modify and cancel)
// ---------------------------------------------------------------------------

/// A place, a modify and a cancel, each with its own context, all refused
/// with `code` before the gate and before anything is sent.
fn every_write_is_refused(call: &Call, code: &str) {
    let mock = Mock::default();
    mock.answer("/v3/order/place", 200, &ACK());
    mock.answer("/v3/order/modify", 200, &ACK());
    mock.answer("/v3/order/cancel", 200, &ACK());
    let broker = adapter(&mock, false);
    let mut router = router();

    let refused = place(&mut router, &broker, &limit_order(), call, 70);
    assert_eq!(refused.map_err(|r| r.code()), Err(code), "place");

    let modify = op_payload(&[
        ("_op", text("modify")),
        ("order_id", text("250101000000001")),
        ("_requested_change_fields", Value::List(vec![text("price")])),
        ("symbol", text("RELIANCE")),
        ("exchange", text("NSE")),
        ("pricetype", text("LIMIT")),
        ("price", text("2490")),
        ("quantity", text("10")),
    ]);
    let context = mint(&modify, &call.identity, "upstox", 71);
    let refused = run(router.modify(&broker, context, modify, &call.write_call()));
    assert_eq!(refused.map_err(|r| r.code()), Err(code), "modify");

    let cancel = op_payload(&[
        ("_op", text("cancel")),
        ("order_id", text("250101000000001")),
    ]);
    let context = mint(&cancel, &call.identity, "upstox", 72);
    let refused = run(router.cancel(&broker, context, cancel, &call.write_call()));
    assert_eq!(refused.map_err(|r| r.code()), Err(code), "cancel");

    assert!(mock.sent().is_empty());
}

#[test]
fn a_latched_kill_switch_refuses_every_write_before_the_gate() {
    let mut call = Call::live();
    call.kill_switch.activate("operator");
    every_write_is_refused(&call, "kill_switch_active");

    // Reset: the same writes go through again.
    call.kill_switch.clear();
    let mock = Mock::default();
    mock.answer("/v3/order/cancel", 200, &ACK());
    let broker = adapter(&mock, false);
    let mut router = router();
    let cancel = op_payload(&[
        ("_op", text("cancel")),
        ("order_id", text("250101000000001")),
    ]);
    let context = mint(&cancel, &call.identity, "upstox", 73);
    run(router.cancel(&broker, context, cancel, &call.write_call())).unwrap();
}

#[test]
fn an_mtm_latch_refuses_every_write_for_its_account_only() {
    let mut call = Call::live();
    call.mtm.latch("upstox:A1", Some(date!(2026 - 12 - 21)));
    every_write_is_refused(&call, "mtm_breaker_active");

    // Another account's latch does not hold this one.
    let mut other = Call::live();
    other.mtm.latch("upstox:A2", Some(date!(2026 - 12 - 21)));
    let mock = Mock::default();
    mock.answer("/v3/order/place", 200, &ACK());
    let broker = adapter(&mock, false);
    let mut router = router();
    place(&mut router, &broker, &limit_order(), &other, 74).unwrap();
}

// ---------------------------------------------------------------------------
// The account ACL
// ---------------------------------------------------------------------------

#[test]
fn an_actor_not_listed_for_the_account_is_refused_before_the_gate() {
    let mut call = Call::live();
    // No list for the account at all.
    call.acls = AccountAcls::new();
    every_write_is_refused(&call, "account_not_authorised");
    // An explicit empty list lets no one write.
    call.acls.set("upstox", "A1", Vec::<String>::new());
    every_write_is_refused(&call, "account_not_authorised");
    // A list for another account, or another actor, does not reach this one.
    call.acls.set("upstox", "A2", ["agent-1"]);
    call.acls.set("upstox", "A1", ["someone-else"]);
    every_write_is_refused(&call, "account_not_authorised");

    // Listed: the place goes out.
    call.acls.set("upstox", "A1", ["agent-1"]);
    let mock = Mock::default();
    mock.answer("/v3/order/place", 200, &ACK());
    let mut router = router();
    place(
        &mut router,
        &adapter(&mock, false),
        &limit_order(),
        &call,
        75,
    )
    .unwrap();
    assert_eq!(mock.sent().len(), 1);
}

// ---------------------------------------------------------------------------
// The lifecycle ledger and unknown outcomes
// ---------------------------------------------------------------------------

use flinttrade_core::safety::lifecycle::{
    AttemptNotKept, AttemptRecord, DispatchAttempt, DispatchState, LifecycleLedger,
};

#[test]
fn the_attempt_is_written_to_the_ledger_before_the_adapter_is_called() {
    let mock = Mock::default();
    mock.answer("/v3/order/place", 200, &ACK());
    let broker = adapter(&mock, false);
    let mut router = router();
    let call = Call::live();

    place(&mut router, &broker, &limit_order(), &call, 80).unwrap();
    let attempts: Vec<_> = router.lifecycle().attempts().collect();
    assert_eq!(attempts.len(), 1);
    let attempt = attempts[0];
    assert_eq!(attempt.intent.operation, "place_order");
    assert_eq!(attempt.selector(), "upstox:A1");
    assert_eq!(attempt.state, DispatchState::Acknowledged);
    assert_eq!(attempt.invoked_at, Some(now()));
    assert_eq!(attempt.broker_order_ids, ["250101000000001"]);
    assert_eq!(attempt.intent.items[0].symbol, "RELIANCE");
    assert_eq!(attempt.intent.items[0].quantity, d("10"));

    // A refusal before the adapter writes no attempt.
    let mut market = limit_order();
    market.pricetype = "MARKET".into();
    market.price = "0".into();
    assert!(place(&mut router, &broker, &market, &call, 81).is_err());
    assert_eq!(router.lifecycle().attempts().count(), 1);

    // An adapter refusal that proves nothing was sent fails the attempt
    // before invoke and blocks nothing.
    let mut unresolved = limit_order();
    unresolved.exchange = "BSE".into();
    let refused = place(&mut router, &broker, &unresolved, &call, 82);
    assert_eq!(refused.map_err(|r| r.code()), Err("instrument_unresolved"));
    let failed = router
        .lifecycle()
        .attempts()
        .find(|a| a.state == DispatchState::FailedBeforeInvoke)
        .unwrap();
    assert_eq!(failed.error_kind, "instrument_unresolved");
    place(&mut router, &broker, &limit_order(), &call, 83).unwrap();
}

#[test]
fn a_lost_acknowledgement_is_outcome_unknown_and_blocks_the_accounts_later_orders() {
    let mock = Mock::default();
    mock.answer(
        "/v3/order/place",
        200,
        &json!({"status": "success", "data": {}}),
    );
    mock.answer("/v3/order/cancel", 200, &ACK());
    let broker = adapter(&mock, false);
    let mut router = router();
    let call = Call::live();

    let refused = place(&mut router, &broker, &limit_order(), &call, 84);
    assert_eq!(refused.map_err(|r| r.code()), Err("ack_invalid"));
    let unknown = router.lifecycle().unresolved_outcomes();
    assert_eq!(unknown.len(), 1);
    assert_eq!(unknown[0].state, DispatchState::OutcomeUnknown);
    assert_eq!(unknown[0].error_kind, "ack_invalid");
    assert_eq!(router.lifecycle_faults().len(), 1);

    // Every later order on the account is refused and not sent. A cancel goes.
    let sent = mock.sent().len();
    mock.answer("/v3/order/place", 200, &ACK());
    let again = place(&mut router, &broker, &limit_order(), &call, 85);
    assert_eq!(again.map_err(|r| r.code()), Err("lifecycle_faulted"));
    let cancel = op_payload(&[
        ("_op", text("cancel")),
        ("order_id", text("250101000000001")),
    ]);
    let context = mint(&cancel, &call.identity, "upstox", 86);
    assert_eq!(mock.sent().len(), sent);
    run(router.cancel(&broker, context, cancel, &call.write_call())).unwrap();
    assert_eq!(mock.sent().len(), sent + 1);
    assert_eq!(router.lifecycle_faults().len(), 1, "it settles nothing");

    // A clean broker snapshot never clears it.
    let later = IstDateTime::from_offset(now().as_offset() + time::Duration::seconds(30));
    router.record_snapshot("upstox", "A1", &[], later).unwrap();
    let still = place(&mut router, &broker, &limit_order(), &call, 87);
    assert_eq!(still.map_err(|r| r.code()), Err("lifecycle_faulted"));
}

#[test]
fn an_unknown_outcome_holds_back_only_its_own_account() {
    let mock = Mock::default();
    let broker = adapter(&mock, false);
    let lost = json!({"status": "success", "data": {}});
    mock.answer("/v3/order/place", 200, &lost);
    let mut before = router();
    let mut call = Call::live();
    call.acls.set("upstox", "A2", ["agent-1"]);
    assert!(place(&mut before, &broker, &limit_order(), &call, 60).is_err());
    let mut after = router();
    after.restore_lifecycle(before.lifecycle().clone(), now());

    mock.answer("/v3/order/place", 200, &ACK());
    for (seed, router) in [(61, &mut before), (63, &mut after)] {
        let payload = limit_order().payload();
        let secret = secret();
        let minting = Minting {
            secret: &secret,
            backend_incarnation: Some(INCARNATION),
            gate_bytes: [seed; 18],
            now: now(),
        };
        let mut elsewhere = options();
        elsewhere.account_id = "A2".into();
        let context = gate_order(&payload, &call.identity, "upstox", &elsewhere, &minting).unwrap();
        let mut other = call.write_call();
        other.account_id = "A2";
        run(router.place(&broker, context, payload, &other)).unwrap();
        let here = place(router, &broker, &limit_order(), &call, seed + 1);
        assert_eq!(here.map_err(|r| r.code()), Err("lifecycle_faulted"));
    }
}

/// What is on disk: each attempt as it was last kept.
#[derive(Debug, Default)]
struct Disk {
    kept: std::collections::BTreeMap<String, DispatchAttempt>,
    full: bool,
}

#[derive(Debug, Clone, Default)]
struct Record(std::sync::Arc<std::sync::Mutex<Disk>>);

impl AttemptRecord for Record {
    fn keep(&mut self, attempt: &DispatchAttempt) -> Result<(), AttemptNotKept> {
        let mut disk = self.0.lock().unwrap();
        if disk.full {
            return Err(AttemptNotKept);
        }
        disk.kept
            .insert(attempt.attempt_id.clone(), attempt.clone());
        Ok(())
    }

    fn forget(&mut self, attempt_id: &str) -> Result<(), AttemptNotKept> {
        self.0.lock().unwrap().kept.remove(attempt_id);
        Ok(())
    }
}

#[test]
fn an_order_is_on_disk_before_it_is_sent_and_until_it_is_answered() {
    let mock = Mock::default();
    let broker = adapter(&mock, false);
    let mut call = Call::live();
    let record = Record::default();
    let disk = std::sync::Arc::clone(&record.0);
    let mut before = router();
    before.keep_attempts(Box::new(record.clone()));

    // A full disk: nothing opens, a cancel goes.
    disk.lock().unwrap().full = true;
    mock.answer("/v3/order/place", 200, &ACK());
    let refused = place(&mut before, &broker, &limit_order(), &call, 91);
    assert_eq!(refused.map_err(|r| r.code()), Err("attempt_not_kept"));
    assert!(mock.sent().is_empty());
    let cancel = op_payload(&[("_op", text("cancel")), ("order_id", text("7"))]);
    let context = mint(&cancel, &call.identity, "upstox", 92);
    let _ = run(before.cancel(&broker, context, cancel, &call.write_call()));
    assert_eq!(mock.sent().len(), 1);
    disk.lock().unwrap().full = false;

    let mut before = router();
    before.keep_attempts(Box::new(record.clone()));
    place(&mut before, &broker, &limit_order(), &call, 93).unwrap();
    assert!(disk.lock().unwrap().kept.is_empty(), "answered");
    mock.answer("/v3/order/place", 200, &json!({"status": "success"}));
    assert!(place(&mut before, &broker, &limit_order(), &call, 94).is_err());
    let mut kept: Vec<_> = disk.lock().unwrap().kept.values().cloned().collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].state, DispatchState::OutcomeUnknown);

    // The same after a crash while the broker had not answered yet.
    kept[0].state = DispatchState::Invoked;
    // Delta's orders last until they are cancelled, so one is held for longer.
    kept[0].intent.adapter_id = "deltaexchange".to_owned();
    let mut at_delta = router();
    at_delta.restore_lifecycle(LifecycleLedger::of_kept(kept.clone()), now());
    at_delta.end_past_days(now().date().next_day().unwrap());
    assert_eq!(at_delta.lifecycle_faults().len(), 1);
    kept[0].intent.adapter_id = "upstox".to_owned();
    let kept_again = kept.clone();

    let mut after = router();
    after.keep_attempts(Box::new(record));
    after.restore_lifecycle(LifecycleLedger::of_kept(kept), now());
    mock.answer("/v3/order/place", 200, &ACK());
    let held = place(&mut after, &broker, &limit_order(), &call, 95);
    assert_eq!(held.map_err(|r| r.code()), Err("lifecycle_faulted"));

    // What the broker keeps for days is still open the next one.
    let mut for_days = kept_again.clone();
    for_days[0].intent.operation = KEPT_OPERATION.to_owned();
    let mut keeping = router();
    keeping.restore_lifecycle(LifecycleLedger::of_kept(for_days), now());
    keeping.end_past_days(now().date().next_day().unwrap());
    assert_eq!(keeping.lifecycle_faults().len(), 1);

    // Not on the same day, but on the next one.
    after.end_past_days(now().date());
    assert_eq!(after.lifecycle_faults().len(), 1);
    after.end_past_days(now().date().next_day().unwrap());
    assert!(disk.lock().unwrap().kept.is_empty());
    call.monotonic += Decimal::from(5);
    place(&mut after, &broker, &limit_order(), &call, 96).unwrap();
}

#[test]
fn an_order_the_broker_turned_down_is_not_unknown() {
    let mock = Mock::default();
    let broker = adapter(&mock, false);
    let mut router = router();
    let error = json!({"status": "error", "errors": [
        {"errorCode": "UDAPI100049", "message": "Not enough funds"}
    ]});
    for (seed, status) in [(70, 400), (71, 401), (72, 429)] {
        mock.answer("/v3/order/place", status, &error);
        let mut call = Call::live();
        call.monotonic += Decimal::from(seed);
        let refused = place(&mut router, &broker, &limit_order(), &call, seed);
        assert!(matches!(refused, Err(RouterRefusal::Broker(_))), "{status}");
        assert!(router.lifecycle_faults().is_empty(), "{status}");
    }
    mock.answer("/v3/order/place", 200, &ACK());
    place(&mut router, &broker, &limit_order(), &Call::live(), 73).unwrap();
    // The broker's own failure and its timeout say nothing about the order.
    for (seed, status) in [(74, 500), (75, 408)] {
        let mut router = self::router();
        mock.answer("/v3/order/place", status, &error);
        let failed = place(&mut router, &broker, &limit_order(), &Call::live(), seed);
        assert!(failed.is_err());
        assert_eq!(router.lifecycle_faults().len(), 1, "{status}");
    }
}

#[test]
fn a_ledger_carried_over_a_restart_holds_its_unknown_attempts() {
    let mock = Mock::default();
    mock.answer(
        "/v3/order/place",
        200,
        &json!({"status": "success", "data": {}}),
    );
    let broker = adapter(&mock, false);
    let mut before = router();
    let call = Call::live();
    assert!(place(&mut before, &broker, &limit_order(), &call, 89).is_err());

    // A new router (a new generation) given the kept ledger holds the fault.
    let mut after = router();
    assert_ne!(after.generation(), before.generation());
    after.restore_lifecycle(before.lifecycle().clone(), now());
    mock.answer("/v3/order/place", 200, &ACK());
    let refused = place(&mut after, &broker, &limit_order(), &call, 90);
    assert_eq!(refused.map_err(|r| r.code()), Err("lifecycle_faulted"));
}

// ---------------------------------------------------------------------------
// Extended verbs
// ---------------------------------------------------------------------------

use flinttrade_brokers::{GatedCancel, GatedModify, GatedPlace, GatedWrite, WriteSummary};
use flinttrade_core::safety::emergency::EMERGENCY_INTENT_SOURCE;
use flinttrade_core::safety::gate::gate_broker_write;

/// A broker that takes extended verbs and records each one.
#[derive(Default)]
struct Extended {
    executed: RefCell<Vec<String>>,
    answer: RefCell<Option<Result<WriteSummary, WriteError>>>,
}

impl Broker for Extended {
    fn id(&self) -> BrokerId {
        BrokerId::Upstox
    }
    fn supports_algo_tag(&self) -> bool {
        false
    }
    fn read_only(&self) -> bool {
        false
    }
    async fn place(&self, _: GatedPlace, _: &str) -> Result<PlaceAck, WriteError> {
        unreachable!()
    }
    async fn modify(&self, _: GatedModify) -> Result<(), WriteError> {
        unreachable!()
    }
    async fn cancel(&self, order: GatedCancel) -> Result<(), WriteError> {
        self.executed
            .borrow_mut()
            .push(format!("cancel {}", order.order_id()));
        Ok(())
    }
    async fn execute(&self, order: GatedWrite) -> Result<WriteSummary, WriteError> {
        self.executed.borrow_mut().push(order.verb().to_owned());
        self.answer.borrow_mut().take().unwrap_or_else(|| {
            Ok(WriteSummary {
                order_ids: Vec::new(),
                total: 1,
                success: 1,
                errors: Vec::new(),
            })
        })
    }
    async fn exiting_units(&self, _: &str, _: &str, _: &str, _: Side) -> Result<i64, WriteError> {
        Ok(0)
    }
    async fn net_position(&self, _: &str, _: &str, _: &str) -> Result<i64, WriteError> {
        Ok(0)
    }
    async fn order_status(&self, _: &str) -> Result<OrderStatus, WriteError> {
        Err(WriteError::ReadInvalid)
    }
}

fn verb_payload(verb: &str) -> Payload {
    op_payload(&[("_op", text(verb)), ("exchange", text("NSE"))])
}

fn mint_verb(verb: &str, payload: &Payload, identity: &RequestIdentity, seed: u8) -> SafetyContext {
    let secret = secret();
    let minting = Minting {
        secret: &secret,
        backend_incarnation: Some(INCARNATION),
        gate_bytes: [seed; 18],
        now: now(),
    };
    gate_broker_write(verb, payload, identity, "upstox", &options(), &minting).unwrap()
}

fn emergency_call() -> Call {
    let mut call = Call::live();
    call.identity.intent_source = Some(EMERGENCY_INTENT_SOURCE.to_owned());
    call
}

#[test]
fn execute_gated_reverifies_and_dispatches_an_extended_verb() {
    let broker = Extended::default();
    let mut router = router();
    let call = Call::live();

    let payload = verb_payload("cancel_all_orders");
    let context = mint_verb("cancel_all_orders", &payload, &call.identity, 91);
    let summary = run(router.execute_gated(
        &broker,
        "cancel_all_orders",
        context,
        payload.clone(),
        &call.write_call(),
    ))
    .unwrap();
    assert_eq!(summary.success, 1);
    assert_eq!(*broker.executed.borrow(), ["cancel_all_orders"]);
    let attempt = router.lifecycle().attempts().next().unwrap();
    assert_eq!(attempt.intent.operation, "cancel_all_orders");
    assert_eq!(attempt.state, DispatchState::Acknowledged);

    // The same context cannot dispatch twice.
    let context = mint_verb("cancel_all_orders", &payload, &call.identity, 91);
    let replay = run(router.execute_gated(
        &broker,
        "cancel_all_orders",
        context,
        payload,
        &call.write_call(),
    ));
    assert_eq!(replay.map_err(|r| r.code()), Err("gate_already_consumed"));

    // An extended verb that adds a position names no commodity, on any leg.
    let legs = |exchanges: [&str; 2]| {
        let leg = |exchange: &str| Value::Map([("exchange".into(), text(exchange))].into());
        op_payload(&[
            ("_op", text("place_multi_order")),
            ("orders", Value::List(exchanges.map(leg).to_vec())),
        ])
    };
    let payload = legs(["NFO", "MCX"]);
    let context = mint_verb("place_multi_order", &payload, &call.identity, 93);
    let refused = run(router.execute_gated(
        &broker,
        "place_multi_order",
        context,
        payload,
        &call.write_call(),
    ));
    assert_eq!(refused.map_err(|r| r.code()), Err("quantity_unit_unproven"));

    // Nor a quantity without its exchange, nor one on a commodity even when it
    // only reduces: the unit could turn it into a reversal.
    let mut seed = 120;
    let mut quantity = |verb: &str, exchange: Option<&str>, call: &Call| {
        seed += 1;
        let mut fields = vec![
            ("_op", text(verb)),
            ("order_id", text("250101000000001")),
            ("quantity", text("100")),
        ];
        fields.extend(exchange.map(|exchange| ("exchange", text(exchange))));
        let payload = op_payload(&fields);
        let context = mint_verb(verb, &payload, &call.identity, seed);
        run(router.execute_gated(&broker, verb, context, payload, &call.write_call()))
            .map(|_| ())
            .map_err(|refusal| refusal.code().to_owned())
    };
    let unproven = || Err("quantity_unit_unproven".to_owned());
    assert_eq!(quantity("modify_super_order", None, &call), unproven());
    assert_eq!(quantity("modify_forever", None, &call), unproven());
    assert_eq!(
        quantity("place_reducing_order", Some("MCX"), &call),
        unproven()
    );
    assert_eq!(quantity("place_reducing_order", Some("NFO"), &call), Ok(()));

    // A verb that is not an extended verb, or a payload for another verb.
    let payload = verb_payload("cancel_all_orders");
    let context = mint_verb("cancel_all_orders", &payload, &call.identity, 92);
    let refused = run(router.execute_gated(
        &broker,
        "place_order",
        context,
        payload.clone(),
        &call.write_call(),
    ));
    assert_eq!(refused.map_err(|r| r.code()), Err("unknown_write_verb"));
    let context = mint_verb("cancel_all_orders", &payload, &call.identity, 93);
    let refused = run(router.execute_gated(
        &broker,
        "exit_all_positions",
        context,
        payload,
        &call.write_call(),
    ));
    assert_eq!(refused.map_err(|r| r.code()), Err("write_verb_mismatch"));

    // A context minted for one verb's payload does not verify for another's.
    let signed = verb_payload("exit_all_positions");
    let context = mint_verb("exit_all_positions", &signed, &call.identity, 94);
    let refused = run(router.execute_gated(
        &broker,
        "cancel_all_orders",
        context,
        verb_payload("cancel_all_orders"),
        &call.write_call(),
    ));
    assert_eq!(refused.map_err(|r| r.code()), Err("verification_failed"));

    // An adapter without the verb refuses it; nothing is sent.
    let mock = Mock::default();
    let payload = verb_payload("convert_position");
    let context = mint_verb("convert_position", &payload, &call.identity, 95);
    let refused = run(router.execute_gated(
        &adapter(&mock, false),
        "convert_position",
        context,
        payload,
        &call.write_call(),
    ));
    assert_eq!(refused.map_err(|r| r.code()), Err("unsupported_capability"));
    assert!(mock.sent().is_empty());
    assert_eq!(
        *broker.executed.borrow(),
        ["cancel_all_orders", "place_reducing_order"]
    );
}

#[test]
fn execute_gated_holds_the_latches_and_the_acl_for_ordinary_writes() {
    let broker = Extended::default();
    let mut call = Call::live();
    call.kill_switch.activate("operator");
    let payload = verb_payload("cancel_all_orders");
    let context = mint_verb("cancel_all_orders", &payload, &call.identity, 96);
    let refused = run(router().execute_gated(
        &broker,
        "cancel_all_orders",
        context,
        payload,
        &call.write_call(),
    ));
    assert_eq!(refused.map_err(|r| r.code()), Err("kill_switch_active"));

    let mut call = Call::live();
    call.acls = AccountAcls::new();
    let payload = verb_payload("cancel_all_orders");
    let context = mint_verb("cancel_all_orders", &payload, &call.identity, 97);
    let refused = run(router().execute_gated(
        &broker,
        "cancel_all_orders",
        context,
        payload,
        &call.write_call(),
    ));
    assert_eq!(refused.map_err(|r| r.code()), Err("account_not_authorised"));
    assert!(broker.executed.borrow().is_empty());
}

#[test]
fn emergency_writes_pass_the_latches_but_only_as_reducing_verbs() {
    let broker = Extended::default();
    let mut router = router();
    let mut call = emergency_call();
    call.kill_switch.activate("operator");
    call.mtm.latch("upstox:A1", Some(date!(2026 - 12 - 21)));

    for (seed, verb) in [(100, "cancel_all_orders"), (101, "exit_all_positions")] {
        let payload = verb_payload(verb);
        let context = mint_verb(verb, &payload, &call.identity, seed);
        run(router.execute_gated(&broker, verb, context, payload, &call.write_call())).unwrap();
    }
    // A verb that is not reducing is refused even with the emergency source.
    let payload = verb_payload("place_multi_order");
    let context = mint_verb("place_multi_order", &payload, &call.identity, 102);
    let refused = run(router.execute_gated(
        &broker,
        "place_multi_order",
        context,
        payload,
        &call.write_call(),
    ));
    assert_eq!(
        refused.map_err(|r| r.code()),
        Err("emergency_verb_not_reducing")
    );

    // The emergency cancel of one order.
    let cancel = op_payload(&[
        ("_op", text("cancel_order")),
        ("order_id", text("250101000000009")),
    ]);
    let context = mint(&cancel, &call.identity, "upstox", 103);
    run(router.emergency_cancel(&broker, context, cancel.clone(), &call.write_call())).unwrap();
    assert_eq!(
        *broker.executed.borrow(),
        [
            "cancel_all_orders",
            "exit_all_positions",
            "cancel 250101000000009"
        ]
    );
    // Upstox counts the three with its other orders of that second.
    let placing = Mock::default();
    placing.answer("/v3/order/place", 200, &ACK());
    let ordinary = Call::live();
    for seed in 120..127 {
        place(
            &mut router,
            &adapter(&placing, false),
            &limit_order(),
            &ordinary,
            seed,
        )
        .unwrap();
    }
    let refused = place(
        &mut router,
        &adapter(&placing, false),
        &limit_order(),
        &ordinary,
        127,
    );
    assert_eq!(refused.map_err(|r| r.code()), Err("order_budget_exceeded"));
    // Not minted as an emergency, the emergency path refuses it.
    let ordinary = Call::live();
    let context = mint(&cancel, &ordinary.identity, "upstox", 104);
    let refused = run(router.emergency_cancel(&broker, context, cancel, &ordinary.write_call()));
    assert_eq!(
        refused.map_err(|r| r.code()),
        Err("emergency_intent_required")
    );
    // The ACL still holds for an emergency write.
    let mut unlisted = emergency_call();
    unlisted.acls = AccountAcls::new();
    let payload = verb_payload("cancel_all_orders");
    let context = mint_verb("cancel_all_orders", &payload, &unlisted.identity, 105);
    let refused = run(router.execute_gated(
        &broker,
        "cancel_all_orders",
        context,
        payload,
        &unlisted.write_call(),
    ));
    assert_eq!(refused.map_err(|r| r.code()), Err("account_not_authorised"));
}

// ---------------------------------------------------------------------------
// Recovery: the operator's decision, audited, cleared by this router
// ---------------------------------------------------------------------------

use flinttrade_core::safety::lifecycle::{Decision, ObservedOrder, ResolutionOutcome};

#[test]
fn an_unknown_outcome_is_recovered_only_through_an_audited_decision_and_this_routers_clear() {
    let mock = Mock::default();
    mock.answer(
        "/v3/order/place",
        200,
        &json!({"status": "success", "data": {}}),
    );
    let broker = adapter(&mock, false);
    let mut router = router();
    let call = Call::live();
    assert!(place(&mut router, &broker, &limit_order(), &call, 110).is_err());
    let attempt = router.lifecycle().unresolved_outcomes()[0].clone();
    let intent = attempt.intent.items[0].clone();

    // The order turns up in a forced reconciliation after the call.
    let later = IstDateTime::from_offset(now().as_offset() + time::Duration::seconds(30));
    let row = ObservedOrder {
        broker_order_id: "250101000000042".to_owned(),
        symbol: Some(intent.symbol.clone()),
        exchange: Some(intent.exchange.clone()),
        product: Some(intent.product.clone()),
        action: Some(intent.action.clone()),
        price_type: Some(intent.price_type.clone()),
        variety: Some(intent.variety.clone()),
        validity: Some(intent.validity.clone()),
        strategy: Some(intent.strategy.clone()),
        quantity: Some(intent.quantity),
        price: Some(intent.price),
        trigger_price: Some(intent.trigger_price),
        status: "OPEN".to_owned(),
    };
    let generation = router
        .record_snapshot("upstox", "A1", &[row], later)
        .unwrap();
    let decision = Decision {
        attempt_id: attempt.attempt_id.clone(),
        adapter_id: "upstox".to_owned(),
        account_id: "A1".to_owned(),
        business_date: date!(2026 - 12 - 21),
        outcome: ResolutionOutcome::Applied,
        broker_order_ids: vec!["250101000000042".to_owned()],
        broker_order_item_indexes: Vec::new(),
        not_applied_item_indexes: Vec::new(),
        actor_type: "user".to_owned(),
        actor_id: "operator".to_owned(),
        note: String::new(),
        required_generation: Some(generation),
    };
    let pending = router.prepare_resolution(&decision).unwrap();
    let rid = pending.resolution_id;
    // Before audit the router clears nothing.
    assert!(
        router
            .clear_lifecycle_fault(&attempt.attempt_id, &rid, "upstox:A1")
            .is_err()
    );
    let audit = |reference: &str, _: &str, _: &str| reference == "audit-1";
    router.finalize_resolution(&rid, "audit-1", &audit).unwrap();
    // Still blocked: the router's fault holds.
    mock.answer("/v3/order/place", 200, &ACK());
    let blocked = place(&mut router, &broker, &limit_order(), &call, 111);
    assert_eq!(blocked.map_err(|r| r.code()), Err("lifecycle_faulted"));

    // Only the exact selector clears it.
    assert!(
        router
            .clear_lifecycle_fault(&attempt.attempt_id, &rid, "upstox:A2")
            .is_err()
    );
    let receipt = router
        .clear_lifecycle_fault(&attempt.attempt_id, &rid, "upstox:A1")
        .unwrap()
        .unwrap();
    assert_eq!(receipt.router_generation, router.generation());
    // Another router's generation does not stand by this receipt.
    assert!(!another_router().verify_lifecycle_fault_clear(&receipt));
    // The decision is not committed yet, so writes stay blocked.
    let blocked = place(&mut router, &broker, &limit_order(), &call, 112);
    assert_eq!(
        blocked.map_err(|r| r.code()),
        Err("lifecycle_outcome_unresolved")
    );
    router.complete_resolution(&rid, &receipt, &audit).unwrap();
    place(&mut router, &broker, &limit_order(), &call, 113).unwrap();
}

fn another_router() -> WriteRouter {
    router()
}
