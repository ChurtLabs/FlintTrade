//! Delta Exchange sign-in and account reads against a stand-in server on
//! loopback: what is signed and sent, and what each answer means. Every key
//! and account here is made up; the answers have the shapes of Delta's
//! documentation.

mod support;

use flinttrade_brokers::account::{AccountReads, MarginFor, MarketReads, OrderReads, ReadError};
use flinttrade_brokers::delta::DeltaAccount;
use flinttrade_brokers::signin::{BrokerSignIn, Given, Secret, SignInError, Step};
use flinttrade_brokers::{AccessToken, BrokerSession};
use flinttrade_core::accounts::book::Unread;
use flinttrade_core::brokers::{Broker, BrokerErrorKind, OrderStatus, Validity};
use flinttrade_core::codes::{Exchange, OrderType, Product, Side};
use support::{StandIn, number, run, stand_in};
use time::OffsetDateTime;
use time::macros::{date, datetime};

const NOW: OffsetDateTime = datetime!(2026-12-29 10:00 +5:30);
/// The start of that day in India, in microseconds.
const DAY: &str = "1798482600000000";

impl StandIn {
    fn delta(&self) -> DeltaAccount {
        DeltaAccount::new(&self.base, || NOW).expect("client")
    }
}

fn nobody() -> DeltaAccount {
    DeltaAccount::new("http://127.0.0.1:9", || NOW).expect("client")
}

fn keys(environment: &str) -> Given {
    [
        ("api_key", "appkey"),
        ("api_secret", "appsecret"),
        ("environment", environment),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), Secret::new(value.to_owned())))
    .collect()
}

fn session() -> BrokerSession {
    BrokerSession {
        user_id: "42".to_owned(),
        token: AccessToken::new("india_prod:appkey:appsecret".to_owned()),
        read_only: false,
        expires_at: datetime!(2027-12-29 10:00 +5:30),
    }
}

fn ok(result: &str) -> String {
    format!(r#"{{"success":true,"result":{result}}}"#)
}

fn page(rows: &str, after: &str) -> String {
    format!(r#"{{"success":true,"result":{rows},"meta":{{"after":{after},"before":null}}}}"#)
}

fn signed_in(account: &DeltaAccount, given: &Given) -> Result<BrokerSession, SignInError> {
    match run(account.begin("token", given, "", "", NOW))? {
        Step::Done(session) => Ok(session),
        Step::Open { .. } => panic!("no page"),
    }
}

const WALLETS: &str = r#"[
    {"id":1,"asset_id":2,"asset_symbol":"BTC","user_id":42,"balance":"0.25","available_balance":"0.25","blocked_margin":"0"},
    {"id":2,"asset_id":3,"asset_symbol":"USD","user_id":42,"balance":"1200.5","available_balance":"1000.25","blocked_margin":"200.25"},
    {"id":3,"asset_id":5,"asset_symbol":"ETH","user_id":42,"balance":"0","available_balance":"0","blocked_margin":"0"}]"#;

// ---------------------------------------------------------------- sign-in

#[test]
fn keys_sign_in_at_once_by_reading_the_wallet() {
    let server = stand_in(&[(200, &ok(WALLETS))]);
    let account = server.delta();
    assert_eq!(account.broker(), Broker::Delta);
    let session = signed_in(&account, &keys("india_prod")).expect("session");
    assert_eq!(session.user_id, "42");
    assert_eq!(session.token.expose_secret(), "india_prod:appkey:appsecret");
    assert_eq!(session.expires_at, datetime!(2027-12-29 10:00 +5:30));
    let sent = server.sent()[0].to_ascii_lowercase();
    assert!(sent.starts_with("get /v2/wallet/balances "), "{sent}");
    assert!(sent.contains("api-key: appkey\r\n"), "{sent}");
    assert!(sent.contains("timestamp: 1798518600\r\n"), "{sent}");
    assert!(sent.contains("user-agent: flinttrade\r\n"), "{sent}");
    // HMAC-SHA256 of "GET1798518600/v2/wallet/balances" under "appsecret".
    assert!(
        sent.contains(
            "signature: 4e2ddf29b0946ee259348af143f8c392b8fa1fdedd9139e980fd1eb2dc8c182b\r\n"
        ),
        "{sent}"
    );
    assert!(!sent.contains("appsecret"));
}

#[test]
fn a_key_is_for_one_place_which_is_never_guessed() {
    for place in ["", "demo", "india"] {
        let given = keys(place);
        let failed = signed_in(&nobody(), &given).expect_err("no place");
        assert_eq!(failed, SignInError::Missing("environment"));
    }
    let failed = run(nobody().begin("browser", &keys("india_prod"), "", "", NOW));
    assert_eq!(failed.err(), Some(SignInError::UnknownWay));
    let mut given = keys("india_prod");
    given.insert("api_key".to_owned(), Secret::new("a:b".to_owned()));
    let failed = signed_in(&nobody(), &given).expect_err("no such key");
    assert_eq!(failed, SignInError::Missing("api_key"));
}

#[test]
fn a_sign_in_changes_nothing_at_delta_so_it_never_ends_unknown() {
    let refused = |status: u16, body: &str| {
        signed_in(&stand_in(&[(status, body)]).delta(), &keys("india_prod")).expect_err("none")
    };
    let code = |code: &str| SignInError::Refused {
        broker_code: code.to_owned(),
    };
    assert_eq!(
        refused(
            401,
            r#"{"success":false,"error":{"code":"ip_not_whitelisted_for_api_key"}}"#
        ),
        code("ip_not_whitelisted_for_api_key")
    );
    assert_eq!(
        refused(401, r#"{"error":"SignatureExpired","message":"late"}"#),
        code("SignatureExpired")
    );
    assert_eq!(refused(502, "<html>"), code("502"));
    assert_eq!(refused(200, &ok("[]")), code("no_wallet"));
    let two = r#"[{"asset_symbol":"USD","user_id":1},{"asset_symbol":"BTC","user_id":2}]"#;
    assert_eq!(refused(200, &ok(two)), code("no_wallet"));
    let failed = signed_in(&nobody(), &keys("india_prod")).expect_err("none");
    assert_eq!(failed, code("no_answer"));
}

#[test]
fn nothing_secret_is_ever_printed() {
    let account = nobody();
    let printed = format!("{account:?} {:?} {:?}", session(), keys("india_prod"));
    assert!(!printed.contains("appsecret"), "a secret was printed");
}

// ------------------------------------------------------------------ reads

#[test]
fn funds_are_the_dollar_wallet_and_say_so() {
    let server = stand_in(&[(200, &ok(WALLETS))]);
    let funds = run(server.delta().funds(&session())).expect("funds");
    assert_eq!(funds.available, number("1000.25"));
    assert_eq!(funds.used, Some(number("200.25")));
    assert_eq!(funds.currency.as_deref(), Some("USD"));
    assert_eq!((funds.cash, funds.pledged), (None, None));

    let server = stand_in(&[(200, &ok(r#"[{"asset_symbol":"USD","user_id":42}]"#))]);
    let funds = run(server.delta().funds(&session()));
    assert_eq!(funds.err(), Some(ReadError::Unreadable), "never zero");
}

#[test]
fn coins_held_are_holdings() {
    let server = stand_in(&[(200, &ok(WALLETS))]);
    let book = run(server.delta().holdings(&session())).expect("holdings");
    let [coin] = book.rows.as_slice() else {
        panic!("one coin")
    };
    assert_eq!(
        (coin.symbol.as_str(), coin.exchange),
        ("BTC", Exchange::Crypto)
    );
    assert_eq!(coin.quantity, number("0.25"));
    assert_eq!(coin.average_price, None);
}

const BTC: &str = r#"{"symbol":"BTCUSD","contract_value":"0.001","contract_unit_currency":"BTC",
    "notional_type":"vanilla","quoting_asset":{"symbol":"USD"},"settling_asset":{"symbol":"USD"}}"#;

#[test]
fn positions_are_contracts_with_what_one_is_worth() {
    let rows = format!(
        r#"[{{"user_id":42,"size":-20,"entry_price":"94948.1","mark_price":"94942.9",
            "product_id":27,"product_symbol":"BTCUSD","realized_pnl":"-1.5",
            "unrealized_pnl":"0.104","product":{BTC}}},
           {{"size":3,"entry_price":"3000","product_id":28,"product_symbol":"ETHUSD"}},
           {{"size":1,"entry_price":"9","product_id":9,"product_symbol":"XRPUSD"}}]"#
    );
    let inverse = BTC.replace("vanilla", "inverse");
    let server = stand_in(&[
        (200, &ok(&rows)),
        (200, &ok(&BTC.replace("0.001", "0.01"))),
        (200, &ok(&inverse)),
    ]);
    let book = run(server.delta().positions(&session())).expect("positions");
    let [short, long] = book.rows.as_slice() else {
        panic!("two rows")
    };
    assert_eq!(
        (short.symbol.as_str(), short.instrument.as_str()),
        ("BTCUSD", "BTCUSD")
    );
    assert_eq!(
        (short.exchange, short.product),
        (Exchange::Crypto, Product::Nrml)
    );
    assert_eq!(short.quantity, number("-20"));
    assert_eq!(short.multiplier, Some(number("0.001")));
    assert_eq!(short.currency.as_deref(), Some("USD"));
    assert_eq!(short.average_price, Some(number("94948.1")));
    assert_eq!(short.last_price, Some(number("94942.9")));
    assert_eq!(short.realised, Some(number("-1.5")));
    assert_eq!(short.unrealised, Some(number("0.104")));
    // Delta's page shows a position without its contract: it is looked up.
    assert_eq!(long.multiplier, Some(number("0.01")));
    assert_eq!(
        book.unread,
        [Unread {
            row: Some(2),
            field: "notional_type"
        }],
        "an inverse contract's profit is not price times size"
    );
    let sent = server.sent();
    assert!(
        sent[0].starts_with("GET /v2/positions/margined "),
        "{}",
        sent[0]
    );
    assert!(
        sent[1].starts_with("GET /v2/products/ETHUSD "),
        "{}",
        sent[1]
    );
}

#[test]
fn a_position_whose_contract_cannot_be_read_is_told_not_guessed() {
    let rows = ok(r#"[{"size":3,"entry_price":"3000","product_symbol":"ETHUSD"}]"#);
    let server = stand_in(&[(200, &rows), (502, "{}")]);
    let book = run(server.delta().positions(&session())).expect("positions");
    assert!(book.rows.is_empty());
    assert_eq!(
        book.unread,
        [Unread {
            row: Some(0),
            field: "product"
        }]
    );
}

fn order(id: u32, state: &str, unfilled: u32, more: &str) -> String {
    format!(
        r#"{{"id":{id},"user_id":42,"size":10,"unfilled_size":{unfilled},"side":"buy",
            "order_type":"limit_order","limit_price":"59000.5","average_fill_price":null,
            "state":"{state}","time_in_force":"gtc","product_id":27,"product_symbol":"BTCUSD",
            "created_at":"1798518600000000","client_order_id":"mine"{more}}}"#
    )
}

#[test]
fn orders_are_the_working_ones_and_the_days_finished_ones() {
    let stop = r#","stop_order_type":"stop_loss_order","stop_price":"58000""#;
    let open = page(
        &format!(
            "[{},{},{}]",
            order(1, "open", 6, ""),
            order(2, "pending", 10, stop),
            order(3, "open", 10, "")
        ),
        "null",
    );
    let first = page(&format!("[{}]", order(3, "closed", 0, "")), r#""next one""#);
    let cancelled = r#","cancellation_reason":"cancelled_by_user","time_in_force":"ioc""#;
    let cancelled = order(4, "cancelled", 10, cancelled).replace(r#""time_in_force":"gtc","#, "");
    let second = page(&format!("[{cancelled}]"), "null");
    let server = stand_in(&[(200, &open), (200, &first), (200, &second)]);
    let book = run(server.delta().orders(&session())).expect("orders");
    assert!(book.is_whole());
    let rows: Vec<_> = book
        .rows
        .iter()
        .map(|row| (row.order_id.as_str(), row.status, row.filled))
        .collect();
    assert_eq!(
        rows,
        [
            ("1", Some(OrderStatus::PartiallyFilled), number("4")),
            ("2", Some(OrderStatus::TriggerPending), number("0")),
            // Filled between the two questions: once, as it ended.
            ("3", Some(OrderStatus::Complete), number("10")),
            ("4", Some(OrderStatus::Cancelled), number("0")),
        ]
    );
    let (stop, gone) = (&book.rows[1], &book.rows[3]);
    assert_eq!(
        (stop.side, stop.order_type),
        (Side::Buy, OrderType::StopLimit)
    );
    assert_eq!(stop.trigger_price, Some(number("58000")));
    assert_eq!(stop.price, Some(number("59000.5")));
    assert_eq!(stop.validity, None, "good till cancelled has no name here");
    assert_eq!(gone.validity, Some(Validity::Ioc));
    assert_eq!(gone.message.as_deref(), Some("cancelled_by_user"));
    assert_eq!(gone.tag.as_deref(), Some("mine"));
    assert_eq!(gone.placed_at.as_deref(), Some("2026-12-29T04:30:00Z"));
    let sent = server.sent();
    assert!(
        sent[0].starts_with("GET /v2/orders?states=open%2Cpending&page_size=50 "),
        "{}",
        sent[0]
    );
    let asked = format!("GET /v2/orders/history?start_time={DAY}&page_size=50");
    assert!(sent[1].starts_with(&format!("{asked} ")), "{}", sent[1]);
    assert!(
        sent[2].starts_with(&format!("{asked}&after=next%20one ")),
        "{}",
        sent[2]
    );
    // The query is signed as it is sent: HMAC-SHA256 of
    // "GET1798518600/v2/orders?states=open%2Cpending&page_size=50".
    assert!(
        sent[0].contains(
            "signature: f84b240bbd30671d2f5f39ba3bf27c06b9b98539ee39d7b9ebc8358e0dd6faab\r\n"
        ),
        "{}",
        sent[0]
    );
}

#[test]
fn an_order_of_a_kind_flinttrade_lacks_is_told_and_an_odd_state_kept() {
    let target = order(
        5,
        "pending",
        10,
        r#","stop_order_type":"take_profit_order""#,
    );
    let odd = order(6, "half_open", 10, "");
    let open = page(&format!("[{target},{odd}]"), "null");
    let server = stand_in(&[(200, &open), (200, &page("[]", "null"))]);
    let book = run(server.delta().orders(&session())).expect("orders");
    assert_eq!(
        book.unread,
        [Unread {
            row: Some(0),
            field: "stop_order_type"
        }]
    );
    assert_eq!(book.rows[0].status, None);
    assert_eq!(book.rows[0].broker_status, "half_open");
}

#[test]
fn a_list_that_never_ends_or_does_not_say_is_refused() {
    let same = page("[]", r#""again""#);
    let server = stand_in(&[(200, &same), (200, &same)]);
    assert_eq!(
        run(server.delta().trades(&session())).err(),
        Some(ReadError::Unreadable)
    );
    let server = stand_in(&[(200, &ok("[]"))]);
    assert_eq!(
        run(server.delta().trades(&session())).err(),
        Some(ReadError::Unreadable)
    );
}

#[test]
fn trades_keep_their_exact_price() {
    let fills = page(
        r#"[{"id":"e7ff05c2","order_id":"152999629","side":"sell","size":3,"price":"59000.05",
            "product_symbol":"BTCUSD","fill_type":"normal","created_at":"2026-12-29T04:31:00.5Z"},
           {"id":8,"order_id":9,"side":"buy","size":1,"price":"90000","product_symbol":"BTC_INR",
            "created_at":"1798518600000000"}]"#,
        "null",
    );
    let server = stand_in(&[(200, &fills)]);
    let book = run(server.delta().trades(&session())).expect("trades");
    let [contract, coin] = book.rows.as_slice() else {
        panic!("two fills")
    };
    assert_eq!(
        (contract.trade_id.as_str(), contract.order_id.as_str()),
        ("e7ff05c2", "152999629")
    );
    assert_eq!(
        (contract.side, contract.product),
        (Side::Sell, Product::Nrml)
    );
    assert_eq!(
        (contract.price, contract.quantity),
        (number("59000.05"), number("3"))
    );
    assert_eq!(
        contract.traded_at.as_deref(),
        Some("2026-12-29T04:31:00.5Z")
    );
    assert_eq!((coin.trade_id.as_str(), coin.product), ("8", Product::Cnc));
    let sent = &server.sent()[0];
    let asked = format!("GET /v2/fills?start_time={DAY}&page_size=50 ");
    assert!(sent.starts_with(&asked), "{sent}");
}

#[test]
fn each_failure_says_what_to_do_about_it() {
    let read = |status: u16, body: &str| {
        run(stand_in(&[(status, body)]).delta().funds(&session())).expect_err("refused")
    };
    let error = |code: &str| format!(r#"{{"success":false,"error":{{"code":"{code}"}}}}"#);
    assert_eq!(
        read(401, &error("invalid_api_key")),
        ReadError::SignInNeeded
    );
    assert_eq!(
        read(401, &error("Signature Mismatch")),
        ReadError::SignInNeeded
    );
    // The keys are good: another address, permission or clock is needed.
    for body in [
        error("ip_not_whitelisted_for_api_key"),
        r#"{"error":"UnauthorizedApiAccess","message":"m"}"#.to_owned(),
        r#"{"error":"Forbidden","message":"Request blocked by CDN"}"#.to_owned(),
    ] {
        let refused = ReadError::Broker(BrokerErrorKind::AuthFailed);
        assert_eq!(read(401, &body), refused, "{body}");
    }
    let late = r#"{"error":"SignatureExpired","message":"your signature has expired"}"#;
    assert_eq!(read(401, late), ReadError::Broker(BrokerErrorKind::Timeout));
    assert_eq!(read(429, "slow down"), ReadError::TooFast);
    assert_eq!(
        read(500, "<html>"),
        ReadError::Broker(BrokerErrorKind::BrokerInternal)
    );
    assert_eq!(read(200, "<html>"), ReadError::Unreadable);
    assert_eq!(read(200, r#"{"result":[]}"#), ReadError::Unreadable);
    assert_eq!(
        run(nobody().funds(&session())).err(),
        Some(ReadError::NoAnswer)
    );
    let mut other = session();
    other.token = AccessToken::new("a-token-of-another-kind".to_owned());
    assert_eq!(
        run(nobody().funds(&other)).err(),
        Some(ReadError::SignInNeeded)
    );
}

// ----------------------------------------------- what an order's checks read

#[test]
fn a_price_is_the_last_trade_and_a_closed_contract_has_none() {
    let server = stand_in(&[
        (
            200,
            &ok(r#"{"symbol":"BTCUSD","close":94950.5,"open":94000,"mark_price":"94942.9"}"#),
        ),
        (404, r#"{"success":false,"error":{"code":"not_found"}}"#),
    ]);
    let keys = ["BTCUSD", "GONE"].map(ToOwned::to_owned);
    let prices = run(server.delta().prices(&session(), &keys)).expect("prices");
    assert_eq!(prices.len(), 1);
    assert_eq!(prices["BTCUSD"].last, number("94950.5"));
    // Delta trades round the clock: its `open` is no day's close.
    assert_eq!(prices["BTCUSD"].previous_close, None);
    assert!(server.sent()[0].starts_with("GET /v2/tickers/BTCUSD "));
}

#[test]
fn what_delta_does_not_give_is_said_not_guessed() {
    let account = nobody();
    let option = ["C-BTC-90000-310127".to_owned()];
    let greeks = run(account.greeks(&session(), &option));
    assert_eq!(greeks, Err(ReadError::Unsupported));
    assert!(
        run(account.greeks(&session(), &[]))
            .expect("none")
            .is_empty()
    );
    let index = run(account.index_contracts(&session(), "NIFTY", date!(2026 - 12 - 29)));
    assert_eq!(index.err(), Some(ReadError::Unsupported));
    let order = MarginFor {
        instrument: "BTCUSD".to_owned(),
        side: Side::Buy,
        product: Product::Nrml,
        units: 1,
        price: None,
    };
    assert_eq!(
        run(account.margin(&session(), &order)),
        Err(ReadError::Unsupported)
    );
}
