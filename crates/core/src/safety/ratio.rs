//! Percentages of money, compared exactly.
//!
//! The Python works `numerator / denominator * 100` in floats and compares
//! the quotient with a percentage limit. Here the comparison is
//! `numerator * 100` against `limit * denominator`, in decimals, so no
//! rounding moves a value across a limit. A limit is a float from the
//! configuration and is read through its shortest text; one too small or too
//! large for a decimal still compares the way its value says.

use std::cmp::Ordering;

use rust_decimal::Decimal;

use crate::journal::money;

const HUNDRED: Decimal = Decimal::ONE_HUNDRED;

/// `numerator / denominator * 100` against `limit`, for a positive
/// denominator; `None` when the limit is NaN, which no value reaches.
pub(super) fn compare_pct(
    numerator: Decimal,
    denominator: Decimal,
    limit: f64,
) -> Option<Ordering> {
    if limit.is_nan() {
        return None;
    }
    let Some(limit) = money::exact(limit) else {
        // Past the decimal range: tiny (a sign) or huge.
        return Some(if limit.abs() < 1.0 {
            match (numerator.cmp(&Decimal::ZERO), limit > 0.0) {
                (Ordering::Greater, _) => Ordering::Greater,
                (Ordering::Equal, true) | (Ordering::Less, _) => Ordering::Less,
                (Ordering::Equal, false) => Ordering::Greater,
            }
        } else if limit > 0.0 {
            Ordering::Less
        } else {
            Ordering::Greater
        });
    };
    if let (Some(left), Some(right)) = (
        numerator.checked_mul(HUNDRED),
        limit.checked_mul(denominator),
    ) {
        return Some(left.cmp(&right));
    }
    // A product past the decimal range: compare the quotient, which is then
    // far from any limit a decimal holds.
    Some(match numerator.checked_div(denominator) {
        Some(quotient) => match quotient.checked_mul(HUNDRED) {
            Some(pct) => pct.cmp(&limit),
            None => quotient.cmp(&Decimal::ZERO),
        },
        None => numerator.cmp(&Decimal::ZERO),
    })
}

/// `numerator / denominator * 100`, for a positive denominator, to a
/// decimal's precision; saturated at the decimal range.
pub(super) fn pct(numerator: Decimal, denominator: Decimal) -> Decimal {
    let saturated = || {
        if numerator.is_sign_negative() {
            Decimal::MIN
        } else {
            Decimal::MAX
        }
    };
    if let Some(value) = numerator
        .checked_mul(HUNDRED)
        .and_then(|scaled| scaled.checked_div(denominator))
    {
        return value;
    }
    numerator
        .checked_div(denominator)
        .and_then(|quotient| quotient.checked_mul(HUNDRED))
        .unwrap_or_else(saturated)
}

/// A float's shortest text as a decimal, rounded past a decimal's places as
/// the money wire reads it; `None` when it is not finite or too large.
pub(super) fn decimal_of(value: f64) -> Option<Decimal> {
    if !value.is_finite() {
        return None;
    }
    money::exact(value).or_else(|| format!("{value}").parse::<Decimal>().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        text.parse().expect("decimal")
    }

    #[test]
    fn exact_at_the_limit() {
        assert_eq!(compare_pct(d("57"), d("100"), 57.0), Some(Ordering::Equal));
        assert_eq!(compare_pct(d("7"), d("100"), 7.0), Some(Ordering::Equal));
        assert_eq!(
            compare_pct(d("3000"), d("100000"), 3.0),
            Some(Ordering::Equal)
        );
        assert_eq!(compare_pct(d("1"), d("3"), 33.33), Some(Ordering::Greater));
    }

    #[test]
    fn limits_past_the_decimal_range() {
        assert_eq!(
            compare_pct(d("1"), d("100"), 1e-30),
            Some(Ordering::Greater)
        );
        assert_eq!(compare_pct(d("0"), d("100"), 1e-30), Some(Ordering::Less));
        assert_eq!(
            compare_pct(d("0"), d("100"), -1e-30),
            Some(Ordering::Greater)
        );
        assert_eq!(compare_pct(d("1"), d("100"), 1e300), Some(Ordering::Less));
        assert_eq!(
            compare_pct(d("1"), d("100"), -1e300),
            Some(Ordering::Greater)
        );
        assert_eq!(compare_pct(d("1"), d("100"), f64::NAN), None);
    }

    #[test]
    fn products_past_the_range() {
        let big = Decimal::MAX;
        assert_eq!(compare_pct(big, d("1"), 5.0), Some(Ordering::Greater));
        assert_eq!(pct(big, d("1")), Decimal::MAX);
        assert_eq!(pct(d("1"), d("3")).round_dp(4), d("33.3333"));
    }

    #[test]
    fn floats_read_as_money() {
        assert_eq!(decimal_of(0.1), Some(d("0.1")));
        assert_eq!(decimal_of(1e-30), Some(Decimal::ZERO));
        assert_eq!(decimal_of(1e300), None);
        assert_eq!(decimal_of(f64::INFINITY), None);
    }
}
