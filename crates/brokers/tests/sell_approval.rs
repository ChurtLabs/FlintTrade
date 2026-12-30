//! The depository's approval for selling shares, at each broker, against a
//! stand-in server on loopback. Every token and account here is made up; the
//! answers have the shapes of the brokers' own documentation.

mod support;

use flinttrade_brokers::approval::{
    ApprovalPage, ApprovalWay, Approvals, Approved, SellApproval, ToApprove,
};
use flinttrade_brokers::dhan::DhanAccount;
use flinttrade_brokers::groww::GrowwAccount;
use flinttrade_brokers::indmoney::IndMoneyAccount;
use flinttrade_brokers::upstox::UpstoxAccount;
use flinttrade_brokers::zerodha::ZerodhaAccount;
use flinttrade_brokers::{AccessToken, BrokerSession, ReadError};
use flinttrade_core::accounts::book::Book;
use support::{number, run, stand_in};
use time::Date;
use time::macros::{date, datetime};
use upstox_client::apis::configuration::Configuration;

const TODAY: Date = date!(2026 - 12 - 30);

fn session(token: &str) -> BrokerSession {
    BrokerSession {
        user_id: "1000000001".to_owned(),
        token: AccessToken::new(token.to_owned()),
        read_only: false,
        expires_at: datetime!(2026-12-31 06:00 +5:30),
    }
}

fn share(isin: &str, units: u32) -> ToApprove {
    ToApprove {
        isin: isin.to_owned(),
        units,
    }
}

fn shares(answer: &Approvals) -> &Book<Approved> {
    answer.shares.as_ref().expect("the broker tells")
}

#[test]
fn dhan_says_how_many_of_each_share_are_approved() {
    let one = r#"{"clientId":"1000000001","isin":"INE001A01036","totalQty":"10","aprvdQty":"4",
        "status":"SUCCESS","remark":"eDIS transaction done successfully"}"#;
    // Its documents show one share's answer and not what `ALL` gives.
    for body in [one.to_owned(), format!("[{one}]")] {
        let server = stand_in(&[(200, &body)]);
        let account = DhanAccount::new(&server.base).expect("client");
        let answer = run(account.approvals(&session("day-token"), TODAY)).expect("read");
        assert_eq!((answer.way, answer.pin), (ApprovalWay::Page, true));
        assert_eq!(answer.needed, None, "Dhan does not say");
        assert!(shares(&answer).is_whole());
        let share = Approved {
            isin: "INE001A01036".to_owned(),
            held: number("10"),
            approved: number("4"),
        };
        assert_eq!(shares(&answer).rows, [share]);
        assert!(server.sent()[0].starts_with("GET /v2/edis/inquire/ALL "));
    }
    let server = stand_in(&[(200, r#"[{"isin":"INE001A01036","totalQty":"10"}]"#)]);
    let account = DhanAccount::new(&server.base).expect("client");
    let answer = run(account.approvals(&session("day-token"), TODAY)).expect("read");
    assert!(
        !shares(&answer).is_whole(),
        "no figure is not zero approved"
    );
}

#[test]
fn dhan_sends_the_pin_and_gives_the_depositorys_form() {
    let form = r#"{"dhanClientId":"1000000001","edisFormHtml":"<form action=\\\"https://edis.example/\\\">\\n<b>x</b></form>"}"#;
    let server = stand_in(&[(202, ""), (200, form)]);
    let account = DhanAccount::new(&server.base).expect("client");
    let session = session("day-token");
    run(account.send_pin(&session)).expect("sent");
    let asked = [share("INE001A01036", 3), share("INE002A01018", 1)];
    let page = run(account.approval_page(&session, &asked)).expect("page");
    let expected = "<form action=\"https://edis.example/\"> <b>x</b></form>";
    assert_eq!(page, ApprovalPage::Html(expected.to_owned()));
    let sent = server.sent();
    assert!(sent[0].starts_with("GET /v2/edis/tpin "), "{}", sent[0]);
    assert!(
        sent[1].starts_with("POST /v2/edis/bulkform "),
        "{}",
        sent[1]
    );
    let body = sent[1].split("\r\n\r\n").nth(1).expect("body");
    let body: serde_json::Value = serde_json::from_str(body).expect("json");
    assert_eq!(
        body,
        serde_json::json!({"isin": ["INE001A01036", "INE002A01018"],
            "exchange": "ALL", "segment": "EQ", "bulk": true})
    );
}

#[test]
fn dhan_without_a_form_is_unreadable_and_a_refusal_is_passed_on() {
    let refused = r#"{"errorType":"T","errorCode":"DH-901","errorMessage":"m"}"#;
    let server = stand_in(&[(200, r#"{"edisFormHtml":" "}"#), (401, refused)]);
    let account = DhanAccount::new(&server.base).expect("client");
    let session = session("day-token");
    let asked = [share("INE001A01036", 3)];
    let page = run(account.approval_page(&session, &asked));
    assert_eq!(page, Err(ReadError::Unreadable));
    let pin = run(account.send_pin(&session));
    assert_eq!(pin, Err(ReadError::SignInNeeded));
}

#[test]
fn zerodha_counts_only_todays_approval() {
    let row = |isin: &str, approved: i64, on: &str| {
        format!(
            r#"{{"tradingsymbol":"X","exchange":"NSE","isin":"{isin}","quantity":10,
            "authorised_quantity":{approved},"authorised_date":{on}}}"#
        )
    };
    let rows = [
        row("INE001A01036", 6, r#""2026-12-30 00:00:00""#),
        row("INE002A01018", 6, r#""2026-12-29 00:00:00""#),
        row("INE009A01021", 0, "null"),
    ];
    let body = format!(r#"{{"status":"success","data":[{}]}}"#, rows.join(","));
    let server = stand_in(&[(200, &body)]);
    let account = ZerodhaAccount::new(&server.base);
    let answer = run(account.approvals(&session("appkey:token"), TODAY)).expect("read");
    assert_eq!((answer.way, answer.pin), (ApprovalWay::Page, false));
    let approved: Vec<_> = shares(&answer).rows.iter().map(|s| s.approved).collect();
    assert_eq!(approved, [number("6"), number("0"), number("0")]);
}

#[test]
fn zerodha_gives_its_own_page_for_the_shares_asked_for() {
    let body = r#"{"status":"success","data":{"request_id":"na8QgCeQm05U"}}"#;
    let server = stand_in(&[(200, body)]);
    let account = ZerodhaAccount::new(&server.base);
    let asked = [share("INE001A01036", 3), share("INE002A01018", 1)];
    let page = run(account.approval_page(&session("appkey:token"), &asked)).expect("page");
    let url = "https://kite.zerodha.com/connect/portfolio/authorise/holdings/appkey/na8QgCeQm05U";
    assert_eq!(page, ApprovalPage::Url(url.to_owned()));
    let sent = &server.sent()[0];
    assert!(
        sent.starts_with("POST /portfolio/holdings/authorise "),
        "{sent}"
    );
    let form = "isin=INE001A01036&quantity=3&isin=INE002A01018&quantity=1";
    assert!(sent.ends_with(form), "{sent}");
    let pin = run(account.send_pin(&session("appkey:token")));
    assert_eq!(pin, Err(ReadError::Unsupported), "Kite's page does that");
}

#[test]
fn an_id_that_would_change_the_page_is_not_opened() {
    let body = r#"{"status":"success","data":{"request_id":"../../x?y"}}"#;
    let server = stand_in(&[(200, body)]);
    let account = ZerodhaAccount::new(&server.base);
    let page = run(account.approval_page(&session("appkey:token"), &[share("INE001A01036", 3)]));
    assert_eq!(page, Err(ReadError::Unreadable));
}

#[test]
fn upstox_and_indmoney_say_whether_an_approval_is_needed() {
    let upstox = |poa: &str, ddpi: &str| {
        let body = format!(r#"{{"status":"success","data":{{"poa":{poa},"ddpi":{ddpi}}}}}"#);
        let server = stand_in(&[(200, &body)]);
        let mut configuration = Configuration::new();
        configuration.base_path.clone_from(&server.base);
        configuration.client = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("client");
        let account = UpstoxAccount::new(configuration);
        let answer = run(account.approvals(&session("token"), TODAY)).expect("read");
        assert_eq!(answer.way, ApprovalWay::BrokersApp);
        answer.needed
    };
    assert_eq!(upstox("true", "false"), Some(false));
    assert_eq!(upstox("false", "true"), Some(false));
    assert_eq!(upstox("false", "false"), Some(true));
    assert_eq!(upstox("false", "null"), None, "not told is not no");

    let indmoney = |more: &str| {
        let body = format!(r#"{{"status":"success","data":{{"user_id":"1"{more}}}}}"#);
        let server = stand_in(&[(200, &body)]);
        let account = IndMoneyAccount::new(&server.base, &server.base).expect("client");
        run(account.approvals(&session("token"), TODAY))
            .expect("read")
            .needed
    };
    assert_eq!(indmoney(r#","is_ddpi_active":true"#), Some(false));
    assert_eq!(indmoney(r#","is_ddpi_active":false"#), Some(true));
    assert_eq!(indmoney(""), None);
}

#[test]
fn a_broker_that_offers_nothing_is_asked_nothing() {
    let account = GrowwAccount::new("http://127.0.0.1:9").expect("client");
    let session = session("token");
    let answer = run(account.approvals(&session, TODAY)).expect("told");
    assert_eq!((answer.way, answer.needed), (ApprovalWay::BrokersApp, None));
    let page = run(account.approval_page(&session, &[share("INE001A01036", 3)]));
    assert_eq!(page, Err(ReadError::Unsupported));
}
