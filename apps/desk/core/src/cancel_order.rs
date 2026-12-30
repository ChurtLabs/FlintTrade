//! Cancelling one order that has not filled, and what the engine's answer
//! means.
//!
//! The engine decides where by the session's signed mode claim, as it does
//! for a new order: in Practice the Practice account's order goes, in Live
//! the broker's. The kill switch and the breaker never hold a cancel.

use flinttrade_core::codes::Mode;
use flinttrade_view::words::cancel as w;
use serde::{Deserialize, Serialize};

use crate::engine::client::AccountId;

/// One order to cancel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cancel {
    /// The order's id.
    pub order_id: String,
    /// What it is an order for, for the notices.
    pub symbol: String,
    /// The broker account it is at, or `None` for a Practice order.
    pub account: Option<AccountId>,
}

#[derive(Serialize)]
struct Body<'a> {
    order_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    broker: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    account_id: Option<&'a str>,
}

impl Cancel {
    /// The mode the session must be in.
    #[must_use]
    pub const fn mode(&self) -> Mode {
        if self.account.is_some() {
            Mode::Live
        } else {
            Mode::Practice
        }
    }

    /// The JSON the engine reads.
    #[must_use]
    pub fn body(&self) -> Vec<u8> {
        let account = self.account.as_ref();
        serde_json::to_vec(&Body {
            order_id: &self.order_id,
            broker: account.map(|a| a.adapter.as_str()),
            account_id: account.map(|a| a.account.as_str()),
        })
        .unwrap_or_default()
    }
}

/// What a row's Cancel button posts, before the order's id.
pub const PRESS: &str = "cancel:";

/// The last cell of an order's row: its words, and what it posts when it is
/// a button. Nothing for an order that is done or has no id, and words alone
/// for one of `asked`, whose cancel has not been answered.
#[must_use]
pub fn button(id: &str, open: bool, asked: &[String]) -> (&'static str, Option<String>) {
    if !open || id.is_empty() {
        ("", None)
    } else if asked.iter().any(|one| one == id) {
        (w::CANCELLING, None)
    } else {
        (w::CANCEL, Some(format!("{PRESS}{id}")))
    }
}

/// What the engine did about a cancel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CancelAnswer {
    /// The order is cancelled.
    Cancelled,
    /// The broker was asked. It may still fill until the broker confirms.
    Asked,
    /// Refused, in the engine's words when it gave them: the order stands.
    Refused(String),
    /// Nobody can say.
    Unknown,
}

#[derive(Deserialize)]
struct Told {
    #[serde(default)]
    status: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    cancel_confirmed: bool,
    #[serde(default)]
    order_outcome: Option<String>,
    #[serde(default)]
    dispatch_outcome: Option<String>,
}

/// What an answer with `status` and `body` means. `None` when it says the
/// session has ended (401): nothing was cancelled.
#[must_use]
pub fn read_answer(status: u16, body: &[u8]) -> Option<CancelAnswer> {
    if status == 401 {
        return None;
    }
    let Ok(told) = serde_json::from_slice::<Told>(body) else {
        return Some(CancelAnswer::Unknown);
    };
    if status == 200 {
        return Some(match told.status.as_str() {
            "success" if told.cancel_confirmed => CancelAnswer::Cancelled,
            "success" => CancelAnswer::Asked,
            _ => CancelAnswer::Unknown,
        });
    }
    if told.order_outcome.as_deref() == Some("unknown") {
        return Some(CancelAnswer::Unknown);
    }
    let never_left = told.dispatch_outcome.as_deref() == Some("refused_before_dispatch");
    // A 5xx without those words can come after the broker was asked.
    Some(
        if never_left || (400..500).contains(&status) || status == 503 {
            CancelAnswer::Refused(crate::practice_order::plain(&told.message))
        } else {
            CancelAnswer::Unknown
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_live_cancel_names_its_account_and_a_practice_one_names_none() {
        let mut cancel = Cancel {
            order_id: "SB-7".to_owned(),
            symbol: "ITC".to_owned(),
            account: None,
        };
        assert_eq!(cancel.mode(), Mode::Practice);
        assert_eq!(cancel.body(), br#"{"order_id":"SB-7"}"#);
        cancel.account = Some(AccountId {
            adapter: "upstox".to_owned(),
            account: "main".to_owned(),
        });
        assert_eq!(cancel.mode(), Mode::Live);
        assert_eq!(
            cancel.body(),
            br#"{"order_id":"SB-7","broker":"upstox","account_id":"main"}"#
        );
    }

    #[test]
    fn only_an_open_order_with_an_id_has_a_button() {
        let asked = ["B".to_owned()];
        assert_eq!(
            button("A", true, &asked),
            (w::CANCEL, Some("cancel:A".to_owned()))
        );
        assert_eq!(button("B", true, &asked), (w::CANCELLING, None));
        assert_eq!(button("A", false, &[]), ("", None));
        assert_eq!(button("", true, &[]), ("", None));
    }

    #[test]
    fn only_a_confirmed_cancel_reads_as_cancelled() {
        let read = |status, body: &str| read_answer(status, body.as_bytes());
        assert_eq!(
            read(200, r#"{"status":"success","cancel_confirmed":true}"#),
            Some(CancelAnswer::Cancelled)
        );
        assert_eq!(
            read(200, r#"{"status":"success","cancel_confirmed":false}"#),
            Some(CancelAnswer::Asked)
        );
        assert_eq!(
            read(404, r#"{"status":"error","message":"No such order."}"#),
            Some(CancelAnswer::Refused("No such order.".to_owned()))
        );
        assert_eq!(
            read(
                501,
                r#"{"message":"Not sent.","dispatch_outcome":"refused_before_dispatch"}"#
            ),
            Some(CancelAnswer::Refused("Not sent.".to_owned()))
        );
        for (status, body) in [
            (500, r#"{"message":"x","order_outcome":"unknown"}"#),
            (502, r#"{"message":"x"}"#),
            (200, "not json"),
            (400, r#"{"message":"x","order_outcome":"unknown"}"#),
        ] {
            assert_eq!(read(status, body), Some(CancelAnswer::Unknown), "{status}");
        }
        assert_eq!(read(401, "{}"), None);
    }
}
