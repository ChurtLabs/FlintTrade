//! What the orders widget shows outside Practice: today's orders from the
//! desk order gate's journal, newest first, each with the gate's reason for
//! refusing it. The desk sends no order, so every one was refused. Read
//! only: nothing here places, changes or cancels an order.

use flinttrade_view::{
    en_in,
    words::{self, desk, top_bar},
};
use time::Date;

use crate::order_gate::{Entry, Source};

/// One order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// When it was made: `10:20:30`.
    pub time: String,
    /// The mode in effect then, or No mode.
    pub mode: &'static str,
    /// What it was for.
    pub symbol: String,
    /// `BUY` or `SELL`.
    pub side: String,
    /// Lots asked for.
    pub lots: String,
    /// Why the gate refused it.
    pub reason: &'static str,
    /// A button or a hotkey.
    pub source: &'static str,
}

/// The widget's figures, ready to draw.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OrdersView {
    /// Today's orders, newest first.
    pub rows: Vec<Row>,
}

fn source(source: Source) -> &'static str {
    match source {
        Source::Button => desk::FROM_BUTTON,
        Source::Hotkey => desk::FROM_HOTKEY,
    }
}

fn row(e: &Entry) -> Row {
    Row {
        time: en_in::time(e.placed.time()),
        mode: e.mode.map_or(top_bar::NO_MODE, words::mode),
        symbol: e.instrument.symbol(),
        side: words::side(e.side).to_owned(),
        lots: en_in::quantity(i64::from(e.lots)),
        reason: e.refusal.words(),
        source: source(e.source),
    }
}

/// The orders of `today` (in IST) from `journal`, newest first.
#[must_use]
pub fn build(journal: &[Entry], today: Date) -> OrdersView {
    OrdersView {
        rows: journal
            .iter()
            .filter(|e| e.placed.date() == today)
            .rev()
            .map(row)
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::Instrument;
    use crate::order_gate::{Account, DeskOrder, Intent, Refusal, order_gate};
    use flinttrade_core::{codes::Mode, codes::Side, ist::IstDateTime};
    use flinttrade_view::practice::Blocked;
    use time::{Month, Time};

    fn day(n: u8) -> Date {
        Date::from_calendar_date(2026, Month::December, n).expect("date")
    }

    fn at(date: Date, h: u8, m: u8, s: u8) -> IstDateTime {
        IstDateTime::new(date, Time::from_hms(h, m, s).expect("time"))
    }

    fn trade(instrument: Instrument, side: Side, lots: u32, source: Source) -> DeskOrder {
        DeskOrder::new(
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
        let practice = Some(Mode::Practice);
        let mut a = Account::default();
        // Yesterday's order is not today's.
        let _ = order_gate(
            &trade(call, Side::Buy, 1, Source::Button),
            None,
            Ok(()),
            at(day(14), 15, 0, 0),
            &mut a,
        );
        let _ = order_gate(
            &trade(call, Side::Buy, 2, Source::Hotkey),
            None,
            Ok(()),
            at(day(15), 10, 2, 5),
            &mut a,
        );
        let _ = order_gate(
            &trade(call, Side::Sell, 900, Source::Button),
            practice,
            Ok(()),
            at(day(15), 10, 3, 0),
            &mut a,
        );
        let _ = order_gate(
            &trade(Instrument::Future, Side::Buy, 1, Source::Button),
            practice,
            Err(Blocked::NoBroker),
            at(day(15), 11, 30, 45),
            &mut a,
        );
        a
    }

    #[::core::prelude::v1::test]
    fn todays_orders_read_newest_first_with_the_gates_reasons() {
        let a = account();
        let view = build(a.journal(), day(15));
        assert_eq!(view.rows.len(), 3);
        // Newest first.
        let last = &view.rows[0];
        assert_eq!(last.time, "11:30:45");
        assert_eq!(last.mode, "Practice");
        assert_eq!(last.symbol, "NIFTY FUT");
        assert_eq!((last.side.as_str(), last.lots.as_str()), ("BUY", "1"));
        assert_eq!(last.reason, Refusal::Practice(Blocked::NoBroker).words());
        // The refused lots keep what was asked.
        let refused = &view.rows[1];
        assert_eq!(refused.symbol, "NIFTY 24,000 CE");
        assert_eq!(
            (refused.side.as_str(), refused.lots.as_str()),
            ("SELL", "900")
        );
        assert_eq!(refused.reason, desk::REFUSED_LOTS);
        // With no mode, the hotkey's order says where it came from and why.
        let first = &view.rows[2];
        assert_eq!(first.time, "10:02:05");
        assert_eq!(first.mode, top_bar::NO_MODE);
        assert_eq!(first.source, desk::FROM_HOTKEY);
        assert_eq!(first.reason, desk::REFUSED_NO_MODE);
    }

    #[::core::prelude::v1::test]
    fn another_day_or_an_empty_journal_lists_nothing() {
        let a = account();
        assert!(build(a.journal(), day(16)).rows.is_empty());
        assert!(build(&[], day(15)).rows.is_empty());
    }
}
