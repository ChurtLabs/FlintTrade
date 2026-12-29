//! L4: the daily P&L limit.
//!
//! Each account (selector) freezes its opening risk capital the first time
//! it is checked in an IST trading day. A loss of `pause_pct` percent of that
//! capital pauses new orders; a loss of `kill_pct` percent latches the hard
//! stop, and so does a loss of `kill_rupees` when that is set and comes
//! first. Both latches hold for the rest of the day until a manual reset, and
//! neither cancels an order or closes a position: that is L5's work.
//!
//! The caller keeps the state per selector and session day, as the engine's
//! durable store does, and applies the [`Effect`] each check returns. When it
//! cannot store a latch it remembers that for the selector and day, and
//! passes [`Inputs::latch_faulted`]: every later check refuses until a reset.

use std::cmp::Ordering;

use rust_decimal::Decimal;
use time::{Date, OffsetDateTime};

use super::{LayerResult, Refusal, ratio};
use crate::ist::IST;

/// The engine's pause limit: 3 % of the opening capital.
pub const DEFAULT_PAUSE_PCT: f64 = 3.0;
/// The engine's hard-stop limit: 15 % of the opening capital.
pub const DEFAULT_KILL_PCT: f64 = 15.0;

/// The two loss limits, in percent of the opening capital.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// Loss that pauses new orders.
    pub pause_pct: f64,
    /// Loss that latches the hard stop.
    pub kill_pct: f64,
    /// Loss in rupees that latches the hard stop, whichever comes first.
    pub kill_rupees: Option<Decimal>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            pause_pct: DEFAULT_PAUSE_PCT,
            kill_pct: DEFAULT_KILL_PCT,
            kill_rupees: None,
        }
    }
}

/// One selector's state for one session day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    /// The opening capital frozen for the day.
    pub opening_risk_capital: Decimal,
    /// The pause latch.
    pub paused: bool,
    /// The hard-stop latch.
    pub killed: bool,
}

impl State {
    /// A day's first state: the capital, no latches.
    #[must_use]
    pub const fn frozen(opening_risk_capital: Decimal) -> Self {
        Self {
            opening_risk_capital,
            paused: false,
            killed: false,
        }
    }
}

/// What the caller's store holds for the selector and day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoredState {
    /// Nothing yet: the check freezes the observed capital.
    Missing,
    /// The day's state.
    Present(State),
    /// The store could not be read.
    Unavailable,
}

/// A latch the caller must store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Latch {
    /// Set the pause latch.
    Pause,
    /// Set the hard-stop latch.
    HardStop,
}

/// What a check asks the caller to store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Effect {
    /// Freeze this opening capital for the selector and day (it had none).
    pub freeze: Option<Decimal>,
    /// Set this latch. If it cannot be stored, later checks are passed
    /// [`Inputs::latch_faulted`].
    pub latch: Option<Latch>,
}

/// What one check reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inputs<'a> {
    /// The day's P&L; `None` when it is not a finite number.
    pub daily_pnl: Option<Decimal>,
    /// The opening capital the caller sees now; used only when the day has
    /// none frozen. `None` when it is not a number.
    pub observed_opening_capital: Option<Decimal>,
    /// The account selector, as given.
    pub selector: &'a str,
    /// What the store holds for the stripped selector and the day.
    pub stored: StoredState,
    /// A latch for this selector (as given) and day could not be stored.
    pub latch_faulted: bool,
}

/// A check's answer and what to store.
#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    /// The verdict.
    pub result: LayerResult,
    /// What to store.
    pub effect: Effect,
}

/// The trading-session day an instant belongs to: its IST date.
#[must_use]
pub fn session_date(at: OffsetDateTime) -> Date {
    at.to_offset(IST).date()
}

/// The selector the store keys on: stripped of surrounding whitespace, and
/// only when it reads as `adapter_id:account_id` with both parts non-empty
/// (the account part may hold more colons).
#[must_use]
pub fn store_selector(selector: &str) -> Option<&str> {
    let canonical = selector.trim_matches(crate::brokers::reads::pyvalue::is_py_space);
    let (adapter, account) = canonical.split_once(':')?;
    (!adapter.is_empty() && !account.is_empty()).then_some(canonical)
}

/// Checks one selector against its day's state.
#[must_use]
pub fn check(limits: &Limits, inputs: &Inputs<'_>) -> Check {
    let refuse = |refusal: Refusal| Check {
        result: LayerResult::fail(refusal),
        effect: Effect::default(),
    };
    let Some(pnl) = inputs.daily_pnl else {
        return refuse(Refusal::DailyPnlUnavailable);
    };
    if inputs.latch_faulted {
        return refuse(Refusal::DailyLossLatchUnavailable);
    }
    if store_selector(inputs.selector).is_none() {
        return refuse(Refusal::DailyLossStateUnavailable);
    }
    let (state, freeze) = match &inputs.stored {
        StoredState::Present(state) => (state.clone(), None),
        StoredState::Unavailable => return refuse(Refusal::DailyLossStateUnavailable),
        StoredState::Missing => match inputs.observed_opening_capital {
            Some(capital) if capital > Decimal::ZERO => (State::frozen(capital), Some(capital)),
            _ => return refuse(Refusal::DailyLossStateUnavailable),
        },
    };
    let with = |result: LayerResult, latch: Option<Latch>| Check {
        result,
        effect: Effect { freeze, latch },
    };
    if state.killed {
        return with(LayerResult::fail(Refusal::DailyLossHardStopActive), None);
    }
    if state.paused {
        return with(LayerResult::fail(Refusal::DailyLossPauseActive), None);
    }
    let capital = state.opening_risk_capital;
    let Some(breach) = breach(limits, capital, pnl) else {
        return with(LayerResult::pass(super::Layer::DailyPnl), None);
    };
    let (loss_pct, limit_pct) = (ratio::pct(-pnl, capital), breach.limit_pct);
    let refusal = match breach.latch {
        Latch::HardStop => Refusal::DailyLossHardStop {
            loss_pct,
            limit_pct,
        },
        Latch::Pause => Refusal::DailyLossPause {
            loss_pct,
            limit_pct,
        },
    };
    with(LayerResult::fail(refusal), Some(breach.latch))
}

/// A loss limit that a day's loss has reached.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Breach {
    /// Which one.
    pub latch: Latch,
    /// The limit, in percent of the opening capital; a limit in rupees as
    /// the share it is.
    pub limit_pct: f64,
}

/// The limit a day's P&L of `pnl` on `capital` has reached: the hard stop
/// before the pause. A capital that is not above zero reaches every limit
/// with any loss.
#[must_use]
pub fn breach(limits: &Limits, capital: Decimal, pnl: Decimal) -> Option<Breach> {
    if pnl >= Decimal::ZERO {
        return None;
    }
    let loss = -pnl;
    // A limit past every number is none.
    let reached = |limit: f64| {
        limit.is_finite()
            && (capital <= Decimal::ZERO
                || matches!(
                    ratio::compare_pct(loss, capital, limit),
                    Some(Ordering::Greater | Ordering::Equal)
                ))
    };
    let stop = |limit_pct| {
        Some(Breach {
            latch: Latch::HardStop,
            limit_pct,
        })
    };
    if reached(limits.kill_pct) {
        return stop(limits.kill_pct);
    }
    if let Some(most) = limits
        .kill_rupees
        .filter(|most| *most > Decimal::ZERO && loss >= *most)
    {
        return stop(f64::try_from(ratio::pct(most, capital)).unwrap_or(limits.kill_pct));
    }
    reached(limits.pause_pct).then_some(Breach {
        latch: Latch::Pause,
        limit_pct: limits.pause_pct,
    })
}

/// Why a change to the stored state was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateError {
    /// The selector is not `adapter_id:account_id`.
    InvalidSelector,
    /// The capital is not a number.
    CapitalUnreadable,
    /// The capital is zero or negative.
    CapitalNotPositive,
    /// The day already has a different capital frozen.
    CapitalAlreadyFrozen,
    /// The day has no state yet.
    NotFrozen,
}

impl StateError {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::InvalidSelector => "invalid_selector",
            Self::CapitalUnreadable => "capital_unreadable",
            Self::CapitalNotPositive => "capital_not_positive",
            Self::CapitalAlreadyFrozen => "capital_already_frozen",
            Self::NotFrozen => "not_frozen",
        }
    }
}

/// Whether two capitals are the same frozen baseline: within a paisa, or
/// within one part in a billion of the larger.
#[must_use]
pub fn same_capital(left: Decimal, right: Decimal) -> bool {
    let difference = (left - right).abs();
    let relative = left
        .abs()
        .max(right.abs())
        .checked_mul(Decimal::new(1, 9))
        .unwrap_or(Decimal::MAX);
    difference <= relative.max(Decimal::new(1, 2))
}

/// An operator's opening capital for the day: the state to store, or why
/// not. A capital the same as the frozen one keeps the frozen state.
///
/// # Errors
///
/// [`StateError`] for a bad selector, an unreadable or non-positive capital,
/// or a different capital already frozen.
pub fn configure(
    selector: &str,
    stored: Option<&State>,
    capital: Option<Decimal>,
) -> Result<State, StateError> {
    store_selector(selector).ok_or(StateError::InvalidSelector)?;
    let capital = capital.ok_or(StateError::CapitalUnreadable)?;
    if capital <= Decimal::ZERO {
        return Err(StateError::CapitalNotPositive);
    }
    match stored {
        Some(current) if same_capital(current.opening_risk_capital, capital) => Ok(current.clone()),
        Some(_) => Err(StateError::CapitalAlreadyFrozen),
        None => Ok(State::frozen(capital)),
    }
}

/// A manual reset: both latches cleared, the capital kept. The caller also
/// forgets a stored-latch fault for the selector and day.
///
/// # Errors
///
/// [`StateError::InvalidSelector`] or [`StateError::NotFrozen`].
pub fn reset(selector: &str, stored: Option<&State>) -> Result<State, StateError> {
    store_selector(selector).ok_or(StateError::InvalidSelector)?;
    let current = stored.ok_or(StateError::NotFrozen)?;
    Ok(State {
        paused: false,
        killed: false,
        ..current.clone()
    })
}

/// A latch applied to a state.
#[must_use]
pub fn latched(state: &State, latch: Latch) -> State {
    State {
        paused: state.paused || latch == Latch::Pause,
        killed: state.killed || latch == Latch::HardStop,
        ..state.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rupee_limit_closes_when_it_comes_first() {
        let limits = Limits {
            pause_pct: 3.0,
            kill_pct: 5.0,
            kill_rupees: Some(Decimal::from(50_000)),
        };
        let latch = |capital: i64, pnl: i64| {
            breach(&limits, Decimal::from(capital), Decimal::from(pnl)).map(|breach| breach.latch)
        };
        // Rs 2 lakh: 3% is 6,000 and 5% is 10,000.
        assert_eq!(latch(200_000, -5_999), None);
        assert_eq!(latch(200_000, -6_000), Some(Latch::Pause));
        assert_eq!(latch(200_000, -10_000), Some(Latch::HardStop));
        assert_eq!(latch(200_000, 10_000), None);
        // Rs 50 lakh: 50,000 is only 1%.
        assert_eq!(latch(5_000_000, -49_999), None);
        assert_eq!(latch(5_000_000, -50_000), Some(Latch::HardStop));
        // Nothing left to measure a loss against.
        assert_eq!(latch(0, -1), Some(Latch::HardStop));
    }
}
