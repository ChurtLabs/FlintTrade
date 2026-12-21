//! Each contract's open interest when the desk first saw it today, for the
//! change in open interest the open interest widget shows.
//!
//! The broker's live feed sends open interest now but not at the open, so
//! the desk counts the change from its own first figure: the first quote of
//! the IST trading day that carries a contract's open interest (the
//! snapshot when the stream opens, or the first live quote after). It is
//! kept by the contract's FlintTrade instrument id, so a rolled expiry's
//! contracts never lend a figure to the new ones, and by the day: the first
//! figure of a new day starts every count again. When the desk first saw a
//! figure after the market opened, the change counts from then, not from
//! the open, and the widget says so.
//!
//! The figures live in memory only, for as long as the desk runs: nothing
//! is written to disk, and a desk started again begins a new count.

use std::collections::BTreeMap;

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::session::FNO_OPEN;
use flinttrade_feed::model::InstrumentId;
use time::Date;

use super::book::IdBook;

/// One contract's first open interest of the day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OiBaseline {
    /// The open interest, as the broker sends it (Upstox: in units).
    pub open_interest: u64,
    /// When the desk took it, by the desk's clock, IST.
    pub taken_at: IstDateTime,
}

impl OiBaseline {
    /// Whether it was taken after the F&O market opened that day, so the
    /// change counts from then and not from the open.
    #[must_use]
    pub fn after_open(&self) -> bool {
        self.taken_at.time() > FNO_OPEN
    }
}

/// The day's first open interest of every contract the desk has seen.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OiBaselines {
    /// The IST trading day the figures are of.
    day: Option<Date>,
    by_id: BTreeMap<InstrumentId, OiBaseline>,
}

impl OiBaselines {
    /// Notes that `id`'s open interest was `open_interest` at `at`. The
    /// first figure of the day is kept; a figure of a later day drops every
    /// earlier day's and starts the new day's. A figure of an earlier day
    /// than the one kept (the clock set back) is ignored.
    pub fn note(&mut self, id: &InstrumentId, open_interest: u64, at: IstDateTime) {
        let day = at.date();
        match self.day {
            Some(kept) if kept > day => return,
            Some(kept) if kept == day => {}
            _ => {
                self.day = Some(day);
                self.by_id.clear();
            }
        }
        self.by_id.entry(id.clone()).or_insert(OiBaseline {
            open_interest,
            taken_at: at,
        });
    }

    /// `id`'s first figure of the day the figures are of.
    #[must_use]
    pub fn of(&self, id: &InstrumentId) -> Option<OiBaseline> {
        self.by_id.get(id).copied()
    }

    /// Keeps only the contracts `book` names: a passed expiry's options and
    /// a rolled future are dropped.
    pub fn keep_named(&mut self, book: &IdBook) {
        self.by_id.retain(|id, _| book.target(id).is_some());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::book::testing::engine_answer;
    use time::{Month, Time};

    fn at(day: u8, h: u8, m: u8) -> IstDateTime {
        IstDateTime::new(
            Date::from_calendar_date(2026, Month::December, day).expect("day"),
            Time::from_hms(h, m, 0).expect("time"),
        )
    }

    fn id(text: &str) -> InstrumentId {
        text.parse().expect("id")
    }

    #[::core::prelude::v1::test]
    fn the_first_figure_of_the_day_is_kept() {
        let mut kept = OiBaselines::default();
        assert_eq!(kept.of(&id("NFO:50110")), None);
        kept.note(&id("NFO:50110"), 650_000, at(18, 9, 0));
        kept.note(&id("NFO:50110"), 700_000, at(18, 11, 0));
        let first = kept.of(&id("NFO:50110")).expect("kept");
        assert_eq!(
            (first.open_interest, first.taken_at),
            (650_000, at(18, 9, 0))
        );
        assert!(!first.after_open());
        // Each contract has its own.
        kept.note(&id("NFO:50111"), 325_000, at(18, 11, 0));
        assert!(kept.of(&id("NFO:50111")).expect("kept").after_open());
        // A figure from a day already past changes nothing.
        kept.note(&id("NFO:50112"), 1, at(17, 15, 0));
        assert_eq!(kept.of(&id("NFO:50112")), None);
        assert_eq!(kept.of(&id("NFO:50110")), Some(first));
    }

    #[::core::prelude::v1::test]
    fn a_new_day_drops_the_day_before() {
        let mut kept = OiBaselines::default();
        kept.note(&id("NFO:50110"), 650_000, at(18, 9, 0));
        kept.note(&id("NFO:50111"), 325_000, at(18, 9, 0));
        kept.note(&id("NFO:50110"), 715_000, at(19, 8, 59));
        let today = kept.of(&id("NFO:50110")).expect("kept");
        assert_eq!(
            (today.open_interest, today.taken_at),
            (715_000, at(19, 8, 59))
        );
        assert_eq!(kept.of(&id("NFO:50111")), None);
    }

    #[::core::prelude::v1::test]
    fn only_the_contracts_the_book_names_stay() {
        let mut kept = OiBaselines::default();
        kept.note(&id("NFO:50110"), 650_000, at(18, 9, 0));
        kept.note(&id("NFO:77777"), 325_000, at(18, 9, 0));
        kept.keep_named(&IdBook::from_engine(&engine_answer()));
        assert!(kept.of(&id("NFO:50110")).is_some());
        assert_eq!(kept.of(&id("NFO:77777")), None);
    }
}
