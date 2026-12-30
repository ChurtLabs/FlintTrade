//! INDmoney sign-in and account reads against a stand-in server on loopback:
//! what is sent, and what each answer means. Every token and account here is
//! made up; the answers have the shapes of the INDstocks API documentation.

mod support;

use flinttrade_brokers::account::{AccountReads, MarginFor, MarketReads, OrderReads, ReadError};
use flinttrade_brokers::indmoney::IndMoneyAccount;
use flinttrade_brokers::signin::{BrokerSignIn, Given, Secret, SignInError, Step};
use flinttrade_brokers::{AccessToken, BrokerSession};
use flinttrade_core::accounts::book::{Book, Unread};
use flinttrade_core::brokers::{Broker, BrokerErrorKind, OrderStatus, Validity};
use flinttrade_core::codes::{Exchange, OrderType, Product, Side};
use serde_json::{Value, json};
use support::{StandIn, number, run, stand_in};
use time::OffsetDateTime;
use time::macros::{date, datetime};

const NOW: OffsetDateTime = datetime!(2026-12-29 10:00 +5:30);
const PROFILE: &str = r#"{"status":"success","data":{"user_id":"1234567","first_name":"John",
    "is_nse_onboarded":true,"ucc":"1ABCDE2N7X","is_ddpi_active":true}}"#;
const CODES: &[(&str, &str)] = &[
    ("client_id", "client-1"),
    ("mpin", "2468"),
    ("totp", "123456"),
];

impl StandIn {
    fn indmoney(&self) -> IndMoneyAccount {
        IndMoneyAccount::new(&self.base, &self.base).expect("client")
    }
}

fn nobody() -> IndMoneyAccount {
    IndMoneyAccount::new("http://127.0.0.1:9", "http://127.0.0.1:9").expect("client")
}

fn given(fields: &[(&str, &str)]) -> Given {
    fields
        .iter()
        .map(|(name, value)| ((*name).to_owned(), Secret::new((*value).to_owned())))
        .collect()
}

fn session() -> BrokerSession {
    BrokerSession {
        user_id: "1234567".to_owned(),
        token: AccessToken::new("day-token".to_owned()),
        read_only: false,
        expires_at: datetime!(2026-12-30 07:00 +5:30),
    }
}

fn sign_in(
    account: &IndMoneyAccount,
    way: &str,
    fields: &[(&str, &str)],
    now: OffsetDateTime,
) -> Result<BrokerSession, SignInError> {
    match run(account.begin(way, &given(fields), "", "", now))? {
        Step::Done(session) => Ok(session),
        Step::Open { .. } => panic!("INDmoney has no page"),
    }
}

fn refused(code: &str) -> SignInError {
    SignInError::Refused {
        broker_code: code.to_owned(),
    }
}

fn good(data: &Value) -> String {
    json!({"status": "success", "data": data}).to_string()
}

fn failure(kind: &str, message: &str) -> String {
    json!({"status": "error", "message": message, "error_type": kind}).to_string()
}

fn minted(ends: OffsetDateTime) -> String {
    json!({"token": "day-token", "expires_in": ends.unix_timestamp()}).to_string()
}

/// The body of a request the stand-in was sent.
fn body(sent: &str) -> Value {
    let (_, body) = sent.split_once("\r\n\r\n").expect("a body");
    serde_json::from_str(body).expect("JSON")
}

/// `row` with the fields of `more` in place of its own.
fn with(mut row: Value, more: &Value) -> Value {
    for (name, value) in more.as_object().expect("fields") {
        row[name] = value.clone();
    }
    row
}

fn unread<T>(book: &Book<T>) -> Vec<(Option<usize>, &'static str)> {
    book.unread.iter().map(|row| (row.row, row.field)).collect()
}

// ---------------------------------------------------------------- sign-in

#[test]
fn a_one_time_code_gets_the_days_token() {
    let ends = datetime!(2026-12-30 07:00 +5:30);
    let server = stand_in(&[(200, &minted(ends)), (200, PROFILE)]);
    let account = server.indmoney();
    assert_eq!(account.broker(), Broker::IndMoney);
    let session = sign_in(&account, "totp", CODES, NOW).expect("session");
    assert_eq!(session.user_id, "1234567");
    assert_eq!(session.token.expose_secret(), "day-token");
    assert_eq!(session.expires_at, ends);
    assert!(!session.read_only);

    let sent = server.sent();
    assert!(sent[0].starts_with("POST /generate/token "), "{sent:?}");
    let head = sent[0].to_ascii_lowercase();
    assert!(head.contains("x-api-key: client-1\r\n"), "{head}");
    assert!(!head.contains("authorization:"), "{head}");
    assert_eq!(body(&sent[0]), json!({"mpin": "2468", "totp": "123456"}));
    assert!(sent[1].starts_with("GET /user/profile "), "{sent:?}");
    let head = sent[1].to_ascii_lowercase();
    // The token alone, with no word before it.
    assert!(head.contains("authorization: day-token\r\n"), "{head}");
    assert!(!head.contains("x-api-key"), "{head}");
}

#[test]
fn neither_the_pin_nor_the_code_is_kept() {
    let account = nobody();
    let once: Vec<_> = account
        .ways()
        .iter()
        .flat_map(|way| way.fields)
        .filter(|field| field.once)
        .map(|field| field.name)
        .collect();
    assert_eq!(once, ["mpin", "totp"]);
    let shown: Vec<_> = account
        .ways()
        .iter()
        .flat_map(|way| way.fields)
        .filter(|field| !field.hidden)
        .map(|field| field.name)
        .collect();
    assert_eq!(shown, ["client_id"]);
}

#[test]
fn a_token_ends_when_indmoney_says_and_at_seven_when_it_makes_no_sense() {
    let ends = |said: OffsetDateTime, now| {
        let server = stand_in(&[(200, &minted(said)), (200, PROFILE)]);
        sign_in(&server.indmoney(), "totp", CODES, now)
            .expect("session")
            .expires_at
    };
    // Made after three in the morning, it lasts until the next day.
    let night = datetime!(2026-12-29 04:00 +5:30);
    let next_day = datetime!(2026-12-30 07:00 +5:30);
    assert_eq!(ends(next_day, night), next_day);
    let today = datetime!(2026-12-29 07:00 +5:30);
    assert_eq!(ends(datetime!(1970-01-02 00:00 UTC), night), today, "past");
    assert_eq!(ends(datetime!(2027-06-01 00:00 UTC), night), today, "late");
}

#[test]
fn a_pasted_token_is_whose_indmoney_says_and_ends_at_seven() {
    let paste = |status: u16, body: &str, now| {
        let server = stand_in(&[(status, body)]);
        let fields = [("access_token", "day-token")];
        sign_in(&server.indmoney(), "token", &fields, now)
    };
    let session = paste(200, PROFILE, NOW).expect("session");
    assert_eq!(session.user_id, "1234567");
    assert_eq!(session.expires_at, datetime!(2026-12-30 07:00 +5:30));
    let early = datetime!(2026-12-29 06:59 +5:30);
    let session = paste(200, PROFILE, early).expect("session");
    assert_eq!(session.expires_at, datetime!(2026-12-29 07:00 +5:30));

    let ended = failure("TokenException", "Token expired");
    assert_eq!(paste(403, &ended, NOW).err(), Some(SignInError::BadToken));
    assert_eq!(paste(401, "{}", NOW).err(), Some(SignInError::BadToken));
    let nameless = good(&json!({"ucc": "1ABCDE2N7X"}));
    assert_eq!(
        paste(200, &nameless, NOW).err(),
        Some(refused("unreadable"))
    );
    let down = failure("InternalServerException", "x");
    assert_eq!(
        paste(512, &down, NOW).err(),
        Some(refused("InternalServerException"))
    );
    let lost = sign_in(&nobody(), "token", &[("access_token", "t")], NOW);
    assert_eq!(lost.err(), Some(refused("no_answer")));
}

#[test]
fn a_lost_sign_in_is_unknown_and_a_refused_one_is_refused() {
    let mint = |answers: &[(u16, &str)]| {
        sign_in(&stand_in(answers).indmoney(), "totp", CODES, NOW).expect_err("none")
    };
    let wrong = r#"{"message":"Invalid TOTP code."}"#;
    assert_eq!(mint(&[(400, wrong)]), refused("400"));
    assert_eq!(mint(&[(403, wrong)]), refused("403"));
    assert_eq!(mint(&[(429, "{}")]), refused("429"));
    for unclear in [(500, "{}"), (408, "{}"), (200, "<html>"), (200, "{}")] {
        assert_eq!(mint(&[unclear]), SignInError::Unknown, "{unclear:?}");
    }
    // INDmoney made a token, and did not say whose it is.
    let token = minted(datetime!(2026-12-30 07:00 +5:30));
    assert_eq!(mint(&[(200, &token), (500, "{}")]), SignInError::Unknown);
    let lost = sign_in(&nobody(), "totp", CODES, NOW);
    assert_eq!(lost.err(), Some(SignInError::Unknown));
}

#[test]
fn nothing_is_asked_without_every_field() {
    let begin = |way: &str, fields: &[(&str, &str)]| {
        sign_in(&nobody(), way, fields, NOW).expect_err("none")
    };
    assert_eq!(
        begin("totp", &CODES[1..]),
        SignInError::Missing("client_id")
    );
    assert_eq!(begin("totp", &CODES[..1]), SignInError::Missing("mpin"));
    assert_eq!(begin("totp", &CODES[..2]), SignInError::Missing("totp"));
    assert_eq!(begin("token", &[]), SignInError::Missing("access_token"));
    assert_eq!(begin("browser", CODES), SignInError::UnknownWay);
    let back = run(nobody().finish("totp", &given(CODES), "", &[], NOW));
    assert_eq!(back.err(), Some(SignInError::UnknownWay));
}

#[test]
fn nothing_secret_is_ever_printed() {
    let printed = format!("{:?} {:?} {:?}", nobody(), session(), given(CODES));
    assert!(!printed.contains("2468"), "a secret was printed");
    assert!(!printed.contains("day-token"), "a secret was printed");
}

// ------------------------------------------------------------------ reads

#[test]
fn funds_are_what_a_future_could_use() {
    let answer = good(&json!({
        "sod_balance": 4996.47, "pledge_received": 0, "pledge_remained": 0,
        "detailed_avl_balance": {
            "option_sell": 2980.41, "future": 2980.40, "option_buy": 4449.65,
            "comm_option_buy": 2980.42, "eq_mis": 2980.43, "eq_cnc": 2980.44, "eq_mtf": 2980.45,
        },
        "withdrawal_balance": 2983.47, "funds_added": 100.5, "funds_withdrawn": 25,
        "realized_pnl": -751.92, "unrealized_pnl": 62.15,
    }));
    let half = good(&json!({"sod_balance": 1, "withdrawal_balance": 1}));
    let server = stand_in(&[(200, &answer), (200, &half)]);
    let account = server.indmoney();
    let funds = run(account.funds(&session())).expect("funds");
    assert_eq!(funds.available, number("2980.40"));
    assert_eq!(funds.opening, Some(number("4996.47")));
    assert_eq!(funds.added, Some(number("100.5")));
    assert_eq!(funds.withdrawn, Some(number("25")));
    assert_eq!(
        (funds.cash, funds.pledged, funds.used),
        (None, None, None),
        "INDmoney does not say"
    );
    assert!(server.sent()[0].starts_with("GET /funds "));
    let half = run(account.funds(&session()));
    assert_eq!(half.err(), Some(ReadError::Unreadable), "never zero");
}

#[test]
fn holdings_keep_what_is_pledged_used_and_on_its_way() {
    let cupid = json!({
        "security_id": "18520", "symbol": "CUPID", "isin": "INE509F01029", "total_qty": 10,
        "used_qty": 2, "collateral_qty": 4, "avg_price": 217.3, "t1_qty": 1,
        "t1_avg_price": 217.3, "dp_qty": 9, "dp_avg_price": 217.3,
    });
    let answer = good(&json!([cupid, {"security_id": "1", "symbol": "TCS"}]));
    let server = stand_in(&[(200, &answer)]);
    let book = run(server.indmoney().holdings(&session())).expect("holdings");
    let [held] = book.rows.as_slice() else {
        panic!("one row")
    };
    assert_eq!(
        (held.symbol.as_str(), held.exchange),
        ("CUPID", Exchange::Nse)
    );
    assert_eq!(held.instrument, "NSE_18520");
    assert_eq!(held.isin.as_deref(), Some("INE509F01029"));
    assert_eq!(held.quantity, number("10"));
    assert_eq!(held.awaiting_delivery, number("1"));
    assert_eq!(held.used, number("2"));
    assert_eq!(held.pledged, number("4"));
    assert_eq!(held.average_price, Some(number("217.3")));
    assert_eq!((held.last_price, held.pnl), (None, None));
    assert_eq!(
        book.unread,
        [Unread {
            row: Some(1),
            field: "total_qty"
        }]
    );
    assert!(server.sent()[0].starts_with("GET /portfolio/holdings "));
}

fn option(more: &Value) -> Value {
    let row = json!({
        "position_id": "535654528", "security_id": "823580", "symbol": "SENSEX",
        "segment": "DERIVATIVE", "product": "MARGIN", "exchange": "", "drv_instrument": "OPTIDX",
        "drv_expiry_date": "07/16/2026 14:00", "drv_option_type": "CE", "drv_strike_price": 82000,
        "net_qty": -20, "avg_price": 1.2, "buy_qty": 20, "buy_avg": 1.25, "sell_qty": 40,
        "sell_avg": 1.2, "realized_profit": -1.0, "day_buy_qty": 20, "day_buy_val": 25,
        "day_sell_qty": null, "day_sell_val": null, "cf_buy_qty": null, "cf_buy_val": null,
        "cf_sell_qty": 40, "cf_sell_val": 48,
    });
    with(row, more)
}

fn share(more: &Value) -> Value {
    let row = json!({
        "position_id": "86016462", "security_id": "1521", "symbol": "INDIAGLYCO",
        "segment": "EQUITY", "product": "INTRADAY", "exchange": "NSE", "isin": "INE560A01023",
        "net_qty": 5, "avg_price": 1146.85, "buy_qty": 5, "sell_qty": 0,
        "realized_profit": 0, "cf_buy_qty": null, "cf_sell_qty": null,
    });
    with(row, more)
}

fn positions(rows: &[Value]) -> Book<flinttrade_core::accounts::book::Position> {
    let server = stand_in(&[(200, &good(&json!(rows)))]);
    let book = run(server.indmoney().positions(&session())).expect("positions");
    // Every segment comes with one question.
    assert!(server.sent()[0].starts_with("GET /portfolio/positions "));
    book
}

#[test]
fn positions_of_every_segment_come_at_once() {
    let gold = json!({
        "security_id": "495214", "symbol": "GOLDM", "segment": "COMMODITY", "exchange": "MCX",
        "drv_instrument": "FUTCOM", "drv_expiry_date": "02/05/2027 23:30", "net_qty": 10,
        "buy_qty": 10, "sell_qty": 0, "drv_option_type": null, "drv_strike_price": null,
    });
    let book = positions(&[share(&json!({})), option(&json!({})), option(&gold)]);
    assert!(book.is_whole(), "{:?}", book.unread);
    let [held, short, gold] = book.rows.as_slice() else {
        panic!("three rows")
    };
    assert_eq!((held.exchange, held.product), (Exchange::Nse, Product::Mis));
    assert_eq!(
        (held.instrument.as_str(), held.symbol.as_str()),
        ("NSE_1521", "INDIAGLYCO")
    );
    assert_eq!(held.overnight, None, "INDmoney left it out");

    // INDmoney's own example leaves the exchange out, and names the index.
    assert_eq!(
        (short.exchange, short.product),
        (Exchange::Bfo, Product::Nrml)
    );
    assert_eq!(
        (short.instrument.as_str(), short.symbol.as_str()),
        ("BFO_823580", "SENSEX 16 JUL 2026 82000 CE")
    );
    assert_eq!(short.quantity, number("-20"));
    assert_eq!(short.overnight, Some(number("-40")));
    assert_eq!(short.average_price, Some(number("1.2")));
    assert_eq!(short.realised, Some(number("-1")));
    assert_eq!((short.unrealised, short.pnl), (None, None));

    assert_eq!(gold.exchange, Exchange::Mcx);
    assert_eq!(
        (gold.instrument.as_str(), gold.symbol.as_str()),
        ("MCX_495214", "GOLDM 5 FEB 2027 FUT")
    );
}

#[test]
fn a_position_that_cannot_be_placed_is_told_not_guessed() {
    let book = positions(&[
        // A share's option trades on both exchanges.
        option(&json!({"symbol": "RELIANCE", "drv_instrument": "OPTSTK"})),
        // An index's name does not place a share's option.
        option(&json!({"symbol": "NIFTY", "drv_instrument": "OPTSTK"})),
        share(&json!({"exchange": ""})),
        share(&json!({"segment": "COMMODITY"})),
        // Sold 20 more than were bought, yet the net comes without its sign.
        option(&json!({"net_qty": 20})),
        option(&json!({"product": "MTF"})),
        option(&json!({"drv_expiry_date": "soon"})),
        option(&json!({"drv_strike_price": null})),
        share(&json!({"security_id": "15 21"})),
    ]);
    assert!(book.rows.is_empty(), "{:?}", book.rows);
    assert_eq!(
        unread(&book),
        [
            (Some(0), "exchange"),
            (Some(1), "exchange"),
            (Some(2), "exchange"),
            (Some(3), "exchange"),
            (Some(4), "net_qty"),
            (Some(5), "product"),
            (Some(6), "drv_expiry_date"),
            (Some(7), "drv_strike_price"),
            (Some(8), "security_id"),
        ]
    );
    let book = positions(&[option(&json!({"symbol": "NIFTY", "exchange": "NSE"}))]);
    assert_eq!(book.rows[0].exchange, Exchange::Nfo);
    // A closed one has no side to mistake.
    let closed = json!({"net_qty": 0, "buy_qty": 20, "sell_qty": 20});
    assert!(positions(&[option(&closed)]).is_whole());
}

fn order(id: &str, status: &str, more: &Value) -> Value {
    let row = json!({
        "created_at": "2026-12-29T09:18:40.446948+05:30", "user_id": "1234567",
        "security_id": "56998", "isin": "", "name": "NIFTY 30 DEC 26000 CE", "id": id,
        "exch_order_id": format!("13{id}"), "txn_type": "BUY", "exchange": "NSE",
        "segment": "DERIVATIVE", "product": "MARGIN", "order_type": "LIMIT", "validity": "DAY",
        "mkt_type": "NL", "off_mkt_flag": "false", "traded_qty": 65, "requested_qty": 130,
        "requested_price": "43.55", "traded_price": "43.50", "sl_trigger_price": "",
        "sl_limit_price": "", "tgt_trigger_price": "", "tgt_limit_price": "",
        "extra_info": "", "status": status, "remarks": "mine-0001",
    });
    with(row, more)
}

#[test]
fn orders_say_what_is_filled_and_what_still_works() {
    let untouched = json!({"traded_qty": 0, "traded_price": "", "exch_order_id": ""});
    let stop = with(untouched.clone(), &json!({"sl_trigger_price": "40.05"}));
    let answer = good(&json!([
        order("DRV-1", "PARTIALLY FILLED", &json!({})),
        order(
            "DRV-2",
            "PARTIALLY FILLED - CANCELLED",
            &json!({"extra_info": "by you"})
        ),
        order("DRV-3", "HELD", &untouched),
        order("GTT-4", "SL-PENDING", &stop),
        order("DRV-5", "O-PENDING", &stop),
        order("GTT-6", "PENDING", &json!({"order_type": "OCO"})),
        order("DRV-8", "PENDING", &json!({"order_type": "ICEBERG"})),
        order("DRV-9", "ABORTED", &untouched),
        order(
            "COM-7",
            "PENDING",
            &json!({"exchange": "MCX", "segment": "COMMODITY"})
        ),
    ]));
    let server = stand_in(&[(200, &answer)]);
    let book = run(server.indmoney().orders(&session())).expect("orders");
    let [part, gone, odd, stop, legged, pair, aborted, gold] = book.rows.as_slice() else {
        panic!("eight rows: {:?}", book.unread)
    };
    assert_eq!(part.order_id, "DRV-1");
    assert_eq!(part.exchange_order_id.as_deref(), Some("13DRV-1"));
    assert_eq!(part.symbol, "NIFTY 30 DEC 26000 CE");
    assert_eq!(
        (part.instrument.as_str(), part.exchange),
        ("NFO_56998", Exchange::Nfo)
    );
    assert_eq!(
        (part.side, part.product, part.order_type, part.validity),
        (
            Side::Buy,
            Product::Nrml,
            OrderType::Limit,
            Some(Validity::Day)
        )
    );
    assert_eq!(part.status, Some(OrderStatus::PartiallyFilled));
    assert_eq!(
        (part.quantity, part.filled, part.pending),
        (number("130"), number("65"), number("65"))
    );
    assert_eq!(part.price, Some(number("43.55")));
    assert_eq!(part.average_price, Some(number("43.50")));
    assert_eq!(part.trigger_price, None);
    assert_eq!(part.tag.as_deref(), Some("mine-0001"));
    assert_eq!(
        part.placed_at.as_deref(),
        Some("2026-12-29T09:18:40.446948+05:30")
    );
    assert_eq!(
        (gone.status, gone.pending),
        (Some(OrderStatus::Cancelled), number("0"))
    );
    assert_eq!(gone.message.as_deref(), Some("by you"));
    // INDmoney does not say what this means, so it may still work.
    assert_eq!((odd.status, odd.pending), (None, number("130")));
    assert_eq!(
        (odd.average_price, odd.exchange_order_id.as_ref()),
        (None, None)
    );
    assert_eq!(stop.status, Some(OrderStatus::TriggerPending));
    assert_eq!(stop.trigger_price, Some(number("40.05")));
    assert_eq!(
        legged.trigger_price, None,
        "that is its stop's, not its own"
    );
    assert_eq!(
        (gold.exchange, gold.instrument.as_str()),
        (Exchange::Mcx, "MCX_56998")
    );
    assert_eq!(pair.order_type, OrderType::StopLimit);
    assert_eq!(
        (aborted.status, aborted.pending),
        (Some(OrderStatus::Rejected), number("0"))
    );
    assert_eq!(unread(&book), [(Some(6), "order_type")]);
    assert!(server.sent()[0].starts_with("GET /order-book "));
}

fn fill(order: &str, id: &str, units: i64) -> Value {
    json!({
        "fill_id": 1_020_280, "exch_order_id": format!("13{order}"), "quantity": units,
        "price": 43.5, "trade_date": "2026-12-29T09:18:41+05:30", "trade_serial_no": id,
        "scrip_code": "56998",
    })
}

#[test]
fn a_fill_takes_what_it_lacks_from_its_order() {
    let shares = json!({
        "exchange": "BSE", "segment": "EQUITY", "product": "CNC", "txn_type": "SELL",
        "security_id": "500325", "name": "RELIANCE", "requested_qty": 3, "traded_qty": 3,
    });
    let waiting = json!({
        "exchange": "MCX", "segment": "COMMODITY", "traded_qty": 0, "exch_order_id": "",
    });
    let day = good(&json!([
        order("DRV-1", "PARTIALLY FILLED", &json!({})),
        order("EQ-2", "SUCCESS", &shares),
        order("COM-3", "PENDING", &waiting),
    ]));
    let equity = good(&json!([fill("EQ-2", "9", 3)]));
    let mut unnumbered = fill("DRV-1", "", 15);
    unnumbered
        .as_object_mut()
        .expect("row")
        .remove("trade_serial_no");
    let futures = good(&json!([fill("DRV-1", "7", 50), unnumbered]));
    let server = stand_in(&[(200, &day), (200, &equity), (200, &futures)]);
    let book = run(server.indmoney().trades(&session())).expect("trades");
    assert!(book.is_whole(), "{:?}", book.unread);
    let [sold, one, two] = book.rows.as_slice() else {
        panic!("three fills")
    };
    assert_eq!(
        (sold.trade_id.as_str(), sold.order_id.as_str()),
        ("9", "EQ-2")
    );
    assert_eq!(
        (sold.side, sold.product, sold.exchange),
        (Side::Sell, Product::Cnc, Exchange::Bse)
    );
    assert_eq!(
        (sold.symbol.as_str(), sold.instrument.as_str()),
        ("RELIANCE", "BSE_500325")
    );
    assert_eq!((one.quantity, one.price), (number("50"), number("43.5")));
    assert_eq!(one.traded_at.as_deref(), Some("2026-12-29T09:18:41+05:30"));
    assert_eq!(two.trade_id, "1020280");
    let sent = server.sent();
    assert_eq!(sent.len(), 3, "a segment without a fill is not asked about");
    assert!(
        sent[1].starts_with("GET /trade-book?segment=EQUITY "),
        "{sent:?}"
    );
    let asked = "GET /trade-book?segment=DERIVATIVE ";
    assert!(sent[2].starts_with(asked), "{sent:?}");
}

#[test]
fn fills_that_are_missing_or_nobodys_are_told() {
    let trades = |orders: Value, fills: Value| {
        let server = stand_in(&[(200, &good(&orders)), (200, &good(&fills))]);
        run(server.indmoney().trades(&session())).expect("trades")
    };
    let one = order("DRV-1", "PARTIALLY FILLED", &json!({}));
    let book = trades(
        json!([one, {"id": "DRV-2"}]),
        json!([fill("DRV-1", "7", 5)]),
    );
    assert_eq!(book.rows.len(), 1);
    assert_eq!(unread(&book), [(None, "orders"), (None, "trades")]);

    // A fill of an order that is not listed, or that two orders lay claim to.
    let book = trades(
        json!([one]),
        json!([fill("DRV-1", "7", 65), fill("DRV-8", "8", 1)]),
    );
    assert_eq!(book.rows.len(), 1);
    assert_eq!(unread(&book), [(Some(1), "exch_order_id")]);
    let twin = order("DRV-9", "SUCCESS", &json!({"exch_order_id": "13DRV-1"}));
    let book = trades(json!([one, twin]), json!([fill("DRV-1", "7", 65)]));
    assert!(book.rows.is_empty());
    assert_eq!(unread(&book), [(Some(0), "exch_order_id")], "told once");

    // One order's extra units do not hide what another lacks.
    let two = order("DRV-2", "PARTIALLY FILLED", &json!({}));
    let book = trades(json!([one, two]), json!([fill("DRV-1", "7", 130)]));
    assert_eq!(unread(&book), [(None, "trades")]);
}

#[test]
fn an_empty_account_is_empty() {
    for nothing in [json!([]), Value::Null] {
        let nothing = good(&nothing);
        let server = stand_in(&[(200, &nothing), (200, &nothing), (200, &nothing)]);
        let account = server.indmoney();
        let held = run(account.holdings(&session())).expect("holdings");
        assert!(held.rows.is_empty() && held.is_whole());
        let open = run(account.positions(&session())).expect("positions");
        assert!(open.rows.is_empty() && open.is_whole());
        let fills = run(account.trades(&session())).expect("trades");
        assert!(fills.rows.is_empty() && fills.is_whole());
    }
    // An answer that says nothing about the account is not an empty one.
    for unsaid in [r#"{"status":"success"}"#, r#"{"data":[]}"#, "[]"] {
        let held = run(stand_in(&[(200, unsaid)]).indmoney().holdings(&session()));
        assert_eq!(held.err(), Some(ReadError::Unreadable), "{unsaid}");
    }
}

#[test]
fn each_failure_says_what_to_do_about_it() {
    let read = |status: u16, body: &str| {
        run(stand_in(&[(status, body)]).indmoney().funds(&session())).expect_err("refused")
    };
    let broker = ReadError::Broker;
    let ended = failure("TokenException", "Invalid token");
    assert_eq!(read(403, &ended), ReadError::SignInNeeded);
    assert_eq!(read(200, &ended), ReadError::SignInNeeded);
    assert_eq!(read(401, "{}"), ReadError::SignInNeeded);
    assert_eq!(read(403, "{}"), broker(BrokerErrorKind::AuthFailed));
    assert_eq!(read(429, "slow"), ReadError::TooFast);
    assert_eq!(
        read(200, &failure("TooManyRequestsException", "x")),
        ReadError::TooFast
    );
    assert_eq!(
        read(
            400,
            &failure("InvalidRequestException", "Invalid request payload")
        ),
        broker(BrokerErrorKind::DataError)
    );
    assert_eq!(
        read(
            400,
            &failure("RequestValidationException", "Invalid segment")
        ),
        broker(BrokerErrorKind::DataError)
    );
    assert_eq!(
        read(512, &failure("InternalServerException", "x")),
        broker(BrokerErrorKind::BrokerInternal)
    );
    assert_eq!(read(503, "<html>"), broker(BrokerErrorKind::BrokerInternal));
    // The shape its price and margin answers refuse in.
    assert_eq!(
        read(200, r#"{"message":"no","success":false,"data":{}}"#),
        broker(BrokerErrorKind::Unclassified)
    );
    assert_eq!(read(200, "<html>"), ReadError::Unreadable);
    let lost = run(nobody().funds(&session()));
    assert_eq!(lost.err(), Some(ReadError::NoAnswer));
}

// ----------------------------------------------------- the order's checks

#[test]
fn prices_are_asked_together_with_the_previous_close() {
    let keys = [
        "NSE_3045",
        "MCX_495214",
        "NIDX_26000",
        "NFO_54751",
        "NSE_3045",
    ];
    let keys = keys.map(ToOwned::to_owned);
    let answer = json!({
        "status": "success",
        "data": {
            "NSE_3045": {"live_price": 788.8, "prev_close": 792.3, "day_change": -3.5},
            "MCX_495214": {"live_price": 225_820},
            "NIDX_26000": {"prev_close": 26000},
        },
        "errors": {"NFO_54751": {"error_code": "QUOTE_NOT_AVAILABLE", "message": "x"}},
    });
    let server = stand_in(&[(200, &answer.to_string())]);
    let prices = run(server.indmoney().prices(&session(), &keys)).expect("prices");
    assert_eq!(prices["NSE_3045"].last, number("788.8"));
    assert_eq!(prices["NSE_3045"].previous_close, Some(number("792.3")));
    assert_eq!(prices["MCX_495214"].last, number("225820"));
    assert_eq!(prices["MCX_495214"].previous_close, None);
    assert_eq!(prices.len(), 2, "what has no price is left out");
    let asked = "GET /market/quotes/full?scrip-codes=\
        MCX_495214%2CNFO_54751%2CNIDX_26000%2CNSE_3045 ";
    let sent = server.sent();
    assert!(sent[0].starts_with(asked), "{sent:?}");

    // A thousand to a question, and none for nothing.
    let many: Vec<_> = (0..1001).map(|n| format!("NSE_{n}")).collect();
    let none = good(&json!({}));
    let server = stand_in(&[(200, &none), (200, &none)]);
    let prices = run(server.indmoney().prices(&session(), &many)).expect("prices");
    assert!(prices.is_empty());
    assert_eq!(server.sent().len(), 2);
    assert!(
        run(nobody().prices(&session(), &[]))
            .expect("nothing")
            .is_empty()
    );
    for odd in ["NSE_CASH|SBIN", "NCD_1", "NSE_", "3045"] {
        let odd = run(nobody().prices(&session(), &[odd.to_owned()]));
        assert_eq!(odd.err(), Some(ReadError::Unsupported));
    }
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
    let answer = good(
        &json!({"total_margin": 145_000.75, "span_margin": 2, "ha": false,
        "available_balance": 5, "charges": null}),
    );
    let server = stand_in(&[(200, &answer), (200, &answer), (200, &good(&json!({})))]);
    let account = server.indmoney();
    let limit = asked("NFO_56998", Product::Nrml, Some("120.50"));
    assert_eq!(
        run(account.margin(&session(), &limit)),
        Ok(number("145000.75"))
    );
    let market = asked("MCX_495214", Product::Mis, None);
    assert!(run(account.margin(&session(), &market)).is_ok());
    assert_eq!(
        run(account.margin(&session(), &limit)),
        Err(ReadError::Unreadable),
        "never zero"
    );
    let sent = server.sent();
    assert!(sent[0].starts_with("GET /margin "), "{sent:?}");
    // Every figure goes as text.
    assert_eq!(
        body(&sent[0]),
        json!({"segment": "DERIVATIVE", "exchange": "NSE", "securityID": "56998",
            "txnType": "SELL", "quantity": "65", "price": "120.5", "product": "MARGIN"})
    );
    assert_eq!(
        body(&sent[1]),
        json!({"segment": "COMMODITY", "exchange": "MCX", "securityID": "495214",
            "txnType": "SELL", "quantity": "65", "price": "0", "product": "INTRADAY"})
    );
    for odd in [
        asked("NSE_3045", Product::Mtf, None),
        asked("NIDX_26000", Product::Mis, None),
    ] {
        let odd = run(nobody().margin(&session(), &odd));
        assert_eq!(odd, Err(ReadError::Unsupported));
    }
}

#[test]
fn what_indmoney_is_not_asked_for_yet_is_unsupported() {
    let account = nobody();
    let none = run(account.greeks(&session(), &[])).expect("nothing to ask");
    assert!(none.is_empty());
    let one = run(account.greeks(&session(), &["NFO_1".to_owned()]));
    assert_eq!(one.err(), Some(ReadError::Unsupported));
    let index = run(account.index_contracts(&session(), "NIFTY", date!(2026 - 12 - 29)));
    assert_eq!(index.err(), Some(ReadError::Unsupported));
}
