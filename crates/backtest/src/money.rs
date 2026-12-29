//! Money in the engine: exact decimals.
//!
//! Prices, fills, premiums, charges, P&L, capital and equity are
//! [`Decimal`]s. A float a caller gives (a bar's price, a premium, a
//! commission) is read once through its shortest decimal text, the digits
//! Python prints for it, so `0.1` is one tenth and `101.35` is exactly
//! 101.35. From there every sum, difference and product is exact: one that
//! would need more than 28 decimal places, or a whole number past 96 bits, is
//! refused with an error, never rounded.
//!
//! Ratios that are not money (returns, drawdown fractions, Sharpe and the
//! like) stay `f64`; each is worked from the nearest doubles to exact money
//! figures, so it is the same on every build host.

use std::str::FromStr;

use flinttrade_core::Decimal;

use crate::errors::EngineError;

/// A float's shortest text as an exact decimal; `None` when the float is not
/// finite or that text does not fit a [`Decimal`] (28 places, 96 bits).
#[must_use]
pub fn from_f64(value: f64) -> Option<Decimal> {
    if !value.is_finite() {
        return None;
    }
    // `{}` prints the shortest text that reads back as the same double, with
    // no exponent: 100.0 is "100", 1e-5 is "0.00001".
    Decimal::from_str_exact(&format!("{value}"))
        .ok()
        .map(|number| exact(number, number.scale()))
}

/// `value` as the exact result at `scale`: a zero, which `rust_decimal` may
/// give at another scale or with a sign, is plain zero at that scale.
fn exact(value: Decimal, scale: u32) -> Decimal {
    if value.is_zero() {
        Decimal::new(0, scale)
    } else {
        value
    }
}

/// [`from_f64`], or [`EngineError::InvalidInput`] naming `what`.
///
/// # Errors
///
/// When `value` is not finite or does not fit a decimal.
pub fn read(value: f64, what: impl FnOnce() -> String) -> Result<Decimal, EngineError> {
    from_f64(value).ok_or_else(|| {
        EngineError::invalid_input(format!(
            "{} must be a finite number that fits a decimal (at most 28 places)",
            what()
        ))
    })
}

/// The double nearest `value`, as Python's `float(Decimal)` rounds it.
#[must_use]
pub fn to_f64(value: Decimal) -> f64 {
    f64::from_str(&value.to_string()).unwrap_or(f64::NAN)
}

/// `numerator / denominator` worked in doubles from the nearest double to
/// each: a return or a fraction, which is not money.
#[must_use]
pub fn ratio(numerator: Decimal, denominator: Decimal) -> f64 {
    to_f64(numerator) / to_f64(denominator)
}

/// `a + b`, exactly, or `None` when the sum does not fit.
#[must_use]
pub fn add(a: Decimal, b: Decimal) -> Option<Decimal> {
    let scale = a.scale().max(b.scale());
    settled(a.checked_add(b)?, a.is_zero() || b.is_zero(), scale)
}

/// `a - b`, exactly, or `None` when the difference does not fit.
#[must_use]
pub fn sub(a: Decimal, b: Decimal) -> Option<Decimal> {
    let scale = a.scale().max(b.scale());
    settled(a.checked_sub(b)?, a.is_zero() || b.is_zero(), scale)
}

/// A sum at the larger scale of its two parts, or `None` when places were
/// lost: `rust_decimal` drops places rather than overflow. A part that is
/// zero comes back as the other part at that part's own scale, which loses
/// nothing, so its places are written out.
fn settled(sum: Decimal, plus_zero: bool, scale: u32) -> Option<Decimal> {
    let mut sum = exact(sum, scale);
    if plus_zero {
        sum.rescale(scale);
    }
    (sum.scale() == scale).then_some(sum)
}

/// `a * b`, exactly, or `None` when the product does not fit.
#[must_use]
pub fn mul(a: Decimal, b: Decimal) -> Option<Decimal> {
    let scale = a.scale() + b.scale();
    if scale > 28 {
        return None;
    }
    let product = exact(a.checked_mul(b)?, scale);
    (product.scale() == scale).then_some(product)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        text.parse().expect("decimal")
    }

    #[test]
    fn floats_read_through_their_shortest_text() {
        assert_eq!(from_f64(0.1), Some(d("0.1")));
        assert_eq!(from_f64(100.0).map(|v| v.to_string()), Some("100".into()));
        assert_eq!(from_f64(1e-5), Some(d("0.00001")));
        assert_eq!(from_f64(0.1 + 0.2), Some(d("0.30000000000000004")));
        assert_eq!(from_f64(f64::NAN), None);
        assert_eq!(from_f64(f64::INFINITY), None);
        assert_eq!(from_f64(1e-30), None, "more than 28 places");
        assert_eq!(from_f64(1e30), None, "past 96 bits");
    }

    #[test]
    fn arithmetic_is_exact_or_refused() {
        assert_eq!(add(d("0.1"), d("0.2")), Some(d("0.3")));
        assert_eq!(sub(d("101.35"), d("0.05")), Some(d("101.30")));
        assert_eq!(mul(d("100"), d("1.001")), Some(d("100.100")));
        assert_eq!(mul(d("0.00000000000001"), d("0.000000000000001")), None);
        assert_eq!(add(Decimal::MAX, Decimal::ONE), None);
        assert_eq!(mul(Decimal::MAX, Decimal::TWO), None);
        // Past 96 bits with places to spare: rust_decimal would round.
        assert_eq!(mul(d("79228162514264337593.5433950335"), d("10")), None);
    }

    #[test]
    fn a_zero_result_is_plain_zero_at_the_exact_scale() {
        let text = |value: Option<Decimal>| value.map(|value| value.to_string());
        assert_eq!(text(mul(d("0.00"), d("-1"))), Some("0.00".into()));
        assert_eq!(text(mul(d("0.00"), d("15"))), Some("0.00".into()));
        assert_eq!(text(sub(d("1311.55"), d("1311.55"))), Some("0.00".into()));
        assert_eq!(text(add(d("1.50"), d("-1.5"))), Some("0.00".into()));
        assert_eq!(text(from_f64(-0.0)), Some("0".into()));
        assert!(!mul(d("-0.00"), d("1")).expect("zero").is_sign_negative());
    }

    #[test]
    fn adding_a_zero_with_more_places_is_exact() {
        // Charges of 0.00 on a small fill, taken from a whole-rupee profit.
        let text = |value: Option<Decimal>| value.map(|value| value.to_string());
        assert_eq!(text(add(d("5"), d("0.00"))), Some("5.00".into()));
        assert_eq!(text(add(d("0.00"), d("5"))), Some("5.00".into()));
        assert_eq!(text(sub(d("5"), d("0.00"))), Some("5.00".into()));
        assert_eq!(text(sub(d("0.00"), d("5"))), Some("-5.00".into()));
    }

    #[test]
    fn doubles_are_the_nearest() {
        assert_eq!(to_f64(d("0.1")), 0.1);
        assert_eq!(to_f64(d("0.30000000000000004")), 0.1 + 0.2);
        assert_eq!(ratio(d("1"), d("4")), 0.25);
    }
}
