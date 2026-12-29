//! Prices off the wire, as exact decimals.
//!
//! Upstox sends every price as a 64-bit float. Each one is read once
//! through its shortest text (the digits a float prints as, so `101.05` is
//! exactly 101.05) with [`flinttrade_core::journal::money::exact`]. No float
//! is kept past that point.
//!
//! A price is kept as the broker sent it and never moved to a trading tick.
//! Ticks differ by market and by price (₹0.01 for a cheap share, ₹0.0025 for
//! currency) and change over time, so a wrong or newer tick would alter a
//! price that really traded. Only the noise a float can carry (0.1 + 0.2)
//! is removed, by rounding to [`PLACES`]. An order's own price is moved to
//! its contract's tick where the order is made.

use flinttrade_core::Decimal;
use flinttrade_core::journal::money;
use rust_decimal::RoundingStrategy;

/// The decimal places a price is read to: the finest tick on the Indian
/// exchanges, currency's ₹0.0025, needs four.
pub const PLACES: u32 = 4;

/// The fewest places a price is written with: 40 reads 40.00.
const FEWEST_PLACES: u32 = 2;

/// `value` as an exact decimal to at most [`PLACES`] and at least two places.
///
/// `None` when `value` is not finite, has no exact decimal form, or rounds
/// to zero, which is never a price.
#[must_use]
pub fn read(value: f64) -> Option<Decimal> {
    tidy(money::exact(value)?)
}

/// An exact price written the one way FlintTrade writes prices: at most
/// [`PLACES`] places, at least two, and `None` for zero.
#[must_use]
pub fn tidy(exact: Decimal) -> Option<Decimal> {
    let mut price = exact
        .round_dp_with_strategy(PLACES, RoundingStrategy::MidpointAwayFromZero)
        .normalize();
    if price.is_zero() {
        return None;
    }
    if price.scale() < FEWEST_PLACES {
        price.rescale(FEWEST_PLACES);
    }
    Some(price)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: f64) -> Option<String> {
        read(value).map(|price| price.to_string())
    }

    #[test]
    fn reads_a_float_exactly() {
        for (value, expected) in [
            (101.05, "101.05"),
            (101.07, "101.07"),
            (7.43, "7.43"),
            (90.1225, "90.1225"),
            (24_123.47, "24123.47"),
            (40.0, "40.00"),
            (245.3, "245.30"),
            (-1.5, "-1.50"),
        ] {
            assert_eq!(text(value).as_deref(), Some(expected));
        }
    }

    #[test]
    fn removes_float_noise() {
        assert_eq!(text(0.1 + 0.2).as_deref(), Some("0.30"));
        assert_eq!(text(90.122_500_000_000_01).as_deref(), Some("90.1225"));
    }

    #[test]
    fn gives_nothing_for_what_is_not_a_price() {
        for value in [f64::NAN, f64::INFINITY, 1e300, 0.0, 0.000_01] {
            assert_eq!(read(value), None, "{value}");
        }
    }
}
