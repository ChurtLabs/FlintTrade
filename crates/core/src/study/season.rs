//! How a price did in each month of the year and on each weekday, over the
//! years read.
//!
//! A month's change is from the last close of the month before to its own
//! last close. The month still running is left out, and so is the first one
//! read, whose start is not known.

use time::{Date, Month, Weekday};

use super::{Close, part_way};

/// How a price did over one kind of span, a month or a weekday.
#[derive(Debug, Clone, PartialEq)]
pub struct Season {
    /// Each time it came: the day it ended, and the change in percent, oldest
    /// first.
    pub times: Vec<(Date, f64)>,
    /// The middle change, percent.
    pub middle: f64,
}

impl Season {
    fn of(times: Vec<(Date, f64)>) -> Option<Self> {
        let mut sorted: Vec<f64> = times.iter().map(|(_, change)| *change).collect();
        sorted.sort_by(f64::total_cmp);
        let middle = part_way(&sorted, 0.5)?;
        Some(Self { times, middle })
    }

    /// How many times it rose.
    #[must_use]
    pub fn rose(&self) -> usize {
        self.times
            .iter()
            .filter(|(_, change)| *change > 0.0)
            .count()
    }

    /// The largest rise, or the smallest fall.
    #[must_use]
    pub fn best(&self) -> Option<(Date, f64)> {
        let most = |one: &&(Date, f64), other: &&(Date, f64)| one.1.total_cmp(&other.1);
        self.times.iter().max_by(most).copied()
    }

    /// The largest fall, or the smallest rise.
    #[must_use]
    pub fn worst(&self) -> Option<(Date, f64)> {
        let least = |one: &&(Date, f64), other: &&(Date, f64)| one.1.total_cmp(&other.1);
        self.times.iter().min_by(least).copied()
    }
}

fn change(from: f64, to: f64) -> Option<f64> {
    (from > 0.0 && to > 0.0).then_some((to / from - 1.0) * 100.0)
}

/// January to December; `None` for a month never seen whole. `today` tells
/// whether the last month read is over.
#[must_use]
pub fn months(closes: &[Close], today: Date) -> [Option<Season>; 12] {
    let of = |day: Date| (day.year(), day.month());
    let mut ends: Vec<Close> = Vec::new();
    for close in closes {
        match ends.last_mut() {
            Some(end) if of(end.day) == of(close.day) => *end = *close,
            _ => ends.push(*close),
        }
    }
    let mut months: [Vec<(Date, f64)>; 12] = Default::default();
    for two in ends.windows(2) {
        let [before, end] = two else { continue };
        // A gap of a month would be counted into the next.
        let next = before.day.month().next();
        let follows = end.day.month() == next
            && end.day.year() == before.day.year() + i32::from(next == Month::January);
        if follows
            && of(end.day) != of(today)
            && let Some(change) = change(before.price, end.price)
        {
            months[usize::from(u8::from(end.day.month())) - 1].push((end.day, change));
        }
    }
    months.map(Season::of)
}

/// Monday to Friday: each day's change from the close before it. Special
/// sessions at the weekend are left out, but Monday counts from them.
#[must_use]
pub fn weekdays(closes: &[Close]) -> [Option<Season>; 5] {
    let mut days: [Vec<(Date, f64)>; 5] = Default::default();
    for two in closes.windows(2) {
        let [before, close] = two else { continue };
        let weekday = close.day.weekday();
        if !matches!(weekday, Weekday::Saturday | Weekday::Sunday)
            && let Some(change) = change(before.price, close.price)
        {
            days[usize::from(weekday.number_days_from_monday())].push((close.day, change));
        }
    }
    days.map(Season::of)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    fn close(day: Date, price: f64) -> Close {
        Close { day, price }
    }

    #[test]
    fn a_month_runs_from_the_close_before_it() {
        let closes = [
            close(date!(2024 - 12 - 31), 100.0),
            close(date!(2025 - 01 - 10), 150.0),
            close(date!(2025 - 01 - 31), 110.0),
            close(date!(2025 - 12 - 31), 200.0),
            close(date!(2026 - 01 - 30), 190.0),
            close(date!(2026 - 02 - 27), 209.0),
            close(date!(2026 - 03 - 02), 100.0),
        ];
        let months = months(&closes, date!(2026 - 03 - 02));
        let january = months[0].as_ref().expect("january");
        assert_eq!(january.times.len(), 2);
        assert!((january.times[0].1 - 10.0).abs() < 1e-9);
        assert!((january.middle - 2.5).abs() < 1e-9);
        assert_eq!(january.rose(), 1);
        assert_eq!(january.worst().expect("worst").0, date!(2026 - 01 - 30));
        assert!((months[1].as_ref().expect("february").middle - 10.0).abs() < 1e-9);
        assert!(months[2].is_none(), "march is still running");
        assert!(months[11].is_none(), "eleven months were missing before it");
        // Once it is over, it counts.
        let later = super::months(&closes, date!(2026 - 04 - 01));
        assert!(later[2].is_some());
    }

    #[test]
    fn a_weekday_is_its_own_day() {
        let closes = [
            close(date!(2026 - 01 - 02), 100.0),
            close(date!(2026 - 01 - 05), 102.0),
            close(date!(2026 - 01 - 06), 102.0),
            close(date!(2026 - 01 - 10), 104.0),
            close(date!(2026 - 01 - 12), 52.0),
        ];
        let days = weekdays(&closes);
        let monday = days[0].as_ref().expect("monday");
        assert_eq!((monday.times.len(), monday.rose()), (2, 1));
        assert!((monday.worst().expect("worst").1 + 50.0).abs() < 1e-9);
        assert_eq!(days[1].as_ref().expect("tuesday").rose(), 0);
        assert!(days[4].is_none(), "the first close has none before it");
    }
}
