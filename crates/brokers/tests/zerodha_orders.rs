//! Zerodha's order requests and answers, through the router and the gate,
//! against an account that behaves like Zerodha's: it slices an order at the
//! freeze quantity, fills market orders, and may answer late or refuse.
//! Nothing reaches a network; the answers have the shapes of Kite Connect's
//! documentation.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use flinttrade_brokers::broker::InstrumentResolver;
use flinttrade_brokers::emergency::{
    EmergencyDispatcher, EmergencyEnv, EmergencyTarget, Readiness, activate_kill_switch,
};
use flinttrade_brokers::live::LiveBand;
use flinttrade_brokers::router::{
    AccountAcls, RouterRefusal, WriteCall, WriteLatches, WriteRouter,
};
use flinttrade_brokers::zerodha::{KiteWire, ZerodhaAdapter};
use flinttrade_brokers::{Broker, WriteError};
use flinttrade_core::brokers::{BrokerErrorKind, OrderStatus};
use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::safety::algo_tag::{AlgoTagConfig, AlgoTagGuard};
use flinttrade_core::safety::emergency::DispatchResult;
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
use time::macros::{date, time};

fn run<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("a fake future waited"),
    }
}

const CALL: &str = "NFO:NIFTY26DEC26000CE";
const PUT: &str = "NFO:NIFTY26DEC26000PE";
const SHARE: &str = "NSE:SBIN";
const CRUDE: &str = "MCX:CRUDEOIL26DECFUT";
/// The most units of one exchange order, and the slices Kite makes of one.
const FREEZE: i64 = 1_800;
const SLICES: i64 = 10;

#[derive(Debug, Clone)]
struct Order {
    id: String,
    key: String,
    product: String,
    variety: String,
    buys: bool,
    quantity: i64,
    filled: i64,
    status: &'static str,
    tag: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct Held {
    overnight: i64,
    bought: i64,
    sold: i64,
}

impl Held {
    const fn net(&self) -> i64 {
        self.overnight + self.bought - self.sold
    }
}

#[derive(Default)]
struct Account {
    orders: RefCell<Vec<Order>>,
    triggers: RefCell<Vec<(u64, &'static str)>>,
    held: RefCell<BTreeMap<(String, String), Held>>,
    /// Margin-funded shares carried from an earlier day: held, and used.
    funded: RefCell<BTreeMap<String, (i64, i64)>>,
    sent: RefCell<Vec<Request>>,
    /// What the next writes are refused with, by status and Kite's class.
    refusals: RefCell<VecDeque<(u16, &'static str)>>,
    /// The next exit is placed but its answer is lost.
    lose_next: Cell<bool>,
    /// The next exit places only its first slice.
    first_slice_only: Cell<bool>,
    /// The next sliced exits have every slice refused.
    no_slices: Cell<u32>,
    holdings_unread: Cell<bool>,
    /// The resting triggers cannot be read.
    triggers_unread: Cell<bool>,
    books_unread: Cell<bool>,
    millis: Cell<u64>,
}

fn form(request: &Request) -> BTreeMap<&str, &str> {
    match request.body() {
        Body::Form(fields) => fields
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect(),
        _ => BTreeMap::new(),
    }
}

fn refused(status: u16, class: &str) -> Error {
    kiteconnect::error::ApiError::new(class.into(), "Kite's own words", status, None).into()
}

fn split(key: &str) -> (&str, &str) {
    key.split_once(':').unwrap()
}

impl Account {
    fn holding(self, key: &str, product: &str, net: i64) -> Self {
        self.held.borrow_mut().insert(
            (key.to_owned(), product.to_owned()),
            Held {
                overnight: net,
                ..Held::default()
            },
        );
        self
    }

    fn resting(self, id: &str, key: &str, variety: &str) -> Self {
        self.orders.borrow_mut().push(Order {
            id: id.to_owned(),
            key: key.to_owned(),
            product: "NRML".to_owned(),
            variety: variety.to_owned(),
            buys: true,
            quantity: 65,
            filled: 0,
            status: if variety == "amo" {
                "AMO REQ RECEIVED"
            } else {
                "OPEN"
            },
            tag: None,
        });
        self
    }

    fn net(&self, key: &str) -> i64 {
        self.held
            .borrow()
            .iter()
            .filter(|((held, _), _)| held == key)
            .map(|(_, held)| held.net())
            .sum()
    }

    /// Every write, as its method, path and form.
    fn writes(&self) -> Vec<String> {
        self.sent
            .borrow()
            .iter()
            .filter(|request| request.method().as_str() != "GET")
            .map(|request| {
                let fields = form(request);
                let part = |name: &str| fields.get(name).copied().unwrap_or("-").to_owned();
                if request.method().as_str() == "POST" {
                    format!(
                        "{}:{} {} {} {}",
                        part("exchange"),
                        part("tradingsymbol"),
                        part("product"),
                        part("transaction_type"),
                        part("quantity")
                    )
                } else {
                    format!("{} {}", request.method(), request.path())
                }
            })
            .collect()
    }

    fn place(&self, fields: &BTreeMap<&str, &str>) -> Result<Value, Error> {
        assert_eq!(fields["order_type"], "MARKET");
        // Kite takes no market order by API without it.
        assert_eq!(fields["market_protection"], "-1");
        assert_eq!(fields["autoslice"], "true");
        let tag = fields["tag"];
        assert!(tag.len() <= 20 && tag.bytes().all(|b| b.is_ascii_alphanumeric()));
        let key = format!("{}:{}", fields["exchange"], fields["tradingsymbol"]);
        let product = fields["product"];
        let buys = fields["transaction_type"] == "BUY";
        let mut left: i64 = fields["quantity"].parse().unwrap();
        if left > FREEZE * SLICES {
            return Err(refused(400, "InputException"));
        }
        let first_only = self.first_slice_only.replace(false);
        let sliced = left > FREEZE;
        let none = self.no_slices.get();
        if sliced && none > 0 {
            self.no_slices.set(none - 1);
            let refused = json!({"error": {
                "code": 400, "error_type": "MarginException", "message": "short", "data": null
            }});
            return Ok(json!({"order_id": "1914227164488687616", "children": [refused, refused]}));
        }
        let mut children = Vec::new();
        while left > 0 {
            let quantity = left.min(FREEZE);
            left -= quantity;
            if first_only && !children.is_empty() {
                children.push(json!({"error": {
                    "code": 400, "error_type": "MarginException", "message": "short", "data": null
                }}));
                continue;
            }
            let id = format!("9{:03}", self.orders.borrow().len());
            self.orders.borrow_mut().push(Order {
                id: id.clone(),
                key: key.clone(),
                product: product.to_owned(),
                variety: "regular".to_owned(),
                buys,
                quantity,
                filled: quantity,
                status: "COMPLETE",
                tag: Some(tag.to_owned()),
            });
            let mut held = self.held.borrow_mut();
            let row = held.entry((key.clone(), product.to_owned())).or_default();
            if buys {
                row.bought += quantity;
            } else {
                row.sold += quantity;
            }
            children.push(json!({"order_id": id}));
        }
        if self.lose_next.replace(false) {
            return Err(Error::Transport("cut off".into()));
        }
        Ok(if sliced {
            // The parent is not an order of its own in the book.
            json!({"order_id": "1914227164488687616", "children": children})
        } else {
            children.remove(0)
        })
    }

    fn answer(&self, request: &Request) -> Result<Value, Error> {
        let path = request.path();
        let method = request.method().as_str();
        if method != "GET"
            && let Some((status, class)) = self.refusals.borrow_mut().pop_front()
        {
            return Err(refused(status, class));
        }
        match (method, path) {
            ("GET", "/orders") if self.books_unread.get() => Err(refused(503, "NetworkException")),
            ("GET", "/orders") => Ok(self
                .orders
                .borrow()
                .iter()
                .map(|order| {
                    let (exchange, symbol) = split(&order.key);
                    json!({
                        "order_id": order.id, "parent_order_id": null,
                        "exchange": exchange, "tradingsymbol": symbol,
                        "product": order.product, "variety": order.variety,
                        "transaction_type": if order.buys { "BUY" } else { "SELL" },
                        "order_type": "MARKET", "quantity": order.quantity,
                        "filled_quantity": order.filled,
                        "status": order.status, "tag": order.tag,
                    })
                })
                .collect()),
            ("GET", "/gtt/triggers") if self.triggers_unread.get() => {
                Err(refused(503, "NetworkException"))
            }
            ("GET", "/gtt/triggers") => Ok(self
                .triggers
                .borrow()
                .iter()
                .map(|(id, status)| json!({"id": id, "status": status}))
                .collect()),
            ("GET", "/portfolio/positions") => {
                let net: Value = self
                    .held
                    .borrow()
                    .iter()
                    .map(|((key, product), held)| {
                        let (exchange, symbol) = split(key);
                        json!({
                            "exchange": exchange, "tradingsymbol": symbol, "product": product,
                            "quantity": held.net(), "overnight_quantity": held.overnight,
                            "multiplier": 1, "day_buy_quantity": held.bought,
                            "day_sell_quantity": held.sold,
                        })
                    })
                    .collect();
                Ok(json!({"net": net, "day": []}))
            }
            ("GET", "/portfolio/holdings") => {
                if self.holdings_unread.get() {
                    return Err(refused(503, "NetworkException"));
                }
                Ok(self
                    .funded
                    .borrow()
                    .iter()
                    .map(|(key, (quantity, used))| {
                        let (exchange, symbol) = split(key);
                        json!({
                            "exchange": exchange, "tradingsymbol": symbol, "quantity": 5,
                            "mtf": {"quantity": quantity, "used_quantity": used},
                        })
                    })
                    .collect())
            }
            ("POST", "/orders/regular") => self.place(&form(request)),
            ("DELETE", path) if path.starts_with("/gtt/triggers/") => {
                let id: u64 = path["/gtt/triggers/".len()..].parse().unwrap();
                self.triggers.borrow_mut().retain(|(held, _)| *held != id);
                Ok(json!({"trigger_id": id}))
            }
            ("DELETE", path) => {
                let mut orders = self.orders.borrow_mut();
                let order = orders
                    .iter_mut()
                    .find(|order| path == format!("/orders/{}/{}", order.variety, order.id))
                    .ok_or_else(|| refused(400, "OrderException"))?;
                order.status = "CANCELLED";
                Ok(json!({"order_id": order.id}))
            }
            ("PUT", _) => Ok(json!({"order_id": "1"})),
            (method, path) => panic!("{method} {path}"),
        }
    }
}

impl KiteWire for &Account {
    async fn send(&self, request: Request) -> Result<Value, Error> {
        self.sent.borrow_mut().push(request.clone());
        self.answer(&request)
    }
}

struct Names;

impl InstrumentResolver for Names {
    fn instrument_key(&self, symbol: &str, exchange: &str) -> Option<String> {
        match (exchange, symbol) {
            ("NSE", "SBIN") => Some(SHARE.to_owned()),
            ("NFO", "NIFTY29DEC2626000CE") => Some(CALL.to_owned()),
            // A file that names it wrongly.
            ("NSE", "WRONG") => Some(CALL.to_owned()),
            _ => None,
        }
    }

    fn most_per_order(&self, key: &str) -> Option<u64> {
        (key == CALL).then_some(FREEZE.unsigned_abs())
    }
}

// ---------------------------------------------------------------------------
// One order
// ---------------------------------------------------------------------------

fn now() -> IstDateTime {
    IstDateTime::new(date!(2026 - 12 - 28), time!(11:00))
}

fn identity() -> RequestIdentity {
    RequestIdentity {
        jti: "jti-op".to_owned(),
        actor_type: ActorType::Human,
        actor_id: "operator".to_owned(),
        mode: Mode::Live,
        intent_source: None,
        external_nonce_hash: None,
    }
}

fn router() -> WriteRouter {
    WriteRouter::new(
        AlgoTagGuard::new(Vec::<(String, AlgoTagConfig)>::new()),
        OrderRateLimiter::new(Vec::<(String, Option<Decimal>)>::new()),
        LiveBand::l1_default(),
    )
}

fn acls() -> AccountAcls {
    let mut acls = AccountAcls::new();
    acls.set("zerodha", "A1", ["operator"]);
    acls
}

enum Write {
    Place,
    Modify,
    Cancel,
}

/// Signs `payload` and sends it through the router.
fn send(account: &Account, verb: &Write, payload: Payload) -> Result<Vec<String>, RouterRefusal> {
    let adapter = ZerodhaAdapter::new(account, Names, false);
    let secret = GateSecret::new(&[9; 32]).unwrap();
    let request = identity();
    let context = gate_order(
        &payload,
        &request,
        "zerodha",
        &GateOptions {
            account_id: "A1".to_owned(),
            ..GateOptions::default()
        },
        &Minting {
            secret: &secret,
            backend_incarnation: Some("backend-1"),
            gate_bytes: [3; 18],
            now: now(),
        },
    )
    .unwrap();
    let (kill_switch, mtm, acls) = (KillSwitch::new(), MtmLatches::new(), acls());
    let call = WriteCall {
        latches: WriteLatches {
            kill_switch: &kill_switch,
            mtm: &mtm,
        },
        acls: &acls,
        request: &request,
        adapter_id: "zerodha",
        account_id: "A1",
        boundary: Boundary {
            secret: &secret,
            backend_incarnation: Some("backend-1"),
            now: now(),
        },
        monotonic: Decimal::ONE,
        today: date!(2026 - 12 - 28),
        last_price: Some(Decimal::from(800)),
        shares: 0,
    };
    let mut router = router();
    match verb {
        Write::Place => {
            run(router.place(&adapter, context, payload, &call)).map(|ack| ack.order_ids)
        }
        Write::Modify => run(router.modify(&adapter, context, payload, &call)).map(|_| Vec::new()),
        Write::Cancel => run(router.cancel(&adapter, context, payload, &call)).map(|()| Vec::new()),
    }
}

fn limit(symbol: &str, exchange: &str) -> GateOrder {
    let mut order = GateOrder::new(symbol, "BUY");
    order.exchange = exchange.to_owned();
    order.product = "CNC".to_owned();
    order.pricetype = "LIMIT".to_owned();
    order.price = "801.050".to_owned();
    order.quantity = "10".to_owned();
    order
}

fn payload(fields: &[(&str, &str)]) -> Payload {
    Payload::new(
        fields
            .iter()
            .map(|(name, value)| ((*name).to_owned(), Field::Text((*value).to_owned())))
            .collect(),
    )
}

fn broker_error(refusal: RouterRefusal) -> WriteError {
    match refusal {
        RouterRefusal::Broker(error) | RouterRefusal::Payload(error) => error,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_limit_order_goes_out_with_its_exact_price() {
    let account = Account::default();
    account.sent.borrow_mut().clear();
    // The stand-in only fills market exits, so only the request is read.
    account
        .refusals
        .borrow_mut()
        .push_back((400, "MarginException"));
    let error = send(&account, &Write::Place, limit("SBIN", "NSE").payload()).unwrap_err();
    let sent = account.sent.borrow();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].method().as_str(), "POST");
    assert_eq!(sent[0].path(), "/orders/regular");
    assert_eq!(
        form(&sent[0]),
        BTreeMap::from([
            ("exchange", "NSE"),
            ("tradingsymbol", "SBIN"),
            ("transaction_type", "BUY"),
            ("order_type", "LIMIT"),
            ("product", "CNC"),
            ("quantity", "10"),
            ("price", "801.05"),
            ("validity", "DAY"),
        ])
    );
    let error = broker_error(error);
    assert!(error.refused() && !error.too_fast());
    assert!(matches!(
        &error,
        WriteError::Broker { kind: BrokerErrorKind::InsufficientFunds, status: 400, broker_code, .. }
            if broker_code == "MarginException"
    ));
    assert!(!error.to_string().contains("own words"));
}

#[test]
fn what_kite_cannot_take_is_refused_before_anything_is_sent() {
    let account = Account::default();
    let refused = |change: &dyn Fn(&mut GateOrder)| {
        let mut order = limit("SBIN", "NSE");
        change(&mut order);
        let error = broker_error(send(&account, &Write::Place, order.payload()).unwrap_err());
        assert!(error.sent_nothing(), "{error:?}");
        error
    };
    for (error, change) in [
        (
            WriteError::InstrumentUnresolved,
            &(|order: &mut GateOrder| order.symbol = "NOSUCH".to_owned())
                as &dyn Fn(&mut GateOrder),
        ),
        (WriteError::InstrumentUnresolved, &|order| {
            order.symbol = "WRONG".to_owned();
        }),
        (WriteError::VarietyNotPorted, &|order| {
            order.variety = "gtt".to_owned();
        }),
        (WriteError::VarietyRefused, &|order| {
            order.variety = "bracket".to_owned();
        }),
        (WriteError::UnsupportedValidity, &|order| {
            order.validity = Some("TTL".to_owned());
        }),
    ] {
        assert_eq!(refused(change), error);
    }
    assert!(account.sent.borrow().is_empty());
}

#[test]
fn an_answer_that_says_nothing_is_never_a_refusal() {
    for status in [500, 503, 504] {
        let account = Account::default();
        account
            .refusals
            .borrow_mut()
            .push_back((status, "NetworkException"));
        let error = send(&account, &Write::Place, limit("SBIN", "NSE").payload()).unwrap_err();
        let error = broker_error(error);
        assert!(!error.refused() && !error.sent_nothing(), "{status}");
        assert_eq!(account.sent.borrow().len(), 1, "sent once");
    }
}

#[test]
fn shares_that_need_authorising_are_a_refusal() {
    let account = Account::default();
    account
        .refusals
        .borrow_mut()
        .push_back((428, "HoldingException"));
    let error = send(&account, &Write::Place, limit("SBIN", "NSE").payload()).unwrap_err();
    assert!(matches!(
        broker_error(error),
        WriteError::Broker {
            kind: BrokerErrorKind::InvalidQuantity,
            status: 428,
            ..
        }
    ));
}

#[test]
fn a_change_names_the_orders_own_variety_and_says_the_whole_order() {
    for variety in ["regular", "amo"] {
        let account = Account::default().resting("151220000000000", SHARE, variety);
        let change = payload(&[
            ("_op", "modify"),
            ("order_id", "151220000000000"),
            ("symbol", "SBIN"),
            ("exchange", "NSE"),
            ("action", "BUY"),
            ("product", "NRML"),
            ("pricetype", "SL"),
            ("quantity", "20"),
            ("price", "802.50"),
            ("trigger_price", "801"),
        ]);
        send(&account, &Write::Modify, change).unwrap();
        let sent = account.sent.borrow();
        let write = sent.last().unwrap();
        assert_eq!(write.method().as_str(), "PUT");
        assert_eq!(write.path(), format!("/orders/{variety}/151220000000000"));
        assert_eq!(
            form(write),
            BTreeMap::from([
                ("order_type", "SL"),
                ("quantity", "20"),
                ("price", "802.5"),
                ("trigger_price", "801"),
                ("validity", "DAY"),
            ])
        );
    }
}

#[test]
fn a_cancel_names_the_orders_own_variety() {
    let account = Account::default().resting("7", SHARE, "amo");
    let cancel = || payload(&[("_op", "cancel"), ("order_id", "7")]);
    send(&account, &Write::Cancel, cancel()).unwrap();
    assert_eq!(account.writes(), ["DELETE /orders/amo/7"]);

    // An order Kite does not show is not guessed at.
    let account = Account::default();
    let error = broker_error(send(&account, &Write::Cancel, cancel()).unwrap_err());
    assert_eq!(error, WriteError::OrderUnconfirmed);
    assert!(error.sent_nothing());
    account.books_unread.set(true);
    let error = broker_error(send(&account, &Write::Cancel, cancel()).unwrap_err());
    assert_eq!(error, WriteError::OrderUnconfirmed);
    assert!(account.writes().is_empty());
}

#[test]
fn an_orders_state_and_a_contracts_position_are_read() {
    let account = Account::default()
        .resting("7", CALL, "regular")
        .holding(CALL, "NRML", 130)
        .holding(CALL, "MIS", -65)
        .holding(SHARE, "MTF", 0);
    account
        .held
        .borrow_mut()
        .get_mut(&(SHARE.to_owned(), "MTF".to_owned()))
        .unwrap()
        .bought = 3;
    account
        .funded
        .borrow_mut()
        .insert(SHARE.to_owned(), (100, 40));
    account.orders.borrow_mut()[0].filled = 5;
    let adapter = ZerodhaAdapter::new(&account, Names, false);
    assert_eq!(
        run(adapter.order_status("7")),
        Ok(OrderStatus::PartiallyFilled)
    );
    assert_eq!(run(adapter.order_status("8")), Err(WriteError::ReadInvalid));
    let net = |symbol, exchange, product| run(adapter.net_position(symbol, exchange, product));
    assert_eq!(net("NIFTY29DEC2626000CE", "NFO", "NRML"), Ok(130));
    assert_eq!(net("NIFTY29DEC2626000CE", "NFO", "MIS"), Ok(-65));
    // Bought today, and what is left of what was carried.
    assert_eq!(net("SBIN", "NSE", "MTF"), Ok(63));
    assert_eq!(net("SBIN", "NSE", "CNC"), Ok(0));
}

#[test]
fn what_waiting_orders_would_close_is_read() {
    let account = Account::default().resting("7", CALL, "regular");
    account.orders.borrow_mut()[0].filled = 5;
    let units = |product, side| {
        let adapter = ZerodhaAdapter::new(&account, Names, false);
        run(adapter.exiting_units("NIFTY29DEC2626000CE", "NFO", product, side))
    };
    assert_eq!(units("NRML", Side::Buy), Ok(60));
    assert_eq!(units("NRML", Side::Sell), Ok(0));
    assert_eq!(units("MIS", Side::Buy), Ok(0));
    account.orders.borrow_mut()[0].status = "CANCELLED";
    assert_eq!(units("NRML", Side::Buy), Ok(0));
}

// ---------------------------------------------------------------------------
// The kill switch
// ---------------------------------------------------------------------------

fn close_everything(account: &Account) -> DispatchResult {
    let adapter = ZerodhaAdapter::new(account, Names, false);
    let secret = GateSecret::new(&[9; 32]).unwrap();
    let mut seed = 0_u16;
    let mut bytes = || {
        seed += 1;
        let mut bytes = [0; 18];
        bytes[..2].copy_from_slice(&seed.to_be_bytes());
        bytes
    };
    let clock = || {
        let millis = i64::try_from(account.millis.get()).unwrap();
        let at = now().as_offset() + time::Duration::milliseconds(millis);
        (IstDateTime::from_offset(at), Decimal::new(millis, 3))
    };
    let acls = acls();
    let mut env = EmergencyEnv {
        secret: &secret,
        backend_incarnation: Some("backend-1"),
        clock: &clock,
        pause: &|wait: Duration| {
            let millis = u64::try_from(wait.as_millis()).unwrap();
            account.millis.set(account.millis.get() + millis);
            Box::pin(std::future::ready(()))
        },
        acls: &acls,
        gate_bytes: &mut bytes,
    };
    let target = EmergencyTarget {
        request: identity(),
        adapter_id: "zerodha".to_owned(),
        account_id: "A1".to_owned(),
    };
    run(activate_kill_switch(
        &mut KillSwitch::new(),
        &MtmLatches::new(),
        "stop",
        Readiness {
            journal_ready: true,
            writes_drained: true,
        },
        Some(&mut EmergencyDispatcher::default()),
        &mut router(),
        &[(target, &adapter)],
        &mut env,
    ))
    .1
}

fn closed(account: &Account) {
    let result = close_everything(account);
    assert!(result.complete(), "{:?}", result.failure_codes());
}

#[test]
fn it_cancels_what_rests_then_buys_back_shorts_then_sells_longs() {
    let account = Account::default()
        .holding(CALL, "NRML", 130)
        .holding(PUT, "NRML", -65)
        .holding(SHARE, "MIS", 10)
        .resting("1", CALL, "regular")
        .resting("2", SHARE, "amo");
    account
        .triggers
        .borrow_mut()
        .extend([(112_127, "active"), (105_099, "triggered")]);
    closed(&account);
    assert_eq!(
        account.writes(),
        [
            "DELETE /orders/regular/1",
            "DELETE /orders/amo/2",
            "DELETE /gtt/triggers/112127",
            "NFO:NIFTY26DEC26000PE NRML BUY 65",
            "NFO:NIFTY26DEC26000CE NRML SELL 130",
            "NSE:SBIN MIS SELL 10",
        ]
    );
}

#[test]
fn a_persons_own_tag_is_not_taken_for_an_exit_of_ours() {
    let account = Account::default()
        .holding(CALL, "NRML", 130)
        .resting("1", CALL, "regular");
    if let Some(order) = account.orders.borrow_mut().first_mut() {
        order.tag = Some("FTESTSTRATEGYXXN1".to_owned());
        order.buys = false;
    }
    closed(&account);
    assert_eq!(
        account.writes(),
        [
            "DELETE /orders/regular/1",
            "NFO:NIFTY26DEC26000CE NRML SELL 130",
        ]
    );
}

#[test]
fn a_position_over_ten_slices_is_closed_in_turns() {
    let account = Account::default().holding(CALL, "NRML", 19_500);
    closed(&account);
    assert_eq!(
        account.writes(),
        [
            "NFO:NIFTY26DEC26000CE NRML SELL 18000",
            "NFO:NIFTY26DEC26000CE NRML SELL 1500",
        ]
    );
}

#[test]
fn what_some_slices_left_is_asked_for_again() {
    let account = Account::default().holding(CALL, "NRML", 4_550);
    account.first_slice_only.set(true);
    closed(&account);
    assert_eq!(
        account.writes(),
        [
            "NFO:NIFTY26DEC26000CE NRML SELL 4550",
            "NFO:NIFTY26DEC26000CE NRML SELL 2750",
        ]
    );
}

#[test]
fn an_exit_whose_answer_is_lost_is_not_sent_again() {
    let account = Account::default().holding(CALL, "NRML", 4_550);
    account.lose_next.set(true);
    closed(&account);
    assert_eq!(account.writes().len(), 1);
    assert_eq!(account.net(CALL), 0);
}

#[test]
fn a_refused_exit_is_tried_three_times_and_then_said() {
    let account = Account::default().holding(CALL, "NRML", 65);
    account
        .refusals
        .borrow_mut()
        .extend([(400, "MarginException"); 9]);
    assert!(!close_everything(&account).complete());
    assert_eq!(account.writes().len(), 3);

    // Every slice refused is the exit refused.
    let account = Account::default().holding(CALL, "NRML", 1_950);
    account.no_slices.set(1);
    closed(&account);
    assert_eq!(account.writes().len(), 2);
    let account = Account::default().holding(CALL, "NRML", 1_950);
    account.no_slices.set(9);
    assert!(!close_everything(&account).complete());
    assert_eq!(account.writes().len(), 3);
}

#[test]
fn margin_funded_shares_are_sold_once() {
    // Forty of a hundred carried were sold today, and three bought.
    let account = Account::default();
    account
        .funded
        .borrow_mut()
        .insert(SHARE.to_owned(), (100, 40));
    account.held.borrow_mut().insert(
        (SHARE.to_owned(), "MTF".to_owned()),
        Held {
            overnight: 0,
            bought: 3,
            sold: 40,
        },
    );
    closed(&account);
    assert_eq!(account.writes(), ["NSE:SBIN MTF SELL 63"]);

    // Unread, they may be open: the rest is closed and it is said.
    let account = Account::default().holding(CALL, "NRML", 65);
    account.holdings_unread.set(true);
    assert!(!close_everything(&account).complete());
    assert_eq!(account.net(CALL), 0);
}

#[test]
fn delivery_shares_sold_today_are_not_bought_back() {
    let account = Account::default().holding(SHARE, "CNC", -10);
    closed(&account);
    assert!(account.writes().is_empty());
}

#[test]
fn a_commodity_or_currency_position_is_left_and_said() {
    for uncounted in [CRUDE, "CDS:USDINR27JANFUT"] {
        let account = Account::default()
            .holding(uncounted, "NRML", 1)
            .holding(CALL, "NRML", 65);
        assert!(!close_everything(&account).complete());
        assert_eq!(account.writes(), ["NFO:NIFTY26DEC26000CE NRML SELL 65"]);
    }
}

#[test]
fn triggers_that_cannot_be_read_do_not_hold_back_the_close() {
    let account = Account::default()
        .holding(CALL, "NRML", 65)
        .resting("1", SHARE, "regular");
    account.triggers.borrow_mut().push((112_127, "active"));
    account.triggers_unread.set(true);
    // One may still be waiting, so it is not called finished.
    assert!(!close_everything(&account).complete());
    assert_eq!(
        account.writes(),
        [
            "DELETE /orders/regular/1",
            "NFO:NIFTY26DEC26000CE NRML SELL 65"
        ]
    );
}
