//! Black–Scholes on spot, with a rate and no dividends.
//!
//! This is here for parity with today's spot-based callers (the screener's
//! `greeks.py`, `options_payoff.py` and `portfolio_greeks.py`, the tick engine
//! and the terminal). New code should price on the forward with
//! [`super::black76`]. The price is Black-76's with `F = S exp(r T)`; the
//! Greeks are taken with spot held fixed, so delta is `N(d1)` for a call and
//! theta carries the rate term.

use super::black76::Black76;
use super::normal::{cdf, pdf};
use super::{
    Greeks, InputError, OptionKind, RiskFreeRate, Valuation, check_finite, check_strike,
    check_underlying, check_volatility, direction, intrinsic,
};

/// One option's terms under Black–Scholes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlackScholes {
    kind: OptionKind,
    spot: f64,
    strike: f64,
    years: f64,
    rate: RiskFreeRate,
}

impl BlackScholes {
    /// An option on `spot` with `years` to its cut-off at rate `rate`.
    ///
    /// # Errors
    ///
    /// [`InputError`] when spot or strike is not a positive number, or the
    /// time is not finite.
    pub fn new(
        kind: OptionKind,
        spot: f64,
        strike: f64,
        years: f64,
        rate: RiskFreeRate,
    ) -> Result<Self, InputError> {
        Ok(Self {
            kind,
            spot: check_underlying(spot)?,
            strike: check_strike(strike)?,
            years: check_finite(years)?,
            rate,
        })
    }

    /// Whether the option is at or past its cut-off.
    #[must_use]
    pub fn is_settled(&self) -> bool {
        super::expiry::is_settled(self.years)
    }

    /// The forward `S exp(r T)` (spot when settled).
    #[must_use]
    pub fn forward(&self) -> f64 {
        if self.is_settled() {
            self.spot
        } else {
            self.spot * (self.rate.rate() * self.years).exp()
        }
    }

    /// The same option under Black-76 on the forward `S exp(r T)`.
    ///
    /// # Errors
    ///
    /// [`InputError::NonPositiveUnderlying`] if the forward overflows.
    pub fn as_black76(&self) -> Result<Black76, InputError> {
        Black76::new(
            self.kind,
            self.forward(),
            self.strike,
            self.years,
            self.rate,
        )
    }

    /// The price at volatility `volatility`.
    ///
    /// # Errors
    ///
    /// [`InputError::InvalidVolatility`] for a negative or non-finite volatility.
    pub fn price(&self, volatility: f64) -> Result<f64, InputError> {
        let volatility = check_volatility(volatility)?;
        if self.is_settled() {
            return Ok(intrinsic(self.kind, self.spot, self.strike));
        }
        self.as_black76()?.price(volatility)
    }

    /// The Greeks at volatility `volatility`, per unit, with spot held fixed.
    ///
    /// # Errors
    ///
    /// [`InputError::InvalidVolatility`] for a negative or non-finite volatility.
    pub fn greeks(&self, volatility: f64) -> Result<Greeks, InputError> {
        let volatility = check_volatility(volatility)?;
        if self.is_settled() {
            return Ok(Greeks::settled(self.kind, self.spot, self.strike));
        }
        let (s, k, t, r) = (self.spot, self.strike, self.years, self.rate.rate());
        let w = direction(self.kind);
        let root_t = t.sqrt();
        let total = volatility * root_t;
        let discounted_strike = k * (-r * t).exp();
        if total > 0.0 {
            let d1 = ((s / k).ln() + r * t) / total + total / 2.0;
            let d2 = d1 - total;
            let density = pdf(d1);
            let exercise = cdf(w * d2);
            Ok(Greeks {
                delta: w * cdf(w * d1),
                gamma: density / (s * total),
                vega: s * density * root_t / 100.0,
                theta: (-s * density * volatility / (2.0 * root_t)
                    - w * r * discounted_strike * exercise)
                    / 365.0,
                rho: w * discounted_strike * t * exercise / 100.0,
                valuation: Valuation::Live,
            })
        } else {
            let in_the_money = w * (s - discounted_strike) > 0.0;
            #[allow(clippy::float_cmp)]
            let at_the_forward = s == discounted_strike;
            let exercise = if in_the_money { 1.0 } else { 0.0 };
            Ok(Greeks {
                delta: w * exercise,
                gamma: 0.0,
                vega: if at_the_forward {
                    s * pdf(0.0) * root_t / 100.0
                } else {
                    0.0
                },
                theta: -w * r * discounted_strike * exercise / 365.0,
                rho: w * discounted_strike * t * exercise / 100.0,
                valuation: Valuation::Live,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::rate::at;

    #[test]
    fn hull_textbook_example() {
        // Hull, Example 17.2 (S=49, K=50, r=5%, T=0.3846, sigma=20%):
        // call price about 2.40, delta 0.522, annual theta -4.31.
        let c = BlackScholes::new(OptionKind::Call, 49.0, 50.0, 0.3846, at(0.05)).unwrap();
        assert!((c.price(0.2).unwrap() - 2.4).abs() < 0.01);
        let g = c.greeks(0.2).unwrap();
        assert!((g.delta - 0.522).abs() < 1e-3);
        assert!((g.theta * 365.0 - -4.31).abs() < 0.01);
        assert!((g.vega - 0.121_6).abs() < 1e-3);
        assert!((g.rho - 0.089_1).abs() < 1e-3);
    }

    #[test]
    fn delta_put_call_parity() {
        let c = BlackScholes::new(OptionKind::Call, 24_000.0, 24_200.0, 0.05, at(0.065)).unwrap();
        let p = BlackScholes::new(OptionKind::Put, 24_000.0, 24_200.0, 0.05, at(0.065)).unwrap();
        let (gc, gp) = (c.greeks(0.15).unwrap(), p.greeks(0.15).unwrap());
        assert!((gc.delta - gp.delta - 1.0).abs() < 1e-15);
        assert!((gc.gamma - gp.gamma).abs() < 1e-18);
    }

    #[test]
    fn settles_at_the_cut_off() {
        let c = BlackScholes::new(OptionKind::Call, 105.0, 100.0, 0.0, at(0.07)).unwrap();
        assert_eq!(c.price(0.3).unwrap(), 5.0);
        assert_eq!(c.greeks(0.3).unwrap().delta, 1.0);
    }
}
