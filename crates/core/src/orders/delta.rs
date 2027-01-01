//! What an order at Delta Exchange India costs, and the price at which
//! closing it again gives back both fees.
//!
//! Its fee is a part of what the contracts' coins are worth; an option's is
//! at most a part of its premium ([`super::brokerage::delta_fee`]). No tax is
//! taken from an order, but GST on the fee. Both orders are counted as
//! meeting one that waits, the dearer way for a future.

use rust_decimal::RoundingStrategy;

use super::brokerage::{DeltaRates, Liquidity, delta_fee, delta_rates};
use super::{OrderError, round_paise};
use crate::Decimal;
use crate::codes::Side;

/// The figures a break-even price is given to, in rupees a contract.
const PLACES: u32 = 4;

/// One order, filled whole at [`Self::price`]. Prices are in rupees a
/// contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeltaOrder {
    /// Buy or sell.
    pub side: Side,
    /// How many contracts.
    pub contracts: u64,
    /// The price of one.
    pub price: Decimal,
    /// For an option, what the coins in one contract are worth; `None` for a
    /// perpetual, which is worth its price.
    pub coins_worth: Option<Decimal>,
}

/// What an order costs, in rupees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeltaCost {
    /// The exchange's fee, before GST.
    pub fee: Decimal,
    /// The GST on it.
    pub gst: Decimal,
    /// Both.
    pub total: Decimal,
    /// The price of a contract at which closing the order gives back what it
    /// and the closing order cost, with an option's coin where it is. `None`
    /// when even a price of zero is not enough.
    pub break_even: Option<Decimal>,
}

/// What `order` costs.
///
/// # Errors
///
/// As [`delta_fee`].
pub fn delta_cost(order: &DeltaOrder) -> Result<DeltaCost, OrderError> {
    let over = OrderError::Overflow;
    let count = Decimal::from(order.contracts);
    let each = order.coins_worth.unwrap_or(order.price);
    let worth = each.checked_mul(count).ok_or(over.clone())?;
    let premium = match order.coins_worth {
        Some(_) => Some(order.price.checked_mul(count).ok_or(over.clone())?),
        None => None,
    };
    let total = delta_fee(premium, Liquidity::Taker, worth)?;
    let rates = delta_rates()?;
    // The total holds the GST, rounded with it once.
    let whole = Decimal::ONE_HUNDRED + rates.gst;
    let gst = round_paise(
        total
            .checked_mul(rates.gst)
            .and_then(|tax| tax.checked_div(whole))
            .ok_or(over.clone())?,
    );
    Ok(DeltaCost {
        fee: total - gst,
        gst,
        total,
        break_even: even(order, rates).ok_or(over)?,
    })
}

/// The price that gives both fees back; `None` past what the maths holds.
fn even(order: &DeltaOrder, rates: &DeltaRates) -> Option<Option<Decimal>> {
    let one = Decimal::ONE;
    let part = |pct: Decimal| {
        let taxed = pct.checked_mul(one + rates.gst / Decimal::ONE_HUNDRED)?;
        taxed.checked_div(Decimal::ONE_HUNDRED)
    };
    let price = order.price;
    // A fee that is `fixed` whatever the price, or `part` of it: the smaller.
    let (by_price, fixed) = match order.coins_worth {
        None => (part(rates.futures_taker)?, None),
        Some(worth) => (
            part(rates.option_cap)?,
            Some(worth.checked_mul(part(rates.options)?)?),
        ),
    };
    let fee = price.checked_mul(by_price)?;
    let entry = fixed.map_or(fee, |fixed| fixed.min(fee));
    let found = match order.side {
        Side::Buy => {
            let paid = price.checked_add(entry)?;
            let found = paid.checked_div(one - by_price)?;
            match fixed {
                Some(fixed) => found.min(paid.checked_add(fixed)?),
                None => found,
            }
        }
        Side::Sell => {
            let taken = price.checked_sub(entry)?;
            let found = taken.checked_div(one + by_price)?;
            fixed.map_or(found, |fixed| found.max(taken - fixed))
        }
    };
    // Never a price that is a little short of both fees.
    let away = match order.side {
        Side::Buy => RoundingStrategy::ToPositiveInfinity,
        Side::Sell => RoundingStrategy::ToNegativeInfinity,
    };
    let found = found.round_dp_with_strategy(PLACES, away).normalize();
    Some((found >= Decimal::ZERO).then_some(found))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        text.parse().expect("number")
    }

    fn cost(side: Side, contracts: u64, price: &str, worth: Option<&str>) -> DeltaCost {
        let order = DeltaOrder {
            side,
            contracts,
            price: d(price),
            coins_worth: worth.map(d),
        };
        delta_cost(&order).expect("cost")
    }

    /// What is made by opening at `price` and closing at `at`, both fees
    /// taken.
    fn made(side: Side, price: &str, at: Decimal, worth: Option<&str>) -> Decimal {
        let fee = |price: Decimal| {
            let premium = worth.map(|_| price * Decimal::from(1_000_000));
            let coins = worth.map_or(price, d) * Decimal::from(1_000_000);
            delta_fee(premium, Liquidity::Taker, coins).expect("fee") / Decimal::from(1_000_000)
        };
        let gained = match side {
            Side::Buy => at - d(price),
            Side::Sell => d(price) - at,
        };
        gained - fee(d(price)) - fee(at)
    }

    #[test]
    fn a_perpetual_pays_its_part_of_the_worth_and_gst() {
        let found = cost(Side::Buy, 10, "7650", None);
        // 0.05% of ₹76,500, and 18% of that.
        assert_eq!((found.fee, found.gst), (d("38.25"), d("6.89")));
        assert_eq!(found.total, found.fee + found.gst);
    }

    #[test]
    fn closing_at_the_break_even_gives_both_fees_back() {
        for (side, price, worth) in [
            (Side::Buy, "7650", None),
            (Side::Sell, "7650", None),
            // The fee of the coins' worth, and the cap on a cheap one.
            (Side::Buy, "459", Some("7650")),
            (Side::Sell, "459", Some("7650")),
            (Side::Buy, "3", Some("7650")),
            (Side::Sell, "3", Some("7650")),
            // Either side of the cap between opening and closing.
            (Side::Sell, "24", Some("7650")),
        ] {
            let at = cost(side, 1, price, worth).break_even.expect("price");
            let made = made(side, price, at, worth);
            assert!(
                (Decimal::ZERO..d("0.001")).contains(&made),
                "{side:?} {price}: {at} makes {made}"
            );
        }
    }

    #[test]
    fn an_order_too_large_to_work_out_says_so() {
        let order = DeltaOrder {
            side: Side::Buy,
            contracts: u64::MAX,
            price: Decimal::MAX,
            coins_worth: None,
        };
        assert_eq!(delta_cost(&order), Err(OrderError::Overflow));
    }
}
