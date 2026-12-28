//! What a 1% move could cost.
//!
//! [`loss`] adds up, for each underlying, what its positions would lose if it
//! moved 1% up or down, whichever is worse, and sums the underlyings: they
//! may all move the wrong way together. A share or a future moves with its
//! own price. An option moves by its delta on the underlying, which is read
//! from its strike: near enough for a warning, since a contract far from its
//! strike has little delta. An option whose delta is not known counts as
//! moving in full. A bought option never loses more than it is worth.
//!
//! It is a warning's figure, not a margin: the delta is taken as it is now,
//! so a large short option can lose more than this.

use std::collections::BTreeMap;

use rust_decimal::Decimal;

use crate::orders::freeze::underlying_name;
use crate::orders::symbol::parse_option_symbol;

/// The move, as a fraction.
const MOVE: Decimal = Decimal::from_parts(1, 0, 0, false, 2);

/// One position, or an order as the position it would add.
#[derive(Debug, Clone, PartialEq)]
pub struct Leg<'a> {
    /// The contract.
    pub symbol: &'a str,
    /// Units: above zero bought, below zero sold.
    pub units: i64,
    /// Its price now.
    pub price: Decimal,
    /// An option's delta, when it is known: above zero for a call, below
    /// zero for a put.
    pub delta: Option<f64>,
}

/// The rupees each of `legs` gains when its underlying rises 1%, and falls 1%.
fn moved(leg: &Leg<'_>) -> (String, Decimal, Decimal) {
    let units = Decimal::from(leg.units);
    let name = underlying_name(leg.symbol).unwrap_or_else(|| leg.symbol.trim().to_uppercase());
    let option = parse_option_symbol(leg.symbol)
        .and_then(|option| Some((option.strike.parse::<Decimal>().ok()?, option.option_type)));
    let Some((strike, kind)) = option else {
        let up = units * leg.price * MOVE;
        return (name, up, -up);
    };
    let sign = if kind == "PE" {
        Decimal::NEGATIVE_ONE
    } else {
        Decimal::ONE
    };
    let delta = leg
        .delta
        .filter(|delta| delta.is_finite())
        .and_then(|delta| Decimal::try_from(delta).ok())
        .map_or(sign, |delta| delta.clamp(-Decimal::ONE, Decimal::ONE));
    let up = units * delta * strike * MOVE;
    let floor = if leg.units > 0 {
        -(units * leg.price)
    } else {
        Decimal::MIN
    };
    (name, up.max(floor), (-up).max(floor))
}

/// The most `legs` could lose in a 1% move of each underlying, in rupees;
/// zero when they lose nothing.
#[must_use]
pub fn loss(legs: &[Leg<'_>]) -> Decimal {
    let mut each: BTreeMap<String, (Decimal, Decimal)> = BTreeMap::new();
    for leg in legs {
        let (name, up, down) = moved(leg);
        let sum = each.entry(name).or_default();
        sum.0 += up;
        sum.1 += down;
    }
    each.values()
        .map(|(up, down)| -(*up).min(*down).min(Decimal::ZERO))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rs(value: i64) -> Decimal {
        Decimal::from(value)
    }

    const fn leg(symbol: &str, units: i64, price: Decimal, delta: Option<f64>) -> Leg<'_> {
        Leg {
            symbol,
            units,
            price,
            delta,
        }
    }

    #[test]
    fn a_future_or_share_loses_one_percent_of_its_value() {
        assert_eq!(
            loss(&[leg("NIFTY29DEC26FUT", 75, rs(24000), None)]),
            rs(18000)
        );
        assert_eq!(
            loss(&[leg("NIFTY29DEC26FUT", -75, rs(24000), None)]),
            rs(18000)
        );
        assert_eq!(loss(&[leg("RELIANCE", 10, rs(1500), None)]), rs(150));
        assert_eq!(loss(&[]), Decimal::ZERO);
    }

    #[test]
    fn an_option_moves_by_its_delta() {
        let sold = leg("NIFTY29DEC2624000CE", -75, rs(200), Some(0.5));
        assert_eq!(loss(std::slice::from_ref(&sold)), rs(9000));
        // Its delta not known, it moves in full.
        let unknown = Leg {
            delta: None,
            ..sold
        };
        assert_eq!(loss(&[unknown]), rs(18000));
        let nan = leg("NIFTY29DEC2624000PE", -75, rs(200), Some(f64::NAN));
        assert_eq!(loss(&[nan]), rs(18000));
    }

    #[test]
    fn a_bought_option_never_loses_more_than_it_is_worth() {
        let bought = leg("NIFTY29DEC2624000CE", 75, rs(20), Some(0.5));
        assert_eq!(loss(&[bought]), rs(1500));
    }

    #[test]
    fn one_underlying_hedges_itself_and_two_add_up() {
        let future = leg("NIFTY29DEC26FUT", 75, rs(24000), None);
        let put = leg("NIFTY29DEC2624000PE", 75, rs(300), Some(-0.5));
        assert_eq!(loss(&[future.clone(), put]), rs(9000));
        let other = leg("BANKNIFTY29DEC26FUT", -30, rs(50000), None);
        assert_eq!(loss(&[future, other]), rs(33000));
    }
}
