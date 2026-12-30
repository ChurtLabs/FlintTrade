//! How far a share moved when its company sent its results in, and how far
//! its options are priced to move.
//!
//! NSE names the day results came, not the hour: results sent in after the
//! close move the next day's price, so each move is given for that day, for
//! the next, and for both together.

use flinttrade_core::Decimal;
use flinttrade_view::company::CompanyEvents;
use flinttrade_view::engine::PastCandle;
use time::{Date, Duration, Month};

use crate::chain_view::{ChainView, SideCell};

/// The seasons of results looked for.
pub const SEASONS: usize = 4;

/// The most days the engine reads at once.
const AT_ONCE: i64 = 31;

/// Some days in which a quarter's results come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stretch {
    /// The day the quarter ended.
    pub quarter: Date,
    /// The first day of these.
    pub from: Date,
    /// The last one.
    pub to: Date,
}

/// The days in which the last quarters' results came, the newest quarter
/// first, each quarter's own days in order, and none after `today`. A
/// listed company has 45 days for a quarter's results, and 60 for a year's.
#[must_use]
pub fn stretches(today: Date) -> Vec<Stretch> {
    let mut all = Vec::new();
    // One more than wanted: the newest may not have come yet.
    for back in 0..=SEASONS {
        let Some(quarter) = quarter_end(today, back) else {
            break;
        };
        let given = if quarter.month() == Month::March {
            60
        } else {
            45
        };
        let last = quarter.saturating_add(Duration::days(given)).min(today);
        let mut from = quarter.saturating_add(Duration::days(1));
        while from <= last {
            let to = from.saturating_add(Duration::days(AT_ONCE - 1)).min(last);
            all.push(Stretch { quarter, from, to });
            from = to.saturating_add(Duration::days(1));
        }
    }
    all
}

/// The end of the quarter `back` before the last one that ended by `today`.
fn quarter_end(today: Date, back: usize) -> Option<Date> {
    let quarters = i32::try_from(back).ok()?;
    let this = today.year() * 4 + i32::from((u8::from(today.month()) - 1) / 3);
    let next = this - quarters;
    let month = u8::try_from(next.rem_euclid(4) * 3 + 1).ok()?;
    Date::from_calendar_date(next.div_euclid(4), Month::try_from(month).ok()?, 1)
        .ok()?
        .previous_day()
}

/// The first day in `read` on which the company sent results in.
#[must_use]
pub fn day_sent(read: &CompanyEvents) -> Option<Date> {
    read.events
        .iter()
        .filter(|event| event.kind == "results")
        .filter_map(flinttrade_view::company::CompanyEvent::on)
        .min()
}

/// How far the price went around one day of results, as parts of the close
/// before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Move {
    /// The day.
    pub day: Date,
    /// From the close before it to its own.
    pub that_day: Decimal,
    /// From there to the next close; `None` when that is still to come.
    pub next_day: Option<Decimal>,
    /// Over both.
    pub both: Decimal,
}

/// The move around `day` in daily `candles`, oldest first. With no trading
/// on it, the next day that had some stands for it. `None` when the days
/// around it were not read.
#[must_use]
pub fn around(candles: &[PastCandle], day: Date) -> Option<Move> {
    let at = candles.iter().position(|c| c.0.date() >= day)?;
    let close = |at: usize| candles.get(at).map(|c| c.4).filter(|c| *c > Decimal::ZERO);
    let (before, on) = (close(at.checked_sub(1)?)?, close(at)?);
    let next = close(at + 1);
    let part = |now: Decimal, then: Decimal| now / then - Decimal::ONE;
    Some(Move {
        day,
        that_day: part(on, before),
        next_day: next.map(|next| part(next, on)),
        both: part(next.unwrap_or(on), before),
    })
}

/// The middle one of how far `moves` went over both days, whichever way.
#[must_use]
pub fn usual(moves: &[Move]) -> Option<Decimal> {
    let mut sizes: Vec<Decimal> = moves.iter().map(|m| m.both.abs()).collect();
    sizes.sort_unstable();
    let middle = sizes.len() / 2;
    let upper = *sizes.get(middle)?;
    if sizes.len() % 2 == 1 {
        return Some(upper);
    }
    Some((sizes.get(middle.checked_sub(1)?)? + upper) / Decimal::TWO)
}

/// How far options are priced to move the share by the day they end: what
/// the call and the put at the money cost together, as a part of `spot`.
/// `None` without a price for both.
#[must_use]
pub fn priced(view: &ChainView, spot: Decimal) -> Option<Decimal> {
    let row = view.rows.get(view.atm_row()?)?;
    if spot <= Decimal::ZERO {
        return None;
    }
    Some((price(&row.call)? + price(&row.put)?) / spot)
}

/// Between the best bid and ask, else the last price.
fn price(side: &SideCell) -> Option<Decimal> {
    match (side.bid, side.ask) {
        (Some(bid), Some(ask)) if bid > Decimal::ZERO && ask >= bid => {
            Some((bid + ask) / Decimal::TWO)
        }
        _ => side.last.filter(|last| *last > Decimal::ZERO),
    }
}

/// The first of `expiries`, in order, that ends after results that come on
/// `results`: they may come after that day's close. The nearest with no
/// such day known. `None` when every one ends before.
#[must_use]
pub fn expiry_after(expiries: &[Date], results: Option<Date>) -> Option<Date> {
    expiries
        .iter()
        .copied()
        .find(|expiry| results.is_none_or(|day| *expiry > day))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_view::company::CompanyEvent;
    use time::macros::date;

    fn dec(text: &str) -> Decimal {
        text.parse().expect("number")
    }

    fn candle(day: Date, close: &str) -> PastCandle {
        let row = serde_json::json!([format!("{day}T09:00:00+05:30"), "1", "1", "1", close, 10, 0]);
        serde_json::from_value(row).expect("candle")
    }

    #[test]
    fn the_days_looked_at_are_those_results_come_in() {
        let all = stretches(date!(2026 - 12 - 30));
        // The quarter to September, then June, March, December, September.
        assert_eq!(
            all[0],
            Stretch {
                quarter: date!(2026 - 09 - 30),
                from: date!(2026 - 10 - 01),
                to: date!(2026 - 10 - 31),
            }
        );
        assert_eq!(all[1].to, date!(2026 - 11 - 14));
        let year = all
            .iter()
            .rfind(|s| s.quarter == date!(2026 - 03 - 31))
            .expect("the year's");
        assert_eq!(year.to, date!(2026 - 05 - 30));
        assert_eq!(all.last().expect("some").quarter, date!(2025 - 09 - 30));
        for s in &all {
            assert!((s.to - s.from).whole_days() < AT_ONCE && s.from <= s.to);
        }
    }

    #[test]
    fn nothing_after_today_is_asked_for() {
        let all = stretches(date!(2027 - 01 - 10));
        assert_eq!(all[0].quarter, date!(2026 - 12 - 31));
        assert_eq!(all[0].to, date!(2027 - 01 - 10));
        assert_eq!(all[1].quarter, date!(2026 - 09 - 30));
        // On a quarter's last day its results are still to come.
        assert_eq!(
            stretches(date!(2026 - 12 - 31))[0].quarter,
            date!(2026 - 09 - 30)
        );
    }

    #[test]
    fn a_move_covers_the_day_and_the_next_and_skips_holidays() {
        let candles = [
            candle(date!(2026 - 10 - 15), "100"),
            candle(date!(2026 - 10 - 16), "102"),
            candle(date!(2026 - 10 - 19), "96.9"),
        ];
        let friday = around(&candles, date!(2026 - 10 - 16)).expect("read");
        assert_eq!(friday.that_day, dec("0.02"));
        assert_eq!(friday.next_day, Some(dec("-0.05")));
        assert_eq!(friday.both, dec("-0.031"));
        // Told on a Saturday: Monday is the day, and Tuesday is to come.
        let saturday = around(&candles, date!(2026 - 10 - 17)).expect("read");
        assert_eq!(saturday.that_day, dec("-0.05"));
        assert_eq!(saturday.next_day, None);
        assert_eq!(saturday.both, dec("-0.05"));
        assert_eq!(around(&candles, date!(2026 - 10 - 15)), None);
        assert_eq!(around(&candles, date!(2026 - 10 - 20)), None);
    }

    #[test]
    fn the_usual_move_is_the_middle_one_either_way() {
        let of = |both: &str| Move {
            day: date!(2026 - 10 - 16),
            that_day: Decimal::ZERO,
            next_day: None,
            both: dec(both),
        };
        assert_eq!(usual(&[]), None);
        assert_eq!(
            usual(&[of("-0.09"), of("0.01"), of("0.03")]),
            Some(dec("0.03"))
        );
        assert_eq!(usual(&[of("-0.05"), of("0.01")]), Some(dec("0.03")));
    }

    #[test]
    fn options_must_end_after_the_results_are_out() {
        let ends = [date!(2027 - 01 - 26), date!(2027 - 02 - 23)];
        assert_eq!(expiry_after(&ends, None), Some(ends[0]));
        assert_eq!(
            expiry_after(&ends, Some(date!(2027 - 01 - 22))),
            Some(ends[0])
        );
        assert_eq!(expiry_after(&ends, Some(ends[0])), Some(ends[1]));
        assert_eq!(expiry_after(&ends, Some(ends[1])), None);
    }

    #[test]
    fn the_first_day_results_came_counts_and_a_meeting_does_not() {
        let event = |kind: &str, day: &str| CompanyEvent {
            kind: kind.into(),
            day: Some(day.into()),
            for_results: true,
            ..CompanyEvent::default()
        };
        let read = CompanyEvents {
            events: vec![
                event("meeting", "2026-10-10"),
                event("results", "2026-10-17"),
                event("results", "2026-10-16"),
            ],
            ..CompanyEvents::default()
        };
        assert_eq!(day_sent(&read), Some(date!(2026 - 10 - 16)));
    }
}
