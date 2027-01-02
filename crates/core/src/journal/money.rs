//! Money as exact decimals.
//!
//! A float is read through its shortest text, the fewest digits that read
//! back as the same float, so `0.1` is one tenth, and sums, differences and
//! products are exact. A value that is not finite, or a result that does not fit a
//! [`Decimal`] (a 96-bit whole number with at most 28 places), has no exact
//! form.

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

/// The double nearest a decimal.
#[must_use]
pub fn to_f64(value: Decimal) -> f64 {
    let f = f64::from_str(&value.to_string()).unwrap_or(f64::NAN);
    if f == 0.0 && value.is_sign_negative() {
        -0.0
    } else {
        f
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
}
