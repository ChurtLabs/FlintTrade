//! What the P&L dashboard shows for the Demo account: the day's P&L with
//! its realised and unrealised parts, the day's P&L by position, the
//! winners and losers, the day's high and low through the session, and the
//! orders that filled and were refused today with their turnover. It is
//! worked out from the positions widget's figures
//! ([`crate::positions_view`]) and the order gate's journal; nothing here
//! draws or places an order.

use flinttrade_core::Decimal;
use flinttrade_ui::chart::decimal;

use crate::feed::{Feed, LOT};
use crate::order_gate::{Entry, Outcome};
use crate::positions_view::{PositionsView, pnl_text, session_open_second};

/// One position's day P&L.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PositionPnl {
    /// Its symbol.
    pub symbol: String,
    /// The day's P&L.
    pub day: Decimal,
}

/// The dashboard's figures, ready to draw.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PnlDashboard {
    /// The day's P&L over every position.
    pub day: Decimal,
    /// The P&L since each position was opened.
    pub total: Decimal,
    /// P&L booked by closing.
    pub realised: Decimal,
    /// P&L on what is open.
    pub unrealised: Decimal,
    /// The day's P&L by position, open and closed, largest gain first.
    pub positions: Vec<PositionPnl>,
    /// Positions with a gain today.
    pub winners: usize,
    /// Positions with a loss today.
    pub losers: usize,
    /// The day P&L through the session, one value per candle.
    pub track: Vec<f64>,
    /// Orders filled this session.
    pub filled: usize,
    /// Orders refused this session.
    pub refused: usize,
    /// The value of this session's fills.
    pub turnover: Decimal,
}

impl PnlDashboard {
    /// The position that made the most today, when one made anything.
    #[must_use]
    pub fn best(&self) -> Option<&PositionPnl> {
        self.positions.first().filter(|p| p.day > Decimal::ZERO)
    }

    /// The position that lost the most today, when one lost anything.
    #[must_use]
    pub fn worst(&self) -> Option<&PositionPnl> {
        self.positions.last().filter(|p| p.day < Decimal::ZERO)
    }

    /// The day's highest P&L through the session.
    #[must_use]
    pub fn high(&self) -> Option<Decimal> {
        self.track
            .iter()
            .copied()
            .reduce(f64::max)
            .map(|v| decimal(v).round_dp(2))
    }

    /// The day's lowest P&L through the session.
    #[must_use]
    pub fn low(&self) -> Option<Decimal> {
        self.track
            .iter()
            .copied()
            .reduce(f64::min)
            .map(|v| decimal(v).round_dp(2))
    }

    /// A best or worst position in words: `NIFTY 24,000 CE · +₹1,234.50`.
    #[must_use]
    pub fn position_text(position: Option<&PositionPnl>) -> Option<String> {
        position.map(|p| format!("{} · {}", p.symbol, pnl_text(p.day)))
    }
}

/// The dashboard from the positions widget's `positions`, the gate's
/// `journal` and the day P&L `track` through the session in `feed`.
#[must_use]
pub fn build(
    feed: &Feed,
    positions: &PositionsView,
    journal: &[Entry],
    track: Vec<f64>,
) -> PnlDashboard {
    let mut rows: Vec<PositionPnl> = positions
        .open
        .iter()
        .chain(&positions.closed)
        .map(|r| PositionPnl {
            symbol: r.symbol.clone(),
            day: r.day,
        })
        .collect();
    rows.sort_by(|a, b| b.day.cmp(&a.day).then_with(|| a.symbol.cmp(&b.symbol)));
    let open = session_open_second(feed);
    let today = journal.iter().filter(|e| e.stamp.market_second >= open);
    let (mut filled, mut refused, mut turnover) = (0, 0, Decimal::ZERO);
    for e in today {
        match e.outcome {
            Outcome::Filled => {
                filled += 1;
                if let (Some(price), Some(lots)) = (e.price, e.lots) {
                    turnover += price * Decimal::from(lots) * Decimal::from(LOT);
                }
            }
            Outcome::Refused(_) => refused += 1,
        }
    }
    PnlDashboard {
        day: positions.day,
        total: positions.total,
        realised: positions.realised,
        unrealised: positions.unrealised,
        winners: rows.iter().filter(|p| p.day > Decimal::ZERO).count(),
        losers: rows.iter().filter(|p| p.day < Decimal::ZERO).count(),
        positions: rows,
        track,
        filled,
        refused,
        turnover,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::Book;
    use crate::instrument::Instrument;
    use crate::order_gate::{Halt, Refusal, Source, Stamp};
    use crate::positions_view;
    use flinttrade_core::codes::{Mode, OptionKind, Side};
    use time::{Date, Month};

    fn feed() -> Feed {
        Feed::new(
            5,
            Date::from_calendar_date(2026, Month::December, 14).expect("date"),
        )
    }

    fn entry(
        feed: &Feed,
        instrument: Instrument,
        side: Side,
        price: &str,
        outcome: Outcome,
    ) -> Entry {
        Entry {
            stamp: Stamp {
                placed: feed.now(),
                market_second: feed.seconds,
            },
            mode: Mode::Demo,
            source: Source::Button,
            instrument: Some(instrument),
            side: Some(side),
            lots: Some(2),
            price: Some(price.parse().expect("price")),
            outcome,
        }
    }

    #[::core::prelude::v1::test]
    fn the_dashboard_adds_up_the_positions_and_the_days_orders() {
        let feed = feed();
        let call = Instrument::option(OptionKind::Call, 24_000);
        let journal = vec![
            entry(
                &feed,
                Instrument::Future,
                Side::Buy,
                "24000",
                Outcome::Filled,
            ),
            entry(&feed, call, Side::Sell, "120.5", Outcome::Filled),
            entry(
                &feed,
                call,
                Side::Buy,
                "0",
                Outcome::Refused(Refusal::Halted(Halt::KillSwitch)),
            ),
        ];
        let mut books = std::collections::BTreeMap::new();
        for e in journal.iter().filter(|e| e.outcome == Outcome::Filled) {
            let book: &mut Book = books.entry(e.instrument.expect("instrument")).or_default();
            book.fill(
                e.side.expect("side"),
                2 * i64::from(LOT),
                e.price.expect("price"),
            );
        }
        let positions = positions_view::build(&feed, books.iter().map(|(i, b)| (*i, b)), &journal);
        let track = vec![-100.0, 250.5, 40.0];
        let d = build(&feed, &positions, &journal, track);
        assert_eq!((d.filled, d.refused), (2, 1));
        // 2 lots of 75 at 24,000 and at 120.50.
        let turnover =
            Decimal::from(150) * (Decimal::from(24_000) + "120.5".parse::<Decimal>().expect("d"));
        assert_eq!(d.turnover, turnover);
        assert_eq!(d.day, positions.day);
        assert_eq!(d.positions.len(), 2);
        assert!(d.positions.windows(2).all(|w| w[0].day >= w[1].day));
        assert!(d.winners + d.losers <= 2);
        assert_eq!(d.high(), Some("250.5".parse().expect("d")));
        assert_eq!(d.low(), Some(Decimal::from(-100)));
    }

    #[::core::prelude::v1::test]
    fn best_and_worst_need_a_gain_and_a_loss() {
        let row = |symbol: &str, day: i64| PositionPnl {
            symbol: symbol.to_owned(),
            day: Decimal::from(day),
        };
        let mut d = PnlDashboard {
            positions: vec![row("A", 500), row("B", 0), row("C", -200)],
            ..PnlDashboard::default()
        };
        assert_eq!(d.best().map(|p| p.symbol.as_str()), Some("A"));
        assert_eq!(d.worst().map(|p| p.symbol.as_str()), Some("C"));
        assert_eq!(
            PnlDashboard::position_text(d.best()).as_deref(),
            Some("A · +₹500.00")
        );
        d.positions = vec![row("B", 0)];
        assert!(d.best().is_none() && d.worst().is_none());
        assert!(d.high().is_none());
    }
}
