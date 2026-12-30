//! Kotak Neo's order requests and answers, through the router, the gate and
//! FlintTrade's own client, against a server on loopback that behaves like
//! Kotak's: it fills market orders, refuses one over the freeze quantity,
//! and may answer late or refuse. Every key, token and account here is made
//! up; the requests and answers have the shapes of Kotak's own Python SDK.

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
use flinttrade_brokers::kotakneo::{KotakNeoAccount, KotakNeoAdapter};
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

const CALL: &str = "nse_fo|43210";
const PUT: &str = "nse_fo|43211";
const SHARE: &str = "nse_cm|3045";
const CRUDE: &str = "mcx_fo|500";
/// The most units of one exchange order.
const FREEZE: i64 = 1_800;

/// What Kotak's orders call each instrument.
const SYMBOLS: [(&str, &str); 4] = [
    (CALL, "NIFTY26DEC26000CE"),
    (PUT, "NIFTY26DEC25000PE"),
    (SHARE, "SBIN-EQ"),
    (CRUDE, "CRUDEOIL27JANFUT"),
];

fn symbol_of(key: &str) -> Option<String> {
    let mut symbols = SYMBOLS.iter();
    symbols
        .find(|(own, _)| *own == key)
        .map(|(_, symbol)| (*symbol).to_owned())
}

#[derive(Debug, Clone, Default)]
struct Order {
    id: String,
    key: String,
    product: String,
    buys: bool,
    quantity: i64,
    filled: i64,
    status: &'static str,
    amo: bool,
    tag: String,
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
    /// By key and Kotak's product.
    held: BTreeMap<(String, String), Held>,
    /// Method, path and body of every request.
    sent: Vec<(String, String, Value)>,
    /// What the next writes are answered with, not done.
    refusals: VecDeque<(u16, String)>,
    /// Writes to do before the refusals begin.
    refuse_after: usize,
    /// The next order is placed but its answer is lost.
    lose_next: bool,
    /// Orders Kotak takes and the exchange then refuses.
    rejects: usize,
    /// What a person leaves of the call right after the positions are read.
    by_hand: Option<i64>,
    /// The order book answers nothing that can be read.
    unread: bool,
}

fn said_no(code: i64, words: &str) -> Value {
    json!({"stat": "Not_Ok", "stCode": code, "errMsg": words})
}

fn done(id: &str) -> Value {
    json!({"stat": "Ok", "nOrdNo": id, "stCode": 200})
}

impl Book {
    fn place(&mut self, asked: &Value) -> Value {
        let text = |name: &str| asked[name].as_str().unwrap().to_owned();
        let quantity: i64 = text("qt").parse().unwrap();
        let (key, _) = SYMBOLS
            .iter()
            .find(|(key, symbol)| {
                *symbol == asked["ts"] && key.split('|').next() == asked["es"].as_str()
            })
            .expect("a symbol of that segment");
        if quantity > FREEZE && !key.starts_with("nse_cm") {
            return said_no(1009, "RMS: quantity over the freeze limit");
        }
        let id = format!("2612290000{:05}", self.orders.len());
        let rejected = self.rejects > 0;
        self.rejects = self.rejects.saturating_sub(1);
        let amo = asked["am"] == "YES";
        let filled = !rejected && !amo && text("pt") == "MKT";
        let buys = text("tt") == "B";
        self.orders.push(Order {
            id: id.clone(),
            key: (*key).to_owned(),
            product: text("pc"),
            buys,
            quantity,
            filled: if filled { quantity } else { 0 },
            status: match (rejected, filled) {
                (true, _) => "rejected",
                (_, true) => "complete",
                _ => "open",
            },
            amo,
            tag: asked["ig"].as_str().unwrap_or("NA").to_owned(),
        });
        if filled {
            let row = self
                .held
                .entry(((*key).to_owned(), text("pc")))
                .or_default();
            if buys {
                row.bought += quantity;
            } else {
                row.sold += quantity;
            }
        }
        done(&id)
    }

    fn orders(&self) -> Vec<Value> {
        self.orders
            .iter()
            .map(|order| {
                let (segment, token) = order.key.split_once('|').unwrap();
                json!({
                    "nOrdNo": order.id, "ordSt": order.status, "stat": order.status,
                    "prcTp": "L", "prc": "100.05", "trgPrc": "0.00", "qty": order.quantity,
                    "fldQty": order.filled, "avgPrc": "0.00", "exSeg": segment,
                    "prod": order.product, "vldt": "IOC", "dscQty": 65,
                    "trnsTp": if order.buys { "B" } else { "S" }, "tok": token,
                    "trdSym": symbol_of(&order.key), "GuiOrdId": order.tag,
                    "ordGenTp": if order.amo { "AMO" } else { "NA" }, "rejRsn": "--",
                })
            })
            .collect()
    }

    fn positions(&self) -> Vec<Value> {
        self.held
            .iter()
            .map(|((key, product), held)| {
                let (segment, token) = key.split_once('|').unwrap();
                json!({
                    "exSeg": segment, "tok": token, "trdSym": symbol_of(key), "prod": product,
                    "cfBuyQty": held.overnight.max(0).to_string(),
                    "cfSellQty": (-held.overnight).max(0).to_string(),
                    "flBuyQty": held.bought.to_string(), "flSellQty": held.sold.to_string(),
                })
            })
            .collect()
    }

    /// Ends the order `asked` names.
    fn end(&mut self, asked: &Value) -> Value {
        let amo = asked["am"] == "YES";
        let found = self
            .orders
            .iter_mut()
            .find(|order| asked["on"] == order.id.as_str() && order.amo == amo);
        match found {
            Some(order) if order.status == "open" => {
                order.status = "cancelled";
                done(&order.id)
            }
            _ => said_no(1021, "order is completed"),
        }
    }

    fn answer(&mut self, method: &str, path: &str, asked: &Value) -> Option<(u16, String)> {
        if method == "GET" {
            let rows = match path {
                "/quick/user/orders" if self.unread => return Some((503, "<html>".to_owned())),
                "/quick/user/orders" => self.orders(),
                "/quick/user/positions" => self.positions(),
                other => panic!("{other}"),
            };
            if path == "/quick/user/positions"
                && let Some(left) = self.by_hand.take()
            {
                let row = (CALL.to_owned(), "NRML".to_owned());
                let held = self.held.get_mut(&row).unwrap();
                held.sold = held.overnight - left;
            }
            let answer = if rows.is_empty() {
                json!({"stat": "Not_Ok", "stCode": 5203, "errMsg": "No Data"})
            } else {
                json!({"stat": "Ok", "stCode": 200, "data": rows})
            };
            return Some((200, answer.to_string()));
        }
        assert_eq!(method, "POST");
        if self.refuse_after > 0 {
            self.refuse_after -= 1;
        } else if let Some(refusal) = self.refusals.pop_front() {
            return Some(refusal);
        }
        let answer = match path {
            "/quick/order/rule/ms/place" => self.place(asked),
            "/quick/order/cancel" => self.end(asked),
            "/quick/order/vr/modify" => done(asked["no"].as_str().unwrap()),
            other => panic!("{other}"),
        };
        if asked["qt"].is_string() && std::mem::take(&mut self.lose_next) {
            return None;
        }
        Some((200, answer.to_string()))
    }
}

/// The JSON in the form field `jData`.
fn form(body: &[u8]) -> Value {
    let mut bytes = Vec::new();
    let mut rest = body.strip_prefix(b"jData=").expect("jData").iter();
    while let Some(byte) = rest.next() {
        if *byte == b'%' {
            let hex = [*rest.next().unwrap(), *rest.next().unwrap()];
            let hex = std::str::from_utf8(&hex).unwrap();
            bytes.push(u8::from_str_radix(hex, 16).unwrap());
        } else {
            bytes.push(*byte);
        }
    }
    serde_json::from_slice(&bytes).unwrap()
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
    assert!(lower.contains("sid: trade-sid\r\n") && lower.contains("auth: trade-token\r\n"));
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let asked = if body.is_empty() {
        Value::Null
    } else {
        assert!(lower.contains("authorization: app-key\r\n"));
        assert!(lower.contains("content-type: application/x-www-form-urlencoded\r\n"));
        form(&body)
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

    fn adapter(&self) -> KotakNeoAdapter<Names> {
        let session = BrokerSession {
            user_id: "AB123".to_owned(),
            token: AccessToken::new(format!("{} trade-sid app-key trade-token", self.base)),
            read_only: false,
            expires_at: datetime!(2026-12-30 06:00 +5:30),
        };
        let account = KotakNeoAccount::new(&self.base).unwrap();
        KotakNeoAdapter::new(account.wire(&session).unwrap(), Names, false)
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
                if path == PLACE {
                    format!(
                        "{} {} {} {}",
                        part("ts"),
                        part("pc"),
                        part("tt"),
                        part("qt")
                    )
                } else if path == CANCEL {
                    format!("cancel {} {}", part("on"), part("am"))
                } else {
                    format!("change {}", part("no"))
                }
            })
            .collect()
    }
}

const PLACE: &str = "/quick/order/rule/ms/place";
const CANCEL: &str = "/quick/order/cancel";
const MODIFY: &str = "/quick/order/vr/modify";

/// An order that waits, to buy.
fn waiting() -> Order {
    Order {
        product: "NRML".to_owned(),
        buys: true,
        quantity: 130,
        status: "open",
        tag: "NA".to_owned(),
        ..Order::default()
    }
}

struct Names;

impl InstrumentResolver for Names {
    fn instrument_key(&self, symbol: &str, exchange: &str) -> Option<String> {
        match (exchange, symbol) {
            ("NSE", "SBIN") => Some(SHARE.to_owned()),
            ("NFO", "NIFTY29DEC2626000CE") => Some(CALL.to_owned()),
            // A file that names it wrongly, or gives it no name for orders.
            ("NSE", "WRONG") => Some(CALL.to_owned()),
            ("NSE", "NAMELESS") => Some("nse_cm|9".to_owned()),
            _ => None,
        }
    }

    fn trading_symbol(&self, key: &str) -> Option<String> {
        symbol_of(key)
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
    acls.set("kotakneo", "A1", ["operator"]);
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
        "kotakneo",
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
        adapter_id: "kotakneo",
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
    order.disclosed_quantity = "5".to_owned();
    let ids = send(&account, &Write::Place, order.payload()).unwrap();
    assert_eq!(ids, ["261229000000000"]);
    order.variety = String::new();
    order.disclosed_quantity = "0".to_owned();
    order.pricetype = "SL".to_owned();
    order.trigger_price = "800.50".to_owned();
    order.validity = Some("ioc".to_owned());
    send(&account, &Write::Place, order.payload()).unwrap();
    assert_eq!(
        account.bodies(PLACE),
        [
            json!({"am": "YES", "dq": "5", "es": "nse_cm", "mp": "0",
                "os": "NEOTRADEAPI", "pc": "CNC", "pr": "801.05", "pt": "L", "qt": "10",
                "rt": "DAY", "tp": "0", "ts": "SBIN-EQ", "tt": "B"}),
            json!({"am": "NO", "dq": "0", "es": "nse_cm", "mp": "0",
                "os": "NEOTRADEAPI", "pc": "CNC", "pr": "801.05", "pt": "SL", "qt": "10",
                "rt": "IOC", "tp": "800.5", "ts": "SBIN-EQ", "tt": "B"}),
        ]
    );
}

#[test]
fn what_kotak_cannot_take_is_refused_before_anything_is_sent() {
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
            order.symbol = "NAMELESS".to_owned();
        }),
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
        (WriteError::UnsupportedValidity, &|order| {
            order.validity = Some("GTT".to_owned());
        }),
        (WriteError::DisclosedOverQuantity, &|order| {
            order.disclosed_quantity = "11".to_owned();
        }),
        (WriteError::UnsupportedProduct, &|order| {
            order.product = "NRML".to_owned();
        }),
        // Funded shares are not sold before they are bought.
        (WriteError::UnsupportedProduct, &|order| {
            order.product = "MTF".to_owned();
            order.action = "SELL".to_owned();
        }),
        (WriteError::UnsupportedProduct, &|order| {
            order.symbol = "NIFTY29DEC2626000CE".to_owned();
            order.exchange = "NFO".to_owned();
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
    let no = |words| said_no(1009, words).to_string();
    let listed = r#"{"error":[{"code":"1041","message":"own words"}]}"#;
    for (status, body, kind) in [
        (200, no("own words"), Kind::OrderRejected),
        (400, no("own words"), Kind::OrderRejected),
        (
            200,
            no("RMS: Margin exceeds, own words"),
            Kind::InsufficientFunds,
        ),
        (200, listed.to_owned(), Kind::OrderRejected),
        (401, "{}".to_owned(), Kind::SessionExpired),
        (403, "<html>".to_owned(), Kind::SessionExpired),
        (429, "{}".to_owned(), Kind::RateLimited),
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
    // The order may be there.
    for (status, body) in [
        (504, "<html>".to_owned()),
        (408, "{}".to_owned()),
        (302, String::new()),
        (200, no("Internal Error")),
        (400, no("request timed out")),
        (200, "<html>".to_owned()),
        (200, "{}".to_owned()),
        (200, r#"{"stat":"Ok","stCode":200}"#.to_owned()),
        (200, r#"{"stat":"Ok","stCode":200,"nOrdNo":""}"#.to_owned()),
        (200, r#"{"stat":"Ok","stCode":201,"nOrdNo":"1"}"#.to_owned()),
        (200, r#"{"stCode":200,"nOrdNo":"1"}"#.to_owned()),
        (200, r#"{"stat":"Not_Ok","stCode":5203}"#.to_owned()),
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

#[test]
fn a_session_of_another_shape_sends_nothing() {
    let session = |token: &str| BrokerSession {
        user_id: "AB123".to_owned(),
        token: AccessToken::new(token.to_owned()),
        read_only: false,
        expires_at: datetime!(2026-12-30 06:00 +5:30),
    };
    let account = KotakNeoAccount::new("http://127.0.0.1:9").unwrap();
    for token in ["token", "https://example.com sid key token"] {
        assert!(account.wire(&session(token)).is_err());
    }
    let wire = account.wire(&session("http://127.0.0.1:9 my-sid my-key my-token"));
    let printed = format!("{:?}", wire.unwrap());
    assert!(!printed.contains("my-"), "{printed}");
}

fn short_of_money() -> (u16, String) {
    let no = said_no(1009, "RMS: Margin exceeds");
    (200, no.to_string())
}

fn exit(quantity: &str) -> Payload {
    exit_showing(quantity, "0")
}

fn exit_showing(quantity: &str, disclosed: &str) -> Payload {
    let mut order = limit("NIFTY29DEC2626000CE", "NFO");
    order.action = "SELL".to_owned();
    order.product = "NRML".to_owned();
    order.price = "800".to_owned();
    order.quantity = quantity.to_owned();
    order.disclosed_quantity = disclosed.to_owned();
    order.exit_only = true;
    order.payload()
}

#[test]
fn an_exit_over_the_freeze_goes_in_pieces() {
    let account = Account::new().holding(CALL, "NRML", 4_550);
    let ids = send(&account, &Write::Place, exit_showing("4550", "1500")).unwrap();
    assert_eq!(ids.len(), 3);
    assert_eq!(
        account.writes(),
        [
            "NIFTY26DEC26000CE NRML S 1755",
            "NIFTY26DEC26000CE NRML S 1755",
            "NIFTY26DEC26000CE NRML S 1040",
        ]
    );
    let shown: Vec<_> = account
        .bodies(PLACE)
        .iter()
        .map(|sent| sent["dq"].clone())
        .collect();
    assert_eq!(shown, ["1500", "1500", "1040"]);

    // Only an exit is split.
    let account = Account::new();
    let mut order = limit("NIFTY29DEC2626000CE", "NFO");
    order.product = "NRML".to_owned();
    order.quantity = "1790".to_owned();
    send(&account, &Write::Place, order.payload()).unwrap();
    assert_eq!(account.writes(), ["NIFTY26DEC26000CE NRML B 1790"]);

    // One stands: only the book tells.
    let account = Account::new().holding(CALL, "NRML", 4_550);
    account.book().refuse_after = 1;
    account.book().refusals.push_back(short_of_money());
    let error = broker_error(send(&account, &Write::Place, exit("4550")).unwrap_err());
    assert_eq!(error, WriteError::AckInvalid);
    assert_eq!(account.writes().len(), 2);
}

#[test]
fn funded_shares_can_be_bought_and_sold() {
    let account = Account::new();
    let mut order = limit("SBIN", "NSE");
    order.product = "MTF".to_owned();
    send(&account, &Write::Place, order.payload()).unwrap();
    assert_eq!(account.writes(), ["SBIN-EQ MTF B 10"]);

    let account = Account::new().holding(SHARE, "MTF", 10);
    let mut order = limit("SBIN", "NSE");
    order.action = "SELL".to_owned();
    order.product = "MTF".to_owned();
    order.exit_only = true;
    send(&account, &Write::Place, order.payload()).unwrap();
    assert_eq!(account.writes(), ["SBIN-EQ MTF S 10"]);
}

#[test]
fn a_change_says_the_whole_order_again() {
    let change = |id: &str, more: &[(&str, &str)]| {
        let mut fields = vec![
            ("_op", "modify"),
            ("order_id", id),
            ("symbol", "NIFTY29DEC2626000CE"),
            ("exchange", "NFO"),
            ("action", "BUY"),
            ("product", "NRML"),
            ("pricetype", "LIMIT"),
            ("quantity", "195"),
            ("price", "102.50"),
        ];
        fields.extend(more);
        payload(&fields)
    };
    let account = Account::new()
        .resting("1", CALL)
        .with(Order {
            id: "2".to_owned(),
            key: CALL.to_owned(),
            amo: true,
            ..waiting()
        })
        .with(Order {
            id: "3".to_owned(),
            key: CALL.to_owned(),
            product: "BO".to_owned(),
            ..waiting()
        })
        .resting("4", CRUDE);
    send(&account, &Write::Modify, change("1", &[])).unwrap();
    let stop = [
        ("pricetype", "SL"),
        ("trigger_price", "101"),
        ("validity", "DAY"),
        ("disclosed_quantity", "0"),
    ];
    send(&account, &Write::Modify, change("2", &stop)).unwrap();
    assert_eq!(
        account.bodies(MODIFY),
        [
            // What is not asked for stays as it was.
            json!({"am": "NO", "dq": "65", "mp": "0", "no": "1", "os": "NEOTRADEAPI",
                "pr": "102.5", "pt": "L", "qt": "195", "tp": "0", "vd": "IOC"}),
            json!({"am": "YES", "dq": "0", "mp": "0", "no": "2", "os": "NEOTRADEAPI",
                "pr": "102.5", "pt": "SL", "qt": "195", "tp": "101", "vd": "DAY"}),
        ]
    );
    // No more is shown than the order is for.
    send(&account, &Write::Modify, change("1", &[("quantity", "30")])).unwrap();
    assert_eq!(account.bodies(MODIFY)[2]["dq"], "30");
    let refused = |id: &str, more: &[(&str, &str)]| {
        let error = broker_error(send(&account, &Write::Modify, change(id, more)).unwrap_err());
        assert!(error.sent_nothing(), "{error:?}");
        error
    };
    assert_eq!(refused("3", &[]), WriteError::OrderUnconfirmed);
    assert_eq!(refused("4", &[]), WriteError::UnsupportedExchange);
    // An order the book does not show is not guessed at.
    assert_eq!(refused("9", &[]), WriteError::OrderUnconfirmed);
    let over = [("disclosed_quantity", "196")];
    assert_eq!(refused("1", &over), WriteError::DisclosedOverQuantity);
    assert_eq!(account.writes().len(), 3);

    // An answer about another order is not about this one.
    account
        .book()
        .refusals
        .push_back((200, done("2").to_string()));
    let error = send(&account, &Write::Modify, change("1", &[])).unwrap_err();
    assert_eq!(broker_error(error), WriteError::AckInvalid);
}

#[test]
fn a_cancel_says_whether_the_order_is_for_after_the_market() {
    let cancel = |id| payload(&[("_op", "cancel"), ("order_id", id)]);
    let account = Account::new().resting("1", CALL).with(Order {
        id: "2".to_owned(),
        key: SHARE.to_owned(),
        amo: true,
        ..waiting()
    });
    send(&account, &Write::Cancel, cancel("1")).unwrap();
    send(&account, &Write::Cancel, cancel("2")).unwrap();
    assert_eq!(account.writes(), ["cancel 1 NO", "cancel 2 YES"]);
    let error = broker_error(send(&account, &Write::Cancel, cancel("1")).unwrap_err());
    assert!(error.refused());

    // One that cannot be looked up is still cancelled.
    let account = Account::new().resting("1", CALL);
    account.book().unread = true;
    send(&account, &Write::Cancel, cancel("1")).unwrap();
    assert_eq!(account.writes(), ["cancel 1 NO"]);
}

#[test]
fn an_orders_state_and_a_contracts_position_are_read() {
    let account = Account::new()
        .with(Order {
            id: "1".to_owned(),
            key: CALL.to_owned(),
            filled: 65,
            ..waiting()
        })
        .with(Order {
            id: "2".to_owned(),
            key: CALL.to_owned(),
            status: "unheard of",
            ..waiting()
        })
        .holding(CALL, "NRML", 130)
        .holding(CALL, "MIS", -65);
    let status = |id| run(account.adapter().order_status(id));
    assert_eq!(status("1"), Ok(OrderStatus::PartiallyFilled));
    assert_eq!(status("2"), Err(WriteError::ReadInvalid));
    assert_eq!(status("9"), Err(WriteError::ReadInvalid));
    let net =
        |symbol, exchange, product| run(account.adapter().net_position(symbol, exchange, product));
    assert_eq!(net("NIFTY29DEC2626000CE", "NFO", "NRML"), Ok(130));
    assert_eq!(net("NIFTY29DEC2626000CE", "NFO", ""), Ok(-65));
    assert_eq!(net("SBIN", "NSE", "CNC"), Ok(0));
    // Nor is one called closed that may be the one that cannot be read.
    let account = Account::new().holding(CALL, "??", 65);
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
    assert_eq!(call("NRML", Side::Buy), Ok(125));
    assert_eq!(call("NRML", Side::Sell), Ok(0));
    assert_eq!(call("", Side::Buy), Ok(0));
    assert_eq!(units("SBIN", "NSE", "NRML", Side::Buy), Ok(0));
    account.book().orders[0].status = "cancelled";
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
        adapter_id: "kotakneo".to_owned(),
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
        .with(Order {
            id: "2".to_owned(),
            key: SHARE.to_owned(),
            product: "CNC".to_owned(),
            amo: true,
            ..waiting()
        })
        // One that is over.
        .with(Order {
            id: "3".to_owned(),
            key: CALL.to_owned(),
            status: "rejected",
            ..waiting()
        });
    closed(&account);
    assert_eq!(
        account.writes(),
        [
            "cancel 1 NO",
            "cancel 2 YES",
            "NIFTY26DEC25000PE NRML B 65",
            "SBIN-EQ MIS S 10",
            "NIFTY26DEC26000CE NRML S 130",
        ]
    );
    let sent = &account.bodies(PLACE)[0];
    let tag = sent["ig"].as_str().unwrap();
    assert!(tag.starts_with("FTE"), "{tag}");
    let mut sent = sent.clone();
    sent["ig"].take();
    assert_eq!(
        sent,
        json!({"am": "NO", "dq": "0", "es": "nse_fo", "ig": null, "mp": "0",
            "os": "NEOTRADEAPI", "pc": "NRML", "pr": "0", "pt": "MKT", "qt": "65",
            "rt": "DAY", "tp": "0", "ts": "NIFTY26DEC25000PE", "tt": "B"})
    );
}

#[test]
fn over_the_freeze_it_goes_in_turns() {
    let account = Account::new().holding(CALL, "NRML", 4_550);
    closed(&account);
    assert_eq!(account.writes().len(), 3);
    assert_eq!(account.net(CALL), 0);
}

#[test]
fn an_order_in_a_state_kotak_does_not_document_is_cancelled() {
    let account = Account::new().with(Order {
        id: "1".to_owned(),
        key: CALL.to_owned(),
        status: "unheard of",
        ..waiting()
    });
    assert!(!close_everything(&account).complete());
    assert_eq!(account.writes().first().unwrap(), "cancel 1 NO");
}

#[test]
fn what_cannot_be_read_is_left_and_said() {
    // A bracket's position is closed with its own legs only.
    for product in ["??", "BO"] {
        let account = Account::new()
            .holding(PUT, product, 65)
            .holding(CALL, "NRML", 65);
        assert!(!close_everything(&account).complete());
        assert_eq!(account.writes(), ["NIFTY26DEC26000CE NRML S 65"]);
    }
    // Units sold that are below zero may be bought or sold.
    let account = Account::new().holding(CALL, "NRML", 65);
    for held in account.book().held.values_mut() {
        held.sold = -65;
    }
    assert!(!close_everything(&account).complete());
    assert!(account.writes().is_empty());
    // Nothing is open in it, whatever it is.
    let account = Account::new().holding(PUT, "??", 0);
    closed(&account);
    // An order that may matter.
    let account = Account::new().holding(CALL, "NRML", 65).with(Order {
        id: "1".to_owned(),
        key: PUT.to_owned(),
        product: "??".to_owned(),
        ..waiting()
    });
    assert!(!close_everything(&account).complete());
    // One that is over does not.
    let account = Account::new().holding(CALL, "NRML", 65).with(Order {
        id: "1".to_owned(),
        key: PUT.to_owned(),
        product: "??".to_owned(),
        status: "cancelled",
        ..waiting()
    });
    closed(&account);
    assert_eq!(account.net(CALL), 0);
}

#[test]
fn an_exit_whose_answer_is_lost_is_not_sent_again() {
    let account = Account::new().holding(CALL, "NRML", 130);
    account.book().lose_next = true;
    closed(&account);
    assert_eq!(account.writes().len(), 1);
    assert_eq!(account.net(CALL), 0);
}

#[test]
fn a_refused_exit_is_tried_three_times_and_then_said() {
    let account = Account::new().holding(CALL, "NRML", 65);
    account
        .book()
        .refusals
        .extend((0..9).map(|_| short_of_money()));
    assert!(!close_everything(&account).complete());
    assert_eq!(account.writes().len(), 3);

    // Refused with its answer lost: only its tag in the book tells.
    let account = Account::new().holding(CALL, "NRML", 65);
    account.book().rejects = 9;
    account.book().lose_next = true;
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
        .holding(CRUDE, "NRML", 1)
        .holding(CALL, "NRML", 65);
    assert!(!close_everything(&account).complete());
    assert_eq!(account.writes(), ["NIFTY26DEC26000CE NRML S 65"]);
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
            30 => &["NIFTY26DEC26000CE NRML S 30"],
            _ => &["NIFTY26DEC26000CE NRML B 65"],
        };
        assert_eq!(account.writes(), expected);
    }
}
