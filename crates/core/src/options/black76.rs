//! Black-76: a European option priced on its forward.
//!
//! `price = D * (F N(d1) - K N(d2))` for a call and
//! `D * (K N(-d2) - F N(-d1))` for a put, with `D = exp(-r T)`,
//! `d1 = ln(F / K) / s + s / 2`, `d2 = d1 - s` and `s = sigma sqrt(T)`.
//!
//! The forward is an input. For an index or stock option it can come from the
//! future, from put-call parity on the chain or from spot and carry
//! ([`super::forward`]). An MCX option is priced against its own month's
//! future: pass that future's price as the forward.
//!
//! Greeks are taken with the forward held fixed (see the module docs of
//! [`super`] for units). Delta is `D N(d1)` for a call: multiply it by
//! `F / S` for delta against spot when the forward moves with spot.

use super::implied::{self, NoIv};
use super::normal::{cdf, pdf};
use super::{
    Greeks, InputError, OptionKind, RiskFreeRate, Valuation, check_finite, check_strike,
    check_underlying, check_volatility, direction, intrinsic,
};

/// One option's terms under Black-76.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Black76 {
    kind: OptionKind,
    forward: f64,
    strike: f64,
    years: f64,
    rate: RiskFreeRate,
}

impl Black76 {
    /// An option on `forward` with `years` to its cut-off, discounted at
    /// `rate`. Zero or negative `years` means the option is settled.
    ///
    /// # Errors
    ///
    /// [`InputError`] when the forward or strike is not a positive number, or
    /// the time is not finite.
    pub fn new(
        kind: OptionKind,
        forward: f64,
        strike: f64,
        years: f64,
        rate: RiskFreeRate,
    ) -> Result<Self, InputError> {
        Ok(Self {
            kind,
            forward: check_underlying(forward)?,
            strike: check_strike(strike)?,
            years: check_finite(years)?,
            rate,
        })
    }

    /// Call or put.
    #[must_use]
    pub const fn kind(&self) -> OptionKind {
        self.kind
    }

    /// The forward price.
    #[must_use]
    pub const fn forward(&self) -> f64 {
        self.forward
    }

    /// The strike.
    #[must_use]
    pub const fn strike(&self) -> f64 {
        self.strike
    }

    /// Years to the cut-off (zero or negative when settled).
    #[must_use]
    pub const fn years(&self) -> f64 {
        self.years
    }

    /// The discount rate, with the date it applies from.
    #[must_use]
    pub const fn rate(&self) -> RiskFreeRate {
        self.rate
    }

    /// Whether the option is at or past its cut-off.
    #[must_use]
    pub fn is_settled(&self) -> bool {
        super::expiry::is_settled(self.years)
    }

    /// The discount factor to the cut-off, 1 when settled.
    #[must_use]
    pub fn discount(&self) -> f64 {
        if self.is_settled() {
            1.0
        } else {
            (-self.rate.rate() * self.years).exp()
        }
    }

    /// Value at expiry of one unit, undiscounted.
    #[must_use]
    pub fn intrinsic(&self) -> f64 {
        intrinsic(self.kind, self.forward, self.strike)
    }

    /// The price at volatility `volatility`. Settled options are worth their
    /// intrinsic value.
    ///
    /// # Errors
    ///
    /// [`InputError::InvalidVolatility`] for a negative or non-finite volatility.
    pub fn price(&self, volatility: f64) -> Result<f64, InputError> {
        let volatility = check_volatility(volatility)?;
        if self.is_settled() {
            return Ok(self.intrinsic());
        }
        let total = volatility * self.years.sqrt();
        Ok(self.discount() * undiscounted(self.kind, self.forward, self.strike, total))
    }

    /// The Greeks at volatility `volatility`, per unit.
    ///
    /// # Errors
    ///
    /// [`InputError::InvalidVolatility`] for a negative or non-finite volatility.
    pub fn greeks(&self, volatility: f64) -> Result<Greeks, InputError> {
        let volatility = check_volatility(volatility)?;
        if self.is_settled() {
            return Ok(Greeks::settled(self.kind, self.forward, self.strike));
        }
        let (f, k, t, r) = (self.forward, self.strike, self.years, self.rate.rate());
        let w = direction(self.kind);
        let d = self.discount();
        let root_t = t.sqrt();
        let total = volatility * root_t;
        let value = d * undiscounted(self.kind, f, k, total);
        if total > 0.0 {
            let d1 = (f / k).ln() / total + total / 2.0;
            let density = pdf(d1);
            Ok(Greeks {
                delta: w * d * cdf(w * d1),
                gamma: d * density / (f * total),
                vega: d * f * density * root_t / 100.0,
                theta: (r * value - d * f * density * volatility / (2.0 * root_t)) / 365.0,
                rho: -t * value / 100.0,
                valuation: Valuation::Live,
            })
        } else {
            // No volatility: the option is a discounted forward contract on
            // its exercise. Vega is the limit as volatility goes to zero.
            let in_the_money = w * (f - k) > 0.0;
            #[allow(clippy::float_cmp)]
            let at_the_money = f == k;
            Ok(Greeks {
                delta: if in_the_money { w * d } else { 0.0 },
                gamma: 0.0,
                vega: if at_the_money {
                    d * f * pdf(0.0) * root_t / 100.0
                } else {
                    0.0
                },
                theta: r * value / 365.0,
                rho: -t * value / 100.0,
                valuation: Valuation::Live,
            })
        }
    }

    /// The volatility at which this option's price is `price`, or why there
    /// is none.
    ///
    /// # Errors
    ///
    /// [`NoIv`] when the price is below intrinsic value, has no time value
    /// left, is at or above the most an option can be worth, is not a valid
    /// number, when the option is settled, or when the solver does not
    /// converge. It never returns a made-up volatility.
    pub fn implied_volatility(&self, price: f64) -> Result<f64, NoIv> {
        if self.is_settled() {
            return Err(NoIv::Expired);
        }
        let total = implied::total_volatility(
            self.kind,
            self.forward,
            self.strike,
            price / self.discount(),
        )?;
        Ok(total / self.years.sqrt())
    }
}

/// The undiscounted Black price for total volatility `total` = `sigma sqrt(T)`.
///
/// Inputs are taken as already checked: positive forward and strike, and a
/// non-negative total volatility.
#[must_use]
pub(crate) fn undiscounted(kind: OptionKind, forward: f64, strike: f64, total: f64) -> f64 {
    if total <= 0.0 {
        return intrinsic(kind, forward, strike);
    }
    let d1 = (forward / strike).ln() / total + total / 2.0;
    let d2 = d1 - total;
    let value = match kind {
        OptionKind::Call => forward * cdf(d1) - strike * cdf(d2),
        OptionKind::Put => strike * cdf(-d2) - forward * cdf(-d1),
    };
    // Rounding can leave a hair below intrinsic or zero deep in the tails.
    value.max(intrinsic(kind, forward, strike))
}

/// The derivative of [`undiscounted`] with respect to total volatility.
#[must_use]
pub(crate) fn undiscounted_vega(forward: f64, strike: f64, total: f64) -> f64 {
    if total <= 0.0 {
        return 0.0;
    }
    let d1 = (forward / strike).ln() / total + total / 2.0;
    forward * pdf(d1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::options::rate::at;

    fn call(forward: f64, strike: f64, years: f64, rate: f64) -> Black76 {
        Black76::new(OptionKind::Call, forward, strike, years, at(rate)).unwrap()
    }

    fn put(forward: f64, strike: f64, years: f64, rate: f64) -> Black76 {
        Black76::new(OptionKind::Put, forward, strike, years, at(rate)).unwrap()
    }

    #[test]
    fn hull_example_values() {
        // F = 49, K = 50, r = 5%, T = 0.3846, sigma = 20%: the worked example
        // a reference library documents for its Black Greeks.
        let c = call(49.0, 50.0, 0.3846, 0.05);
        let g = c.greeks(0.2).unwrap();
        assert!((g.delta - 0.451_070_174_822_018_3).abs() < 1e-6);
        assert!((g.theta - -0.008_162_368_774_62).abs() < 1e-6);
        assert!((g.vega - 0.118_317_785_624).abs() < 1e-6);
        assert!((g.rho - -0.007_470_538_005_958_226).abs() < 1e-6);
        let p = put(49.0, 50.0, 0.3846, 0.05).greeks(0.2).unwrap();
        assert!((p.theta - -0.008_027_991_553_12).abs() < 1e-6);
        assert!((p.rho - -0.011_243_286_001_308_292).abs() < 1e-6);
    }

    #[test]
    fn forward_greeks_are_unrounded_closed_forms() {
        // Signed-off conventions: Black-76 Greeks on the forward, nothing
        // rounded, vega per volatility point, theta per calendar day.
        let (f, k, t, r, v) = (24_137.5, 24_000.0, 9.0 / 365.0, 0.0625, 0.137);
        let c = call(f, k, t, r).greeks(v).unwrap();
        let p = put(f, k, t, r).greeks(v).unwrap();
        let d = (-r * t).exp();
        let s = v * t.sqrt();
        let d1 = (f / k).ln() / s + s / 2.0;
        assert!((c.delta - d * cdf(d1)).abs() < 1e-15);
        // Forward deltas differ by the discount factor, not by 1 as spot
        // deltas do.
        assert!((c.delta - p.delta - d).abs() < 1e-15);
        assert!((c.gamma - d * pdf(d1) / (f * s)).abs() < 1e-18);
        assert!((c.vega - d * f * pdf(d1) * t.sqrt() / 100.0).abs() < 1e-12);
        let price = call(f, k, t, r).price(v).unwrap();
        let yearly = r * price - d * f * pdf(d1) * v / (2.0 * t.sqrt());
        assert!((c.theta - yearly / 365.0).abs() < 1e-12);
        // Not snapped to the 2, 4 or 6 places today's Python rounds to.
        for x in [c.delta, c.gamma, c.vega, c.theta, p.delta] {
            assert!((x * 1e6 - (x * 1e6).round()).abs() > 1e-9, "{x}");
        }
    }

    #[test]
    fn put_call_parity() {
        let c = call(24_100.0, 24_000.0, 7.0 / 365.0, 0.065);
        let p = put(24_100.0, 24_000.0, 7.0 / 365.0, 0.065);
        let lhs = c.price(0.14).unwrap() - p.price(0.14).unwrap();
        let rhs = c.discount() * (24_100.0 - 24_000.0);
        assert!((lhs - rhs).abs() < 1e-9);
    }

    #[test]
    fn settled_after_the_cut_off() {
        let c = call(24_100.0, 24_000.0, 0.0, 0.065);
        assert_eq!(c.price(0.2).unwrap(), 100.0);
        let g = c.greeks(0.2).unwrap();
        assert_eq!(g.delta, 1.0);
        assert_eq!(g.valuation, Valuation::Settled);
        let p = put(24_100.0, 24_000.0, -0.01, 0.065).greeks(0.2).unwrap();
        assert_eq!((p.delta, p.gamma, p.vega, p.theta), (0.0, 0.0, 0.0, 0.0));
    }

    #[test]
    fn zero_volatility_is_a_discounted_forward_contract() {
        let c = call(110.0, 100.0, 1.0, 0.05);
        let d = (-0.05_f64).exp();
        assert!((c.price(0.0).unwrap() - 10.0 * d).abs() < 1e-12);
        let g = c.greeks(0.0).unwrap();
        assert!((g.delta - d).abs() < 1e-15);
        assert_eq!(g.gamma, 0.0);
        assert_eq!(g.valuation, Valuation::Live);
    }

    #[test]
    fn refuses_bad_inputs() {
        assert_eq!(
            Black76::new(OptionKind::Call, 0.0, 100.0, 1.0, at(0.0)),
            Err(InputError::NonPositiveUnderlying)
        );
        assert_eq!(
            Black76::new(OptionKind::Call, 100.0, f64::NAN, 1.0, at(0.0)),
            Err(InputError::NonPositiveStrike)
        );
        assert_eq!(
            Black76::new(OptionKind::Call, 100.0, 100.0, f64::INFINITY, at(0.0)),
            Err(InputError::NonFiniteInput)
        );
        assert_eq!(
            call(100.0, 100.0, 1.0, 0.0).price(-0.1),
            Err(InputError::InvalidVolatility)
        );
    }
}
