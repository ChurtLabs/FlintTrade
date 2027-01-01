//! What the depth widget shows: the book of the linked instrument and its day's figures, in words with `flinttrade-view`.
//! Nothing here draws.
//!
//! On the live prices ([`build_live`]) the book is the levels the stream
//! carries at the `depth` detail, prices exact as sent: five from most
//! brokers, twenty from Dhan for NSE. They carry no count of orders and the
//! stream no whole-book totals, so those read as not available and the bar
//! splits the levels shown. The day's open, high and low come from
//! the live one-minute candles, the previous close and the change from the
//! stream's quote. A level with no price on one side (the book is thinner
//! there) is no rung of that side. In the tests the book is the test market's
//! ([`crate::depth`]).

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_view::{en_in, words::desk};

use crate::live_check;

use crate::candles::{Series, decimal};
use crate::depth::{self, Depth, LEVELS};
use crate::feed::Feed;
use crate::instrument::Instrument;
use crate::live::prices::LivePrices;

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
    /// Where the last price stands between the day's low (0) and its high
    /// (1), once there are both.
    pub in_day: Option<f32>,
}

impl DepthView {
    /// The book has at least one price on either side.
    #[must_use]
    pub fn has_book(&self) -> bool {
        self.rows
            .iter()
            .any(|r| !r.bid.is_empty() || !r.ask.is_empty())
    }

    /// The book counts the orders at each price.
    #[must_use]
    pub fn counts_orders(&self) -> bool {
        self.rows.iter().any(|r| {
            [&r.bid_orders, &r.ask_orders]
                .into_iter()
                .any(|o| !o.is_empty() && o != desk::NO_VALUE)
        })
    }
}

/// Where `last` stands between `low` (0) and `high` (1).
fn in_day(last: Option<f64>, low: Option<f64>, high: Option<f64>) -> Option<f32> {
    let (last, low, high) = (last?, low?, high?);
    #[allow(clippy::cast_possible_truncation)]
    (high > low).then(|| ((last - low) / (high - low)).clamp(0.0, 1.0) as f32)
}

fn price(value: Decimal) -> String {
    en_in::price(value)
}

/// Works out the widget's figures for `instrument` from `feed`, with
/// `series` the instrument's candles (from [`Feed::series_for`]).
#[must_use]
pub fn build(feed: &Feed, instrument: Instrument, series: &Series) -> DepthView {
    let last = feed.price(instrument);
    let book = depth::book(feed.book_seed(), instrument, last, feed.seconds);
    from_book(&book, feed, instrument, series, last)
}

/// One price level of a ladder: the count of orders when the book has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rung {
    price: Decimal,
    quantity: u64,
    orders: Option<u32>,
}

/// The ladder's rows, best first, from `bids` and `asks` (each best first).
fn ladder(bids: &[Rung], asks: &[Rung]) -> Vec<Row> {
    let largest = bids
        .iter()
        .chain(asks)
        .map(|l| l.quantity)
        .max()
        .unwrap_or(0)
        .max(1);
    #[allow(clippy::cast_precision_loss)]
    let fill = |quantity: u64| (quantity as f64 / largest as f64) as f32;
    let orders = |rung: &Rung| {
        rung.orders.map_or_else(
            || desk::NO_VALUE.to_owned(),
            |n| en_in::quantity(i64::from(n)),
        )
    };
    let quantity = |rung: &Rung| en_in::quantity(i64::try_from(rung.quantity).unwrap_or(i64::MAX));
    // Five rows at the least, so the panel keeps its height with a thin book.
    (0..LEVELS.max(bids.len()).max(asks.len()))
        .map(|i| {
            let mut row = Row::default();
            if let Some(b) = bids.get(i) {
                row.bid_fill = fill(b.quantity);
                row.bid_orders = orders(b);
                row.bid_quantity = quantity(b);
                row.bid = price(b.price);
            }
            if let Some(a) = asks.get(i) {
                row.ask_fill = fill(a.quantity);
                row.ask = price(a.price);
                row.ask_quantity = quantity(a);
                row.ask_orders = orders(a);
            }
            row
        })
        .collect()
}

/// The bid side's share of `bid` and `ask` together, 0 to 1, and both
/// shares in words; half each when there is nothing.
fn shares(bid: u64, ask: u64) -> (f32, (String, String)) {
    #[allow(clippy::cast_precision_loss)]
    let bid_share = {
        let all = bid.saturating_add(ask);
        if all == 0 {
            0.5
        } else {
            (bid as f64 / all as f64) as f32
        }
    };
    let share = |s: f32| en_in::percent(decimal(f64::from(s) * 100.0), 2);
    (bid_share, (share(bid_share), share(1.0 - bid_share)))
}

fn from_book(
    book: &Depth,
    feed: &Feed,
    instrument: Instrument,
    series: &Series,
    last: f64,
) -> DepthView {
    let rung = |l: &depth::Level| Rung {
        price: l.price,
        quantity: l.quantity,
        orders: Some(l.orders),
    };
    let bids: Vec<Rung> = book.bids.iter().map(rung).collect();
    let asks: Vec<Rung> = book.asks.iter().map(rung).collect();
    let rows = ladder(&bids, &asks);
    let (bid_share, shares) = shares(book.total_bid, book.total_ask);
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
        shares,
        spread,
        open: figure(open),
        high: figure(high),
        low: figure(low),
        prev_close: figure(prev),
        in_day: in_day(Some(last), low, high),
    }
}

/// The widget's figures for `instrument` from the live prices at `now`:
/// the levels the stream last sent, the last price and the change on
/// the day from its quote, and the day's open, high and low from its
/// candles. `None` while the stream has sent neither a price nor a book for
/// it.
#[must_use]
pub fn build_live(
    live: &LivePrices,
    instrument: Instrument,
    now: IstDateTime,
) -> Option<DepthView> {
    let quote = live.quote(instrument);
    let detail = live.detail(instrument).filter(|d| !d.depth.is_empty());
    if quote.is_none() && detail.is_none() {
        return None;
    }
    let side = |price: Option<Decimal>, quantity: u64| {
        price.map(|price| Rung {
            price,
            quantity,
            orders: None,
        })
    };
    let levels = detail.map(|d| d.depth.as_slice()).unwrap_or_default();
    // A level with no price on one side is no rung of that side.
    let bids: Vec<Rung> = levels
        .iter()
        .filter_map(|l| side(l.bid_price, l.bid_quantity))
        .collect();
    let asks: Vec<Rung> = levels
        .iter()
        .filter_map(|l| side(l.ask_price, l.ask_quantity))
        .collect();
    let rows = ladder(&bids, &asks);
    let shown = |rungs: &[Rung]| rungs.iter().map(|r| r.quantity).sum::<u64>();
    let (bid_share, shares) = shares(shown(&bids), shown(&asks));
    let spread = match (bids.first(), asks.first()) {
        (Some(b), Some(a)) => price(a.price - b.price),
        _ => desk::NOT_AVAILABLE.to_owned(),
    };
    let today: Vec<_> = live
        .series(instrument)
        .map(|series| {
            series
                .candles
                .iter()
                .filter(|c| c.time.date() == now.date())
                .copied()
                .collect()
        })
        .unwrap_or_default();
    let high = today.iter().map(|c| c.high).reduce(f64::max);
    let low = today.iter().map(|c| c.low).reduce(f64::min);
    let figure =
        |v: Option<f64>| v.map_or_else(|| desk::NOT_AVAILABLE.to_owned(), |v| price(decimal(v)));
    let exact = |v: Option<Decimal>| v.map_or_else(|| desk::NOT_AVAILABLE.to_owned(), price);
    let (ltp, change, up) = match quote {
        Some(q) => {
            let change = match (q.change(), q.change_pct()) {
                (Some(moved), Some(pct)) => format!(
                    "{} ({})",
                    en_in::signed(moved, 2),
                    crate::quotes::pct_text(pct, 2)
                ),
                _ => desk::NOT_AVAILABLE.to_owned(),
            };
            (live_check::price_words(q.last), change, q.up())
        }
        None => (
            desk::NOT_AVAILABLE.to_owned(),
            desk::NOT_AVAILABLE.to_owned(),
            None,
        ),
    };
    Some(DepthView {
        name: instrument.symbol(),
        ltp,
        change,
        up,
        rows,
        total_bid: desk::NOT_AVAILABLE.to_owned(),
        total_ask: desk::NOT_AVAILABLE.to_owned(),
        bid_share,
        shares,
        spread,
        open: figure(today.first().map(|c| c.open)),
        high: figure(high),
        low: figure(low),
        prev_close: exact(quote.and_then(|q| q.prev_close)),
        in_day: in_day(quote.map(|q| crate::chart_view::float(q.last)), low, high),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::{LOT, OptionCandles};
    use time::{Date, Month};

    fn feed() -> Feed {
        let mut feed = Feed::test_market(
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
        let view = build(&feed, Instrument::NIFTY_FUT, &series);
        assert_eq!(view.name, "NIFTY FUT");
        assert!(view.ltp.starts_with('₹'));
        assert_eq!(view.rows.len(), LEVELS);
        let book = depth::book(
            feed.book_seed(),
            Instrument::NIFTY_FUT,
            feed.ltp,
            feed.seconds,
        );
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
        let call = Instrument::nifty_call(feed.atm_strike as u32);
        let series = feed.series_for(call, &mut OptionCandles::default());
        let view = build(&feed, call, &series);
        assert!(view.name.ends_with(" CE"));
        let future = build(&feed, Instrument::NIFTY_FUT, &feed.series());
        assert_ne!(view.rows, future.rows);
        // Quantities are in units, whole lots.
        let book = depth::book(feed.book_seed(), call, feed.price(call), feed.seconds);
        assert_eq!(book.bids[0].quantity % u64::from(LOT), 0);
    }

    mod live {
        use super::super::*;
        use crate::live::book::{IdBook, testing::engine_answer};
        use crate::live::source::Stage;
        use flinttrade_view::engine::{PriceLevel, PriceQuote};
        use time::{Date, Month, Time};

        fn d(text: &str) -> Decimal {
            text.parse().expect("decimal")
        }

        fn at(h: u8, m: u8, s: u8) -> IstDateTime {
            IstDateTime::new(
                Date::from_calendar_date(2026, Month::December, 18).expect("day"),
                Time::from_hms(h, m, s).expect("time"),
            )
        }

        fn level(bid: Option<&str>, bq: u64, ask: Option<&str>, aq: u64) -> PriceLevel {
            PriceLevel {
                bid_price: bid.map(d),
                bid_quantity: bq,
                ask_price: ask.map(d),
                ask_quantity: aq,
            }
        }

        /// The call at 26,000 in full: five levels as the engine streams
        /// them, the fourth with no ask and the fifth with no bid.
        fn full(last: &str, when: IstDateTime) -> PriceQuote {
            PriceQuote {
                instrument: "NFO:50112".to_owned(),
                detail: Some("depth".to_owned()),
                snapshot: false,
                last_price: Some(d(last)),
                last_quantity: Some(65),
                last_traded_at: Some(when),
                previous_close: Some(d("230.00")),
                volume: Some(1_234_500),
                open_interest: Some(3_456_750),
                greeks: None,
                depth: vec![
                    level(Some("245.30"), 1500, Some("245.40"), 900),
                    level(Some("245.25"), 750, Some("245.45"), 1200),
                    level(Some("245.20"), 300, Some("245.50"), 75),
                    level(Some("245.15"), 65, None, 0),
                    level(None, 0, Some("245.60"), 150),
                ],
            }
        }

        const CALL: Instrument = Instrument::nifty_call(26_000);

        #[::core::prelude::v1::test]
        fn the_live_ladder_is_the_five_levels_sent() {
            let mut live = LivePrices::default();
            assert_eq!(build_live(&live, CALL, at(10, 0, 0)), None);
            live.set_book(IdBook::from_engine(&engine_answer()));
            assert_eq!(build_live(&live, CALL, at(10, 0, 0)), None);
            live.apply(&full("245.35", at(10, 0, 5)), at(10, 0, 5));
            live.apply(&full("246.00", at(10, 1, 5)), at(10, 1, 5));
            let view = build_live(&live, CALL, at(10, 1, 6)).expect("view");
            assert_eq!(view.name, "NIFTY 26,000 CE");
            assert_eq!(view.ltp, "₹246.00");
            assert_eq!(view.change, "+16.00 (+6.96%)");
            assert_eq!(view.up, Some(true));
            assert_eq!(view.rows.len(), LEVELS);
            // Exact prices, as sent, best first.
            assert_eq!(view.rows[0].bid, "245.30");
            assert_eq!(view.rows[0].ask, "245.40");
            assert_eq!(view.rows[0].bid_quantity, "1,500");
            assert_eq!(view.rows[3].bid, "245.15");
            // The ask side skips the level with no ask.
            assert_eq!(view.rows[3].ask, "245.60");
            assert!(view.rows[4].bid.is_empty() && view.rows[4].ask.is_empty());
            // No order counts from the broker; no whole-book totals.
            assert_eq!(view.rows[0].bid_orders, desk::NO_VALUE);
            assert_eq!(view.total_bid, desk::NOT_AVAILABLE);
            assert_eq!(view.total_ask, desk::NOT_AVAILABLE);
            assert_eq!(view.spread, "0.10");
            // The bar splits the five levels shown: 2,615 bid, 2,325 asked.
            assert!((view.bid_share - 2615.0 / 4940.0).abs() < 1e-6);
            assert!(view.rows[0].bid_fill > 0.0 && view.rows[1].ask_fill <= 1.0);
            // The day: the first minute closed, the second building.
            assert_eq!(view.open, "245.35");
            assert_eq!(view.high, "246.00");
            assert_eq!(view.prev_close, "230.00");
        }

        #[::core::prelude::v1::test]
        fn every_level_sent_is_a_row() {
            let mut live = LivePrices::default();
            live.set_book(IdBook::from_engine(&engine_answer()));
            let mut deep = full("245.35", at(10, 0, 5));
            deep.depth = (0..20_u64)
                .map(|i| PriceLevel {
                    bid_price: Some(d("245.30") - Decimal::new(5, 2) * Decimal::from(i)),
                    bid_quantity: 65 * (i + 1),
                    ask_price: (i < 18)
                        .then(|| d("245.40") + Decimal::new(5, 2) * Decimal::from(i)),
                    ask_quantity: 65,
                })
                .collect();
            live.apply(&deep, at(10, 0, 5));
            let view = build_live(&live, CALL, at(10, 0, 6)).expect("view");
            assert_eq!(view.rows.len(), 20);
            assert_eq!(view.rows[19].bid, "244.35");
            assert_eq!(view.rows[17].ask, "246.25");
            assert!(view.rows[18].ask.is_empty());
        }

        #[::core::prelude::v1::test]
        fn a_price_without_a_book_and_a_closed_market() {
            let mut live = LivePrices::default();
            live.set_book(IdBook::from_engine(&engine_answer()));
            // At the last detail: a price, no levels.
            let mut last = full("245.35", at(10, 0, 5));
            last.detail = Some("last".to_owned());
            last.depth = Vec::new();
            last.volume = None;
            last.open_interest = None;
            live.apply(&last, at(10, 0, 5));
            let view = build_live(&live, CALL, at(10, 0, 6)).expect("view");
            assert!(
                view.rows
                    .iter()
                    .all(|r| r.bid.is_empty() && r.ask.is_empty())
            );
            assert_eq!(view.spread, desk::NOT_AVAILABLE);
            assert!((view.bid_share - 0.5).abs() < 1e-6);
            // Then the book, then the market closes: the last values stay.
            live.apply(&full("245.35", at(10, 0, 7)), at(10, 0, 7));
            live.set_stage(Stage::Closed);
            let view = build_live(&live, CALL, at(16, 0, 0)).expect("view");
            assert_eq!(view.rows[0].bid, "245.30");
            assert_eq!(view.ltp, "₹245.35");
            // Another instrument with nothing sent: no view.
            assert_eq!(
                build_live(&live, Instrument::nifty_put(25_950), at(16, 0, 0)),
                None
            );
        }
    }

    #[::core::prelude::v1::test]
    fn a_thin_side_leaves_its_cells_empty() {
        let feed = feed();
        let put = Instrument::nifty_put(1_000);
        let book = depth::book(1, put, 0.05, 3);
        let view = from_book(&book, &feed, put, &Series::default(), 0.05);
        assert!(view.rows[1].bid.is_empty() && view.rows[1].bid_quantity.is_empty());
        assert!(view.rows[1].bid_fill == 0.0);
        assert!(!view.rows[1].ask.is_empty());
        assert_eq!(view.open, desk::NOT_AVAILABLE);
        assert_eq!(view.change, desk::NOT_AVAILABLE);
    }
}
