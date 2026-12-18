//! Money as exact decimals.
//!
//! The journal's Python kept money in binary floats. Here each float is read
//! through its shortest text (the digits Python prints for it), so `0.1`
//! is one tenth, and sums, differences and products are exact. A value that
//! is not finite, or a result that does not fit a [`Decimal`] (a 96-bit
//! whole number with at most 28 places) exactly, has no exact form: the
//! caller then works that answer in floats as Python did.

use std::str::FromStr;

use rust_decimal::Decimal;

pub mod wire;

/// A float's shortest text as an exact decimal; `None` when it is not finite
/// or that text does not fit a [`Decimal`] exactly.
#[must_use]
pub fn exact(value: f64) -> Option<Decimal> {
    if !value.is_finite() {
        return None;
    }
    Decimal::from_str_exact(&format!("{value}")).ok()
}

/// An int's decimal text as an exact decimal, when it fits.
#[must_use]
pub fn exact_int(text: &str) -> Option<Decimal> {
    Decimal::from_str_exact(text).ok()
}

/// `a + b`, exactly.
#[must_use]
pub fn add(a: Decimal, b: Decimal) -> Option<Decimal> {
    let sum = a.checked_add(b)?;
    (sum.scale() == a.scale().max(b.scale())).then_some(sum)
}

/// `a - b`, exactly.
#[must_use]
pub fn sub(a: Decimal, b: Decimal) -> Option<Decimal> {
    let difference = a.checked_sub(b)?;
    (difference.scale() == a.scale().max(b.scale())).then_some(difference)
}

/// `a * b`, exactly.
#[must_use]
pub fn mul(a: Decimal, b: Decimal) -> Option<Decimal> {
    let scale = a.scale() + b.scale();
    if scale > 28 {
        return None;
    }
    let product = a.checked_mul(b)?;
    (product.scale() == scale).then_some(product)
}

/// The double nearest a decimal, as Python's `float(Decimal)` rounds it.
#[must_use]
pub fn to_f64(value: Decimal) -> f64 {
    let f = f64::from_str(&value.to_string()).unwrap_or(f64::NAN);
    if f == 0.0 && value.is_sign_negative() {
        -0.0
    } else {
        f
    }
}

/// `a / b` rounded to the decimal's precision, then to the nearest double.
#[must_use]
pub fn div_f64(a: Decimal, b: Decimal) -> Option<f64> {
    a.checked_div(b).map(to_f64)
}

/// Python's `round(value, places)` for a float: the nearest multiple of
/// `10**-places` to the float's exact binary value, ties to even, read
/// back as a float.
#[must_use]
pub fn py_round(value: f64, places: usize) -> f64 {
    if !value.is_finite() {
        return value;
    }
    let rounded = f64::from_str(&format!("{value:.places$}")).unwrap_or(value);
    if rounded == 0.0 && value.is_sign_negative() {
        -0.0
    } else {
        rounded
    }
}

/// Rounds a decimal to `places`, ties to even, as `Decimal.quantize` does.
#[must_use]
pub fn round_even(value: Decimal, places: u32) -> Decimal {
    value.round_dp_with_strategy(places, rust_decimal::RoundingStrategy::MidpointNearestEven)
}

/// A number in a sum: its float, and its exact decimal when it has one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Amount {
    /// The float Python held.
    pub float: f64,
    /// The exact decimal, when the float's text fits.
    pub exact: Option<Decimal>,
}

impl Amount {
    /// A float and its shortest text.
    #[must_use]
    pub fn of(float: f64) -> Self {
        Self {
            float,
            exact: exact(float),
        }
    }

    /// An int's decimal text: Python's float of it, and its exact decimal.
    #[must_use]
    pub fn of_int(text: &str) -> Self {
        Self {
            float: text.parse::<f64>().unwrap_or(f64::NAN),
            exact: exact_int(text),
        }
    }
}

/// `sum((a - b) * q)` over `terms`: in exact decimals when every step fits,
/// else Python's left-to-right float sum starting from `0.0`.
#[must_use]
pub fn sum_of_products(terms: &[(Amount, Amount, Amount)]) -> (f64, Option<Decimal>) {
    let exact_total = terms.iter().try_fold(Decimal::ZERO, |total, (a, b, q)| {
        let difference = sub(a.exact?, b.exact?)?;
        add(total, mul(difference, q.exact?)?)
    });
    match exact_total {
        Some(total) => (to_f64(total), Some(total)),
        None => {
            let mut total = 0.0;
            for (a, b, q) in terms {
                total += (a.float - b.float) * q.float;
            }
            (total, None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortest_text_is_exact() {
        assert_eq!(exact(0.1).map(|d| d.to_string()), Some("0.1".to_owned()));
        assert_eq!(exact(1e20).map(|d| d.scale()), Some(0));
        assert_eq!(exact(1e-29), None);
        assert_eq!(exact(1e30), None);
        assert_eq!(exact(f64::NAN), None);
    }

    #[test]
    fn noise_free_differences() {
        let d = sub(exact(0.3).unwrap(), exact(0.1).unwrap()).unwrap();
        assert!((to_f64(d) - 0.2).abs() < f64::EPSILON);
        assert_eq!(to_f64(d).to_bits(), 0.2_f64.to_bits());
    }

    #[test]
    fn rounding_matches_python() {
        assert_eq!(py_round(2.675, 2).to_bits(), 2.67_f64.to_bits());
        assert_eq!(py_round(0.125, 2).to_bits(), 0.12_f64.to_bits());
        assert_eq!(py_round(-0.001, 2).to_bits(), (-0.0_f64).to_bits());
    }
}
