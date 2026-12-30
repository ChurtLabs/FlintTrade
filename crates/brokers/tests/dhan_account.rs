//! Dhan sign-in and account reads against a stand-in server on loopback:
//! what is sent, and what each answer means. Every key, token and account
//! here is made up; the answers have the shapes of Dhan's documentation and
//! of its own Python SDK.

mod support;

use flinttrade_brokers::account::{
    AccountReads, BasketMargin, MarginFor, MarketReads, OrderReads, ReadError,
};
use flinttrade_brokers::dhan::DhanAccount;
use flinttrade_brokers::signin::{BrokerSignIn, Given, Secret, SignInError, Step};
use flinttrade_brokers::{AccessToken, BrokerSession};
use flinttrade_core::accounts::book::Unread;
use flinttrade_core::brokers::{Broker, BrokerErrorKind, OrderStatus, Validity};
use flinttrade_core::codes::{Exchange, OrderType, Product, Side};
use support::{StandIn, number, run, stand_in};
use time::OffsetDateTime;
use time::macros::{date, datetime};

const NOW: OffsetDateTime = datetime!(2026-12-29 10:00 +5:30);

impl StandIn {
    fn dhan(&self) -> DhanAccount {
        DhanAccount::new(&self.base).expect("client")
    }
}

fn nobody() -> DhanAccount {
    DhanAccount::new("http://127.0.0.1:9").expect("client")
}

fn given(fields: &[(&str, &str)]) -> Given {
    fields
        .iter()
        .map(|(name, value)| ((*name).to_owned(), Secret::new((*value).to_owned())))
        .collect()
}

fn app() -> Given {
    given(&[
        ("client_id", "1000000001"),
        ("api_key", "app-key"),
        ("api_secret", "app-secret"),
    ])
}

fn session() -> BrokerSession {
    BrokerSession {
        user_id: "1000000001".to_owned(),
        token: AccessToken::new("day-token".to_owned()),
        read_only: false,
        expires_at: datetime!(2026-12-30 10:00 +5:30),
    }
}

fn pasted(account: &DhanAccount) -> Result<BrokerSession, SignInError> {
    let token = given(&[("access_token", "day-token")]);
    match run(account.begin("token", &token, "", "", NOW))? {
        Step::Done(session) => Ok(session),
        Step::Open { .. } => panic!("no page"),
    }
}

fn came_back(account: &DhanAccount, query: &[(&str, &str)]) -> Result<BrokerSession, SignInError> {
    let query: Vec<_> = query
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    run(account.finish("browser", &app(), "", &query, NOW))
}

fn refused(code: &str) -> SignInError {
    SignInError::Refused {
        broker_code: code.to_owned(),
    }
}

fn error(code: &str) -> String {
    format!(r#"{{"errorType":"T","errorCode":"{code}","errorMessage":"m"}}"#)
}

// ---------------------------------------------------------------- sign-in

#[test]
fn a_page_is_opened_for_a_consent_dhan_made() {
    let consent =
        r#"{"consentAppId":"940b/0ca1","consentAppStatus":"GENERATED","status":"success"}"#;
    let server = stand_in(&[(200, consent)]);
    let account = server.dhan();
    assert_eq!(account.broker(), Broker::Dhan);
    assert!(!account.returns_state(), "Dhan brings back a tokenId only");
    let step = run(account.begin("browser", &app(), "", "", NOW)).expect("page");
    let Step::Open { url } = step else {
        panic!("a page")
    };
    let page = format!(
        "{}/login/consentApp-login?consentAppId=940b%2F0ca1",
        server.base
    );
    assert_eq!(url, page);
    let sent = server.sent()[0].to_ascii_lowercase();
    assert!(
        sent.starts_with("post /app/generate-consent?client_id=1000000001 "),
        "{sent}"
    );
    assert!(sent.contains("app_id: app-key\r\n"), "{sent}");
    assert!(sent.contains("app_secret: app-secret\r\n"), "{sent}");
}

#[test]
fn no_page_is_opened_without_a_consent() {
    let begin = |answer: (u16, &str)| {
        run(stand_in(&[answer])
            .dhan()
            .begin("browser", &app(), "", "", NOW))
        .expect_err("no page")
    };
    assert_eq!(begin((400, &error("DH-905"))), refused("DH-905"));
    assert_eq!(begin((502, "<html>")), refused("502"));
    let failed = r#"{"status":"error","consentAppId":"x"}"#;
    assert_eq!(begin((200, failed)), refused("no_consent"));
    assert_eq!(
        begin((200, r#"{"status":"success"}"#)),
        refused("no_consent")
    );
    let begin = |fields: &[(&str, &str)]| {
        run(nobody().begin("browser", &given(fields), "", "", NOW)).expect_err("no page")
    };
    assert_eq!(
        begin(&[("api_key", "a"), ("api_secret", "b")]),
        SignInError::Missing("client_id")
    );
    assert_eq!(
        begin(&[("client_id", "1"), ("api_key", "a")]),
        SignInError::Missing("api_secret")
    );
    assert_eq!(
        run(nobody().begin("other", &app(), "", "", NOW)).err(),
        Some(SignInError::UnknownWay)
    );
}

#[test]
fn the_way_back_is_exchanged_for_a_day() {
    let token = r#"{"dhanClientId":"1000000001","dhanClientName":"N","accessToken":"day-token",
        "expiryTime":"2026-12-30T09:59:30"}"#;
    let server = stand_in(&[(200, token)]);
    let session = came_back(&server.dhan(), &[("tokenId", "one-use")]).expect("session");
    assert_eq!(session.user_id, "1000000001");
    assert_eq!(session.token.expose_secret(), "day-token");
    assert_eq!(session.expires_at, datetime!(2026-12-30 09:59:30 +5:30));
    assert!(!session.read_only);
    let sent = server.sent()[0].to_ascii_lowercase();
    assert!(
        sent.starts_with("get /app/consumeapp-consent?tokenid=one-use "),
        "{sent}"
    );
    assert!(sent.contains("app_secret: app-secret\r\n"), "{sent}");

    // Dhan's tokens are good for 24 hours, whatever its answer leaves out.
    for ends in [
        "",
        r#","expiryTime":"soon""#,
        r#","expiryTime":"2028-01-01T00:00:00""#,
    ] {
        let token = format!(r#"{{"dhanClientId":"1","accessToken":"t"{ends}}}"#);
        let server = stand_in(&[(200, &token)]);
        let session = came_back(&server.dhan(), &[("tokenId", "x")]).expect("session");
        assert_eq!(session.expires_at, datetime!(2026-12-30 10:00 +5:30));
    }
}

#[test]
fn a_spent_way_back_is_a_refusal_only_when_dhan_says_so() {
    let back = |answer: (u16, &str)| {
        came_back(&stand_in(&[answer]).dhan(), &[("tokenId", "x")]).expect_err("none")
    };
    assert_eq!(back((400, &error("DH-905"))), refused("DH-905"));
    assert_eq!(back((401, "{}")), refused("401"));
    for unclear in [(500, "{}"), (408, "{}"), (200, "<html>"), (200, "{}")] {
        assert_eq!(back(unclear), SignInError::Unknown, "{unclear:?}");
    }
    let lost = came_back(&nobody(), &[("tokenId", "x")]);
    assert_eq!(lost.err(), Some(SignInError::Unknown));
    for nothing in [&[][..], &[("tokenId", " ")], &[("code", "x")]] {
        let failed = came_back(&nobody(), nothing);
        assert_eq!(failed.err(), Some(SignInError::Cancelled));
    }
}

#[test]
fn a_pasted_token_is_whose_and_as_long_as_dhan_says() {
    let profile = r#"{"dhanClientId":"1000000001","tokenValidity":"30/12/2026 09:15",
        "activeSegment":"Equity","dataPlan":"Active"}"#;
    let server = stand_in(&[(200, profile)]);
    let session = pasted(&server.dhan()).expect("session");
    assert_eq!(session.user_id, "1000000001");
    assert_eq!(session.expires_at, datetime!(2026-12-30 09:15 +5:30));
    let sent = server.sent()[0].to_ascii_lowercase();
    assert!(sent.starts_with("get /v2/profile "), "{sent}");
    assert!(sent.contains("access-token: day-token\r\n"), "{sent}");

    let paste = |status: u16, body: &str| pasted(&stand_in(&[(status, body)]).dhan()).err();
    let old = profile.replace("30/12/2026", "29/12/2026");
    assert_eq!(paste(200, &old), Some(SignInError::Expired));
    let endless = profile.replace("30/12/2026 09:15", "later");
    assert_eq!(paste(200, &endless), Some(refused("unreadable")));
    assert_eq!(paste(401, &error("DH-901")), Some(SignInError::BadToken));
    assert_eq!(paste(429, "{}"), Some(refused("429")));
    assert_eq!(pasted(&nobody()).err(), Some(refused("no_answer")));
}

#[test]
fn nothing_secret_is_ever_printed() {
    let printed = format!("{:?} {:?} {:?}", nobody(), session(), app());
    assert!(!printed.contains("app-secret"), "a secret was printed");
    assert!(!printed.contains("day-token"), "a secret was printed");
}

// ------------------------------------------------------------------ reads

#[test]
fn funds_read_the_name_dhan_misspells() {
    let answer = r#"{"dhanClientId":"1000000001","availabelBalance":98440.05,"sodLimit":113642,
        "collateralAmount":2500.5,"receiveableAmount":0,"utilizedAmount":15202.1,
        "blockedPayoutAmount":0,"withdrawableBalance":98310.0}"#;
    let server = stand_in(&[(200, answer)]);
    let funds = run(server.dhan().funds(&session())).expect("funds");
    assert_eq!(funds.available, number("98440.05"));
    assert_eq!(funds.used, Some(number("15202.1")));
    assert_eq!(funds.opening, Some(number("113642")));
    assert_eq!(funds.margin_from_pledge, Some(number("2500.5")));
    assert_eq!((funds.cash, funds.currency), (None, None));
    let sent = server.sent()[0].to_ascii_lowercase();
    assert!(sent.starts_with("get /v2/fundlimit "), "{sent}");
    assert!(sent.contains("access-token: day-token\r\n"), "{sent}");
    assert!(sent.contains("client-id: 1000000001\r\n"), "{sent}");

    let server = stand_in(&[(200, r#"{"sodLimit":1}"#)]);
    let funds = run(server.dhan().funds(&session()));
    assert_eq!(funds.err(), Some(ReadError::Unreadable), "never zero");
}

const HOLDINGS: &str = r#"[
    {"exchange":"ALL","tradingSymbol":"HDFC","securityId":"1330","isin":"INE001A01036",
     "totalQty":1000,"dpQty":900,"t1Qty":100,"mtf_t1_qty":0,"mtf_qty":0,"availableQty":700,
     "collateralQty":200,"avgCostPrice":2655.05,"lastTradedPrice":2780.0},
    {"exchange":"BSE","tradingSymbol":"TCS","securityId":"532540","isin":"INE467B01029",
     "totalQty":0,"dpQty":0,"t1Qty":0,"mtf_t1_qty":2,"mtf_qty":5,"availableQty":0,
     "collateralQty":0,"avgCostPrice":3345.8,"lastTradedPrice":3400.5}]"#;

#[test]
fn holdings_keep_what_is_pledged_and_what_is_on_its_way() {
    let server = stand_in(&[(200, HOLDINGS)]);
    let book = run(server.dhan().holdings(&session())).expect("holdings");
    assert!(book.is_whole());
    let [hdfc] = book.rows.as_slice() else {
        panic!("the shares bought on margin are a position")
    };
    assert_eq!(
        (hdfc.symbol.as_str(), hdfc.exchange),
        ("HDFC", Exchange::Nse)
    );
    assert_eq!(hdfc.instrument, "NSE_EQ|1330");
    assert_eq!(hdfc.isin.as_deref(), Some("INE001A01036"));
    assert_eq!(hdfc.quantity, number("1000"));
    assert_eq!(hdfc.awaiting_delivery, number("100"));
    assert_eq!(hdfc.pledged, number("200"));
    assert_eq!(hdfc.used, number("100"));
    assert_eq!(hdfc.average_price, Some(number("2655.05")));
    assert_eq!(hdfc.last_price, Some(number("2780")));
    assert_eq!(hdfc.close_price, None);
}

#[test]
fn an_account_with_no_shares_is_empty_and_any_other_refusal_is_not() {
    let none = r#"{"errorType":"HOLDING_ERROR","errorCode":"DH-1111","errorMessage":"No holdings available"}"#;
    let server = stand_in(&[(500, none), (500, none), (500, &error("DH-1111"))]);
    let account = server.dhan();
    let book = run(account.holdings(&session())).expect("none held");
    assert!(book.rows.is_empty() && book.is_whole());
    // The same words about anything else are not an empty list.
    assert!(run(account.orders(&session())).is_err());
    assert!(run(account.holdings(&session())).is_err());
}

fn position(more: &str) -> String {
    format!(
        r#"{{"dhanClientId":"1000000001","tradingSymbol":"NIFTY-Dec2026-26000-CE",
        "securityId":"43225","positionType":"SHORT","exchangeSegment":"NSE_FNO",
        "productType":"MARGIN","buyAvg":100.5,"buyQty":65,"costPrice":120.25,"sellAvg":121.0,
        "sellQty":130,"netQty":-65,"realizedProfit":-12.5,"unrealizedProfit":340.25,
        "rbiReferenceRate":1.0,"multiplier":1,"carryForwardBuyQty":0,"carryForwardSellQty":130,
        "dayBuyQty":65,"daySellQty":0,"drvExpiryDate":"2026-12-29","drvOptionType":"CALL",
        "drvStrikePrice":26000.0,"crossCurrency":false{more}}}"#
    )
}

#[test]
fn positions_keep_their_sign_and_what_was_carried_in() {
    let server = stand_in(&[(200, &format!("[{}]", position(""))), (200, "[]")]);
    let book = run(server.dhan().positions(&session())).expect("positions");
    assert!(book.is_whole(), "{:?}", book.unread);
    let [short] = book.rows.as_slice() else {
        panic!("one row")
    };
    assert_eq!(short.symbol, "NIFTY-Dec2026-26000-CE");
    assert_eq!(short.instrument, "NSE_FNO|43225");
    assert_eq!(
        (short.exchange, short.product),
        (Exchange::Nfo, Product::Nrml)
    );
    assert_eq!(short.quantity, number("-65"));
    assert_eq!(short.overnight, Some(number("-130")));
    assert_eq!(short.average_price, Some(number("120.25")));
    assert_eq!(short.multiplier, Some(number("1")));
    assert_eq!(short.realised, Some(number("-12.5")));
    assert_eq!(short.unrealised, Some(number("340.25")));
    assert_eq!(short.pnl, Some(number("327.75")));
    assert_eq!(short.last_price, None, "Dhan gives none here");
}

#[test]
fn shares_bought_on_margin_are_positions() {
    let server = stand_in(&[(200, "[]"), (200, HOLDINGS)]);
    let book = run(server.dhan().positions(&session())).expect("positions");
    let [tcs] = book.rows.as_slice() else {
        panic!("one row")
    };
    assert_eq!((tcs.symbol.as_str(), tcs.product), ("TCS", Product::Mtf));
    assert_eq!(tcs.instrument, "BSE_EQ|532540");
    assert_eq!(
        (tcs.quantity, tcs.overnight),
        (number("7"), Some(number("7")))
    );
    assert_eq!(tcs.last_price, Some(number("3400.5")));
}

#[test]
fn margin_shares_that_may_be_counted_twice_or_were_not_read_are_told() {
    let missing = [Unread {
        row: None,
        field: "mtf_positions",
    }];
    let mtf = position(r#","x":0"#)
        .replace("43225", "532540")
        .replace("NSE_FNO", "BSE_EQ")
        .replace("MARGIN", "MTF");
    let server = stand_in(&[(200, &format!("[{mtf}]")), (200, HOLDINGS)]);
    let book = run(server.dhan().positions(&session())).expect("positions");
    assert_eq!((book.rows.len(), book.unread.as_slice()), (1, &missing[..]));

    let server = stand_in(&[(200, "[]"), (502, "{}")]);
    let book = run(server.dhan().positions(&session())).expect("positions");
    assert_eq!(book.unread, missing);

    let server = stand_in(&[(200, "[]"), (401, &error("DH-901"))]);
    let ended = run(server.dhan().positions(&session()));
    assert_eq!(ended.err(), Some(ReadError::SignInNeeded));
}

#[test]
fn a_position_paid_in_another_currency_is_told_not_guessed() {
    let cross = position("").replace(r#""crossCurrency":false"#, r#""crossCurrency":true"#);
    let odd = position("").replace("NSE_FNO", "NSE_COMM");
    let server = stand_in(&[(200, &format!("[{cross},{odd}]")), (200, "[]")]);
    let book = run(server.dhan().positions(&session())).expect("positions");
    assert!(book.rows.is_empty());
    let fields: Vec<_> = book.unread.iter().map(|unread| unread.field).collect();
    assert_eq!(fields, ["crossCurrency", "exchangeSegment"]);
}

fn order(id: &str, status: &str, more: &str) -> String {
    format!(
        r#"{{"dhanClientId":"1000000001","orderId":"{id}","correlationId":"mine",
        "exchangeOrderId":"5500","orderStatus":"{status}","transactionType":"BUY",
        "exchangeSegment":"NSE_EQ","productType":"INTRADAY","orderType":"STOP_LOSS",
        "validity":"DAY","tradingSymbol":"HDFCBANK","securityId":"1333","quantity":10,
        "disclosedQuantity":0,"price":1501.5,"triggerPrice":1500.05,"legName":null,
        "createTime":"2026-12-29 09:20:33","updateTime":"2026-12-29 09:20:34",
        "omsErrorCode":"0","omsErrorDescription":"RMS:margin","remainingQuantity":6,
        "averageTradedPrice":1499.9,"filledQty":4{more}}}"#
    )
}

#[test]
fn orders_say_what_is_filled_and_what_still_works() {
    let rows = [
        order("1", "PART_TRADED", ""),
        order("2", "CANCELLED", ""),
        order("3", "SOMETHING_NEW", ""),
        order("4", "PENDING", "").replace("STOP_LOSS", "ICEBERG"),
    ]
    .join(",");
    let server = stand_in(&[(200, &format!("[{rows}]"))]);
    let book = run(server.dhan().orders(&session())).expect("orders");
    let [part, gone, odd] = book.rows.as_slice() else {
        panic!("three rows")
    };
    assert_eq!(part.order_id, "1");
    assert_eq!(part.exchange_order_id.as_deref(), Some("5500"));
    assert_eq!(part.instrument, "NSE_EQ|1333");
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
    assert_eq!(part.price, Some(number("1501.5")));
    assert_eq!(part.trigger_price, Some(number("1500.05")));
    assert_eq!(part.average_price, Some(number("1499.9")));
    assert_eq!(part.message.as_deref(), Some("RMS:margin"));
    assert_eq!(part.tag.as_deref(), Some("mine"));
    assert_eq!(part.placed_at.as_deref(), Some("2026-12-29 09:20:33"));
    assert_eq!(gone.pending, number("0"), "nothing of it still works");
    assert_eq!((odd.status, odd.pending), (None, number("6")));
    assert_eq!(odd.broker_status, "SOMETHING_NEW");
    assert_eq!(
        book.unread,
        [Unread {
            row: Some(3),
            field: "orderType"
        }]
    );
    assert!(server.sent()[0].starts_with("GET /v2/orders "));
}

#[test]
fn trades_are_the_days_fills() {
    let fill = r#"[{"dhanClientId":"1000000001","orderId":"112111182045","exchangeOrderId":"15112",
        "exchangeTradeId":"15112100","transactionType":"SELL","exchangeSegment":"NSE_FNO",
        "productType":"MARGIN","orderType":"LIMIT","tradingSymbol":"X","securityId":"43225",
        "tradedQuantity":65,"tradedPrice":3345.8,"createTime":"2026-12-29 11:11:20",
        "updateTime":"2026-12-29 11:11:21","exchangeTime":"2026-12-29 11:11:19"}]"#;
    let server = stand_in(&[(200, fill)]);
    let book = run(server.dhan().trades(&session())).expect("trades");
    let [fill] = book.rows.as_slice() else {
        panic!("one fill")
    };
    assert_eq!(
        (fill.trade_id.as_str(), fill.order_id.as_str()),
        ("15112100", "112111182045")
    );
    assert_eq!((fill.side, fill.product), (Side::Sell, Product::Nrml));
    assert_eq!(
        (fill.quantity, fill.price),
        (number("65"), number("3345.8"))
    );
    assert_eq!(fill.instrument, "NSE_FNO|43225");
    assert_eq!(fill.traded_at.as_deref(), Some("2026-12-29 11:11:19"));
    assert!(server.sent()[0].starts_with("GET /v2/trades "));
}

#[test]
fn each_failure_says_what_to_do_about_it() {
    let read = |status: u16, body: &str| {
        run(stand_in(&[(status, body)]).dhan().funds(&session())).expect_err("refused")
    };
    let broker = ReadError::Broker;
    assert_eq!(read(401, "{}"), ReadError::SignInNeeded);
    assert_eq!(read(400, &error("DH-901")), ReadError::SignInNeeded);
    assert_eq!(read(429, "slow"), ReadError::TooFast);
    assert_eq!(read(400, &error("DH-904")), ReadError::TooFast);
    // Signed in, but the account or its plan does not have this.
    assert_eq!(
        read(403, &error("DH-902")),
        broker(BrokerErrorKind::AuthFailed)
    );
    // The market data calls word a refusal another way.
    let data = |code: &str| format!(r#"{{"data":{{"{code}":"m"}},"status":"failed"}}"#);
    assert_eq!(read(400, &data("806")), broker(BrokerErrorKind::AuthFailed));
    assert_eq!(read(200, &data("807")), ReadError::SignInNeeded);
    assert_eq!(read(400, &data("805")), ReadError::TooFast);
    assert_eq!(
        read(400, &error("DH-907")),
        broker(BrokerErrorKind::DataError)
    );
    assert_eq!(read(500, "<html>"), broker(BrokerErrorKind::BrokerInternal));
    assert_eq!(
        read(400, &error("DH-999")),
        broker(BrokerErrorKind::Unclassified)
    );
    assert_eq!(read(200, "<html>"), ReadError::Unreadable);
    assert_eq!(read(200, "[]"), ReadError::Unreadable);
    assert_eq!(
        run(nobody().funds(&session())).err(),
        Some(ReadError::NoAnswer)
    );
}

// ----------------------------------------------- what an order's checks read

#[test]
fn prices_are_asked_together_by_segment() {
    let answer = r#"{"data":{"NSE_EQ":{"1333":{"last_price":1642.35}},
        "NSE_FNO":{"43225":{"last_price":0}}},"status":"success"}"#;
    let server = stand_in(&[(200, answer)]);
    let keys = ["NSE_EQ|1333", "NSE_FNO|43225", "NSE_EQ|999", "NSE_EQ|1333"].map(ToOwned::to_owned);
    let prices = run(server.dhan().prices(&session(), &keys)).expect("prices");
    assert_eq!(prices.len(), 1, "no trade is no price");
    assert_eq!(prices["NSE_EQ|1333"].last, number("1642.35"));
    // Dhan does not say which day its `close` is of.
    assert_eq!(prices["NSE_EQ|1333"].previous_close, None);
    let sent = &server.sent()[0];
    assert!(sent.starts_with("POST /v2/marketfeed/ltp "), "{sent}");
    assert!(
        sent.ends_with(r#"{"NSE_EQ":[999,1333],"NSE_FNO":[43225]}"#),
        "{sent}"
    );

    let other = ["NSE_EQ|INE040A01034".to_owned()];
    let refused = run(nobody().prices(&session(), &other));
    assert_eq!(refused, Err(ReadError::Unsupported));
    assert!(
        run(nobody().prices(&session(), &[]))
            .expect("none")
            .is_empty()
    );
}

fn asked(instrument: &str, price: Option<&str>) -> MarginFor {
    MarginFor {
        instrument: instrument.to_owned(),
        side: Side::Sell,
        product: Product::Nrml,
        units: 65,
        price: price.map(number),
    }
}

#[test]
fn margin_is_asked_for_the_very_order() {
    let answer = r#"{"totalMargin":155321.45,"spanMargin":1.0,"brokerage":20.0,"leverage":"4.0"}"#;
    let server = stand_in(&[(200, answer), (200, answer)]);
    let account = server.dhan();
    let margin = run(account.margin(&session(), &asked("NSE_FNO|43225", Some("120.05"))));
    assert_eq!(margin, Ok(number("155321.45")));
    let sent = &server.sent()[0];
    assert!(sent.starts_with("POST /v2/margincalculator "), "{sent}");
    let body: serde_json::Value =
        serde_json::from_str(sent.split_once("\r\n\r\n").expect("body").1).expect("json");
    let whole = serde_json::json!({"dhanClientId":"1000000001","exchangeSegment":"NSE_FNO",
        "transactionType":"SELL","quantity":65,"productType":"MARGIN","securityId":"43225",
        "price":120.05});
    assert_eq!(body, whole);
    // Dhan does not need the price of an order at the market.
    run(account.margin(&session(), &asked("NSE_FNO|43225", None))).expect("margin");
    assert!(!server.sent()[1].contains("price"));
}

#[test]
fn what_dhan_does_not_say_is_said_not_guessed() {
    let account = nobody();
    // Whether a commodity's quantity is lots or units.
    let gold = run(account.margin(&session(), &asked("MCX_COMM|443", Some("1"))));
    assert_eq!(gold, Err(ReadError::Unsupported));
    let greeks = run(account.greeks(&session(), &["NSE_FNO|43225".to_owned()]));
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
fn a_baskets_margin_is_asked_of_dhan_in_one_question() {
    let server = stand_in(&[
        (200, r#"{"clientId":"1000000001","totalMargin":42000.25}"#),
        (200, r#"{"total_margin":"42000.25","hedge_benefit":"9"}"#),
        (200, r#"{"clientId":"1000000001"}"#),
        (200, r#"{"totalMargin":1,"total_margin":2}"#),
    ]);
    let account = server.dhan();
    let basket = [
        asked("NSE_FNO|43225", Some("120.05")),
        asked("NSE_FNO|43226", None),
    ];
    let found = Ok(BasketMargin {
        together: number("42000.25"),
        apart: None,
    });
    // As Dhan's pages write the answer, and as its own SDK reads it.
    assert_eq!(run(account.basket_margin(&session(), &basket)), found);
    assert_eq!(run(account.basket_margin(&session(), &basket)), found);
    for why in ["neither figure", "two that differ"] {
        let answer = run(account.basket_margin(&session(), &basket));
        assert_eq!(answer, Err(ReadError::Unreadable), "{why}");
    }
    let sent = &server.sent()[0];
    assert!(
        sent.starts_with("POST /v2/margincalculator/multi "),
        "{sent}"
    );
    let body: serde_json::Value =
        serde_json::from_str(sent.split_once("\r\n\r\n").expect("body").1).expect("json");
    assert_eq!(
        body,
        serde_json::json!({"dhanClientId": "1000000001", "includePosition": false,
        "includeOrder": false, "scripList": [
            {"exchangeSegment": "NSE_FNO", "transactionType": "SELL", "quantity": 65,
                "productType": "MARGIN", "securityId": "43225", "price": 120.05},
            {"exchangeSegment": "NSE_FNO", "transactionType": "SELL", "quantity": 65,
                "productType": "MARGIN", "securityId": "43226"},
        ]})
    );
    let gold = [asked("MCX_COMM|443", None)];
    let refused = run(nobody().basket_margin(&session(), &gold));
    assert_eq!(refused, Err(ReadError::Unsupported));
    assert_eq!(account.most_in_basket(), 10);
}
