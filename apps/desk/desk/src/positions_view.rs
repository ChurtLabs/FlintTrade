//! What the positions widget shows: every Demo position from the account
//! the order gate fills, open and closed, marked at the made-up prices, with
//! the day's and the total P&L and the day P&L through the session. Nothing
//! here draws or places an order: Exit and Exit all are intents for
//! [`crate::order_gate::demo_order_gate`].
//!
//! The total P&L is everything since the position was opened, booked and
//! open. The day P&L is the part made in the session the market trades now:
//! the total less what the position stood at, marked at the previous close,
//! when the session opened. Every fill is in the account's journal with the
//! market second it met, so the position at any second is the journal
//! replayed up to it.

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_ui::chart::decimal;
use flinttrade_view::{en_in, words::desk};

use crate::demo::Book;
use crate::feed::{CANDLE_SECONDS, Feed, LOT, SESSION_SECONDS};
use crate::instrument::Instrument;
use crate::order_gate::{DemoOrder, Entry, Intent, Outcome, Source};
use crate::quotes;

/// One position.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// What it holds.
    pub instrument: Instrument,
    /// Its symbol.
    pub symbol: String,
    /// Long, Short or Flat.
    pub side: &'static str,
    /// Lots held, signed in words: `2`, `-1`, `0`.
    pub lots: String,
    /// Units held, signed in words.
    pub quantity: String,
    /// The average price of what is open, or a dash.
    pub avg: String,
    /// The last price.
    pub ltp: String,
    /// The day's P&L.
    pub day: Decimal,
    /// The P&L since it was opened.
    pub total: Decimal,
    /// The day's P&L in words, signed.
    pub day_text: String,
    /// The total P&L in words, signed.
    pub total_text: String,
    /// Whether anything is still open, and so Exit can close it.
    pub open: bool,
}

/// The widget's figures, ready to draw.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PositionsView {
    /// The open positions, in the desk's order.
    pub open: Vec<Row>,
    /// The positions closed since the desk opened.
    pub closed: Vec<Row>,
    /// The day's P&L over every position.
    pub day: Decimal,
    /// The total P&L over every position.
    pub total: Decimal,
    /// P&L on what is open.
    pub unrealised: Decimal,
    /// P&L booked by closing.
    pub realised: Decimal,
}

impl PositionsView {
    /// Whether any position was ever opened.
    #[must_use]
    pub fn any(&self) -> bool {
        !(self.open.is_empty() && self.closed.is_empty())
    }

    /// Whether Exit all has anything to close.
    #[must_use]
    pub fn can_exit_all(&self) -> bool {
        !self.open.is_empty()
    }
}

/// The order Exit on `instrument`'s row places: through the gate, in the
/// desk's mode.
#[must_use]
pub const fn exit(instrument: Instrument) -> DemoOrder {
    DemoOrder::new(Intent::Close { instrument }, Source::Button)
}

/// The order Exit all places: through the gate, in the desk's mode.
#[must_use]
pub const fn exit_all() -> DemoOrder {
    DemoOrder::new(Intent::CloseAll, Source::Button)
}

/// The desk's order for positions: the future, then options by strike with
/// the call before the put, then the made-up stocks in their list's order.
#[must_use]
pub fn order_key(instrument: Instrument) -> (u8, u32, u8) {
    match instrument {
        Instrument::Future => (0, 0, 0),
        Instrument::Call { strike } => (1, strike, 0),
        Instrument::Put { strike } => (1, strike, 1),
        Instrument::Stock { index } => (2, u32::from(index), 0),
    }
}

/// The first market second of the session `feed` trades now.
#[must_use]
pub fn session_open_second(feed: &Feed) -> u64 {
    feed.seconds.saturating_sub(1) / SESSION_SECONDS * SESSION_SECONDS
}

/// Every instrument's book replayed from the journal's fills that met a
/// market second before `before`.
#[must_use]
pub fn books_before(journal: &[Entry], before: u64) -> BTreeMap<Instrument, Book> {
    let mut books: BTreeMap<Instrument, Book> = BTreeMap::new();
    for e in journal.iter().filter(|e| e.stamp.market_second < before) {
        replay(&mut books, e);
    }
    books
}

/// Applies one journal line to `books`, if it was a fill.
fn replay(books: &mut BTreeMap<Instrument, Book>, e: &Entry) {
    if let (Outcome::Filled, Some(i), Some(side), Some(lots), Some(price)) =
        (e.outcome, e.instrument, e.side, e.lots, e.price)
    {
        let units = i64::from(lots) * i64::from(LOT);
        books.entry(i).or_default().fill(side, units, price);
    }
}

/// The P&L each position stood at when the session opened, marked at the
/// previous close: what the day P&L is counted from. Zero for a position
/// opened in this session.
fn at_open(feed: &Feed, journal: &[Entry]) -> BTreeMap<Instrument, Decimal> {
    books_before(journal, session_open_second(feed))
        .into_iter()
        .map(|(i, book)| {
            let mark = quotes::prev_close(feed, i).unwrap_or(book.avg);
            (i, book.pnl(mark))
        })
        .collect()
}

fn signed_lots(net: i64) -> String {
    let lots = net / i64::from(LOT);
    en_in::quantity(lots)
}

/// Works out the widget's figures from the account's `books` and
/// `journal` at the made-up prices in `feed`.
#[must_use]
pub fn build<'a>(
    feed: &Feed,
    books: impl IntoIterator<Item = (Instrument, &'a Book)>,
    journal: &[Entry],
) -> PositionsView {
    let opened = at_open(feed, journal);
    let mut view = PositionsView {
        open: Vec::new(),
        closed: Vec::new(),
        day: Decimal::ZERO,
        total: Decimal::ZERO,
        unrealised: Decimal::ZERO,
        realised: Decimal::ZERO,
    };
    let mut books: Vec<(Instrument, &Book)> = books.into_iter().collect();
    books.sort_by_key(|(i, _)| order_key(*i));
    for (instrument, book) in books {
        let ltp = decimal(feed.price(instrument));
        let total = book.pnl(ltp);
        let day = total - opened.get(&instrument).copied().unwrap_or_default();
        view.total += total;
        view.day += day;
        view.unrealised += book.unrealised(ltp);
        view.realised += book.realised;
        let open = book.net != 0;
        let row = Row {
            instrument,
            symbol: instrument.symbol(),
            side: match book.net.signum() {
                1 => desk::LONG,
                -1 => desk::SHORT,
                _ => desk::FLAT,
            },
            lots: signed_lots(book.net),
            quantity: en_in::quantity(book.net),
            avg: if open {
                en_in::number(book.avg, 2)
            } else {
                desk::NO_VALUE.to_owned()
            },
            ltp: en_in::number(ltp, 2),
            day,
            total,
            day_text: en_in::signed(day, 2),
            total_text: en_in::signed(total, 2),
            open,
        };
        if open {
            view.open.push(row);
        } else {
            view.closed.push(row);
        }
    }
    view
}

/// The day P&L through the session: one value per candle of the session
/// the market trades now, oldest first, each the P&L made since the
/// session opened, at that candle's close. The newest is the day P&L now.
#[must_use]
pub fn session_track(feed: &Feed, journal: &[Entry], day_now: Decimal) -> Vec<f64> {
    let open = session_open_second(feed);
    let opened: Decimal = at_open(feed, journal).values().copied().sum();
    let first = feed
        .candles
        .iter()
        .position(|c| c.time.date() == feed.session_date)
        .unwrap_or(feed.candles.len());
    let mut books = books_before(journal, open);
    let mut fills = journal
        .iter()
        .filter(|e| e.stamp.market_second >= open)
        .peekable();
    let mut track = Vec::with_capacity(feed.candles.len().saturating_sub(first));
    for position in first..feed.candles.len() {
        let index = feed.first_index + position as u64;
        let end = (index + 1) * CANDLE_SECONDS;
        while let Some(e) = fills.next_if(|e| e.stamp.market_second < end) {
            replay(&mut books, e);
        }
        let pnl: Decimal = books
            .iter()
            .map(|(i, b)| {
                let mark = quotes::price_at_candle(feed, *i, position).unwrap_or(b.avg);
                b.pnl(mark)
            })
            .sum();
        track.push(f64::try_from(pnl - opened).unwrap_or(0.0));
    }
    if let Some(last) = track.last_mut() {
        *last = f64::try_from(day_now).unwrap_or(0.0);
    }
    track
}

/// A P&L on the plot's axis: whole rupees with the sign, `+₹1,235`.
#[must_use]
pub fn pnl_axis(value: Decimal) -> String {
    let rounded = value.round_dp(0);
    if rounded.is_zero() {
        en_in::rupees(Decimal::ZERO, 0)
    } else if rounded.is_sign_positive() {
        format!("+{}", en_in::rupees(rounded, 0))
    } else {
        en_in::rupees(rounded, 0)
    }
}

/// A P&L in words with its sign, as the totals show it: `+₹1,234.50`.
#[must_use]
pub fn pnl_text(value: Decimal) -> String {
    let rounded = value.round_dp(2);
    if rounded.is_zero() {
        en_in::rupees(Decimal::ZERO, 2)
    } else if rounded.is_sign_positive() {
        format!("+{}", en_in::rupees(rounded, 2))
    } else {
        en_in::rupees(rounded, 2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::MODE;
    use crate::order_gate::{Account, Refusal, Stamp, demo_order_gate};
    use flinttrade_core::codes::{Mode, Side};
    use flinttrade_core::ist::IstDateTime;
    use std::str::FromStr;
    use time::{Date, Month, Time};

    fn d(text: &str) -> Decimal {
        Decimal::from_str(text).expect("decimal")
    }

    fn monday() -> Date {
        Date::from_calendar_date(2026, Month::December, 14).expect("date")
    }

    fn stamp(second: u64) -> Stamp {
        let at = Time::from_hms(11, 5, 0).expect("time");
        Stamp {
            placed: IstDateTime::new(monday(), at),
            market_second: second,
        }
    }

    fn trade(instrument: Instrument, side: Side, lots: u32) -> DemoOrder {
        DemoOrder::new(
            Intent::Trade {
                instrument,
                side,
                lots,
            },
            Source::Button,
        )
    }

    /// A market a little way into Monday's session.
    fn market() -> Feed {
        let mut feed = Feed::new(21, monday());
        for _ in 0..900 {
            feed.step();
        }
        feed.reprice();
        feed
    }

    fn place(feed: &Feed, account: &mut Account, order: &DemoOrder, price: Option<&str>) {
        let at = feed.seconds - 1;
        let filled = demo_order_gate(
            order,
            stamp(at),
            |i| Some(price.map_or_else(|| decimal(feed.price(i)), d)),
            account,
        );
        assert!(filled.is_ok(), "{filled:?}");
    }

    #[::core::prelude::v1::test]
    fn pnl_adds_up_by_position_and_in_total() {
        let feed = market();
        let mut account = Account::default();
        let call = Instrument::Call { strike: 24_000 };
        let amber = Instrument::Stock { index: 0 };
        place(&feed, &mut account, &trade(call, Side::Buy, 2), Some("100"));
        place(
            &feed,
            &mut account,
            &trade(amber, Side::Sell, 1),
            Some("1250"),
        );
        place(
            &feed,
            &mut account,
            &trade(Instrument::Future, Side::Buy, 1),
            Some("24000"),
        );
        place(
            &feed,
            &mut account,
            &exit(Instrument::Future),
            Some("24010.05"),
        );
        let view = build(&feed, account.books(), account.journal());
        // The future is closed, the call and the stock open, in the desk's
        // order: options before stocks.
        assert_eq!(
            view.open.iter().map(|r| r.instrument).collect::<Vec<_>>(),
            vec![call, amber]
        );
        assert_eq!(view.closed.len(), 1);
        let fut = &view.closed[0];
        assert_eq!(fut.side, desk::FLAT);
        assert_eq!(fut.total, d("753.75"));
        assert_eq!(fut.total_text, "+753.75");
        assert_eq!(fut.avg, desk::NO_VALUE);
        assert!(!fut.open);
        let c = &view.open[0];
        let call_ltp = decimal(feed.price(call));
        assert_eq!(c.side, desk::LONG);
        assert_eq!((c.lots.as_str(), c.quantity.as_str()), ("2", "150"));
        assert_eq!(c.avg, "100.00");
        assert_eq!(c.total, Decimal::from(150) * (call_ltp - d("100")));
        let a = &view.open[1];
        assert_eq!(a.side, desk::SHORT);
        assert_eq!((a.lots.as_str(), a.quantity.as_str()), ("-1", "-75"));
        // Everything was opened today, so the day is the total.
        for row in view.open.iter().chain(&view.closed) {
            assert_eq!(row.day, row.total, "{}", row.symbol);
        }
        let sum: Decimal = view.open.iter().chain(&view.closed).map(|r| r.total).sum();
        assert_eq!(view.total, sum);
        assert_eq!(view.day, sum);
        assert_eq!(view.realised, d("753.75"));
        assert_eq!(view.unrealised, view.total - view.realised);
        // The total agrees with the account's own.
        assert_eq!(view.total, account.pnl(|i| decimal(feed.price(i))));
        assert!(view.any() && view.can_exit_all());
    }

    #[::core::prelude::v1::test]
    fn the_day_counts_from_the_previous_close() {
        // A position opened in Friday's session and held into Monday's: its
        // day P&L counts from Friday's close, its total from the fill.
        let mut feed = Feed::new(21, monday());
        assert!(feed.seconds.is_multiple_of(SESSION_SECONDS));
        let mut account = Account::default();
        let amber = Instrument::Stock { index: 0 };
        let friday = feed.seconds - 1;
        demo_order_gate(
            &trade(amber, Side::Buy, 1),
            stamp(friday - 100),
            |_| Some(d("1200")),
            &mut account,
        )
        .expect("filled");
        for _ in 0..400 {
            feed.step();
        }
        feed.reprice();
        let view = build(&feed, account.books(), account.journal());
        let row = &view.open[0];
        let ltp = decimal(feed.price(amber));
        let prev = quotes::prev_close(&feed, amber).expect("friday's close");
        assert_eq!(row.total, Decimal::from(75) * (ltp - d("1200")));
        assert_eq!(row.day, Decimal::from(75) * (ltp - prev));
        assert_eq!(view.day, row.day);
        // The track starts the session near nothing and ends at the day now.
        let track = session_track(&feed, account.journal(), view.day);
        assert_eq!(
            track.len(),
            feed.candles
                .iter()
                .filter(|c| c.time.date() == feed.session_date)
                .count()
        );
        let first_close = decimal(feed.stocks[0].candles[feed.candles.len() - track.len()].close);
        let first = f64::try_from(Decimal::from(75) * (first_close - prev)).expect("f64");
        assert!((track[0] - first).abs() < 1e-6, "{} {first}", track[0]);
        assert_eq!(track.last().copied(), f64::try_from(view.day).ok());
    }

    #[::core::prelude::v1::test]
    fn the_track_is_flat_before_the_first_fill() {
        let feed = market();
        let mut account = Account::default();
        let amber = Instrument::Stock { index: 1 };
        place(&feed, &mut account, &trade(amber, Side::Buy, 3), None);
        let view = build(&feed, account.books(), account.journal());
        let track = session_track(&feed, account.journal(), view.day);
        // Every candle before the fill's has no position yet.
        let fill_candle = (feed.seconds - 1) / CANDLE_SECONDS;
        let session_first = feed.first_index
            + feed
                .candles
                .iter()
                .position(|c| c.time.date() == feed.session_date)
                .expect("session") as u64;
        for (k, v) in track.iter().enumerate() {
            if session_first + (k as u64) < fill_candle {
                assert_eq!(*v, 0.0, "{k}");
            }
        }
        assert_eq!(track.last().copied(), f64::try_from(view.day).ok());
    }

    #[::core::prelude::v1::test]
    fn exit_and_exit_all_are_demo_orders_through_the_gate() {
        let feed = market();
        let mut account = Account::default();
        let call = Instrument::Call { strike: 24_000 };
        let put = Instrument::Put { strike: 24_000 };
        place(&feed, &mut account, &trade(call, Side::Buy, 1), None);
        place(&feed, &mut account, &trade(put, Side::Sell, 2), None);
        // Exit and Exit all are Demo orders: nothing here picks a mode.
        for order in [exit(call), exit_all()] {
            assert_eq!(order.mode, MODE);
            assert_eq!(order.mode, Mode::Demo);
        }
        place(&feed, &mut account, &exit(call), None);
        let view = build(&feed, account.books(), account.journal());
        assert_eq!(view.open.len(), 1);
        assert_eq!(view.open[0].instrument, put);
        place(&feed, &mut account, &exit_all(), None);
        let view = build(&feed, account.books(), account.journal());
        assert!(view.open.is_empty() && !view.can_exit_all());
        assert_eq!(view.closed.len(), 2);
        // Exit all with nothing open is refused by the gate, and written down.
        let refused = demo_order_gate(&exit_all(), stamp(feed.seconds), |_| None, &mut account);
        assert_eq!(refused, Err(Refusal::NothingOpen));
        assert_eq!(
            account.journal().last().map(|e| e.outcome),
            Some(Outcome::Refused(Refusal::NothingOpen))
        );
        // The same exit placed in another mode is refused, never filled.
        let live = DemoOrder {
            mode: Mode::Live,
            ..exit(put)
        };
        assert_eq!(
            demo_order_gate(&live, stamp(feed.seconds), |_| Some(d("1")), &mut account),
            Err(Refusal::NotDemo(Mode::Live))
        );
    }

    #[::core::prelude::v1::test]
    fn an_empty_account_shows_nothing() {
        let feed = market();
        let account = Account::default();
        let view = build(&feed, account.books(), account.journal());
        assert!(!view.any() && !view.can_exit_all());
        assert_eq!(view.total, Decimal::ZERO);
        let track = session_track(&feed, account.journal(), view.day);
        assert!(track.iter().all(|v| *v == 0.0));
        assert_eq!(pnl_text(Decimal::ZERO), "₹0.00");
        assert_eq!(pnl_text(d("1234.5")), "+₹1,234.50");
        assert_eq!(pnl_text(d("-0.004")), "₹0.00");
        assert_eq!(pnl_text(d("-150000")), "-₹1,50,000.00");
        assert_eq!(pnl_axis(d("1234.6")), "+₹1,235");
        assert_eq!(pnl_axis(d("-0.4")), "₹0");
        assert_eq!(pnl_axis(d("-1250000")), "-₹12,50,000");
    }

    #[::core::prelude::v1::test]
    fn positions_sort_in_the_desks_order() {
        let mut list = vec![
            Instrument::Stock { index: 2 },
            Instrument::Put { strike: 23_950 },
            Instrument::Call { strike: 24_000 },
            Instrument::Future,
            Instrument::Call { strike: 23_950 },
            Instrument::Stock { index: 0 },
        ];
        list.sort_by_key(|i| order_key(*i));
        assert_eq!(
            list,
            vec![
                Instrument::Future,
                Instrument::Call { strike: 23_950 },
                Instrument::Put { strike: 23_950 },
                Instrument::Call { strike: 24_000 },
                Instrument::Stock { index: 0 },
                Instrument::Stock { index: 2 },
            ]
        );
    }
}
