//! What works once a broker account is signed in, as the last step of the
//! sign-in shows it: each read tried just now, and that Live stays locked.

use flinttrade_core::ist::IstDateTime;
use flinttrade_view::{
    brokers::Brokers, engine::AccountList, system::Tone, words::broker_sign_in as w,
};

use crate::engine::client::{AccountHeld, Held, PortfolioSnapshot};

/// One part, and how it went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Works {
    /// What was tried.
    pub part: &'static str,
    /// How it went.
    pub result: &'static str,
    /// How that looks.
    pub tone: Tone,
    /// A line on it.
    pub detail: Option<String>,
}

fn row<T>(part: &'static str, held: &Held<T>, said: impl FnOnce(&T) -> String) -> Works {
    let (result, tone, detail) = match held {
        Held::Read(read) => (w::WORKS, Tone::Good, Some(said(read))),
        Held::Closed => (w::CLOSED, Tone::Warn, Some(w::CLOSED_DETAIL.to_owned())),
        Held::Unsupported => (w::NOT_OFFERED, Tone::Plain, None),
        Held::SignInNeeded | Held::NotAllowed | Held::NoAnswer => (w::NO_ANSWER, Tone::Warn, None),
    };
    Works {
        part,
        result,
        tone,
        detail,
    }
}

const fn count<T>(list: &AccountList<T>) -> usize {
    list.rows.len() + list.unread.len()
}

/// The rows for the account just signed in, from the reads tried on it.
#[must_use]
pub fn what_works(held: &AccountHeld, snapshot: &PortfolioSnapshot) -> Vec<Works> {
    let brokers = Brokers {
        accounts: snapshot.accounts.read(),
        ..Brokers::default()
    };
    let until = snapshot.accounts.read().and_then(|list| {
        let at = list
            .accounts
            .iter()
            .position(|a| a.adapter_id == held.id.adapter && a.account_id == held.id.account)?;
        brokers.account_rows().into_iter().nth(at)?.detail
    });
    vec![
        Works {
            part: w::ROW_SIGN_IN,
            result: w::WORKS,
            tone: Tone::Good,
            detail: until,
        },
        row(w::ROW_FUNDS, &held.funds, |_| w::READ_DETAIL.to_owned()),
        row(w::ROW_HOLDINGS, &held.holdings, |list| {
            w::holdings(count(list))
        }),
        row(w::ROW_POSITIONS, &held.positions, |list| {
            w::positions(count(list))
        }),
        Works {
            part: w::ROW_LIVE,
            result: w::LOCKED,
            tone: Tone::Plain,
            detail: Some(w::LOCKED_DETAIL.to_owned()),
        },
    ]
}

/// Whether an account is signed in now by a sign-in made after `before`,
/// the end of its session (or no session) when the broker's page opened.
#[must_use]
pub fn signed_in_since(
    account: &flinttrade_view::engine::VaultAccount,
    before: Option<&serde_json::Number>,
) -> bool {
    account.has_session == Some(true) && (before.is_none() || account.expires_at.as_ref() != before)
}

/// How long the engine keeps a broker's page open for the person.
pub const PAGE_OPEN: std::time::Duration = std::time::Duration::from_secs(600);

/// Whether a page opened at `since` still counts at `now`.
#[must_use]
pub fn page_still_open(since: IstDateTime, now: IstDateTime) -> bool {
    let gone = now.unix_millis() - since.unix_millis();
    i64::try_from(PAGE_OPEN.as_millis()).is_ok_and(|most| gone < most)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::client::{AccountId, Part};
    use flinttrade_view::engine::{VaultAccount, VaultAccounts};

    fn account(session: bool, ends: Option<i64>) -> VaultAccount {
        serde_json::from_value(serde_json::json!({
            "adapter_id": "upstox", "account_id": "AB1234",
            "has_session": session, "expires_at": ends,
        }))
        .expect("an account")
    }

    #[test]
    fn a_new_session_is_told_from_the_one_before() {
        let old = serde_json::Number::from(1_798_000_000);
        assert!(!signed_in_since(&account(false, None), None));
        assert!(signed_in_since(&account(true, Some(1_798_000_000)), None));
        assert!(!signed_in_since(
            &account(true, Some(1_798_000_000)),
            Some(&old)
        ));
        assert!(signed_in_since(
            &account(true, Some(1_798_090_000)),
            Some(&old)
        ));
    }

    #[test]
    fn what_works_says_each_part_and_that_live_stays_locked() {
        let held = AccountHeld {
            id: AccountId {
                adapter: "upstox".into(),
                account: "AB1234".into(),
            },
            funds: Held::Closed,
            holdings: Held::Read(AccountList {
                rows: Vec::new(),
                unread: Vec::new(),
            }),
            positions: Held::NoAnswer,
            loans: None,
        };
        let now = IstDateTime::new(
            time::macros::date!(2026 - 12 - 29),
            time::macros::time!(10:41),
        );
        let snapshot = PortfolioSnapshot {
            catalogue: Part::NotOpen,
            accounts: Part::Read(VaultAccounts {
                accounts: vec![account(true, Some(1_798_063_200))],
            }),
            held: Some(held.clone()),
            read_at: now,
        };
        let rows = what_works(&held, &snapshot);
        let said: Vec<_> = rows.iter().map(|r| (r.part, r.result)).collect();
        assert_eq!(
            said,
            [
                (w::ROW_SIGN_IN, w::WORKS),
                (w::ROW_FUNDS, w::CLOSED),
                (w::ROW_HOLDINGS, w::WORKS),
                (w::ROW_POSITIONS, w::NO_ANSWER),
                (w::ROW_LIVE, w::LOCKED),
            ]
        );
        assert!(
            rows[0]
                .detail
                .as_deref()
                .is_some_and(|d| d.starts_with("Session until"))
        );
        assert_eq!(rows[2].detail.as_deref(), Some("0 holdings"));
        let later = |minutes: i64| now.unix_millis() + minutes * 60_000;
        let at = |millis| IstDateTime::from_unix_millis(millis).expect("a time");
        assert!(page_still_open(now, at(later(9))));
        assert!(!page_still_open(now, at(later(10))));
    }
}
