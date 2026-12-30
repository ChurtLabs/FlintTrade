//! What a company's action means for someone who may buy its share, or who
//! holds some: until when to buy, and what the shares held get.

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_view::company::CompanyEvent;
use flinttrade_view::dates::{Calendar, DatedEvent};
use time::{Date, macros::time};

/// Whether the share can still be bought for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Buy {
    /// Until the end of this day.
    By(Date),
    /// Today is the last day.
    Today,
    /// No longer.
    Late,
    /// Before the ex-day; which day is the last is not known.
    Before,
}

/// Until when to buy at `now` for `event`.
#[must_use]
pub fn buy(event: &DatedEvent, now: IstDateTime) -> Buy {
    let closed = now.time() >= time!(15:30);
    let today = now.date();
    match (event.last_day(), event.event.on()) {
        (Some(last), _) if last < today || (last == today && closed) => Buy::Late,
        (Some(last), _) if last == today => Buy::Today,
        (Some(last), _) => Buy::By(last),
        (None, Some(ex)) if ex <= today => Buy::Late,
        (None, _) => Buy::Before,
    }
}

/// What shares held get.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gets {
    /// Rupees, before tax.
    Cash(Decimal),
    /// They become this many, and a part of a share over is paid out.
    Shares(Decimal),
}

/// What `held` shares get from `event`; `None` when NSE's words don't say.
#[must_use]
pub fn gets(event: &CompanyEvent, held: u64) -> Option<Gets> {
    let held = Decimal::from(held);
    if let Some(change) = &event.shares {
        return (held * change.after)
            .checked_div(change.before)
            .map(|after| Gets::Shares(after.floor()));
    }
    event.pays.map(|pays| Gets::Cash(pays * held))
}

/// The events of `calendar` for the shares of `mine`, or of every company:
/// its actions, or its results days.
#[must_use]
pub fn chosen<'a>(
    calendar: &'a Calendar,
    results: bool,
    mine: Option<&BTreeSet<String>>,
) -> Vec<&'a DatedEvent> {
    calendar
        .events
        .iter()
        .filter(|row| (row.event.kind == "meeting") == results)
        .filter(|row| mine.is_none_or(|mine| mine.contains(&row.symbol)))
        .collect()
}

/// The codes of the shares held and watched.
#[must_use]
pub fn mine(
    held: &BTreeMap<String, u64>,
    watched: impl IntoIterator<Item = String>,
) -> BTreeSet<String> {
    held.keys().cloned().chain(watched).collect()
}

#[cfg(test)]
mod tests {
    use flinttrade_view::company::ShareChange;
    use time::macros::date;

    use super::*;

    fn event(symbol: &str, kind: &str, day: &str, buy_by: Option<&str>) -> DatedEvent {
        DatedEvent {
            symbol: symbol.into(),
            buy_by: buy_by.map(Into::into),
            event: CompanyEvent {
                kind: kind.into(),
                day: Some(day.into()),
                ..CompanyEvent::default()
            },
        }
    }

    #[test]
    fn a_share_is_bought_until_the_close_of_the_last_day() {
        let event = event("IOC", "action", "2026-12-31", Some("2026-12-30"));
        let at = |day, time| buy(&event, IstDateTime::new(day, time));
        assert_eq!(
            at(date!(2026 - 12 - 29), time!(16:00)),
            Buy::By(date!(2026 - 12 - 30))
        );
        assert_eq!(at(date!(2026 - 12 - 30), time!(15:29)), Buy::Today);
        assert_eq!(at(date!(2026 - 12 - 30), time!(15:30)), Buy::Late);
        assert_eq!(at(date!(2026 - 12 - 31), time!(9:20)), Buy::Late);
    }

    #[test]
    fn with_no_last_day_only_the_ex_day_is_named() {
        let event = event("IOC", "action", "2027-01-04", None);
        let at = |day| buy(&event, IstDateTime::new(day, time!(10:00)));
        assert_eq!(at(date!(2026 - 12 - 30)), Buy::Before);
        assert_eq!(at(date!(2027 - 1 - 4)), Buy::Late);
    }

    #[test]
    fn shares_held_get_cash_or_more_shares() {
        let mut event = CompanyEvent {
            pays: Some(Decimal::new(85, 1)),
            ..CompanyEvent::default()
        };
        assert_eq!(gets(&event, 100), Some(Gets::Cash(Decimal::from(850))));
        // Two become five: 101 become 252 and half a share.
        event.shares = Some(ShareChange {
            before: Decimal::TWO,
            after: Decimal::from(5),
        });
        assert_eq!(gets(&event, 101), Some(Gets::Shares(Decimal::from(252))));
        event.shares = Some(ShareChange {
            before: Decimal::ZERO,
            after: Decimal::ONE,
        });
        assert_eq!(gets(&event, 1), None);
        assert_eq!(gets(&CompanyEvent::default(), 1), None);
    }

    #[test]
    fn only_the_shares_asked_for_are_listed() {
        let calendar = Calendar {
            events: vec![
                event("IOC", "action", "2026-12-31", None),
                event("BEL", "action", "2026-12-31", None),
                event("BEL", "meeting", "2027-01-20", None),
            ],
            missing: Vec::new(),
        };
        let held = BTreeMap::from([("BEL".to_owned(), 10)]);
        let mine = mine(&held, ["TCS".to_owned()]);
        let codes = |results, mine| -> Vec<_> {
            chosen(&calendar, results, mine)
                .iter()
                .map(|row| row.symbol.as_str())
                .collect()
        };
        assert_eq!(codes(false, None), ["IOC", "BEL"]);
        assert_eq!(codes(false, Some(&mine)), ["BEL"]);
        assert_eq!(codes(true, Some(&mine)), ["BEL"]);
    }
}
