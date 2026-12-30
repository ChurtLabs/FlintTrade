//! What buying a share and selling its future on the same day would leave.
//!
//! A share's future meets the share's price when it expires, so whatever the
//! future stands above the share today is earned by holding both until then.
//! Out of it come the charges of four trades and the interest the money
//! would have earned elsewhere. A future below its share leaves nothing: the
//! opposite trade needs the share sold first, which nobody can do overnight
//! without borrowing it.

use time::Date;
use time::macros::date;

use crate::Decimal;

/// What money lent without risk earns in a year, as a fraction: RBI's
/// 91-day Treasury bill cut-off yield of [`MONEY_RATE_FROM`]'s auction.
pub const MONEY_RATE: Decimal = Decimal::from_parts(61_449, 0, 0, false, 6);
/// The day [`MONEY_RATE`] is from.
pub const MONEY_RATE_FROM: Date = date!(2026 - 12 - 09);

/// A share bought and its future sold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pair {
    /// What the share is bought at.
    pub share: Decimal,
    /// What the future is sold at.
    pub future: Decimal,
    /// Units of each: whole lots of the future.
    pub units: u64,
    /// Days until the future expires.
    pub days: u32,
}

/// What a [`Pair`] leaves if both are held until the future expires.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Carry {
    /// What the shares cost.
    pub money: Decimal,
    /// What the future stands above the shares, below zero when under them.
    pub gap: Decimal,
    /// What [`Self::money`] would have earned elsewhere.
    pub interest: Decimal,
    /// The gap less the charges and the interest.
    pub left: Decimal,
    /// The gap less the charges, in percent of [`Self::money`] a year.
    pub yearly_percent: Decimal,
}

impl Pair {
    /// What is left after `charges` on both sides, in and out, with money at
    /// `rate` a year. `None` on the day of expiry, for a price or units of
    /// zero, and for a figure too large to hold.
    #[must_use]
    pub fn carry(&self, charges: Decimal, rate: Decimal) -> Option<Carry> {
        if self.days == 0 || self.share <= Decimal::ZERO || self.future <= Decimal::ZERO {
            return None;
        }
        let units = Decimal::from(self.units);
        let year = Decimal::from(365);
        let days = Decimal::from(self.days);
        let money = self.share.checked_mul(units)?;
        let gap = self.future.checked_sub(self.share)?.checked_mul(units)?;
        let interest = money
            .checked_mul(rate)?
            .checked_mul(days)?
            .checked_div(year)?
            .round_dp(2);
        let kept = gap.checked_sub(charges)?;
        Some(Carry {
            money,
            gap,
            interest,
            left: kept.checked_sub(interest)?,
            yearly_percent: kept
                .checked_mul(Decimal::ONE_HUNDRED)?
                .checked_mul(year)?
                .checked_div(money.checked_mul(days)?)?
                .round_dp(2),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        text.parse().expect("number")
    }

    fn pair(share: u32, future: u32, days: u32) -> Pair {
        Pair {
            share: share.into(),
            future: future.into(),
            units: 500,
            days,
        }
    }

    #[test]
    fn the_gap_pays_the_charges_and_the_money_before_anything_is_left() {
        let carry = pair(1_000, 1_010, 73)
            .carry(d("1000"), d("0.06"))
            .expect("carry");
        assert_eq!(carry.money, d("500000"));
        assert_eq!(carry.gap, d("5000"));
        assert_eq!(carry.interest, d("6000"));
        assert_eq!(carry.left, d("-2000"));
        // 4,000 on 500,000 in a fifth of a year.
        assert_eq!(carry.yearly_percent, d("4"));
    }

    #[test]
    fn a_future_under_its_share_loses() {
        let carry = pair(1_000, 990, 73).carry(d("0"), d("0")).expect("carry");
        assert_eq!((carry.gap, carry.left), (d("-5000"), d("-5000")));
        assert_eq!(carry.yearly_percent, d("-5"));
    }

    #[test]
    fn nothing_is_said_of_no_days_no_units_or_no_price() {
        assert_eq!(pair(1_000, 1_010, 0).carry(d("0"), d("0")), None);
        assert_eq!(pair(0, 1_010, 5).carry(d("0"), d("0")), None);
        let none = Pair {
            units: 0,
            ..pair(1_000, 1_010, 5)
        };
        assert_eq!(none.carry(d("0"), d("0")), None);
    }

    #[test]
    fn the_rate_is_the_treasury_bill_s() {
        assert_eq!(MONEY_RATE, d("0.061449"));
    }
}
