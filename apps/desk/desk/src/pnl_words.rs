//! A P&L in words, with its sign, for the plots and the tables.

use flinttrade_core::Decimal;
use flinttrade_view::en_in;

/// A P&L on a plot's axis: whole rupees with the sign, `+₹1,235`.
#[must_use]
pub fn pnl_axis(value: Decimal) -> String {
    let rounded = value.round_dp(0);
    if rounded.is_zero() {
        en_in::rupees(Decimal::ZERO, 0)
    } else if rounded.is_sign_positive() {
        format!("+{}", en_in::rupees(rounded, 0))
    } else {
        en_in::rupees(rounded, 0)
    }
}

/// A P&L in words with its sign, as the totals show it: `+₹1,234.50`.
#[must_use]
pub fn pnl_text(value: Decimal) -> String {
    let rounded = value.round_dp(2);
    if rounded.is_zero() {
        en_in::rupees(Decimal::ZERO, 2)
    } else if rounded.is_sign_positive() {
        format!("+{}", en_in::rupees(rounded, 2))
    } else {
        en_in::rupees(rounded, 2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn d(text: &str) -> Decimal {
        Decimal::from_str(text).expect("decimal")
    }

    #[::core::prelude::v1::test]
    fn pnl_reads_with_its_sign_to_the_paisa() {
        assert_eq!(pnl_text(Decimal::ZERO), "₹0.00");
        assert_eq!(pnl_text(d("1234.5")), "+₹1,234.50");
        assert_eq!(pnl_text(d("-0.004")), "₹0.00");
        assert_eq!(pnl_text(d("-150000")), "-₹1,50,000.00");
        assert_eq!(pnl_axis(d("1234.6")), "+₹1,235");
        assert_eq!(pnl_axis(d("-0.4")), "₹0");
        assert_eq!(pnl_axis(d("-1250000")), "-₹12,50,000");
    }
}
