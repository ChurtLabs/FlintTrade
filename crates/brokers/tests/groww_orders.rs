//! Groww's order requests and answers, through the router, the gate and
//! FlintTrade's own client, against a server on loopback that behaves like
//! Groww's: it fills market orders, refuses one over the freeze quantity, and
//! may answer late or refuse. Every token and account here is made up; the
//! answers have the shapes of Groww's Trade API documents.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::future::Future;
use std::io::{BufRead, BufReader, Read, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use flinttrade_brokers::broker::InstrumentResolver;
use flinttrade_brokers::emergency::{
    EmergencyDispatcher, EmergencyEnv, EmergencyTarget, Readiness, activate_kill_switch,
};
use flinttrade_brokers::groww::{GrowwAccount, GrowwAdapter};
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

const CALL: &str = "NSE_FNO|NIFTY29DEC2626000CE";
const PUT: &str = "NSE_FNO|NIFTY29DEC2626000PE";
const SHARE: &str = "NSE_CASH|SBIN";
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
    reference: String,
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

/// A trigger that rests: segment, type, id, status and the day it was made.
type Smart = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

#[derive(Default)]
struct Book {
    orders: Vec<Order>,
    smart: Vec<Smart>,
    /// By key and product.
    held: BTreeMap<(String, String), Held>,
    /// Whether a short position's net comes without its sign.
    unsigned: bool,
    /// Method, path with its query, and body of every request.
    sent: Vec<(String, String, Value)>,
    /// What the next writes are answered with, not done.
    refusals: VecDeque<(u16, &'static str)>,
    /// Writes to do before the refusals begin.
    refuse_after: usize,
    /// The next order is placed but its answer is lost.
    lose_next: bool,
    /// Orders Groww takes and the exchange then refuses.
    rejects: usize,
    /// What a person leaves of the call right after the positions are read.
    by_hand: Option<i64>,
    /// The lists that answer nothing that can be read, as `path`,
    /// `path segment` or `path day`, the last one asked for.
    unread: BTreeSet<&'static str>,
}

const SHORT_OF_MONEY: (u16, &str) = (
    400,
    r#"{"status":"FAILURE","error":{"code":"GA001","message":"Insufficient margin, says Groww"}}"#,
);

/// Exchange, segment and symbol.
fn split(key: &str) -> (&str, &str, &str) {
    let (market, symbol) = key.split_once('|').unwrap();
    let (exchange, segment) = market.split_once('_').unwrap();
    (exchange, segment, symbol)
}

fn good(payload: &Value) -> (u16, Value) {
    (200, json!({"status": "SUCCESS", "payload": payload}))
}

fn bad(status: u16, code: &str, message: &str) -> (u16, Value) {
    let error = json!({"code": code, "message": message, "metadata": null});
    (status, json!({"status": "FAILURE", "error": error}))
}

/// The value of `name` in a query.
fn asked_for<'a>(query: &'a str, name: &str) -> &'a str {
    query
        .split('&')
        .find_map(|part| part.strip_prefix(name)?.strip_prefix('='))
        .unwrap_or_else(|| panic!("{name} in {query}"))
}

impl Book {
    fn place(&mut self, asked: &Value) -> (u16, Value) {
        let text = |name: &str| asked[name].as_str().unwrap().to_owned();
        let quantity = asked["quantity"].as_i64().unwrap();
        let segment = text("segment");
        let key = format!("{}_{segment}|{}", text("exchange"), text("trading_symbol"));
        assert_eq!(text("validity"), "DAY");
        let reference = text("order_reference_id");
        assert!((8..=20).contains(&reference.len()), "{reference}");
        assert!(
            reference.bytes().all(|byte| byte.is_ascii_alphanumeric()),
            "{reference}"
        );
        if self.orders.iter().any(|order| order.reference == reference) {
            return bad(400, "GA007", "Duplicate order reference id");
        }
        if quantity > FREEZE && segment == "FNO" {
            return bad(400, "GA001", "over the freeze");
        }
        let id = format!("GMK2912290{:03}CCVRO", self.orders.len());
        let rejected = self.rejects > 0;
        self.rejects = self.rejects.saturating_sub(1);
        let filled = !rejected && text("order_type") == "MARKET";
        let buys = text("transaction_type") == "BUY";
        let product = text("product");
        self.orders.push(Order {
            id: id.clone(),
            key: key.clone(),
            product: product.clone(),
            buys,
            quantity,
            filled: if filled { quantity } else { 0 },
            status: match (rejected, filled) {
                (true, _) => "REJECTED",
                // Shares bought wait for their delivery.
                (_, true) if product == "CNC" => "DELIVERY_AWAITED",
                (_, true) => "EXECUTED",
                _ => "ACKED",
            },
            reference: reference.clone(),
        });
        if filled {
            let row = self.held.entry((key, product)).or_default();
            if buys {
                row.bought += quantity;
            } else {
                row.sold += quantity;
            }
        }
        good(&json!({"groww_order_id": id, "order_status": "NEW",
            "order_reference_id": reference, "remark": "placed"}))
    }

    fn list(&self, path: &str, query: &str) -> Value {
        let segment = asked_for(query, "segment");
        let first_page = path == "/v1/positions/user" || asked_for(query, "page") == "0";
        assert!(first_page, "{query}");
        match path {
            "/v1/order/list" => {
                let rows: Vec<Value> = self
                    .orders
                    .iter()
                    .filter(|order| split(&order.key).1 == segment)
                    .map(|order| {
                        let (exchange, _, symbol) = split(&order.key);
                        json!({
                            "groww_order_id": order.id, "trading_symbol": symbol,
                            "order_status": order.status, "remark": "", "price": 100.0,
                            "quantity": order.quantity, "filled_quantity": order.filled,
                            "validity": "DAY", "exchange": exchange, "order_type": "LIMIT",
                            "transaction_type": if order.buys { "BUY" } else { "SELL" },
                            "segment": segment, "product": order.product,
                            "order_reference_id": order.reference,
                        })
                    })
                    .collect();
                json!({ "order_list": rows })
            }
            "/v1/positions/user" => {
                let rows: Vec<Value> = self
                    .held
                    .iter()
                    .filter(|((key, _), _)| split(key).1 == segment)
                    .map(|((key, product), held)| {
                        let (exchange, _, symbol) = split(key);
                        let net = held.net();
                        json!({
                            "trading_symbol": symbol, "exchange": exchange,
                            "product": product,
                            "quantity": if self.unsigned { net.abs() } else { net },
                            "credit_quantity": held.bought, "debit_quantity": held.sold,
                            "carry_forward_credit_quantity": held.overnight.max(0),
                            "carry_forward_debit_quantity": (-held.overnight).max(0),
                            "net_carry_forward_quantity": held.overnight,
                        })
                    })
                    .collect();
                json!({ "positions": rows })
            }
            "/v1/order-advance/list" => {
                assert_eq!(asked_for(query, "status"), "ACTIVE");
                let day = |name| {
                    let at = asked_for(query, name).replace("%3A", ":");
                    let (day, _) = at.split_once('T').unwrap();
                    let format = time::macros::format_description!("[year]-[month]-[day]");
                    (time::Date::parse(day, format).unwrap(), day.to_owned())
                };
                let (from, to) = (day("start_date_time"), day("end_date_time"));
                // At most a month, and February is one.
                assert!(
                    (to.0 - from.0).whole_days() < 28 && from.0 <= to.0,
                    "{query}"
                );
                let kind = asked_for(query, "smart_order_type");
                let rows: Vec<Value> = self
                    .smart
                    .iter()
                    .filter(|(at, of, _, status, made)| {
                        *at == segment
                            && *of == kind
                            && *status == "ACTIVE"
                            && (from.1.as_str()..=to.1.as_str()).contains(made)
                    })
                    .map(|(_, of, id, status, _)| {
                        json!({"smart_order_id": id, "smart_order_type": of, "status": status})
                    })
                    .collect();
                json!({ "orders": rows })
            }
            other => panic!("{other}"),
        }
    }

    /// Ends the order or the trigger named.
    fn end(&mut self, path: &str, asked: &Value) -> (u16, Value) {
        if path == "/v1/order/cancel" {
            let (id, segment) = (&asked["groww_order_id"], &asked["segment"]);
            let found = self
                .orders
                .iter_mut()
                .find(|order| *id == order.id && *segment == split(&order.key).1);
            let Some(order) = found else {
                return bad(404, "GA004", "not found");
            };
            order.status = "CANCELLED";
            return good(&json!({"groww_order_id": id, "order_status": "CANCELLED"}));
        }
        assert_eq!(*asked, Value::Null, "Groww documents no body");
        let named = path.strip_prefix("/v1/order-advance/cancel/").unwrap();
        let before = self.smart.len();
        self.smart
            .retain(|(at, of, id, _, _)| format!("{at}/{of}/{id}") != named);
        if self.smart.len() == before {
            return bad(404, "GA004", "not found");
        }
        (202, good(&json!({"status": "CANCELLED"})).1)
    }

    fn answer(&mut self, method: &str, target: &str, asked: &Value) -> Option<(u16, String)> {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        if method == "GET" {
            let at = format!("{path} {}", asked_for(query, "segment"));
            let until = |list: &&str| {
                list.strip_prefix(path).is_some_and(|day| {
                    let day = day.trim();
                    day.is_empty() || query.contains(&format!("end_date_time={day}"))
                })
            };
            let answer = if self.unread.iter().any(until) || self.unread.contains(at.as_str()) {
                (503, "<html>".to_owned())
            } else {
                (200, good(&self.list(path, query)).1.to_string())
            };
            if at == "/v1/positions/user FNO"
                && let Some(left) = self.by_hand.take()
            {
                let row = (CALL.to_owned(), "NRML".to_owned());
                let held = self.held.get_mut(&row).unwrap();
                held.sold = held.overnight - left;
            }
            return Some(answer);
        }
        assert_eq!(method, "POST");
        if self.refuse_after > 0 {
            self.refuse_after -= 1;
        } else if let Some((status, body)) = self.refusals.pop_front() {
            return Some((status, body.to_owned()));
        }
        let (status, answer) = match path {
            "/v1/order/create" => self.place(asked),
            "/v1/order/modify" => good(&json!({
                "groww_order_id": asked["groww_order_id"],
                "order_status": "MODIFICATION_REQUESTED"})),
            _ => self.end(path, asked),
        };
        if path == "/v1/order/create" && std::mem::take(&mut self.lose_next) {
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
    assert!(lower.contains("authorization: bearer day-token\r\n"));
    assert!(lower.contains("x-api-version: 1.0\r\n"));
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let asked: Value = if body.is_empty() {
        Value::Null
    } else {
        assert_ne!(body, b"null");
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

    fn adapter(&self) -> GrowwAdapter<Names> {
        let session = BrokerSession {
            user_id: "groww-1".to_owned(),
            token: AccessToken::new("day-token".to_owned()),
            read_only: false,
            expires_at: datetime!(2026-12-30 06:00 +5:30),
        };
        let account = GrowwAccount::new(&self.base).unwrap();
        GrowwAdapter::new(account.wire(&session), Names, date!(2026 - 12 - 28), false)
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
            product: "NRML".to_owned(),
            buys: true,
            quantity: 65,
            filled: 0,
            status: "OPEN",
            reference: format!("mine-{id}"),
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

    /// The bodies sent to one of the order paths.
    fn bodies(&self, what: &str) -> Vec<Value> {
        self.book()
            .sent
            .iter()
            .filter(|(_, path, _)| *path == format!("/v1/order/{what}"))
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
                match path.as_str() {
                    "/v1/order/create" => format!(
                        "{} {} {} {}",
                        part("trading_symbol"),
                        part("product"),
                        part("transaction_type"),
                        asked["quantity"]
                    ),
                    "/v1/order/modify" => format!("modify {}", part("groww_order_id")),
                    "/v1/order/cancel" => {
                        format!("cancel {} {}", part("segment"), part("groww_order_id"))
                    }
                    path => path.trim_start_matches("/v1/order-advance/").to_owned(),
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
            ("NSE", "NAMELESS") => Some("NSE_CASH|".to_owned()),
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
    acls.set("groww", "A1", ["operator"]);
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
        "groww",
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
        adapter_id: "groww",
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
    let ids = send(&account, &Write::Place, limit("SBIN", "NSE").payload()).unwrap();
    assert_eq!(ids, ["GMK2912290000CCVRO"]);
    let mut sent = account.bodies("create").remove(0);
    let reference = sent["order_reference_id"].take();
    assert!(reference.as_str().unwrap().starts_with("FT"), "{reference}");
    assert_eq!(
        sent,
        json!({"trading_symbol": "SBIN", "quantity": 10, "price": 801.05,
            "validity": "DAY", "exchange": "NSE", "segment": "CASH", "product": "CNC",
            "order_type": "LIMIT", "transaction_type": "BUY", "order_reference_id": null})
    );
}

#[test]
fn a_stop_order_names_its_trigger_too() {
    let account = Account::new();
    let mut order = limit("SBIN", "NSE");
    order.pricetype = "SL".to_owned();
    order.trigger_price = "800.50".to_owned();
    send(&account, &Write::Place, order.payload()).unwrap();
    let sent = &account.bodies("create")[0];
    assert_eq!(sent["order_type"], "SL");
    assert_eq!(
        (&sent["price"], &sent["trigger_price"]),
        (&json!(801.05), &json!(800.5))
    );
}

#[test]
fn what_groww_cannot_take_is_refused_before_anything_is_sent() {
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
            order.symbol = "NAMELESS".to_owned();
        }),
        (WriteError::VarietyNotPorted, &|order| {
            order.variety = "gtt".to_owned();
        }),
        (WriteError::VarietyNotPorted, &|order| {
            order.variety = "iceberg".to_owned();
        }),
        (WriteError::VarietyRefused, &|order| {
            order.variety = "amo".to_owned();
        }),
        (WriteError::UnsupportedValidity, &|order| {
            order.validity = Some("IOC".to_owned());
        }),
        (WriteError::UnsupportedProduct, &|order| {
            order.product = "MTF".to_owned();
        }),
        (WriteError::PayloadInvalid("disclosed_quantity"), &|order| {
            order.disclosed_quantity = "5".to_owned();
        }),
    ] {
        assert_eq!(refused(change), error);
    }
    assert!(account.book().sent.is_empty());
}

#[test]
fn a_refusal_is_told_from_an_answer_that_says_nothing() {
    use BrokerErrorKind as Kind;
    let coded = |code: &str, words: &str| bad(0, code, words).1.to_string();
    let sent = |status: u16, body: String| {
        let account = Account::new();
        let body: &'static str = Box::leak(body.into_boxed_str());
        account.book().refusals.push_back((status, body));
        let error = send(&account, &Write::Place, limit("SBIN", "NSE").payload()).unwrap_err();
        assert_eq!(account.writes().len(), 1, "sent once");
        broker_error(error)
    };
    for (status, code, words, kind) in [
        (400, "GA001", "own words", Kind::OrderRejected),
        (400, "GA001", "own words: margin", Kind::InsufficientFunds),
        (400, "GA006", "own words", Kind::OrderRejected),
        (401, "GA005", "own words", Kind::SessionExpired),
        (403, "GA005", "own words", Kind::AuthFailed),
        (429, "", "own words", Kind::RateLimited),
        // It says so whatever it came with.
        (200, "GA001", "own words", Kind::OrderRejected),
        (200, "GA001", "own words: rate limit", Kind::RateLimited),
    ] {
        let error = sent(status, coded(code, words));
        assert!(error.refused(), "{error:?}");
        assert_eq!(error.too_fast(), kind == Kind::RateLimited, "{error:?}");
        assert!(
            matches!(&error, WriteError::Broker { kind: said, .. } if *said == kind),
            "{error:?}"
        );
        assert!(!error.to_string().contains("own words"));
    }
    // Trouble of Groww's own, or an order it has already: it may be there.
    for (status, body) in [
        (500, "<html>".to_owned()),
        (500, coded("GA001", "")),
        (500, coded("GA001", "rate limit")),
        (400, coded("GA000", "")),
        (200, coded("GA003", "")),
        (400, coded("GA007", "Duplicate order reference id")),
        (200, "{}".to_owned()),
        (200, String::new()),
        (200, good(&json!({"groww_order_id": ""})).1.to_string()),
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
    let account = Account::new().holding(CALL, "NRML", 4_550);
    let ids = send(&account, &Write::Place, exit("4550")).unwrap();
    assert_eq!(ids.len(), 3);
    assert_eq!(
        account.writes(),
        [
            "NIFTY29DEC2626000CE NRML SELL 1755",
            "NIFTY29DEC2626000CE NRML SELL 1755",
            "NIFTY29DEC2626000CE NRML SELL 1040",
        ]
    );

    // An entry is the person's to split.
    let mut order = limit("NIFTY29DEC2626000CE", "NFO");
    order.product = "NRML".to_owned();
    order.quantity = "1820".to_owned();
    order.price = "800".to_owned();
    send(&account, &Write::Place, order.payload()).unwrap_err();
    assert_eq!(account.bodies("create").pop().unwrap()["quantity"], 1_820);

    // One stands: only the book tells.
    let account = Account::new().holding(CALL, "NRML", 4_550);
    account.book().refuse_after = 1;
    account.book().refusals.push_back(SHORT_OF_MONEY);
    let error = broker_error(send(&account, &Write::Place, exit("4550")).unwrap_err());
    assert_eq!(error, WriteError::AckInvalid);
    assert_eq!(account.writes().len(), 2);
}

#[test]
fn a_change_sends_the_whole_order_again() {
    let account = Account::new().resting("7", SHARE).resting("8", CALL);
    let change = |id: &str, more: &[(&str, &str)]| {
        let mut fields = vec![
            ("_op", "modify"),
            ("order_id", id),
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
    send(
        &account,
        &Write::Modify,
        change("8", &[("validity", "DAY")]),
    )
    .unwrap();
    send(&account, &Write::Modify, change("7", &[])).unwrap();
    let whole = |id, segment| {
        json!({"groww_order_id": id, "segment": segment, "order_type": "SL",
            "quantity": 130, "price": 102.5, "trigger_price": 101})
    };
    assert_eq!(
        account.bodies("modify"),
        [whole("8", "FNO"), whole("7", "CASH")]
    );

    for (error, more) in [
        (WriteError::UnsupportedValidity, ("validity", "IOC")),
        (
            WriteError::PayloadInvalid("disclosed_quantity"),
            ("disclosed_quantity", "5"),
        ),
    ] {
        let refused = send(&account, &Write::Modify, change("8", &[more])).unwrap_err();
        assert_eq!(broker_error(refused), error);
    }

    // An order the books do not show is not guessed at.
    let account = Account::new();
    let error = broker_error(send(&account, &Write::Modify, change("8", &[])).unwrap_err());
    assert_eq!(error, WriteError::OrderUnconfirmed);
    assert!(account.writes().is_empty());
}

#[test]
fn a_cancel_names_the_segment_the_order_is_in() {
    let cancel = |id| payload(&[("_op", "cancel"), ("order_id", id)]);
    let account = Account::new().resting("7", SHARE).resting("8", CALL);
    send(&account, &Write::Cancel, cancel("7")).unwrap();
    send(&account, &Write::Cancel, cancel("8")).unwrap();
    assert_eq!(account.writes(), ["cancel CASH 7", "cancel FNO 8"]);

    // One that cannot be looked up is still cancelled.
    let account = Account::new().resting("8", CALL);
    account.book().unread.insert("/v1/order/list");
    send(&account, &Write::Cancel, cancel("8")).unwrap();
    assert_eq!(account.writes(), ["cancel CASH 8", "cancel FNO 8"]);

    // Its answer from the segment it may be in is the one told.
    let account = Account::new().resting("8", CALL);
    {
        let mut book = account.book();
        book.unread.insert("/v1/order/list");
        book.refusals = VecDeque::from([(500, ""), (404, r#"{"status":"FAILURE"}"#)]);
    }
    let error = broker_error(send(&account, &Write::Cancel, cancel("8")).unwrap_err());
    assert!(!error.refused() && !error.sent_nothing(), "{error:?}");

    let account = Account::new();
    let error = broker_error(send(&account, &Write::Cancel, cancel("9")).unwrap_err());
    assert_eq!(error, WriteError::OrderUnconfirmed);
    assert!(account.writes().is_empty());
}

#[test]
fn an_orders_state_and_a_contracts_position_are_read() {
    let account = Account::new()
        .resting("7", CALL)
        .holding(CALL, "NRML", 130)
        .holding(CALL, "MIS", -65)
        .holding(SHARE, "CNC", 3);
    account.book().orders[0].filled = 5;
    let status = |id| run(account.adapter().order_status(id));
    assert_eq!(status("7"), Ok(OrderStatus::PartiallyFilled));
    assert_eq!(status("8"), Err(WriteError::ReadInvalid));
    let net =
        |symbol, exchange, product| run(account.adapter().net_position(symbol, exchange, product));
    for unsigned in [false, true] {
        account.book().unsigned = unsigned;
        assert_eq!(net("NIFTY29DEC2626000CE", "NFO", "NRML"), Ok(130));
        assert_eq!(net("NIFTY29DEC2626000CE", "NFO", "MIS"), Ok(-65));
        assert_eq!(net("SBIN", "NSE", "CNC"), Ok(3));
        assert_eq!(net("SBIN", "NSE", "MIS"), Ok(0));
    }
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
        adapter_id: "groww".to_owned(),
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
        .holding(CALL, "NRML", 130)
        .holding(PUT, "NRML", -65)
        .holding(SHARE, "MIS", 10)
        .resting("1", CALL)
        .resting("2", SHARE);
    account.book().smart = vec![
        ("FNO", "OCO", "oco_1", "ACTIVE", "2026-12-28"),
        ("CASH", "GTT", "gtt_1", "ACTIVE", "2026-12-01"),
        ("CASH", "GTT", "gtt_2", "CANCELLED", "2026-12-28"),
    ];
    closed(&account);
    assert_eq!(
        account.writes(),
        [
            "cancel CASH 2",
            "cancel FNO 1",
            "cancel/CASH/GTT/gtt_1",
            "cancel/FNO/OCO/oco_1",
            "NIFTY29DEC2626000PE NRML BUY 65",
            "SBIN MIS SELL 10",
            "NIFTY29DEC2626000CE NRML SELL 130",
        ]
    );
}

#[test]
fn a_trigger_made_long_ago_is_found_and_cancelled() {
    let account = Account::new().holding(CALL, "NRML", 65);
    account.book().smart = vec![
        ("CASH", "GTT", "gtt_old", "ACTIVE", "2026-01-02"),
        ("CASH", "GTT", "gtt_may", "ACTIVE", "2026-05-20"),
    ];
    closed(&account);
    let mut writes = account.writes();
    writes.sort();
    assert_eq!(
        writes,
        [
            "NIFTY29DEC2626000CE NRML SELL 65",
            "cancel/CASH/GTT/gtt_may",
            "cancel/CASH/GTT/gtt_old",
        ]
    );
    assert!(account.book().smart.is_empty());

    // With nothing else on the account, and when its cancel is refused once.
    let account = Account::new();
    {
        let mut book = account.book();
        book.smart = vec![("FNO", "OCO", "oco_old", "ACTIVE", "2026-01-02")];
        book.refusals.push_back(SHORT_OF_MONEY);
    }
    closed(&account);
    assert_eq!(account.writes(), ["cancel/FNO/OCO/oco_old"; 2]);
    assert!(account.book().smart.is_empty());
}

#[test]
fn a_filled_delivery_order_is_not_cancelled() {
    let account = Account::new().resting("7", SHARE);
    {
        let mut book = account.book();
        book.orders[0].product = "CNC".to_owned();
        book.orders[0].filled = 65;
        book.orders[0].status = "DELIVERY_AWAITED";
        let bought = Held {
            bought: 65,
            ..Held::default()
        };
        book.held
            .insert((SHARE.to_owned(), "CNC".to_owned()), bought);
    }
    closed(&account);
    assert_eq!(account.writes(), ["SBIN CNC SELL 65"]);
}

#[test]
fn a_short_position_whose_net_has_no_sign_is_bought_back() {
    let account = Account::new().holding(PUT, "NRML", -65);
    account.book().unsigned = true;
    closed(&account);
    assert_eq!(account.writes(), ["NIFTY29DEC2626000PE NRML BUY 65"]);
}

#[test]
fn a_position_over_the_freeze_is_closed_in_turns() {
    let account = Account::new().holding(CALL, "NRML", 4_550);
    closed(&account);
    assert_eq!(account.writes().len(), 3);
    assert_eq!(account.net(CALL), 0);
}

#[test]
fn an_exit_whose_answer_is_lost_is_not_sent_again() {
    let account = Account::new().holding(CALL, "NRML", 4_550);
    account.book().lose_next = true;
    closed(&account);
    assert_eq!(account.writes().len(), 3);
    assert_eq!(account.net(CALL), 0);
    // Its tag is what the book is searched for.
    let tag = &account.bodies("create")[0]["order_reference_id"];
    assert!(tag.as_str().unwrap().starts_with("FTE"), "{tag}");
}

#[test]
fn a_refused_exit_is_tried_three_times_and_then_said() {
    let account = Account::new().holding(CALL, "NRML", 65);
    account.book().refusals.extend([SHORT_OF_MONEY; 9]);
    assert!(!close_everything(&account).complete());
    assert_eq!(account.writes().len(), 3);

    // Taken by Groww and refused by the exchange: only the book tells.
    let account = Account::new().holding(CALL, "NRML", 65);
    account.book().rejects = 9;
    assert!(!close_everything(&account).complete());
    assert_eq!(account.writes().len(), 3);
}

#[test]
fn triggers_that_cannot_be_read_hold_nothing_up_and_are_said() {
    for list in [
        "/v1/order-advance/list FNO",
        "/v1/order-advance/list 2026-12-28",
    ] {
        let account = Account::new().holding(CALL, "NRML", 65);
        account.book().unread.insert(list);
        assert!(!close_everything(&account).complete(), "{list}");
        assert_eq!(account.net(CALL), 0, "{list}");
    }
}

#[test]
fn half_an_account_is_not_acted_on() {
    for list in ["/v1/order/list CASH", "/v1/positions/user CASH"] {
        let account = Account::new().holding(CALL, "NRML", 65);
        account.book().unread.insert(list);
        assert!(!close_everything(&account).complete(), "{list}");
        assert!(account.writes().is_empty(), "{list}");
    }
}

#[test]
fn delivery_shares_sold_today_are_not_bought_back() {
    let account = Account::new().holding(SHARE, "CNC", -10);
    closed(&account);
    assert!(account.writes().is_empty());
}

#[test]
fn a_position_closed_or_turned_by_hand_meanwhile_gets_no_stale_exit() {
    for left in [0, 30, -65] {
        let account = Account::new().holding(CALL, "NRML", 65);
        account.book().by_hand = Some(left);
        closed(&account);
        assert_eq!(account.net(CALL), 0);
        let expected: &[&str] = match left {
            0 => &[],
            30 => &["NIFTY29DEC2626000CE NRML SELL 30"],
            _ => &["NIFTY29DEC2626000CE NRML BUY 65"],
        };
        assert_eq!(account.writes(), expected);
    }
}
