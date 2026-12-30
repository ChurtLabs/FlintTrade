//! Delta Exchange's order requests and answers, through the router, the gate
//! and FlintTrade's own signed client, against a server on loopback that
//! behaves like Delta's: it checks each signature, fills market orders, only
//! closes with a reduce-only order, lists positions late, and may answer late
//! or refuse. Every key and account here is made up; the answers have the
//! shapes of Delta's API V2.

use std::cell::Cell;
use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::future::Future;
use std::hash::{BuildHasher as _, Hasher as _};
use std::io::{BufRead, BufReader, Read, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use flinttrade_brokers::delta::{DeltaAccount, DeltaAdapter};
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
use hmac::{Hmac, KeyInit as _, Mac as _};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use sha2::Sha256;
use time::OffsetDateTime;
use time::macros::{date, datetime, time};

fn run<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

const NOW: OffsetDateTime = datetime!(2026-12-28 11:00 +5:30);
const COIN: u64 = 27;
const OTHER: u64 = 3136;
const CALL: u64 = 5001;
const SPOT: u64 = 9001;

/// The made-up key's secret half, another one each run.
fn secret() -> &'static str {
    static SECRET: OnceLock<String> = OnceLock::new();
    SECRET.get_or_init(|| {
        let part = || RandomState::new().build_hasher().finish();
        format!("{:016x}{:016x}", part(), part())
    })
}

fn symbol(product: u64) -> &'static str {
    match product {
        COIN => "BTCUSD",
        OTHER => "ETHUSD",
        CALL => "C-BTC-90000-310127",
        SPOT => "BTC_INR",
        _ => panic!("{product}"),
    }
}

fn product(symbol_: &str) -> u64 {
    [COIN, OTHER, CALL, SPOT]
        .into_iter()
        .find(|id| symbol(*id) == symbol_)
        .unwrap()
}

#[derive(Default)]
struct Book {
    /// Delta's order rows.
    orders: Vec<Value>,
    /// The contracts open now, by product.
    held: BTreeMap<u64, i64>,
    /// What the list of every position still says, where it is behind.
    listed: BTreeMap<u64, i64>,
    /// Products filled in the last minute.
    fills: Vec<u64>,
    sent: Vec<(String, Value)>,
    /// What the next writes are answered with, not done.
    refusals: VecDeque<(u16, &'static str)>,
    /// How much of each next market order finds someone to trade with.
    depth: VecDeque<i64>,
    /// The next order is placed but its answer is lost.
    lose_next: bool,
    /// The reads that answer nothing that can be read.
    unread: BTreeSet<&'static str>,
    /// Delta names no position where none is left.
    silent_when_flat: bool,
    /// What a person leaves of a position right after it is first looked at.
    by_hand: Option<i64>,
}

const SHORT_OF_MONEY: (u16, &str) = (
    400,
    r#"{"success":false,"error":{"code":"insufficient_margin","context":{"available_balance":"1"}}}"#,
);

fn ok(result: &Value) -> (u16, String) {
    let meta = json!({"after": null, "before": null});
    (
        200,
        json!({"success": true, "result": result, "meta": meta}).to_string(),
    )
}

fn no(status: u16, code: &str) -> (u16, String) {
    (
        status,
        json!({"success": false, "error": {"code": code}}).to_string(),
    )
}

impl Book {
    fn place(&mut self, asked: &Value) -> (u16, String) {
        let id = 1_000 + u64::try_from(self.orders.len()).unwrap();
        let product = product(asked["product_symbol"].as_str().unwrap());
        let size = asked["size"].as_i64().unwrap();
        let sign = if asked["side"] == "buy" { 1 } else { -1 };
        let net = self.held.get(&product).copied().unwrap_or(0);
        let closes = if net * sign < 0 { net.abs() } else { 0 };
        let mut most = size;
        if asked["reduce_only"] == true {
            if closes == 0 {
                return no(400, "no_position_for_reduce_only");
            }
            most = size.min(closes);
        }
        let market = asked["order_type"] == "market_order";
        let filled = if market {
            most.min(self.depth.pop_front().unwrap_or(i64::MAX))
        } else {
            0
        };
        if filled > 0 {
            *self.held.entry(product).or_default() += sign * filled;
            self.fills.push(product);
        }
        let mut order = asked.clone();
        order["id"] = json!(id);
        order["product_id"] = json!(product);
        order["unfilled_size"] = json!(size - filled);
        order["state"] = json!(match (market, filled == size) {
            (_, true) => "closed",
            (true, false) => "cancelled",
            (false, false) if asked.get("stop_order_type").is_some() => "pending",
            (false, false) => "open",
        });
        self.orders.push(order.clone());
        ok(&order)
    }

    fn amend(&mut self, asked: &Value, state: &str) -> (u16, String) {
        let found = self
            .orders
            .iter_mut()
            .find(|order| order["id"] == asked["id"]);
        let Some(order) = found.filter(|order| order["state"] != "cancelled") else {
            return no(404, "open_order_not_found");
        };
        if let Some(product) = asked.get("product_id") {
            assert_eq!(&order["product_id"], product);
        }
        if state == "cancelled" {
            order["state"] = json!(state);
        }
        ok(order)
    }

    fn one(&self, field: &str, value: &Value) -> (u16, String) {
        self.orders
            .iter()
            .rev()
            .find(|order| &order[field] == value)
            .map_or_else(|| no(404, "order_not_found"), ok)
    }

    fn answer(&mut self, method: &str, target: &str, asked: &Value) -> Option<(u16, String)> {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        if self.unread.contains(path) {
            return Some((503, "<html>".to_owned()));
        }
        if method != "GET"
            && let Some((status, body)) = self.refusals.pop_front()
        {
            return Some((status, body.to_owned()));
        }
        if let Some(tag) = path.strip_prefix("/v2/orders/client_order_id/") {
            return Some(self.one("client_order_id", &json!(tag)));
        }
        if let Some(id) = path.strip_prefix("/v2/orders/") {
            return Some(self.one("id", &json!(id.parse::<u64>().unwrap())));
        }
        if let Some(name) = path.strip_prefix("/v2/products/") {
            return Some(ok(&json!({"id": product(name), "symbol": name})));
        }
        let rows = |held: &BTreeMap<u64, i64>| {
            let rows = held.iter().filter(|(_, size)| **size != 0);
            rows.map(|(id, size)| {
                json!({"product_id": id, "product_symbol": symbol(*id), "size": size,
                    "entry_price": "100"})
            })
            .collect::<Value>()
        };
        let answer = match (method, path) {
            ("GET", "/v2/orders") => {
                assert_eq!(query, "states=open%2Cpending&page_size=50");
                let working =
                    |order: &&Value| order["state"] == "open" || order["state"] == "pending";
                ok(&self.orders.iter().filter(working).cloned().collect())
            }
            ("GET", "/v2/fills") => {
                // A minute before the hour of the test, in microseconds.
                assert_eq!(query, "start_time=1798435740000000&page_size=50");
                let row = |id: &u64| json!({"product_id": id, "product_symbol": symbol(*id)});
                ok(&self.fills.iter().map(row).collect())
            }
            ("GET", "/v2/positions/margined") => {
                let mut held = self.held.clone();
                held.extend(self.listed.clone());
                ok(&rows(&held))
            }
            ("GET", "/v2/positions") => {
                let id: u64 = query.strip_prefix("product_id=").unwrap().parse().unwrap();
                assert_ne!(id, SPOT, "a spot pair has no position");
                let open = self.held.get(&id).copied().unwrap_or(0);
                if let Some(left) = self.by_hand.take() {
                    self.held.insert(id, left);
                }
                match open {
                    0 if self.silent_when_flat => ok(&Value::Null),
                    size => ok(&json!({"size": size, "entry_price": "100"})),
                }
            }
            ("POST", "/v2/orders") => self.place(asked),
            ("PUT", "/v2/orders") => self.amend(asked, "open"),
            ("DELETE", "/v2/orders") => self.amend(asked, "cancelled"),
            other => panic!("{other:?}"),
        };
        if method == "POST" && std::mem::take(&mut self.lose_next) {
            return None;
        }
        Some(answer)
    }
}

fn signature(text: &str) -> String {
    use std::fmt::Write as _;
    let mut mac = Hmac::<Sha256>::new_from_slice(secret().as_bytes()).unwrap();
    mac.update(text.as_bytes());
    let mut hex = String::new();
    for byte in mac.finalize().into_bytes() {
        write!(hex, "{byte:02x}").unwrap();
    }
    hex
}

fn serve(mut stream: TcpStream, book: &Mutex<Book>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let (mut first, mut headers) = (String::new(), BTreeMap::new());
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        if line == "\r\n" {
            break;
        }
        if first.is_empty() {
            first = line;
        } else if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    let length = headers.get("content-length").map_or("0", String::as_str);
    let mut body = vec![0; length.parse().unwrap()];
    reader.read_exact(&mut body).unwrap();
    let body = String::from_utf8(body).unwrap();
    let mut words = first.split_whitespace();
    let (method, target) = (words.next().unwrap(), words.next().unwrap());
    let signed = format!("{method}{}{target}{body}", headers["timestamp"]);
    assert_eq!(headers["signature"], signature(&signed), "{signed}");
    assert_eq!(headers["user-agent"], "FlintTrade");
    let asked: Value = serde_json::from_str(&body).unwrap_or_default();
    let answer = {
        let mut book = book.lock().unwrap();
        book.sent
            .push((format!("{method} {target}"), asked.clone()));
        book.answer(method, target, &asked)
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

    fn adapter_that(&self, read_only: bool) -> DeltaAdapter {
        let session = BrokerSession {
            user_id: "42".to_owned(),
            token: AccessToken::new(format!("india_prod:appkey:{}", secret())),
            read_only,
            expires_at: datetime!(2027-12-28 11:00 +5:30),
        };
        let account = DeltaAccount::new(&self.base, || NOW).unwrap();
        DeltaAdapter::new(account.wire(&session).unwrap(), read_only)
    }

    fn adapter(&self) -> DeltaAdapter {
        self.adapter_that(false)
    }

    fn holding(self, product: u64, size: i64) -> Self {
        self.book().held.insert(product, size);
        self
    }

    fn resting(self, id: u64, product: u64) -> Self {
        self.book().orders.push(json!({
            "id": id, "product_id": product, "product_symbol": symbol(product), "size": 10,
            "unfilled_size": 10, "side": "buy", "order_type": "limit_order",
            "stop_order_type": null, "limit_price": "90000", "stop_price": null,
            "trail_amount": null, "time_in_force": "gtc", "state": "open",
        }));
        self
    }

    fn net(&self, product: u64) -> i64 {
        self.book().held.get(&product).copied().unwrap_or(0)
    }

    fn requests(&self, call: &str) -> Vec<Value> {
        let book = self.book();
        let made = book.sent.iter().filter(|(name, _)| name == call);
        made.map(|(_, asked)| asked.clone()).collect()
    }

    /// Every write, in short.
    fn writes(&self) -> Vec<String> {
        self.book()
            .sent
            .iter()
            .filter_map(|(call, asked)| match call.as_str() {
                "POST /v2/orders" => Some(format!(
                    "{} {} {}",
                    asked["product_symbol"].as_str().unwrap(),
                    asked["side"].as_str().unwrap(),
                    asked["size"]
                )),
                "PUT /v2/orders" => Some(format!("change {}", asked["id"])),
                "DELETE /v2/orders" => Some(format!("cancel {}", asked["id"])),
                _ => None,
            })
            .collect()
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
    acls.set("deltaexchange", "A1", ["operator"]);
    acls
}

enum Write {
    Place,
    Modify,
    Cancel,
}

const LAST: i64 = 90_000;

/// Signs `payload` and sends it through the router, the contract's last
/// price being `last`.
fn send_at(
    (account, last): (&DeltaAdapter, Decimal),
    verb: &Write,
    payload: Payload,
) -> Result<Vec<String>, RouterRefusal> {
    let secret = GateSecret::new(&[9; 32]).unwrap();
    let request = identity();
    let context = gate_order(
        &payload,
        &request,
        "deltaexchange",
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
        adapter_id: "deltaexchange",
        account_id: "A1",
        boundary: Boundary {
            secret: &secret,
            backend_incarnation: Some("backend-1"),
            now: now(),
        },
        monotonic: Decimal::ONE,
        today: date!(2026 - 12 - 28),
        last_price: Some(last),
        shares: 0,
    };
    let mut router = router();
    match verb {
        Write::Place => {
            run(router.place(account, context, payload, &call)).map(|ack| ack.order_ids)
        }
        Write::Modify => run(router.modify(account, context, payload, &call)).map(|_| Vec::new()),
        Write::Cancel => run(router.cancel(account, context, payload, &call)).map(|()| Vec::new()),
    }
}

fn send(account: &Account, verb: &Write, payload: Payload) -> Result<Vec<String>, RouterRefusal> {
    send_at((&account.adapter(), Decimal::from(LAST)), verb, payload)
}

fn limit() -> GateOrder {
    let mut order = GateOrder::new("BTCUSD", "BUY");
    order.exchange = "CRYPTO".to_owned();
    order.product = "NRML".to_owned();
    order.pricetype = "LIMIT".to_owned();
    order.price = "90000.50".to_owned();
    order.quantity = "10".to_owned();
    order
}

fn payload(fields: &[(&str, &str)]) -> Payload {
    let text =
        |(name, value): &(&str, &str)| ((*name).to_owned(), Field::Text((*value).to_owned()));
    Payload::new(fields.iter().map(text).collect())
}

fn broker_error(refusal: RouterRefusal) -> WriteError {
    match refusal {
        RouterRefusal::Broker(error) | RouterRefusal::Payload(error) => error,
        other => panic!("{other:?}"),
    }
}

const PLACE: &str = "POST /v2/orders";

#[test]
fn a_limit_order_goes_out_signed_with_its_exact_price() {
    let account = Account::new();
    let ids = send(&account, &Write::Place, limit().payload()).unwrap();
    assert_eq!(ids, ["1000"]);
    assert_eq!(
        account.requests(PLACE),
        [
            json!({"product_symbol": "BTCUSD", "size": 10, "side": "buy",
                "order_type": "limit_order", "limit_price": "90000.5",
                "time_in_force": "gtc", "reduce_only": false})
        ]
    );
}

#[test]
fn a_stop_says_what_sets_it_off_and_an_exit_only_closes() {
    let account = Account::new().holding(COIN, 4);
    let mut order = limit();
    order.action = "SELL".to_owned();
    order.pricetype = "SL".to_owned();
    order.price = "85900".to_owned();
    order.trigger_price = "86000".to_owned();
    order.exit_only = true;
    order.validity = Some("ioc".to_owned());
    send(&account, &Write::Place, order.payload()).unwrap();
    assert_eq!(
        account.requests(PLACE),
        [
            json!({"product_symbol": "BTCUSD", "size": 4, "side": "sell",
                "order_type": "limit_order", "limit_price": "85900",
                "stop_order_type": "stop_loss_order", "stop_price": "86000",
                "stop_trigger_method": "mark_price", "time_in_force": "ioc",
                "reduce_only": true})
        ],
        "cut to what is open"
    );
}

#[test]
fn a_price_guard_in_rupees_does_not_let_a_cheap_coin_through() {
    // Two rupees either way would let an order at fifteen times the price of
    // a ten cent coin go.
    let account = Account::new();
    let mut order = limit();
    order.price = "1.5".to_owned();
    let cheap = Decimal::new(1, 1);
    let sent = send_at((&account.adapter(), cheap), &Write::Place, order.payload());
    assert_eq!(sent.unwrap_err().code(), "live_price_outside_band");
    order.price = "0.105".to_owned();
    send_at((&account.adapter(), cheap), &Write::Place, order.payload()).unwrap();
    assert_eq!(account.writes().len(), 1);
}

#[test]
fn what_delta_cannot_take_is_refused_before_anything_is_sent() {
    let account = Account::new();
    let refused = |change: &dyn Fn(&mut GateOrder)| {
        let mut order = limit();
        change(&mut order);
        let error = broker_error(send(&account, &Write::Place, order.payload()).unwrap_err());
        assert!(error.sent_nothing(), "{error:?}");
        error
    };
    for (error, change) in [
        (
            WriteError::UnsupportedProduct,
            &(|order: &mut GateOrder| order.product = "MIS".to_owned()) as &dyn Fn(&mut GateOrder),
        ),
        (WriteError::UnsupportedProduct, &|order| {
            order.symbol = "BTC_INR".to_owned();
        }),
        (WriteError::VarietyNotPorted, &|order| {
            order.variety = "bracket".to_owned();
        }),
        (WriteError::VarietyRefused, &|order| {
            order.variety = "amo".to_owned();
        }),
        (WriteError::VarietyNotPorted, &|order| {
            order.stop_loss_price = "80000".to_owned();
        }),
        (WriteError::VarietyNotPorted, &|order| {
            order.target_price = "95000".to_owned();
        }),
        (WriteError::UnsupportedValidity, &|order| {
            order.validity = Some("GTT".to_owned());
        }),
        (WriteError::PayloadInvalid("disclosed_quantity"), &|order| {
            order.disclosed_quantity = "5".to_owned();
        }),
        (WriteError::BadQuantity, &|order| {
            order.quantity = "0.5".to_owned();
        }),
    ] {
        assert_eq!(refused(change), error);
    }
    let read_only = account.adapter_that(true);
    let at = (&read_only, Decimal::from(LAST));
    assert!(send_at(at, &Write::Place, limit().payload()).is_err());
    assert!(account.book().sent.is_empty());
}

#[test]
fn a_refusal_is_told_from_an_answer_that_says_nothing() {
    use BrokerErrorKind as Kind;
    for (status, body, kind) in [
        (400, SHORT_OF_MONEY.1, Kind::InsufficientFunds),
        // Said with a success status, it is still a no.
        (200, SHORT_OF_MONEY.1, Kind::InsufficientFunds),
        (
            400,
            r#"{"success":false,"error":{"code":"order_size_exceed_available"}}"#,
            Kind::OrderRejected,
        ),
        (
            400,
            r#"{"success":false,"error":{"code":"order_max_size_exceeded"}}"#,
            Kind::InvalidQuantity,
        ),
        (
            401,
            r#"{"success":false,"error":{"code":"invalid_api_key"}}"#,
            Kind::SessionExpired,
        ),
        // Too slow a line: the key is still good.
        (
            401,
            r#"{"error":"SignatureExpired","message":"signature has expired"}"#,
            Kind::Timeout,
        ),
        (
            401,
            r#"{"success":false,"error":{"code":"ip_not_whitelisted_for_api_key"}}"#,
            Kind::AuthFailed,
        ),
        (429, "{}", Kind::RateLimited),
    ] {
        let account = Account::new();
        account.book().refusals.push_back((status, body));
        let error = send(&account, &Write::Place, limit().payload()).unwrap_err();
        let error = broker_error(error);
        assert!(error.refused(), "{error:?}");
        assert_eq!(error.too_fast(), kind == Kind::RateLimited);
        assert!(
            matches!(&error, WriteError::Broker { kind: said, .. } if *said == kind),
            "{error:?}"
        );
        assert_eq!(account.writes().len(), 1, "sent once");
    }
    for (status, body) in [
        (500, "<html>"),
        (502, SHORT_OF_MONEY.1),
        (200, "<html>"),
        (200, r#"{"success":true,"result":{}}"#),
        (200, r#"{"success":true}"#),
        (200, "[]"),
    ] {
        let account = Account::new();
        account.book().refusals.push_back((status, body));
        let error = send(&account, &Write::Place, limit().payload()).unwrap_err();
        let error = broker_error(error);
        assert!(!error.refused() && !error.sent_nothing(), "{error:?}");
        assert_eq!(account.writes().len(), 1, "sent once");
    }
    let account = Account::new();
    account.book().lose_next = true;
    let error = broker_error(send(&account, &Write::Place, limit().payload()).unwrap_err());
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
    let error = send(&account, &Write::Place, limit().payload()).unwrap_err();
    assert!(broker_error(error).sent_nothing());
}

fn change(more: &[(&str, &str)]) -> Payload {
    let mut fields = BTreeMap::from([
        ("_op", "modify"),
        ("order_id", "7"),
        ("symbol", "BTCUSD"),
        ("exchange", "CRYPTO"),
        ("action", "BUY"),
        ("product", "NRML"),
        ("pricetype", "LIMIT"),
        ("quantity", "15"),
        ("price", "89000.50"),
        ("trigger_price", "0"),
        ("validity", "DAY"),
    ]);
    fields.extend(more.iter().copied());
    payload(&fields.into_iter().collect::<Vec<_>>())
}

#[test]
fn a_change_names_the_contract_and_the_whole_size() {
    let account = Account::new().resting(7, COIN);
    send(&account, &Write::Modify, change(&[])).unwrap();
    account.book().orders[0]["post_only"] = json!(true);
    send(&account, &Write::Modify, change(&[])).unwrap();
    let plain = json!({"id": 7, "product_id": 27, "size": 15, "limit_price": "89000.5"});
    let mut post_only = plain.clone();
    post_only["post_only"] = json!(true);
    assert_eq!(account.requests("PUT /v2/orders"), [plain, post_only]);
}

#[test]
fn a_change_delta_cannot_make_is_refused_before_it_is_sent() {
    let refused = |account: &Account, more: &[(&str, &str)]| {
        let error = broker_error(send(account, &Write::Modify, change(more)).unwrap_err());
        assert!(account.writes().is_empty());
        error
    };
    let stop = [("pricetype", "SL"), ("trigger_price", "88900")];
    let account = Account::new().resting(7, COIN);
    assert_eq!(
        refused(&account, &stop),
        WriteError::PayloadInvalid("pricetype")
    );
    assert_eq!(
        refused(&account, &[("validity", "IOC")]),
        WriteError::UnsupportedValidity
    );
    assert_eq!(
        refused(&account, &[("order_id", "SEVEN")]),
        WriteError::BadOrderId
    );
    // One whose trigger follows the price would lose that.
    {
        let mut book = account.book();
        book.orders[0]["stop_order_type"] = json!("stop_loss_order");
        book.orders[0]["trail_amount"] = json!("50");
    }
    assert_eq!(
        refused(&account, &stop),
        WriteError::PayloadInvalid("trigger_price")
    );
    // One that cannot be read is not guessed at, and one Delta does not know
    // is its own refusal.
    account.book().unread.insert("/v2/orders/7");
    assert_eq!(refused(&account, &[]), WriteError::OrderUnconfirmed);
    assert!(refused(&Account::new(), &[]).refused());
}

#[test]
fn a_cancel_names_the_contract_and_goes_without_it_too() {
    let cancel = || payload(&[("_op", "cancel"), ("order_id", "7")]);
    let account = Account::new().resting(7, COIN);
    send(&account, &Write::Cancel, cancel()).unwrap();
    assert_eq!(
        account.requests("DELETE /v2/orders"),
        [json!({"id": 7, "product_id": 27})]
    );
    assert_eq!(account.book().orders[0]["state"], "cancelled");

    let account = Account::new().resting(7, COIN);
    account.book().unread.insert("/v2/orders/7");
    send(&account, &Write::Cancel, cancel()).unwrap();
    assert_eq!(account.requests("DELETE /v2/orders"), [json!({"id": 7})]);

    // An answer about another order settles nothing.
    let account = Account::new().resting(7, COIN);
    let other = r#"{"success":true,"result":{"id":8}}"#;
    account.book().refusals.push_back((200, other));
    let error = broker_error(send(&account, &Write::Cancel, cancel()).unwrap_err());
    assert_eq!(error, WriteError::AckInvalid);
}

#[test]
fn an_orders_state_and_a_contracts_position_are_read_as_they_are_now() {
    let account = Account::new().resting(7, COIN).holding(COIN, -12);
    {
        let mut book = account.book();
        book.orders[0]["unfilled_size"] = json!(4);
        book.listed.insert(COIN, 3);
    }
    let status = |id| run(account.adapter().order_status(id));
    assert_eq!(status("7"), Ok(OrderStatus::PartiallyFilled));
    assert!(status("8").unwrap_err().refused());
    let net =
        |symbol, exchange, product| run(account.adapter().net_position(symbol, exchange, product));
    assert_eq!(net("BTCUSD", "CRYPTO", "NRML"), Ok(-12));
    assert_eq!(net("ETHUSD", "CRYPTO", "NRML"), Ok(0));
    assert_eq!(net("BTCUSD", "CRYPTO", "MIS"), Ok(0));
    assert_eq!(
        net("BTCUSD", "NFO", "NRML"),
        Err(WriteError::UnsupportedExchange)
    );
}

#[test]
fn what_waiting_orders_would_close_is_read() {
    let account = Account::new().resting(7, COIN);
    account.book().orders[0]["unfilled_size"] = json!(4);
    let units = |symbol, product, side| {
        run(account
            .adapter()
            .exiting_units(symbol, "CRYPTO", product, side))
    };
    assert_eq!(units("BTCUSD", "NRML", Side::Buy), Ok(4));
    assert_eq!(units("BTCUSD", "NRML", Side::Sell), Ok(0));
    assert_eq!(units("BTCUSD", "MIS", Side::Buy), Ok(0));
    assert_eq!(units("ETHUSD", "NRML", Side::Buy), Ok(0));
    account.book().orders[0]["state"] = json!("cancelled");
    assert_eq!(units("BTCUSD", "NRML", Side::Buy), Ok(0));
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
        adapter_id: "deltaexchange".to_owned(),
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
        .holding(COIN, 12)
        .holding(CALL, -5)
        .resting(1, COIN)
        .resting(2, SPOT);
    account.book().orders[0]["state"] = json!("pending");
    closed(&account);
    assert_eq!(
        account.writes(),
        [
            "cancel 1",
            "cancel 2",
            "C-BTC-90000-310127 buy 5",
            "BTCUSD sell 12",
        ]
    );
    assert_eq!((account.net(COIN), account.net(CALL)), (0, 0));
    let exit = &account.requests(PLACE)[0];
    let tag = exit["client_order_id"].as_str().unwrap();
    assert!(tag.starts_with("FTE") && tag.len() <= 32, "{tag}");
    assert_eq!(
        (
            &exit["reduce_only"],
            &exit["order_type"],
            &exit["time_in_force"]
        ),
        (&json!(true), &json!("market_order"), &json!("ioc"))
    );
}

#[test]
fn a_list_of_positions_that_is_behind_misses_nothing_and_closes_nothing_twice() {
    // Just closed, and still listed as open.
    let account = Account::new().holding(COIN, 0);
    account.book().listed.insert(COIN, 12);
    closed(&account);
    assert!(account.writes().is_empty());

    // Just opened, and not listed yet.
    let account = Account::new().holding(OTHER, 6);
    {
        let mut book = account.book();
        book.listed.insert(OTHER, 0);
        book.fills = vec![OTHER, SPOT];
    }
    closed(&account);
    assert_eq!(account.writes(), ["ETHUSD sell 6"]);

    // Delta names no position once none is left.
    let account = Account::new().holding(COIN, 12);
    account.book().silent_when_flat = true;
    closed(&account);
    assert_eq!(account.writes(), ["BTCUSD sell 12"]);
}

#[test]
fn what_a_thin_book_leaves_is_asked_for_again() {
    let account = Account::new().holding(CALL, 10);
    account.book().depth.extend([4, 3]);
    closed(&account);
    assert_eq!(
        account.writes(),
        [
            "C-BTC-90000-310127 sell 10",
            "C-BTC-90000-310127 sell 6",
            "C-BTC-90000-310127 sell 3",
        ]
    );

    // Nobody to trade with: three tries, and it is said.
    let account = Account::new().holding(CALL, 10);
    account.book().depth.extend([0; 20]);
    assert!(!close_everything(&account).complete());
    assert_eq!(account.writes().len(), 3);
}

#[test]
fn an_exit_whose_answer_is_lost_is_looked_up_not_sent_again() {
    let account = Account::new().holding(COIN, 12);
    account.book().lose_next = true;
    closed(&account);
    assert_eq!(account.writes().len(), 1);
    assert_eq!(account.net(COIN), 0);
    let sent = &account.requests(PLACE)[0];
    let asked = format!(
        "GET /v2/orders/client_order_id/{}",
        sent["client_order_id"].as_str().unwrap()
    );
    assert!(account.book().sent.iter().any(|(call, _)| *call == asked));

    // Lost with part of it left: the rest is still closed.
    let account = Account::new().holding(COIN, 12);
    {
        let mut book = account.book();
        book.lose_next = true;
        book.depth.push_back(5);
    }
    closed(&account);
    assert_eq!(account.writes(), ["BTCUSD sell 12", "BTCUSD sell 7"]);
}

#[test]
fn a_position_closed_or_turned_by_hand_meanwhile_gets_no_stale_exit() {
    for (left, exits) in [
        (0, &[][..]),
        (5, &["BTCUSD sell 5"][..]),
        (-5, &["BTCUSD buy 5"][..]),
    ] {
        let account = Account::new().holding(COIN, 12);
        account.book().by_hand = Some(left);
        closed(&account);
        assert_eq!(account.writes(), exits);
    }
}

#[test]
fn a_refused_exit_is_tried_three_times_and_then_said() {
    let account = Account::new().holding(COIN, 12);
    account.book().refusals.extend([SHORT_OF_MONEY; 9]);
    assert!(!close_everything(&account).complete());
    assert_eq!(account.writes().len(), 3);
}

#[test]
fn an_account_that_cannot_be_read_is_never_called_closed() {
    for path in [
        "/v2/orders",
        "/v2/positions/margined",
        "/v2/fills",
        "/v2/positions",
    ] {
        let account = Account::new().holding(COIN, 12);
        account.book().unread.insert(path);
        assert!(!close_everything(&account).complete(), "{path}");
        assert!(account.writes().is_empty(), "{path}");
    }
}
