//! What an account's fills realised, for the overtrading guard's loss streak.
//!
//! A Live account's streak is worked out afresh from the broker's own record
//! of the day: the positions carried in and every fill since. So a fill made
//! outside FlintTrade counts, one read twice counts once, and a restart
//! changes nothing. A position's average moves only when it grows, as in the
//! Practice account. Charges are not taken off.

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;

use crate::codes::Side;
use crate::ist::IstDateTime;

/// One position as the day began: contract and product, signed units and
/// average price.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Carried {
    /// Contract symbol.
    pub symbol: String,
    /// Exchange.
    pub exchange: String,
    /// Product.
    pub product: String,
    /// Signed units.
    pub quantity: i64,
    /// Average price.
    pub average: Decimal,
}

/// One fill of the day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fill {
    /// The broker's id of the order it filled.
    pub order_id: String,
    /// Contract symbol.
    pub symbol: String,
    /// Exchange.
    pub exchange: String,
    /// Product.
    pub product: String,
    /// Bought or sold.
    pub side: Side,
    /// Units, above zero.
    pub quantity: i64,
    /// Fill price.
    pub price: Decimal,
    /// When it filled.
    pub at: IstDateTime,
}

/// Exchange, contract symbol and product.
type Position<'a> = (&'a str, &'a str, &'a str);

/// A [`Position`] and the order's id: a broker may use one id on two
/// exchanges.
type Order<'a> = (&'a str, &'a str, &'a str, &'a str);

/// What the account holds now in one contract and product.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Net<'a> {
    /// Exchange.
    pub exchange: &'a str,
    /// Contract symbol.
    pub symbol: &'a str,
    /// Product.
    pub product: &'a str,
    /// Signed units.
    pub quantity: i64,
}

/// What each order that closed something realised, in the order they last
/// filled, and when that was. An order filled in parts is one result.
/// `fills` with the same time are taken as given, so give them oldest first.
///
/// A contract counts only when `carried` and `fills` add up to what the
/// account holds of it now (`held`), in every product. A position moved from
/// one product to another is no fill, so nothing here can say what its later
/// fills closed.
#[must_use]
pub fn closed_results(
    carried: &[Carried],
    fills: &[Fill],
    held: &[Net<'_>],
) -> Vec<(Decimal, IstDateTime)> {
    let mut open: BTreeMap<Position<'_>, (i64, Decimal)> = carried
        .iter()
        .map(|p| {
            (
                (&*p.exchange, &*p.symbol, &*p.product),
                (p.quantity, p.average),
            )
        })
        .collect();
    let mut fills: Vec<&Fill> = fills.iter().filter(|fill| fill.quantity > 0).collect();
    fills.sort_by_key(|fill| fill.at.as_offset());
    let mut results: Vec<(Order<'_>, Decimal, IstDateTime)> = Vec::new();
    for fill in fills {
        let (net, average) = open
            .entry((&fill.exchange, &fill.symbol, &fill.product))
            .or_default();
        let signed = match fill.side {
            Side::Buy => fill.quantity,
            Side::Sell => -fill.quantity,
        };
        let closing = if net.signum() == -signed.signum() {
            fill.quantity.min(net.saturating_abs())
        } else {
            0
        };
        if closing > 0 {
            let gain =
                (fill.price - *average) * Decimal::from(closing) * Decimal::from(net.signum());
            let order = (
                &*fill.exchange,
                &*fill.symbol,
                &*fill.product,
                &*fill.order_id,
            );
            match results.iter().position(|(other, ..)| *other == order) {
                Some(at) => {
                    let (_, before, _) = results.remove(at);
                    results.push((order, before + gain, fill.at));
                }
                None => results.push((order, gain, fill.at)),
            }
        }
        let opening = fill.quantity - closing;
        let left = net.saturating_abs() - closing;
        if opening > 0 {
            *average = (*average * Decimal::from(left) + fill.price * Decimal::from(opening))
                / Decimal::from(left.saturating_add(opening));
        }
        *net = net.saturating_add(signed);
    }
    let mut left: BTreeMap<Position<'_>, i64> = open
        .into_iter()
        .map(|(position, (net, _))| (position, net))
        .collect();
    for held in held {
        let position = (held.exchange, held.symbol, held.product);
        let net = left.entry(position).or_default();
        *net = net.saturating_sub(held.quantity);
    }
    let unexplained: BTreeSet<(&str, &str)> = left
        .into_iter()
        .filter(|(_, net)| *net != 0)
        .map(|((exchange, symbol, _), _)| (exchange, symbol))
        .collect();
    results
        .into_iter()
        .filter(|((exchange, symbol, ..), ..)| !unexplained.contains(&(*exchange, *symbol)))
        .map(|(_, gain, at)| (gain, at))
        .collect()
}

#[cfg(test)]
mod tests {
    use time::macros::{date, time};

    use super::*;

    fn fill(order: &str, side: Side, quantity: i64, price: i64, minute: i64) -> Fill {
        Fill {
            order_id: order.to_owned(),
            symbol: "SAIL".to_owned(),
            exchange: "NSE".to_owned(),
            product: "MIS".to_owned(),
            side,
            quantity,
            price: Decimal::from(price),
            at: IstDateTime::from_offset(
                IstDateTime::new(date!(2026 - 12 - 28), time!(10:00)).as_offset()
                    + time::Duration::minutes(minute),
            ),
        }
    }

    /// The results when the account now holds what the fills left.
    fn gains(carried: &[Carried], fills: &[Fill]) -> Vec<Decimal> {
        let mut now: BTreeMap<&str, i64> = BTreeMap::new();
        for held in carried {
            *now.entry(&held.product).or_default() += held.quantity;
        }
        for fill in fills {
            *now.entry(&fill.product).or_default() += match fill.side {
                Side::Buy => fill.quantity,
                Side::Sell => -fill.quantity,
            };
        }
        let held: Vec<Net<'_>> = now
            .into_iter()
            .map(|(product, quantity)| Net {
                exchange: "NSE",
                symbol: "SAIL",
                product,
                quantity,
            })
            .collect();
        gains_holding(carried, fills, &held)
    }

    fn gains_holding(carried: &[Carried], fills: &[Fill], held: &[Net<'_>]) -> Vec<Decimal> {
        closed_results(carried, fills, held)
            .into_iter()
            .map(|(gain, _)| gain)
            .collect()
    }

    #[test]
    fn each_order_that_closes_gives_one_result() {
        use Side::{Buy, Sell};
        // Bought in two at ₹100 and ₹110, sold in two parts at ₹100, given
        // out of order: one loss of ₹5 a unit.
        let fills = [
            fill("c", Sell, 15, 100, 4),
            fill("a", Buy, 10, 100, 1),
            fill("b", Buy, 10, 110, 2),
            fill("c", Sell, 5, 100, 3),
        ];
        assert_eq!(gains(&[], &fills), [Decimal::from(-100)]);
        // Through flat: 10 long closed at a loss of ₹2, then 5 short from
        // ₹98 closed at a gain of ₹3.
        let fills = [
            fill("a", Buy, 10, 100, 1),
            fill("b", Sell, 15, 98, 2),
            fill("c", Buy, 5, 95, 3),
        ];
        assert_eq!(gains(&[], &fills), [Decimal::from(-20), Decimal::from(15)]);
        assert_eq!(gains(&[], &fills[..1]), [], "nothing closed");
    }

    #[test]
    fn a_position_carried_in_is_closed_against_its_own_average() {
        let carried = Carried {
            symbol: "SAIL".to_owned(),
            exchange: "NSE".to_owned(),
            product: "MIS".to_owned(),
            quantity: -10,
            average: Decimal::from(100),
        };
        let bought = [fill("a", Side::Buy, 10, 103, 1)];
        assert_eq!(
            gains(std::slice::from_ref(&carried), &bought),
            [Decimal::from(-30)]
        );
        // Another product is another position.
        let other = Carried {
            product: "CNC".to_owned(),
            ..carried
        };
        assert_eq!(gains(&[other], &bought), []);
    }

    #[test]
    fn a_contract_whose_fills_do_not_explain_what_is_held_counts_for_nothing() {
        use Side::{Buy, Sell};
        // Bought for the day and moved to delivery, which is no fill, then
        // sold short and bought back twice at a gain.
        let mut fills = vec![
            fill("a", Buy, 10, 100, 1),
            fill("b", Sell, 10, 98, 2),
            fill("c", Buy, 10, 97, 3),
            fill("d", Sell, 10, 96, 4),
            fill("e", Buy, 10, 95, 5),
        ];
        let held = [Net {
            exchange: "NSE",
            symbol: "SAIL",
            product: "CNC",
            quantity: 10,
        }];
        assert_eq!(gains_holding(&[], &fills, &held), []);
        // Another contract still counts.
        for (order, side, price) in [("f", Buy, 50), ("g", Sell, 48)] {
            fills.push(Fill {
                symbol: "NMDC".to_owned(),
                ..fill(order, side, 1, price, 6)
            });
        }
        assert_eq!(gains_holding(&[], &fills, &held), [Decimal::from(-2)]);
    }

    #[test]
    fn one_order_number_on_two_contracts_is_two_orders() {
        let on = |symbol: &str, fill: Fill| Fill {
            symbol: symbol.to_owned(),
            ..fill
        };
        let fills = [
            fill("a", Side::Buy, 1, 100, 1),
            on("NMDC", fill("b", Side::Buy, 1, 100, 2)),
            fill("c", Side::Sell, 1, 90, 3),
            on("NMDC", fill("c", Side::Sell, 1, 120, 4)),
        ];
        assert_eq!(
            gains_holding(&[], &fills, &[]),
            [Decimal::from(-10), Decimal::from(20)]
        );
    }
}
