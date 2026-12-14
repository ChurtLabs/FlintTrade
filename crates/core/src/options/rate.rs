//! The risk-free rate: one dated setting, passed in by the caller.
//!
//! The option maths discounts at one rate, the 91-day Treasury bill yield,
//! which the caller keeps as a setting with the date it applies from. This
//! module holds no figure for it and no default: today's copies default to 0,
//! 6.5% and 7%, and none of those is a dated market number. Where the future's
//! price or put-call parity on the chain gives the forward
//! ([`super::forward`]), the rate only discounts.
//!
//! The yield is a decimal per year (`0.0655` is 6.55%) and the maths uses it
//! as a continuously compounded rate.

use time::Date;

use super::{InputError, check_finite};

/// The 91-day Treasury bill yield and the date it applies from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RiskFreeRate {
    rate: f64,
    applies_from: Date,
}

impl RiskFreeRate {
    /// The yield `rate` (a decimal per year), in effect from `applies_from`.
    ///
    /// # Errors
    ///
    /// [`InputError::NonFiniteInput`] when the rate is not a finite number.
    pub fn new(rate: f64, applies_from: Date) -> Result<Self, InputError> {
        Ok(Self {
            rate: check_finite(rate)?,
            applies_from,
        })
    }

    /// The yield, a decimal per year.
    #[must_use]
    pub const fn rate(&self) -> f64 {
        self.rate
    }

    /// The first date the yield applies to.
    #[must_use]
    pub const fn applies_from(&self) -> Date {
        self.applies_from
    }

    /// Whether the yield is in effect on `date` (on or after the date it
    /// applies from).
    #[must_use]
    pub fn applies_on(&self, date: Date) -> bool {
        date >= self.applies_from
    }

    /// The rate in effect on `date` from a dated history: the one with the
    /// latest start on or before `date`. `None` when none has started yet.
    #[must_use]
    pub fn in_effect(rates: &[Self], date: Date) -> Option<Self> {
        rates
            .iter()
            .filter(|rate| rate.applies_on(date))
            .max_by_key(|rate| rate.applies_from)
            .copied()
    }
}

/// A rate for tests, dated at the start of 2026.
#[cfg(test)]
pub(crate) fn at(rate: f64) -> RiskFreeRate {
    RiskFreeRate::new(rate, time::macros::date!(2026 - 01 - 01)).expect("finite test rate")
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    #[test]
    fn carries_the_rate_and_its_date() {
        let rate = RiskFreeRate::new(0.06, date!(2026 - 12 - 05)).unwrap();
        assert_eq!(rate.rate(), 0.06);
        assert_eq!(rate.applies_from(), date!(2026 - 12 - 05));
        assert!(rate.applies_on(date!(2026 - 12 - 05)));
        assert!(!rate.applies_on(date!(2026 - 12 - 04)));
        assert_eq!(
            RiskFreeRate::new(f64::NAN, date!(2026 - 12 - 05)),
            Err(InputError::NonFiniteInput)
        );
    }

    #[test]
    fn picks_the_latest_rate_already_in_effect() {
        let history = [
            RiskFreeRate::new(0.05, date!(2026 - 11 - 28)).unwrap(),
            RiskFreeRate::new(0.06, date!(2026 - 12 - 12)).unwrap(),
            RiskFreeRate::new(0.055, date!(2026 - 12 - 05)).unwrap(),
        ];
        let on = |d| RiskFreeRate::in_effect(&history, d).map(|r| r.rate());
        assert_eq!(on(date!(2026 - 12 - 13)), Some(0.06));
        assert_eq!(on(date!(2026 - 12 - 11)), Some(0.055));
        assert_eq!(on(date!(2026 - 11 - 28)), Some(0.05));
        assert_eq!(on(date!(2026 - 11 - 27)), None);
    }
}
