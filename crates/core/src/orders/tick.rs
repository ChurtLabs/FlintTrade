//! Rounding a price to a tick.
//!
//! An exchange accepts only prices that are whole multiples of the
//! contract's tick size. The tick comes from the instrument; nothing here
//! guesses it.

use rust_decimal::RoundingStrategy;

use super::OrderError;
use crate::Decimal;

crate::codes::codes! {
    /// Which way a price moves onto the tick grid.
    TickRounding, "tick rounding" {
        /// Down to the tick at or below the price.
        Down => "down",
        /// Up to the tick at or above the price.
        Up => "up",
        /// To the nearest tick; a price exactly halfway goes away from zero.
        Nearest => "nearest",
    }
}

/// `price` moved onto the grid of `tick`.
///
/// The result is a whole number of ticks, so rounding it again changes
/// nothing.
///
/// # Errors
///
/// [`OrderError::InvalidTick`] when `tick` is zero or negative, and
/// [`OrderError::Overflow`] when the price is too large for the grid.
pub fn round_to_tick(
    price: Decimal,
    tick: Decimal,
    rounding: TickRounding,
) -> Result<Decimal, OrderError> {
    if tick <= Decimal::ZERO {
        return Err(OrderError::InvalidTick);
    }
    let ticks = price.checked_div(tick).ok_or(OrderError::Overflow)?;
    let whole = match rounding {
        TickRounding::Down => ticks.floor(),
        TickRounding::Up => ticks.ceil(),
        TickRounding::Nearest => {
            ticks.round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero)
        }
    };
    let mut rounded = whole.checked_mul(tick).ok_or(OrderError::Overflow)?;
    // A whole number of ticks, written with the tick's own places: 40 on a
    // 0.05 grid reads 40.00. Exact, because it is a multiple of the tick.
    rounded.rescale(tick.scale());
    Ok(rounded)
}

/// Whether `price` is a whole number of `tick`s.
///
/// # Errors
///
/// [`OrderError::InvalidTick`] when `tick` is zero or negative.
pub fn is_on_tick(price: Decimal, tick: Decimal) -> Result<bool, OrderError> {
    if tick <= Decimal::ZERO {
        return Err(OrderError::InvalidTick);
    }
    let remainder = price.checked_rem(tick).ok_or(OrderError::Overflow)?;
    Ok(remainder.is_zero())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        text.parse().expect("decimal")
    }

    #[test]
    fn rounds_each_way() {
        assert_eq!(
            round_to_tick(d("101.23"), d("0.05"), TickRounding::Down),
            Ok(d("101.20"))
        );
        assert_eq!(
            round_to_tick(d("101.23"), d("0.05"), TickRounding::Up),
            Ok(d("101.25"))
        );
        assert_eq!(
            round_to_tick(d("101.225"), d("0.05"), TickRounding::Nearest),
            Ok(d("101.25"))
        );
        assert_eq!(
            round_to_tick(d("40"), d("0.05"), TickRounding::Up).map(|p| p.to_string()),
            Ok("40.00".to_owned())
        );
    }

    #[test]
    fn refuses_a_tick_that_is_not_positive() {
        assert_eq!(
            round_to_tick(d("1"), d("0"), TickRounding::Down),
            Err(OrderError::InvalidTick)
        );
        assert_eq!(
            round_to_tick(d("1"), d("-0.05"), TickRounding::Up),
            Err(OrderError::InvalidTick)
        );
        assert_eq!(is_on_tick(d("1"), d("0")), Err(OrderError::InvalidTick));
    }
}
