//! What the orders widget shows: today's Demo orders from the account's
//! journal, newest first, filled or refused with the order gate's reason.
//! Read only: nothing here places, changes or cancels an order.

use flinttrade_view::{
    en_in,
    words::{self, desk},
};
use time::Date;

use crate::order_gate::{Entry, Outcome, Source};

/// Which orders the widget lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Filter {
    /// Every order.
    #[default]
    All,
    /// The ones the gate filled.
    Filled,
    /// The ones it refused.
    Refused,
}

impl Filter {
    /// The filters, in the widget's order.
    pub const ALL: [Self; 3] = [Self::All, Self::Filled, Self::Refused];

    /// The filter's word.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::All => desk::ALL,
            Self::Filled => desk::FILLED,
            Self::Refused => desk::REFUSED,
        }
    }

    fn keeps(self, outcome: Outcome) -> bool {
        matches!(
            (self, outcome),
            (Self::All, _) | (Self::Filled, Outcome::Filled) | (Self::Refused, Outcome::Refused(_))
        )
    }
}

/// One order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// When it was placed: `10:20:30`.
    pub time: String,
    /// What it was for, or "All positions" for Exit all.
    pub symbol: String,
    /// `BUY`, `SELL` or a dash.
    pub side: String,
    /// Lots, or a dash.
    pub lots: String,
    /// The fill price, or a dash.
    pub price: String,
    /// Filled or Refused.
    pub status: &'static str,
    /// Whether it was filled.
    pub filled: bool,
    /// Why the gate refused it; empty for a fill.
    pub reason: &'static str,
    /// A button or a hotkey.
    pub source: &'static str,
}

/// The widget's figures, ready to draw.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OrdersView {
    /// The orders the filter keeps, newest first.
    pub rows: Vec<Row>,
    /// Today's orders the gate filled.
    pub filled: usize,
    /// Today's orders it refused.
    pub refused: usize,
}

fn source(source: Source) -> &'static str {
    match source {
        Source::Button => desk::FROM_BUTTON,
        Source::Hotkey => desk::FROM_HOTKEY,
    }
}

fn row(e: &Entry) -> Row {
    let dash = || desk::NO_VALUE.to_owned();
    let (status, filled, reason) = match e.outcome {
        Outcome::Filled => (desk::FILLED, true, ""),
        Outcome::Refused(r) => (desk::REFUSED, false, r.words()),
    };
    Row {
        time: en_in::time(e.stamp.placed.time()),
        symbol: e
            .instrument
            .map_or_else(|| desk::ALL_POSITIONS.to_owned(), |i| i.symbol()),
        side: e.side.map_or_else(dash, |s| words::side(s).to_owned()),
        lots: e.lots.map_or_else(dash, |l| en_in::quantity(i64::from(l))),
        price: e.price.map_or_else(dash, |p| en_in::rupees(p, 2)),
        status,
        filled,
        reason,
        source: source(e.source),
    }
}

/// The orders of `today` (in IST) from `journal`, newest first, that
/// `filter` keeps, with the day's counts.
#[must_use]
pub fn build(journal: &[Entry], today: Date, filter: Filter) -> OrdersView {
    let todays = journal.iter().filter(|e| e.stamp.placed.date() == today);
    let (mut filled, mut refused) = (0, 0);
    let mut rows = Vec::new();
    for e in todays.rev() {
        match e.outcome {
            Outcome::Filled => filled += 1,
            Outcome::Refused(_) => refused += 1,
        }
        if filter.keeps(e.outcome) {
            rows.push(row(e));
        }
    }
    OrdersView {
        rows,
        filled,
        refused,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::Instrument;
    use crate::order_gate::{Account, DemoOrder, Intent, Refusal, Stamp, demo_order_gate};
    use flinttrade_core::{Decimal, codes::Mode, codes::Side, ist::IstDateTime};
    use std::str::FromStr;
    use time::{Month, Time};

    fn day(n: u8) -> Date {
        Date::from_calendar_date(2026, Month::December, n).expect("date")
    }

    fn stamp(date: Date, h: u8, m: u8, s: u8) -> Stamp {
        Stamp {
            placed: IstDateTime::new(date, Time::from_hms(h, m, s).expect("time")),
            market_second: 0,
        }
    }

    fn price(_: Instrument) -> Option<Decimal> {
        Decimal::from_str("112.35").ok()
    }

    fn trade(instrument: Instrument, side: Side, lots: u32, source: Source) -> DemoOrder {
        DemoOrder::new(
            Intent::Trade {
                instrument,
                side,
                lots,
            },
            source,
        )
    }

    fn account() -> Account {
        let call = Instrument::Call { strike: 24_000 };
        let mut a = Account::default();
        // Yesterday's order is not today's.
        let _ = demo_order_gate(
            &trade(call, Side::Buy, 1, Source::Button),
            stamp(day(14), 15, 0, 0),
            price,
            &mut a,
        );
        let _ = demo_order_gate(
            &trade(call, Side::Buy, 2, Source::Hotkey),
            stamp(day(15), 10, 2, 5),
            price,
            &mut a,
        );
        let _ = demo_order_gate(
            &trade(call, Side::Sell, 900, Source::Button),
            stamp(day(15), 10, 3, 0),
            price,
            &mut a,
        );
        let _ = demo_order_gate(
            &DemoOrder::new(Intent::CloseAll, Source::Button),
            stamp(day(15), 11, 30, 45),
            price,
            &mut a,
        );
        let _ = demo_order_gate(
            &DemoOrder::new(Intent::CloseAll, Source::Button),
            stamp(day(15), 11, 31, 0),
            price,
            &mut a,
        );
        a
    }

    #[::core::prelude::v1::test]
    fn todays_orders_read_newest_first_with_the_gates_reasons() {
        let a = account();
        let view = build(a.journal(), day(15), Filter::All);
        assert_eq!((view.filled, view.refused), (2, 2));
        assert_eq!(view.rows.len(), 4);
        // Newest first: the refused Exit all names no instrument.
        let last = &view.rows[0];
        assert_eq!(last.time, "11:31:00");
        assert_eq!(last.symbol, desk::ALL_POSITIONS);
        assert_eq!(
            (last.side.as_str(), last.lots.as_str()),
            (desk::NO_VALUE, desk::NO_VALUE)
        );
        assert_eq!(last.status, desk::REFUSED);
        assert_eq!(last.reason, Refusal::NothingOpen.words());
        // Exit all's fill: the sell that closed three lots.
        let exit = &view.rows[1];
        assert_eq!(exit.symbol, "NIFTY 24,000 CE (made-up)");
        assert_eq!((exit.side.as_str(), exit.lots.as_str()), ("SELL", "3"));
        assert_eq!(exit.price, "₹112.35");
        assert!(exit.filled && exit.reason.is_empty());
        // The refused lots keep what was asked.
        let refused = &view.rows[2];
        assert_eq!(refused.lots, "900");
        assert_eq!(refused.price, desk::NO_VALUE);
        assert_eq!(refused.reason, desk::REFUSED_LOTS);
        // The hotkey's fill says where it came from.
        let first = &view.rows[3];
        assert_eq!(first.time, "10:02:05");
        assert_eq!(first.source, desk::FROM_HOTKEY);
        assert_eq!(first.status, desk::FILLED);
    }

    #[::core::prelude::v1::test]
    fn the_filter_keeps_filled_or_refused() {
        let a = account();
        let filled = build(a.journal(), day(15), Filter::Filled);
        assert!(filled.rows.iter().all(|r| r.filled));
        assert_eq!(filled.rows.len(), 2);
        let refused = build(a.journal(), day(15), Filter::Refused);
        assert!(
            refused
                .rows
                .iter()
                .all(|r| !r.filled && !r.reason.is_empty())
        );
        assert_eq!(refused.rows.len(), 2);
        // The counts are the day's whatever the filter.
        assert_eq!((refused.filled, refused.refused), (2, 2));
        let names: Vec<&str> = Filter::ALL.iter().map(|f| f.name()).collect();
        assert_eq!(names, vec![desk::ALL, desk::FILLED, desk::REFUSED]);
        let saved = serde_json::to_string(&Filter::Refused).expect("json");
        assert_eq!(saved, "\"refused\"");
    }

    #[::core::prelude::v1::test]
    fn another_day_or_an_empty_journal_lists_nothing() {
        let a = account();
        let view = build(a.journal(), day(16), Filter::All);
        assert!(view.rows.is_empty());
        assert_eq!((view.filled, view.refused), (0, 0));
        let empty = build(&[], day(15), Filter::All);
        assert!(empty.rows.is_empty());
        // A refused order in another mode is listed as refused, in Demo's
        // words for why.
        let mut b = Account::default();
        let live = DemoOrder {
            mode: Mode::Live,
            ..trade(Instrument::Future, Side::Buy, 1, Source::Button)
        };
        let _ = demo_order_gate(&live, stamp(day(15), 9, 30, 0), price, &mut b);
        let view = build(b.journal(), day(15), Filter::All);
        assert_eq!(view.rows[0].reason, desk::REFUSED_NOT_DEMO);
    }
}
