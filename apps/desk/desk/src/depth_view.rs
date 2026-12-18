//! What the depth widget shows: the made-up five-level book of the linked
//! instrument ([`crate::depth`]) and its day's figures, in words with
//! `flinttrade-view`. Nothing here draws.

use flinttrade_core::Decimal;
use flinttrade_ui::chart::{Series, decimal};
use flinttrade_view::{en_in, words::desk};

use crate::depth::{self, Depth, LEVELS};
use crate::feed::Feed;
use crate::instrument::Instrument;

/// One row of the ladder: a bid level beside an ask level. A side with
/// fewer levels leaves its cells empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    /// Orders at the bid.
    pub bid_orders: String,
    /// Quantity at the bid.
    pub bid_quantity: String,
    /// The bid price.
    pub bid: String,
    /// The ask price.
    pub ask: String,
    /// Quantity at the ask.
    pub ask_quantity: String,
    /// Orders at the ask.
    pub ask_orders: String,
    /// The bid's quantity against the largest level shown, 0 to 1, for its
    /// bar.
    pub bid_fill: f32,
    /// The ask's, likewise.
    pub ask_fill: f32,
}

/// The widget's figures, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct DepthView {
    /// The instrument's symbol.
    pub name: String,
    /// The last price.
    pub ltp: String,
    /// The change from the previous close, and in percent.
    pub change: String,
    /// Whether that change is up (`Some(true)`), down or nothing.
    pub up: Option<bool>,
    /// Five rows, best prices first.
    pub rows: Vec<Row>,
    /// Units bid in the whole book.
    pub total_bid: String,
    /// Units offered in the whole book.
    pub total_ask: String,
    /// The bid side's share of both totals, 0 to 1, for the bar.
    pub bid_share: f32,
    /// That share in words, and the ask side's.
    pub shares: (String, String),
    /// Best ask less best bid.
    pub spread: String,
    /// The session's open, high and low and the close before it.
    pub open: String,
    /// The session's high.
    pub high: String,
    /// The session's low.
    pub low: String,
    /// The previous session's close.
    pub prev_close: String,
}

fn price(value: Decimal) -> String {
    en_in::number(value, 2)
}

/// Works out the widget's figures for `instrument` from `feed`, with
/// `series` the instrument's candles (from [`Feed::series_for`]).
#[must_use]
pub fn build(feed: &Feed, instrument: Instrument, series: &Series) -> DepthView {
    let last = feed.price(instrument);
    let book = depth::book(feed.book_seed(), instrument, last, feed.seconds);
    from_book(&book, feed, instrument, series, last)
}

fn from_book(
    book: &Depth,
    feed: &Feed,
    instrument: Instrument,
    series: &Series,
    last: f64,
) -> DepthView {
    let largest = book
        .bids
        .iter()
        .chain(&book.asks)
        .map(|l| l.quantity)
        .max()
        .unwrap_or(0)
        .max(1);
    #[allow(clippy::cast_precision_loss)]
    let fill = |quantity: u64| (quantity as f64 / largest as f64) as f32;
    let rows = (0..LEVELS)
        .map(|i| {
            let mut row = Row::default();
            if let Some(b) = book.bids.get(i) {
                row.bid_fill = fill(b.quantity);
                row.bid_orders = en_in::quantity(i64::from(b.orders));
                row.bid_quantity = en_in::quantity(i64::try_from(b.quantity).unwrap_or(i64::MAX));
                row.bid = price(b.price);
            }
            if let Some(a) = book.asks.get(i) {
                row.ask_fill = fill(a.quantity);
                row.ask = price(a.price);
                row.ask_quantity = en_in::quantity(i64::try_from(a.quantity).unwrap_or(i64::MAX));
                row.ask_orders = en_in::quantity(i64::from(a.orders));
            }
            row
        })
        .collect();
    #[allow(clippy::cast_precision_loss)]
    let bid_share = {
        let all = book.total_bid + book.total_ask;
        if all == 0 {
            0.5
        } else {
            (book.total_bid as f64 / all as f64) as f32
        }
    };
    let share = |s: f32| en_in::percent(decimal(f64::from(s) * 100.0), 2);
    let spread = match (book.bids.first(), book.asks.first()) {
        (Some(b), Some(a)) => price(a.price - b.price),
        _ => desk::NOT_AVAILABLE.to_owned(),
    };
    let session: Vec<_> = series
        .candles
        .iter()
        .filter(|c| c.time.date() == feed.session_date)
        .collect();
    let before = series
        .candles
        .iter()
        .rev()
        .find(|c| c.time.date() < feed.session_date);
    let figure =
        |v: Option<f64>| v.map_or_else(|| desk::NOT_AVAILABLE.to_owned(), |v| price(decimal(v)));
    let open = session.first().map(|c| c.open);
    let high = session.iter().map(|c| c.high).reduce(f64::max);
    let low = session.iter().map(|c| c.low).reduce(f64::min);
    let prev = before.map(|c| c.close);
    let (change, up) = match prev {
        Some(p) if p > 0.0 => {
            let moved = decimal(last) - decimal(p);
            let pct = en_in::percent(decimal((last - p) / p * 100.0), 2);
            let up = (!moved.is_zero()).then(|| moved.is_sign_positive());
            (format!("{} ({pct})", en_in::signed(moved, 2)), up)
        }
        _ => (desk::NOT_AVAILABLE.to_owned(), None),
    };
    DepthView {
        name: instrument.symbol(),
        ltp: en_in::rupees(decimal(last), 2),
        change,
        up,
        rows,
        total_bid: en_in::quantity(i64::try_from(book.total_bid).unwrap_or(i64::MAX)),
        total_ask: en_in::quantity(i64::try_from(book.total_ask).unwrap_or(i64::MAX)),
        bid_share,
        shares: (share(bid_share), share(1.0 - bid_share)),
        spread,
        open: figure(open),
        high: figure(high),
        low: figure(low),
        prev_close: figure(prev),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::{LOT, OptionCandles};
    use time::{Date, Month};

    fn feed() -> Feed {
        let mut feed = Feed::new(
            6,
            Date::from_calendar_date(2026, Month::December, 14).expect("date"),
        );
        for _ in 0..600 {
            feed.step();
        }
        feed.reprice();
        feed
    }

    #[::core::prelude::v1::test]
    fn the_book_and_the_day_in_words() {
        let feed = feed();
        let series = feed.series();
        let view = build(&feed, Instrument::Future, &series);
        assert_eq!(view.name, "NIFTY FUT (made-up)");
        assert!(view.ltp.starts_with('₹'));
        assert_eq!(view.rows.len(), LEVELS);
        let book = depth::book(feed.book_seed(), Instrument::Future, feed.ltp, feed.seconds);
        assert_eq!(view.rows[0].bid, price(book.bids[0].price));
        assert_eq!(view.rows[4].ask, price(book.asks[4].price));
        assert_eq!(
            view.rows[0].bid_quantity,
            en_in::quantity(i64::try_from(book.bids[0].quantity).expect("fits"))
        );
        assert_eq!(view.spread, price(book.asks[0].price - book.bids[0].price));
        assert!(view.bid_share > 0.0 && view.bid_share < 1.0);
        // The largest level fills its bar; the rest are shorter.
        let fills: Vec<f32> = view
            .rows
            .iter()
            .flat_map(|r| [r.bid_fill, r.ask_fill])
            .collect();
        assert!(fills.iter().all(|f| *f > 0.0 && *f <= 1.0));
        assert!(fills.contains(&1.0));
        assert!(view.shares.0.ends_with('%') && view.shares.1.ends_with('%'));
        // The day: ten minutes into the new session, against the day before.
        let session: Vec<_> = feed
            .candles
            .iter()
            .filter(|c| c.time.date() == feed.session_date)
            .collect();
        assert_eq!(session.len(), 10);
        assert_eq!(view.open, price(decimal(session[0].open)));
        let before = feed
            .candles
            .iter()
            .rev()
            .find(|c| c.time.date() < feed.session_date)
            .expect("yesterday");
        assert_eq!(view.prev_close, price(decimal(before.close)));
        assert!(view.change.contains('%'));
    }

    #[::core::prelude::v1::test]
    fn an_option_gets_its_own_book() {
        let feed = feed();
        let call = Instrument::Call {
            strike: feed.atm_strike as u32,
        };
        let series = feed.series_for(call, &mut OptionCandles::default());
        let view = build(&feed, call, &series);
        assert!(view.name.ends_with("CE (made-up)"));
        let future = build(&feed, Instrument::Future, &feed.series());
        assert_ne!(view.rows, future.rows);
        // Quantities are in units, whole lots.
        let book = depth::book(feed.book_seed(), call, feed.price(call), feed.seconds);
        assert_eq!(book.bids[0].quantity % u64::from(LOT), 0);
    }

    #[::core::prelude::v1::test]
    fn a_thin_side_leaves_its_cells_empty() {
        let feed = feed();
        let put = Instrument::Put { strike: 1_000 };
        let book = depth::book(1, put, 0.05, 3);
        let view = from_book(&book, &feed, put, &Series::default(), 0.05);
        assert!(view.rows[1].bid.is_empty() && view.rows[1].bid_quantity.is_empty());
        assert!(view.rows[1].bid_fill == 0.0);
        assert!(!view.rows[1].ask.is_empty());
        assert_eq!(view.open, desk::NOT_AVAILABLE);
        assert_eq!(view.change, desk::NOT_AVAILABLE);
    }
}
