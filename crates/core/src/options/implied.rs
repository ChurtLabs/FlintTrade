//! Implied volatility that can say "no IV".
//!
//! The solver works on the undiscounted Black price. It first turns an
//! in-the-money price into the out-of-the-money option's price through
//! put-call parity (the time value is the same), then finds the total
//! volatility `s = sigma sqrt(T)` with Newton's method kept inside a bracket
//! that bisection narrows whenever a Newton step would leave it. The price is
//! increasing in `s`, so the bracket always holds the answer.
//!
//! Prices with no volatility behind them are refused with a reason code
//! rather than answered with a number: below intrinsic value, exactly at it
//! (no time value to measure), at or above the most the option can be worth,
//! not a valid number, settled, or not converging.
//!
//! A bracketed solver was chosen over a dependency on an implementation of
//! Jäckel's "Let's be rational" so the core keeps its short list of
//! dependencies; the tests check this solver against that implementation
//! (the `implied-vol` crate) and against recorded vectors from a second one.

use super::black76::{undiscounted, undiscounted_vega};
use super::{OptionKind, intrinsic};
use crate::codes::codes;

codes! {
    /// Why there is no implied volatility for a price.
    NoIv, "no implied volatility" {
        /// The price is below the option's intrinsic value.
        BelowIntrinsic => "BELOW_INTRINSIC",
        /// The price equals intrinsic value: no time value to measure.
        NoTimeValue => "NO_TIME_VALUE",
        /// The price is at or above the most the option can be worth (the
        /// discounted forward for a call, the discounted strike for a put).
        AboveUpperBound => "ABOVE_UPPER_BOUND",
        /// The price is negative or not a number.
        InvalidPrice => "INVALID_PRICE",
        /// The option is at or past its cut-off.
        Expired => "EXPIRED",
        /// The solver did not converge.
        NoConvergence => "NO_CONVERGENCE",
    }
}

const MAX_ITERATIONS: usize = 200;
/// The largest total volatility searched; the price is within rounding of its
/// upper bound long before this.
const MAX_TOTAL_VOLATILITY: f64 = 64.0;

/// The total volatility `sigma sqrt(T)` at which the undiscounted Black price
/// of the option is `price`.
///
/// `forward` and `strike` must already be positive and finite.
///
/// # Errors
///
/// [`NoIv`] with the reason there is no answer.
pub(crate) fn total_volatility(
    kind: OptionKind,
    forward: f64,
    strike: f64,
    price: f64,
) -> Result<f64, NoIv> {
    if !price.is_finite() || price < 0.0 {
        return Err(NoIv::InvalidPrice);
    }
    // Within a few rounding steps of the bounds there is no volatility to
    // recover, only rounding.
    let eps = 8.0 * f64::EPSILON * forward.max(strike);
    let floor = intrinsic(kind, forward, strike);
    let ceiling = match kind {
        OptionKind::Call => forward,
        OptionKind::Put => strike,
    };
    if price < floor - eps {
        return Err(NoIv::BelowIntrinsic);
    }
    if price <= floor + eps {
        return Err(NoIv::NoTimeValue);
    }
    if price >= ceiling - eps {
        return Err(NoIv::AboveUpperBound);
    }

    // Solve on the out-of-the-money side: same time value, no cancellation
    // against a large intrinsic value.
    let time_value = price - floor;
    let otm = if forward > strike {
        OptionKind::Put
    } else {
        OptionKind::Call
    };
    let gap = |total: f64| undiscounted(otm, forward, strike, total) - time_value;

    let mut low = 0.0_f64;
    let mut high = 1.0_f64;
    while gap(high) < 0.0 {
        low = high;
        high *= 2.0;
        if high > MAX_TOTAL_VOLATILITY {
            return Err(NoIv::NoConvergence);
        }
    }

    // Start at the inflection point of the price in total volatility, where
    // vega is largest, or at the at-the-money approximation near the money.
    let moneyness = (forward / strike).ln().abs();
    let mut total = if moneyness > 1e-3 {
        (2.0 * moneyness).sqrt()
    } else {
        (2.0 * std::f64::consts::PI).sqrt() * time_value / (forward * strike).sqrt()
    };
    if !(total > low && total < high) {
        total = 0.5 * (low + high);
    }

    for _ in 0..MAX_ITERATIONS {
        let value = gap(total);
        if value == 0.0 {
            return Ok(total);
        }
        if value > 0.0 {
            high = total;
        } else {
            low = total;
        }
        let vega = undiscounted_vega(forward, strike, total);
        let newton = total - value / vega;
        let next = if vega > 0.0 && newton > low && newton < high {
            newton
        } else {
            0.5 * (low + high)
        };
        if (next - total).abs() <= 4.0 * f64::EPSILON * next || high - low <= f64::EPSILON * high {
            return Ok(next);
        }
        total = next;
    }
    Err(NoIv::NoConvergence)
}

#[cfg(test)]
mod tests {
    use super::super::black76::Black76;
    use super::*;
    use crate::options::rate::at;

    fn round_trip(kind: OptionKind, forward: f64, strike: f64, years: f64, rate: f64, vol: f64) {
        let option = Black76::new(kind, forward, strike, years, at(rate)).unwrap();
        let price = option.price(vol).unwrap();
        let time_value = price - option.discount() * option.intrinsic();
        match option.implied_volatility(price) {
            Ok(back) if time_value > 1e-6 * forward => assert!(
                (back - vol).abs() < 1e-9,
                "{kind:?} F={forward} K={strike} T={years} vol={vol}: got {back}"
            ),
            // So little time value that the price barely moves with volatility:
            // any answer must still reproduce the price.
            Ok(back) => assert!((option.price(back).unwrap() - price).abs() < 1e-9 * forward),
            Err(reason) => assert!(
                reason == NoIv::NoTimeValue && time_value <= 1e-6 * forward,
                "{kind:?} F={forward} K={strike} T={years} vol={vol}: {reason:?}"
            ),
        }
    }

    #[test]
    fn recovers_the_volatility() {
        for &vol in &[0.05, 0.12, 0.2, 0.45, 1.0, 2.5] {
            for &strike in &[20_000.0, 23_500.0, 24_000.0, 24_500.0, 28_000.0] {
                for &kind in OptionKind::ALL {
                    round_trip(kind, 24_000.0, strike, 30.0 / 365.0, 0.065, vol);
                    round_trip(kind, 24_000.0, strike, 1.0, 0.0, vol);
                }
            }
        }
    }

    #[test]
    fn refuses_impossible_prices() {
        let call = Black76::new(OptionKind::Call, 110.0, 100.0, 0.5, at(0.05)).unwrap();
        let d = call.discount();
        assert_eq!(call.implied_volatility(9.0 * d), Err(NoIv::BelowIntrinsic));
        assert_eq!(call.implied_volatility(10.0 * d), Err(NoIv::NoTimeValue));
        assert_eq!(
            call.implied_volatility(110.0 * d),
            Err(NoIv::AboveUpperBound)
        );
        assert_eq!(call.implied_volatility(200.0), Err(NoIv::AboveUpperBound));
        assert_eq!(call.implied_volatility(-1.0), Err(NoIv::InvalidPrice));
        assert_eq!(call.implied_volatility(f64::NAN), Err(NoIv::InvalidPrice));
        let put = Black76::new(OptionKind::Put, 110.0, 100.0, 0.5, at(0.05)).unwrap();
        assert_eq!(put.implied_volatility(0.0), Err(NoIv::NoTimeValue));
        assert_eq!(
            put.implied_volatility(100.0 * d),
            Err(NoIv::AboveUpperBound)
        );
        let settled = Black76::new(OptionKind::Call, 110.0, 100.0, 0.0, at(0.05)).unwrap();
        assert_eq!(settled.implied_volatility(12.0), Err(NoIv::Expired));
    }

    #[test]
    fn a_stale_price_far_above_value_is_still_a_real_volatility_or_refused() {
        // A deep out-of-the-money call quoted at almost the whole forward is
        // a valid but huge volatility, never a capped stand-in like 300%.
        let call = Black76::new(OptionKind::Call, 100.0, 150.0, 7.0 / 365.0, at(0.0)).unwrap();
        let iv = call.implied_volatility(60.0).unwrap();
        assert!((call.price(iv).unwrap() - 60.0).abs() < 1e-9);
        assert!(iv > 10.0);
    }
}
