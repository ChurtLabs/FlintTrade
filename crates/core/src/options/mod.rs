//! Option maths: prices, Greeks, implied volatility, forwards and payoffs.
//!
//! One home for the option maths that FlintTrade kept in six places (the
//! screener's `greeks.py`, `options_payoff.py`, `portfolio_greeks.py` and
//! `vol_surface.py`, the tick engine's `strategies/options.rs` and the
//! terminal's `optionsMath.ts`); the screener and the tick engine now call it.
//! `docs/RUST.md` lists where the copies disagreed.
//!
//! - [`black76`] prices a European option on its **forward** and gives its
//!   Greeks. It is the model the desk uses.
//! - [`black_scholes`] prices on **spot** with a rate and no dividends. It is
//!   here only so today's spot-based callers can be checked for parity.
//! - [`implied`] solves for implied volatility and says why when there is none.
//! - [`forward`] builds the forward from a future's price, from put-call
//!   parity on the chain, or from spot and carry, and records which.
//! - [`expiry`] turns a valuation moment and the contract's expiry cut-off,
//!   both passed in, into years. Nothing here reads the clock.
//! - [`rate`] carries the risk-free rate (the 91-day Treasury bill yield) with
//!   the date it applies from. It is always passed in.
//! - [`oi`] carries open interest with its unit, which may be unknown, and
//!   gives gamma exposure and max pain only when the unit is known.
//! - [`payoff`] gives the exact payoff at expiry of a multi-leg position, its
//!   maximum profit and loss (which may be unbounded), its breakevens and its
//!   probability of profit.
//! - [`horizon`] looks at a position whose legs may expire on different days
//!   on a chosen day: its profit or loss and Greeks at any price and time,
//!   and at the first expiry its maximum profit and loss (bounded where they
//!   are), breakevens and probability of profit, exact when every leg
//!   expires then.
//! - [`chain`] holds the screener's option-chain analytics: OI positioning,
//!   the IV smile and term structure, straddle simulations, the futures
//!   basis, gamma density and portfolio aggregates.
//!
//! # Conventions
//!
//! - Volatility, rates and carry are decimals per year (`0.15` is 15%),
//!   continuously compounded. The rate is always a [`RiskFreeRate`] argument:
//!   this module has no default rate, because today's copies default to 0,
//!   6.5% and 7%. Where the future or put-call parity gives the forward, the
//!   rate only discounts.
//! - Time is in years of 365 calendar days, from the valuation moment to the
//!   contract's expiry cut-off.
//! - Prices are per unit of the underlying, not per lot.
//! - Greeks are per unit: delta per 1 of the forward (Black-76) or of spot
//!   (Black–Scholes); gamma per 1 squared; **vega per 1 volatility point**
//!   (0.01); **theta per calendar day** (the yearly figure divided by 365),
//!   negative for a long option losing time value; **rho per 1 rate point**
//!   (0.01). Nothing is rounded: rounding is for display.
//! - At or after the cut-off the option is settled: the price is its
//!   intrinsic value, delta is 1 or 0 (-1 or 0 for a put) and every other
//!   Greek is 0, rather than dividing by a zero time.
//! - Floats (`f64`) are fine here because this is statistical maths. A price
//!   that becomes an order is converted to a `Decimal` at that boundary.

pub mod black76;
pub mod black_scholes;
pub mod chain;
pub mod expiry;
pub mod forward;
pub mod horizon;
pub mod implied;
pub mod normal;
pub mod oi;
pub mod payoff;
pub mod rate;

pub use crate::codes::OptionKind;
pub use rate::RiskFreeRate;

use crate::codes::codes;

codes! {
    /// Whether a value was computed with time left, or is the settled value
    /// at or after the expiry cut-off.
    Valuation, "valuation" {
        /// Time remains before the cut-off.
        Live => "LIVE",
        /// At or after the cut-off: intrinsic value, settled delta, zero Greeks.
        Settled => "SETTLED",
    }
}

codes! {
    /// Why an input was refused. Option maths refuses rather than guesses.
    InputError, "option input error" {
        /// The forward or spot is zero, negative or not a number.
        NonPositiveUnderlying => "NON_POSITIVE_UNDERLYING",
        /// The strike is zero, negative or not a number.
        NonPositiveStrike => "NON_POSITIVE_STRIKE",
        /// Volatility is negative or not a number.
        InvalidVolatility => "INVALID_VOLATILITY",
        /// Time, rate or carry is not a finite number.
        NonFiniteInput => "NON_FINITE_INPUT",
        /// A price (premium or entry price) is negative or not a number.
        InvalidPrice => "INVALID_PRICE",
        /// A leg's quantity is zero.
        ZeroQuantity => "ZERO_QUANTITY",
    }
}

/// Greeks per unit of the underlying, in the conventions in the module docs.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Greeks {
    /// Change in price for a change of 1 in the forward (Black-76) or spot
    /// (Black–Scholes).
    pub delta: f64,
    /// Change in delta for a change of 1 in the forward or spot.
    pub gamma: f64,
    /// Change in price for a 1 point (0.01) rise in volatility.
    pub vega: f64,
    /// Change in price over one calendar day, all else unchanged.
    pub theta: f64,
    /// Change in price for a 1 point (0.01) rise in the rate.
    pub rho: f64,
    /// Live, or settled at or after the cut-off.
    pub valuation: Valuation,
}

impl Greeks {
    /// The settled Greeks at or after the cut-off: delta is the exercise
    /// indicator (1 or 0 for a call, -1 or 0 for a put); the rest are 0.
    ///
    /// An option exactly at the money settles worthless, so its delta is 0.
    #[must_use]
    pub fn settled(kind: OptionKind, underlying: f64, strike: f64) -> Self {
        let delta = match kind {
            OptionKind::Call if underlying > strike => 1.0,
            OptionKind::Put if underlying < strike => -1.0,
            _ => 0.0,
        };
        Self {
            delta,
            gamma: 0.0,
            vega: 0.0,
            theta: 0.0,
            rho: 0.0,
            valuation: Valuation::Settled,
        }
    }

    /// These Greeks scaled by a signed quantity, for a position.
    #[must_use]
    pub fn scaled(self, by: f64) -> Self {
        Self {
            delta: self.delta * by,
            gamma: self.gamma * by,
            vega: self.vega * by,
            theta: self.theta * by,
            rho: self.rho * by,
            valuation: self.valuation,
        }
    }
}

/// +1 for a call, -1 for a put: the sign in the put-call symmetric formulas.
pub(crate) const fn direction(kind: OptionKind) -> f64 {
    match kind {
        OptionKind::Call => 1.0,
        OptionKind::Put => -1.0,
    }
}

/// Value at expiry of one unit: `max(F - K, 0)` for a call, `max(K - F, 0)`
/// for a put.
#[must_use]
pub fn intrinsic(kind: OptionKind, underlying: f64, strike: f64) -> f64 {
    (direction(kind) * (underlying - strike)).max(0.0)
}

pub(crate) fn check_underlying(value: f64) -> Result<f64, InputError> {
    if value.is_finite() && value > 0.0 {
        Ok(value)
    } else {
        Err(InputError::NonPositiveUnderlying)
    }
}

pub(crate) fn check_strike(value: f64) -> Result<f64, InputError> {
    if value.is_finite() && value > 0.0 {
        Ok(value)
    } else {
        Err(InputError::NonPositiveStrike)
    }
}

pub(crate) fn check_finite(value: f64) -> Result<f64, InputError> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(InputError::NonFiniteInput)
    }
}

pub(crate) fn check_volatility(value: f64) -> Result<f64, InputError> {
    if value.is_finite() && value >= 0.0 {
        Ok(value)
    } else {
        Err(InputError::InvalidVolatility)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settled_delta_is_the_exercise_indicator() {
        assert_eq!(Greeks::settled(OptionKind::Call, 101.0, 100.0).delta, 1.0);
        assert_eq!(Greeks::settled(OptionKind::Call, 100.0, 100.0).delta, 0.0);
        assert_eq!(Greeks::settled(OptionKind::Put, 99.0, 100.0).delta, -1.0);
        assert_eq!(Greeks::settled(OptionKind::Put, 100.0, 100.0).delta, 0.0);
        let g = Greeks::settled(OptionKind::Put, 50.0, 100.0);
        assert_eq!(
            (g.gamma, g.vega, g.theta, g.rho, g.valuation),
            (0.0, 0.0, 0.0, 0.0, Valuation::Settled)
        );
    }

    #[test]
    fn intrinsic_values() {
        assert_eq!(intrinsic(OptionKind::Call, 110.0, 100.0), 10.0);
        assert_eq!(intrinsic(OptionKind::Call, 90.0, 100.0), 0.0);
        assert_eq!(intrinsic(OptionKind::Put, 90.0, 100.0), 10.0);
        assert_eq!(intrinsic(OptionKind::Put, 110.0, 100.0), 0.0);
    }

    #[test]
    fn codes_are_stable() {
        assert_eq!(Valuation::Settled.code(), "SETTLED");
        assert_eq!(
            InputError::from_code("NON_POSITIVE_STRIKE"),
            Ok(InputError::NonPositiveStrike)
        );
    }
}
