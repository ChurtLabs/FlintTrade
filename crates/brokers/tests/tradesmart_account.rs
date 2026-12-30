//! TradeSmart sign-in and account reads against a stand-in server on
//! loopback: what the official SDK sends for us, and what each answer means.
//! Every token, key and account here is made up; the answers have the shapes
//! of TradeSmart's API V2.

mod support;

use flinttrade_brokers::account::{AccountReads, MarginFor, OrderReads, ReadError};
use flinttrade_brokers::signin::{BrokerSignIn, Given, Secret, SignInError, Step};
use flinttrade_brokers::tradesmart::TradeSmartAccount;
use flinttrade_brokers::{AccessToken, BrokerSession};
use flinttrade_core::accounts::book::Unread;
use flinttrade_core::brokers::{Broker, BrokerErrorKind, OrderStatus, Validity};
use flinttrade_core::codes::{Exchange, OrderType, Product, Side};
use support::{StandIn, number, run, stand_in};
use time::OffsetDateTime;
use time::macros::datetime;

const REDIRECT: &str = "http://127.0.0.1:5100/api/v1/native/oauth/callback";
const NOW: OffsetDateTime = datetime!(2026-12-29 10:00 +5:30);
const NO_DATA: &str = r#"{"stat":"Not_Ok","emsg":"Error Occurred : 5 \"no data\""}"#;

impl StandIn {
    fn tradesmart(&self) -> TradeSmartAccount {
        TradeSmartAccount::new(&self.base)
    }
}

fn app() -> Given {
    [("api_key", "app key"), ("api_secret", "appsecret")]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), Secret::new(value.to_owned())))
        .collect()
}

fn returned(code: &str) -> Vec<(String, String)> {
    vec![("code".to_owned(), code.to_owned())]
}

fn session() -> BrokerSession {
    BrokerSession {
        user_id: "TS1234".to_owned(),
        token: AccessToken::new("made-up-token".to_owned()),
        read_only: false,
        expires_at: datetime!(2026-12-30 06:00 +5:30),
    }
}

// ---------------------------------------------------------------- sign-in

#[test]
fn the_page_is_tradesmarts_own_and_cannot_bring_a_state_back() {
    let account = TradeSmartAccount::default();
    assert_eq!(account.broker(), Broker::TradeSmart);
    assert!(!account.returns_state());
    let step = run(account.begin("browser", &app(), REDIRECT, "abc", NOW)).expect("page");
    let Step::Open { url } = step else {
        panic!("a page")
    };
    assert_eq!(
        url,
        "https://v2api.tradesmartonline.in/OAuthlogin/authorize/oauth?client_id=app%20key"
    );
}

#[test]
fn a_page_needs_the_secret_and_a_known_way() {
    let account = TradeSmartAccount::default();
    let mut given = app();
    given.remove("api_secret");
    assert_eq!(
        run(account.begin("browser", &given, REDIRECT, "abc", NOW)).err(),
        Some(SignInError::Missing("api_secret"))
    );
    assert_eq!(
        run(account.begin("token", &app(), REDIRECT, "abc", NOW)).err(),
        Some(SignInError::UnknownWay)
    );
}

#[test]
fn a_code_is_exchanged_for_a_session_that_ends_at_six() {
    let broker = stand_in(&[(
        200,
        r#"{"stat":"Ok","access_token":"day-token","uid":"TS1234","actid":"TS1234"}"#,
    )]);
    let account = broker.tradesmart();
    let session = run(account.finish("browser", &app(), REDIRECT, &returned("one-use"), NOW))
        .expect("session");
    assert_eq!(session.user_id, "TS1234");
    assert_eq!(session.token.expose_secret(), "day-token");
    assert!(!session.read_only);
    assert_eq!(session.expires_at, datetime!(2026-12-30 06:00 +5:30));
    let sent = broker.sent();
    assert!(sent[0].starts_with("POST /GenAcsTok "), "{}", sent[0]);
    assert!(sent[0].contains("one-use"));
    assert!(!sent[0].contains("appsecret"), "only its checksum is sent");
}

#[test]
fn coming_back_without_a_code_is_a_cancelled_sign_in() {
    let account = TradeSmartAccount::default();
    assert_eq!(
        run(account.finish("browser", &app(), REDIRECT, &[], NOW)).err(),
        Some(SignInError::Cancelled)
    );
}

#[test]
fn only_an_answer_that_says_no_is_a_refusal() {
    let finish = |status, body| {
        let broker = stand_in(&[(status, body)]);
        let account = broker.tradesmart();
        run(account.finish("browser", &app(), REDIRECT, &returned("one-use"), NOW)).err()
    };
    let refused = finish(200, r#"{"stat":"Not_Ok","emsg":"Invalid code"}"#);
    assert!(refused.is_some_and(|why| why.is_refusal()));
    for (status, body) in [
        (502, "<html>"),
        (502, r#"{"stat":"Not_Ok","emsg":"gateway"}"#),
        (200, r#"{"stat":"Ok","uid":"TS1234"}"#),
        (200, r#"{"stat":"Ok","access_token":"day-token"}"#),
    ] {
        assert_eq!(finish(status, body), Some(SignInError::Unknown), "{body}");
    }
}

// ---------------------------------------------------------------- the account

#[test]
fn funds_add_up_what_tradesmart_keeps_apart() {
    let broker = stand_in(&[(
        200,
        r#"{"stat":"Ok","cash":"100000.50","payin":"5000","payout":"2000","brkcollamt":"40000",
            "unclearedcash":"700","marginused":"30000.25"}"#,
    )]);
    let funds = run(broker.tradesmart().funds(&session())).expect("funds");
    assert_eq!(funds.available, number("113000.25"));
    assert_eq!(funds.cash, Some(number("100000.50")));
    assert_eq!(funds.opening, Some(number("100000.50")));
    assert_eq!(funds.pledged, None);
    assert_eq!(funds.margin_from_pledge, Some(number("40000")));
    assert_eq!(funds.used, Some(number("30000.25")));
    assert_eq!(funds.added, Some(number("5000")));
    assert_eq!(funds.withdrawn, Some(number("2000")));
    let sent = broker.sent();
    assert!(sent[0].starts_with("POST /Limits "), "{}", sent[0]);
    assert!(
        sent[0]
            .to_lowercase()
            .contains("authorization: bearer made-up-token")
    );
    assert!(sent[0].contains("TS1234"));
}

#[test]
fn funds_without_cash_are_not_guessed() {
    for body in [
        r#"{"stat":"Ok"}"#,
        r#"{"stat":"Ok","cash":"1","payin":"much"}"#,
    ] {
        let broker = stand_in(&[(200, body)]);
        let funds = run(broker.tradesmart().funds(&session()));
        assert_eq!(funds.err(), Some(ReadError::Unreadable), "{body}");
    }
}

#[test]
fn a_holding_counts_every_pile_its_shares_are_in() {
    let broker = stand_in(&[(
        200,
        r#"[{"stat":"Ok","exch_tsym":[
              {"exch":"BSE","token":"500112","tsym":"SBIN"},
              {"exch":"NSE","token":"3045","tsym":"SBIN-EQ","isin":"INE062A01020"}],
             "holdqty":"10","btstqty":"3","brkcolqty":"20","unplgdqty":"1","benqty":"2",
             "npoadqty":"4","dpqty":"4","usedqty":"5","upldprc":"512.35"}]"#,
    )]);
    let book = run(broker.tradesmart().holdings(&session())).expect("book");
    assert!(book.is_whole());
    let row = &book.rows[0];
    assert_eq!((row.symbol.as_str(), row.exchange), ("SBIN", Exchange::Nse));
    assert_eq!(row.instrument, "NSE|3045");
    assert_eq!(row.isin.as_deref(), Some("INE062A01020"));
    assert_eq!(row.quantity, number("40"));
    assert_eq!(row.awaiting_delivery, number("3"));
    assert_eq!(row.pledged, number("20"));
    assert_eq!(row.used, number("5"));
    assert_eq!(row.average_price, Some(number("512.35")));
}

#[test]
fn an_account_that_holds_nothing_has_an_empty_whole_book() {
    let broker = stand_in(&[(200, NO_DATA), (200, NO_DATA), (200, NO_DATA)]);
    let account = broker.tradesmart();
    let holdings = run(account.holdings(&session())).expect("holdings");
    assert!(holdings.rows.is_empty() && holdings.is_whole());
    let positions = run(account.positions(&session())).expect("positions");
    assert!(positions.rows.is_empty() && positions.is_whole());
}

const POSITIONS: &str = r#"[
    {"stat":"Ok","exch":"NFO","tsym":"NIFTY26JAN27C26000","token":"43210","prd":"M","netqty":"-65",
     "cfbuyqty":"0","cfsellqty":"65","netavgprc":"120.50","lp":"118.25","mult":"1","prcftr":"1.000000",
     "rpnl":"-10.00","urmtom":"146.25"},
    {"stat":"Ok","exch":"NSE","tsym":"SBIN-EQ","token":"3045","prd":"I","netqty":"0","rpnl":"55.00"}]"#;

#[test]
fn a_position_keeps_its_sign_and_what_was_carried() {
    let broker = stand_in(&[(200, POSITIONS), (200, NO_DATA)]);
    let book = run(broker.tradesmart().positions(&session())).expect("book");
    assert!(book.is_whole());
    let [short, closed] = book.rows.as_slice() else {
        panic!("two rows")
    };
    assert_eq!(short.instrument, "NFO|43210");
    assert_eq!(short.product, Product::Nrml);
    assert_eq!(short.quantity, number("-65"));
    assert_eq!(short.overnight, Some(number("-65")));
    assert_eq!(short.average_price, Some(number("120.50")));
    assert_eq!(short.realised, Some(number("-10")));
    assert_eq!(short.unrealised, Some(number("146.25")));
    assert_eq!(short.pnl, Some(number("136.25")));
    // An open profit TradeSmart did not give is not worked out here.
    assert_eq!((closed.unrealised, closed.pnl), (None, None));
    let sent = broker.sent();
    assert!(sent[1].starts_with("POST /Holdings "), "{}", sent[1]);
}

#[test]
fn margin_funded_shares_are_positions_and_their_absence_is_said() {
    let funded = r#"[{"stat":"Ok","exch_tsym":[{"exch":"NSE","token":"3045","tsym":"SBIN-EQ"}],
        "holdqty":"7","upldprc":"500"}]"#;
    let broker = stand_in(&[(200, NO_DATA), (200, funded)]);
    let book = run(broker.tradesmart().positions(&session())).expect("book");
    assert!(book.is_whole());
    assert_eq!(book.rows[0].product, Product::Mtf);
    assert_eq!(book.rows[0].quantity, number("7"));

    let refused = r#"{"stat":"Not_Ok","emsg":"Invalid input"}"#;
    let broker = stand_in(&[(200, NO_DATA), (200, refused)]);
    let book = run(broker.tradesmart().positions(&session())).expect("book");
    assert_eq!(
        book.unread,
        [Unread {
            row: None,
            field: "mtf_positions"
        }]
    );
}

#[test]
fn an_order_reads_whole_and_an_unknown_status_is_kept() {
    let broker = stand_in(&[(
        200,
        r#"[{"stat":"Ok","norenordno":"26122900001","exch":"NSE","tsym":"SBIN-EQ","token":"3045",
             "trantype":"B","prd":"C","prctyp":"SL-LMT","ret":"DAY","qty":"10","fillshares":"4",
             "prc":"500.05","trgprc":"499.95","avgprc":"500.00","status":"OPEN","remarks":"ft-1",
             "exchordid":"11","norentm":"10:15:00 29-12-2026"},
            {"stat":"Ok","norenordno":"26122900002","exch":"NSE","tsym":"SBIN-EQ","token":"3045",
             "trantype":"S","prd":"I","prctyp":"MKT","ret":"EOS","qty":"5","status":"REJECTED",
             "rejreason":"Insufficient funds"},
            {"stat":"Ok","norenordno":"26122900003","exch":"NSE","tsym":"SBIN-EQ","token":"3045",
             "trantype":"S","prd":"I","prctyp":"MKT","ret":"DAY","qty":"5","status":"HELD_BACK"}]"#,
    )]);
    let book = run(broker.tradesmart().orders(&session())).expect("book");
    let [part, no, odd] = book.rows.as_slice() else {
        panic!("three rows: {:?}", book.unread)
    };
    assert_eq!(part.order_id, "26122900001");
    assert_eq!((part.side, part.product), (Side::Buy, Product::Cnc));
    assert_eq!(part.order_type, OrderType::StopLimit);
    assert_eq!(part.validity, Some(Validity::Day));
    assert_eq!(part.status, Some(OrderStatus::PartiallyFilled));
    assert_eq!((part.filled, part.pending), (number("4"), number("6")));
    assert_eq!(part.trigger_price, Some(number("499.95")));
    assert_eq!(part.tag.as_deref(), Some("ft-1"));
    assert_eq!(no.status, Some(OrderStatus::Rejected));
    assert_eq!(no.pending, number("0"));
    assert_eq!(no.validity, None);
    assert_eq!(no.message.as_deref(), Some("Insufficient funds"));
    assert_eq!((odd.status, odd.pending), (None, number("5")));
    assert_eq!(odd.broker_status, "HELD_BACK");
}

#[test]
fn a_fill_is_one_trade_and_a_bad_row_is_named() {
    let broker = stand_in(&[(
        200,
        r#"[{"stat":"Ok","norenordno":"1","flid":"900","exch":"NSE","tsym":"SBIN-EQ","token":"3045",
             "trantype":"B","prd":"C","qty":"10","fillshares":"10","flqty":"4","flprc":"500.05",
             "fltm":"29-12-2026 10:15:00"},
            {"stat":"Ok","norenordno":"2","flid":"901","exch":"NSE","tsym":"SBIN-EQ","token":"3045",
             "trantype":"B","prd":"C","flqty":"many","flprc":"500.05"}]"#,
    )]);
    let book = run(broker.tradesmart().trades(&session())).expect("book");
    assert_eq!(book.rows.len(), 1);
    assert_eq!(book.rows[0].trade_id, "900");
    assert_eq!(book.rows[0].quantity, number("4"));
    assert_eq!(book.rows[0].price, number("500.05"));
    assert_eq!(
        book.unread,
        [Unread {
            row: Some(1),
            field: "flqty"
        }]
    );
}

#[test]
fn each_failure_is_told_apart() {
    for (status, body, why) in [
        (
            200,
            r#"{"stat":"Not_Ok","emsg":"Session Expired : Invalid Session Key"}"#,
            ReadError::SignInNeeded,
        ),
        (401, "{}", ReadError::SignInNeeded),
        (429, "{}", ReadError::TooFast),
        (
            503,
            "{}",
            ReadError::Broker(BrokerErrorKind::BrokerInternal),
        ),
        (
            200,
            r#"{"stat":"Not_Ok","emsg":"Invalid input"}"#,
            ReadError::Broker(BrokerErrorKind::Unclassified),
        ),
    ] {
        let broker = stand_in(&[(status, body)]);
        let answer = run(broker.tradesmart().funds(&session()));
        assert_eq!(answer.err(), Some(why), "{status} {body}");
        assert_eq!(broker.sent().len(), 1, "asked once");
    }
    let gone = TradeSmartAccount::new("http://127.0.0.1:9");
    assert_eq!(run(gone.funds(&session())).err(), Some(ReadError::NoAnswer));
}

// ---------------------------------------------------------------- an order's checks

const QUOTE: &str = r#"{"stat":"Ok","exch":"NFO","tsym":"NIFTY26JAN27C26000","token":"43210","lp":"118.25","c":"121.00"}"#;

#[test]
fn a_price_comes_with_the_previous_close() {
    let broker = stand_in(&[(200, QUOTE)]);
    let key = "NFO|43210".to_owned();
    let prices = run(broker
        .tradesmart()
        .prices(&session(), std::slice::from_ref(&key)))
    .expect("prices");
    assert_eq!(prices[&key].last, number("118.25"));
    assert_eq!(prices[&key].previous_close, Some(number("121")));
}

#[test]
fn a_margin_question_names_the_contract_tradesmart_named() {
    let margin = r#"{"stat":"Ok","ordermargin":"98765.43","cash":"1","marginused":"2"}"#;
    let broker = stand_in(&[(200, QUOTE), (200, margin)]);
    let order = MarginFor {
        instrument: "NFO|43210".to_owned(),
        side: Side::Sell,
        product: Product::Nrml,
        units: 65,
        price: Some(number("118.05")),
    };
    let asked = run(broker.tradesmart().margin(&session(), &order)).expect("margin");
    assert_eq!(asked, number("98765.43"));
    let sent = broker.sent();
    assert!(sent[1].starts_with("POST /GetOrderMargin "), "{}", sent[1]);
    for part in ["NIFTY26JAN27C26000", "118.05", "65", r#""trantype":"S""#] {
        assert!(sent[1].contains(part), "{part}: {}", sent[1]);
    }
}

#[test]
fn a_margin_that_is_missing_is_not_zero() {
    let broker = stand_in(&[(200, QUOTE), (200, r#"{"stat":"Ok","remarks":"?"}"#)]);
    let order = MarginFor {
        instrument: "NFO|43210".to_owned(),
        side: Side::Buy,
        product: Product::Nrml,
        units: 65,
        price: None,
    };
    let asked = run(broker.tradesmart().margin(&session(), &order));
    assert_eq!(asked.err(), Some(ReadError::Unreadable));
    // A price of nothing would make a bought option look free.
    assert!(broker.sent()[1].contains("118.25"));
}

#[test]
fn greeks_are_not_tradesmarts_to_give() {
    let account = TradeSmartAccount::default();
    assert!(run(account.greeks(&session(), &[])).is_ok());
    assert_eq!(
        run(account.greeks(&session(), &["NFO|43210".to_owned()])).err(),
        Some(ReadError::Unsupported)
    );
}
