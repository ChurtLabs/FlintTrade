//! TradeSmart's order requests and answers, through the router, the gate and
//! the official SDK, against a server on loopback that behaves like
//! TradeSmart's: it fills market orders, refuses one over the freeze
//! quantity, and may answer late or refuse. Every token and account here is
//! made up; the answers have the shapes of TradeSmart's API V2.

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
use flinttrade_brokers::live::LiveBand;
use flinttrade_brokers::router::{
    AccountAcls, RouterRefusal, WriteCall, WriteLatches, WriteRouter,
};
use flinttrade_brokers::tradesmart::{TradeSmartAccount, TradeSmartAdapter};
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

const CALL: &str = "NFO|43210";
const PUT: &str = "NFO|43211";
/// Its freeze quantity is not in FlintTrade's own files.
const OTHER: &str = "NFO|43212";
const SHARE: &str = "NSE|3045";
const CRUDE: &str = "MCX|500";
/// The most units of one exchange order.
const FREEZE: i64 = 1_800;

fn trading_symbol(key: &str) -> &'static str {
    match key {
        CALL => "NIFTY29DEC26C26000",
        PUT => "NIFTY29DEC26P26000",
        OTHER => "BANKNIFTY29DEC26C60000",
        SHARE => "SBIN-EQ",
        CRUDE => "CRUDEOIL18DEC26",
        _ => panic!("{key}"),
    }
}

fn key_of(exchange: &str, symbol: &str) -> String {
    [CALL, PUT, OTHER, SHARE, CRUDE]
        .into_iter()
        .find(|key| key.starts_with(exchange) && trading_symbol(key) == symbol)
        .unwrap()
        .to_owned()
}

#[derive(Debug, Clone)]
struct Order {
    id: String,
    key: String,
    product: String,
    /// The number of the cover or bracket order it is the exit leg of.
    leg_of: Option<String>,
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
    /// Resting GTT and OCO alerts, by id and TradeSmart's type.
    alerts: Vec<(&'static str, &'static str)>,
    /// By key and TradeSmart's product.
    held: BTreeMap<(String, String), Held>,
    /// Margin-funded shares carried from an earlier day: held, and used.
    funded: BTreeMap<String, (i64, i64)>,
    sent: Vec<(String, Value)>,
    /// What the next writes are answered with, not done.
    refusals: VecDeque<(u16, &'static str)>,
    /// Writes to do before the refusals begin.
    refuse_after: usize,
    /// The next order is placed but its answer is lost.
    lose_next: bool,
    /// The calls that answer nothing that can be read.
    unread: BTreeSet<&'static str>,
}

const SHORT_OF_MONEY: (u16, &str) = (
    200,
    r#"{"stat":"Not_Ok","emsg":"RED:Margin Shortfall:TradeSmart's own words"}"#,
);

fn no_data() -> Value {
    json!({"stat": "Not_Ok", "emsg": "Error Occurred : 5 \"no data\""})
}

fn list(rows: Vec<Value>) -> Value {
    if rows.is_empty() {
        no_data()
    } else {
        Value::Array(rows)
    }
}

fn split(key: &str) -> (&str, &str) {
    key.split_once('|').unwrap()
}

impl Book {
    fn place(&mut self, asked: &Value) -> Value {
        let text = |name: &str| asked[name].as_str().unwrap_or_default().to_owned();
        let quantity: i64 = text("qty").parse().unwrap();
        let key = key_of(&text("exch"), &text("tsym"));
        if quantity > FREEZE && !key.starts_with("NSE") {
            return json!({"stat": "Not_Ok", "emsg": "quantity over the freeze"});
        }
        let id = format!("2612290000{:04}", self.orders.len());
        let filled = text("prctyp") == "MKT";
        let buys = text("trantype") == "B";
        self.orders.push(Order {
            id: id.clone(),
            key: key.clone(),
            product: text("prd"),
            leg_of: None,
            buys,
            quantity,
            filled: if filled { quantity } else { 0 },
            status: if filled { "COMPLETE" } else { "OPEN" },
            tag: asked["remarks"].as_str().map(ToOwned::to_owned),
        });
        if filled {
            let row = self.held.entry((key, text("prd"))).or_default();
            if buys {
                row.bought += quantity;
            } else {
                row.sold += quantity;
            }
        }
        json!({"stat": "Ok", "norenordno": id, "request_time": "10:00:00 29-12-2026"})
    }

    /// Ends an order; the leg of a cover order goes at the market.
    fn end(&mut self, asked: &Value, leg: bool) -> Value {
        let id = asked["norenordno"].as_str().unwrap();
        let Some(order) = self.orders.iter_mut().find(|order| order.id == id) else {
            return json!({"stat": "Not_Ok", "emsg": "Order not found"});
        };
        if order.leg_of.is_some() != leg {
            return json!({"stat": "Not_Ok", "emsg": "Not for this order"});
        }
        order.status = "CANCELED";
        if leg {
            assert_eq!(asked["prd"], order.product.as_str());
            let of = (order.key.clone(), order.product.clone());
            let (buys, quantity) = (order.buys, order.quantity);
            let row = self.held.get_mut(&of).unwrap();
            if buys {
                row.bought += quantity;
            } else {
                row.sold += quantity;
            }
        }
        json!({"stat": "Ok", "result": id})
    }

    fn answer(&mut self, endpoint: &str, asked: &Value) -> Option<(u16, String)> {
        let write = matches!(
            endpoint,
            "PlaceOrder"
                | "ModifyOrder"
                | "CancelOrder"
                | "ExitSNOOrder"
                | "CancelGTTOrder"
                | "CancelOCOOrder"
        );
        if self.unread.contains(endpoint) {
            return Some((503, "<html>".to_owned()));
        }
        if write && self.refuse_after > 0 {
            self.refuse_after -= 1;
        } else if write && let Some((status, body)) = self.refusals.pop_front() {
            return Some((status, body.to_owned()));
        }
        let answer = match endpoint {
            "OrderBook" => list(
                self.orders
                    .iter()
                    .map(|order| {
                        let (exchange, token) = split(&order.key);
                        let mut row = json!({
                            "stat": "Ok", "norenordno": order.id, "exch": exchange,
                            "token": token, "tsym": trading_symbol(&order.key),
                            "prd": order.product, "prctyp": "LMT", "ret": "DAY",
                            "trantype": if order.buys { "B" } else { "S" },
                            "qty": order.quantity.to_string(), "status": order.status,
                        });
                        if order.filled > 0 {
                            row["fillshares"] = json!(order.filled.to_string());
                        }
                        if let Some(tag) = &order.tag {
                            row["remarks"] = json!(tag);
                        }
                        if let Some(parent) = &order.leg_of {
                            row["snonum"] = json!(parent);
                        }
                        row
                    })
                    .collect(),
            ),
            "PositionBook" => list(
                self.held
                    .iter()
                    .map(|((key, product), held)| {
                        let (exchange, token) = split(key);
                        json!({
                            "stat": "Ok", "exch": exchange, "token": token,
                            "tsym": trading_symbol(key), "prd": product,
                            "netqty": held.net().to_string(),
                            "daybuyqty": held.bought.to_string(),
                            "daysellqty": held.sold.to_string(),
                        })
                    })
                    .collect(),
            ),
            "Holdings" => {
                assert_eq!(asked["prd"], "F");
                list(
                    self.funded
                        .iter()
                        .map(|(key, (held, used))| {
                            let (exchange, token) = split(key);
                            json!({
                                "stat": "Ok", "holdqty": held.to_string(),
                                "usedqty": used.to_string(),
                                "exch_tsym": [
                                    {"exch": "BSE", "token": "500112", "tsym": "SBIN"},
                                    {"exch": exchange, "token": token,
                                     "tsym": trading_symbol(key)},
                                ],
                            })
                        })
                        .collect(),
                )
            }
            "GetPendingGTTOrder" => list(
                self.alerts
                    .iter()
                    .map(|(id, kind)| json!({"stat": "Ok", "al_id": id, "ai_t": kind}))
                    .collect(),
            ),
            "GetSecurityInfo" => json!({
                "stat": "Ok", "exch": asked["exch"], "token": asked["token"],
                "ls": "30", "frzqty": FREEZE.to_string(),
            }),
            "PlaceOrder" => self.place(asked),
            "ModifyOrder" => json!({"stat": "Ok", "result": asked["norenordno"]}),
            "CancelOrder" => self.end(asked, false),
            "ExitSNOOrder" => self.end(asked, true),
            "CancelGTTOrder" | "CancelOCOOrder" => {
                let id = asked["al_id"].as_str().unwrap();
                let oco = endpoint == "CancelOCOOrder";
                self.alerts
                    .retain(|(held, kind)| *held != id || kind.starts_with("LMT_") != oco);
                json!({"stat": "OI deleted", "al_id": id})
            }
            other => panic!("{other}"),
        };
        if endpoint == "PlaceOrder" && std::mem::take(&mut self.lose_next) {
            return None;
        }
        Some((200, answer.to_string()))
    }
}

fn unescape(body: &str) -> String {
    let mut out = Vec::new();
    let mut bytes = body.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let hex = [bytes.next().unwrap(), bytes.next().unwrap()];
            out.push(u8::from_str_radix(std::str::from_utf8(&hex).unwrap(), 16).unwrap());
        } else {
            out.push(byte);
        }
    }
    String::from_utf8(out).unwrap()
}

fn serve(mut stream: TcpStream, book: &Mutex<Book>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let (mut first, mut length) = (String::new(), 0);
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
        if first.is_empty() {
            first.clone_from(&line);
        }
        if line == "\r\n" {
            break;
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let body = unescape(&String::from_utf8(body).unwrap());
    let endpoint = first.split_whitespace().nth(1).unwrap()[1..].to_owned();
    let asked: Value = serde_json::from_str(body.strip_prefix("jData=").unwrap()).unwrap();
    let answer = {
        let mut book = book.lock().unwrap();
        book.sent.push((endpoint.clone(), asked.clone()));
        book.answer(&endpoint, &asked)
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

    fn adapter(&self) -> TradeSmartAdapter<Names> {
        let session = BrokerSession {
            user_id: "TS1234".to_owned(),
            token: AccessToken::new("made-up-token".to_owned()),
            read_only: false,
            expires_at: datetime!(2026-12-30 06:00 +5:30),
        };
        let account = TradeSmartAccount::new(&self.base);
        TradeSmartAdapter::new(account.wire(&session).unwrap(), Names, false)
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
            product: "M".to_owned(),
            leg_of: None,
            buys: true,
            quantity: 65,
            filled: 0,
            status: "OPEN",
            tag: None,
        });
        self
    }

    /// An open cover order: bought, with its stop resting.
    fn covered(self, leg: &str, key: &str, quantity: i64) -> Self {
        let this = self.holding(key, "H", quantity).resting(leg, key);
        if let Some(order) = this.book().orders.last_mut() {
            "H".clone_into(&mut order.product);
            order.leg_of = Some("26122900001".to_owned());
            order.buys = false;
            order.quantity = quantity;
            order.status = "TRIGGER_PENDING";
        }
        this
    }

    fn net(&self, key: &str) -> i64 {
        self.book()
            .held
            .iter()
            .filter(|((held, _), _)| held == key)
            .map(|(_, held)| held.net())
            .sum()
    }

    fn requests(&self, endpoint: &str) -> Vec<Value> {
        self.book()
            .sent
            .iter()
            .filter(|(name, _)| name == endpoint)
            .map(|(_, asked)| asked.clone())
            .collect()
    }

    /// Every write, in short.
    fn writes(&self) -> Vec<String> {
        self.book()
            .sent
            .iter()
            .filter_map(|(endpoint, asked)| {
                let part = |name: &str| asked[name].as_str().unwrap_or("-").to_owned();
                match endpoint.as_str() {
                    "PlaceOrder" => Some(format!(
                        "{} {} {} {}",
                        part("tsym"),
                        part("prd"),
                        part("trantype"),
                        part("qty")
                    )),
                    "ModifyOrder" | "CancelOrder" | "ExitSNOOrder" => {
                        Some(format!("{endpoint} {}", part("norenordno")))
                    }
                    "CancelGTTOrder" | "CancelOCOOrder" => {
                        Some(format!("{endpoint} {}", part("al_id")))
                    }
                    _ => None,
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
            _ => None,
        }
    }

    fn trading_symbol(&self, key: &str) -> Option<String> {
        matches!(key, SHARE | CALL).then(|| trading_symbol(key).to_owned())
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
    acls.set("tradesmart", "A1", ["operator"]);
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
        "tradesmart",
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
        adapter_id: "tradesmart",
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
    assert_eq!(ids, ["26122900000000"]);
    assert_eq!(
        account.requests("PlaceOrder"),
        [
            json!({"uid": "TS1234", "actid": "TS1234", "exch": "NSE", "tsym": "SBIN-EQ",
                "qty": "10", "prc": "801.05", "dscqty": "5", "prd": "C", "trantype": "B",
                "prctyp": "LMT", "ret": "DAY", "amo": "No", "ordersource": "API"})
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
    let sent = &account.requests("PlaceOrder")[0];
    let part = |name: &str| sent[name].as_str().unwrap().to_owned();
    assert_eq!(part("prctyp"), "SL-LMT");
    assert_eq!(
        (part("prc"), part("trgprc")),
        ("801.05".into(), "800.5".into())
    );
    assert_eq!((part("amo"), part("ret")), ("Yes".into(), "IOC".into()));
}

#[test]
fn what_tradesmart_cannot_take_is_refused_before_anything_is_sent() {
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
    for (status, body, kind) in [
        (200, SHORT_OF_MONEY.1, Kind::OrderRejected),
        (
            200,
            r#"{"stat":"Not_Ok","emsg":"17070: The Price is out of the current LPP range."}"#,
            Kind::InvalidPrice,
        ),
        (
            200,
            r#"{"stat":"Not_Ok","emsg":"Session Expired :  Invalid Session Key"}"#,
            Kind::SessionExpired,
        ),
        (403, r#"{"stat":"Not_Ok","emsg":"x"}"#, Kind::AuthFailed),
        (429, r#"{"stat":"Not_Ok","emsg":"x"}"#, Kind::RateLimited),
    ] {
        let account = Account::new();
        account.book().refusals.push_back((status, body));
        let error = send(&account, &Write::Place, limit("SBIN", "NSE").payload()).unwrap_err();
        let error = broker_error(error);
        assert!(error.refused(), "{error:?}");
        assert_eq!(error.too_fast(), kind == Kind::RateLimited);
        assert!(
            matches!(&error, WriteError::Broker { kind: said, .. } if *said == kind),
            "{error:?}"
        );
        assert!(!error.to_string().contains("own words"));
        assert_eq!(account.writes().len(), 1, "sent once");
    }
    for (status, body) in [
        (500, "<html>"),
        (502, r#"{"stat":"Not_Ok","emsg":"gateway"}"#),
        (200, r#"{"stat":"Ok"}"#),
        (200, "[]"),
    ] {
        let account = Account::new();
        account.book().refusals.push_back((status, body));
        let error = send(&account, &Write::Place, limit("SBIN", "NSE").payload()).unwrap_err();
        let error = broker_error(error);
        assert!(!error.refused() && !error.sent_nothing(), "{error:?}");
        assert_eq!(account.writes().len(), 1, "sent once");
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
    let account = Account::new().holding(CALL, "M", 4_550);
    let ids = send(&account, &Write::Place, exit("4550")).unwrap();
    assert_eq!(ids.len(), 3);
    assert_eq!(
        account.writes(),
        [
            "NIFTY29DEC26C26000 M S 1755",
            "NIFTY29DEC26C26000 M S 1755",
            "NIFTY29DEC26C26000 M S 1040",
        ]
    );

    // More than ten pieces is refused whole.
    let account = Account::new().holding(CALL, "M", 19_500);
    let error = broker_error(send(&account, &Write::Place, exit("19500")).unwrap_err());
    assert_eq!(error, WriteError::BadQuantity);
    assert!(account.writes().is_empty());
}

#[test]
fn an_exit_stops_at_the_first_piece_that_fails() {
    // The first refused: nothing stands.
    let account = Account::new().holding(CALL, "M", 4_550);
    account.book().refusals.push_back(SHORT_OF_MONEY);
    let error = broker_error(send(&account, &Write::Place, exit("4550")).unwrap_err());
    assert!(error.refused());
    assert_eq!(account.writes().len(), 1);

    // One stands: only the book tells.
    let account = Account::new().holding(CALL, "M", 4_550);
    account.book().refuse_after = 1;
    account.book().refusals.push_back(SHORT_OF_MONEY);
    let error = broker_error(send(&account, &Write::Place, exit("4550")).unwrap_err());
    assert_eq!(error, WriteError::AckInvalid);
    assert_eq!(account.writes().len(), 2);
}

#[test]
fn a_change_sends_the_whole_order_again() {
    let account = Account::new().resting("26122900000007", CALL);
    account.book().orders[0].tag = Some("MINE1".to_owned());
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
    assert_eq!(
        account.requests("ModifyOrder"),
        [json!({"uid": "TS1234", "actid": "TS1234", "exch": "NFO",
                "norenordno": "26122900000007", "tsym": "NIFTY29DEC26C26000", "qty": "130",
                "prc": "102.5", "prctyp": "SL-LMT", "prd": "M", "trgprc": "101", "ret": "DAY",
                "remarks": "MINE1", "ordersource": "API"})]
    );
    // Its change has no place for one.
    let error = send(
        &account,
        &Write::Modify,
        change(&[("disclosed_quantity", "65")]),
    );
    let error = broker_error(error.unwrap_err());
    assert_eq!(error, WriteError::PayloadInvalid("disclosed_quantity"));

    // An order the book does not show is not guessed at.
    let account = Account::new();
    let error = broker_error(send(&account, &Write::Modify, change(&[])).unwrap_err());
    assert_eq!(error, WriteError::OrderUnconfirmed);
    assert!(account.writes().is_empty());
}

#[test]
fn a_cancel_ends_an_order_or_a_cover_orders_leg() {
    let cancel = |id| payload(&[("_op", "cancel"), ("order_id", id)]);
    let account = Account::new().resting("7", SHARE).covered("8", CALL, 65);
    send(&account, &Write::Cancel, cancel("7")).unwrap();
    send(&account, &Write::Cancel, cancel("8")).unwrap();
    assert_eq!(account.writes(), ["CancelOrder 7", "ExitSNOOrder 8"]);

    // One that cannot be looked up is still cancelled.
    let account = Account::new().resting("7", SHARE);
    account.book().unread.insert("OrderBook");
    send(&account, &Write::Cancel, cancel("7")).unwrap();
    assert_eq!(account.writes(), ["CancelOrder 7"]);
}

#[test]
fn an_orders_state_and_a_contracts_position_are_read() {
    let account = Account::new()
        .resting("7", CALL)
        .holding(CALL, "M", 130)
        .holding(CALL, "I", -65)
        .holding(SHARE, "F", 0);
    {
        let mut book = account.book();
        book.held
            .get_mut(&(SHARE.to_owned(), "F".to_owned()))
            .unwrap()
            .bought = 3;
        book.funded.insert(SHARE.to_owned(), (100, 40));
        book.orders[0].filled = 5;
    }
    let status = |id| run(account.adapter().order_status(id));
    assert_eq!(status("7"), Ok(OrderStatus::PartiallyFilled));
    assert_eq!(status("8"), Err(WriteError::ReadInvalid));
    let net =
        |symbol, exchange, product| run(account.adapter().net_position(symbol, exchange, product));
    assert_eq!(net("NIFTY29DEC2626000CE", "NFO", "NRML"), Ok(130));
    assert_eq!(net("NIFTY29DEC2626000CE", "NFO", "MIS"), Ok(-65));
    // Bought today, and what is left of what was carried.
    assert_eq!(net("SBIN", "NSE", "MTF"), Ok(63));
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
    account.book().orders[0].status = "CANCELED";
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
        adapter_id: "tradesmart".to_owned(),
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
        .holding(CALL, "M", 130)
        .holding(PUT, "M", -65)
        .holding(SHARE, "I", 10)
        .resting("1", CALL);
    account.book().alerts = vec![("901", "LTP_A_O"), ("902", "LMT_BOS_O")];
    closed(&account);
    assert_eq!(
        account.writes(),
        [
            "CancelOrder 1",
            "CancelGTTOrder 901",
            "CancelOCOOrder 902",
            "NIFTY29DEC26P26000 M B 65",
            "NIFTY29DEC26C26000 M S 130",
            "SBIN-EQ I S 10",
        ]
    );
}

#[test]
fn a_cover_orders_position_is_closed_through_its_leg_only() {
    let account = Account::new().covered("8", CALL, 65);
    closed(&account);
    assert_eq!(account.writes(), ["ExitSNOOrder 8"]);
    assert_eq!(account.net(CALL), 0);

    // With no leg to end, it is left and said.
    let account = Account::new().holding(CALL, "H", 65);
    assert!(!close_everything(&account).complete());
    assert!(account.writes().is_empty());
}

#[test]
fn a_position_over_the_freeze_is_closed_in_turns() {
    let account = Account::new().holding(CALL, "M", 4_550);
    closed(&account);
    assert_eq!(account.writes().len(), 3);
    assert_eq!(account.net(CALL), 0);

    // Not in FlintTrade's files: TradeSmart is asked.
    let account = Account::new().holding(OTHER, "M", 2_400);
    closed(&account);
    assert_eq!(
        account.writes(),
        [
            "BANKNIFTY29DEC26C60000 M S 1800",
            "BANKNIFTY29DEC26C60000 M S 600",
        ]
    );
}

#[test]
fn an_exit_whose_answer_is_lost_is_not_sent_again() {
    let account = Account::new().holding(CALL, "M", 130);
    account.book().lose_next = true;
    closed(&account);
    assert_eq!(account.writes().len(), 1);
    assert_eq!(account.net(CALL), 0);
}

#[test]
fn a_refused_exit_is_tried_three_times_and_then_said() {
    let account = Account::new().holding(CALL, "M", 65);
    account.book().refusals.extend([SHORT_OF_MONEY; 9]);
    assert!(!close_everything(&account).complete());
    assert_eq!(account.writes().len(), 3);
}

#[test]
fn margin_funded_shares_are_sold_once() {
    // Forty of a hundred carried were sold today, and three bought.
    let account = Account::new();
    {
        let mut book = account.book();
        book.funded.insert(SHARE.to_owned(), (100, 40));
        book.held.insert(
            (SHARE.to_owned(), "F".to_owned()),
            Held {
                overnight: 0,
                bought: 3,
                sold: 40,
            },
        );
    }
    closed(&account);
    assert_eq!(account.writes(), ["SBIN-EQ F S 63"]);

    // Unread, they may be open: the rest is closed and it is said.
    let account = Account::new().holding(CALL, "M", 65);
    account.book().unread.insert("Holdings");
    assert!(!close_everything(&account).complete());
    assert_eq!(account.net(CALL), 0);
}

#[test]
fn delivery_shares_sold_today_are_not_bought_back() {
    let account = Account::new().holding(SHARE, "C", -10);
    closed(&account);
    assert!(account.writes().is_empty());
}

#[test]
fn a_commodity_position_is_left_and_said() {
    let account = Account::new().holding(CRUDE, "M", 1).holding(CALL, "M", 65);
    assert!(!close_everything(&account).complete());
    assert_eq!(account.writes(), ["NIFTY29DEC26C26000 M S 65"]);
}

#[test]
fn alerts_that_cannot_be_read_do_not_hold_back_the_close() {
    let account = Account::new().holding(CALL, "M", 65).resting("1", SHARE);
    account.book().alerts = vec![("901", "LTP_A_O")];
    account.book().unread.insert("GetPendingGTTOrder");
    // One may still be waiting, so it is not called finished.
    assert!(!close_everything(&account).complete());
    assert_eq!(
        account.writes(),
        ["CancelOrder 1", "NIFTY29DEC26C26000 M S 65"]
    );
}
