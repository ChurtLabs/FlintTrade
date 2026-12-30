//! What changed at the brokers while FlintTrade was not looking: the notice
//! after a start or a sign-in, and the list in Settings. It says what
//! differs and never who did it, because the engine does not know.

use flinttrade_view::broker_held::{AccountChange, AccountChanges, HeldChange, LookState};
use flinttrade_view::brokers::account_name;
use flinttrade_view::en_in;
use flinttrade_view::words::held_since as w;

/// How many changes a notice names.
const NAMED: usize = 3;

/// One account in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Its broker and masked id.
    pub account: String,
    /// What the look gave, in short.
    pub state: String,
    /// When it is compared with.
    pub since: Option<String>,
    /// The changes, in words.
    pub changes: Vec<String>,
}

fn words(change: &HeldChange) -> String {
    let units = |value| en_in::number(value, 0);
    w::change(&change.symbol, &units(change.was), &units(change.now))
}

fn row(account: &AccountChange) -> Row {
    let compared = account.state == LookState::Compared;
    let changes: Vec<String> = account.changes.iter().map(words).collect();
    let state = match account.state {
        LookState::Waiting => w::WAITING.to_owned(),
        LookState::FirstLook => w::FIRST.to_owned(),
        LookState::Unreadable => w::UNREADABLE.to_owned(),
        LookState::Compared if changes.is_empty() => w::NOTHING.to_owned(),
        LookState::Compared => changes.join("; "),
    };
    Row {
        account: account_name(&account.adapter_id, &account.account_id),
        state,
        since: account
            .since
            .filter(|_| compared)
            .map(|at| w::since(&en_in::date_time(at))),
        changes: if compared { changes } else { Vec::new() },
    }
}

/// Every account signed in.
#[must_use]
pub fn rows(read: &AccountChanges) -> Vec<Row> {
    read.accounts.iter().map(row).collect()
}

/// Whether an account is still to be read, so that it is worth asking again.
#[must_use]
pub fn waiting(read: &AccountChanges) -> bool {
    read.accounts
        .iter()
        .any(|account| account.state == LookState::Waiting)
}

/// The notices for what is in `now` and was not in `before`: a title and a
/// detail for each account that changed.
#[must_use]
pub fn notices(before: Option<&AccountChanges>, now: &AccountChanges) -> Vec<(String, String)> {
    let told = |account: &AccountChange| {
        before.is_some_and(|before| before.accounts.iter().any(|old| old == account))
    };
    now.accounts
        .iter()
        .filter(|account| account.state == LookState::Compared)
        .filter(|account| !account.changes.is_empty() && !told(account))
        .map(|account| {
            let row = row(account);
            let more = row.changes.len().saturating_sub(NAMED);
            let mut named = row.changes;
            named.truncate(NAMED);
            if more > 0 {
                named.push(w::more(more));
            }
            let since = row
                .since
                .map_or_else(String::new, |since| format!("{since}: "));
            let detail = format!("{since}{}.", named.join("; "));
            (w::changed(&row.account), detail)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(state: &str, count: usize) -> AccountChanges {
        let changes: Vec<_> = (0..count)
            .map(|i| {
                json!({"symbol": format!("S{i}"), "exchange": "NSE", "product": "CNC",
                    "was": "1500", "now": "-75"})
            })
            .collect();
        serde_json::from_value(json!({"accounts": [{
            "adapter_id": "upstox", "account_id": "SAMPLE4821", "state": state,
            "since": (state == "compared").then_some("2026-12-29T15:20:00+05:30"),
            "checked_at": null, "changes": changes,
        }]}))
        .expect("reads")
    }

    #[test]
    fn a_change_is_said_once_with_when_it_is_compared_with() {
        let now = read("compared", 1);
        let said = notices(None, &now);
        assert_eq!(said.len(), 1);
        assert_eq!(
            said[0].0,
            "Upstox ••••4821 changed while FlintTrade was not looking"
        );
        assert_eq!(
            said[0].1,
            "Since 29 Dec 2026, 15:20 IST: S0 was 1,500, now -75."
        );
        assert!(notices(Some(&now), &now).is_empty());
        // From waiting to compared is new.
        assert_eq!(notices(Some(&read("waiting", 0)), &now).len(), 1);
    }

    #[test]
    fn a_first_look_and_an_unchanged_account_say_nothing() {
        for state in ["first_look", "unreadable", "waiting", "compared"] {
            assert!(notices(None, &read(state, 0)).is_empty());
        }
        assert!(waiting(&read("waiting", 0)));
        assert!(!waiting(&read("first_look", 0)));
        let shown = &rows(&read("compared", 0))[0];
        assert_eq!(shown.state, w::NOTHING);
        assert!(shown.since.is_some());
        assert_eq!(rows(&read("unreadable", 0))[0].since, None);
    }

    #[test]
    fn a_long_list_is_cut_in_the_notice_and_not_in_settings() {
        let now = read("compared", 5);
        assert!(notices(None, &now)[0].1.ends_with("; and 2 more."));
        assert_eq!(rows(&now)[0].changes.len(), 5);
    }
}
