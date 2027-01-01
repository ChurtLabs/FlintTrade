//! Kotak Neo sign-in and account reads against a stand-in server on
//! loopback: what is sent, and what each answer means. Every key, token and
//! account here is made up; the answers have the shapes of Kotak's own
//! Python SDK and its documentation.

mod support;

use flinttrade_brokers::account::{AccountReads, MarginFor, MarketReads, OrderReads, ReadError};
use flinttrade_brokers::kotakneo::KotakNeoAccount;
use flinttrade_brokers::signin::{BrokerSignIn, Given, Secret, SignInError, Step};
use flinttrade_brokers::{AccessToken, BrokerSession};
use flinttrade_core::accounts::book::{Book, Position};
use flinttrade_core::brokers::{Broker, BrokerErrorKind, OrderStatus, Validity};
use flinttrade_core::codes::{Exchange, OrderType, Product, Side};
use serde_json::{Value, json};
use support::{StandIn, number, run, stand_in};
use time::OffsetDateTime;
use time::macros::{date, datetime};

const NOW: OffsetDateTime = datetime!(2026-12-29 10:00 +5:30);
const GIVEN: &[(&str, &str)] = &[
    ("access_token", "app-key"),
    ("mobile_number", "9876543210"),
    ("ucc", "AB123"),
    ("totp", "123456"),
    ("mpin", "2468"),
];
const VIEW: &str = r#"{"data":{"token":"view-token","sid":"view-sid","ucc":"AB123",
    "kType":"View","status":"success"}}"#;

impl StandIn {
    fn kotak(&self) -> KotakNeoAccount {
        KotakNeoAccount::new(&self.base).expect("client")
    }

    /// The session a sign-in at this stand-in leaves.
    fn session(&self) -> BrokerSession {
        session(&self.base)
    }
}

fn session(base: &str) -> BrokerSession {
    BrokerSession {
        user_id: "AB123".to_owned(),
        token: AccessToken::new(format!("{base} trade-sid app-key trade-token")),
        read_only: false,
        expires_at: datetime!(2026-12-30 10:00 +5:30),
    }
}

fn nobody() -> KotakNeoAccount {
    KotakNeoAccount::new("http://127.0.0.1:9").expect("client")
}

fn given(fields: &[(&str, &str)]) -> Given {
    fields
        .iter()
        .map(|(name, value)| ((*name).to_owned(), Secret::new((*value).to_owned())))
        .collect()
}

fn sign_in(
    account: &KotakNeoAccount,
    fields: &[(&str, &str)],
) -> Result<BrokerSession, SignInError> {
    match run(account.begin("totp", &given(fields), "", "", NOW))? {
        Step::Done(session) => Ok(session),
        Step::Open { .. } => panic!("Kotak Neo has no page"),
    }
}

/// The answer to the PIN, for an account at `base`.
fn validated(base: &str, token: &str) -> String {
    json!({"data": {"token": token, "sid": "trade-sid", "rid": "r", "baseUrl": base,
        "ucc": "AB123", "kType": "Trade", "status": "success"}})
    .to_string()
}

fn good(rows: &[Value]) -> String {
    json!({"stat": "Ok", "stCode": 200, "data": rows}).to_string()
}

fn refused(code: &str) -> SignInError {
    SignInError::Refused {
        broker_code: code.to_owned(),
    }
}

fn unread<T>(book: &Book<T>) -> Vec<(Option<usize>, &'static str)> {
    book.unread.iter().map(|row| (row.row, row.field)).collect()
}

/// `row` with the fields of `more` in place of its own.
fn with(mut row: Value, more: &Value) -> Value {
    for (name, value) in more.as_object().expect("fields") {
        row[name] = value.clone();
    }
    row
}

fn body(sent: &str) -> Value {
    let (_, body) = sent.split_once("\r\n\r\n").expect("a body");
    serde_json::from_str(body).expect("JSON")
}

// ---------------------------------------------------------------- sign-in

#[test]
fn a_code_and_then_the_pin_open_a_trading_session() {
    let place = "https://e43.kotaksecurities.com";
    let server = stand_in(&[(200, VIEW), (200, &validated(place, "trade-token"))]);
    let account = server.kotak();
    assert_eq!(account.broker(), Broker::KotakNeo);
    let session = sign_in(&account, GIVEN).expect("session");
    assert_eq!(session.user_id, "AB123");
    assert_eq!(
        session.token.expose_secret(),
        "https://e43.kotaksecurities.com trade-sid app-key trade-token"
    );
    // Kotak does not say how long it lasts.
    assert_eq!(session.expires_at, datetime!(2026-12-30 10:00 +5:30));
    assert!(!session.read_only);

    let sent = server.sent();
    let head = sent[0].to_ascii_lowercase();
    assert!(
        sent[0].starts_with("POST /login/1.0/tradeApiLogin "),
        "{head}"
    );
    assert!(head.contains("authorization: app-key\r\n"), "{head}");
    assert!(head.contains("neo-fin-key: neotradeapi\r\n"), "{head}");
    assert_eq!(
        body(&sent[0]),
        json!({"mobileNumber": "+919876543210", "ucc": "AB123", "totp": "123456"})
    );
    let head = sent[1].to_ascii_lowercase();
    assert!(
        sent[1].starts_with("POST /login/1.0/tradeApiValidate "),
        "{head}"
    );
    assert!(head.contains("authorization: app-key\r\n"), "{head}");
    assert!(head.contains("neo-fin-key: neotradeapi\r\n"), "{head}");
    assert!(head.contains("sid: view-sid\r\n"), "{head}");
    assert!(head.contains("auth: view-token\r\n"), "{head}");
    assert_eq!(body(&sent[1]), json!({"mpin": "2468"}));
}

#[test]
fn where_the_accounts_prices_are_is_kept_when_it_is_kotaks() {
    let place = "https://e43.kotaksecurities.com";
    for (said, kept) in [
        (
            "https://sfeed.kotaksecurities.com/apifeed",
            " wss://sfeed.kotaksecurities.com/apifeed",
        ),
        (
            "wss://e43.kotaksecurities.com/realtime",
            " wss://e43.kotaksecurities.com/realtime",
        ),
        ("https://kotaksecurities.com.example.net/apifeed", ""),
        ("https://x@sfeed.kotaksecurities.com/apifeed", ""),
        ("https://sfeed.kotaksecurities.com:8443/apifeed", ""),
        ("not an address", ""),
    ] {
        let mut answer = body(&format!("\r\n\r\n{}", validated(place, "trade-token")));
        answer["data"]["feedUrl"] = json!(said);
        let server = stand_in(&[(200, VIEW), (200, &answer.to_string()), (200, &good(&[]))]);
        let account = server.kotak();
        let session = sign_in(&account, GIVEN).expect("session");
        assert_eq!(
            session.token.expose_secret(),
            format!("{place} trade-sid app-key trade-token{kept}"),
            "{said}"
        );
        // And the account can still be read with it.
        assert!(account.wire(&session).is_ok());
    }
}

#[test]
fn a_number_with_its_country_goes_as_it_is() {
    let server = stand_in(&[(400, "{}")]);
    let mut fields = GIVEN.to_vec();
    fields[1] = ("mobile_number", "+971501234567");
    assert!(sign_in(&server.kotak(), &fields).is_err());
    assert_eq!(body(&server.sent()[0])["mobileNumber"], "+971501234567");
}

#[test]
fn neither_the_code_nor_the_pin_is_kept() {
    let account = nobody();
    let [way] = account.ways() else {
        panic!("one way")
    };
    let names = |pick: fn(&flinttrade_brokers::signin::Field) -> bool| -> Vec<_> {
        let picked = way.fields.iter().filter(|field| pick(field));
        picked.map(|field| field.name).collect()
    };
    assert_eq!(names(|field| field.once), ["totp", "mpin"]);
    assert_eq!(names(|field| !field.hidden), ["mobile_number", "ucc"]);
}

/// A token that says it ends at `exp`, signed by nobody.
fn token_until(exp: i64) -> String {
    use base64::Engine as _;
    let claims = json!({"sub": "x", "exp": exp}).to_string();
    let claims = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims);
    format!("e30.{claims}.c2ln")
}

#[test]
fn a_token_that_says_when_it_ends_is_believed_up_to_a_day() {
    let ends = |at: OffsetDateTime| {
        let answer = validated(
            "https://mis.kotaksecurities.com",
            &token_until(at.unix_timestamp()),
        );
        let server = stand_in(&[(200, VIEW), (200, &answer)]);
        sign_in(&server.kotak(), GIVEN).expect("session").expires_at
    };
    let midnight = datetime!(2026-12-30 00:00 +5:30);
    assert_eq!(ends(midnight), midnight);
    let day = datetime!(2026-12-30 10:00 +5:30);
    assert_eq!(ends(datetime!(2027-02-01 00:00 +5:30)), day);
    assert_eq!(ends(datetime!(2026-12-01 00:00 +5:30)), day, "nonsense");
}

#[test]
fn the_session_goes_to_no_address_but_kotaks() {
    for elsewhere in [
        "https://example.com",
        "https://kotaksecurities.com.example.com",
        "https://evilkotaksecurities.com",
        "http://e43.kotaksecurities.com",
        "https://e43.kotaksecurities.com:8443",
        "https://user@e43.kotaksecurities.com",
        "https://e43.kotaksecurities.com/away?x=",
        "",
    ] {
        let answer = validated(elsewhere, "trade-token");
        let server = stand_in(&[(200, VIEW), (200, &answer)]);
        let opened = sign_in(&server.kotak(), GIVEN);
        assert_eq!(opened.err(), Some(SignInError::Unknown), "{elsewhere}");
        let kept = run(nobody().funds(&session(elsewhere)));
        assert_eq!(kept.err(), Some(ReadError::SignInNeeded), "{elsewhere}");
    }
}

#[test]
fn a_lost_sign_in_is_unknown_and_a_refused_one_is_refused() {
    let begin = |answers: &[(u16, &str)]| {
        sign_in(&stand_in(answers).kotak(), GIVEN).expect_err("no session")
    };
    let missing = r#"{"error":[{"code":"1037","message":"Invalid TOTP"}]}"#;
    assert_eq!(begin(&[(400, missing)]), refused("1037"));
    // Kotak can refuse with a success's status.
    let wrong = r#"{"status":"error","message":"Invalid TOTP"}"#;
    assert_eq!(begin(&[(200, wrong)]), refused("200"));
    let failed = r#"{"data":{"token":"t","sid":"s","status":"failed"}}"#;
    assert_eq!(begin(&[(200, failed)]), refused("failed"));
    assert_eq!(begin(&[(200, VIEW), (401, "{}")]), refused("401"));
    assert_eq!(
        begin(&[(200, VIEW), (200, r#"{"stat":"Not_Ok","stCode":1006}"#)]),
        refused("1006")
    );
    for unclear in [(500, "{}"), (408, "{}"), (200, "<html>"), (200, "{}")] {
        assert_eq!(begin(&[unclear]), SignInError::Unknown, "{unclear:?}");
        assert_eq!(begin(&[(200, VIEW), unclear]), SignInError::Unknown);
    }
    assert_eq!(sign_in(&nobody(), GIVEN).err(), Some(SignInError::Unknown));
}

#[test]
fn nothing_is_asked_without_every_field() {
    for (index, (name, _)) in GIVEN.iter().enumerate() {
        let mut fields = GIVEN.to_vec();
        fields.remove(index);
        let error = sign_in(&nobody(), &fields).expect_err("none");
        assert_eq!(error, SignInError::Missing(name));
    }
    let mut fields = GIVEN.to_vec();
    fields[0] = ("access_token", "app key");
    let odd = sign_in(&nobody(), &fields);
    assert_eq!(odd.err(), Some(SignInError::BadToken), "no key has a space");
    let other = run(nobody().begin("browser", &given(GIVEN), "", "", NOW));
    assert_eq!(other.err(), Some(SignInError::UnknownWay));
    let back = run(nobody().finish("totp", &given(GIVEN), "", &[], NOW));
    assert_eq!(back.err(), Some(SignInError::UnknownWay));
}

#[test]
fn nothing_secret_is_ever_printed() {
    let printed = format!(
        "{:?} {:?} {:?}",
        nobody(),
        session("https://x"),
        given(GIVEN)
    );
    for secret in ["app-key", "2468", "trade-token", "trade-sid"] {
        assert!(!printed.contains(secret), "a secret was printed");
    }
}

// ------------------------------------------------------------------ reads

#[test]
fn funds_are_the_net_and_what_is_used() {
    let answer = json!({"stat": "Ok", "stCode": 200, "Net": "19.41", "MarginUsed": "18.78",
        "CollateralValue": "38.19", "Collateral": "0", "Category": "CLIENT_SPECIAL"});
    let half = r#"{"stat":"Ok","stCode":200,"MarginUsed":"1"}"#;
    let server = stand_in(&[(200, &answer.to_string()), (200, half)]);
    let account = server.kotak();
    let funds = run(account.funds(&server.session())).expect("funds");
    assert_eq!(funds.available, number("19.41"));
    assert_eq!(funds.used, Some(number("18.78")));
    assert_eq!((funds.cash, funds.pledged), (None, None));

    let sent = server.sent();
    let head = sent[0].to_ascii_lowercase();
    assert!(sent[0].starts_with("POST /quick/user/limits "), "{head}");
    assert!(head.contains("sid: trade-sid\r\n"), "{head}");
    assert!(head.contains("auth: trade-token\r\n"), "{head}");
    assert!(!head.contains("app-key"), "{head}");
    assert!(
        head.contains("content-type: application/x-www-form-urlencoded\r\n"),
        "{head}"
    );
    assert_eq!(
        form(&sent[0]),
        json!({"seg": "ALL", "exch": "ALL", "prod": "ALL"})
    );
    let half = run(account.funds(&server.session()));
    assert_eq!(half.err(), Some(ReadError::Unreadable), "never zero");
}

/// The `jData` of a request.
fn form(sent: &str) -> Value {
    let (_, body) = sent.split_once("\r\n\r\n").expect("a body");
    let text = body.strip_prefix("jData=").expect("jData");
    let mut bytes = Vec::new();
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        if byte == b'%' {
            let hex = [rest.next().expect("hex"), rest.next().expect("hex")];
            let hex = std::str::from_utf8(&hex).expect("text");
            bytes.push(u8::from_str_radix(hex, 16).expect("hex"));
        } else {
            bytes.push(byte);
        }
    }
    serde_json::from_slice(&bytes).expect("JSON")
}

#[test]
fn holdings_say_what_cannot_be_sold() {
    let idea = json!({
        "displaySymbol": "IDEA", "averagePrice": 9.5699, "quantity": 35, "sellableQuantity": 30,
        "exchangeSegment": "nse_cm", "exchangeIdentifier": "14366", "holdingCost": 334.9475,
        "mktValue": 327.6, "instrumentToken": 8658, "closingPrice": 9.36, "symbol": "IDEA",
    });
    let over = with(idea.clone(), &json!({"sellableQuantity": 36}));
    let odd = with(idea.clone(), &json!({"exchangeSegment": "nse_com"}));
    let unsaid = with(idea.clone(), &json!({"sellableQuantity": null}));
    let answer = json!({"data": [idea, over, odd, unsaid]}).to_string();
    let server = stand_in(&[(200, &answer)]);
    let book = run(server.kotak().holdings(&server.session())).expect("holdings");
    let [held, unsaid] = book.rows.as_slice() else {
        panic!("two rows")
    };
    assert_eq!(
        (held.symbol.as_str(), held.exchange),
        ("IDEA", Exchange::Nse)
    );
    assert_eq!(held.instrument, "nse_cm|14366");
    assert_eq!(held.quantity, number("35"));
    assert_eq!(held.used, number("5"));
    assert_eq!(held.average_price, Some(number("9.5699")));
    assert_eq!(held.close_price, Some(number("9.36")));
    assert_eq!(held.last_price, None, "Kotak gives none");
    assert_eq!(unsaid.used, number("0"));
    assert_eq!(
        unread(&book),
        [(Some(1), "sellableQuantity"), (Some(2), "exchangeSegment")]
    );
    assert!(server.sent()[0].starts_with("GET /portfolio/v1/holdings "));
}

fn leg(more: &Value) -> Value {
    let row = json!({
        "actId": "x", "brdLtQty": 225, "cfBuyAmt": "0.00", "cfSellAmt": "0.00", "cfBuyQty": "0",
        "cfSellQty": "0", "exSeg": "nse_fo", "buyAmt": "475200.00", "sellAmt": "216000.00",
        "flBuyQty": "225", "flSellQty": "100", "prod": "NRML", "tok": "61304",
        "trdSym": "TCS26DECFUT", "lotSz": "225", "multiplier": "1", "precision": "2",
        "prcNum": "1", "prcDen": "1", "genNum": "1", "genDen": "1", "stkPrc": "0.00",
    });
    with(row, more)
}

fn positions(rows: &[Value]) -> Book<Position> {
    let server = stand_in(&[(200, &good(rows))]);
    let book = run(server.kotak().positions(&server.session())).expect("positions");
    assert!(server.sent()[0].starts_with("GET /quick/user/positions "));
    book
}

#[test]
fn a_position_is_worked_out_from_its_legs() {
    let short = json!({
        "cfSellQty": "450", "cfSellAmt": "945000", "flBuyQty": "0", "buyAmt": "0",
        "flSellQty": "0", "sellAmt": "0",
    });
    let gold = json!({
        "exSeg": "mcx_fo", "trdSym": "GOLDM27FEBFUT", "tok": "4321", "multiplier": "10",
        "flBuyQty": "1", "buyAmt": "1500000", "flSellQty": "0", "sellAmt": "0",
    });
    let share = json!({
        "exSeg": "nse_cm", "prod": "MTF", "tok": "14366", "trdSym": "IDEA-EQ",
        "cfBuyQty": "100", "cfBuyAmt": "936", "flBuyQty": "0", "buyAmt": "0",
        "flSellQty": "40", "sellAmt": "400",
    });
    let book = positions(&[leg(&json!({})), leg(&short), leg(&gold), leg(&share)]);
    assert!(book.is_whole(), "{:?}", book.unread);
    let [day, short, gold, share] = book.rows.as_slice() else {
        panic!("four rows")
    };
    assert_eq!((day.exchange, day.product), (Exchange::Nfo, Product::Nrml));
    assert_eq!(
        (day.symbol.as_str(), day.instrument.as_str()),
        ("TCS26DECFUT", "nse_fo|61304")
    );
    assert_eq!(day.quantity, number("125"));
    assert_eq!(day.overnight, Some(number("0")));
    assert_eq!(day.average_price, Some(number("2112")));
    // A hundred of them sold at 2160.
    assert_eq!(day.realised, Some(number("4800")));
    assert_eq!(day.multiplier, None);
    assert_eq!(
        (day.last_price, day.unrealised, day.pnl),
        (None, None, None)
    );

    assert_eq!(short.quantity, number("-450"));
    assert_eq!(short.overnight, Some(number("-450")));
    assert_eq!(short.average_price, Some(number("2100")));

    assert_eq!(gold.exchange, Exchange::Mcx);
    assert_eq!(gold.average_price, Some(number("150000")));
    assert_eq!(gold.multiplier, Some(number("10")));

    // What a carried share cost is not here: its amount is at the last close.
    assert_eq!(
        (share.product, share.quantity),
        (Product::Mtf, number("60"))
    );
    assert_eq!((share.average_price, share.realised), (None, None));
}

#[test]
fn a_position_that_does_not_add_up_is_told() {
    let book = positions(&[
        leg(&json!({"flSellQty": null})),
        leg(&json!({"flBuyQty": "0"})),
        leg(&json!({"genDen": "0"})),
        leg(&json!({"exSeg": "cde_xx"})),
        leg(&json!({"prod": "??"})),
        leg(&json!({"tok": ""})),
        leg(&json!({"tok": "61|304"})),
    ]);
    assert!(book.rows.is_empty());
    let fields: Vec<_> = unread(&book).into_iter().map(|(_, field)| field).collect();
    assert_eq!(
        fields,
        ["flSellQty", "legs", "legs", "exSeg", "prod", "tok", "tok"]
    );
}

fn order(id: &str, status: &str, more: &Value) -> Value {
    let row = json!({
        "nOrdNo": id, "ordSt": status, "stat": status, "prcTp": "SL", "prc": "9.39",
        "trgPrc": "9.35", "qty": 10, "fldQty": 4, "unFldSz": 6, "cnlQty": 0, "avgPrc": "9.38",
        "exSeg": "nse_cm", "exOrdId": "1100000059569867", "ordDtTm": "29-Dec-2026 09:20:33",
        "rejRsn": "--", "prod": "MIS", "vldt": "DAY", "trnsTp": "B", "sym": "IDEA",
        "trdSym": "IDEA-EQ", "tok": "14366", "GuiOrdId": "mine-0001",
    });
    with(row, more)
}

#[test]
fn orders_say_what_is_filled_and_what_still_works() {
    let fresh = json!({
        "fldQty": 0, "avgPrc": "0.00", "exOrdId": "NA", "prcTp": "L", "trgPrc": "0.00",
        "GuiOrdId": "",
    });
    let server = stand_in(&[(
        200,
        &good(&[
            order("1", "open", &json!({})),
            order("2", "rejected", &json!({"rejRsn": "RMS: margin"})),
            order("3", "modified", &fresh),
            order("4", "open", &json!({"prcTp": "??"})),
        ]),
    )]);
    let book = run(server.kotak().orders(&server.session())).expect("orders");
    let [part, gone, new] = book.rows.as_slice() else {
        panic!("three rows")
    };
    assert_eq!(part.order_id, "1");
    assert_eq!(part.exchange_order_id.as_deref(), Some("1100000059569867"));
    assert_eq!(
        (part.symbol.as_str(), part.instrument.as_str()),
        ("IDEA-EQ", "nse_cm|14366")
    );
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
    assert_eq!(part.price, Some(number("9.39")));
    assert_eq!(part.trigger_price, Some(number("9.35")));
    assert_eq!(part.average_price, Some(number("9.38")));
    assert_eq!(part.message, None);
    assert_eq!(part.tag.as_deref(), Some("mine-0001"));
    assert_eq!(part.placed_at.as_deref(), Some("29-Dec-2026 09:20:33"));
    assert_eq!(gone.pending, number("0"));
    assert_eq!(gone.message.as_deref(), Some("RMS: margin"));
    assert_eq!((new.status, new.pending), (None, number("10")));
    assert_eq!((new.trigger_price, new.average_price), (None, None));
    assert_eq!((&new.exchange_order_id, &new.tag), (&None, &None));
    assert_eq!(unread(&book), [(Some(3), "prcTp")]);
    assert!(server.sent()[0].starts_with("GET /quick/user/orders "));
}

fn fill(order: &str, id: &str, units: i64) -> Value {
    json!({
        "avgPrc": "9.39", "exSeg": "nse_cm", "exTm": "29-Dec-2026 09:21:01", "fldQty": units,
        "flDt": "29-Dec-2026", "flId": id, "flTm": "09:21:16", "nOrdNo": order, "prcTp": "L",
        "prod": "MIS", "rptTp": "fill", "sym": "IDEA", "trdSym": "IDEA-EQ", "trnsTp": "B",
        "tok": "", "prc": "", "qty": 0,
    })
}

fn trades(orders: &[Value], fills: &[Value]) -> Book<flinttrade_core::accounts::book::Trade> {
    let server = stand_in(&[(200, &good(orders)), (200, &good(fills))]);
    let book = run(server.kotak().trades(&server.session())).expect("trades");
    assert!(server.sent()[1].starts_with("GET /quick/user/trades "));
    book
}

#[test]
fn a_fill_takes_its_instrument_from_its_order() {
    let book = trades(
        &[order("1", "open", &json!({}))],
        &[fill("1", "71", 1), fill("1", "72", 3)],
    );
    assert!(book.is_whole(), "{:?}", book.unread);
    let [one, three] = book.rows.as_slice() else {
        panic!("two fills")
    };
    assert_eq!((one.trade_id.as_str(), one.order_id.as_str()), ("71", "1"));
    assert_eq!(
        (one.symbol.as_str(), one.instrument.as_str()),
        ("IDEA-EQ", "nse_cm|14366")
    );
    assert_eq!((one.side, one.product), (Side::Buy, Product::Mis));
    assert_eq!((three.quantity, three.price), (number("3"), number("9.39")));
    assert_eq!(one.traded_at.as_deref(), Some("29-Dec-2026 09:21:01"));
}

#[test]
fn fills_that_do_not_match_their_orders_are_told() {
    let day = [order("1", "open", &json!({}))];
    assert_eq!(
        unread(&trades(&day, &[fill("1", "71", 1)])),
        [(None, "trades")]
    );
    // Kotak does not say that a fill's quantity is its own and not the
    // order's so far. Were it that, the fills would come to too much.
    let book = trades(&day, &[fill("1", "71", 1), fill("1", "72", 4)]);
    assert_eq!(unread(&book), [(None, "fldQty")]);

    let mut undone = fill("1", "72", 4);
    undone["rptTp"] = json!("trade_cancel");
    let mut moved = fill("1", "73", 4);
    moved["exSeg"] = json!("bse_cm");
    let book = trades(&day, &[undone, fill("9", "74", 1), moved]);
    assert!(book.rows.is_empty());
    assert_eq!(
        unread(&book),
        [(Some(0), "rptTp"), (Some(1), "nOrdNo"), (Some(2), "exSeg")]
    );

    let book = trades(&[json!({"nOrdNo": "2"})], &[]);
    assert_eq!(unread(&book), [(None, "orders")]);
}

#[test]
fn an_empty_day_is_empty() {
    const NONE: &str =
        r#"{"stCode":5203,"errMsg":"No Data","desc":"data not found","stat":"Not_Ok"}"#;
    for (status, nothing) in [
        (200, NONE),
        (404, NONE),
        (200, r#"{"stat":"Ok","data":[]}"#),
    ] {
        let server = stand_in(&[(status, nothing), (status, nothing), (status, nothing)]);
        let (account, session) = (server.kotak(), server.session());
        let held = run(account.holdings(&session)).expect("holdings");
        assert!(held.rows.is_empty() && held.is_whole());
        let fills = run(account.trades(&session)).expect("trades");
        assert!(fills.rows.is_empty() && fills.is_whole());
    }
    let server = stand_in(&[(200, NONE)]);
    let funds = run(server.kotak().funds(&server.session()));
    assert!(funds.is_err(), "an account always has funds");
    let server = stand_in(&[(200, r#"{"stat":"Ok"}"#)]);
    let held = run(server.kotak().holdings(&server.session()));
    assert_eq!(held.err(), Some(ReadError::Unreadable));
}

#[test]
fn each_failure_says_what_to_do_about_it() {
    let read = |status: u16, body: &str| {
        let server = stand_in(&[(status, body)]);
        run(server.kotak().funds(&server.session())).expect_err("refused")
    };
    let broker = ReadError::Broker;
    assert_eq!(read(401, "{}"), ReadError::SignInNeeded);
    assert_eq!(read(403, "{}"), ReadError::SignInNeeded);
    assert_eq!(read(403, r#"{"stCode":1006}"#), ReadError::SignInNeeded);
    assert_eq!(
        read(200, r#"{"stat":"Not_Ok","stCode":403,"errMsg":"x"}"#),
        ReadError::SignInNeeded
    );
    assert_eq!(read(429, "slow"), ReadError::TooFast);
    assert_eq!(read(400, "{}"), broker(BrokerErrorKind::DataError));
    assert_eq!(read(502, "<html>"), broker(BrokerErrorKind::BrokerInternal));
    assert_eq!(
        read(200, r#"{"stat":"Not_Ok","stCode":1006,"Net":"5"}"#),
        broker(BrokerErrorKind::Unclassified)
    );
    assert_eq!(
        read(200, r#"{"error":[{"code":"1","message":"x"}],"Net":"5"}"#),
        broker(BrokerErrorKind::Unclassified)
    );
    assert_eq!(
        read(200, r#"{"Error":"x","Net":"5"}"#),
        broker(BrokerErrorKind::Unclassified)
    );
    assert_eq!(read(200, "<html>"), ReadError::Unreadable);
    let lost = run(nobody().funds(&session("http://127.0.0.1:9")));
    assert_eq!(lost.err(), Some(ReadError::NoAnswer));
    // A token of another shape is not a session of Kotak's.
    let mut odd = session("http://127.0.0.1:9");
    odd.token = AccessToken::new("trade-token".to_owned());
    let odd = run(nobody().funds(&odd));
    assert_eq!(odd.err(), Some(ReadError::SignInNeeded));
}

// ----------------------------------------------------- the order's checks

#[test]
fn a_previous_close_is_what_the_change_is_from() {
    let keys = ["nse_cm|1333", "nse_fo|61304", "nse_cm|1333", "bse_cm|1"].map(ToOwned::to_owned);
    let quote = |token: &str, segment: &str, last: &str, change: &str| {
        json!({"exchange_token": token, "display_symbol": "X", "exchange": segment, "ltp": last,
            "change": change, "ohlc": {"close": "1"}})
    };
    let answer = json!([
        quote("1333", "nse_cm", "801.6000", "8.4000"),
        quote("61304", "nse_fo", "2112.5", ""),
        quote("1", "bse_cm", "0.0000", "0"),
        quote("99", "nse_cm", "5", "1"),
    ]);
    let server = stand_in(&[(200, &answer.to_string())]);
    let prices = run(server.kotak().prices(&server.session(), &keys)).expect("prices");
    assert_eq!(prices["nse_cm|1333"].last, number("801.6"));
    assert_eq!(prices["nse_cm|1333"].previous_close, Some(number("793.2")));
    assert_eq!(prices["nse_fo|61304"].previous_close, None);
    assert_eq!(prices.len(), 2, "what was not asked or has no price is out");
    let sent = server.sent();
    let asked = "GET /script-details/1.0/quotes/neosymbol/\
        bse_cm%7C1,nse_cm%7C1333,nse_fo%7C61304/all ";
    assert!(sent[0].starts_with(asked), "{sent:?}");
    let head = sent[0].to_ascii_lowercase();
    // The app's key alone reads prices.
    assert!(head.contains("authorization: app-key\r\n"), "{head}");
    assert!(!head.contains("trade-token"), "{head}");

    // An index goes by its name.
    let index = json!([quote("Nifty 50", "nse_cm", "24500", "10")]).to_string();
    let server = stand_in(&[(200, &index)]);
    let nifty = "nse_cm|Nifty 50".to_owned();
    let prices = run(server
        .kotak()
        .prices(&server.session(), std::slice::from_ref(&nifty)));
    assert_eq!(prices.expect("prices")[&nifty].last, number("24500"));
    assert!(server.sent()[0].contains("/neosymbol/nse_cm%7CNifty%2050/all "));

    // Fifty to a question.
    let many: Vec<_> = (1..52).map(|n| format!("nse_cm|{n}")).collect();
    let server = stand_in(&[(200, "[]"), (200, "[]")]);
    let none = run(server.kotak().prices(&server.session(), &many)).expect("prices");
    assert!(none.is_empty());
    assert_eq!(server.sent().len(), 2);
    let session = session("http://127.0.0.1:9");
    for odd in [
        "nse_com|1",
        "nse_cm|../x",
        "nse_cm",
        "NSE_CM|1",
        "nse_fo|Nifty 50",
    ] {
        let odd = run(nobody().prices(&session, &[odd.to_owned()]));
        assert_eq!(odd.err(), Some(ReadError::Unsupported));
    }
    let server = stand_in(&[(200, r#"{"stat":"Ok"}"#)]);
    let odd = run(server.kotak().prices(&server.session(), &keys));
    assert_eq!(odd.err(), Some(ReadError::Unreadable));
}

#[test]
fn the_days_files_are_kotaks_own() {
    let files = |site: &str| {
        [
            "nse_cm_old.csv",
            "nse_cm-v1.csv",
            "nse_fo.csv",
            "nse_com.csv",
            "bse_cm-v1.csv",
            "bse_fo.csv",
        ]
        .map(|name| format!("{site}/2026-12-29/transformed/{name}"))
    };
    let asked = |listed: &[String]| {
        let answer = json!({"data": {"filesPaths": listed, "baseFolder": "x"}}).to_string();
        let server = stand_in(&[(200, &answer)]);
        let found = run(server.kotak().contract_files(&server.session()));
        (found, server.sent())
    };
    let own = files("https://lapi.kotaksecurities.com/wso2-scripmaster/v1/prod");
    let (found, sent) = asked(&own);
    let [_, shares, contracts, _, bse, bse_contracts] = &own;
    let four = [shares, contracts, bse, bse_contracts].map(Clone::clone);
    assert_eq!(found, Ok(four));
    let head = sent[0].to_ascii_lowercase();
    assert!(head.starts_with("get /script-details/1.0/masterscrip/file-paths "));
    assert!(head.contains("authorization: app-key\r\n"), "{head}");
    assert!(!head.contains("trade-token"), "{head}");

    let odd = Err(ReadError::Unreadable);
    assert_eq!(asked(&own[..5]).0, odd, "one is missing");
    for elsewhere in ["https://example.com", "http://lapi.kotaksecurities.com"] {
        assert_eq!(asked(&files(elsewhere)).0, odd, "{elsewhere}");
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
    let answer = json!({"avlCash": "38.19", "totMrgnUsd": "34.28", "mrgnUsd": "18.78",
        "ordMrgn": "15.50", "rmsVldtd": "NOT_OK", "reqdMrgn": "0", "insufFund": "3",
        "stat": "Ok", "stCode": 200})
    .to_string();
    let server = stand_in(&[
        (200, &answer),
        (200, &answer),
        (200, r#"{"stat":"Ok","stCode":200}"#),
    ]);
    let (account, session) = (server.kotak(), server.session());
    let limit = asked("nse_fo|61304", Product::Nrml, Some("120.50"));
    // What is missing from the account does not change what it needs.
    assert_eq!(run(account.margin(&session, &limit)), Ok(number("15.50")));
    let market = asked("nse_cm|14366", Product::Mtf, None);
    assert!(run(account.margin(&session, &market)).is_ok());
    assert_eq!(
        run(account.margin(&session, &limit)),
        Err(ReadError::Unreadable),
        "never zero"
    );
    let sent = server.sent();
    assert!(
        sent[0].starts_with("POST /quick/user/check-margin "),
        "{sent:?}"
    );
    assert_eq!(
        form(&sent[0]),
        json!({"exSeg": "nse_fo", "prc": "120.5", "prcTp": "L", "prod": "NRML", "qty": "65",
            "tok": "61304", "trnsTp": "S", "trgPrc": "0", "brkName": "KOTAK",
            "brnchId": "ONLINE"})
    );
    let market = form(&sent[1]);
    assert_eq!(
        (&market["prcTp"], &market["prc"], &market["prod"]),
        (&json!("MKT"), &json!("0"), &json!("MTF"))
    );
    // Kotak does not say if a commodity's quantity is in lots or units.
    let gold = run(account.margin(&session, &asked("mcx_fo|4321", Product::Nrml, None)));
    assert_eq!(gold, Err(ReadError::Unsupported));
}

#[test]
fn what_kotak_is_not_asked_for_yet_is_unsupported() {
    let (account, session) = (nobody(), session("http://127.0.0.1:9"));
    let none = run(account.greeks(&session, &[])).expect("nothing to ask");
    assert!(none.is_empty());
    let one = run(account.greeks(&session, &["nse_fo|1".to_owned()]));
    assert_eq!(one.err(), Some(ReadError::Unsupported));
    let index = run(account.index_contracts(&session, "NIFTY", date!(2026 - 12 - 29)));
    assert_eq!(index.err(), Some(ReadError::Unsupported));
}
