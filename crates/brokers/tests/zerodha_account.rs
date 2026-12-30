//! Zerodha sign-in and account reads against a stand-in server on loopback:
//! what the official SDK sends for us, and what each answer means. Every
//! token, key and account here is made up; the answers have the shapes of
//! Kite Connect's documentation.

mod support;

use flinttrade_brokers::account::{
    AccountReads, BasketMargin, MarginFor, MarketReads, OrderReads, ReadError,
};
use flinttrade_brokers::signin::{BrokerSignIn, Given, Secret, SignInError, Step};
use flinttrade_brokers::zerodha::ZerodhaAccount;
use flinttrade_brokers::{AccessToken, BrokerSession};
use flinttrade_core::accounts::book::Unread;
use flinttrade_core::brokers::{Broker, BrokerErrorKind, OrderStatus, Validity};
use flinttrade_core::codes::{Exchange, OrderType, Product, Side};
use support::{StandIn, number, run, stand_in};
use time::OffsetDateTime;
use time::macros::{date, datetime};

const REDIRECT: &str = "http://127.0.0.1:5100/api/v1/native/oauth/callback";
const NOW: OffsetDateTime = datetime!(2026-12-29 10:00 +5:30);

impl StandIn {
    fn zerodha(&self) -> ZerodhaAccount {
        ZerodhaAccount::new(&self.base)
    }
}

fn app() -> Given {
    [("api_key", "appkey"), ("api_secret", "appsecret")]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), Secret::new(value.to_owned())))
        .collect()
}

fn returned(token: &str) -> Vec<(String, String)> {
    vec![
        ("action".to_owned(), "login".to_owned()),
        ("status".to_owned(), "success".to_owned()),
        ("request_token".to_owned(), token.to_owned()),
        ("state".to_owned(), "abc".to_owned()),
    ]
}

fn session() -> BrokerSession {
    BrokerSession {
        user_id: "AB1234".to_owned(),
        token: AccessToken::new("appkey:made-up-token".to_owned()),
        read_only: false,
        expires_at: datetime!(2026-12-30 06:00 +5:30),
    }
}

fn ok(data: &str) -> String {
    format!(r#"{{"status":"success","data":{data}}}"#)
}

// ---------------------------------------------------------------- sign-in

#[test]
fn the_page_is_kites_own_and_brings_the_state_back() {
    let account = ZerodhaAccount::default();
    assert_eq!(account.broker(), Broker::Zerodha);
    let step = run(account.begin("browser", &app(), REDIRECT, "abc", NOW)).expect("page");
    let Step::Open { url } = step else {
        panic!("a page")
    };
    assert_eq!(
        url,
        "https://kite.zerodha.com/connect/login?api_key=appkey&v=3&redirect_params=state%3Dabc"
    );
    assert!(!url.contains("appsecret"));
}

#[test]
fn a_page_needs_the_secret_and_a_known_way() {
    let account = ZerodhaAccount::default();
    let mut given = app();
    given.remove("api_secret");
    let begun = run(account.begin("browser", &given, REDIRECT, "abc", NOW));
    assert_eq!(begun.err(), Some(SignInError::Missing("api_secret")));
    let begun = run(account.begin("token", &app(), REDIRECT, "abc", NOW));
    assert_eq!(begun.err(), Some(SignInError::UnknownWay));
}

#[test]
fn coming_back_gives_a_session_until_six_in_the_morning() {
    let answer = ok(r#"{"user_id":"AB1234","access_token":"day-token","login_time":"odd"}"#);
    let server = stand_in(&[(200, &answer)]);
    let account = server.zerodha();
    let done = run(account.finish("browser", &app(), REDIRECT, &returned("one-use"), NOW));
    let session = done.expect("session");
    assert_eq!(session.user_id, "AB1234");
    assert_eq!(session.token.expose_secret(), "appkey:day-token");
    assert_eq!(session.expires_at, datetime!(2026-12-30 06:00 +5:30));
    assert!(!session.read_only);
    let sent = &server.sent()[0];
    assert!(sent.starts_with("POST /session/token "), "{sent}");
    // SHA-256 of "appkey" + "one-use" + "appsecret".
    assert!(
        sent.ends_with(
            "api_key=appkey&request_token=one-use&checksum=9333be627cd46af55886155f57cf5ade44991299dab32fd637175c42365e732c"
        ),
        "{sent}"
    );
    assert!(!sent.contains("appsecret"));
}

#[test]
fn a_sign_in_that_may_have_gone_through_is_told_from_a_refusal() {
    let finish = |status: u16, body: &str| {
        let account = stand_in(&[(status, body)]).zerodha();
        run(account.finish("browser", &app(), REDIRECT, &returned("one-use"), NOW))
            .expect_err("no session")
    };
    let refused =
        r#"{"status":"error","message":"Token is invalid.","error_type":"TokenException"}"#;
    assert_eq!(
        finish(403, refused),
        SignInError::Refused {
            broker_code: "TokenException".to_owned()
        }
    );
    assert_eq!(finish(502, "<html>"), SignInError::Unknown);
    assert_eq!(finish(200, &ok("{}")), SignInError::Unknown);
    assert_eq!(finish(200, "not json"), SignInError::Unknown);

    let account = ZerodhaAccount::new("http://127.0.0.1:9");
    let done = run(account.finish("browser", &app(), REDIRECT, &returned(" "), NOW));
    assert_eq!(done.err(), Some(SignInError::Cancelled));
    let done = run(account.finish("browser", &app(), REDIRECT, &returned("one-use"), NOW));
    assert_eq!(done.err(), Some(SignInError::Unknown));
}

#[test]
fn nothing_secret_is_ever_printed() {
    let server = stand_in(&[(200, &ok("[]"))]);
    let account = server.zerodha();
    run(account.orders(&session())).expect("orders");
    let printed = format!("{account:?} {:?}", session());
    assert!(!printed.contains("made-up-token"), "a secret was printed");
}

// ------------------------------------------------------------------ reads

#[test]
fn funds_are_the_equity_segments() {
    let server = stand_in(&[(
        200,
        &ok(r#"{"equity":{"enabled":true,"net":99725.05,
              "available":{"adhoc_margin":0,"cash":245431.6,"opening_balance":245431.6,
                "live_balance":99725.05,"collateral":5000.5,"intraday_payin":100},
              "utilised":{"debits":145706.55,"exposure":38981.25,"m2m_realised":761.7,
                "payout":10,"span":101989,"liquid_collateral":0,"stock_collateral":0}},
            "commodity":{"enabled":true,"net":100661.7}}"#),
    )]);
    let funds = run(server.zerodha().funds(&session())).expect("funds");
    assert_eq!(funds.available, number("99725.05"));
    assert_eq!(funds.cash, Some(number("99725.05")));
    assert_eq!(funds.pledged, Some(number("5000.5")));
    assert_eq!(funds.used, Some(number("145706.55")));
    assert_eq!(funds.opening, Some(number("245431.6")));
    assert_eq!(funds.added, Some(number("100")));
    assert_eq!(funds.withdrawn, Some(number("10")));
    let sent = &server.sent()[0];
    assert!(sent.starts_with("GET /user/margins "), "{sent}");
    let sent = sent.to_ascii_lowercase();
    assert!(
        sent.contains("authorization: token appkey:made-up-token"),
        "{sent}"
    );
    assert!(sent.contains("x-kite-version: 3"));
}

#[test]
fn funds_without_the_figure_are_refused_never_zero() {
    let server = stand_in(&[(200, &ok(r#"{"equity":{"available":{},"utilised":{}}}"#))]);
    let funds = run(server.zerodha().funds(&session()));
    assert_eq!(funds.err(), Some(ReadError::Unreadable));
}

/// Ten in the demat account, two more on the way, five pledged and four
/// bought with the broker's money.
const HOLDINGS: &str = r#"[{"tradingsymbol":"RELIANCE","exchange":"NSE","instrument_token":738561,
    "isin":"INE002A01018","product":"CNC","price":0,"quantity":10,"used_quantity":1,
    "t1_quantity":2,"realised_quantity":10,"authorised_quantity":0,"opening_quantity":10,
    "collateral_quantity":5,"collateral_type":"","average_price":2450.35,"last_price":2500.1,
    "close_price":2490,"pnl":497.5,"mtf":{"quantity":4,"used_quantity":0,
    "average_price":2400.5,"value":9602,"initial_margin":2400}}"#;

#[test]
fn a_holding_counts_the_shares_still_on_their_way() {
    let body = ok(&format!(
        r#"{HOLDINGS},{{"tradingsymbol":"X","exchange":"LSE"}}]"#
    ));
    let server = stand_in(&[(200, &body)]);
    let book = run(server.zerodha().holdings(&session())).expect("holdings");
    let [row] = book.rows.as_slice() else {
        panic!("one readable row")
    };
    assert_eq!(row.instrument, "NSE:RELIANCE");
    assert_eq!(row.exchange, Exchange::Nse);
    assert_eq!(row.quantity, number("12"));
    assert_eq!(row.awaiting_delivery, number("2"));
    assert_eq!(row.pledged, number("5"));
    assert_eq!(row.used, number("1"));
    assert_eq!(row.average_price, Some(number("2450.35")));
    assert_eq!(
        book.unread,
        [Unread {
            row: Some(1),
            field: "exchange"
        }]
    );
}

const POSITIONS: &str = r#"{"net":[{"tradingsymbol":"NIFTY26DEC24500CE","exchange":"NFO",
    "instrument_token":1,"product":"NRML","quantity":-65,"overnight_quantity":-65,
    "multiplier":1,"average_price":101.05,"close_price":100,"last_price":99.5,"value":0,
    "pnl":100.75,"m2m":32.5,"unrealised":100.75,"realised":0}],"day":[{"odd":1}]}"#;

#[test]
fn positions_are_the_net_ones_and_the_margin_funded_shares() {
    let holdings = ok(&format!("{HOLDINGS}]"));
    let server = stand_in(&[(200, &ok(POSITIONS)), (200, &holdings)]);
    let book = run(server.zerodha().positions(&session())).expect("positions");
    assert!(book.is_whole());
    let [option, funded] = book.rows.as_slice() else {
        panic!("two rows")
    };
    assert_eq!(option.instrument, "NFO:NIFTY26DEC24500CE");
    assert_eq!(
        (option.exchange, option.product),
        (Exchange::Nfo, Product::Nrml)
    );
    assert_eq!(option.quantity, number("-65"));
    assert_eq!(option.overnight, Some(number("-65")));
    assert_eq!(option.multiplier, Some(number("1")));
    assert_eq!(option.pnl, Some(number("100.75")));
    assert_eq!(
        (funded.symbol.as_str(), funded.product),
        ("RELIANCE", Product::Mtf)
    );
    assert_eq!(funded.quantity, number("4"));
    assert_eq!(funded.average_price, Some(number("2400.5")));
}

#[test]
fn positions_say_so_when_the_margin_funded_shares_could_not_be_read() {
    let odd = ok(r#"[{"tradingsymbol":"X","exchange":"NSE","mtf":{"quantity":"many"}}]"#);
    for (status, body) in [(502, "{}"), (200, odd.as_str())] {
        let server = stand_in(&[(200, &ok(POSITIONS)), (status, body)]);
        let book = run(server.zerodha().positions(&session())).expect("positions");
        assert_eq!(book.rows.len(), 1);
        assert_eq!(
            book.unread,
            [Unread {
                row: None,
                field: "mtf_positions"
            }]
        );
    }
}

#[test]
fn orders_keep_a_status_flinttrade_does_not_know_in_kites_words() {
    let order = |id: &str, status: &str, filled: u32, validity: &str| {
        format!(
            r#"{{"order_id":"{id}","exchange_order_id":"11","tradingsymbol":"NIFTY26DEC24500CE",
                "exchange":"NFO","transaction_type":"BUY","product":"MIS","order_type":"SL",
                "validity":"{validity}","variety":"regular","quantity":130,
                "filled_quantity":{filled},"pending_quantity":{},"price":101.1,
                "trigger_price":100.95,"average_price":0,"status":"{status}",
                "status_message":null,"tag":null,"order_timestamp":"2026-12-29 10:01:02"}}"#,
            130 - filled
        )
    };
    let body = ok(&format!(
        "[{},{},{}]",
        order("1", "OPEN", 65, "DAY"),
        order("2", "TRIGGER PENDING", 0, "TTL"),
        order("3", "RESTING ON A CLOUD", 0, "IOC")
    ));
    let server = stand_in(&[(200, &body)]);
    let book = run(server.zerodha().orders(&session())).expect("orders");
    assert!(book.is_whole());
    let states: Vec<_> = book
        .rows
        .iter()
        .map(|row| (row.status, row.validity))
        .collect();
    assert_eq!(
        states,
        [
            (Some(OrderStatus::PartiallyFilled), Some(Validity::Day)),
            (Some(OrderStatus::TriggerPending), None),
            (None, Some(Validity::Ioc)),
        ]
    );
    let first = &book.rows[0];
    assert_eq!(
        (first.side, first.order_type),
        (Side::Buy, OrderType::StopLimit)
    );
    assert_eq!(first.trigger_price, Some(number("100.95")));
    assert!(server.sent()[0].starts_with("GET /orders "));
}

#[test]
fn trades_keep_their_exact_price() {
    let server = stand_in(&[(
        200,
        &ok(r#"[{"trade_id":"9","order_id":"1","exchange_order_id":"11",
            "tradingsymbol":"INFY","exchange":"NSE","instrument_token":408065,"product":"CNC",
            "average_price":1420.65,"quantity":3,"transaction_type":"SELL",
            "fill_timestamp":"2026-12-29 10:01:03","exchange_timestamp":"2026-12-29 10:01:04"}]"#),
    )]);
    let book = run(server.zerodha().trades(&session())).expect("trades");
    let row = &book.rows[0];
    assert_eq!((row.price, row.quantity), (number("1420.65"), number("3")));
    assert_eq!((row.side, row.product), (Side::Sell, Product::Cnc));
    assert_eq!(row.traded_at.as_deref(), Some("2026-12-29 10:01:03"));
}

#[test]
fn each_failure_says_what_to_do_about_it() {
    let read = |status: u16, body: &str| {
        run(stand_in(&[(status, body)]).zerodha().trades(&session())).expect_err("refused")
    };
    let error = |kind: &str| format!(r#"{{"status":"error","message":"m","error_type":"{kind}"}}"#);
    assert_eq!(read(403, &error("TokenException")), ReadError::SignInNeeded);
    assert_eq!(read(429, &error("NetworkException")), ReadError::TooFast);
    assert_eq!(read(429, "slow down"), ReadError::TooFast);
    assert_eq!(
        read(403, &error("PermissionException")),
        ReadError::Broker(BrokerErrorKind::AuthFailed)
    );
    assert_eq!(read(200, &ok("{}")), ReadError::Unreadable);
    assert_eq!(read(200, "<html>"), ReadError::Unreadable);
    let nobody = ZerodhaAccount::new("http://127.0.0.1:9");
    assert_eq!(
        run(nobody.trades(&session())).err(),
        Some(ReadError::NoAnswer)
    );
}

// ----------------------------------------------- what an order's checks read

#[test]
fn prices_are_asked_by_exchange_and_symbol() {
    let server = stand_in(&[(
        200,
        &ok(
            r#"{"NSE:INFY":{"instrument_token":408065,"last_price":1420.65,
                "ohlc":{"open":1,"high":1,"low":1,"close":1410.1}},
             "NSE:NEW":{"instrument_token":2,"last_price":10,"ohlc":{"close":0}}}"#,
        ),
    )]);
    let keys = ["NSE:INFY", "NSE:NEW", "NSE:GONE"].map(ToOwned::to_owned);
    let prices = run(server.zerodha().prices(&session(), &keys)).expect("prices");
    assert_eq!(prices.len(), 2);
    assert_eq!(prices["NSE:INFY"].last, number("1420.65"));
    assert_eq!(prices["NSE:INFY"].previous_close, Some(number("1410.1")));
    assert_eq!(prices["NSE:NEW"].previous_close, None);
    let sent = &server.sent()[0];
    assert!(
        sent.starts_with("GET /quote/ohlc?i=NSE%3AINFY&i=NSE%3ANEW&i=NSE%3AGONE "),
        "{sent}"
    );
}

#[test]
fn a_margin_is_the_whole_of_what_kite_blocks() {
    let order = MarginFor {
        instrument: "NFO:NIFTY26DEC24500CE".to_owned(),
        side: Side::Sell,
        product: Product::Nrml,
        units: 65,
        price: Some(number("118.05")),
    };
    let server = stand_in(&[
        (
            200,
            &ok(r#"[{"type":"equity","span":1,"total":152345.67}]"#),
        ),
        (200, &ok(r#"[{"type":"equity"}]"#)),
        (200, &ok("[]")),
    ]);
    let account = server.zerodha();
    let margin = run(account.margin(&session(), &order));
    assert_eq!(margin, Ok(number("152345.67")));
    for _ in 0..2 {
        let margin = run(account.margin(&session(), &order));
        assert_eq!(margin, Err(ReadError::Unreadable), "never zero");
    }
    let sent = &server.sent()[0];
    assert!(sent.starts_with("POST /margins/orders "), "{sent}");
    let body = sent.split("\r\n\r\n").nth(1).expect("body");
    let body: serde_json::Value = serde_json::from_str(body).expect("json");
    assert_eq!(
        body,
        serde_json::json!([{
            "exchange": "NFO", "tradingsymbol": "NIFTY26DEC24500CE", "transaction_type": "SELL",
            "variety": "regular", "product": "NRML", "order_type": "LIMIT", "quantity": 65,
            "price": 118.05
        }])
    );
}

#[test]
fn what_kite_does_not_give_is_said_not_guessed() {
    let account = ZerodhaAccount::new("http://127.0.0.1:9");
    let option = ["NFO:NIFTY26DEC24500CE".to_owned()];
    let greeks = run(account.greeks(&session(), &option));
    assert_eq!(greeks, Err(ReadError::Unsupported));
    assert!(
        run(account.greeks(&session(), &[]))
            .expect("none")
            .is_empty()
    );
    let index = run(account.index_contracts(&session(), "NIFTY", date!(2026 - 12 - 29)));
    assert_eq!(index.err(), Some(ReadError::Unsupported));
}

#[test]
fn a_baskets_margin_is_kites_after_the_hedge() {
    let order = |instrument: &str, side| MarginFor {
        instrument: instrument.to_owned(),
        side,
        product: Product::Nrml,
        units: 65,
        price: None,
    };
    let server = stand_in(&[
        (
            200,
            &ok(r#"{"initial":{"total":160000.5},"final":{"total":42000.25},"orders":[]}"#),
        ),
        (200, &ok(r#"{"initial":{"total":160000.5}}"#)),
    ]);
    let account = server.zerodha();
    let basket = [
        order("NFO:NIFTY26DEC24500CE", Side::Sell),
        order("NFO:NIFTY26DEC25000CE", Side::Buy),
    ];
    assert_eq!(
        run(account.basket_margin(&session(), &basket)),
        Ok(BasketMargin {
            together: number("42000.25"),
            apart: Some(number("160000.5")),
        })
    );
    assert_eq!(
        run(account.basket_margin(&session(), &basket)),
        Err(ReadError::Unreadable)
    );
    let sent = &server.sent()[0];
    // Kite counts the positions held unless it is told not to.
    assert!(
        sent.starts_with("POST /margins/basket?consider_positions=false "),
        "{sent}"
    );
    let body = sent.split("\r\n\r\n").nth(1).expect("body");
    let body: serde_json::Value = serde_json::from_str(body).expect("json");
    assert_eq!(body.as_array().map(Vec::len), Some(2));
    assert_eq!(body[1]["tradingsymbol"], "NIFTY26DEC25000CE");
    assert_eq!(body[1]["order_type"], "MARKET");
    assert_eq!(account.most_in_basket(), 20);
}
