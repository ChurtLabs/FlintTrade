//! The MTM circuit breaker's latch.
//!
//! When an account's total daily MTM P&L falls to the loss limit
//! (−₹50,000 by default), the breaker latches that account and the caller
//! flattens it. While the latch holds, no ordinary broker write for the
//! account is admitted; emergency reductions are. The latch is kept per
//! account selector (`adapter_id:account_id`) with the IST session it was
//! set in, and lets go only at a later session, and only when nothing is
//! running for the account (no flatten being dispatched and no ordinary
//! write in flight), or at a manual reset.
//!
//! These are the decision rules of
//! `flinttrade_engine.safety.MTMCircuitBreaker`. The durable emergency
//! journal, the dispatcher, the write drain and the threads stay with the
//! caller: it asks [`MtmLatches::roll_over_due`] before a write or check,
//! deactivates the journal's episode, and only then calls
//! [`MtmLatches::release`]; a durable episode the journal reports is
//! latched with [`MtmLatches::latch`].

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use time::Date;

use crate::brokers::reads::pyvalue::py_strip;

/// The default daily loss limit, in rupees (a loss, so negative).
pub const DEFAULT_DAILY_LOSS_LIMIT: Decimal = Decimal::from_parts(50_000, 0, 0, true, 0);

/// Whether a daily P&L of `pnl` breaches `limit`: at or below it.
#[must_use]
pub fn breached(pnl: Decimal, limit: Decimal) -> bool {
    pnl <= limit
}

/// Why an account selector was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectorError {
    /// Only one of the adapter and the account was given.
    Partial,
    /// The selector has no `:` between adapter and account.
    NotSplit,
    /// The adapter is empty or has spaces around it.
    Adapter,
    /// The account is empty or has spaces around it.
    Account,
}

impl SelectorError {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Partial => "selector_partial",
            Self::NotSplit => "selector_not_split",
            Self::Adapter => "selector_adapter_not_canonical",
            Self::Account => "selector_account_not_canonical",
        }
    }
}

/// The selector for `adapter` and `account`: both or neither must be given;
/// neither is the whole scope (an empty selector). Each must be non-empty,
/// with no spaces around it.
///
/// # Errors
///
/// [`SelectorError`] for a missing half or a non-canonical one.
pub fn selector_scope(
    adapter: Option<&str>,
    account: Option<&str>,
) -> Result<String, SelectorError> {
    match (adapter, account) {
        (None, None) => Ok(String::new()),
        (Some(adapter), Some(account)) => {
            if adapter.is_empty() || py_strip(adapter) != adapter {
                return Err(SelectorError::Adapter);
            }
            if account.is_empty() || py_strip(account) != account {
                return Err(SelectorError::Account);
            }
            Ok(format!("{adapter}:{account}"))
        }
        _ => Err(SelectorError::Partial),
    }
}

/// `selector` when it is one canonical account selector: split at its first
/// `:` into a canonical adapter and account.
///
/// # Errors
///
/// [`SelectorError`] otherwise.
pub fn canonical_selector(selector: &str) -> Result<&str, SelectorError> {
    let Some((adapter, account)) = selector.split_once(':') else {
        return Err(SelectorError::NotSplit);
    };
    selector_scope(Some(adapter), Some(account))?;
    Ok(selector)
}

/// Why an ordinary broker write was not admitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MtmWriteRefusal {
    /// The selector is not one canonical account.
    Selector(SelectorError),
    /// The account's MTM latch holds.
    Active {
        /// The account selector.
        selector: String,
    },
}

impl MtmWriteRefusal {
    /// The stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Selector(error) => error.code(),
            Self::Active { .. } => "mtm_breaker_active",
        }
    }
}

/// The accounts latched by the breaker, each with the session it was
/// latched in when known.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MtmLatches {
    latched: BTreeMap<String, Option<Date>>,
}

impl MtmLatches {
    /// No account latched.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether any account is latched.
    #[must_use]
    pub fn is_triggered(&self) -> bool {
        !self.latched.is_empty()
    }

    /// Whether `selector` is latched.
    #[must_use]
    pub fn is_latched(&self, selector: &str) -> bool {
        self.latched.contains_key(selector)
    }

    /// The latched accounts with their sessions, in selector order.
    pub fn latched(&self) -> impl Iterator<Item = (&str, Option<Date>)> {
        self.latched
            .iter()
            .map(|(selector, session)| (selector.as_str(), *session))
    }

    /// Latches `selector`. A session replaces the one held; `None` keeps it
    /// (or holds none, so the latch waits for a reset).
    pub fn latch(&mut self, selector: &str, session: Option<Date>) {
        let held = self.latched.entry(selector.to_owned()).or_insert(None);
        if session.is_some() {
            *held = session;
        }
    }

    /// Latches `selector` when `pnl` breaches `limit`, with `session` as
    /// [`latch`](Self::latch) takes it. Returns whether it breached.
    pub fn observe(
        &mut self,
        selector: &str,
        pnl: Decimal,
        limit: Decimal,
        session: Option<Date>,
    ) -> bool {
        let hit = breached(pnl, limit);
        if hit {
            self.latch(selector, session);
        }
        hit
    }

    /// Whether `selector`'s latch is from a session before `current` and may
    /// let go: `busy` is whether a flatten is being dispatched or an
    /// ordinary write is in flight for it.
    #[must_use]
    pub fn roll_over_due(&self, selector: &str, current: Date, busy: bool) -> bool {
        !busy
            && self
                .latched
                .get(selector)
                .copied()
                .flatten()
                .is_some_and(|session| session < current)
    }

    /// Lets `selector` go.
    pub fn release(&mut self, selector: &str) {
        self.latched.remove(selector);
    }

    /// Lets every account go (the manual reset, once nothing is running).
    pub fn reset(&mut self) {
        self.latched.clear();
    }

    /// Whether an ordinary write (or an emergency reduction) for
    /// `selector` is admitted now. Emergency reductions always are.
    ///
    /// # Errors
    ///
    /// [`MtmWriteRefusal`] for a non-canonical selector or a latched account.
    pub fn admit_write(
        &self,
        selector: &str,
        emergency_reduction: bool,
    ) -> Result<(), MtmWriteRefusal> {
        if emergency_reduction {
            return Ok(());
        }
        canonical_selector(selector).map_err(MtmWriteRefusal::Selector)?;
        if self.is_latched(selector) {
            return Err(MtmWriteRefusal::Active {
                selector: selector.to_owned(),
            });
        }
        Ok(())
    }
}
