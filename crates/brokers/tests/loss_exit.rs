//! The day's loss at which a broker closes positions itself, against a
//! stand-in. The answers have the shapes of the broker's documentation.

mod support;

use flinttrade_brokers::dhan::DhanAccount;
use flinttrade_brokers::groww::GrowwAccount;
use flinttrade_brokers::loss_exit::{LossExit, LossExits, takes};
use flinttrade_brokers::{AccessToken, BrokerSession, ReadError};
use flinttrade_core::brokers::Broker;
use serde_json::{Value, json};
use support::{number, run, stand_in};
use time::macros::datetime;

fn session() -> BrokerSession {
    BrokerSession {
        user_id: "1000000001".to_owned(),
        token: AccessToken::new("made-up-token".to_owned()),
        read_only: false,
        expires_at: datetime!(2026-12-30 03:30 +5:30),
    }
}

#[test]
fn dhan_is_given_the_loss_alone_for_intraday_and_derivatives() {
    let server = stand_in(&[
        (
            200,
            r#"{"pnlExitStatus":"ACTIVE","message":"P&L based exit configured successfully"}"#,
        ),
        (200, r#"{"pnlExitStatus":"DISABLED","message":"stopped"}"#),
    ]);
    let dhan = DhanAccount::new(&server.base).expect("client");
    run(dhan.set_loss_exit(&session(), number("12500"))).expect("set");
    run(dhan.end_loss_exit(&session())).expect("ended");
    let sent = server.sent();
    assert!(sent[0].starts_with("POST /v2/pnlExit "), "{}", sent[0]);
    let body = sent[0].split("\r\n\r\n").nth(1).expect("body");
    // No profit is named: a zero might read as one to take at once. Dhan's
    // own kill switch would refuse FlintTrade's closing orders.
    assert_eq!(
        serde_json::from_str::<Value>(body).expect("json"),
        json!({"dhanClientId": "1000000001", "lossValue": 12500,
            "productType": ["INTRADAY"], "enableKillSwitch": false})
    );
    assert!(sent[1].starts_with("DELETE /v2/pnlExit "), "{}", sent[1]);
}

#[test]
fn what_dhan_has_set_is_read_whole_or_not_at_all() {
    let set = |loss: Option<&str>, profit: Option<&str>| {
        Ok(Some(LossExit {
            loss: loss.map(number),
            profit: profit.map(number),
        }))
    };
    for (answer, read) in [
        (
            r#"{"pnlExitStatus":"ACTIVE","profit":"1500.0","loss":"500.0","productType":["INTRADAY"]}"#,
            set(Some("500"), Some("1500")),
        ),
        // A sign is not documented, and a zero is no amount.
        (
            r#"{"pnlExitStatus":"ACTIVE","profit":0,"loss":-500}"#,
            set(Some("500"), None),
        ),
        (r#"{"pnlExitStatus":"INACTIVE","loss":"500.0"}"#, Ok(None)),
        (r#"{"pnlExitStatus":"DISABLED"}"#, Ok(None)),
        ("{}", Ok(None)),
        ("", Ok(None)),
        (
            r#"{"pnlExitStatus":"PAUSED","loss":"500.0"}"#,
            Err(ReadError::Unreadable),
        ),
        (r#"{"loss":"500.0"}"#, Err(ReadError::Unreadable)),
        (
            r#"{"pnlExitStatus":"ACTIVE","loss":"lots"}"#,
            Err(ReadError::Unreadable),
        ),
        ("[]", Err(ReadError::Unreadable)),
    ] {
        let server = stand_in(&[(200, answer)]);
        let dhan = DhanAccount::new(&server.base).expect("client");
        assert_eq!(run(dhan.loss_exit(&session())), read, "{answer}");
    }
}

#[test]
fn an_answer_that_does_not_say_it_is_set_is_not_taken_for_one() {
    for answer in ["{}", r#"{"pnlExitStatus":"INACTIVE"}"#] {
        let server = stand_in(&[(200, answer)]);
        let dhan = DhanAccount::new(&server.base).expect("client");
        assert_eq!(
            run(dhan.set_loss_exit(&session(), number("500"))),
            Err(ReadError::Unreadable)
        );
    }
}

#[test]
fn a_broker_without_one_is_never_asked() {
    assert!(takes(Broker::Dhan) && !takes(Broker::Groww));
    let groww = GrowwAccount::new("http://127.0.0.1:9").expect("client");
    let asked = run(groww.set_loss_exit(&session(), number("500")));
    assert_eq!(asked, Err(ReadError::Unsupported));
}
