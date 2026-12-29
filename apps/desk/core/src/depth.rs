//! Test data: a five-level order book for the test market
//! ([`crate::feed::Feed::test_market`]). The shipped desk has no market, so
//! it builds none.
//!
//! Nothing here comes from an exchange. The book is built afresh from the
//! market's seed, the tick and the instrument, around the instrument's
//! test price: the best bid at or a tick below it, the best ask a tick or
//! two above, five price steps a side, each with a quantity in whole lots
//! and a count of orders. The totals cover the whole book, of which these
//! five levels are the top, as a broker's depth reports them.

use flinttrade_core::Decimal;

use crate::feed::{LOT, Rng, TICK};
use crate::instrument::Instrument;

/// Levels shown on each side.
pub const LEVELS: usize = 5;

/// One price level of the book.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Level {
    /// The price, on the 0.05 step.
    pub price: Decimal,
    /// Units waiting at this price, a whole number of lots.
    pub quantity: u64,
    /// Orders making up the quantity.
    pub orders: u32,
}

/// The top of the book and the totals behind it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Depth {
    /// Bids, best (highest) first. Fewer than five when the price is too
    /// near the 0.05 floor for more.
    pub bids: Vec<Level>,
    /// Asks, best (lowest) first.
    pub asks: Vec<Level>,
    /// Units bid in the whole book.
    pub total_bid: u64,
    /// Units offered in the whole book.
    pub total_ask: u64,
}

fn mix(mut x: u64) -> u64 {
    // splitmix64's finaliser: spreads nearby inputs far apart.
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

fn key(instrument: Instrument) -> u64 {
    match instrument {
        Instrument::Future { .. } => 1,
        Instrument::Call { strike, .. } => 2 + (u64::from(strike.paise()) << 2),
        Instrument::Put { strike, .. } => 3 + (u64::from(strike.paise()) << 2),
        Instrument::Share(share) => share
            .key()
            .bytes()
            .fold(4, |hash, byte| mix(hash ^ u64::from(byte))),
    }
}

/// Ticks of 0.05 in `price`, rounded down.
fn ticks(price: f64) -> i64 {
    ((price / TICK) + 1e-9).floor() as i64
}

fn at(ticks: i64) -> Decimal {
    Decimal::new(ticks * 5, 2)
}

/// The test book of `instrument` at `price`, for the market seeded with
/// `seed` at market second `second`. The same inputs give the same book.
#[must_use]
pub fn book(seed: u64, instrument: Instrument, price: f64, second: u64) -> Depth {
    let mut rng = Rng::new(mix(seed ^ mix(key(instrument) ^ mix(second))));
    // Bigger books for the future than for options far from the money.
    let scale: u64 = match instrument {
        Instrument::Future { .. } => 40,
        _ if price < 20.0 => 8,
        _ => 20,
    };
    let last = ticks(price).max(1);
    let best_bid = last - i64::from(rng.next_u64().is_multiple_of(2));
    let best_ask = last + 1 + i64::from(rng.next_u64().is_multiple_of(3));
    let mut side = |first: i64, step: i64| -> Vec<Level> {
        (0..LEVELS as i64)
            .map(|i| first + step * i)
            .filter(|&t| t >= 1)
            .map(|t| {
                let lots = 1 + rng.next_u64() % scale;
                let orders = 1 + rng.next_u64() % lots.min(30);
                Level {
                    price: at(t),
                    quantity: lots * u64::from(LOT),
                    orders: u32::try_from(orders).unwrap_or(1),
                }
            })
            .collect()
    };
    let bids = side(best_bid, -1);
    let asks = side(best_ask, 1);
    let shown = |levels: &[Level]| levels.iter().map(|l| l.quantity).sum::<u64>();
    // The rest of the book, past the top five, in whole lots.
    let mut rest = || (2 + rng.next_u64() % 6) * scale * 3 * u64::from(LOT);
    let total_bid = shown(&bids) + rest();
    let total_ask = shown(&asks) + rest();
    Depth {
        bids,
        asks,
        total_bid,
        total_ask,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invariants(depth: &Depth, price: f64) {
        assert!(!depth.asks.is_empty() && depth.asks.len() <= LEVELS);
        assert!(depth.bids.len() <= LEVELS);
        let step = at(1);
        for pair in depth.bids.windows(2) {
            assert_eq!(pair[0].price - pair[1].price, step);
        }
        for pair in depth.asks.windows(2) {
            assert_eq!(pair[1].price - pair[0].price, step);
        }
        let price = Decimal::try_from(price).expect("price");
        if let Some(bid) = depth.bids.first() {
            assert!(bid.price < depth.asks[0].price);
            assert!(bid.price <= price + step);
        }
        assert!(depth.asks[0].price > price - step);
        for level in depth.bids.iter().chain(&depth.asks) {
            assert!(level.price > Decimal::ZERO);
            assert_eq!(level.price % step, Decimal::ZERO);
            assert!(level.quantity > 0 && level.quantity % u64::from(LOT) == 0);
            let lots = level.quantity / u64::from(LOT);
            assert!(level.orders >= 1 && u64::from(level.orders) <= lots);
        }
        let shown = |l: &[Level]| l.iter().map(|x| x.quantity).sum::<u64>();
        assert!(depth.total_bid > shown(&depth.bids));
        assert!(depth.total_ask > shown(&depth.asks));
        assert_eq!(depth.total_bid % u64::from(LOT), 0);
        assert_eq!(depth.total_ask % u64::from(LOT), 0);
    }

    #[::core::prelude::v1::test]
    fn the_same_inputs_give_the_same_book() {
        let a = book(42, Instrument::NIFTY_FUT, 24_010.35, 100);
        assert_eq!(a, book(42, Instrument::NIFTY_FUT, 24_010.35, 100));
        assert_ne!(a, book(42, Instrument::NIFTY_FUT, 24_010.35, 101));
        assert_ne!(a, book(43, Instrument::NIFTY_FUT, 24_010.35, 100));
        let call = Instrument::nifty_call(24_000);
        assert_ne!(
            book(42, call, 120.0, 100),
            book(42, Instrument::nifty_put(24_000), 120.0, 100)
        );
    }

    #[::core::prelude::v1::test]
    fn every_book_is_sane() {
        for second in 0..400 {
            invariants(
                &book(
                    7,
                    Instrument::NIFTY_FUT,
                    24_000.0 + second as f64 * 0.35,
                    second,
                ),
                24_000.0 + second as f64 * 0.35,
            );
            let call = Instrument::nifty_call(24_100);
            invariants(&book(7, call, 85.45, second), 85.45);
        }
        let depth = book(1, Instrument::NIFTY_FUT, 24_000.0, 5);
        assert_eq!((depth.bids.len(), depth.asks.len()), (LEVELS, LEVELS));
    }

    #[::core::prelude::v1::test]
    fn a_price_at_the_floor_keeps_its_bids_positive() {
        let put = Instrument::nifty_put(22_000);
        for second in 0..50 {
            let depth = book(3, put, 0.05, second);
            invariants(&depth, 0.05);
            assert!(depth.bids.len() <= 1);
            assert_eq!(depth.asks.len(), LEVELS);
        }
    }
}
