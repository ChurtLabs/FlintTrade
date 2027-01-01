//! The days of rate decisions, the budget and the figures that move the whole
//! market, for the morning brief.
//!
//! Nobody sells or gives these as one list, so this is FlintTrade's own, read
//! from the pages of those who decide or publish. A day after [`KNOWN`] ends
//! still has what is listed for it, and the brief says that the list does not
//! reach it. To carry it on, read each source again and move the end.
//!
//! Read on 1 January 2027:
//!
//! - the Reserve Bank of India's resolution of 4 December 2026, which names
//!   the next meeting; its decision is read out at 10:00;
//! - the Ministry of Statistics' advance release calendar for 2026-27. It
//!   names days, which it may move, and no hours. Consumer prices come out at
//!   16:00;
//! - the Federal Reserve's calendar of meetings, as changed on 12 November
//!   2026. Its October meeting decides no rate. Decisions come at 14:00 in
//!   Washington;
//! - the US Bureau of Labor Statistics' schedule for 2027, at 08:30 there.
//!
//! The day of the Union Budget had not been announced. It is listed on its
//! usual day, and its title says so.

use std::ops::RangeInclusive;

use flinttrade_agent::forms::Risk;
use flinttrade_agent::read::Event;
use flinttrade_core::ist::IstDateTime;
use time::macros::{date, time};
use time::{Date, Time, Weekday};

/// The days all of the lists cover. India's two end with its financial year.
const KNOWN: RangeInclusive<Date> = date!(2027 - 01 - 01)..=date!(2027 - 03 - 31);

/// What happens on a trading day: when, if the hour is known, how much it
/// moves prices, and what it is.
const IN_THE_DAY: &[(Date, Option<Time>, Risk, &str)] = &[
    (
        date!(2027 - 01 - 07),
        None,
        Risk::Raised,
        "India's first estimate of this year's growth (GDP)",
    ),
    (
        date!(2027 - 02 - 01),
        None,
        Risk::High,
        "Union Budget, if it keeps its usual day",
    ),
    (
        date!(2027 - 02 - 05),
        Some(time!(10:00)),
        Risk::High,
        "Reserve Bank of India's rate decision",
    ),
    (
        date!(2027 - 02 - 26),
        None,
        Risk::Raised,
        "India's growth (GDP) for October to December",
    ),
];

/// What comes out once India's market has closed, by the Indian or US day it
/// comes out on. It moves prices when the market next opens.
const AFTER_THE_CLOSE: &[(&str, &[Date])] = &[
    (
        "India's consumer prices (CPI)",
        &[
            date!(2027 - 01 - 12),
            date!(2027 - 02 - 12),
            date!(2027 - 03 - 12),
        ],
    ),
    (
        "US rate decision",
        &[
            date!(2027 - 01 - 27),
            date!(2027 - 03 - 17),
            date!(2027 - 04 - 28),
            date!(2027 - 06 - 09),
            date!(2027 - 07 - 28),
            date!(2027 - 09 - 15),
            date!(2027 - 11 - 17),
        ],
    ),
    (
        "US consumer prices (CPI)",
        &[
            date!(2027 - 01 - 13),
            date!(2027 - 02 - 11),
            date!(2027 - 03 - 10),
            date!(2027 - 04 - 13),
            date!(2027 - 05 - 12),
            date!(2027 - 06 - 10),
            date!(2027 - 07 - 14),
            date!(2027 - 08 - 11),
            date!(2027 - 09 - 14),
            date!(2027 - 10 - 14),
            date!(2027 - 11 - 10),
            date!(2027 - 12 - 10),
        ],
    ),
    (
        "US jobs report",
        &[
            date!(2027 - 01 - 08),
            date!(2027 - 02 - 05),
            date!(2027 - 03 - 05),
            date!(2027 - 04 - 02),
            date!(2027 - 05 - 07),
            date!(2027 - 06 - 04),
            date!(2027 - 07 - 02),
            date!(2027 - 08 - 06),
            date!(2027 - 09 - 03),
            date!(2027 - 10 - 08),
            date!(2027 - 11 - 05),
            date!(2027 - 12 - 03),
        ],
    ),
];

/// Whether the whole list reaches `day`.
pub(crate) fn is_known(day: Date) -> bool {
    KNOWN.contains(&day)
}

/// What is listed for `day`, for the whole market.
pub(crate) fn on(day: Date) -> Vec<Event> {
    let event = |at, risk, title| Event {
        id: String::new(),
        known_at: IstDateTime::new(day, Time::MIDNIGHT),
        at,
        symbols: Vec::new(),
        risk,
        title,
    };
    let in_the_day = IN_THE_DAY
        .iter()
        .filter(|(on, ..)| *on == day)
        .map(|&(_, at, risk, title)| event(at, risk, title.to_owned()));
    let since_the_close = AFTER_THE_CLOSE.iter().flat_map(|(title, days)| {
        days.iter()
            .filter(|&&out| next_weekday(out) == Some(day))
            .map(move |out| format!("{title}, out since the last close ({out})"))
    });
    let since_the_close = since_the_close.map(|title| event(None, Risk::Raised, title));
    in_the_day.chain(since_the_close).collect()
}

/// The first weekday after `day`. The brief knows no holidays.
fn next_weekday(day: Date) -> Option<Date> {
    let ahead = match day.weekday() {
        Weekday::Friday => 3,
        Weekday::Saturday => 2,
        _ => 1,
    };
    day.checked_add(time::Duration::days(ahead))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(day: Date) -> Vec<(Option<Time>, Risk, String)> {
        on(day)
            .into_iter()
            .map(|event| {
                assert!(event.symbols.is_empty());
                (event.at, event.risk, event.title)
            })
            .collect()
    }

    #[test]
    fn a_rate_decision_has_its_hour_and_the_budget_takes_the_day() {
        assert_eq!(
            told(date!(2027 - 02 - 05)),
            [(
                Some(time!(10:00)),
                Risk::High,
                "Reserve Bank of India's rate decision".to_owned()
            )]
        );
        let budget = told(date!(2027 - 02 - 01));
        assert_eq!((budget[0].0, budget[0].1), (None, Risk::High));
    }

    #[test]
    fn what_comes_after_the_close_counts_when_the_market_next_opens() {
        // A Wednesday night in Washington, and a Friday evening.
        let title = |of: &str, day: &str| format!("{of}, out since the last close ({day})");
        assert!(told(date!(2027 - 01 - 27)).is_empty());
        assert_eq!(
            told(date!(2027 - 01 - 28)),
            [(None, Risk::Raised, title("US rate decision", "2027-01-27"))]
        );
        assert!(told(date!(2027 - 01 - 09)).is_empty());
        assert_eq!(
            told(date!(2027 - 01 - 11)),
            [(None, Risk::Raised, title("US jobs report", "2027-01-08"))]
        );
        assert!(told(date!(2027 - 01 - 12)).is_empty());
    }

    #[test]
    fn a_day_past_the_list_keeps_what_it_has_and_is_not_called_known() {
        assert!(is_known(date!(2027 - 03 - 31)));
        assert!(!is_known(date!(2027 - 04 - 01)));
        assert!(!is_known(date!(2026 - 12 - 31)));
        assert_eq!(told(date!(2027 - 04 - 29)).len(), 1);
    }

    #[test]
    fn every_day_listed_is_a_weekday_in_order() {
        let weekday = |day: Date| !matches!(day.weekday(), Weekday::Saturday | Weekday::Sunday);
        assert!(IN_THE_DAY.iter().all(|of| weekday(of.0)));
        for (title, days) in AFTER_THE_CLOSE {
            assert!(days.iter().all(|&day| weekday(day)), "{title}");
            assert!(days.is_sorted(), "{title}");
        }
    }
}
