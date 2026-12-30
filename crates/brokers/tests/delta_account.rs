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

const FUTURE: &str = r#"{"id":27,"symbol":"BTCUSD","contract_type":"perpetual_futures",
    "notional_type":"vanilla","contract_value":"0.001","initial_margin":"0.5",
    "initial_margin_scaling_factor":"0.0000025","quoting_asset":{"symbol":"USD"},
    "settling_asset":{"symbol":"USD"}}"#;
const OPTION: &str = r#"{"id":31,"symbol":"C-BTC-90000-310127","contract_type":"call_options",
    "notional_type":"vanilla","contract_value":"0.001","initial_margin":"1",
    "initial_margin_scaling_factor":"0","quoting_asset":{"symbol":"USD"},
    "settling_asset":{"symbol":"USD"}}"#;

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

/// One entry of the wallet's history.
fn moved(id: u64, amount: &str, balance: &str, at: &str) -> String {
    format!(
        r#"{{"id":{id},"amount":"{amount}","balance":"{balance}","transaction_type":"cashflow",
            "asset_id":3,"created_at":"{at}"}}"#
    )
}

#[test]
fn the_days_first_money_is_the_balance_before_midnight() {
    let before = moved(7, "10", "1000", "2026-12-28T15:00:00Z");
    // Entries of the day, in any order: 1000 - 4.5, then to the wallet's 1200.5.
    let (first, last) = (
        moved(8, "-4.5", "995.5", "2026-12-28T20:00:00Z"),
        moved(9, "205", "1200.5", "2026-12-29T01:00:00Z"),
    );
    let opening = |answers: &[(u16, String)]| {
        let mut all = vec![(200, ok(WALLETS))];
        all.extend_from_slice(answers);
        let all: Vec<(u16, &str)> = all.iter().map(|(code, body)| (*code, &**body)).collect();
        let server = stand_in(&all);
        let account = server.delta();
        let funds = run(account.funds(&session())).expect("funds");
        assert_eq!(funds.available, number("1000.25"));
        (funds.opening, server.sent())
    };
    for today in [format!("[{first},{last}]"), format!("[{last},{first}]")] {
        let (told, sent) = opening(&[
            (200, page(&today, "null")),
            (200, page(&format!("[{before}]"), r#""more""#)),
        ]);
        assert_eq!(told, Some(number("1000")));
        assert!(
            sent[1].starts_with(&format!(
                "GET /v2/wallet/transactions?asset_ids=3&start_time={DAY}&page_size="
            )),
            "{}",
            sent[1]
        );
        assert!(sent[2].contains("asset_ids=3&end_time=1798482599999999&page_size=1 "));
    }
    // A fee written without its sign adds up as well.
    let bare = moved(8, "4.5", "995.5", "2026-12-28T20:00:00Z");
    let (told, _) = opening(&[
        (200, page(&format!("[{bare},{last}]"), "null")),
        (200, page(&format!("[{before}]"), "null")),
    ]);
    assert_eq!(told, Some(number("1000")));
    // Nothing moved today.
    let still = moved(7, "10", "1200.5", "2026-12-28T15:00:00Z");
    let (told, _) = opening(&[
        (200, page("[]", "null")),
        (200, page(&format!("[{still}]"), "null")),
    ]);
    assert_eq!(told, Some(number("1200.5")));

    // What does not add up is not given.
    let gap = moved(7, "10", "900", "2026-12-28T15:00:00Z");
    let late = moved(7, "10", "1000", "2026-12-28T20:00:00Z");
    for (today, before) in [
        (format!("[{first},{last}]"), format!("[{gap}]")),
        (format!("[{first},{last}]"), format!("[{late}]")),
        (format!("[{first},{last}]"), "[]".to_owned()),
        (format!("[{first}]"), format!("[{before}]")),
        ("[]".to_owned(), format!("[{before}]")),
        (r#"[{"id":8}]"#.to_owned(), format!("[{before}]")),
    ] {
        let (told, _) = opening(&[(200, page(&today, "null")), (200, page(&before, "null"))]);
        assert_eq!(told, None, "{today} {before}");
    }
    let refused = r#"{"success":false,"error":{"code":"internal"}}"#.to_owned();
    assert_eq!(opening(&[(500, refused)]).0, None);
}

#[test]
fn the_days_first_money_is_worked_out_once_a_day() {
    let still = moved(7, "10", "1200.5", "2026-12-28T15:00:00Z");
    let (none, before) = (page("[]", "null"), page(&format!("[{still}]"), "null"));
    let wallets = ok(WALLETS);
    let server = stand_in(&[
        (200, &wallets),
        (200, &none),
        (200, &before),
        (200, &wallets),
    ]);
    let account = server.delta();
    for _ in 0..2 {
        let funds = run(account.funds(&session())).expect("funds");
        assert_eq!(funds.opening, Some(number("1200.5")));
    }
    assert_eq!(server.sent().len(), 4);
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
    let server = stand_in(&[(200, &fills), (200, &ok(FUTURE))]);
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
    assert_eq!(contract.multiplier, Some(number("0.001")));
    assert_eq!(coin.multiplier, None);
    assert!(server.sent()[1].starts_with("GET /v2/products/BTCUSD "));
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
fn a_price_is_the_last_trade_beside_the_mark_at_midnight() {
    let ticker = ok(r#"{"symbol":"BTCUSD","close":94950.5,"open":94000,"mark_price":"94942.9"}"#);
    let server = stand_in(&[
        (200, &ticker),
        (
            200,
            &ok(r#"[{"time":1798482660,"open":2,"close":3},
                {"time":1798482600,"open":"94100.5","high":5,"low":1,"close":4}]"#),
        ),
        (404, r#"{"success":false,"error":{"code":"not_found"}}"#),
    ]);
    let keys = ["BTCUSD", "GONE"].map(ToOwned::to_owned);
    let prices = run(server.delta().prices(&session(), &keys)).expect("prices");
    assert_eq!(prices.len(), 1);
    assert_eq!(prices["BTCUSD"].last, number("94950.5"));
    // Delta trades round the clock, and the day here is India's: what was
    // carried into it counts from the mark price as it began.
    assert_eq!(prices["BTCUSD"].previous_close, Some(number("94100.5")));
    assert!(server.sent()[0].starts_with("GET /v2/tickers/BTCUSD "));
    assert!(
        server.sent()[1].starts_with(
            "GET /v2/history/candles?resolution=1m&symbol=MARK%3ABTCUSD\
             &start=1798482600&end=1798482660 "
        ),
        "{}",
        server.sent()[1]
    );
}

#[test]
fn a_contract_with_no_mark_at_midnight_has_no_close() {
    let ticker = ok(r#"{"symbol":"BTCUSD","close":94950.5}"#);
    for (code, candles) in [
        (200, ok("[]")),
        (200, ok(r#"[{"time":1798482660,"open":2,"close":3}]"#)),
        (
            500,
            r#"{"success":false,"error":{"code":"internal"}}"#.to_owned(),
        ),
    ] {
        let server = stand_in(&[(200, &ticker), (code, &candles)]);
        let prices = run(server.delta().prices(&session(), &["BTCUSD".to_owned()]));
        let prices = prices.expect("prices");
        assert_eq!(prices["BTCUSD"].last, number("94950.5"));
        assert_eq!(prices["BTCUSD"].previous_close, None, "{candles}");
    }
}

#[test]
fn what_delta_does_not_give_is_said_not_guessed() {
    let account = nobody();
    assert!(
        run(account.greeks(&session(), &[]))
            .expect("none")
            .is_empty()
    );
    let index = run(account.index_contracts(&session(), "NIFTY", date!(2026 - 12 - 29)));
    assert_eq!(index.err(), Some(ReadError::Unsupported));
}

#[test]
fn an_options_greeks_count_a_contract_as_no_less_than_one() {
    let ticker = ok(r#"{"symbol":"C-BTC-90000-310127","close":900,
        "greeks":{"delta":"0.52","gamma":"0.1","rho":"0","theta":"-9","vega":"61.5"}}"#);
    let option = ["C-BTC-90000-310127".to_owned()];
    let large = OPTION.replace(r#""0.001""#, r#""10""#);
    for (contract, count) in [(OPTION, 1.0), (large.as_str(), 10.0)] {
        let server = stand_in(&[(200, &ok(contract)), (200, &ticker)]);
        let greeks = run(server.delta().greeks(&session(), &option)).expect("greeks");
        let greek = greeks[&option[0]];
        assert!((greek.delta - 0.52 * count).abs() < 1e-9, "{greek:?}");
        assert!((greek.vega - 61.5 * count).abs() < 1e-9, "{greek:?}");
    }
    // One without them is left out, so the order's check says so.
    let bare = ok(r#"{"symbol":"C-BTC-90000-310127","close":900,"greeks":null}"#);
    let server = stand_in(&[(200, &ok(OPTION)), (200, &bare)]);
    let greeks = run(server.delta().greeks(&session(), &option)).expect("greeks");
    assert!(greeks.is_empty());
}

/// The margin of one order on `contract`, with what was asked for it.
fn margin(
    contract: &str,
    leverage: u32,
    ticker: &str,
    (side, units, price): (Side, i64, Option<&str>),
) -> (Result<String, ReadError>, Vec<String>) {
    let leverage = ok(&format!(
        r#"{{"leverage":{leverage},"order_margin":"0","product_id":27}}"#
    ));
    let server = stand_in(&[
        (200, &ok(contract)),
        (200, &ok(WALLETS)),
        (200, &leverage),
        (200, &ok(ticker)),
    ]);
    let order = MarginFor {
        instrument: "BTCUSD".to_owned(),
        side,
        product: Product::Nrml,
        units,
        price: price.map(number),
    };
    let margin = run(server.delta().margin(&session(), &order));
    (
        margin.map(|margin| margin.normalize().to_string()),
        server.sent(),
    )
}

#[test]
fn a_new_orders_margin_is_worked_out_from_the_accounts_leverage() {
    let ticker = r#"{"symbol":"BTCUSD","close":89990,"mark_price":"90000"}"#;
    // Ten contracts of a thousandth of a coin at 90,000: 900 dollars.
    let (told, sent) = margin(FUTURE, 10, ticker, (Side::Buy, 10, Some("89000")));
    assert_eq!(told, Ok("90".to_owned()));
    assert!(sent[2].starts_with("GET /v2/products/27/orders/leverage "));
    // A limit above the market is filled at up to its own price.
    let (told, _) = margin(FUTURE, 10, ticker, (Side::Sell, 10, Some("100000")));
    assert_eq!(told, Ok("100".to_owned()));
    // Delta's own least for so large an order: 0.5% and 0.0000025% a dollar.
    let (told, _) = margin(FUTURE, 200, ticker, (Side::Buy, 10_000, None));
    assert_eq!(told, Ok("24750".to_owned()));
}

#[test]
fn a_bought_option_costs_its_price_and_a_sold_one_its_coins_part() {
    let ticker = r#"{"symbol":"C","close":910,"mark_price":"900","spot_price":"90000"}"#;
    let (told, _) = margin(OPTION, 50, ticker, (Side::Buy, 10, Some("1000")));
    assert_eq!(told, Ok("10".to_owned()));
    // 2% of 900 dollars, and the 9 it could be bought back at.
    let (told, _) = margin(OPTION, 50, ticker, (Side::Sell, 10, Some("800")));
    assert_eq!(told, Ok("27".to_owned()));
}

#[test]
fn a_margin_that_cannot_be_worked_out_is_said_not_guessed() {
    let ticker = r#"{"symbol":"BTCUSD","close":89990,"mark_price":"90000"}"#;
    let order = (Side::Buy, 10, Some("89000"));
    for (from, to) in [
        ("perpetual_futures", "move_options"),
        ("vanilla", "inverse"),
        (
            r#""settling_asset":{"symbol":"USD"}"#,
            r#""settling_asset":{"symbol":"BTC"}"#,
        ),
        (r#""contract_value":"0.001""#, r#""contract_value":"0""#),
        (r#"{"symbol":"USD"}"#, r#"{"symbol":"USDT"}"#),
    ] {
        let (told, _) = margin(&FUTURE.replace(from, to), 10, ticker, order);
        assert_eq!(told, Err(ReadError::Unsupported), "{to}");
    }
    let (told, _) = margin(FUTURE, 0, ticker, order);
    assert_eq!(told, Err(ReadError::Unreadable));
    let unmarked = r#"{"symbol":"BTCUSD","close":89990}"#;
    let (told, _) = margin(FUTURE, 10, unmarked, order);
    assert_eq!(told, Err(ReadError::Unreadable));
}
