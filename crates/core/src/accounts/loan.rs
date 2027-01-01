//! What a broker lends on margin-funded shares (MTF), and what a day of it
//! costs. No broker says either, so both are estimates.
//!
//! The rates are the brokers' own published ones, before any price of the
//! user's own. Where a page leaves open how it counts, the higher cost is
//! used. A broker whose page gives no one rate for everybody has none here:
//! unknown, never free.

use rust_decimal::Decimal;
use time::Date;
use time::macros::date;

use crate::brokers::Broker;
use crate::orders::brokerage::with_gst;
use crate::orders::{OrderError, round_paise};

const YEAR: Decimal = Decimal::from_parts(365, 0, 0, false, 0);

/// How a broker charges for a day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Price {
    /// Hundred-thousandths of the loan a day, on a loan above so many rupees.
    Daily { parts: i64, above: i64 },
    /// Ten-thousandths of the loan a year.
    Yearly(i64),
    /// Ten-thousandths a year by the size of the whole loan, up to so many
    /// rupees each. A loan above the last has no published rate.
    YearlyBySize(&'static [(i64, i64)]),
    /// Rupees a day for each part of so many rupees, one begun counting whole.
    Slabs { each: i64, rupees: i64 },
}

/// A broker's published interest on margin-funded shares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoanRate {
    price: Price,
    /// The page it is from.
    pub source: &'static str,
    /// The day the page was read.
    pub read_on: Date,
}

impl LoanRate {
    /// What `broker` publishes, where it is one rate for everybody. Kotak
    /// Neo's depends on the plan and its pages disagree; Delta Exchange lends
    /// nothing to buy shares.
    #[must_use]
    pub const fn of(broker: Broker) -> Option<Self> {
        let (price, source) = match broker {
            Broker::Zerodha => (
                Price::Daily {
                    parts: 40,
                    above: 0,
                },
                "https://zerodha.com/charges/",
            ),
            Broker::Upstox => (
                Price::Slabs {
                    each: 40_000,
                    rupees: 20,
                },
                "https://upstox.com/brokerage-charges/",
            ),
            Broker::TradeSmart => (
                Price::Daily {
                    parts: 49,
                    above: 0,
                },
                "https://tradesmartonline.in/help/tradesmart-products/margin-trading-funding-mtf-terms-and-conditions/",
            ),
            Broker::Dhan => (
                Price::YearlyBySize(&[
                    (500_000, 1249),
                    (1_000_000, 1349),
                    (2_500_000, 1449),
                    (50_000_000, 1549),
                ]),
                "https://dhan.co/pricing/",
            ),
            Broker::Groww => (Price::Yearly(1495), "https://groww.in/pricing"),
            Broker::IndMoney => (
                Price::Daily {
                    parts: 40,
                    above: 10_000,
                },
                "https://www.indmoney.com/calculators/mtf-calculator",
            ),
            Broker::KotakNeo | Broker::Delta => return None,
        };
        Some(Self {
            price,
            source,
            read_on: date!(2026 - 12 - 30),
        })
    }

    /// What a day of `loan` rupees costs, to the paisa, or `None` where the
    /// broker publishes no rate for a loan that large.
    #[must_use]
    pub fn a_day(&self, loan: Decimal) -> Option<Decimal> {
        if loan <= Decimal::ZERO {
            return Some(Decimal::ZERO);
        }
        let yearly = |rate: i64| Some(loan.checked_mul(Decimal::new(rate, 4))? / YEAR);
        let cost = match self.price {
            Price::Daily { above, .. } if loan <= Decimal::from(above) => Decimal::ZERO,
            Price::Daily { parts, .. } => loan.checked_mul(Decimal::new(parts, 5))?,
            Price::Yearly(rate) => yearly(rate)?,
            Price::YearlyBySize(sizes) => {
                let (_, rate) = sizes
                    .iter()
                    .find(|(most, _)| loan <= Decimal::from(*most))?;
                yearly(*rate)?
            }
            Price::Slabs { each, rupees } => (loan / Decimal::from(each))
                .ceil()
                .checked_mul(Decimal::from(rupees))?,
        };
        Some(round_paise(cost))
    }
}

/// What `broker` charges to pledge funded shares once bought, and the same
/// again to take them off pledge when sold: rupees with the GST of `on`, for
/// one share and one day. Read on 1 January 2027 from the brokers' own pages;
/// `None` where a page names no amount.
///
/// # Errors
///
/// As [`brokerage::extra_charge`](crate::orders::brokerage::extra_charge).
pub fn pledge_fee(broker: Broker, on: Date) -> Result<Option<Decimal>, OrderError> {
    let rupees: i64 = match broker {
        // https://support.zerodha.com/, "Interest calculation for MTF".
        // https://dhan.co/support/, "What charges do I have to pay on MTF".
        Broker::Zerodha | Broker::Dhan => 15,
        // https://upstox.com/brokerage-charges/ and https://groww.in/pricing
        Broker::Upstox | Broker::Groww => 20,
        // TradeSmart's MTF terms and conditions.
        Broker::TradeSmart => 12,
        Broker::IndMoney | Broker::KotakNeo | Broker::Delta => return Ok(None),
    };
    with_gst(Decimal::from(rupees), on).map(Some)
}

/// What the broker lent on shares bought for `value`, of which the person
/// puts up `own`: never below nothing.
#[must_use]
pub fn lent(value: Decimal, own: Decimal) -> Option<Decimal> {
    Some(value.checked_sub(own)?.max(Decimal::ZERO))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        text.parse().expect("number")
    }

    fn a_day(broker: Broker, loan: &str) -> Option<Decimal> {
        LoanRate::of(broker).expect("a rate").a_day(d(loan))
    }

    #[test]
    fn a_day_costs_what_each_page_says() {
        for (broker, loan, cost) in [
            // Zerodha: "₹40 per lakh".
            (Broker::Zerodha, "100000", "40"),
            // TradeSmart's own example.
            (Broker::TradeSmart, "550000", "269.50"),
            // A slab begun counts whole.
            (Broker::Upstox, "40000", "20"),
            (Broker::Upstox, "40000.01", "40"),
            (Broker::Groww, "100000", "40.96"),
            // Dhan's rate is by the size of the whole loan.
            (Broker::Dhan, "500000", "171.10"),
            (Broker::Dhan, "500000.01", "184.79"),
            (Broker::Dhan, "50000000", "21219.18"),
            // INDmoney charges nothing up to ₹10,000.
            (Broker::IndMoney, "10000", "0"),
            (Broker::IndMoney, "20000", "8"),
            (Broker::Zerodha, "0", "0"),
        ] {
            assert_eq!(a_day(broker, loan), Some(d(cost)), "{broker:?} {loan}");
        }
    }

    #[test]
    fn what_no_page_says_is_unknown() {
        assert_eq!(a_day(Broker::Dhan, "50000000.01"), None);
        assert_eq!(LoanRate::of(Broker::KotakNeo), None);
        assert_eq!(LoanRate::of(Broker::Delta), None);
    }

    #[test]
    fn a_pledge_is_charged_with_its_tax() {
        let day = date!(2026 - 12 - 30);
        for (broker, fee) in [
            (Broker::Zerodha, Some("17.70")),
            (Broker::Dhan, Some("17.70")),
            (Broker::Upstox, Some("23.60")),
            (Broker::Groww, Some("23.60")),
            (Broker::TradeSmart, Some("14.16")),
            (Broker::IndMoney, None),
            (Broker::KotakNeo, None),
        ] {
            assert_eq!(pledge_fee(broker, day), Ok(fee.map(d)), "{broker:?}");
        }
    }

    #[test]
    fn a_loan_is_what_the_persons_own_money_leaves() {
        assert_eq!(lent(d("24000"), d("6000")), Some(d("18000")));
        assert_eq!(lent(d("24000"), d("25000")), Some(d("0")));
    }
}
