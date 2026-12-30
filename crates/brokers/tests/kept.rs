//! Exits left with a broker for days: the requests through the router and
//! the gate, and the lists of what waits, against stand-ins. Every token and
//! account here is made up; the answers have the shapes of the brokers' own
//! documentation.

mod support;

use std::cell::RefCell;

use flinttrade_brokers::broker::InstrumentResolver;
use flinttrade_brokers::dhan::{DhanAccount, DhanAdapter};
use flinttrade_brokers::kept::{CANCEL_VARIETY, Kept, KeptReads, with_entry_id};
use flinttrade_brokers::live::LiveBand;
use flinttrade_brokers::router::{
    AccountAcls, RouterRefusal, WriteCall, WriteLatches, WriteRouter,
};
use flinttrade_brokers::tradesmart::{TradeSmartAccount, TradeSmartAdapter};
use flinttrade_brokers::transport::{Request as Sent, Response, Transport, TransportError};
use flinttrade_brokers::upstox::{UpstoxAccount, UpstoxAdapter, UpstoxSession};
use flinttrade_brokers::zerodha::{KiteWire, ZerodhaAccount, ZerodhaAdapter};
use flinttrade_brokers::{
    AccessToken, Broker, BrokerSession, PlaceAck, ReadError, WriteError, groww::GrowwAccount,
};
use flinttrade_core::codes::{Exchange, Product, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::safety::algo_tag::{AlgoTagConfig, AlgoTagGuard};
use flinttrade_core::safety::gate::{
    ActorType, Boundary, GateOptions, GateOrder, GateSecret, Minting, Mode, Payload,
    RequestIdentity, Value as Field, gate_order,
};
use flinttrade_core::safety::kill::KillSwitch;
use flinttrade_core::safety::mtm::MtmLatches;
use flinttrade_core::safety::rate::OrderRateLimiter;
use kiteconnect::{Body, Error, Request};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use support::{number, run, stand_in};
use time::macros::{date, datetime, time};
use upstox_client::apis::configuration::Configuration;

/// The most units the exchange takes in one order here.
const FREEZE: u64 = 5_000;

struct Names(&'static str);

impl InstrumentResolver for Names {
    fn instrument_key(&self, _: &str, _: &str) -> Option<String> {
        Some(self.0.to_owned())
    }

    fn most_per_order(&self, _: &str) -> Option<u64> {
        Some(FREEZE)
    }

    fn trading_symbol(&self, _: &str) -> Option<String> {
        Some("SBIN-EQ".to_owned())
    }
}

/// Answers every request with the same words and keeps what was sent.
struct Wire<T> {
    answer: Value,
    sent: RefCell<Vec<T>>,
}

impl<T> Wire<T> {
    fn new(answer: Value) -> Self {
        Self {
            answer,
            sent: RefCell::default(),
        }
    }
}

impl KiteWire for &Wire<Request> {
    async fn send(&self, request: Request) -> Result<Value, Error> {
        self.sent.borrow_mut().push(request);
        Ok(self.answer.clone())
    }
}

impl Transport for &Wire<Sent> {
    async fn send(&self, _: &AccessToken, request: &Sent) -> Result<Response, TransportError> {
        self.sent.borrow_mut().push(request.clone());
        Ok(Response {
            status: 200,
            reason: String::new(),
            body: self.answer.to_string(),
        })
    }
}

fn zerodha(wire: &Wire<Request>) -> ZerodhaAdapter<&Wire<Request>, Names> {
    ZerodhaAdapter::new(wire, Names("NSE:SBIN"), false)
}

fn upstox(wire: &Wire<Sent>) -> UpstoxAdapter<&Wire<Sent>, Names> {
    let session = UpstoxSession::new(AccessToken::new("made-up-token".to_owned()), false);
    UpstoxAdapter::new(wire, Names("NSE_EQ|INE062A01020"), session)
}

/// A stop under ten shares: wakes at 695, sells down to 694.50.
fn stop() -> GateOrder {
    let mut order = GateOrder::new("SBIN", "SELL");
    order.exchange = "NSE".into();
    order.product = "CNC".into();
    order.pricetype = "SL".into();
    order.trigger_price = "695".into();
    order.price = "694.50".into();
    order.quantity = "10".into();
    order.variety = "gtt".into();
    order.exit_only = true;
    order
}

fn target() -> GateOrder {
    let mut order = stop();
    order.pricetype = "LIMIT".into();
    order.trigger_price = "0".into();
    order.price = "760".into();
    order
}

fn pair() -> GateOrder {
    let mut order = stop();
    order.target_price = "760".into();
    order
}

struct Desk {
    router: WriteRouter,
    last: Option<Decimal>,
    room: i64,
    kill_switch: KillSwitch,
    seed: u8,
}

impl Desk {
    fn new() -> Self {
        let none: Vec<(String, AlgoTagConfig)> = Vec::new();
        let caps: Vec<(String, Option<Decimal>)> = Vec::new();
        Self {
            router: WriteRouter::new(
                AlgoTagGuard::new(none),
                OrderRateLimiter::new(caps),
                LiveBand::l1_default(),
            ),
            last: Some(number("720")),
            room: 10,
            kill_switch: KillSwitch::new(),
            seed: 0,
        }
    }

    fn keep(&mut self, broker: &impl Broker, order: &GateOrder) -> Result<PlaceAck, RouterRefusal> {
        self.write(broker, order.payload(), "keep")
    }

    fn enter(
        &mut self,
        broker: &impl Broker,
        order: &GateOrder,
    ) -> Result<PlaceAck, RouterRefusal> {
        self.write(broker, order.payload(), "place")
    }

    fn cancel(&mut self, broker: &impl Broker, id: &str) -> Result<(), RouterRefusal> {
        let text = |text: &str| Field::Text(text.to_owned());
        let payload = Payload::new(
            [
                ("_op".to_owned(), text("cancel")),
                ("order_id".to_owned(), text(id)),
                ("variety".to_owned(), text(CANCEL_VARIETY)),
            ]
            .into(),
        );
        self.write(broker, payload, "cancel").map(|_| ())
    }

    fn write(
        &mut self,
        broker: &impl Broker,
        payload: Payload,
        what: &str,
    ) -> Result<PlaceAck, RouterRefusal> {
        self.seed += 1;
        let secret = GateSecret::new(&[7; 32]).unwrap();
        let identity = RequestIdentity {
            jti: "jti-1".to_owned(),
            actor_type: ActorType::Human,
            actor_id: "person-1".to_owned(),
            mode: Mode::Live,
            intent_source: None,
            external_nonce_hash: None,
        };
        let now = IstDateTime::new(date!(2026 - 12 - 30), time!(10:30));
        let options = GateOptions {
            account_id: "A1".to_owned(),
            ..GateOptions::default()
        };
        let minting = Minting {
            secret: &secret,
            backend_incarnation: Some("backend-1"),
            gate_bytes: [self.seed; 18],
            now,
        };
        let adapter_id = broker.id().code();
        let context = gate_order(&payload, &identity, adapter_id, &options, &minting).unwrap();
        let mut acls = AccountAcls::new();
        acls.set(adapter_id, "A1", ["person-1"]);
        let call = WriteCall {
            latches: WriteLatches {
                kill_switch: &self.kill_switch,
                mtm: &MtmLatches::new(),
            },
            acls: &acls,
            request: &identity,
            adapter_id,
            account_id: "A1",
            boundary: Boundary {
                secret: &secret,
                backend_incarnation: Some("backend-1"),
                now,
            },
            monotonic: Decimal::from(1_000 + i64::from(self.seed) * 100),
            today: date!(2026 - 12 - 30),
            last_price: self.last,
            shares: 0,
        };
        if what == "place" {
            return run(self.router.place(broker, context, payload, &call));
        }
        if what == "cancel" {
            run(self.router.cancel(broker, context, payload, &call))?;
            return Ok(PlaceAck {
                order_ids: Vec::new(),
            });
        }
        run(self
            .router
            .place_kept(broker, context, payload, &call, self.room))
    }
}

fn form(request: &Request) -> (String, Value, Value) {
    let Body::Form(fields) = request.body() else {
        panic!("not a form");
    };
    let field = |name: &str| {
        let found = fields.iter().find(|(field, _)| field == name);
        found.expect(name).1.clone()
    };
    let read = |name: &str| serde_json::from_str(&field(name)).expect("json");
    (field("type"), read("condition"), read("orders"))
}

fn leg(price: f64) -> Value {
    json!({"exchange": "NSE", "tradingsymbol": "SBIN", "transaction_type": "SELL",
        "quantity": 10, "order_type": "LIMIT", "product": "CNC", "price": price})
}

#[test]
fn zerodha_keeps_a_stop_a_target_and_the_two_as_a_pair() {
    let cases = [
        (stop(), "single", json!([695]), json!([leg(694.5)])),
        (target(), "single", json!([760]), json!([leg(760.0)])),
        (
            pair(),
            "two-leg",
            json!([695, 760]),
            json!([leg(694.5), leg(760.0)]),
        ),
    ];
    for (order, kind, triggers, legs) in cases {
        let wire = Wire::new(json!({"trigger_id": 112_127}));
        let ack = Desk::new().keep(&zerodha(&wire), &order).expect("kept");
        assert_eq!(ack.order_ids, ["112127"]);
        let sent = wire.sent.borrow();
        assert_eq!((sent.len(), sent[0].path()), (1, "/gtt/triggers"));
        let (told, condition, orders) = form(&sent[0]);
        assert_eq!(told, kind);
        assert_eq!(condition["trigger_values"], triggers);
        assert_eq!(condition["last_price"], json!(720));
        assert_eq!(condition["tradingsymbol"], "SBIN");
        for (order, leg) in orders
            .as_array()
            .unwrap()
            .iter()
            .zip(legs.as_array().unwrap())
        {
            assert_eq!(order["price"].as_f64(), leg["price"].as_f64());
            assert_eq!(order["transaction_type"], leg["transaction_type"]);
            assert_eq!(
                (&order["quantity"], &order["product"], &order["order_type"]),
                (&leg["quantity"], &leg["product"], &leg["order_type"])
            );
        }
        assert_eq!(
            orders.as_array().unwrap().len(),
            legs.as_array().unwrap().len()
        );
    }
}

#[test]
fn upstox_keeps_one_of_them_at_its_trigger_price() {
    let answer = json!({"status": "success", "data": {"gtt_order_ids": ["GTT-C2512300001"]}});
    let mut at_trigger = stop();
    at_trigger.price = "695".into();
    for (order, way, price) in [(at_trigger, "BELOW", 695), (target(), "ABOVE", 760)] {
        let wire = Wire::new(answer.clone());
        let ack = Desk::new().keep(&upstox(&wire), &order).expect("kept");
        assert_eq!(ack.order_ids, ["GTT-C2512300001"]);
        let sent = wire.sent.borrow();
        assert_eq!(sent[0].path, "/v3/order/gtt/place");
        let body: Value = serde_json::from_str(sent[0].body.as_deref().unwrap()).unwrap();
        assert_eq!(
            body,
            json!({"type": "SINGLE", "quantity": 10, "product": "D",
                "rules": [{"strategy": "ENTRY", "trigger_type": way, "trigger_price": price}],
                "instrument_token": "NSE_EQ|INE062A01020", "transaction_type": "SELL"})
        );
    }
    // It would sell at 695 what was asked to go down to 694.50.
    let wire = Wire::new(answer);
    for (order, refusal) in [
        (stop(), WriteError::BadPrice),
        (pair(), WriteError::VarietyRefused),
    ] {
        let refused = Desk::new().keep(&upstox(&wire), &order);
        assert_eq!(refused, Err(RouterRefusal::Broker(refusal)));
    }
    assert!(wire.sent.borrow().is_empty());
}

fn json_in(request: &str) -> Value {
    let body = request.split_once("\r\n\r\n").expect("a body").1;
    serde_json::from_str(body).expect("json")
}

#[test]
fn dhan_keeps_a_stop_a_target_and_the_two_as_a_pair() {
    let of = |flag: &str, more: &Value| {
        let mut body = json!({"dhanClientId": "AB1234", "orderFlag": flag,
            "transactionType": "SELL", "exchangeSegment": "NSE_EQ", "productType": "CNC",
            "orderType": "LIMIT", "validity": "DAY", "securityId": "3045", "quantity": 10,
            "disclosedQuantity": 0});
        let more = more.as_object().expect("object").clone();
        body.as_object_mut().expect("object").extend(more);
        body
    };
    let placed = r#"{"orderId": "5132208051112", "orderStatus": "PENDING"}"#;
    for (order, body) in [
        (
            stop(),
            of("SINGLE", &json!({"price": 694.5, "triggerPrice": 695})),
        ),
        (
            target(),
            of("SINGLE", &json!({"price": 760, "triggerPrice": 760})),
        ),
        (
            pair(),
            of(
                "OCO",
                &json!({"price": 760, "triggerPrice": 760, "price1": 694.5,
                "triggerPrice1": 695, "quantity1": 10}),
            ),
        ),
    ] {
        let server = stand_in(&[(200, placed), (202, placed)]);
        let account = DhanAccount::new(&server.base).expect("client");
        let wire = account.wire(&session("made-up-token"));
        let broker = DhanAdapter::new(wire, Names("NSE_EQ|3045"), false);
        let mut desk = Desk::new();
        let ack = desk.keep(&broker, &order).expect("kept");
        assert_eq!(ack.order_ids, ["5132208051112"]);
        desk.cancel(&broker, "5132208051112").expect("cancelled");
        let sent = server.sent();
        assert!(sent[0].starts_with("POST /v2/forever/orders "));
        assert_eq!(json_in(&sent[0]), body);
        assert!(sent[1].starts_with("DELETE /v2/forever/orders/5132208051112 "));
    }
}

/// Buys ten shares at 700 with a stop at 690 that follows the price in steps
/// of 2, and a target at 760.
fn whole() -> GateOrder {
    let mut order = GateOrder::new("SBIN", "BUY");
    order.exchange = "NSE".into();
    order.product = "MIS".into();
    order.pricetype = "LIMIT".into();
    order.price = "700".into();
    order.quantity = "10".into();
    order.variety = "super".into();
    order.stop_loss_price = "690".into();
    order.target_price = "760".into();
    order.trailing_jump = "2".into();
    order
}

#[test]
fn an_entry_goes_to_dhan_in_one_order_with_its_stop_target_and_trail() {
    let placed = r#"{"orderId": "5132208051112", "orderStatus": "PENDING"}"#;
    let server = stand_in(&[(200, placed), (202, placed)]);
    let account = DhanAccount::new(&server.base).expect("client");
    let wire = account.wire(&session("made-up-token"));
    let broker = DhanAdapter::new(wire, Names("NSE_EQ|3045"), false);
    let mut desk = Desk::new();
    let ack = desk.enter(&broker, &whole()).expect("placed");
    assert_eq!(ack.order_ids, ["5132208051112"]);
    desk.cancel(&broker, &with_entry_id("5132208051112"))
        .expect("cancelled");
    let sent = server.sent();
    assert!(sent[0].starts_with("POST /v2/super/orders "));
    let mut body = json_in(&sent[0]);
    body.as_object_mut()
        .expect("object")
        .remove("correlationId");
    assert_eq!(
        body,
        json!({"dhanClientId": "AB1234", "transactionType": "BUY",
            "exchangeSegment": "NSE_EQ", "productType": "INTRADAY", "orderType": "LIMIT",
            "securityId": "3045", "quantity": 10, "price": 700, "targetPrice": 760,
            "stopLossPrice": 690, "trailingJump": 2})
    );
    // Its stop and target go with it.
    assert!(sent[1].starts_with("DELETE /v2/super/orders/5132208051112/ENTRY_LEG "));
}

type Change = fn(&mut GateOrder);

#[test]
fn an_entry_whose_exits_do_not_fit_it_is_not_sent() {
    let server = stand_in(&[]);
    let account = DhanAccount::new(&server.base).expect("client");
    let wire = account.wire(&session("made-up-token"));
    let broker = DhanAdapter::new(wire, Names("NSE_EQ|3045"), false);
    let with = |change: Change| {
        let mut order = whole();
        change(&mut order);
        Desk::new().enter(&broker, &order).unwrap_err()
    };
    let bad: [(Change, WriteError); 8] = [
        (
            |order| order.stop_loss_price = "705".into(),
            WriteError::BadPrice,
        ),
        (
            |order| order.target_price = "695".into(),
            WriteError::BadPrice,
        ),
        (
            |order| order.target_price = "0".into(),
            WriteError::BadPrice,
        ),
        // Dhan lets a stop follow by no more than it lies from the entry.
        (
            |order| order.trailing_jump = "11".into(),
            WriteError::BadPrice,
        ),
        (
            |order| order.trailing_jump = "-1".into(),
            WriteError::BadPrice,
        ),
        // Two orders would each have a stop and target of their own.
        (
            |order| order.quantity = "5001".into(),
            WriteError::BadQuantity,
        ),
        (
            |order| order.validity = Some("IOC".into()),
            WriteError::UnsupportedValidity,
        ),
        (
            |order| order.disclosed_quantity = "5".into(),
            WriteError::BadDisclosedQuantity,
        ),
    ];
    for (change, error) in bad {
        assert_eq!(with(change), RouterRefusal::Broker(error));
    }
    // A broker that has no such order takes none of it.
    let wire = Wire::new(json!({"order_id": "1"}));
    let refused = Desk::new().enter(&zerodha(&wire), &whole()).unwrap_err();
    assert_eq!(refused, RouterRefusal::Broker(WriteError::VarietyRefused));
    assert!(wire.sent.borrow().is_empty());
}

#[test]
fn what_a_dhan_entry_brought_along_is_listed_for_the_units_that_filled() {
    let row = |id: &str, status: &str, filled: u32, legs: Value| {
        json!({"dhanClientId": "AB1234", "orderId": id, "orderStatus": status,
            "transactionType": "BUY", "exchangeSegment": "NSE_EQ", "productType": "INTRADAY",
            "orderType": "LIMIT", "tradingSymbol": "SBIN", "securityId": "3045", "quantity": 10,
            "remainingQuantity": 10 - filled, "filledQty": filled, "price": 700,
            "targetPrice": 760, "stopLossPrice": 690, "trailingJump": 2, "legName": "ENTRY_LEG",
            "legDetails": legs})
    };
    let leg = |name: &str, status: &str, price: u32, filled: u32| {
        json!({"orderId": "1", "legName": name, "orderStatus": status, "price": price,
            "filledQty": filled})
    };
    let resting = json!([
        leg("STOP_LOSS_LEG", "PENDING", 694, 0),
        leg("TARGET_LEG", "PENDING", 760, 0)
    ]);
    let part = json!([
        leg("STOP_LOSS_LEG", "CANCELLED", 694, 0),
        leg("TARGET_LEG", "PART_TRADED", 760, 3)
    ]);
    let done = json!([
        leg("STOP_LOSS_LEG", "CANCELLED", 694, 0),
        leg("TARGET_LEG", "TRADED", 760, 10)
    ]);
    let mut unread = row("9", "PART_TRADED", 4, resting.clone());
    unread["filledQty"] = Value::Null;
    let body = json!([
        row("1", "PENDING", 0, json!([])),
        row("2", "PART_TRADED", 4, resting.clone()),
        row("3", "TRADED", 10, resting.clone()),
        row("4", "TRADED", 10, part),
        row("5", "TRADED", 10, done),
        row("6", "CANCELLED", 0, json!([])),
        // The rest of the entry was cancelled; what filled still has them.
        row("7", "CANCELLED", 4, resting),
        // No word of its exits: they may still wait.
        row("8", "TRADED", 10, json!([])),
        unread,
    ]);
    let server = stand_in(&[(200, "[]"), (200, &body.to_string())]);
    let account = DhanAccount::new(&server.base).expect("client");
    let book = run(account.kept(&session("made-up-token"))).expect("read");
    let told: Vec<_> = (book.rows.iter())
        .map(|kept| {
            let low = kept.triggers[0].to_string();
            let quantity = kept.quantity.to_string();
            (
                kept.id.clone(),
                quantity,
                kept.entry_left.map(|left| left.to_string()),
                low,
            )
        })
        .collect();
    let is = |id: &str, quantity: &str, left: &str, low: &str| {
        (
            format!("super-{id}"),
            quantity.to_owned(),
            Some(left.to_owned()),
            low.to_owned(),
        )
    };
    assert_eq!(
        told,
        [
            is("1", "0", "10", "690"),
            is("2", "4", "6", "694"),
            is("3", "10", "0", "694"),
            is("4", "7", "0", "694"),
            is("7", "4", "0", "694"),
            is("8", "10", "0", "690"),
        ]
    );
    assert!(
        book.rows
            .iter()
            .all(|kept| kept.side == Side::Sell && kept.product == Product::Mis)
    );
    assert_eq!(book.unread.len(), 1);
}

fn unescape(text: &str) -> String {
    let mut parts = text.split('%');
    let mut out = parts.next().unwrap_or_default().as_bytes().to_vec();
    for part in parts {
        let (hex, rest) = part.split_at(2);
        out.push(u8::from_str_radix(hex, 16).expect("hex"));
        out.extend(rest.as_bytes());
    }
    String::from_utf8(out).expect("text")
}

/// What a request to TradeSmart asks for.
fn asked_of_tradesmart(request: &str) -> Value {
    let body = request.split_once("\r\n\r\n").expect("a body").1;
    let data = body.strip_prefix("jData=").expect("jData");
    let data = data.split("&jKey=").next().expect("data");
    serde_json::from_str(&unescape(data)).expect("json")
}

#[test]
fn tradesmart_keeps_a_stop_a_target_and_the_two_as_a_pair() {
    let placed = r#"{"stat": "Oi created", "al_id": "26123000000001"}"#;
    let of_pair = r#"{"stat": "OI created", "al_id": "26123000000001"}"#;
    let gone = r#"{"stat": "OI deleted", "al_id": "26123000000001"}"#;
    let cases = [
        (stop(), placed, "PlaceGTTOrder", "LTP_B_O", "CancelGTTOrder"),
        (
            target(),
            placed,
            "PlaceGTTOrder",
            "LTP_A_O",
            "CancelGTTOrder",
        ),
        (
            pair(),
            of_pair,
            "PlaceOCOOrder",
            "LMT_SOB_O",
            "CancelOCOOrder",
        ),
    ];
    for (order, answer, place, kind, cancel) in cases {
        let list = json!([{"stat": "Ok", "al_id": "26123000000001", "ai_t": kind}]);
        let server = stand_in(&[(200, answer), (200, &list.to_string()), (200, gone)]);
        let account = TradeSmartAccount::new(&server.base);
        let wire = account.wire(&session("made-up-token")).expect("client");
        let broker = TradeSmartAdapter::new(wire, Names("NSE|3045"), false);
        let mut desk = Desk::new();
        let ack = desk.keep(&broker, &order).expect("kept");
        assert_eq!(ack.order_ids, ["26123000000001"]);
        desk.cancel(&broker, "26123000000001").expect("cancelled");
        let sent = server.sent();
        let path = |request: &str| request.split(' ').nth(1).map(str::to_owned);
        assert!(path(&sent[0]).is_some_and(|path| path.ends_with(place)));
        assert!(path(&sent[2]).is_some_and(|path| path.ends_with(cancel)));
        let asked = asked_of_tradesmart(&sent[0]);
        assert_eq!(
            (&asked["exch"], &asked["tsym"], &asked["validity"]),
            (&json!("NSE"), &json!("SBIN-EQ"), &json!("GTT"))
        );
        if kind == "LMT_SOB_O" {
            let price = |leg: &str| (asked[leg]["prc"].clone(), asked[leg]["qty"].clone());
            assert_eq!(price("place_order_params"), (json!("694.5"), json!("10")));
            assert_eq!(
                price("place_order_params_leg2"),
                (json!("760"), json!("10"))
            );
        } else {
            assert_eq!(asked["ai_t"], kind);
            assert_eq!(asked["trantype"], "S");
        }
    }
    // What its SDK has no product for is not sent.
    let account = TradeSmartAccount::new("http://127.0.0.1:9");
    let wire = account.wire(&session("made-up-token")).expect("client");
    let broker = TradeSmartAdapter::new(wire, Names("NSE|3045"), false);
    let mut funded = stop();
    funded.product = "MTF".into();
    assert_eq!(
        Desk::new().keep(&broker, &funded),
        Err(RouterRefusal::Broker(WriteError::UnsupportedProduct))
    );
}

#[test]
fn nothing_is_kept_for_more_than_is_held_and_free() {
    let wire = Wire::new(json!({"trigger_id": 1}));
    let mut desk = Desk::new();
    desk.room = 4;
    desk.keep(&zerodha(&wire), &pair()).expect("cut");
    let (_, _, orders) = form(&wire.sent.borrow()[0]);
    assert_eq!(
        (&orders[0]["quantity"], &orders[1]["quantity"]),
        (&json!(4), &json!(4))
    );
    for room in [0, -10] {
        desk.room = room;
        let refused = desk.keep(&zerodha(&wire), &pair());
        assert!(matches!(refused, Err(RouterRefusal::ExitPositionClosed(_))));
    }
    assert_eq!(wire.sent.borrow().len(), 1);
}

#[test]
fn one_that_would_fire_at_once_or_blindly_is_not_sent() {
    let wire = Wire::new(json!({"trigger_id": 1}));
    // The price is through the stop, past the target, or not known.
    for (last, code) in [
        (Some("690"), "bad_price"),
        (Some("765"), "bad_price"),
        (None, "live_no_reference_price"),
    ] {
        let mut desk = Desk::new();
        desk.last = last.map(number);
        let refused = desk.keep(&zerodha(&wire), &pair()).unwrap_err();
        assert_eq!(refused.code(), code, "{last:?}");
    }
    // A leg over the freeze quantity would be turned down as it fires.
    let mut desk = Desk::new();
    desk.room = 9_000;
    let mut large = pair();
    large.quantity = "5001".into();
    let refused = desk.keep(&zerodha(&wire), &large).unwrap_err();
    assert_eq!(refused, RouterRefusal::Broker(WriteError::BadQuantity));
    let mut entry = pair();
    entry.exit_only = false;
    let refused = Desk::new().keep(&zerodha(&wire), &entry).unwrap_err();
    assert_eq!(refused, RouterRefusal::Payload(WriteError::VarietyRefused));
    let desk = &mut Desk::new();
    let _ = desk.kill_switch.activate("test");
    let refused = desk.keep(&zerodha(&wire), &pair()).unwrap_err();
    assert_eq!(refused, RouterRefusal::KillSwitchActive);
    assert!(wire.sent.borrow().is_empty());
}

#[test]
fn an_answer_without_an_id_holds_the_account_back() {
    let wire = Wire::new(json!({}));
    let mut desk = Desk::new();
    let lost = desk.keep(&zerodha(&wire), &stop());
    assert_eq!(lost, Err(RouterRefusal::Broker(WriteError::AckInvalid)));
    let next = desk.keep(&zerodha(&wire), &stop());
    assert_eq!(next, Err(RouterRefusal::LifecycleFaulted));
    assert_eq!(wire.sent.borrow().len(), 1, "never sent twice");
}

fn session(token: &str) -> BrokerSession {
    BrokerSession {
        user_id: "AB1234".to_owned(),
        token: AccessToken::new(token.to_owned()),
        read_only: false,
        expires_at: datetime!(2026-12-31 06:00 +5:30),
    }
}

#[test]
fn zerodhas_waiting_exits_are_listed_and_its_finished_ones_are_not() {
    let order = |price: f64| {
        json!({"exchange": "NSE", "tradingsymbol": "SBIN", "product": "CNC",
        "order_type": "LIMIT", "transaction_type": "SELL", "quantity": 10, "price": price,
        "result": null})
    };
    let row = |id: u64, status: &str, orders: Value| {
        json!({"id": id, "user_id": "AB1234", "type": "two-leg", "status": status,
            "created_at": "2026-12-30 10:30:00", "expires_at": "2027-12-30 00:00:00",
            "condition": {"exchange": "NSE", "last_price": 720, "tradingsymbol": "SBIN",
                "trigger_values": [760, 695.05], "instrument_token": 779_521},
            "orders": orders, "meta": null})
    };
    let both = json!([order(694.5), order(760.0)]);
    let body = json!({"status": "success", "data": [
        row(112_127, "active", both.clone()),
        row(105_099, "triggered", both),
        row(105_100, "active", json!([])),
    ]});
    let server = stand_in(&[(200, &body.to_string())]);
    let account = ZerodhaAccount::new(&server.base);
    let book = run(account.kept(&session("made-up-key:made-up-token"))).expect("read");
    assert!(server.sent()[0].starts_with("GET /gtt/triggers "));
    let kept = Kept {
        id: "112127".to_owned(),
        symbol: "SBIN".to_owned(),
        exchange: Exchange::Nse,
        instrument: "NSE:SBIN".to_owned(),
        side: Side::Sell,
        product: Product::Cnc,
        quantity: number("10"),
        triggers: vec![number("695.05"), number("760")],
        expires_at: Some("2027-12-30 00:00:00".to_owned()),
        entry_left: None,
    };
    assert_eq!(book.rows, [kept]);
    assert_eq!(book.unread.len(), 1, "one without a leg is not passed over");
}

#[test]
fn upstoxs_waiting_orders_are_listed_side_by_side() {
    let rule = |strategy: &str, side: &str, price: f64| {
        json!({"strategy": strategy, "status": "SCHEDULED", "trigger_type": "ABOVE",
            "trigger_price": price, "transaction_type": side, "order_id": null})
    };
    let row = |id: &str, ends: u64, rules: Value| {
        json!({"type": "MULTIPLE", "exchange": "NSE_EQ", "quantity": 10, "product": "D",
            "rules": rules, "trading_symbol": "SBIN", "gtt_order_id": id,
            "instrument_token": "NSE_EQ|INE062A01020",
            "expires_at": ends, "created_at": 1_767_033_000_000_u64})
    };
    let body = json!({"status": "success", "data": [
        row("GTT-1", 1_798_569_000_000, json!([rule("ENTRY", "SELL", 695.0)])),
        row("GTT-2", 1_798_569_000_000_000, json!([rule("ENTRY", "BUY", 700.0), rule("TARGET", "SELL", 760.0),
            rule("STOPLOSS", "SELL", 690.0)])),
        row("GTT-3", 1_798_569_000_000, json!([])),
    ]});
    let server = stand_in(&[(200, &body.to_string())]);
    let mut configuration = Configuration::new();
    configuration.base_path.clone_from(&server.base);
    let account = UpstoxAccount::new(configuration);
    let book = run(account.kept(&session("made-up-token"))).expect("read");
    assert!(server.sent()[0].starts_with("GET /v3/order/gtt "));
    let told: Vec<_> = (book.rows.iter())
        .map(|kept| (kept.id.as_str(), kept.side, kept.triggers.clone()))
        .collect();
    assert_eq!(
        told,
        [
            ("GTT-1", Side::Sell, vec![number("695")]),
            ("GTT-2", Side::Buy, vec![number("700")]),
            ("GTT-2", Side::Sell, vec![number("690"), number("760")]),
        ]
    );
    // Written in milliseconds, or in microseconds.
    for kept in &book.rows {
        assert_eq!(kept.expires_at.as_deref(), Some("2026-12-30 00:00:00"));
    }
    assert_eq!(book.unread.len(), 1);
}

#[test]
fn a_pair_at_dhan_is_one_and_what_is_over_is_not_listed() {
    let row = |id: &str, status: &str, trigger: f64, leg: &str| {
        json!({"dhanClientId": "AB1234", "orderId": id, "orderStatus": status,
            "transactionType": "SELL", "exchangeSegment": "NSE_EQ", "productType": "CNC",
            "orderType": "OCO", "tradingSymbol": "", "securityId": "3045", "quantity": 10,
            "price": trigger, "triggerPrice": trigger, "legName": leg})
    };
    let mut unread = row("4", "CONFIRM", 1.0, "ENTRY_LEG");
    unread["quantity"] = Value::Null;
    let body = json!([
        row("1", "CONFIRM", 760.0, "ENTRY_LEG"),
        row("1", "CONFIRM", 695.0, "TARGET_LEG"),
        row("2", "CANCELLED", 700.0, "ENTRY_LEG"),
        row("3", "PENDING", 700.0, "ENTRY_LEG"),
        unread,
    ]);
    let server = stand_in(&[(200, &body.to_string()), (200, "[]")]);
    let account = DhanAccount::new(&server.base).expect("client");
    let book = run(account.kept(&session("made-up-token"))).expect("read");
    assert!(server.sent()[0].starts_with("GET /v2/forever/orders "));
    assert!(server.sent()[1].starts_with("GET /v2/super/orders "));
    let told: Vec<_> = (book.rows.iter())
        .map(|kept| (kept.id.as_str(), kept.quantity, kept.triggers.clone()))
        .collect();
    assert_eq!(
        told,
        [
            ("1", number("10"), vec![number("695"), number("760")]),
            ("3", number("10"), vec![number("700")]),
        ]
    );
    assert_eq!(book.rows[0].instrument, "NSE_EQ|3045");
    assert_eq!(book.unread.len(), 1);
}

#[test]
fn tradesmarts_alerts_are_listed_whatever_wakes_them() {
    let leg = |price: &str| json!({"trantype": "S", "prctyp": "LMT", "qty": "10", "prc": price, "prd": "C"});
    let row = |id: &str, kind: &str, more: &Value| {
        let mut row = json!({"stat": "Ok", "al_id": id, "ai_t": kind, "exch": "NSE",
            "tsym": "SBIN-EQ", "token": "3045", "validity": "GTT"});
        let more = more.as_object().expect("object").clone();
        row.as_object_mut().expect("object").extend(more);
        row
    };
    let one = json!({"d": "695", "trantype": "S", "prctyp": "LMT", "prd": "C", "qty": "7"});
    let body = json!([
        row("1", "LTP_B_O", &one),
        row("2", "OI_A_O", &one),
        row(
            "3",
            "LMT_SOB_O",
            &json!({"place_order_params": leg("694.5"), "place_order_params_leg2": leg("760"),
            "oivariable": [{"d": "695", "var_name": "x"}, {"d": "760", "var_name": "y"}]})
        ),
        row("4", "LMT_SOB_O", &json!({})),
    ]);
    let server = stand_in(&[(200, &body.to_string())]);
    let account = TradeSmartAccount::new(&server.base);
    let book = run(account.kept(&session("made-up-token"))).expect("read");
    let told: Vec<_> = (book.rows.iter())
        .map(|kept| (kept.id.as_str(), kept.quantity, kept.triggers.clone()))
        .collect();
    assert_eq!(
        told,
        [
            ("1", number("7"), vec![number("695")]),
            ("2", number("7"), vec![]),
            ("3", number("10"), vec![number("695"), number("760")]),
        ]
    );
    let first = &book.rows[0];
    assert_eq!((first.side, first.product), (Side::Sell, Product::Cnc));
    assert_eq!(first.instrument, "NSE|3045");
    assert_eq!(book.unread.len(), 1);
}

#[test]
fn a_broker_that_is_not_asked_says_so() {
    let account = GrowwAccount::new("http://127.0.0.1:9").expect("client");
    let read = run(account.kept(&session("made-up-token")));
    assert_eq!(read, Err(ReadError::Unsupported));
}
