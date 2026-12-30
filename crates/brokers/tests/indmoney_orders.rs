//! INDmoney's order requests and answers, through the router, the gate and
//! FlintTrade's own client, against a server on loopback that behaves like
//! INDmoney's: it fills market orders, refuses one over the freeze quantity,
//! and may answer late or refuse. Every token and account here is made up;
//! the answers have the shapes of the INDstocks API's documents.

use std::cell::Cell;
use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::io::{BufRead, BufReader, Read, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use flinttrade_brokers::broker::InstrumentResolver;
use flinttrade_brokers::emergency::{
    EmergencyDispatcher, EmergencyEnv, EmergencyTarget, Readiness, activate_kill_switch,
};
use flinttrade_brokers::indmoney::{IndMoneyAccount, IndMoneyAdapter};
use flinttrade_brokers::live::LiveBand;
use flinttrade_brokers::router::{
    AccountAcls, RouterRefusal, WriteCall, WriteLatches, WriteRouter,
};
use flinttrade_brokers::{AccessToken, Broker, BrokerSession, WriteError};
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
use rust_decimal::Decimal;
use serde_json::{Value, json};
use time::macros::{date, datetime, time};

fn run<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

const CALL: &str = "NFO_43210";
const PUT: &str = "NFO_43211";
const SHARE: &str = "NSE_3045";
const CRUDE: &str = "MCX_500";
/// The most units of one exchange order.
const FREEZE: i64 = 1_800;

#[derive(Debug, Clone, Default)]
struct Order {
    id: String,
    key: String,
    product: String,
    buys: bool,
    quantity: i64,
    filled: i64,
    kind: String,
    status: &'static str,
    remarks: Option<String>,
    parent: Option<&'static str>,
    /// The trigger of its stop-loss leg.
    stop: &'static str,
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
struct Book {
    orders: Vec<Order>,
    /// By key and INDmoney's product.
    held: BTreeMap<(String, String), Held>,
    /// Whether the totals bought and sold leave out what was carried in.
    days_alone: bool,
    /// Whether a short's net comes with no sign.
    unsigned: bool,
    /// Whether positions name no exchange.
    unplaced: bool,
    /// Method, path and body of every request.
    sent: Vec<(String, String, Value)>,
    /// What the next writes are answered with, not done.
    refusals: VecDeque<(u16, String)>,
    /// Writes to do before the refusals begin.
    refuse_after: usize,
    /// The next order is placed but its answer is lost.
    lose_next: bool,
    /// Orders INDmoney takes and the exchange then refuses.
    rejects: usize,
    /// What a person leaves of the call right after the positions are read.
    by_hand: Option<i64>,
    /// The order book answers nothing that can be read.
    unread: bool,
}

fn failure(kind: &str) -> String {
    json!({"status": "error", "error_type": kind, "message": "INDmoney's own words"}).to_string()
}

/// INDmoney's exchange, segment and id for a key.
fn market(key: &str) -> (&'static str, &'static str, &str) {
    let (prefix, id) = key.split_once('_').unwrap();
    let (exchange, segment) = match prefix {
        "NSE" => ("NSE", "EQUITY"),
        "NFO" => ("NSE", "DERIVATIVE"),
        "BFO" => ("BSE", "DERIVATIVE"),
        "MCX" => ("MCX", "COMMODITY"),
        other => panic!("{other}"),
    };
    (exchange, segment, id)
}

impl Book {
    fn place(&mut self, path: &str, asked: &Value) -> (u16, Value) {
        let text = |name: &str| asked[name].as_str().unwrap().to_owned();
        let quantity = asked["qty"].as_i64().unwrap();
        let prefix = match (text("exchange").as_str(), text("segment").as_str()) {
            ("NSE", "EQUITY") => "NSE",
            ("NSE", "DERIVATIVE") => "NFO",
            ("BSE", "DERIVATIVE") => "BFO",
            other => panic!("{other:?}"),
        };
        let key = format!("{prefix}_{}", text("security_id"));
        if quantity > FREEZE && prefix != "NSE" {
            let error = json!({"status": "error", "error_type": "RequestValidationException",
                "message": "The order quantity exceeds the freeze limit."});
            return (400, error);
        }
        let start = if prefix == "NSE" { "EQ" } else { "DRV" };
        let id = format!("{start}-28131{:03}", self.orders.len());
        let rejected = self.rejects > 0;
        self.rejects = self.rejects.saturating_sub(1);
        let filled = !rejected && text("order_type") == "MARKET";
        let buys = text("txn_type") == "BUY";
        self.orders.push(Order {
            id: id.clone(),
            key: key.clone(),
            product: text("product"),
            buys,
            quantity,
            filled: if filled { quantity } else { 0 },
            kind: "LIMIT".to_owned(),
            status: match (rejected, filled) {
                (true, _) => "FAILED",
                (_, true) => "SUCCESS",
                _ => "PENDING",
            },
            remarks: asked["remarks"].as_str().map(ToOwned::to_owned),
            ..Order::default()
        });
        if filled {
            let row = self.held.entry((key, text("product"))).or_default();
            if buys {
                row.bought += quantity;
            } else {
                row.sold += quantity;
            }
        }
        let placed = json!({"order_id": id, "order_status": "INITIATED"});
        let data = if path == "/smart/order" {
            json!({"order_data": [placed]})
        } else {
            placed
        };
        (200, json!({"status": "success", "data": data}))
    }

    fn orders(&self) -> Value {
        self.orders
            .iter()
            .map(|order| {
                let (exchange, segment, id) = market(&order.key);
                let mut row = json!({
                    "id": order.id, "exch_order_id": "", "name": "X", "security_id": id,
                    "txn_type": if order.buys { "BUY" } else { "SELL" },
                    "exchange": exchange, "segment": segment, "product": order.product,
                    "order_type": order.kind, "validity": "DAY", "traded_qty": order.filled,
                    "requested_qty": order.quantity, "requested_price": "100.05",
                    "sl_trigger_price": order.stop, "sl_limit_price": "",
                    "tgt_trigger_price": "", "tgt_limit_price": "", "status": order.status,
                });
                if let Some(remarks) = &order.remarks {
                    row["remarks"] = json!(remarks);
                }
                if let Some(parent) = order.parent {
                    row["parent_order_id"] = json!(parent);
                }
                row
            })
            .collect()
    }

    fn positions(&self) -> Value {
        self.held
            .iter()
            .map(|((key, product), held)| {
                let (exchange, segment, id) = market(key);
                let carried = (held.overnight.max(0), (-held.overnight).max(0));
                let counted = if self.days_alone { (0, 0) } else { carried };
                let net = held.net();
                json!({
                    "security_id": id, "symbol": "X", "segment": segment, "product": product,
                    "exchange": if self.unplaced { "" } else { exchange },
                    "net_qty": if self.unsigned { net.abs() } else { net },
                    "buy_qty": held.bought + counted.0, "sell_qty": held.sold + counted.1,
                    "cf_buy_qty": carried.0, "cf_sell_qty": carried.1,
                })
            })
            .collect()
    }

    /// Ends the order `asked` names, and its legs at the smart desk.
    fn end(&mut self, path: &str, asked: &Value) -> (u16, Value) {
        let id = asked["order_id"].as_str().unwrap();
        let smart = path.starts_with("/smart");
        let found = self.orders.iter_mut().find(|order| {
            order.id == id
                && market(&order.key).1 == asked["segment"]
                && (smart || !id.starts_with("GTT-"))
        });
        let Some(order) = found.filter(|order| order.status != "CANCELLED") else {
            let error = json!({"status": "error", "error_type": "RequestValidationException",
                "message": "OrderCannotBeCancelled"});
            return (400, error);
        };
        order.status = "CANCELLED";
        for leg in &mut self.orders {
            if smart && leg.parent == Some(id) {
                leg.status = "CANCELLED";
            }
        }
        let data = json!({"order_id": id, "order_status": "CANCELLED"});
        (200, json!({"status": "success", "data": data}))
    }

    fn answer(&mut self, method: &str, path: &str, asked: &Value) -> Option<(u16, String)> {
        if method == "GET" {
            let rows = match path {
                "/order-book" if self.unread => return Some((503, "<html>".to_owned())),
                "/order-book" => self.orders(),
                "/portfolio/positions" => self.positions(),
                other => panic!("{other}"),
            };
            if path == "/portfolio/positions"
                && let Some(left) = self.by_hand.take()
            {
                let row = (CALL.to_owned(), "MARGIN".to_owned());
                let held = self.held.get_mut(&row).unwrap();
                held.sold = held.overnight - left;
            }
            let answer = json!({"status": "success", "data": rows});
            return Some((200, answer.to_string()));
        }
        assert_eq!(method, "POST");
        if self.refuse_after > 0 {
            self.refuse_after -= 1;
        } else if let Some(refusal) = self.refusals.pop_front() {
            return Some(refusal);
        }
        let (status, answer) = match path {
            "/order" | "/smart/order" => self.place(path, asked),
            "/order/cancel" | "/smart/order/cancel" => self.end(path, asked),
            "/order/modify" | "/smart/order/modify" => {
                let data = json!({"order_id": asked["order_id"], "order_status": "MODIFIED"});
                (200, json!({"status": "success", "data": data}))
            }
            other => panic!("{other}"),
        };
        if asked["qty"].is_number() && std::mem::take(&mut self.lose_next) {
            return None;
        }
        Some((status, answer.to_string()))
    }
}

fn serve(mut stream: TcpStream, book: &Mutex<Book>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let (mut head, mut length) = (String::new(), 0);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        if line == "\r\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
        head.push_str(&line);
    }
    let lower = head.to_ascii_lowercase();
    assert!(lower.contains("authorization: day-token\r\n"));
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let asked: Value = if body.is_empty() {
        Value::Null
    } else {
        assert!(lower.contains("content-type: application/json\r\n"));
        serde_json::from_slice(&body).unwrap()
    };
    let mut words = head.split_whitespace();
    let (method, path) = (words.next().unwrap(), words.next().unwrap());
    let answer = {
        let mut book = book.lock().unwrap();
        book.sent
            .push((method.to_owned(), path.to_owned(), asked.clone()));
        book.answer(method, path, &asked)
    };
    if let Some((status, body)) = answer {
        write!(
            stream,
            "HTTP/1.1 {status} X\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    }
}

struct Account {
    base: String,
    book: Arc<Mutex<Book>>,
    millis: Cell<u64>,
}

impl Account {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let book = Arc::new(Mutex::new(Book::default()));
        let served = Arc::clone(&book);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                serve(stream.unwrap(), &served);
            }
        });
        Self {
            base,
            book,
            millis: Cell::new(0),
        }
    }

    fn book(&self) -> MutexGuard<'_, Book> {
        self.book.lock().unwrap()
    }

    fn adapter(&self) -> IndMoneyAdapter<Names> {
        let session = BrokerSession {
            user_id: "1234567".to_owned(),
            token: AccessToken::new("day-token".to_owned()),
            read_only: false,
            expires_at: datetime!(2026-12-30 06:00 +5:30),
        };
        let account = IndMoneyAccount::new(&self.base, &self.base).unwrap();
        IndMoneyAdapter::new(account.wire(&session), Names, false)
    }

    fn holding(self, key: &str, product: &str, net: i64) -> Self {
        self.book().held.insert(
            (key.to_owned(), product.to_owned()),
            Held {
                overnight: net,
                ..Held::default()
            },
        );
        self
    }

    fn resting(self, id: &str, key: &str) -> Self {
        self.with(Order {
            id: id.to_owned(),
            key: key.to_owned(),
            ..waiting()
        })
    }

    fn with(self, order: Order) -> Self {
        self.book().orders.push(order);
        self
    }

    fn net(&self, key: &str) -> i64 {
        self.book()
            .held
            .iter()
            .filter(|((held, _), _)| held == key)
            .map(|(_, held)| held.net())
            .sum()
    }

    fn bodies(&self, path: &str) -> Vec<Value> {
        self.book()
            .sent
            .iter()
            .filter(|(_, sent, _)| sent == path)
            .map(|(_, _, asked)| asked.clone())
            .collect()
    }

    /// Every write, in short.
    fn writes(&self) -> Vec<String> {
        self.book()
            .sent
            .iter()
            .filter(|(method, _, _)| method != "GET")
            .map(|(_, path, asked)| {
                let part = |name: &str| asked[name].as_str().unwrap().to_owned();
                if asked["order_id"].is_string() {
                    format!("{path} {} {}", part("order_id"), part("segment"))
                } else {
                    format!(
                        "{} {} {} {}",
                        part("security_id"),
                        part("product"),
                        part("txn_type"),
                        asked["qty"]
                    )
                }
            })
            .collect()
    }
}

/// An order that waits, to buy.
fn waiting() -> Order {
    Order {
        product: "MARGIN".to_owned(),
        buys: true,
        quantity: 65,
        kind: "LIMIT".to_owned(),
        status: "PENDING",
        ..Order::default()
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
        matches!(key, CALL | PUT).then_some(1_755)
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
    acls.set("indmoney", "A1", ["operator"]);
    acls
}

enum Write {
    Place,
    Modify,
    Cancel,
}

/// Signs `payload` and sends it through the router.
fn send(account: &Account, verb: &Write, payload: Payload) -> Result<Vec<String>, RouterRefusal> {
    let adapter = account.adapter();
    let secret = GateSecret::new(&[9; 32]).unwrap();
    let request = identity();
    let context = gate_order(
        &payload,
        &request,
        "indmoney",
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
        adapter_id: "indmoney",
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
    let account = Account::new();
    let mut order = limit("SBIN", "NSE");
    order.variety = "amo".to_owned();
    let ids = send(&account, &Write::Place, order.payload()).unwrap();
    assert_eq!(ids, ["EQ-28131000"]);
    // Only an exit is split.
    order.quantity = "75000".to_owned();
    assert_eq!(
        send(&account, &Write::Place, order.payload())
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        account.bodies("/order")[..1],
        [
            json!({"txn_type": "BUY", "exchange": "NSE", "segment": "EQUITY", "product": "CNC",
                "order_type": "LIMIT", "validity": "DAY", "security_id": "3045", "qty": 10,
                "limit_price": 801.05, "is_amo": true})
        ]
    );
}

#[test]
fn an_order_with_a_trigger_waits_at_the_smart_desk() {
    let account = Account::new();
    let mut order = limit("SBIN", "NSE");
    order.pricetype = "SL".to_owned();
    order.trigger_price = "800.50".to_owned();
    let ids = send(&account, &Write::Place, order.payload()).unwrap();
    assert_eq!(ids, ["EQ-28131000"]);
    assert_eq!(
        account.bodies("/smart/order"),
        [
            json!({"txn_type": "BUY", "exchange": "NSE", "segment": "EQUITY", "product": "CNC",
                "order_type": "TRIGGER", "validity": "DAY", "security_id": "3045", "qty": 10,
                "trigger_price": 800.5, "trigger_limit_price": 801.05})
        ]
    );
}

#[test]
fn what_indmoney_cannot_take_is_refused_before_anything_is_sent() {
    let account = Account::new();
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
            order.product = "MIS".to_owned();
        }),
        (WriteError::VarietyNotPorted, &|order| {
            order.variety = "gtt".to_owned();
        }),
        (WriteError::VarietyNotPorted, &|order| {
            order.variety = "iceberg".to_owned();
        }),
        (WriteError::VarietyRefused, &|order| {
            order.variety = "bracket".to_owned();
        }),
        // Its smart orders have no place for one after the market.
        (WriteError::VarietyRefused, &|order| {
            order.variety = "amo".to_owned();
            order.pricetype = "SL".to_owned();
            order.trigger_price = "800".to_owned();
        }),
        (WriteError::UnsupportedValidity, &|order| {
            order.validity = Some("IOC".to_owned());
        }),
        (WriteError::PayloadInvalid("disclosed_quantity"), &|order| {
            order.disclosed_quantity = "5".to_owned();
        }),
        // Shares are not held on margin, nor contracts for delivery.
        (WriteError::UnsupportedProduct, &|order| {
            order.product = "NRML".to_owned();
        }),
        (WriteError::UnsupportedProduct, &|order| {
            order.product = "MTF".to_owned();
        }),
        (WriteError::UnsupportedProduct, &|order| {
            order.symbol = "NIFTY29DEC2626000CE".to_owned();
            order.exchange = "NFO".to_owned();
        }),
    ] {
        assert_eq!(refused(change), error);
    }
    assert!(account.book().sent.is_empty());
}

#[test]
fn a_refusal_is_told_from_an_answer_that_says_nothing() {
    use BrokerErrorKind as Kind;
    let sent = |status: u16, body: String| {
        let account = Account::new();
        account.book().refusals.push_back((status, body));
        let error = send(&account, &Write::Place, limit("SBIN", "NSE").payload()).unwrap_err();
        assert_eq!(account.writes().len(), 1, "sent once");
        broker_error(error)
    };
    let margin = r#"{"status":"error","error_type":"RequestValidationException",
        "message":"RMS: Margin exceeds the limit, own words"}"#;
    let otherwise = r#"{"status":"error","error_code":"TokenException","message":"own words"}"#;
    let failed = json!({"status": "success", "data": {"order_id": "EQ-1",
        "order_status": "FAILED", "reason": "INDmoney's own words"}});
    for (status, body, kind) in [
        (
            400,
            failure("RequestValidationException"),
            Kind::OrderRejected,
        ),
        (400, margin.to_owned(), Kind::InsufficientFunds),
        (400, failure("InvalidRequestException"), Kind::OrderInvalid),
        (403, failure("TokenException"), Kind::SessionExpired),
        (403, otherwise.to_owned(), Kind::SessionExpired),
        (401, "{}".to_owned(), Kind::SessionExpired),
        (403, "{}".to_owned(), Kind::AuthFailed),
        (429, failure("TooManyRequestsException"), Kind::RateLimited),
        (400, failure("TooManyRequestsException"), Kind::RateLimited),
        // It says so whatever it came with.
        (
            200,
            failure("RequestValidationException"),
            Kind::OrderRejected,
        ),
        (200, failed.to_string(), Kind::OrderRejected),
    ] {
        let error = sent(status, body);
        assert!(error.refused(), "{error:?}");
        assert_eq!(error.too_fast(), kind == Kind::RateLimited, "{error:?}");
        assert!(
            matches!(&error, WriteError::Broker { kind: said, .. } if *said == kind),
            "{error:?}"
        );
        assert!(!error.to_string().contains("own words"));
    }
    let saved = json!({"status": "error", "error_type": "InternalServerException",
        "message": "Unable to confirm order outcome", "data": {"order_id": "EQ-1"}});
    // The order may be there.
    for (status, body) in [
        (512, saved.to_string()),
        (400, failure("InternalServerException")),
        (504, "<html>".to_owned()),
        (200, "{}".to_owned()),
        (200, r#"{"status":"success","data":{}}"#.to_owned()),
        (
            200,
            r#"{"status":"success","data":{"order_data":[]}}"#.to_owned(),
        ),
        (
            200,
            r#"{"status":"success","data":{"order_id":""}}"#.to_owned(),
        ),
    ] {
        let error = sent(status, body);
        assert!(!error.refused() && !error.sent_nothing(), "{error:?}");
    }
    let account = Account::new();
    account.book().lose_next = true;
    let error = send(&account, &Write::Place, limit("SBIN", "NSE").payload()).unwrap_err();
    let error = broker_error(error);
    assert!(!error.refused() && !error.sent_nothing(), "{error:?}");
    assert_eq!(account.writes().len(), 1, "sent once");
}

#[test]
fn an_order_that_never_left_says_so() {
    // Nothing listens there.
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut account = Account::new();
    account.base = format!("http://{}", closed.local_addr().unwrap());
    drop(closed);
    let error = send(&account, &Write::Place, limit("SBIN", "NSE").payload()).unwrap_err();
    assert!(broker_error(error).sent_nothing());
}

fn short_of_money() -> (u16, String) {
    (400, failure("RequestValidationException"))
}

fn exit(quantity: &str) -> Payload {
    let mut order = limit("NIFTY29DEC2626000CE", "NFO");
    order.action = "SELL".to_owned();
    order.product = "NRML".to_owned();
    order.price = "800".to_owned();
    order.quantity = quantity.to_owned();
    order.exit_only = true;
    order.payload()
}

#[test]
fn an_exit_over_the_freeze_goes_in_pieces() {
    let account = Account::new().holding(CALL, "MARGIN", 4_550);
    let ids = send(&account, &Write::Place, exit("4550")).unwrap();
    assert_eq!(ids.len(), 3);
    assert_eq!(
        account.writes(),
        [
            "43210 MARGIN SELL 1755",
            "43210 MARGIN SELL 1755",
            "43210 MARGIN SELL 1040",
        ]
    );

    // One stands: only the book tells.
    let account = Account::new().holding(CALL, "MARGIN", 4_550);
    account.book().refuse_after = 1;
    account.book().refusals.push_back(short_of_money());
    let error = broker_error(send(&account, &Write::Place, exit("4550")).unwrap_err());
    assert_eq!(error, WriteError::AckInvalid);
    assert_eq!(account.writes().len(), 2);
}

#[test]
fn a_change_says_the_quantity_and_the_prices_again() {
    let change = |id: &str, more: &[(&str, &str)]| {
        let mut fields = vec![
            ("_op", "modify"),
            ("order_id", id),
            ("symbol", "NIFTY29DEC2626000CE"),
            ("exchange", "NFO"),
            ("action", "BUY"),
            ("product", "NRML"),
            ("pricetype", "LIMIT"),
            ("quantity", "130"),
            ("price", "102.50"),
        ];
        fields.extend(more);
        payload(&fields)
    };
    let stop = [("pricetype", "SL"), ("trigger_price", "101")];
    let account = Account::new()
        .resting("DRV-1", CALL)
        .with(Order {
            id: "GTT-2".to_owned(),
            key: CALL.to_owned(),
            kind: "TRIGGER".to_owned(),
            status: "SL-PENDING",
            ..waiting()
        })
        .with(Order {
            id: "DRV-3".to_owned(),
            key: CALL.to_owned(),
            stop: "90",
            ..waiting()
        })
        .resting("COM-4", CRUDE);
    send(&account, &Write::Modify, change("DRV-1", &[])).unwrap();
    assert_eq!(
        account.bodies("/order/modify"),
        [json!({"order_id": "DRV-1", "segment": "DERIVATIVE", "qty": 130, "limit_price": 102.5})]
    );
    send(&account, &Write::Modify, change("GTT-2", &stop)).unwrap();
    send(&account, &Write::Modify, change("DRV-3", &[])).unwrap();
    assert_eq!(
        account.bodies("/smart/order/modify"),
        [
            json!({"order_id": "GTT-2", "segment": "DERIVATIVE", "algo_id": "99999", "qty": 130,
                "trigger_price": 101, "trigger_limit_price": 102.5}),
            json!({"order_id": "DRV-3", "segment": "DERIVATIVE", "algo_id": "99999", "qty": 130,
                "limit_price": 102.5}),
        ]
    );
    let before = account.writes().len();
    let refused = |id: &str, more: &[(&str, &str)]| {
        let error = broker_error(send(&account, &Write::Modify, change(id, more)).unwrap_err());
        assert!(error.sent_nothing(), "{error:?}");
        error
    };
    // INDmoney does not turn one type into another.
    assert_eq!(refused("DRV-1", &stop), WriteError::UnknownOrderType);
    assert_eq!(refused("GTT-2", &[]), WriteError::UnknownOrderType);
    let ioc = [("validity", "IOC")];
    assert_eq!(refused("DRV-1", &ioc), WriteError::UnsupportedValidity);
    assert_eq!(refused("COM-4", &[]), WriteError::UnsupportedExchange);
    // An order the book does not show is not guessed at.
    assert_eq!(refused("DRV-9", &[]), WriteError::OrderUnconfirmed);
    assert_eq!(account.writes().len(), before);

    let failed = json!({"status": "success", "data": {"order_id": "DRV-1",
        "order_status": "REJECTED", "reason": "too late"}});
    account.book().refusals.push_back((200, failed.to_string()));
    let error = send(&account, &Write::Modify, change("DRV-1", &[])).unwrap_err();
    assert!(broker_error(error).refused());
}

#[test]
fn a_change_at_bse_carries_its_own_algo_id() {
    let account = Account::new().with(Order {
        id: "GTT-2".to_owned(),
        key: "BFO_861".to_owned(),
        kind: "TRIGGER".to_owned(),
        ..waiting()
    });
    let change = payload(&[
        ("_op", "modify"),
        ("order_id", "GTT-2"),
        ("symbol", "SENSEX31DEC26FUT"),
        ("exchange", "BFO"),
        ("action", "BUY"),
        ("product", "NRML"),
        ("pricetype", "SL"),
        ("quantity", "20"),
        ("price", "800"),
        ("trigger_price", "799"),
    ]);
    send(&account, &Write::Modify, change).unwrap();
    let sent = &account.bodies("/smart/order/modify")[0];
    assert_eq!(sent["algo_id"], "9999999999999999");
}

#[test]
fn a_cancel_goes_to_the_desk_the_order_is_at() {
    let cancel = |id| payload(&[("_op", "cancel"), ("order_id", id)]);
    let account = Account::new()
        .resting("EQ-7", SHARE)
        .resting("GTT-8", CALL)
        .with(Order {
            id: "DRV-9".to_owned(),
            key: CALL.to_owned(),
            stop: "90",
            ..waiting()
        })
        .resting("COM-4", CRUDE)
        .with(Order {
            id: "DRV-5".to_owned(),
            key: CALL.to_owned(),
            kind: "TRIGGER".to_owned(),
            ..waiting()
        });
    for id in ["EQ-7", "GTT-8", "DRV-9", "COM-4", "DRV-5"] {
        send(&account, &Write::Cancel, cancel(id)).unwrap();
    }
    assert_eq!(
        account.writes(),
        [
            "/order/cancel EQ-7 EQUITY",
            "/smart/order/cancel GTT-8 DERIVATIVE",
            "/smart/order/cancel DRV-9 DERIVATIVE",
            "/order/cancel COM-4 COMMODITY",
            "/smart/order/cancel DRV-5 DERIVATIVE",
        ]
    );

    // One that cannot be looked up is still cancelled, when its id tells.
    let account = Account::new().resting("DRV-7", CALL).resting("GTT-8", CALL);
    account.book().unread = true;
    send(&account, &Write::Cancel, cancel("DRV-7")).unwrap();
    assert_eq!(account.writes(), ["/order/cancel DRV-7 DERIVATIVE"]);
    let error = broker_error(send(&account, &Write::Cancel, cancel("GTT-8")).unwrap_err());
    assert_eq!(error, WriteError::OrderUnconfirmed);

    let error = broker_error(send(&account, &Write::Cancel, cancel("DRV-7")).unwrap_err());
    assert!(error.refused());
}

#[test]
fn an_orders_state_and_a_contracts_position_are_read() {
    let mut order = waiting();
    order.id = "DRV-7".to_owned();
    order.key = CALL.to_owned();
    (order.filled, order.status) = (5, "PARTIALLY FILLED");
    let aborted = Order {
        id: "DRV-8".to_owned(),
        key: CALL.to_owned(),
        status: "ABORTED",
        ..waiting()
    };
    let account = Account::new()
        .with(order)
        .with(aborted)
        .holding(CALL, "MARGIN", 130)
        .holding(CALL, "INTRADAY", -65);
    let status = |id| run(account.adapter().order_status(id));
    assert_eq!(status("DRV-7"), Ok(OrderStatus::PartiallyFilled));
    assert_eq!(status("DRV-8"), Ok(OrderStatus::Rejected));
    assert_eq!(status("DRV-9"), Err(WriteError::ReadInvalid));
    let net =
        |symbol, exchange, product| run(account.adapter().net_position(symbol, exchange, product));
    // A short is told from its parts, however the net is written.
    for (unsigned, days_alone) in [(false, false), (true, false), (false, true), (true, true)] {
        account.book().unsigned = unsigned;
        account.book().days_alone = days_alone;
        assert_eq!(net("NIFTY29DEC2626000CE", "NFO", "NRML"), Ok(130));
        assert_eq!(net("NIFTY29DEC2626000CE", "NFO", "MIS"), Ok(-65));
        assert_eq!(net("SBIN", "NSE", "CNC"), Ok(0));
    }
    // Nor is one called closed that may be the one that cannot be read.
    let account = Account::new().holding("NFO_999", "MARGIN", 65);
    account.book().unplaced = true;
    let net = run(account.adapter().net_position("SBIN", "NSE", "CNC"));
    assert_eq!(net, Err(WriteError::ReadInvalid));
}

#[test]
fn what_waiting_orders_would_close_is_read() {
    let account = Account::new().resting("7", CALL);
    account.book().orders[0].filled = 5;
    let units = |symbol, exchange, product, side| {
        run(account
            .adapter()
            .exiting_units(symbol, exchange, product, side))
    };
    let call = |product, side| units("NIFTY29DEC2626000CE", "NFO", product, side);
    assert_eq!(call("NRML", Side::Buy), Ok(60));
    assert_eq!(call("NRML", Side::Sell), Ok(0));
    assert_eq!(call("", Side::Buy), Ok(0));
    assert_eq!(units("SBIN", "NSE", "NRML", Side::Buy), Ok(0));
    // Its leg closes only what it has yet to open.
    account.book().orders.push(Order {
        id: "GTT-8".to_owned(),
        key: CALL.to_owned(),
        status: "SL-PENDING",
        parent: Some("7"),
        ..waiting()
    });
    assert_eq!(call("NRML", Side::Buy), Ok(60));
    account.book().orders[0].status = "CANCELLED";
    assert_eq!(call("NRML", Side::Buy), Ok(65), "the leg of one that is in");
}

// ---------------------------------------------------------------------------
// The kill switch
// ---------------------------------------------------------------------------

fn close_everything(account: &Account) -> DispatchResult {
    let adapter = account.adapter();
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
        adapter_id: "indmoney".to_owned(),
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
    let account = Account::new()
        .holding(CALL, "MARGIN", 130)
        .holding(PUT, "MARGIN", -65)
        .holding(SHARE, "INTRADAY", 10)
        .resting("DRV-1", CALL)
        // Its leg goes with it.
        .with(Order {
            id: "DRV-2".to_owned(),
            key: PUT.to_owned(),
            stop: "90",
            ..waiting()
        })
        .with(Order {
            id: "GTT-3".to_owned(),
            key: PUT.to_owned(),
            kind: "OCO".to_owned(),
            status: "SL-PENDING",
            parent: Some("DRV-2"),
            ..waiting()
        })
        // The leg of one that is in.
        .with(Order {
            id: "DRV-4".to_owned(),
            key: SHARE.to_owned(),
            product: "INTRADAY".to_owned(),
            status: "CANCELLED",
            ..waiting()
        })
        .with(Order {
            id: "GTT-5".to_owned(),
            key: SHARE.to_owned(),
            product: "INTRADAY".to_owned(),
            status: "SL-PENDING",
            parent: Some("DRV-4"),
            ..waiting()
        })
        .with(Order {
            id: "DRV-6".to_owned(),
            key: CALL.to_owned(),
            status: "ABORTED",
            ..waiting()
        });
    closed(&account);
    assert_eq!(
        account.writes(),
        [
            "/order/cancel DRV-1 DERIVATIVE",
            "/smart/order/cancel DRV-2 DERIVATIVE",
            "/smart/order/cancel GTT-5 EQUITY",
            "43211 MARGIN BUY 65",
            "43210 MARGIN SELL 130",
            "3045 INTRADAY SELL 10",
        ]
    );
}

#[test]
fn it_closes_however_the_totals_count_what_was_carried() {
    for (unsigned, days_alone) in [(false, false), (true, false), (false, true), (true, true)] {
        let account = Account::new()
            .holding(CALL, "MARGIN", 4_550)
            .holding(PUT, "MARGIN", -65);
        account.book().unsigned = unsigned;
        account.book().days_alone = days_alone;
        closed(&account);
        // Over the freeze it goes in turns.
        assert_eq!(account.writes().len(), 4);
        assert_eq!((account.net(CALL), account.net(PUT)), (0, 0));
    }
}

#[test]
fn many_shares_are_sold_in_turns() {
    let account = Account::new().holding(SHARE, "CNC", 100_000);
    closed(&account);
    assert_eq!(
        account.writes(),
        ["3045 CNC SELL 74999", "3045 CNC SELL 25001"]
    );
}

#[test]
fn a_contract_with_no_exchange_is_the_one_a_file_lists() {
    let account = Account::new().holding(CALL, "MARGIN", 65);
    account.book().unplaced = true;
    closed(&account);
    assert_eq!(account.writes(), ["43210 MARGIN SELL 65"]);

    // One that no file lists is left and said, and holds nothing up.
    let account = Account::new()
        .holding(CALL, "MARGIN", 65)
        .holding("NFO_999", "MARGIN", 65);
    account.book().unplaced = true;
    assert!(!close_everything(&account).complete());
    assert_eq!(account.writes(), ["43210 MARGIN SELL 65"]);
}

#[test]
fn an_exit_whose_answer_is_lost_is_not_sent_again() {
    let account = Account::new().holding(CALL, "MARGIN", 130);
    account.book().lose_next = true;
    closed(&account);
    assert_eq!(account.writes().len(), 1);
    assert_eq!(account.net(CALL), 0);
    // Its tag is what the book is searched for.
    let tag = &account.bodies("/order")[0]["remarks"];
    assert!(tag.as_str().unwrap().starts_with("FTE"), "{tag}");
}

#[test]
fn a_refused_exit_is_tried_three_times_and_then_said() {
    let account = Account::new().holding(CALL, "MARGIN", 65);
    account
        .book()
        .refusals
        .extend((0..9).map(|_| short_of_money()));
    assert!(!close_everything(&account).complete());
    assert_eq!(account.writes().len(), 3);

    // Refused with its answer lost: only its tag in the book tells.
    let account = Account::new().holding(CALL, "MARGIN", 65);
    account.book().rejects = 9;
    account.book().lose_next = true;
    assert!(!close_everything(&account).complete());
    assert_eq!(account.writes().len(), 3);

    // Taken by INDmoney and refused by the exchange: only the book tells.
    let account = Account::new().holding(CALL, "MARGIN", 65);
    account.book().rejects = 9;
    assert!(!close_everything(&account).complete());
    assert_eq!(account.writes().len(), 3);
}

#[test]
fn delivery_shares_sold_today_are_not_bought_back() {
    let account = Account::new().holding(SHARE, "CNC", -10);
    closed(&account);
    assert!(account.writes().is_empty());
}

#[test]
fn a_commodity_is_left_and_said() {
    let account = Account::new()
        .holding(CRUDE, "MARGIN", 1)
        .holding(CALL, "MARGIN", 65);
    assert!(!close_everything(&account).complete());
    assert_eq!(account.writes(), ["43210 MARGIN SELL 65"]);
}

#[test]
fn a_position_closed_or_turned_by_hand_meanwhile_gets_no_stale_exit() {
    for left in [0, 30, -65] {
        let account = Account::new().holding(CALL, "MARGIN", 65);
        account.book().by_hand = Some(left);
        closed(&account);
        assert_eq!(account.net(CALL), 0);
        let expected: &[&str] = match left {
            0 => &[],
            30 => &["43210 MARGIN SELL 30"],
            _ => &["43210 MARGIN BUY 65"],
        };
        assert_eq!(account.writes(), expected);
    }
}
