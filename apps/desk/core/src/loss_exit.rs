//! The broker's own daily loss exit on a Live account: how it stands, in
//! words, and what turning it on or off sends.
//!
//! The engine keeps it set and never replaces one the person set at the
//! broker. The desk only says what the engine told.

use flinttrade_core::Decimal;
use flinttrade_view::live_orders::{LossExitSet, LossExitTold};
use flinttrade_view::{en_in, system::Tone, words::loss_exit as w};
use serde::Deserialize;

use crate::engine::client::AccountId;

/// A press that turns it on or off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    /// The account.
    pub account: AccountId,
    /// On, or off.
    pub on: bool,
}

/// The body that asks how it is on `account`, or turns it `on` or off.
#[must_use]
pub fn body(account: &AccountId, on: Option<bool>) -> Vec<u8> {
    let mut ask = serde_json::json!({"broker": account.adapter, "account_id": account.account});
    if let Some(on) = on {
        ask["on"] = on.into();
    }
    ask.to_string().into_bytes()
}

/// What the engine answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Told {
    /// How it stands.
    Stands(LossExitTold),
    /// This broker has none, or this engine doesn't know of any.
    None,
    /// Refused or not read, and why.
    Refused(String),
}

#[derive(Deserialize)]
struct Refusal {
    message: String,
}

/// The engine's answer read; `None` when the sign-in is over.
#[must_use]
pub fn read_answer(status: u16, body: &[u8]) -> Option<Told> {
    let refused = || {
        serde_json::from_slice::<Refusal>(body)
            .map_or_else(|_| w::FAILED.to_owned(), |refusal| refusal.message)
    };
    Some(match status {
        401 => return None,
        200 => serde_json::from_slice(body)
            .map_or_else(|_| Told::Refused(w::FAILED.to_owned()), Told::Stands),
        404 | 405 | 501 => Told::None,
        _ => Told::Refused(refused()),
    })
}

/// `₹12,500`, with paise only where there are any.
fn rupees(amount: Decimal) -> String {
    let places = u32::from(!amount.fract().is_zero()) * 2;
    en_in::rupees(amount, places)
}

/// How it stands, in words.
#[must_use]
pub fn standing(told: &LossExitTold) -> (String, Tone) {
    let elsewhere = |set: &LossExitSet| {
        w::elsewhere(
            set.loss.map(rupees).as_deref(),
            set.profit.map(rupees).as_deref(),
        )
    };
    // Why it isn't on comes first: what the broker has may be an old one.
    if told.asked_for
        && let Some(code) = &told.waiting_for
    {
        // One the person set keeps its own figures in the words.
        return match &told.at_broker {
            Some(set) if code == "set_elsewhere" && !set.set_here => (elsewhere(set), Tone::Plain),
            _ => (w::waiting(code).to_owned(), Tone::Warn),
        };
    }
    match &told.at_broker {
        _ if !told.read => (w::NOT_READ.to_owned(), Tone::Warn),
        Some(set) if set.set_here => match set.loss {
            Some(loss) if told.asked_for => (w::on(&rupees(loss)), Tone::Good),
            _ => (elsewhere(set), Tone::Plain),
        },
        Some(set) => (elsewhere(set), Tone::Plain),
        None if told.asked_for => (w::SOON.to_owned(), Tone::Plain),
        None => (w::OFF.to_owned(), Tone::Plain),
    }
}

/// What a press came to, in words, and whether it was done.
#[must_use]
pub fn told_of_turn(on: bool, answer: Option<Told>) -> (String, bool) {
    match answer {
        None => (w::LOST.to_owned(), false),
        Some(Told::Refused(why)) => (why, false),
        Some(Told::Stands(told)) if told.asked_for == on => {
            let done = if on { w::TURNED_ON } else { w::TURNED_OFF };
            (done.to_owned(), true)
        }
        Some(Told::Stands(_) | Told::None) => (w::FAILED.to_owned(), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn told(answer: &Value) -> LossExitTold {
        match read_answer(200, answer.to_string().as_bytes()) {
            Some(Told::Stands(told)) => told,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn it_says_on_only_when_the_broker_has_the_one_set_here() {
        let here = json!({"loss": "12500", "profit": null, "set_here": true});
        let on = json!({"status": "success", "asked_for": true, "read": true,
            "at_broker": here, "waiting_for": null});
        assert_eq!(standing(&told(&on)), (w::on("\u{20b9}12,500"), Tone::Good));
        for (part, value) in [
            ("read", json!(false)),
            ("at_broker", Value::Null),
            ("waiting_for", json!("not_confirmed")),
            ("waiting_for", json!("something_new")),
            ("asked_for", json!(false)),
            (
                "at_broker",
                json!({"loss": "9000", "profit": "100", "set_here": false}),
            ),
        ] {
            let mut other = on.clone();
            other[part] = value;
            assert_ne!(standing(&told(&other)).1, Tone::Good, "{part}");
        }
    }

    #[test]
    fn a_broker_without_one_is_not_a_failure() {
        assert_eq!(read_answer(501, b"{}"), Some(Told::None));
        assert_eq!(read_answer(401, b"{}"), None);
        let why = br#"{"code":"loss_exit_not_ended","message":"Try again."}"#;
        assert_eq!(
            read_answer(503, why),
            Some(Told::Refused("Try again.".to_owned()))
        );
        assert_eq!(
            read_answer(200, b"[]"),
            Some(Told::Refused(w::FAILED.to_owned()))
        );
    }

    #[test]
    fn a_press_is_done_only_when_the_engine_says_so() {
        let stands = |asked_for| {
            Some(Told::Stands(LossExitTold {
                asked_for,
                ..LossExitTold::default()
            }))
        };
        assert!(told_of_turn(true, stands(true)).1);
        assert!(told_of_turn(false, stands(false)).1);
        assert!(!told_of_turn(false, stands(true)).1);
        assert_eq!(told_of_turn(true, None), (w::LOST.to_owned(), false));
    }

    #[test]
    fn only_a_press_says_on_or_off() {
        let account = AccountId {
            adapter: "dhan".into(),
            account: "A1".into(),
        };
        let read: Value = serde_json::from_slice(&body(&account, None)).expect("json");
        assert_eq!(read, json!({"broker": "dhan", "account_id": "A1"}));
        let off: Value = serde_json::from_slice(&body(&account, Some(false))).expect("json");
        assert_eq!(off["on"], false);
    }
}
