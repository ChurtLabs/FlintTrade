//! Several broker accounts traded as one: which accounts take part, how a
//! source account's position changes are copied to the others, and the
//! per-account risk and trailing stop-loss rules.
//!
//! These are the decision rules of the Python account service
//! (`packages/services/ditto`), ported with the same inputs, verdicts,
//! defaults and edge cases and pinned by golden vectors recorded from the
//! Python (`scripts/record_core_vectors/accounts.py`):
//!
//! - this module: the account record and which accounts are enabled, in a
//!   group or the master, and finding one by its broker and account id;
//! - [`book`]: what a broker says one account holds, the same for every
//!   broker: funds, holdings, positions, orders and trades;
//! - [`today`]: what those books add up to for the checks on an order: what
//!   is open, the day's profit or loss, and the options' Greeks;
//! - [`loan`]: what a broker lends on margin-funded shares and what a day of
//!   it costs, both estimates;
//! - [`mirror`]: how a source order is sized for each target account
//!   (equal, weighted, by free margin, in whole lots, or by a multiplier),
//!   which accounts are skipped and why, which trading mode may mirror, and
//!   what a session does after a mirrored order;
//! - [`positions`]: reading a source account's position rows, the changes
//!   between two snapshots, and the order a change asks for;
//! - [`session`]: the checks before a mirror session starts, the target
//!   accounts' daily-loss admission before each mirrored order, and the
//!   per-account rows of the risk snapshot;
//! - [`risk`]: the per-account risk book (daily loss, margin in use, open
//!   positions, a single trade's potential loss);
//! - [`trailing`]: trailing stop-losses by points, percentage, ATR or
//!   Supertrend.
//!
//! What the Python does around them stays with the caller: the account
//! table on disk, the position watcher's thread and poll, the broker reads,
//! the gated dispatch of each mirrored order, the session's locks, and the
//! emergency flatten. State arrives as arguments and a change comes back as
//! a value. Nothing here places, changes or cancels an order.
//!
//! # Codes, not text
//!
//! A refusal is a code with the values it was decided on. The Python's
//! sentences are worded by the UI.
//!
//! # Money
//!
//! Weights, multipliers, margins, prices, P&L, limits and stop-loss levels
//! are exact [`Decimal`]s. Where the Python multiplied or divided floats and
//! then rounded, the exact answer is used; the few inputs where float
//! rounding landed the Python on another whole number (or another paisa) are
//! listed as `accounts-exact` in the known-failures register in
//! `docs/RUST.md`.

pub mod book;
pub mod loan;
pub mod mirror;
pub mod positions;
pub mod risk;
pub mod session;
pub mod today;
pub mod trailing;

use rust_decimal::Decimal;

/// One broker account, as the account table stores it. It holds no
/// credentials: the broker session belongs to the gateway.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// The broker's own id for the account.
    pub account_id: String,
    /// Which built-in broker adapter holds it (`dhan`, `groww`, ...).
    pub adapter_id: String,
    /// The operator's name for it; may be empty.
    pub name: String,
    /// Whether it takes part in mirroring.
    pub enabled: bool,
    /// Its relative weight for weighted and lot-based sizing (default 1).
    pub allocation_weight: Decimal,
    /// The operator's group (`default`, `family`, ...).
    pub group: String,
    /// The daily loss, in rupees, at which mirroring to it stops (default
    /// 50,000). Zero means no limit.
    pub max_loss_daily: Decimal,
    /// The master account. A master is never a mirror target.
    pub is_master: bool,
}

impl Account {
    /// An enabled, non-master account in group `default` with weight 1 and
    /// the default daily loss limit of 50,000, as the Python's defaults.
    #[must_use]
    pub fn new(account_id: &str, adapter_id: &str) -> Self {
        Self {
            account_id: account_id.to_owned(),
            adapter_id: adapter_id.to_owned(),
            name: String::new(),
            enabled: true,
            allocation_weight: Decimal::ONE,
            group: "default".to_owned(),
            max_loss_daily: Decimal::new(50_000, 0),
            is_master: false,
        }
    }

    /// The name to show: the operator's name, or the account id when there
    /// is none.
    #[must_use]
    pub fn display_name(&self) -> &str {
        if self.name.is_empty() {
            &self.account_id
        } else {
            &self.name
        }
    }

    /// Whether orders may be mirrored to it: enabled and not the master.
    #[must_use]
    pub const fn is_mirror_target(&self) -> bool {
        self.enabled && !self.is_master
    }
}

/// The accounts in the order the table lists them: by adapter id, then
/// account id (byte order, as SQLite's `ORDER BY` compares text).
#[must_use]
pub fn listed(accounts: &[Account]) -> Vec<&Account> {
    let mut listed: Vec<&Account> = accounts.iter().collect();
    listed.sort_by(|a, b| {
        (a.adapter_id.as_str(), a.account_id.as_str())
            .cmp(&(b.adapter_id.as_str(), b.account_id.as_str()))
    });
    listed
}

/// The enabled accounts, in table order.
#[must_use]
pub fn enabled(accounts: &[Account]) -> Vec<&Account> {
    listed(accounts)
        .into_iter()
        .filter(|account| account.enabled)
        .collect()
}

/// The accounts in `group` (compared exactly), in table order.
#[must_use]
pub fn in_group<'a>(accounts: &'a [Account], group: &str) -> Vec<&'a Account> {
    listed(accounts)
        .into_iter()
        .filter(|account| account.group == group)
        .collect()
}

/// The master account: the first marked master in table order, if any.
#[must_use]
pub fn master(accounts: &[Account]) -> Option<&Account> {
    listed(accounts)
        .into_iter()
        .find(|account| account.is_master)
}

/// Why [`find`] could not name one account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FindRefusal {
    /// Only an account id was given and two brokers hold an account with
    /// it: both the adapter and the account id are needed.
    Ambiguous,
}

impl FindRefusal {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Ambiguous => "ambiguous_account",
        }
    }
}

/// Finds an account by its adapter and account id, or by the account id
/// alone when only one adapter holds it.
///
/// An adapter that is not a built-in broker (`is_builtin` says no) finds
/// nothing, and a given adapter never falls back to the same account id at
/// another broker. Rows whose adapter is not built in are never found.
///
/// # Errors
///
/// [`FindRefusal::Ambiguous`] when no adapter is given and more than one
/// built-in adapter holds `account_id`.
pub fn find<'a>(
    accounts: &'a [Account],
    account_id: &str,
    adapter_id: Option<&str>,
    is_builtin: impl Fn(&str) -> bool,
) -> Result<Option<&'a Account>, FindRefusal> {
    if let Some(adapter) = adapter_id
        && !is_builtin(adapter)
    {
        return Ok(None);
    }
    let rows: Vec<&Account> = listed(accounts)
        .into_iter()
        .filter(|account| {
            account.account_id == account_id
                && is_builtin(&account.adapter_id)
                && adapter_id.is_none_or(|adapter| account.adapter_id == adapter)
        })
        .collect();
    match rows.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(one)),
        _ => Err(FindRefusal::Ambiguous),
    }
}

/// Python's `str.strip()` whitespace: Unicode white space and the four
/// information separators (U+001C to U+001F) Python also counts.
pub(crate) fn py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Python's `str.strip()`.
pub(crate) fn py_strip(text: &str) -> &str {
    text.trim_matches(py_space)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(adapter: &str, id: &str) -> Account {
        Account::new(id, adapter)
    }

    #[test]
    fn table_order_is_adapter_then_account() {
        let accounts = [
            account("groww", "a"),
            account("dhan", "b"),
            account("dhan", "a"),
        ];
        let ids: Vec<(&str, &str)> = listed(&accounts)
            .iter()
            .map(|a| (a.adapter_id.as_str(), a.account_id.as_str()))
            .collect();
        assert_eq!(ids, [("dhan", "a"), ("dhan", "b"), ("groww", "a")]);
    }

    #[test]
    fn find_refuses_an_ambiguous_account_id() {
        let accounts = [account("groww", "a"), account("dhan", "a")];
        let builtin = |a: &str| a == "dhan" || a == "groww";
        assert_eq!(
            find(&accounts, "a", None, builtin),
            Err(FindRefusal::Ambiguous)
        );
        assert_eq!(
            find(&accounts, "a", Some("dhan"), builtin)
                .unwrap()
                .map(|a| a.adapter_id.as_str()),
            Some("dhan")
        );
        assert_eq!(find(&accounts, "a", Some("other"), builtin), Ok(None));
    }

    #[test]
    fn python_strip_includes_separators() {
        assert_eq!(py_strip("\u{1f} x \u{a0}"), "x");
    }
}
