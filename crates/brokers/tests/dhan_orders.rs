//! Dhan's order requests and answers, through the router, the gate and
//! FlintTrade's own client, against a server on loopback that behaves like
//! Dhan's: it fills market orders, refuses one over the freeze quantity, and
//! may answer late or refuse. Every token and account here is made up; the
//! answers have the shapes of DhanHQ API version 2.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::future::Future;
use std::io::{BufRead, BufReader, Read, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use flinttrade_brokers::broker::InstrumentResolver;
use flinttrade_brokers::dhan::{DhanAccount, DhanAdapter};
use flinttrade_brokers::emergency::{
    EmergencyDispatcher, EmergencyEnv, EmergencyTarget, Readiness, activate_kill_switch,
};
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

const CALL: &str = "NSE_FNO|43210";
const PUT: &str = "NSE_FNO|43211";
const SHARE: &str = "NSE_EQ|3045";
const CRUDE: &str = "MCX_COMM|500";
const DOLLAR: &str = "NSE_CURRENCY|600";
/// The most units of one exchange order.
const FREEZE: i64 = 1_800;

#[derive(Debug, Clone)]
struct Order {
    id: String,
    key: String,
    product: String,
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
struct Book {
    orders: Vec<Order>,
    /// Super orders by id, status and the status of both exit legs.
    supers: Vec<(&'static str, &'static str, &'static str)>,
    /// Forever orders by id and status; a pair is in the list twice.
    forever: Vec<(&'static str, &'static str)>,
    alerts: Vec<(&'static str, &'static str)>,
    /// By key and Dhan's product.
    held: BTreeMap<(String, String), Held>,
    /// Margin-funded shares carried from an earlier day.
    funded: BTreeMap<String, i64>,
    /// Method, path and body of every request.
    sent: Vec<(String, String, Value)>,
    /// What the next writes are answered with, not done.
    refusals: VecDeque<(u16, &'static str)>,
    /// Writes to do before the refusals begin.
    refuse_after: usize,
    /// The next order is placed but its answer is lost.
    lose_next: bool,
    /// Orders Dhan takes and the exchange then refuses.
    rejects: usize,
    /// What a person leaves of the call right after the positions are read.
    by_hand: Option<i64>,
    /// The lists that answer nothing that can be read.
    unread: BTreeSet<&'static str>,
}

const SHORT_OF_MONEY: (u16, &str) = (
    400,
    r#"{"errorType":"Order_Error","errorCode":"DH-906","errorMessage":"Dhan's own words"}"#,
);

fn split(key: &str) -> (&str, &str) {
    key.split_once('|').unwrap()
}

impl Book {
    fn place(&mut self, asked: &Value) -> (u16, Value) {
        let text = |name: &str| asked[name].as_str().unwrap().to_owned();
        let quantity = asked["quantity"].as_i64().unwrap();
        let key = format!("{}|{}", text("exchangeSegment"), text("securityId"));
        if quantity > FREEZE && !key.starts_with("NSE_EQ") {
            return (
                400,
                json!({"errorType": "Order_Error", "errorCode": "DH-906",
                    "errorMessage": "over the freeze"}),
            );
        }
        let id = format!("1122912290{:03}", self.orders.len());
        let rejected = self.rejects > 0;
        self.rejects = self.rejects.saturating_sub(1);
        let filled = !rejected && text("orderType") == "MARKET";
        let buys = text("transactionType") == "BUY";
        self.orders.push(Order {
            id: id.clone(),
            key: key.clone(),
            product: text("productType"),
            buys,
            quantity,
            filled: if filled { quantity } else { 0 },
            status: match (rejected, filled) {
                (true, _) => "REJECTED",
                (_, true) => "TRADED",
                _ => "PENDING",
            },
            tag: asked["correlationId"].as_str().map(ToOwned::to_owned),
        });
        if filled {
            let row = self.held.entry((key, text("productType"))).or_default();
            if buys {
                row.bought += quantity;
            } else {
                row.sold += quantity;
            }
        }
        (200, json!({"orderId": id, "orderStatus": "TRANSIT"}))
    }

    fn list(&self, path: &str) -> Value {
        match path {
            "/v2/orders" => self
                .orders
                .iter()
                .map(|order| {
                    let (segment, id) = split(&order.key);
                    json!({
                        "dhanClientId": "1000000001", "orderId": order.id,
                        "correlationId": order.tag, "orderStatus": order.status,
                        "transactionType": if order.buys { "BUY" } else { "SELL" },
                        "exchangeSegment": segment, "productType": order.product,
                        "orderType": "LIMIT", "validity": "IOC", "tradingSymbol": "X",
                        "securityId": id, "quantity": order.quantity,
                        "disclosedQuantity": 10, "price": 100.0, "triggerPrice": 0.0,
                        "filledQty": order.filled,
                    })
                })
                .collect(),
            "/v2/positions" => self
                .held
                .iter()
                .map(|((key, product), held)| {
                    let (segment, id) = split(key);
                    json!({
                        "tradingSymbol": "X", "securityId": id, "exchangeSegment": segment,
                        "productType": product, "netQty": held.net(),
                        "dayBuyQty": held.bought, "daySellQty": held.sold,
                        "carryForwardBuyQty": held.overnight.max(0),
                        "carryForwardSellQty": (-held.overnight).max(0),
                        "crossCurrency": false,
                    })
                })
                .collect(),
            "/v2/holdings" => self
                .funded
                .iter()
                .map(|(key, held)| {
                    json!({
                        "exchange": "ALL", "tradingSymbol": "X", "securityId": split(key).1,
                        "totalQty": 0, "mtf_qty": held, "mtf_t1_qty": 0, "avgCostPrice": 800.0,
                    })
                })
                .collect(),
            "/v2/super/orders" => self
                .supers
                .iter()
                .map(|(id, status, leg)| {
                    json!({
                        "orderId": id, "orderStatus": status, "legName": "ENTRY_LEG",
                        "legDetails": [
                            {"legName": "STOP_LOSS_LEG", "orderStatus": leg},
                            {"legName": "TARGET_LEG", "orderStatus": leg},
                        ],
                    })
                })
                .collect(),
            "/v2/forever/orders" => self
                .forever
                .iter()
                .map(|(id, status)| json!({"orderId": id, "orderStatus": status}))
                .collect(),
            "/v2/alerts/orders" => self
                .alerts
                .iter()
                .map(|(id, status)| json!({"alertId": id, "alertStatus": status, "orders": []}))
                .collect(),
            other => panic!("{other}"),
        }
    }

    /// Ends what `path` names.
    fn end(&mut self, path: &str) -> (u16, Value) {
        let parts: Vec<&str> = path.split('/').collect();
        let known = match parts.as_slice() {
            ["", "v2", "orders", id] => {
                let found = self.orders.iter_mut().find(|order| order.id == *id);
                found.map(|order| order.status = "CANCELLED").is_some()
            }
            ["", "v2", "super", "orders", id, "ENTRY_LEG"] => {
                let before = self.supers.len();
                self.supers.retain(|(held, _, _)| held != id);
                self.orders.retain(|order| order.id != *id);
                self.supers.len() < before
            }
            ["", "v2", "forever", "orders", id] => {
                let before = self.forever.len();
                self.forever.retain(|(held, _)| held != id);
                self.forever.len() < before
            }
            ["", "v2", "alerts", "orders", id] => {
                let before = self.alerts.len();
                self.alerts.retain(|(held, _)| held != id);
                self.alerts.len() < before
            }
            _ => panic!("{path}"),
        };
        if known {
            // The documents give no body with this status.
            (202, Value::Null)
        } else {
            (
                400,
                json!({"errorCode": "DH-906", "errorMessage": "not found"}),
            )
        }
    }

    fn answer(&mut self, method: &str, path: &str, asked: &Value) -> Option<(u16, String)> {
        if method == "GET" {
            let answer = if self.unread.contains(path) {
                (503, "<html>".to_owned())
            } else {
                (200, self.list(path).to_string())
            };
            if path == "/v2/positions"
                && let Some(left) = self.by_hand.take()
            {
                let row = (CALL.to_owned(), "MARGIN".to_owned());
                let held = self.held.get_mut(&row).unwrap();
                held.sold = held.overnight - left;
            }
            return Some(answer);
        }
        if self.refuse_after > 0 {
            self.refuse_after -= 1;
        } else if let Some((status, body)) = self.refusals.pop_front() {
            return Some((status, body.to_owned()));
        }
        let (status, answer) = match method {
            "POST" => {
                assert_eq!(path, "/v2/orders");
                self.place(asked)
            }
            "PUT" => (
                200,
                json!({"orderId": asked["orderId"], "orderStatus": "TRANSIT"}),
            ),
            "DELETE" => self.end(path),
            other => panic!("{other}"),
        };
        if method == "POST" && std::mem::take(&mut self.lose_next) {
            return None;
        }
        Some((
            status,
            if answer.is_null() {
                String::new()
            } else {
                answer.to_string()
            },
        ))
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
    assert!(lower.contains("access-token: day-token\r\n"));
    assert!(lower.contains("client-id: 1000000001\r\n"));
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

    fn adapter(&self) -> DhanAdapter<Names> {
        let session = BrokerSession {
            user_id: "1000000001".to_owned(),
            token: AccessToken::new("day-token".to_owned()),
            read_only: false,
            expires_at: datetime!(2026-12-30 06:00 +5:30),
        };
        let account = DhanAccount::new(&self.base).unwrap();
        DhanAdapter::new(account.wire(&session), Names, false)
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
        self.book().orders.push(Order {
            id: id.to_owned(),
            key: key.to_owned(),
            product: "MARGIN".to_owned(),
            buys: true,
            quantity: 65,
            filled: 0,
            status: "PENDING",
            tag: None,
        });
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

    fn bodies(&self, method: &str) -> Vec<Value> {
        self.book()
            .sent
            .iter()
            .filter(|(sent, _, _)| sent == method)
            .map(|(_, _, asked)| asked.clone())
            .collect()
    }

    /// Every write, in short.
    fn writes(&self) -> Vec<String> {
        self.book()
            .sent
            .iter()
            .filter(|(method, _, _)| method != "GET")
            .map(|(method, path, asked)| {
                let part = |name: &str| asked[name].as_str().unwrap().to_owned();
                if method == "POST" {
                    format!(
                        "{} {} {} {}",
                        part("securityId"),
                        part("productType"),
                        part("transactionType"),
                        asked["quantity"]
                    )
                } else {
                    format!("{method} {}", path.trim_start_matches("/v2/"))
                }
            })
            .collect()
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
            ("NSE", "UNNUMBERED") => Some("NSE_EQ|INE002A01018".to_owned()),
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
    acls.set("dhan", "A1", ["operator"]);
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
        "dhan",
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
        adapter_id: "dhan",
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
    order.disclosed_quantity = "5".to_owned();
    let ids = send(&account, &Write::Place, order.payload()).unwrap();
    assert_eq!(ids, ["1122912290000"]);
    assert_eq!(
        account.bodies("POST"),
        [
            json!({"dhanClientId": "1000000001", "transactionType": "BUY",
                "exchangeSegment": "NSE_EQ", "productType": "CNC", "orderType": "LIMIT",
                "validity": "DAY", "securityId": "3045", "quantity": 10,
                "disclosedQuantity": 5, "price": 801.05, "triggerPrice": 0,
                "afterMarketOrder": false})
        ]
    );
}

#[test]
fn a_stop_order_for_after_the_market_says_all_it_is() {
    let account = Account::new();
    let mut order = limit("SBIN", "NSE");
    order.pricetype = "SL".to_owned();
    order.trigger_price = "800.50".to_owned();
    order.variety = "amo".to_owned();
    order.validity = Some("ioc".to_owned());
    send(&account, &Write::Place, order.payload()).unwrap();
    let sent = &account.bodies("POST")[0];
    assert_eq!(sent["orderType"], "STOP_LOSS");
    assert_eq!(sent["price"], json!(801.05));
    assert_eq!(sent["triggerPrice"], json!(800.5));
    assert_eq!(sent["validity"], "IOC");
    assert_eq!(
        (&sent["afterMarketOrder"], &sent["amoTime"]),
        (&json!(true), &json!("OPEN"))
    );
}

#[test]
fn what_dhan_cannot_take_is_refused_before_anything_is_sent() {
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
        }),
        (WriteError::InstrumentUnresolved, &|order| {
            order.symbol = "UNNUMBERED".to_owned();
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
        (WriteError::UnsupportedValidity, &|order| {
            order.validity = Some("TTL".to_owned());
        }),
    ] {
        assert_eq!(refused(change), error);
    }
    assert!(account.book().sent.is_empty());
}

#[test]
fn a_refusal_is_told_from_an_answer_that_says_nothing() {
    use BrokerErrorKind as Kind;
    let coded = |code: &str| {
        format!(r#"{{"errorType":"T","errorCode":"{code}","errorMessage":"Dhan's own words"}}"#)
    };
    let sent = |status: u16, body: String| {
        let account = Account::new();
        let body: &'static str = Box::leak(body.into_boxed_str());
        account.book().refusals.push_back((status, body));
        let error = send(&account, &Write::Place, limit("SBIN", "NSE").payload()).unwrap_err();
        assert_eq!(account.writes().len(), 1, "sent once");
        broker_error(error)
    };
    for (status, code, kind) in [
        (400, "DH-906", Kind::OrderRejected),
        (401, "DH-901", Kind::SessionExpired),
        (400, "DH-903", Kind::AuthFailed),
        (400, "DH-911", Kind::AuthFailed),
        (400, "DH-904", Kind::RateLimited),
        (429, "", Kind::RateLimited),
        // It says so whatever it came with.
        (200, "DH-906", Kind::OrderRejected),
    ] {
        let error = sent(status, coded(code));
        assert!(error.refused(), "{error:?}");
        assert_eq!(error.too_fast(), kind == Kind::RateLimited, "{error:?}");
        assert!(
            matches!(&error, WriteError::Broker { kind: said, .. } if *said == kind),
            "{error:?}"
        );
        assert!(!error.to_string().contains("own words"));
    }
    // Dhan could not reach what is behind it: the order may be there.
    for (status, body) in [
        (500, "<html>".to_owned()),
        (500, coded("DH-906")),
        (400, coded("DH-908")),
        (400, coded("DH-909")),
        (200, "{}".to_owned()),
        (200, String::new()),
        (200, r#"{"orderId":"","orderStatus":"TRANSIT"}"#.to_owned()),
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
    account.book().refusals.push_back(SHORT_OF_MONEY);
    let error = broker_error(send(&account, &Write::Place, exit("4550")).unwrap_err());
    assert_eq!(error, WriteError::AckInvalid);
    assert_eq!(account.writes().len(), 2);
}

#[test]
fn a_change_sends_the_whole_order_again() {
    let account = Account::new().resting("26122900000007", CALL);
    let change = |more: &[(&str, &str)]| {
        let mut fields = vec![
            ("_op", "modify"),
            ("order_id", "26122900000007"),
            ("symbol", "NIFTY29DEC2626000CE"),
            ("exchange", "NFO"),
            ("action", "BUY"),
            ("product", "NRML"),
            ("pricetype", "SL"),
            ("quantity", "130"),
            ("price", "102.50"),
            ("trigger_price", "101"),
        ];
        fields.extend(more);
        payload(&fields)
    };
    send(&account, &Write::Modify, change(&[])).unwrap();
    // What it does not name stays as the order has it.
    let mut whole = json!({"dhanClientId": "1000000001", "orderId": "26122900000007",
        "orderType": "STOP_LOSS", "legName": "ENTRY_LEG", "quantity": 130, "price": 102.5,
        "disclosedQuantity": 10, "triggerPrice": 101, "validity": "IOC"});
    assert_eq!(account.bodies("PUT"), [whole.clone()]);
    assert_eq!(account.writes(), ["PUT orders/26122900000007"]);

    let named = change(&[("validity", "DAY"), ("disclosed_quantity", "0")]);
    send(&account, &Write::Modify, named).unwrap();
    whole["validity"] = json!("DAY");
    whole["disclosedQuantity"] = json!(0);
    assert_eq!(account.bodies("PUT")[1], whole);

    let over = change(&[("disclosed_quantity", "131")]);
    let error = broker_error(send(&account, &Write::Modify, over).unwrap_err());
    assert_eq!(error, WriteError::DisclosedOverQuantity);

    // An order the book does not show is not guessed at.
    let account = Account::new();
    let error = broker_error(send(&account, &Write::Modify, change(&[])).unwrap_err());
    assert_eq!(error, WriteError::OrderUnconfirmed);
    assert!(account.writes().is_empty());
}

#[test]
fn a_cancel_ends_an_order_or_a_whole_super_order() {
    let cancel = |id| payload(&[("_op", "cancel"), ("order_id", id)]);
    let account = Account::new().resting("7", SHARE).resting("8", CALL);
    account.book().supers = vec![("8", "PENDING", "PENDING")];
    send(&account, &Write::Cancel, cancel("7")).unwrap();
    send(&account, &Write::Cancel, cancel("8")).unwrap();
    assert_eq!(
        account.writes(),
        ["DELETE orders/7", "DELETE super/orders/8/ENTRY_LEG"]
    );

    // One that cannot be looked up is still cancelled.
    let account = Account::new().resting("7", SHARE);
    account.book().unread.insert("/v2/super/orders");
    send(&account, &Write::Cancel, cancel("7")).unwrap();
    assert_eq!(account.writes(), ["DELETE orders/7"]);

    let account = Account::new();
    let error = broker_error(send(&account, &Write::Cancel, cancel("9")).unwrap_err());
    assert!(error.refused());
}

#[test]
fn an_orders_state_and_a_contracts_position_are_read() {
    let account = Account::new()
        .resting("7", CALL)
        .holding(CALL, "MARGIN", 130)
        .holding(CALL, "INTRADAY", -65)
        .holding(SHARE, "MTF", 0);
    {
        let mut book = account.book();
        let row = (SHARE.to_owned(), "MTF".to_owned());
        book.held.get_mut(&row).unwrap().bought = 3;
        book.funded.insert(SHARE.to_owned(), 100);
        book.orders[0].filled = 5;
        book.orders[0].status = "PART_TRADED";
    }
    let status = |id| run(account.adapter().order_status(id));
    assert_eq!(status("7"), Ok(OrderStatus::PartiallyFilled));
    assert_eq!(status("8"), Err(WriteError::ReadInvalid));
    let net =
        |symbol, exchange, product| run(account.adapter().net_position(symbol, exchange, product));
    assert_eq!(net("NIFTY29DEC2626000CE", "NFO", "NRML"), Ok(130));
    assert_eq!(net("NIFTY29DEC2626000CE", "NFO", "MIS"), Ok(-65));
    // Bought today, and what was carried.
    assert_eq!(net("SBIN", "NSE", "MTF"), Ok(103));
    assert_eq!(net("SBIN", "NSE", "CNC"), Ok(0));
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
    account.book().orders[0].status = "CANCELLED";
    assert_eq!(call("NRML", Side::Buy), Ok(0));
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
        adapter_id: "dhan".to_owned(),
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
        .resting("1", CALL)
        .resting("2", PUT);
    {
        let mut book = account.book();
        book.supers = vec![
            // Its entry is among the orders too.
            ("2", "PENDING", "PENDING"),
            // In, with its exits still resting; and over.
            ("3", "TRADED", "PENDING"),
            ("4", "CLOSED", "TRIGGERED"),
            ("5", "TRADED", "CANCELLED"),
        ];
        book.forever = vec![("901", "CONFIRM"), ("901", "CONFIRM"), ("902", "TRADED")];
        book.alerts = vec![("77", "ACTIVE"), ("78", "TRIGGERED"), ("79", "EXPIRED")];
    }
    closed(&account);
    assert_eq!(
        account.writes(),
        [
            "DELETE orders/1",
            "DELETE super/orders/2/ENTRY_LEG",
            "DELETE super/orders/3/ENTRY_LEG",
            "DELETE forever/orders/901",
            "DELETE alerts/orders/77",
            "43211 MARGIN BUY 65",
            "3045 INTRADAY SELL 10",
            "43210 MARGIN SELL 130",
        ]
    );
}

#[test]
fn a_position_over_the_freeze_is_closed_in_turns() {
    let account = Account::new().holding(CALL, "MARGIN", 4_550);
    closed(&account);
    assert_eq!(account.writes().len(), 3);
    assert_eq!(account.net(CALL), 0);
}

#[test]
fn an_exit_whose_answer_is_lost_is_not_sent_again() {
    let account = Account::new().holding(CALL, "MARGIN", 130);
    account.book().lose_next = true;
    closed(&account);
    assert_eq!(account.writes().len(), 1);
    assert_eq!(account.net(CALL), 0);
    // Its tag is what the book is searched for.
    let tag = &account.bodies("POST")[0]["correlationId"];
    assert!(tag.as_str().unwrap().starts_with("FTE"), "{tag}");
}

#[test]
fn a_refused_exit_is_tried_three_times_and_then_said() {
    let account = Account::new().holding(CALL, "MARGIN", 65);
    account.book().refusals.extend([SHORT_OF_MONEY; 9]);
    assert!(!close_everything(&account).complete());
    assert_eq!(account.writes().len(), 3);

    // Taken by Dhan and refused by the exchange: only the book tells.
    let account = Account::new().holding(CALL, "MARGIN", 65);
    account.book().rejects = 9;
    assert!(!close_everything(&account).complete());
    assert_eq!(account.writes().len(), 3);
}

#[test]
fn margin_funded_shares_are_sold_once() {
    let account = Account::new();
    account.book().funded.insert(SHARE.to_owned(), 100);
    closed(&account);
    assert_eq!(account.writes(), ["3045 MTF SELL 100"]);

    // Unread, they may be open: the rest is closed and it is said.
    let account = Account::new().holding(CALL, "MARGIN", 65);
    account.book().unread.insert("/v2/holdings");
    assert!(!close_everything(&account).complete());
    assert_eq!(account.net(CALL), 0);
}

#[test]
fn a_list_of_triggers_that_cannot_be_read_holds_nothing_up_and_is_said() {
    for list in ["/v2/forever/orders", "/v2/alerts/orders"] {
        let account = Account::new().holding(CALL, "MARGIN", 65);
        account.book().unread.insert(list);
        assert!(!close_everything(&account).complete(), "{list}");
        assert_eq!(account.net(CALL), 0, "{list}");
    }
    // The exits of a super order would sell what an exit has sold already.
    let account = Account::new().holding(CALL, "MARGIN", 65);
    account.book().unread.insert("/v2/super/orders");
    assert!(!close_everything(&account).complete());
    assert!(account.writes().is_empty());
}

#[test]
fn delivery_shares_sold_today_are_not_bought_back() {
    let account = Account::new().holding(SHARE, "CNC", -10);
    closed(&account);
    assert!(account.writes().is_empty());
}

#[test]
fn a_position_whose_unit_dhan_does_not_say_is_left_and_said() {
    for key in [CRUDE, DOLLAR] {
        let account = Account::new()
            .holding(key, "MARGIN", 1)
            .holding(CALL, "MARGIN", 65);
        assert!(!close_everything(&account).complete());
        assert_eq!(account.writes(), ["43210 MARGIN SELL 65"]);
    }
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
