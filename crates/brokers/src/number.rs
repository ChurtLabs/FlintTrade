//! Reading the numbers a gated payload carries as text.

use std::str::FromStr;

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

/// The decimal `text` spells: surrounding whitespace dropped, an optional
/// sign, digits with an optional point, and an optional exponent, as
/// Python's `Decimal(str)` reads them. `None` for anything else, for a value
/// that is not finite and for one past the decimal's range.
pub(crate) fn parse_decimal(text: &str) -> Option<Decimal> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().any(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let ok = text.bytes().all(|byte| {
        byte.is_ascii_digit() || matches!(byte, b'+' | b'-' | b'.' | b'e' | b'E' | b'_')
    });
    if !ok {
        return None;
    }
    if text.contains(['e', 'E']) {
        Decimal::from_scientific(text).ok()
    } else {
        Decimal::from_str(text).ok()
    }
}

/// A whole number of at least `minimum` that `text` spells, as a `u64`.
pub(crate) fn whole(text: &str, minimum: u64) -> Option<u64> {
    let number = parse_decimal(text)?;
    if number.fract() != Decimal::ZERO {
        return None;
    }
    let value = number.trunc().to_u64()?;
    (value >= minimum).then_some(value)
}

/// A decimal as JSON number text: the exact value, without trailing zeros.
pub(crate) fn json_number(value: Decimal) -> String {
    let text = value.normalize().to_string();
    if text == "-0" { "0".to_owned() } else { text }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_as_python_decimal_does() {
        assert_eq!(parse_decimal(" 5 "), Some(Decimal::from(5)));
        assert_eq!(parse_decimal("+3"), Some(Decimal::from(3)));
        assert_eq!(parse_decimal("1e2"), Some(Decimal::from(100)));
        assert_eq!(parse_decimal("101.0500"), Decimal::from_str("101.05").ok());
        assert_eq!(parse_decimal("abc"), None);
        assert_eq!(parse_decimal(""), None);
        assert_eq!(parse_decimal("nan"), None);
        assert_eq!(parse_decimal("inf"), None);
        assert_eq!(whole("10.0", 1), Some(10));
        assert_eq!(whole("1.5", 1), None);
        assert_eq!(whole("0", 1), None);
        assert_eq!(whole("0", 0), Some(0));
        assert_eq!(whole("-1", 0), None);
        assert_eq!(whole("1e30", 1), None);
        assert_eq!(
            json_number(Decimal::from_str("101.0500").unwrap()),
            "101.05"
        );
        assert_eq!(json_number(Decimal::from_str("-0.0").unwrap()), "0");
    }
}
