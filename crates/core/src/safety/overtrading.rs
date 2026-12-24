//! The overtrading guard.
//!
//! A pre-filter on new orders, outside the five layers:
//!
//! - a cooldown between orders for the same symbol (60 seconds by default);
//! - a pause on every symbol after a streak of losing trades (three losses
//!   pause for 300 seconds by default; a trade that does not lose ends the
//!   streak but not a pause already running);
//! - a daily count of orders per symbol (10 by default; zero or less means
//!   no limit), which starts again on each IST date;
//! - a warning, never a refusal, when a position has been held longer than
//!   a number of hours (6 by default).
//!
//! The pause is checked first, then the cooldown, then the count. Symbols
//! are compared exactly as given. The clock is an IST instant passed to
//! every call. This is a port of `flinttrade_engine.safety.OvertradingGuard`.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use time::{Date, Duration, Time};

use crate::ist::IstDateTime;
use crate::safety::mtm::canonical_selector;

/// The guard's thresholds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OvertradingConfig {
    /// Seconds between orders for the same symbol; zero or less is no wait.
    pub cooldown_seconds: i64,
    /// Losing trades in a row that pause every symbol.
    pub max_consecutive_losses: i64,
    /// Seconds the pause lasts.
    pub loss_pause_seconds: i64,
    /// Hours a position may be held before the warning.
    pub max_hold_hours: Decimal,
    /// Orders per symbol per IST date; zero or less is no limit.
    pub daily_trade_limit_per_symbol: i64,
}

impl Default for OvertradingConfig {
    fn default() -> Self {
        Self {
            cooldown_seconds: 60,
            max_consecutive_losses: 3,
            loss_pause_seconds: 300,
            max_hold_hours: Decimal::from(6),
            daily_trade_limit_per_symbol: 10,
        }
    }
}

/// Why a new order for a symbol may not go now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OvertradingRefusal {
    /// A loss streak paused every symbol.
    Paused {
        /// The streak as it stands now (a winning trade since the pause
        /// started sets it to zero).
        losses: u64,
        /// Whole seconds until the pause ends, rounded down.
        remaining_seconds: i64,
    },
    /// The symbol's last order was too recent.
    Cooldown {
        /// Whole seconds until the next order is allowed, rounded down.
        remaining_seconds: i64,
    },
    /// The symbol has had its orders for the day.
    DailyLimit {
        /// The daily limit.
        limit: i64,
    },
    /// The guard could not be asked (its account selector is not one
    /// canonical `adapter:account`), so the entry is refused and nothing is
    /// sent.
    Unavailable,
}

impl OvertradingRefusal {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Paused { .. } => "overtrading_paused",
            Self::Cooldown { .. } => "overtrading_cooldown",
            Self::DailyLimit { .. } => "overtrading_daily_limit",
            Self::Unavailable => "overtrading_unavailable",
        }
    }
}

/// A position held past the warning limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HoldWarning {
    /// How long it has been held, in hours (to 28 significant digits).
    pub held_hours: Decimal,
    /// The warning limit, in hours.
    pub limit_hours: Decimal,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct SymbolState {
    last_order_at: Option<IstDateTime>,
    daily_trade_count: u64,
    counted_on: Option<Date>,
}

impl SymbolState {
    fn roll_day(&mut self, at: IstDateTime) {
        let today = at.date();
        if self.counted_on != Some(today) {
            self.daily_trade_count = 0;
            self.counted_on = Some(today);
        }
    }
}

/// The overtrading guard's state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OvertradingGuard {
    config: OvertradingConfig,
    symbols: BTreeMap<String, SymbolState>,
    consecutive_losses: u64,
    pause_until: Option<IstDateTime>,
}

/// Nanoseconds in an hour.
const NANOS_PER_HOUR: Decimal = Decimal::from_parts(817_405_952, 838, 0, false, 0);

/// Whole seconds in `span`, rounded toward zero.
const fn whole_seconds(span: Duration) -> i64 {
    span.whole_seconds()
}

impl OvertradingGuard {
    /// A guard with `config` and no history.
    #[must_use]
    pub fn new(config: OvertradingConfig) -> Self {
        Self {
            config,
            ..Self::default()
        }
    }

    /// The thresholds.
    #[must_use]
    pub const fn config(&self) -> &OvertradingConfig {
        &self.config
    }

    /// The losing streak.
    #[must_use]
    pub const fn consecutive_losses(&self) -> u64 {
        self.consecutive_losses
    }

    /// Whether a loss-streak pause is running at `at`.
    #[must_use]
    pub fn is_paused(&self, at: IstDateTime) -> bool {
        self.pause_until.is_some_and(|until| at < until)
    }

    /// Whether a new order for `symbol` may go at `at`. Starts the symbol's
    /// count again on a new IST date.
    ///
    /// # Errors
    ///
    /// [`OvertradingRefusal`]: the pause, the cooldown or the daily count,
    /// checked in that order.
    pub fn can_trade(&mut self, symbol: &str, at: IstDateTime) -> Result<(), OvertradingRefusal> {
        if let Some(until) = self.pause_until.filter(|&until| at < until) {
            return Err(OvertradingRefusal::Paused {
                losses: self.consecutive_losses,
                remaining_seconds: whole_seconds(until.as_offset() - at.as_offset()),
            });
        }
        let config = self.config;
        let state = self.symbols.entry(symbol.to_owned()).or_default();
        state.roll_day(at);
        if let Some(last) = state.last_order_at
            && config.cooldown_seconds > 0
        {
            let elapsed = at.as_offset() - last.as_offset();
            let cooldown = Duration::seconds(config.cooldown_seconds);
            if elapsed < cooldown {
                return Err(OvertradingRefusal::Cooldown {
                    remaining_seconds: whole_seconds(cooldown - elapsed),
                });
            }
        }
        let limit = config.daily_trade_limit_per_symbol;
        if limit > 0 && i64::try_from(state.daily_trade_count).unwrap_or(i64::MAX) >= limit {
            return Err(OvertradingRefusal::DailyLimit { limit });
        }
        Ok(())
    }

    /// Checks and, when allowed, records one new entry for `symbol` at `at`
    /// in one step, as the engine's `OvertradingGuard.admit` does: an
    /// allowed entry starts the symbol's cooldown and counts toward its
    /// daily limit at once, so two entries racing for one symbol cannot both
    /// pass. A refused entry records nothing.
    ///
    /// # Errors
    ///
    /// [`OvertradingRefusal`], as [`can_trade`](Self::can_trade) answers it.
    pub fn admit(&mut self, symbol: &str, at: IstDateTime) -> Result<(), OvertradingRefusal> {
        self.can_trade(symbol, at)?;
        self.record_order(symbol, at);
        Ok(())
    }

    /// Records an order sent for `symbol` at `at`: the cooldown starts and
    /// the day's count goes up.
    pub fn record_order(&mut self, symbol: &str, at: IstDateTime) {
        let state = self.symbols.entry(symbol.to_owned()).or_default();
        state.roll_day(at);
        state.last_order_at = Some(at);
        state.daily_trade_count += 1;
    }

    /// Records a finished trade's realised P&L at `at`. A loss (below zero)
    /// lengthens the streak and, at the limit, pauses every symbol from
    /// `at`; anything else ends the streak.
    pub fn record_trade_result(&mut self, pnl: Decimal, at: IstDateTime) {
        if pnl < Decimal::ZERO {
            self.consecutive_losses += 1;
            let streak = i64::try_from(self.consecutive_losses).unwrap_or(i64::MAX);
            if streak >= self.config.max_consecutive_losses {
                let pause = Duration::seconds(self.config.loss_pause_seconds);
                // Past the calendar's range the pause holds for good.
                self.pause_until = Some(at.as_offset().checked_add(pause).map_or_else(
                    || IstDateTime::new(Date::MAX, Time::MAX),
                    IstDateTime::from_offset,
                ));
            }
        } else {
            self.consecutive_losses = 0;
        }
    }

    /// Starts every symbol's daily count again (the cooldowns stay).
    pub fn reset_daily(&mut self) {
        for state in self.symbols.values_mut() {
            state.daily_trade_count = 0;
            state.counted_on = None;
        }
    }

    /// A warning when a position opened at `opened_at` has been held past
    /// the limit at `at`. Never a refusal.
    #[must_use]
    pub fn check_hold(&self, opened_at: IstDateTime, at: IstDateTime) -> Option<HoldWarning> {
        let held = at.as_offset() - opened_at.as_offset();
        let nanos = Decimal::try_from_i128_with_scale(held.whole_nanoseconds(), 0).unwrap_or(
            if held.is_negative() {
                Decimal::MIN
            } else {
                Decimal::MAX
            },
        );
        let limit = self.config.max_hold_hours;
        let over = match limit.checked_mul(NANOS_PER_HOUR) {
            Some(limit_nanos) => nanos > limit_nanos,
            // A limit past the decimal range in nanoseconds.
            None => limit < Decimal::ZERO,
        };
        if !over {
            return None;
        }
        Some(HoldWarning {
            held_hours: nanos / NANOS_PER_HOUR,
            limit_hours: limit,
        })
    }
}

/// One overtrading guard per account selector (`adapter:account`), as the
/// engine's `SafetySystem.overtrading_guard(selector)` keeps them: every
/// account has its own cooldowns, counts and loss streak, all with one
/// configuration. A guard is made the first time its account is asked.
///
/// The engine keyed any text; here only a canonical selector
/// ([`canonical_selector`]) has a guard, and an entry for any other is
/// refused with [`OvertradingRefusal::Unavailable`], so two spellings of one
/// account can never split its counts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OvertradingGuards {
    config: OvertradingConfig,
    guards: BTreeMap<String, OvertradingGuard>,
}

impl OvertradingGuards {
    /// No guards yet; each new one takes `config`.
    #[must_use]
    pub fn new(config: OvertradingConfig) -> Self {
        Self {
            config,
            guards: BTreeMap::new(),
        }
    }

    /// The configuration every guard takes.
    #[must_use]
    pub const fn config(&self) -> &OvertradingConfig {
        &self.config
    }

    /// The guard for `selector`, made on first use.
    ///
    /// # Errors
    ///
    /// [`OvertradingRefusal::Unavailable`] for a selector that is not one
    /// canonical account.
    pub fn guard(&mut self, selector: &str) -> Result<&mut OvertradingGuard, OvertradingRefusal> {
        canonical_selector(selector).map_err(|_| OvertradingRefusal::Unavailable)?;
        let config = self.config;
        Ok(self
            .guards
            .entry(selector.to_owned())
            .or_insert_with(|| OvertradingGuard::new(config)))
    }

    /// The guard for `selector` if it has been made.
    #[must_use]
    pub fn get(&self, selector: &str) -> Option<&OvertradingGuard> {
        self.guards.get(selector)
    }

    /// Checks and counts one new entry for `symbol` on `selector`'s guard
    /// ([`OvertradingGuard::admit`]).
    ///
    /// # Errors
    ///
    /// The guard's [`OvertradingRefusal`], or
    /// [`OvertradingRefusal::Unavailable`] for a selector that is not one
    /// canonical account.
    pub fn admit(
        &mut self,
        selector: &str,
        symbol: &str,
        at: IstDateTime,
    ) -> Result<(), OvertradingRefusal> {
        self.guard(selector)?.admit(symbol, at)
    }

    /// Feeds one closed trade's realised P&L to `selector`'s loss streak.
    /// A selector that is not canonical has no guard and is not fed; its
    /// entries are refused anyway.
    pub fn record_trade_result(&mut self, selector: &str, pnl: Decimal, at: IstDateTime) {
        if let Ok(guard) = self.guard(selector) {
            guard.record_trade_result(pnl, at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nanos_per_hour() {
        assert_eq!(NANOS_PER_HOUR, Decimal::from(3_600_000_000_000_i64));
    }

    #[test]
    fn a_limit_past_the_range_never_warns() {
        let guard = OvertradingGuard::new(OvertradingConfig {
            max_hold_hours: Decimal::MAX,
            ..OvertradingConfig::default()
        });
        let opened = IstDateTime::new(Date::MIN, Time::MIDNIGHT);
        let at = IstDateTime::new(Date::MAX, Time::MIDNIGHT);
        assert_eq!(guard.check_hold(opened, at), None);
    }
}
