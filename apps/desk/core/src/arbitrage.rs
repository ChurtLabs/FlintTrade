//! What the Arbitrage widget works out: the pairs held in Practice, a share
//! and its own future sold, and the two orders that open or close one.

use flinttrade_core::codes::{Product, Side};
use flinttrade_core::orders::freeze::underlying_name;
use flinttrade_view::engine::PracticePositions;

use crate::instrument::Instrument;
use crate::live::book::IdBook;
use crate::order_gate::{Account, DeskOrder, Intent, Outcome, Source};
use crate::share::{Listed, Share};
use crate::underlying::Underlying;

/// Shares held for delivery with their own future sold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    /// The share's code.
    pub symbol: String,
    /// The future's.
    pub future: String,
    /// The units both sides have.
    pub units: u64,
}

/// The pairs in `positions`.
#[must_use]
pub fn held(positions: Option<&PracticePositions>) -> Vec<Held> {
    let positions = positions.map_or(&[][..], |held| held.positions.as_slice());
    let of = |exchange: &'static str, product: Product| {
        positions
            .iter()
            .filter(move |p| p.exchange == exchange && p.product == product.code())
    };
    let mut held: Vec<Held> = of("NFO", Product::Nrml)
        .filter(|future| future.net_qty < 0)
        .filter_map(|future| {
            let symbol = underlying_name(&future.symbol)?;
            let shares = of("NSE", Product::Cnc).find(|p| p.symbol == symbol && p.net_qty > 0)?;
            Some(Held {
                units: shares
                    .net_qty
                    .unsigned_abs()
                    .min(future.net_qty.unsigned_abs()),
                future: future.symbol.clone(),
                symbol,
            })
        })
        .collect();
    held.sort_by(|one, other| one.symbol.cmp(&other.symbol));
    held
}

/// The share `symbol` and its nearest future, as the desk names them.
#[must_use]
pub fn sides(symbol: &str) -> Option<[Instrument; 2]> {
    let share = Share::new(Listed::Nse, symbol)?;
    let future = Instrument::future(Underlying::of_share(share)?);
    Some([Instrument::Share(share), future])
}

/// The orders that buy `lots` lots, of `lot` shares each, and sell as many
/// of the future, or with `close` undo them. `None` for no lots, or a code
/// the desk can't name.
#[must_use]
pub fn orders(symbol: &str, lots: u32, lot: u32, close: bool) -> Option<[DeskOrder; 2]> {
    let [share, future] = sides(symbol)?;
    let units = lots.checked_mul(lot).filter(|units| *units > 0)?;
    let order = |instrument, side: Side, lots, product| {
        let trade = Intent::Trade {
            instrument,
            side,
            lots,
        };
        let order = DeskOrder::new(trade, Source::Pair);
        if close {
            order.closing(product)
        } else {
            order.for_product(product).at_market(true)
        }
    };
    let (first, second) = if close {
        (Side::Sell, Side::Buy)
    } else {
        (Side::Buy, Side::Sell)
    };
    Some([
        order(share, first, units, Product::Cnc),
        order(future, second, lots, Product::Nrml),
    ])
}

/// Whether both can be ordered now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trade {
    /// Yes.
    Ready,
    /// The engine has not named the contracts or sent both prices yet.
    Preparing,
    /// The desk's nearest future is another one.
    OtherMonth,
}

/// Whether the future the engine lists as nearest for `symbol` in `book` is
/// the one `is_it` knows, by its id and its symbol.
#[must_use]
pub fn trade(book: Option<&IdBook>, symbol: &str, is_it: impl Fn(&str, &str) -> bool) -> Trade {
    let contracts = sides(symbol)
        .zip(book)
        .and_then(|([share, future], book)| Some((book.contract(share)?, book.contract(future)?)));
    match contracts {
        None => Trade::Preparing,
        Some((_, future)) if is_it(&future.instrument.to_string(), &future.symbol) => Trade::Ready,
        Some(_) => Trade::OtherMonth,
    }
}

/// Whether a pair is on its way to the engine.
#[must_use]
pub fn sending(account: &Account) -> bool {
    let mut newest = account.journal().iter().rev().take(20);
    newest.any(|entry| entry.source == Source::Pair && entry.outcome == Outcome::Sent)
}

#[cfg(test)]
mod tests {
    use flinttrade_view::engine::PracticePosition;

    use super::*;

    fn positions(rows: &[(&str, &str, &str, i64)]) -> PracticePositions {
        let row = |(symbol, exchange, product, net_qty): &(&str, &str, &str, i64)| {
            serde_json::from_value::<PracticePosition>(serde_json::json!({
                "symbol": symbol, "exchange": exchange, "product": product,
                "net_qty": net_qty, "avg_price": "1", "realised_pnl": "0",
                "unrealised_pnl": "0", "updated_at": "",
            }))
            .expect("position")
        };
        PracticePositions {
            positions: rows.iter().map(row).collect(),
        }
    }

    #[test]
    fn a_pair_is_a_share_for_delivery_with_its_own_future_sold() {
        let held_now = positions(&[
            ("RELIANCE", "NSE", "CNC", 1_100),
            ("RELIANCE27JAN27FUT", "NFO", "NRML", -500),
            // Bought, for the day, without its share, and without its future.
            ("TCS", "NSE", "CNC", 175),
            ("TCS27JAN27FUT", "NFO", "NRML", 175),
            ("INFY", "NSE", "MIS", 400),
            ("INFY27JAN27FUT", "NFO", "NRML", -400),
            ("SBIN27JAN27FUT", "NFO", "NRML", -750),
            ("ITC", "NSE", "CNC", 1_600),
        ]);
        assert_eq!(
            held(Some(&held_now)),
            [Held {
                symbol: "RELIANCE".to_owned(),
                future: "RELIANCE27JAN27FUT".to_owned(),
                units: 500,
            }]
        );
        assert_eq!(held(None), []);
    }

    #[test]
    fn the_two_orders_are_as_many_shares_as_the_lots_hold() {
        let [share, future] = orders("RELIANCE", 2, 500, false).expect("orders");
        let read = |order: &DeskOrder| {
            let Intent::Trade { side, lots, .. } = order.intent;
            (side, lots, order.product, order.closes, order.source)
        };
        assert_eq!(
            read(&share),
            (Side::Buy, 1_000, Product::Cnc, false, Source::Pair)
        );
        assert_eq!(
            read(&future),
            (Side::Sell, 2, Product::Nrml, false, Source::Pair)
        );
        let [share, future] = orders("RELIANCE", 1, 500, true).expect("orders");
        assert_eq!(
            read(&share),
            (Side::Sell, 500, Product::Cnc, true, Source::Pair)
        );
        assert_eq!(
            read(&future),
            (Side::Buy, 1, Product::Nrml, true, Source::Pair)
        );
        assert!(orders("RELIANCE", 0, 500, true).is_none());
        assert!(orders("RELIANCE", u32::MAX, 500, false).is_none());
    }

    #[test]
    fn nothing_is_ready_before_the_engine_names_the_contracts() {
        assert_eq!(trade(None, "RELIANCE", |_, _| true), Trade::Preparing);
        let empty = IdBook::default();
        assert_eq!(
            trade(Some(&empty), "RELIANCE", |_, _| true),
            Trade::Preparing
        );
    }
}
