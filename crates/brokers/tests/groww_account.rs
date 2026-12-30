//! Groww sign-in and account reads against a stand-in server on loopback:
//! what is sent, and what each answer means. Every key, token and account
//! here is made up; the answers have the shapes of Groww's documentation and
//! of its own Python SDK.

mod support;

use flinttrade_brokers::account::{
    AccountReads, BasketMargin, MarginFor, MarketReads, OrderReads, ReadError,
};
use flinttrade_brokers::groww::GrowwAccount;
use flinttrade_brokers::signin::{BrokerSignIn, Given, Secret, SignInError, Step};
use flinttrade_brokers::{AccessToken, BrokerSession};
use flinttrade_core::accounts::book::Unread;
use flinttrade_core::brokers::{Broker, BrokerErrorKind, OrderStatus, Validity};
use flinttrade_core::codes::{Exchange, OrderType, Product, Side};
use serde_json::{Value, json};
use support::{StandIn, number, run, stand_in};
use time::OffsetDateTime;
use time::macros::{date, datetime};

const NOW: OffsetDateTime = datetime!(2026-12-29 10:00 +5:30);
const USER: &str = r#"{"status":"SUCCESS","payload":{"vendor_user_id":"d868","ucc":"924189",
    "nse_enabled":true,"bse_enabled":true,"ddpi_enabled":false,"active_segments":["CASH","FNO"]}}"#;
const MINTED: &str = r#"{"token":"day-token","tokenRefId":"r","sessionName":"s",
    "expiry":"2026-12-30T06:00:00","isActive":true}"#;

impl StandIn {
    fn groww(&self) -> GrowwAccount {
        GrowwAccount::new(&self.base).expect("client")
    }
}

fn nobody() -> GrowwAccount {
    GrowwAccount::new("http://127.0.0.1:9").expect("client")
}

fn given(fields: &[(&str, &str)]) -> Given {
    fields
        .iter()
        .map(|(name, value)| ((*name).to_owned(), Secret::new((*value).to_owned())))
        .collect()
}

fn session() -> BrokerSession {
    BrokerSession {
        user_id: "924189".to_owned(),
        token: AccessToken::new("day-token".to_owned()),
        read_only: false,
        expires_at: datetime!(2026-12-30 06:00 +5:30),
    }
}

fn sign_in(
    account: &GrowwAccount,
    way: &str,
    fields: &[(&str, &str)],
    now: OffsetDateTime,
) -> Result<BrokerSession, SignInError> {
    match run(account.begin(way, &given(fields), "", "", now))? {
        Step::Done(session) => Ok(session),
        Step::Open { .. } => panic!("Groww has no page"),
    }
}

/// `sha256` of `app-secret1798518600`, from `sha256sum`.
const CHECKSUM: &str = "d5d5cc53d89a2cbfc014696adb3972cac3c40464fc5cb89d97135b0ecb5f1952";
const KEYS: &[(&str, &str)] = &[("api_key", "app-key"), ("api_secret", "app-secret")];

fn refused(code: &str) -> SignInError {
    SignInError::Refused {
        broker_code: code.to_owned(),
    }
}

/// A success with `payload`.
fn good(payload: &Value) -> String {
    json!({"status": "SUCCESS", "payload": payload}).to_string()
}

fn failure(code: &str, message: &str) -> String {
    json!({"status": "FAILURE", "error": {"code": code, "message": message, "metadata": null}})
        .to_string()
}

/// The body of a request the stand-in was sent.
fn body(sent: &str) -> Value {
    let (_, body) = sent.split_once("\r\n\r\n").expect("a body");
    serde_json::from_str(body).expect("JSON")
}

// ---------------------------------------------------------------- sign-in

#[test]
fn an_approved_key_gets_the_days_token_and_never_sends_its_secret() {
    let server = stand_in(&[(200, MINTED), (200, USER)]);
    let account = server.groww();
    assert_eq!(account.broker(), Broker::Groww);
    let session = sign_in(&account, "approval", KEYS, NOW).expect("session");
    assert_eq!(session.user_id, "924189");
    assert_eq!(session.token.expose_secret(), "day-token");
    assert_eq!(session.expires_at, datetime!(2026-12-30 06:00 +5:30));
    assert!(!session.read_only);

    let sent = server.sent();
    assert!(
        sent[0].starts_with("POST /v1/token/api/access "),
        "{sent:?}"
    );
    let head = sent[0].to_ascii_lowercase();
    assert!(head.contains("authorization: bearer app-key\r\n"), "{head}");
    assert!(head.contains("x-api-version: 1.0\r\n"), "{head}");
    assert!(!sent[0].contains("app-secret"), "{head}");
    // sha256 of the secret and the time, as `sha256sum` gives it.
    assert_eq!(
        body(&sent[0]),
        json!({
            "key_type": "approval",
            "checksum": CHECKSUM,
            "timestamp": "1798518600",
        })
    );
    assert!(sent[1].starts_with("GET /v1/user/detail "), "{sent:?}");
    let head = sent[1].to_ascii_lowercase();
    assert!(
        head.contains("authorization: bearer day-token\r\n"),
        "{head}"
    );
    assert!(head.contains("x-api-version: 1.0\r\n"), "{head}");
}

#[test]
fn a_one_time_code_signs_in_too() {
    let server = stand_in(&[(200, MINTED), (200, USER)]);
    let fields = [("api_key", "app-key"), ("totp", "123456")];
    let session = sign_in(&server.groww(), "totp", &fields, NOW).expect("session");
    assert_eq!(session.token.expose_secret(), "day-token");
    assert_eq!(
        body(&server.sent()[0]),
        json!({"key_type": "totp", "totp": "123456"})
    );
    let account = nobody();
    let once: Vec<_> = account
        .ways()
        .iter()
        .flat_map(|way| way.fields)
        .filter(|field| field.once)
        .map(|field| field.name)
        .collect();
    assert_eq!(once, ["totp"], "a code is good once, so it is not kept");
}

#[test]
fn a_pasted_token_is_whose_groww_says_and_ends_at_six() {
    let paste = |status: u16, body: &str, now| {
        let server = stand_in(&[(status, body)]);
        sign_in(
            &server.groww(),
            "token",
            &[("access_token", "day-token")],
            now,
        )
    };
    let session = paste(200, USER, NOW).expect("session");
    assert_eq!(session.user_id, "924189");
    assert_eq!(session.expires_at, datetime!(2026-12-30 06:00 +5:30));
    let early = datetime!(2026-12-29 05:59 +5:30);
    let session = paste(200, USER, early).expect("session");
    assert_eq!(session.expires_at, datetime!(2026-12-29 06:00 +5:30));

    assert_eq!(paste(401, "{}", NOW).err(), Some(SignInError::BadToken));
    let nameless = good(&json!({"vendor_user_id": "d868"}));
    assert_eq!(
        paste(200, &nameless, NOW).err(),
        Some(refused("unreadable"))
    );
    assert_eq!(
        paste(200, &failure("GA000", "Internal error"), NOW).err(),
        Some(refused("GA000"))
    );
    let lost = sign_in(&nobody(), "token", &[("access_token", "t")], NOW);
    assert_eq!(lost.err(), Some(refused("no_answer")));
}

#[test]
fn a_lost_sign_in_is_unknown_and_a_refused_one_is_refused() {
    let mint = |answers: &[(u16, &str)]| {
        sign_in(&stand_in(answers).groww(), "approval", KEYS, NOW).expect_err("none")
    };
    assert_eq!(mint(&[(400, &failure("GA001", "x"))]), refused("GA001"));
    assert_eq!(mint(&[(200, &failure("GA005", "x"))]), refused("GA005"));
    assert_eq!(mint(&[(401, "{}")]), refused("401"));
    for unclear in [(500, "{}"), (408, "{}"), (200, "<html>"), (200, "{}")] {
        assert_eq!(mint(&[unclear]), SignInError::Unknown, "{unclear:?}");
    }
    // Groww made a token, and did not say whose it is.
    assert_eq!(mint(&[(200, MINTED), (500, "{}")]), SignInError::Unknown);
    let lost = sign_in(&nobody(), "approval", KEYS, NOW);
    assert_eq!(lost.err(), Some(SignInError::Unknown));
}

#[test]
fn nothing_is_asked_without_every_field() {
    let begin = |way: &str, fields: &[(&str, &str)]| {
        sign_in(&nobody(), way, fields, NOW).expect_err("none")
    };
    assert_eq!(
        begin("approval", &[("api_key", "k")]),
        SignInError::Missing("api_secret")
    );
    assert_eq!(
        begin("totp", &[("api_key", "k"), ("totp", " ")]),
        SignInError::Missing("totp")
    );
    assert_eq!(begin("token", &[]), SignInError::Missing("access_token"));
    assert_eq!(begin("browser", KEYS), SignInError::UnknownWay);
    let back = run(nobody().finish("approval", &given(KEYS), "", &[], NOW));
    assert_eq!(back.err(), Some(SignInError::UnknownWay));
}

#[test]
fn nothing_secret_is_ever_printed() {
    let printed = format!("{:?} {:?} {:?}", nobody(), session(), given(KEYS));
    assert!(!printed.contains("app-secret"), "a secret was printed");
    assert!(!printed.contains("day-token"), "a secret was printed");
}

// ------------------------------------------------------------------ reads

#[test]
fn funds_are_the_cash_and_the_collateral_not_in_use() {
    let answer = good(&json!({
        "clear_cash": 5000.25, "net_margin_used": 3500, "brokerage_and_charges": 200,
        "collateral_used": 3000, "collateral_available": 7000, "adhoc_margin": 1500,
        "fno_margin_details": {"net_fno_margin_used": 15000},
        "equity_margin_details": {"cnc_balance_available": 9000},
    }));
    let server = stand_in(&[
        (200, &answer),
        (
            200,
            &good(&json!({"clear_cash": 1, "collateral_available": 0})),
        ),
    ]);
    let account = server.groww();
    let funds = run(account.funds(&session())).expect("funds");
    assert_eq!(funds.available, number("8500.25"));
    assert_eq!(funds.cash, Some(number("5000.25")));
    assert_eq!(funds.pledged, Some(number("7000")));
    assert_eq!(funds.used, Some(number("3500")));
    assert_eq!(funds.opening, funds.cash, "what is used is still in it");
    assert_eq!(funds.currency, None);
    assert!(server.sent()[0].starts_with("GET /v1/margins/detail/user "));
    let half = run(account.funds(&session()));
    assert_eq!(half.err(), Some(ReadError::Unreadable), "never zero");
}

#[test]
fn holdings_keep_what_is_pledged_locked_and_on_its_way() {
    let reliance = json!({
        "isin": "INE002A01018", "trading_symbol": "RELIANCE", "quantity": 10,
        "average_price": 1200.5, "pledge_quantity": 2, "demat_locked_quantity": 1,
        "groww_locked_quantity": 1.5, "repledge_quantity": 0.5, "t1_quantity": 3,
        "demat_free_quantity": 5, "corporate_action_additional_quantity": 0,
        "active_demat_transfer_quantity": 0,
    });
    let answer = good(&json!({"holdings": [reliance, {"trading_symbol": "TCS"}]}));
    let server = stand_in(&[(200, &answer)]);
    let book = run(server.groww().holdings(&session())).expect("holdings");
    let [held] = book.rows.as_slice() else {
        panic!("one row")
    };
    assert_eq!(
        (held.symbol.as_str(), held.exchange),
        ("RELIANCE", Exchange::Nse)
    );
    assert_eq!(held.instrument, "NSE_CASH|RELIANCE");
    assert_eq!(held.isin.as_deref(), Some("INE002A01018"));
    assert_eq!(held.quantity, number("10"));
    assert_eq!(held.awaiting_delivery, number("3"));
    assert_eq!(held.pledged, number("2"));
    assert_eq!(held.used, number("2.5"));
    assert_eq!(held.average_price, Some(number("1200.5")));
    assert_eq!((held.last_price, held.pnl), (None, None));
    assert_eq!(
        book.unread,
        [Unread {
            row: Some(1),
            field: "quantity"
        }]
    );
    assert!(server.sent()[0].starts_with("GET /v1/holdings/user "));
}

fn position(more: &Value) -> Value {
    let mut row = json!({
        "trading_symbol": "NIFTY26DEC26000CE", "segment": "FNO", "exchange": "NSE",
        "symbol_isin": "", "product": "NRML", "quantity": -65,
        "credit_quantity": 65, "credit_price": 100.5, "debit_quantity": 0, "debit_price": 0,
        "carry_forward_credit_quantity": 0, "carry_forward_credit_price": 0,
        "carry_forward_debit_quantity": 130, "carry_forward_debit_price": 120.25,
        "net_carry_forward_quantity": -130, "net_price": 120.25,
        "net_carry_forward_price": 120.25, "realised_pnl": -12.5,
    });
    for (name, value) in more.as_object().expect("fields") {
        row[name] = value.clone();
    }
    row
}

fn positions(rows: &[Value]) -> String {
    good(&json!({ "positions": rows }))
}

#[test]
fn positions_of_both_segments_keep_their_sign_and_what_was_carried_in() {
    let mut share = position(&json!({
        "trading_symbol": "TCS", "exchange": "BSE", "product": "MIS", "quantity": 5,
        "credit_quantity": 5, "net_carry_forward_quantity": 0,
    }));
    // Groww's own example leaves the segment out.
    share.as_object_mut().expect("row").remove("segment");
    let server = stand_in(&[
        (200, &positions(&[share])),
        (200, &positions(&[position(&json!({}))])),
    ]);
    let book = run(server.groww().positions(&session())).expect("positions");
    assert!(book.is_whole(), "{:?}", book.unread);
    let [tcs, short] = book.rows.as_slice() else {
        panic!("two rows")
    };
    assert_eq!((tcs.exchange, tcs.product), (Exchange::Bse, Product::Mis));
    assert_eq!(tcs.instrument, "BSE_CASH|TCS");
    assert_eq!(
        (short.exchange, short.product),
        (Exchange::Nfo, Product::Nrml)
    );
    assert_eq!(short.instrument, "NSE_FNO|NIFTY26DEC26000CE");
    assert_eq!(short.quantity, number("-65"));
    assert_eq!(short.overnight, Some(number("-130")));
    assert_eq!(short.average_price, Some(number("120.25")));
    assert_eq!(short.realised, Some(number("-12.5")));
    assert_eq!(
        (short.unrealised, short.pnl),
        (None, None),
        "Groww gives neither"
    );
    let sent = server.sent();
    assert!(
        sent[0].starts_with("GET /v1/positions/user?segment=CASH "),
        "{sent:?}"
    );
    assert!(
        sent[1].starts_with("GET /v1/positions/user?segment=FNO "),
        "{sent:?}"
    );
}

#[test]
fn a_position_that_may_be_the_other_way_round_is_told_not_guessed() {
    // Sold 65 more than were bought, yet the net comes without its sign.
    let unsigned = position(&json!({"quantity": 65}));
    let other = position(&json!({"product": "MTF"}));
    let server = stand_in(&[
        (200, &positions(&[])),
        (200, &positions(&[unsigned, other])),
    ]);
    let book = run(server.groww().positions(&session())).expect("positions");
    assert!(book.rows.is_empty());
    let unread: Vec<_> = book.unread.iter().map(|row| (row.row, row.field)).collect();
    assert_eq!(unread, [(Some(0), "quantity"), (Some(1), "product")]);
}

#[test]
fn an_answer_about_another_segment_or_half_an_account_is_not_the_account() {
    let futures = positions(&[position(&json!({}))]);
    let server = stand_in(&[(200, &futures)]);
    let mixed = run(server.groww().positions(&session()));
    assert_eq!(
        mixed.err(),
        Some(ReadError::Unreadable),
        "it would count twice"
    );
    let server = stand_in(&[(200, &positions(&[])), (500, "{}")]);
    assert!(run(server.groww().positions(&session())).is_err());
}

fn order(id: &str, status: &str) -> Value {
    json!({
        "groww_order_id": id, "trading_symbol": "SBIN", "order_status": status,
        "remark": "RMS:margin", "quantity": 10, "price": 801.5, "trigger_price": 800.05,
        "filled_quantity": 4, "remaining_quantity": 6, "average_fill_price": 799.9,
        "deliverable_quantity": 0, "amo_status": "NA", "validity": "DAY", "exchange": "NSE",
        "order_type": "SL", "transaction_type": "BUY", "segment": "CASH", "product": "MIS",
        "created_at": "2026-12-29T09:20:33", "exchange_time": "2026-12-29T09:20:34",
        "trade_date": "2026-12-29T00:00:00", "order_reference_id": "mine-0001",
    })
}

fn orders(rows: &[Value]) -> String {
    good(&json!({ "order_list": rows }))
}

#[test]
fn orders_say_what_is_filled_and_what_still_works() {
    let mut odd = order("4", "OPEN");
    odd["order_type"] = json!("ICEBERG");
    let rows = [
        order("1", "OPEN"),
        order("2", "CANCELLED"),
        order("3", "SOMETHING_NEW"),
        odd,
    ];
    let server = stand_in(&[(200, &orders(&rows)), (200, &orders(&[]))]);
    let book = run(server.groww().orders(&session())).expect("orders");
    let [part, gone, new] = book.rows.as_slice() else {
        panic!("three rows")
    };
    assert_eq!(part.order_id, "1");
    assert_eq!(part.instrument, "NSE_CASH|SBIN");
    assert_eq!(
        (part.side, part.product, part.order_type, part.validity),
        (
            Side::Buy,
            Product::Mis,
            OrderType::StopLimit,
            Some(Validity::Day)
        )
    );
    assert_eq!(part.status, Some(OrderStatus::PartiallyFilled));
    assert_eq!(
        (part.quantity, part.filled, part.pending),
        (number("10"), number("4"), number("6"))
    );
    assert_eq!(part.price, Some(number("801.5")));
    assert_eq!(part.trigger_price, Some(number("800.05")));
    assert_eq!(part.average_price, Some(number("799.9")));
    assert_eq!(part.message.as_deref(), Some("RMS:margin"));
    assert_eq!(part.tag.as_deref(), Some("mine-0001"));
    assert_eq!(part.placed_at.as_deref(), Some("2026-12-29T09:20:33"));
    assert_eq!(gone.pending, number("0"), "nothing of it still works");
    assert_eq!((new.status, new.pending), (None, number("6")));
    assert_eq!(
        book.unread,
        [Unread {
            row: Some(3),
            field: "order_type"
        }]
    );
    let sent = server.sent();
    let page = "GET /v1/order/list?segment=CASH&page=0&page_size=100 ";
    assert!(sent[0].starts_with(page), "{sent:?}");
    let page = "GET /v1/order/list?segment=FNO&page=0&page_size=100 ";
    assert!(sent[1].starts_with(page), "{sent:?}");
}

#[test]
fn every_page_is_read_and_an_order_on_two_of_them_counts_once() {
    let first: Vec<_> = (0..100).map(|id| order(&id.to_string(), "OPEN")).collect();
    // An order placed while the pages were read pushed the last one on.
    let second = [order("99", "OPEN"), order("100", "OPEN")];
    let server = stand_in(&[
        (200, &orders(&first)),
        (200, &orders(&second)),
        (200, &orders(&[])),
    ]);
    let book = run(server.groww().orders(&session())).expect("orders");
    assert_eq!(book.rows.len(), 101);
    assert!(server.sent()[1].contains("page=1&"));

    // A page that never changes is not a list with an end.
    let server = stand_in(&[(200, &orders(&first)), (200, &orders(&first))]);
    let endless = run(server.groww().orders(&session()));
    assert_eq!(endless.err(), Some(ReadError::Unreadable));
}

fn fill(order: &str, id: &str, units: i64) -> Value {
    json!({
        "price": 801.25, "isin": "INE062A01020", "quantity": units, "groww_order_id": order,
        "groww_trade_id": format!("G{id}"), "exchange_trade_id": id, "exchange_order_id": "9",
        "trade_status": "EXECUTED", "trading_symbol": "SBIN", "remark": "", "exchange": "NSE",
        "segment": "CASH", "product": "MIS", "transaction_type": "BUY",
        "created_at": "2026-12-29T09:21:00", "trade_date_time": "2026-12-29T09:20:59",
    })
}

fn fills(rows: &[Value]) -> String {
    good(&json!({ "trade_list": rows }))
}

#[test]
fn trades_are_read_order_by_order() {
    let mut untouched = order("2", "OPEN");
    untouched["filled_quantity"] = json!(0);
    let day = orders(&[order("1", "OPEN"), untouched]);
    let server = stand_in(&[
        (200, &day),
        (200, &orders(&[])),
        (200, &fills(&[fill("1", "71", 1), fill("1", "72", 3)])),
    ]);
    let book = run(server.groww().trades(&session())).expect("trades");
    assert!(book.is_whole(), "{:?}", book.unread);
    let [one, three] = book.rows.as_slice() else {
        panic!("two fills")
    };
    assert_eq!((one.trade_id.as_str(), one.order_id.as_str()), ("71", "1"));
    assert_eq!((one.side, one.product), (Side::Buy, Product::Mis));
    assert_eq!(
        (three.quantity, three.price),
        (number("3"), number("801.25"))
    );
    assert_eq!(one.instrument, "NSE_CASH|SBIN");
    assert_eq!(one.traded_at.as_deref(), Some("2026-12-29T09:20:59"));
    let sent = server.sent();
    assert_eq!(sent.len(), 3, "an order without a fill is not asked about");
    let asked = "GET /v1/order/trades/1?segment=CASH&page=0&page_size=50 ";
    assert!(sent[2].starts_with(asked), "{sent:?}");
}

#[test]
fn fills_that_are_missing_are_told() {
    // Four units filled, one of them listed.
    let day = orders(&[order("1", "OPEN"), json!({"groww_order_id": "2"})]);
    let server = stand_in(&[
        (200, &day),
        (200, &orders(&[])),
        (200, &fills(&[fill("1", "71", 1)])),
    ]);
    let book = run(server.groww().trades(&session())).expect("trades");
    assert_eq!(book.rows.len(), 1);
    let unread: Vec<_> = book.unread.iter().map(|row| (row.row, row.field)).collect();
    assert_eq!(unread, [(None, "orders"), (None, "trades")]);

    let mut undone = fill("1", "72", 4);
    undone["trade_status"] = json!("REVERSED");
    let server = stand_in(&[
        (200, &orders(&[order("1", "OPEN")])),
        (200, &orders(&[])),
        (200, &fills(&[undone])),
    ]);
    let book = run(server.groww().trades(&session())).expect("trades");
    let unread: Vec<_> = book.unread.iter().map(|row| (row.row, row.field)).collect();
    assert_eq!(
        (book.rows.len(), unread),
        (0, vec![(Some(0), "trade_status")])
    );
}

#[test]
fn each_failure_says_what_to_do_about_it() {
    let read = |status: u16, body: &str| {
        run(stand_in(&[(status, body)]).groww().funds(&session())).expect_err("refused")
    };
    let broker = ReadError::Broker;
    assert_eq!(read(401, "{}"), ReadError::SignInNeeded);
    assert_eq!(
        read(200, &failure("GA005", "Access token expired")),
        ReadError::SignInNeeded
    );
    assert_eq!(
        read(403, &failure("GA005", "Not permitted")),
        broker(BrokerErrorKind::AuthFailed)
    );
    assert_eq!(
        read(400, &failure("GA005", "Not permitted")),
        broker(BrokerErrorKind::AuthFailed)
    );
    assert_eq!(read(403, "{}"), broker(BrokerErrorKind::AuthFailed));
    assert_eq!(read(429, "slow"), ReadError::TooFast);
    assert_eq!(
        read(400, &failure("GA001", "Bad request")),
        broker(BrokerErrorKind::DataError)
    );
    assert_eq!(
        read(200, &failure("GA003", "Try later")),
        broker(BrokerErrorKind::BrokerInternal)
    );
    assert_eq!(read(503, "<html>"), broker(BrokerErrorKind::BrokerInternal));
    assert_eq!(read(200, "<html>"), ReadError::Unreadable);
    let unsaid = r#"{"payload":{"clear_cash":1,"collateral_available":0}}"#;
    assert_eq!(
        read(200, unsaid),
        ReadError::Unreadable,
        "not said a success"
    );
    let lost = run(nobody().funds(&session()));
    assert_eq!(lost.err(), Some(ReadError::NoAnswer));
    // A live-data call the key may not make has not ended the session.
    let server = stand_in(&[(403, &failure("GA005", "Access denied"))]);
    let price = run(server
        .groww()
        .prices(&session(), &["NSE_CASH|SBIN".to_owned()]));
    assert_eq!(price.err(), Some(broker(BrokerErrorKind::DataError)));
}

// ----------------------------------------------------- the order's checks

#[test]
fn prices_are_asked_together_by_segment() {
    let keys = [
        "NSE_FNO|NIFTY26DECFUT",
        "NSE_CASH|M&M",
        "BSE_CASH|TCS",
        "NSE_CASH|M&M",
    ]
    .map(ToOwned::to_owned);
    let cash = good(&json!({"NSE_M&M": 3010.5, "BSE_TCS": 0}));
    let server = stand_in(&[
        (200, &cash),
        (200, &good(&json!({"NSE_NIFTY26DECFUT": 26100.05}))),
    ]);
    let prices = run(server.groww().prices(&session(), &keys)).expect("prices");
    let of = |key: &str| prices.get(key).map(|price| price.last);
    assert_eq!(of("NSE_CASH|M&M"), Some(number("3010.5")));
    assert_eq!(of("NSE_FNO|NIFTY26DECFUT"), Some(number("26100.05")));
    assert_eq!(prices.len(), 2, "what has not traded has no price");
    assert_eq!(prices["NSE_CASH|M&M"].previous_close, None);
    let sent = server.sent();
    let asked = "GET /v1/live-data/ltp?segment=CASH&exchange_symbols=BSE_TCS%2CNSE_M%26M ";
    assert!(sent[0].starts_with(asked), "{sent:?}");

    // Fifty to a question.
    let many: Vec<_> = (0..51).map(|n| format!("NSE_CASH|S{n}")).collect();
    let none = good(&json!({}));
    let server = stand_in(&[(200, &none), (200, &none)]);
    assert!(
        run(server.groww().prices(&session(), &many))
            .expect("prices")
            .is_empty()
    );
    assert_eq!(server.sent().len(), 2);
    let odd = run(nobody().prices(&session(), &["MCX_COMM|GOLD".to_owned()]));
    assert_eq!(odd.err(), Some(ReadError::Unsupported));
}

fn asked(instrument: &str, product: Product, price: Option<&str>) -> MarginFor {
    MarginFor {
        instrument: instrument.to_owned(),
        side: Side::Sell,
        product,
        units: 65,
        price: price.map(number),
    }
}

#[test]
fn margin_is_asked_for_the_very_order() {
    let answer = good(&json!({"exposure_required": 1, "span_required": 2,
        "option_buy_premium": 0, "brokerage_and_charges": 3, "total_requirement": 145000.75}));
    let server = stand_in(&[(200, &answer), (200, &answer), (200, &good(&json!({})))]);
    let account = server.groww();
    let key = "NSE_FNO|NIFTY26DEC26000CE";
    let limit = asked(key, Product::Nrml, Some("120.05"));
    assert_eq!(
        run(account.margin(&session(), &limit)),
        Ok(number("145000.75"))
    );
    let market = asked(key, Product::Nrml, None);
    assert!(run(account.margin(&session(), &market)).is_ok());
    assert_eq!(
        run(account.margin(&session(), &limit)),
        Err(ReadError::Unreadable),
        "never zero"
    );
    let sent = server.sent();
    assert!(
        sent[0].starts_with("POST /v1/margins/detail/orders?segment=FNO "),
        "{sent:?}"
    );
    let order = |kind: &str, price: Value| {
        json!([{"trading_symbol": "NIFTY26DEC26000CE", "transaction_type": "SELL",
            "quantity": 65, "price": price, "order_type": kind, "product": "NRML",
            "exchange": "NSE"}])
    };
    assert_eq!(body(&sent[0]), order("LIMIT", json!(120.05)));
    assert_eq!(body(&sent[1]), order("MARKET", json!(0)));
    let funded = asked("NSE_CASH|SBIN", Product::Mtf, None);
    assert_eq!(
        run(nobody().margin(&session(), &funded)),
        Err(ReadError::Unsupported)
    );
}

#[test]
fn what_groww_cannot_say_for_a_key_alone_is_unsupported() {
    let account = nobody();
    let none = run(account.greeks(&session(), &[])).expect("nothing to ask");
    assert!(none.is_empty());
    let one = run(account.greeks(&session(), &["NSE_FNO|X".to_owned()]));
    assert_eq!(one.err(), Some(ReadError::Unsupported));
    let index = run(account.index_contracts(&session(), "NIFTY", date!(2026 - 12 - 29)));
    assert_eq!(index.err(), Some(ReadError::Unsupported));
}

#[test]
fn a_baskets_margin_is_for_futures_and_options_only() {
    let server = stand_in(&[(200, &good(&json!({"total_requirement": 42000.25})))]);
    let account = server.groww();
    let sold = asked("NSE_FNO|NIFTY26DEC26000CE", Product::Nrml, Some("120.05"));
    let bought = MarginFor {
        side: Side::Buy,
        ..asked("NSE_FNO|NIFTY26DEC26500CE", Product::Nrml, None)
    };
    let basket = [sold.clone(), bought];
    assert_eq!(
        run(account.basket_margin(&session(), &basket)),
        Ok(BasketMargin {
            together: number("42000.25"),
            apart: None,
        })
    );
    let sent = &server.sent()[0];
    assert!(
        sent.starts_with("POST /v1/margins/detail/orders?segment=FNO "),
        "{sent}"
    );
    assert_eq!(body(sent).as_array().map(Vec::len), Some(2));
    let share = asked("NSE_CASH|SBIN", Product::Cnc, None);
    for odd in [vec![share.clone(), share.clone()], vec![sold, share]] {
        assert_eq!(
            run(nobody().basket_margin(&session(), &odd)),
            Err(ReadError::Unsupported)
        );
    }
}
