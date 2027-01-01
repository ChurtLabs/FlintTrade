//! The record of a strategy on the Practice account, and its score.
//!
//! A strategy's own fills are paired into trades here, first in, first out,
//! each run on its own. The record counts what a good-looking score would
//! leave out: trades still open when a run ended, trades someone else closed
//! at a price nobody knows, and entries that were refused.
//!
//! Nothing here reads a clock or a file, or sends an order.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::Serialize;

use crate::ist::IstDateTime;

/// Something a strategy's orders did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// The run it happened in.
    pub run: String,
    /// When.
    pub at: IstDateTime,
    /// What.
    pub what: What,
}

/// What an [`Event`] tells.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    /// Units changed hands.
    Filled {
        /// Whether it bought.
        is_buy: bool,
        /// Units.
        units: Decimal,
        /// The price; `None` when it was closed from outside the strategy
        /// at a price that could not be found.
        price: Option<Decimal>,
        /// Estimated charges.
        charges: Decimal,
        /// Why, by code.
        reason: String,
    },
    /// An entry that was not placed.
    Refused {
        /// Why, by code.
        code: String,
    },
}

/// Units bought and sold again, or the other way round.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Trade {
    /// The run it was made in.
    #[serde(skip)]
    pub run: String,
    /// Whether it bought first.
    pub is_long: bool,
    /// Units.
    pub units: Decimal,
    /// When it opened.
    #[serde(serialize_with = "moment")]
    pub opened: IstDateTime,
    /// The price it opened at.
    pub entry: Decimal,
    /// When it closed.
    #[serde(serialize_with = "moment")]
    pub closed: IstDateTime,
    /// The price it closed at, when known.
    pub exit: Option<Decimal>,
    /// The charges of both sides.
    pub charges: Decimal,
    /// What it made or lost after charges, when known.
    pub result: Option<Decimal>,
    /// Why it closed, by code.
    pub reason: String,
}

fn moment<S: serde::Serializer>(at: &IstDateTime, to: S) -> Result<S::Ok, S::Error> {
    time::serde::rfc3339::serialize(&at.as_offset(), to)
}

/// How a strategy did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Score {
    /// Closed trades with a known result.
    pub trades: usize,
    /// Of those, the ones that made money after charges.
    pub wins: usize,
    /// What they made or lost together, after charges.
    pub net: Decimal,
    /// Their charges.
    pub charges: Decimal,
    /// The best one.
    pub best: Decimal,
    /// The worst one.
    pub worst: Decimal,
    /// The deepest fall of the running result from its high, as a positive
    /// amount.
    pub worst_fall: Decimal,
    /// Trades not counted: closed from outside at an unknown price.
    pub unknown: usize,
    /// Entries not closed in their run, not counted either.
    pub open: usize,
    /// Entries placed.
    pub entries: usize,
    /// Entries not placed, by why.
    pub refused: BTreeMap<String, usize>,
}

/// An entry, or what is left of it.
struct Open {
    is_long: bool,
    units: Decimal,
    price: Decimal,
    charges: Decimal,
    at: IstDateTime,
}

/// The part of `amount` that `units` of `of` carry.
fn share(amount: Decimal, units: Decimal, of: Decimal) -> Decimal {
    amount
        .checked_mul(units)
        .and_then(|part| part.checked_div(of))
        .unwrap_or_default()
}

/// The closed trades of `events`, in the order they closed, and the score.
/// `events` must be in the order they happened.
#[must_use]
pub fn score(events: &[Event]) -> (Vec<Trade>, Score) {
    let mut score = Score::default();
    let mut trades = Vec::new();
    let mut books: BTreeMap<&str, Vec<Open>> = BTreeMap::new();
    for event in events {
        let (is_buy, units, price, charges, reason) = match &event.what {
            What::Refused { code } => {
                *score.refused.entry(code.clone()).or_default() += 1;
                continue;
            }
            What::Filled {
                is_buy,
                units,
                price,
                charges,
                reason,
            } => (*is_buy, *units, *price, *charges, reason),
        };
        let book = books.entry(&event.run).or_default();
        let mut left = units;
        while left > Decimal::ZERO
            && let Some(first) = book.first_mut().filter(|open| open.is_long != is_buy)
        {
            let closing = left.min(first.units);
            let entry_charges = share(first.charges, closing, first.units);
            let all = entry_charges.saturating_add(share(charges, closing, units));
            let moved = price.map(|price| match first.is_long {
                true => price.saturating_sub(first.price),
                false => first.price.saturating_sub(price),
            });
            trades.push(Trade {
                run: event.run.clone(),
                is_long: first.is_long,
                units: closing,
                opened: first.at,
                entry: first.price,
                closed: event.at,
                exit: price,
                charges: all,
                result: moved.map(|moved| moved.saturating_mul(closing).saturating_sub(all)),
                reason: reason.clone(),
            });
            first.units -= closing;
            first.charges -= entry_charges;
            left -= closing;
            if first.units.is_zero() {
                book.remove(0);
            }
        }
        if left > Decimal::ZERO
            && let Some(price) = price
        {
            score.entries += 1;
            book.push(Open {
                is_long: is_buy,
                units: left,
                price,
                charges: share(charges, left, units),
                at: event.at,
            });
        }
    }
    score.open = books.values().map(Vec::len).sum();
    let (mut running, mut high) = (Decimal::ZERO, Decimal::ZERO);
    for trade in &trades {
        let Some(result) = trade.result else {
            score.unknown += 1;
            continue;
        };
        if score.trades == 0 {
            (score.best, score.worst) = (result, result);
        }
        score.trades += 1;
        score.wins += usize::from(result > Decimal::ZERO);
        score.net = score.net.saturating_add(result);
        score.charges = score.charges.saturating_add(trade.charges);
        score.best = score.best.max(result);
        score.worst = score.worst.min(result);
        running = running.saturating_add(result);
        high = high.max(running);
        score.worst_fall = score.worst_fall.max(high.saturating_sub(running));
    }
    (trades, score)
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    fn at(minute: i64) -> IstDateTime {
        IstDateTime::from_offset(
            datetime!(2026-12-18 09:15 +5:30) + time::Duration::minutes(minute),
        )
    }

    fn fill(run: &str, minute: i64, units: i64, price: Option<i64>, charges: i64) -> Event {
        let is_buy = units > 0;
        Event {
            run: run.to_owned(),
            at: at(minute),
            what: What::Filled {
                is_buy,
                units: Decimal::from(units.abs()),
                price: price.map(Decimal::from),
                charges: Decimal::from(charges),
                reason: "close".to_owned(),
            },
        }
    }

    fn results(events: &[Event]) -> Vec<Option<Decimal>> {
        let (trades, _) = score(events);
        trades.into_iter().map(|trade| trade.result).collect()
    }

    #[test]
    fn each_side_counts_its_charges() {
        let long = [
            fill("a", 0, 10, Some(100), 3),
            fill("a", 5, -10, Some(102), 4),
        ];
        assert_eq!(results(&long), [Some(Decimal::from(13))]);
        let short = [
            fill("a", 0, -10, Some(100), 3),
            fill("a", 5, 10, Some(102), 4),
        ];
        let (trades, told) = score(&short);
        assert_eq!(trades[0].result, Some(Decimal::from(-27)));
        assert!(!trades[0].is_long);
        assert_eq!((told.trades, told.wins, told.entries), (1, 0, 1));
        assert_eq!(
            (told.net, told.charges),
            (Decimal::from(-27), Decimal::from(7))
        );
    }

    #[test]
    fn parts_of_an_entry_share_its_charges() {
        let events = [
            fill("a", 0, 10, Some(100), 10),
            fill("a", 1, -4, Some(110), 0),
            fill("a", 2, -6, Some(90), 0),
        ];
        let wanted = [Some(Decimal::from(36)), Some(Decimal::from(-66))];
        assert_eq!(results(&events), wanted);
        let (_, told) = score(&events);
        assert_eq!(told.worst_fall, Decimal::from(66));
        assert_eq!(
            (told.best, told.worst),
            (Decimal::from(36), Decimal::from(-66))
        );
    }

    #[test]
    fn one_order_can_close_and_turn() {
        let events = [
            fill("a", 0, 10, Some(100), 0),
            fill("a", 1, -15, Some(101), 0),
            fill("a", 2, 5, Some(100), 0),
        ];
        let wanted = [Some(Decimal::from(10)), Some(Decimal::from(5))];
        assert_eq!(results(&events), wanted);
    }

    #[test]
    fn what_cannot_be_counted_is_told() {
        let refused = Event {
            run: "b".to_owned(),
            at: at(9),
            what: What::Refused {
                code: "decision_model_denied".to_owned(),
            },
        };
        let events = [
            fill("a", 0, 10, Some(100), 0),
            // A new run knows nothing of the last one's units.
            fill("b", 1, -10, Some(120), 0),
            fill("b", 2, 10, None, 0),
            refused,
        ];
        let (trades, told) = score(&events);
        assert_eq!((trades.len(), trades[0].result), (1, None));
        assert_eq!((told.trades, told.unknown, told.open), (0, 1, 1));
        assert_eq!(told.net, Decimal::ZERO);
        assert_eq!(told.refused["decision_model_denied"], 1);
    }
}
