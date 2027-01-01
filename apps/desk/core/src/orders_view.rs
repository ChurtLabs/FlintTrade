//! What the orders widget shows from the desk order gate's journal: today's
//! orders, newest first, each with what became of it: the gate's reason for
//! refusing it, or, for one sent to the engine's Practice account, the
//! engine's answer (waiting, filled, resting at its limit, refused in its
//! own words, or not known). Read only: nothing here places, changes or
//! cancels an order.

use flinttrade_view::{
    en_in,
    words::{self, desk, live_order, practice as practice_words, top_bar},
};
use time::Date;

use crate::order_gate::{Entry, Outcome, Source};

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
    /// What became of it, in a word or two: refused, sent, filled,
    /// resting or not known.
    pub outcome: &'static str,
    /// How the outcome is coloured.
    pub tone: Tone,
    /// What became of it: the gate's refusal or the engine's answer.
    pub reason: String,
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
        Source::Basket => desk::FROM_BASKET,
        Source::Pair => desk::FROM_PAIR,
        Source::Ladder => desk::FROM_LADDER,
        Source::Chart => desk::FROM_CHART,
        Source::Parts => desk::FROM_PARTS,
    }
}

/// How an outcome is coloured in the journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Refused, by the gate or the engine: nothing was placed.
    Refused,
    /// Placed and filled.
    Filled,
    /// Sent, resting or not known: still open, or to be checked.
    Open,
}

/// What became of an order, in a word or two, as the journal's heading:
/// refused, sent, filled, resting or not known.
#[must_use]
pub fn outcome_word(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::Refused(_) | Outcome::EngineRefused(_) => desk::REFUSED,
        Outcome::Sent => practice_words::OUTCOME_SENT,
        Outcome::Filled { .. } => practice_words::OUTCOME_FILLED,
        Outcome::Resting { .. } => practice_words::OUTCOME_RESTING,
        Outcome::Accepted { .. } => live_order::OUTCOME_ACCEPTED,
        Outcome::Unknown => practice_words::OUTCOME_UNKNOWN,
    }
}

/// How `outcome` is coloured in the journal.
#[must_use]
pub fn tone(outcome: &Outcome) -> Tone {
    match outcome {
        Outcome::Refused(_) | Outcome::EngineRefused(_) => Tone::Refused,
        Outcome::Filled { .. } => Tone::Filled,
        Outcome::Sent | Outcome::Resting { .. } | Outcome::Accepted { .. } | Outcome::Unknown => {
            Tone::Open
        }
    }
}

fn row(e: &Entry) -> Row {
    Row {
        time: en_in::time(e.placed.time()),
        mode: e.mode.map_or(top_bar::NO_MODE, words::mode),
        symbol: e.instrument.symbol(),
        side: words::side(e.side).to_owned(),
        lots: if e.instrument.as_share().is_some() {
            crate::ticket_view::count(e.instrument, e.lots)
        } else {
            en_in::quantity(i64::from(e.lots))
        },
        outcome: outcome_word(&e.outcome),
        tone: tone(&e.outcome),
        reason: e.outcome.words(e.mode),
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
    use crate::live::book::Contract;
    use crate::live::prices::PriceRefusal;
    use crate::order_gate::{Account, DeskOrder, Intent, Outcome, Refusal, order_gate};
    use crate::practice_order::Ticket;
    use flinttrade_core::{codes::Mode, codes::Side, ist::IstDateTime};
    use flinttrade_view::practice::Blocked;
    use flinttrade_view::words::practice as practice_words;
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
        let call = Instrument::nifty_call(24_000);
        let practice = Some(Mode::Practice);
        let mut a = Account::default();
        // Yesterday's order is not today's.
        let _ = order_gate(
            &trade(call, Side::Buy, 1, Source::Button),
            None,
            Ok(()),
            Err(PriceRefusal::NoPrice),
            at(day(14), 15, 0, 0),
            &mut a,
        );
        let _ = order_gate(
            &trade(call, Side::Buy, 2, Source::Hotkey),
            None,
            Ok(()),
            Err(PriceRefusal::NoPrice),
            at(day(15), 10, 2, 5),
            &mut a,
        );
        let _ = order_gate(
            &trade(call, Side::Sell, 900, Source::Button),
            practice,
            Ok(()),
            Err(PriceRefusal::NoPrice),
            at(day(15), 10, 3, 0),
            &mut a,
        );
        let _ = order_gate(
            &trade(Instrument::NIFTY_FUT, Side::Buy, 1, Source::Button),
            practice,
            Err(Blocked::NoBroker),
            Err(PriceRefusal::NoPrice),
            at(day(15), 11, 30, 45),
            &mut a,
        );
        // Sent to the Practice account, then answered.
        let future = Contract {
            symbol: "NIFTY29DEC26FUT".to_owned(),
            exchange: "NFO",
            lot_size: 65,
            option: false,
            instrument: "NFO:49229".parse().expect("id"),
            price_step: "0.05".parse().ok(),
        };
        let sent = |lots| {
            Ok(Ticket::new(
                &future,
                Side::Buy,
                lots,
                "26102.35".parse().expect("d"),
            ))
        };
        for (lots, minute) in [(1, 40), (2, 41)] {
            let _ = order_gate(
                &trade(Instrument::NIFTY_FUT, Side::Buy, lots, Source::Button),
                practice,
                Ok(()),
                sent(lots),
                at(day(15), 11, minute, 0),
                &mut a,
            );
        }
        a.answer(
            4,
            Outcome::Filled {
                order_id: "SB-1".to_owned(),
                warning: String::new(),
            },
            at(day(15), 11, 4, 1),
        );
        a
    }

    #[::core::prelude::v1::test]
    fn todays_orders_read_newest_first_with_the_gates_reasons() {
        let a = account();
        let view = build(a.journal(), day(15));
        assert_eq!(view.rows.len(), 5);
        // Newest first: one sent and waiting, one the engine filled.
        assert_eq!(view.rows[0].time, "11:41:00");
        assert_eq!(view.rows[0].reason, practice_words::STATUS_SENT);
        assert_eq!(view.rows[0].outcome, practice_words::OUTCOME_SENT);
        assert_eq!(view.rows[0].tone, Tone::Open);
        assert_eq!(view.rows[0].lots, "2");
        assert_eq!(view.rows[1].reason, practice_words::STATUS_FILLED);
        assert_eq!(view.rows[1].outcome, practice_words::OUTCOME_FILLED);
        assert_eq!(view.rows[1].tone, Tone::Filled);
        let view = OrdersView {
            rows: view.rows[2..].to_vec(),
        };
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
        assert_eq!(refused.outcome, desk::REFUSED);
        assert_eq!(refused.tone, Tone::Refused);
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
