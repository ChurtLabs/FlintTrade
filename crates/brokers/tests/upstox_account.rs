//! Upstox sign-in and account reads against a stand-in server on loopback:
//! what is sent, and what each answer means. No request leaves the machine,
//! and every token, key and account here is made up.

mod support;

use base64::Engine as _;
use flinttrade_brokers::account::{
    AccountReads, BasketMargin, MarginFor, MarketReads, OrderReads, ReadError,
};
use flinttrade_brokers::signin::{BrokerSignIn, Given, Secret, SignInError, Step};
use flinttrade_brokers::upstox::UpstoxAccount;
use flinttrade_brokers::{AccessToken, BrokerSession};
use flinttrade_core::accounts::book::Unread;
use flinttrade_core::accounts::today::{Greek, Price};
use flinttrade_core::brokers::{BrokerErrorKind, OrderStatus};
use flinttrade_core::codes::{Exchange, Product, Side};
use support::{StandIn, number, run, stand_in};
use time::OffsetDateTime;
use time::macros::datetime;
use upstox_client::apis::configuration::Configuration;

const REDIRECT: &str = "http://127.0.0.1:5100/api/v1/native/oauth/callback";
const NOW: OffsetDateTime = datetime!(2026-12-29 10:00 +5:30);

impl StandIn {
    fn account(&self) -> UpstoxAccount {
        let mut configuration = Configuration::new();
        configuration.base_path.clone_from(&self.base);
        configuration.client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("client");
        UpstoxAccount::new(configuration)
    }
}

fn app() -> Given {
    [("api_key", "app key/1"), ("api_secret", "s&cret=1")]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), Secret::new(value.to_owned())))
        .collect()
}

fn returned(code: &str) -> Vec<(String, String)> {
    vec![
        ("code".to_owned(), code.to_owned()),
        ("state".to_owned(), "abc".to_owned()),
    ]
}

fn session() -> BrokerSession {
    BrokerSession {
        user_id: "AB1234".to_owned(),
        token: AccessToken::new("made-up-token".to_owned()),
        read_only: false,
        expires_at: datetime!(2026-12-30 03:30 +5:30),
    }
}

/// A token shaped as Upstox's are, signed by nobody.
fn jwt(claims: &str) -> String {
    let part = |text: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(text);
    format!("{}.{}.sig", part("{\"alg\":\"HS256\"}"), part(claims))
}

// ---------------------------------------------------------------- sign-in

#[test]
fn the_browser_way_opens_upstoxs_own_page_without_the_secret() {
    let server = stand_in(&[]);
    let step = run(server
        .account()
        .begin("browser", &app(), REDIRECT, "abc", NOW))
    .expect("begin");
    let Step::Open { url } = step else {
        panic!("a page to open")
    };
    assert_eq!(
        url,
        format!(
            "{}/v2/login/authorization/dialog?response_type=code&client_id=app%20key%2F1\
             &redirect_uri=http%3A%2F%2F127.0.0.1%3A5100%2Fapi%2Fv1%2Fnative%2Foauth%2Fcallback\
             &state=abc",
            server.base
        )
    );
    assert!(server.sent().is_empty(), "nothing is sent yet");
}

#[test]
fn a_missing_field_or_unknown_way_is_refused_before_anything_is_sent() {
    let account = stand_in(&[]).account();
    let mut given = app();
    given.insert("api_secret".to_owned(), Secret::new("  ".to_owned()));
    let begun = run(account.begin("browser", &given, REDIRECT, "abc", NOW));
    assert_eq!(begun.err(), Some(SignInError::Missing("api_secret")));
    let begun = run(account.begin("carrier-pigeon", &app(), REDIRECT, "abc", NOW));
    assert_eq!(begun.err(), Some(SignInError::UnknownWay));
}

#[test]
fn a_code_becomes_a_session_that_ends_at_half_past_three() {
    let server = stand_in(&[(
        200,
        r#"{"email":"x","exchanges":["NSE","SOMETHING_NEW"],"user_id":"AB1234","is_active":true,
            "access_token":"made-up-token","extended_token":null}"#,
    )]);
    let signed_in =
        run(server
            .account()
            .finish("browser", &app(), REDIRECT, &returned("one-use"), NOW))
        .expect("signed in");
    assert_eq!(signed_in.user_id, "AB1234");
    assert_eq!(signed_in.token.expose_secret(), "made-up-token");
    assert!(!signed_in.read_only);
    assert_eq!(signed_in.expires_at, datetime!(2026-12-30 03:30 +5:30));
    let sent = server.sent();
    assert!(
        sent[0].starts_with("POST /v2/login/authorization/token HTTP/1.1\r\n"),
        "{}",
        sent[0]
    );
    assert!(
        sent[0]
            .to_lowercase()
            .contains("content-type: application/x-www-form-urlencoded")
    );
    assert!(!sent[0].to_lowercase().contains("authorization: bearer"));
    assert!(sent[0].ends_with(
        "\r\n\r\ncode=one-use&client_id=app%20key%2F1&client_secret=s%26cret%3D1\
         &redirect_uri=http%3A%2F%2F127.0.0.1%3A5100%2Fapi%2Fv1%2Fnative%2Foauth%2Fcallback\
         &grant_type=authorization_code"
    ));
}

#[test]
fn a_session_made_after_midnight_ends_the_same_morning() {
    let answer = r#"{"user_id":"AB1234","access_token":"t"}"#;
    for (now, ends) in [
        (
            datetime!(2026-12-30 02:30 +5:30),
            datetime!(2026-12-30 03:30 +5:30),
        ),
        (
            datetime!(2026-12-30 03:30 +5:30),
            datetime!(2026-12-31 03:30 +5:30),
        ),
        // 21:30 UTC is 03:00 the next day in India.
        (
            datetime!(2026-12-29 21:30 UTC),
            datetime!(2026-12-30 03:30 +5:30),
        ),
    ] {
        let account = stand_in(&[(200, answer)]).account();
        let signed_in =
            run(account.finish("browser", &app(), REDIRECT, &returned("c"), now)).expect("in");
        assert_eq!(signed_in.expires_at, ends);
    }
}

#[test]
fn a_refusal_and_an_unknown_outcome_are_told_apart() {
    let finish = |answers: &[(u16, &str)]| {
        run(stand_in(answers)
            .account()
            .finish("browser", &app(), REDIRECT, &returned("c"), NOW))
        .expect_err("no session")
    };
    let refused = r#"{"status":"error","errors":[{"errorCode":"UDAPI100057","message":"Invalid Auth code"}]}"#;
    assert_eq!(
        finish(&[(401, refused)]),
        SignInError::Refused {
            broker_code: "UDAPI100057".to_owned()
        }
    );
    // The code is spent and the session may exist: never "refused".
    assert_eq!(finish(&[(502, "down")]), SignInError::Unknown);
    assert_eq!(finish(&[(408, "late")]), SignInError::Unknown);
    assert_eq!(finish(&[(200, "not json")]), SignInError::Unknown);
    assert_eq!(
        finish(&[(200, r#"{"access_token":"t"}"#)]),
        SignInError::Unknown
    );
}

#[test]
fn coming_back_without_a_code_is_a_cancelled_sign_in() {
    let account = stand_in(&[]).account();
    let back = vec![("state".to_owned(), "abc".to_owned())];
    let ended = run(account.finish("browser", &app(), REDIRECT, &back, NOW));
    assert_eq!(ended.err(), Some(SignInError::Cancelled));
}

#[test]
fn a_pasted_year_long_token_is_checked_and_may_only_read() {
    let ends = datetime!(2027-12-29 00:00 UTC);
    let token = jwt(&format!(
        r#"{{"sub":"AB1234","exp":{}}}"#,
        ends.unix_timestamp()
    ));
    let given: Given = [("access_token".to_owned(), Secret::new(token.clone()))].into();
    let server = stand_in(&[(200, r#"{"status":"success","data":{}}"#)]);
    let step = run(server
        .account()
        .begin("token", &given, REDIRECT, "abc", NOW))
    .expect("begin");
    let Step::Done(signed_in) = step else {
        panic!("done at once")
    };
    assert_eq!(signed_in.user_id, "AB1234");
    assert!(signed_in.read_only);
    assert_eq!(signed_in.expires_at, ends);
    let sent = server.sent();
    // A price, which every token may read from any internet address.
    assert!(sent[0].starts_with("GET /v3/market-quote/ltp?instrument_key=NSE_INDEX%7CNifty%2050 "));
    assert!(sent[0].contains(&format!("Bearer {token}")));
}

#[test]
fn a_pasted_token_for_today_may_trade_and_a_spent_or_broken_one_is_refused() {
    let paste = |claims: &str, answers: &[(u16, &str)]| {
        let given: Given = [("access_token".to_owned(), Secret::new(jwt(claims)))].into();
        run(stand_in(answers)
            .account()
            .begin("token", &given, REDIRECT, "abc", NOW))
    };
    let at =
        |moment: OffsetDateTime| format!(r#"{{"sub":"AB1234","exp":{}}}"#, moment.unix_timestamp());
    let ok = (200, r#"{"status":"success","data":[]}"#);
    let today = paste(&at(datetime!(2026-12-30 03:30 +5:30)), &[ok]).expect("in");
    assert!(matches!(today, Step::Done(session) if !session.read_only));
    let spent = paste(&at(datetime!(2026-12-29 09:59 +5:30)), &[]);
    assert_eq!(spent.err(), Some(SignInError::Expired));
    let broken = paste(r#"{"exp":"soon"}"#, &[]);
    assert_eq!(broken.err(), Some(SignInError::BadToken));
    let refused = paste(&at(datetime!(2026-12-30 03:30 +5:30)), &[(401, "{}")]);
    assert_eq!(
        refused.err(),
        Some(SignInError::Refused {
            broker_code: "401".to_owned()
        })
    );
}

#[test]
fn nothing_secret_is_ever_printed() {
    let printed = format!("{:?} {:?}", app(), session());
    for secret in ["s&cret", "app key", "made-up-token"] {
        assert!(!printed.contains(secret), "a secret was printed");
    }
}

// ------------------------------------------------------------------ reads

#[test]
fn funds_keep_cash_pledged_margin_and_mtf_apart() {
    let server = stand_in(&[(
        200,
        r#"{"status":"success","data":{
            "available_to_trade":{"total":150000.55,
              "cash_available_to_trade":{"total":100000.25,
                "cash":{"opening_balance":120000,"added_today":5000,"withdrawn_today":0,
                        "amount_from_stock_sale":1500.5,"unpaid_charges":0},
                "margin_used":{"total":26500.25,"mtf":1200.1}},
              "pledge_available_to_trade":{"total":50000.3,
                "margin_from_pledge":{"total":60000.3,"equity":40000.3,"mutual_funds":20000},
                "margin_used":{"total":10000}}},
            "unavailable_to_trade":{
              "cash_unavailable_to_trade":{"unsettled_profit":{"todays_profit":10.5,"previous_days":2}}}}}"#,
    )]);
    let funds = run(server.account().funds(&session())).expect("funds");
    assert_eq!(funds.available, number("150000.55"));
    assert_eq!(funds.cash, Some(number("100000.25")));
    assert_eq!(funds.pledged, Some(number("50000.3")));
    assert_eq!(funds.used, Some(number("36500.25")));
    assert_eq!(funds.used_for_mtf, Some(number("1200.1")));
    assert_eq!(funds.opening, Some(number("120000")));
    assert_eq!(funds.margin_from_pledge, Some(number("60000.3")));
    assert_eq!(funds.unsettled, Some(number("12.5")));
    let sent = server.sent();
    assert!(sent[0].starts_with("GET /v3/user/get-funds-and-margin"));
    assert!(sent[0].contains("Bearer made-up-token"));
}

#[test]
fn funds_without_a_total_are_refused_never_zero() {
    let server = stand_in(&[(
        200,
        r#"{"status":"success","data":{"available_to_trade":{}}}"#,
    )]);
    let read = run(server.account().funds(&session()));
    assert_eq!(read.err(), Some(ReadError::Unreadable));
}

#[test]
fn holdings_say_what_is_pledged_and_at_what_haircut() {
    let server = stand_in(&[(
        200,
        r#"{"status":"success","data":[
          {"isin":"INE002A01018","exchange":"NSE","instrument_token":"NSE_EQ|INE002A01018",
           "trading_symbol":"RELIANCE","quantity":10,"t1_quantity":2,"cnc_used_quantity":1,
           "collateral_quantity":5,"collateral_type":"WC","haircut":0.125,
           "average_price":2450.35,"last_price":2500.1,"close_price":2490,"pnl":497.5,"product":"D"},
          {"instrument_token":"NSE_EQ|X","trading_symbol":"BAD","quantity":"many"}]}"#,
    )]);
    let book = run(server.account().holdings(&session())).expect("holdings");
    let [row] = book.rows.as_slice() else {
        panic!("one readable row")
    };
    assert_eq!(
        (row.symbol.as_str(), row.exchange),
        ("RELIANCE", Exchange::Nse)
    );
    assert_eq!(row.quantity, number("10"));
    assert_eq!(row.awaiting_delivery, number("2"));
    assert_eq!(row.pledged, number("5"));
    assert_eq!(row.haircut, Some(number("0.125")));
    assert_eq!(row.average_price, Some(number("2450.35")));
    assert_eq!(
        book.unread,
        [Unread {
            row: Some(1),
            field: "quantity"
        }]
    );
    assert!(!book.is_whole());
}

const POSITION: &str = r#"{"exchange":"NFO","instrument_token":"NSE_FO|35000","product":"D",
    "trading_symbol":"NIFTY 24500 CE 30 DEC 26","quantity":-65,"overnight_quantity":0,
    "day_buy_quantity":0,"day_sell_quantity":65,"average_price":101.05,"last_price":99.5,
    "multiplier":1.0,"pnl":100.75,"realised":0,"unrealised":100.75}"#;

#[test]
fn positions_join_the_ordinary_and_mtf_books() {
    let mtf = r#"{"exchange":"NSE","instrument_token":"NSE_EQ|INE002A01018","product":"MTF",
        "trading_symbol":"RELIANCE","quantity":4,"average_price":2400}"#;
    let server = stand_in(&[
        (
            200,
            &format!(r#"{{"status":"success","data":[{POSITION}]}}"#),
        ),
        (200, &format!(r#"{{"status":"success","data":[{mtf}]}}"#)),
    ]);
    let book = run(server.account().positions(&session())).expect("positions");
    assert!(book.is_whole());
    assert_eq!(book.rows.len(), 2);
    let option = &book.rows[0];
    assert_eq!(option.exchange, Exchange::Nfo);
    assert_eq!(option.product, Product::Nrml);
    assert_eq!(option.quantity, number("-65"));
    assert_eq!(option.average_price, Some(number("101.05")));
    assert_eq!(option.pnl, Some(number("100.75")));
    assert_eq!(book.rows[1].product, Product::Mtf);
    let sent = server.sent();
    assert!(sent[0].starts_with("GET /v2/portfolio/short-term-positions"));
    assert!(sent[1].starts_with("GET /v3/portfolio/mtf-positions"));
}

#[test]
fn positions_say_so_when_the_mtf_book_could_not_be_read() {
    let ordinary = format!(r#"{{"status":"success","data":[{POSITION}]}}"#);
    let server = stand_in(&[(200, &ordinary), (500, "{}")]);
    let book = run(server.account().positions(&session())).expect("positions");
    assert_eq!(book.rows.len(), 1);
    assert_eq!(
        book.unread,
        [Unread {
            row: None,
            field: "mtf_positions"
        }]
    );
}

#[test]
fn an_exchange_flinttrade_does_not_know_is_reported_not_dropped() {
    let row = r#"{"instrument_token":"NEW_SEG|1","product":"D","trading_symbol":"X","quantity":1}"#;
    let server = stand_in(&[
        (200, &format!(r#"{{"status":"success","data":[{row}]}}"#)),
        (200, r#"{"status":"success","data":[]}"#),
    ]);
    let book = run(server.account().positions(&session())).expect("positions");
    assert!(book.rows.is_empty());
    assert_eq!(
        book.unread,
        [Unread {
            row: Some(0),
            field: "instrument_token"
        }]
    );
}

#[test]
fn orders_keep_a_status_flinttrade_does_not_know_in_the_brokers_words() {
    let order = |id: &str, status: &str, filled: u32| {
        format!(
            r#"{{"order_id":"{id}","exchange_order_id":"11","instrument_token":"NSE_FO|35000",
                "trading_symbol":"NIFTY 24500 CE 30 DEC 26","transaction_type":"BUY","product":"I",
                "order_type":"SL","validity":"DAY","quantity":130,"filled_quantity":{filled},
                "pending_quantity":{},"price":101.1,"trigger_price":100.95,"average_price":0,
                "status":"{status}","status_message":null,"tag":"ft","is_amo":false,
                "order_timestamp":"2026-12-29 10:01:02"}}"#,
            130 - filled
        )
    };
    let body = format!(
        r#"{{"status":"success","data":[{},{},{}]}}"#,
        order("1", "open", 65),
        order("2", "trigger pending", 0),
        order("3", "resting on a cloud", 0)
    );
    let server = stand_in(&[(200, &body)]);
    let book = run(server.account().orders(&session())).expect("orders");
    let states: Vec<_> = book
        .rows
        .iter()
        .map(|row| (row.status, row.broker_status.as_str()))
        .collect();
    assert_eq!(
        states,
        [
            (Some(OrderStatus::PartiallyFilled), "open"),
            (Some(OrderStatus::TriggerPending), "trigger pending"),
            (None, "resting on a cloud"),
        ]
    );
    let first = &book.rows[0];
    assert_eq!((first.side, first.product), (Side::Buy, Product::Mis));
    assert_eq!(first.trigger_price, Some(number("100.95")));
    assert_eq!(first.pending, number("65"));
}

#[test]
fn trades_keep_their_exact_price() {
    let server = stand_in(&[(
        200,
        r#"{"status":"success","data":[{"trade_id":"9","order_id":"1","exchange_order_id":"11",
           "instrument_token":"NSE_FO|35000","trading_symbol":"NIFTY 24500 CE 30 DEC 26",
           "transaction_type":"SELL","product":"I","quantity":65,"average_price":101.05,
           "exchange_timestamp":"29-Dec-2026 10:01:03"}]}"#,
    )]);
    let book = run(server.account().trades(&session())).expect("trades");
    assert_eq!(book.rows[0].price, number("101.05"));
    assert_eq!(book.rows[0].side, Side::Sell);
    assert!(server.sent()[0].starts_with("GET /v2/order/trades/get-trades-for-day"));
}

#[test]
fn each_failure_says_what_to_do_about_it() {
    let read = |status: u16, body: &str| {
        run(stand_in(&[(status, body)]).account().trades(&session())).expect_err("refused")
    };
    assert_eq!(read(401, "{}"), ReadError::SignInNeeded);
    assert_eq!(read(429, "{}"), ReadError::TooFast);
    assert_eq!(read(423, "{}"), ReadError::Maintenance);
    assert_eq!(read(200, r#"{"status":"success"}"#), ReadError::Unreadable);
    assert_eq!(
        read(200, r#"{"status":"error","data":[]}"#),
        ReadError::Unreadable
    );
    assert!(matches!(
        read(500, "{}"),
        ReadError::Broker(BrokerErrorKind::BrokerInternal | BrokerErrorKind::Unclassified)
    ));
}

// ---------------------------------------------------------- live contracts

fn option(strike: &str, kind: &str, expiry: &str, key: u32, lot: u32) -> String {
    format!(
        r#"{{"instrument_key":"NSE_FO|{key}","underlying_key":"NSE_INDEX|Nifty 50",
            "instrument_type":"{kind}","strike_price":{strike},"expiry":"{expiry}","lot_size":{lot}}}"#
    )
}

fn page(rows: &[String], number: u32, pages: u32, records: u32) -> String {
    format!(
        r#"{{"status":"success","data":[{}],"meta_data":{{"page":{{"page_number":{number},
            "total_pages":{pages},"records":30,"total_records":{records}}}}}}}"#,
        rows.join(",")
    )
}

#[test]
fn an_indexs_nearest_future_and_options_are_found_over_every_page() {
    let options = format!(
        r#"{{"status":"success","data":[{}]}}"#,
        [
            option("24600.0", "PE", "2026-12-29", 4, 65),
            option("24500.0", "PE", "2026-12-29", 3, 65),
            option("24500.0", "CE", "2026-12-29", 2, 65),
            // Over already, and a later one.
            option("24500.0", "CE", "2026-12-22", 1, 65),
            option("24500.0", "CE", "2027-01-05", 9, 65),
        ]
        .join(",")
    );
    let future = |expiry: &str, key: u32| option("0", "FUT", expiry, key, 65);
    let server = stand_in(&[
        (200, &options),
        (200, &page(&[future("2027-01-28", 71)], 1, 2, 2)),
        (200, &page(&[future("2026-12-29", 70)], 2, 2, 2)),
    ]);
    let today = time::macros::date!(2026 - 12 - 29);
    let found =
        run(server.account().index_contracts(&session(), "NIFTY", today)).expect("contracts");
    assert_eq!(
        serde_json::to_value(&found).expect("json"),
        serde_json::json!({
            "underlying": "NIFTY",
            "index": {"instrument_key": "NSE_INDEX|Nifty 50"},
            "future": {"instrument_key": "NSE_FO|70", "expiry": "2026-12-29", "lot_size": 65},
            "options": {"expiry": "2026-12-29", "lot_size": 65, "contracts": [
                {"strike": "24500", "kind": "CE", "instrument_key": "NSE_FO|2"},
                {"strike": "24500", "kind": "PE", "instrument_key": "NSE_FO|3"},
                {"strike": "24600", "kind": "PE", "instrument_key": "NSE_FO|4"},
            ]},
        })
    );
    let sent = server.sent();
    assert!(
        sent[0].starts_with("GET /v2/option/contract?instrument_key=NSE_INDEX%7CNifty%2050 "),
        "{}",
        sent[0]
    );
    assert!(sent[2].contains("page_number=2"));
}

#[test]
fn contracts_with_two_lot_sizes_are_refused_not_guessed() {
    let options = format!(
        r#"{{"status":"success","data":[{},{}]}}"#,
        option("24500", "CE", "2026-12-29", 2, 65),
        option("24600", "CE", "2026-12-29", 3, 75)
    );
    let future = page(&[option("0", "FUT", "2026-12-29", 70, 65)], 1, 1, 1);
    let server = stand_in(&[(200, &options), (200, &future)]);
    let today = time::macros::date!(2026 - 12 - 29);
    let found = run(server.account().index_contracts(&session(), "NIFTY", today));
    assert_eq!(found.err(), Some(ReadError::Unreadable));
}

fn keys(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn prices_come_by_the_key_that_was_asked_for() {
    let server = stand_in(&[(
        200,
        r#"{"status":"success","data":{
            "NSE_FO:NIFTY26DEC26000CE":{"last_price":118.05,"instrument_token":"NSE_FO|50110","cp":120.1},
            "NSE_EQ:SBIN":{"last_price":811,"instrument_token":"NSE_EQ|INE062A01020"},
            "NSE_EQ:ODD":{"last_price":null,"instrument_token":"NSE_EQ|ODD","cp":4}}}"#,
    )]);
    let asked = keys(&["NSE_FO|50110", "NSE_EQ|INE062A01020", "NSE_EQ|ODD"]);
    let prices = run(server.account().prices(&session(), &asked)).expect("prices");
    // One with no last price is left out, never zero.
    assert_eq!(prices.len(), 2);
    assert_eq!(
        prices["NSE_FO|50110"],
        Price {
            last: number("118.05"),
            previous_close: Some(number("120.1"))
        }
    );
    assert_eq!(prices["NSE_EQ|INE062A01020"].previous_close, None);
    let sent = server.sent();
    assert!(
        sent[0].starts_with(
            "GET /v3/market-quote/ltp?instrument_key=NSE_FO%7C50110%2CNSE_EQ%7CINE062A01020%2CNSE_EQ%7CODD "
        ),
        "{}",
        sent[0]
    );
}

#[test]
fn nothing_is_asked_for_no_instruments() {
    let server = stand_in(&[]);
    assert!(
        run(server.account().prices(&session(), &[]))
            .expect("prices")
            .is_empty()
    );
    assert!(
        run(server.account().greeks(&session(), &[]))
            .expect("greeks")
            .is_empty()
    );
    assert!(server.sent().is_empty());
}

#[test]
fn greeks_are_asked_for_fifty_at_a_time() {
    let row = |key: usize| {
        format!(r#""o{key}":{{"instrument_token":"NSE_FO|{key}","delta":0.5,"vega":7.25}}"#)
    };
    let page = |from: usize, to: usize| {
        let rows: Vec<String> = (from..to).map(row).collect();
        format!(r#"{{"status":"success","data":{{{}}}}}"#, rows.join(","))
    };
    let (first, second) = (page(0, 50), page(50, 51));
    let server = stand_in(&[(200, &first), (200, &second)]);
    let asked: Vec<String> = (0..51).map(|key| format!("NSE_FO|{key}")).collect();
    let greeks = run(server.account().greeks(&session(), &asked)).expect("greeks");
    assert_eq!(greeks.len(), 51);
    assert_eq!(
        greeks["NSE_FO|50"],
        Greek {
            delta: 0.5,
            vega: 7.25
        }
    );
    let sent = server.sent();
    assert!(sent[1].starts_with("GET /v3/market-quote/option-greek?instrument_key=NSE_FO%7C50 "));
}

fn margin_for() -> MarginFor {
    MarginFor {
        instrument: "NSE_FO|50110".to_owned(),
        side: Side::Sell,
        product: Product::Nrml,
        units: 65,
        price: Some(number("118.05")),
    }
}

#[test]
fn a_margin_is_the_larger_of_what_upstox_asks_and_blocks() {
    let server = stand_in(&[(
        200,
        r#"{"status":"success","data":{"required_margin":152000.5,"final_margin":149000}}"#,
    )]);
    let margin = run(server.account().margin(&session(), &margin_for())).expect("margin");
    assert_eq!(margin, number("152000.5"));
    let sent = server.sent();
    assert!(
        sent[0].starts_with("POST /v2/charges/margin "),
        "{}",
        sent[0]
    );
    assert!(
        sent[0].ends_with(
            r#"{"instruments":[{"instrument_key":"NSE_FO|50110","price":118.05,"product":"D","quantity":65,"transaction_type":"SELL"}]}"#
        ),
        "{}",
        sent[0]
    );
}

#[test]
fn a_margin_that_is_missing_is_never_zero() {
    let server = stand_in(&[(200, r#"{"status":"success","data":{"required_margin":10}}"#)]);
    let margin = run(server.account().margin(&session(), &margin_for()));
    assert_eq!(margin, Err(ReadError::Unreadable));
}

#[test]
fn a_baskets_margin_has_the_hedge_taken_off() {
    let server = stand_in(&[
        (
            200,
            r#"{"status":"success","data":{"required_margin":160000.5,"final_margin":42000.25}}"#,
        ),
        (
            200,
            r#"{"status":"success","data":{"required_margin":160000.5}}"#,
        ),
    ]);
    let account = server.account();
    let mut hedge = margin_for();
    hedge.side = Side::Buy;
    hedge.instrument = "NSE_FO|50120".to_owned();
    hedge.price = None;
    let basket = [margin_for(), hedge];
    assert_eq!(
        run(account.basket_margin(&session(), &basket)),
        Ok(BasketMargin {
            together: number("42000.25"),
            apart: Some(number("160000.5")),
        })
    );
    assert_eq!(
        run(account.basket_margin(&session(), &basket)),
        Err(ReadError::Unreadable),
        "a missing figure is never the other one"
    );
    let sent = &server.sent()[0];
    assert!(sent.starts_with("POST /v2/charges/margin "), "{sent}");
    assert!(
        sent.ends_with(
            r#"{"instruments":[{"instrument_key":"NSE_FO|50110","price":118.05,"product":"D","quantity":65,"transaction_type":"SELL"},{"instrument_key":"NSE_FO|50120","product":"D","quantity":65,"transaction_type":"BUY"}]}"#
        ),
        "{sent}"
    );
    assert_eq!(account.most_in_basket(), 20);
}

#[test]
fn a_margin_is_read_for_funded_shares_only() {
    let server = stand_in(&[(
        200,
        r#"{"status":"success","data":{"required_margin":265,"final_margin":265}}"#,
    )]);
    let account = server.account();
    let mut funded = margin_for();
    funded.product = Product::Mtf;
    assert_eq!(
        run(account.margin(&session(), &funded)),
        Err(ReadError::Unsupported),
        "an option"
    );
    funded.instrument = "NSE_EQ|INE002A01018".to_owned();
    funded.side = Side::Buy;
    assert_eq!(run(account.margin(&session(), &funded)), Ok(number("265")));
    assert!(server.sent()[0].contains(r#""product":"MTF""#));
}
