//! Which sectors lead the market and which fall behind, week by week.
//!
//! A sector's strength is its price over the market's, smoothed over ten
//! weeks and measured against its own past year: 100 is its usual, and each
//! point one standard deviation. Its pace is how that strength changes,
//! smoothed over five weeks and measured the same way. The old screener's
//! figures are the same, except that these leave out the weeks without a full
//! year behind them.

use time::Date;

use super::{Close, deviation, mean, together};

/// The weeks each figure is measured against.
const YEAR: usize = 52;
/// The weeks strength and pace are smoothed over.
const STRENGTH_SPAN: f64 = 10.0;
const PACE_SPAN: f64 = 5.0;

/// The days of closes a tail of `weeks` needs, with some to spare.
#[must_use]
pub fn days_for(weeks: u16) -> i64 {
    (i64::from(weeks) + 2 * 52 + 8) * 7
}

/// Where a sector stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    /// Strong, and getting stronger.
    Leading,
    /// Strong, and losing it.
    Weakening,
    /// Weak, and gaining.
    Improving,
    /// Weak, and getting weaker.
    Lagging,
}

/// One week of a sector.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    /// The week's last day read.
    pub day: Date,
    /// Against the market, 100 the usual of the year.
    pub strength: f64,
    /// How that changes, 100 the usual of the year.
    pub pace: f64,
}

impl Point {
    /// Where it stands.
    #[must_use]
    pub fn place(&self) -> Place {
        match (self.strength >= 100.0, self.pace >= 100.0) {
            (true, true) => Place::Leading,
            (true, false) => Place::Weakening,
            (false, true) => Place::Improving,
            (false, false) => Place::Lagging,
        }
    }
}

fn smooth(values: &[f64], span: f64) -> Vec<f64> {
    let new = 2.0 / (span + 1.0);
    let mut last = None;
    values
        .iter()
        .map(|value| {
            let now = last.map_or(*value, |last: f64| new * value + (1.0 - new) * last);
            last = Some(now);
            now
        })
        .collect()
}

/// Each value from the first with a full year behind it, against that year.
fn against_a_year(values: &[f64]) -> Vec<f64> {
    values
        .windows(YEAR)
        .map(|year| {
            let now = year[YEAR - 1];
            let from = mean(year).unwrap_or(now);
            100.0 + deviation(year).map_or(0.0, |usual| (now - from) / usual)
        })
        .collect()
}

/// The last `weeks` weeks of `sector` against `market`, oldest first; empty
/// when there are not enough before them. The week still running counts as it
/// stands.
#[must_use]
pub fn tail(sector: &[Close], market: &[Close], weeks: usize) -> Vec<Point> {
    let mut ends: Vec<(Date, f64)> = Vec::new();
    for (day, price, against) in together(sector, market) {
        let week = day.monday_based_week_start();
        match ends.last_mut() {
            Some(end) if end.0.monday_based_week_start() == week => *end = (day, price / against),
            _ => ends.push((day, price / against)),
        }
    }
    let against: Vec<f64> = ends.iter().map(|(_, against)| *against).collect();
    let strength = against_a_year(&smooth(&against, STRENGTH_SPAN));
    let changes: Vec<f64> = strength.windows(2).map(|two| two[1] - two[0]).collect();
    let pace = against_a_year(&smooth(&changes, PACE_SPAN));
    let mut points: Vec<Point> = ends
        .iter()
        .rev()
        .zip(strength.iter().rev())
        .zip(pace.iter().rev())
        .take(weeks)
        .map(|(((day, _), strength), pace)| Point {
            day: *day,
            strength: *strength,
            pace: *pace,
        })
        .collect();
    points.reverse();
    points
}

trait WeekStart {
    fn monday_based_week_start(self) -> Date;
}

impl WeekStart for Date {
    fn monday_based_week_start(self) -> Date {
        self.saturating_sub(time::Duration::days(i64::from(
            self.weekday().number_days_from_monday(),
        )))
    }
}

#[cfg(test)]
#[allow(clippy::cast_precision_loss)]
mod tests {
    use super::*;
    use time::Duration;
    use time::macros::date;

    fn weekly(weeks: i64, price: impl Fn(f64) -> f64) -> Vec<Close> {
        (0..weeks)
            .map(|n| Close {
                day: date!(2023 - 01 - 06) + Duration::weeks(n),
                price: price(n as f64),
            })
            .collect()
    }

    #[test]
    fn a_sector_that_pulls_away_leads_and_one_that_falls_behind_lags() {
        let flat = weekly(160, |_| 100.0);
        // It is held against its own year, so what counts is a lead just made.
        let late = |sign: f64| {
            move |n: f64| 100.0 + (n * 0.9).sin() * 2.0 + sign * (n - 152.0).max(0.0) * 0.8
        };
        let up = tail(&weekly(160, late(1.0)), &flat, 8);
        let down = tail(&weekly(160, late(-1.0)), &flat, 8);
        assert_eq!((up.len(), down.len()), (8, 8));
        assert_eq!(up[7].place(), Place::Leading);
        assert_eq!(down[7].place(), Place::Lagging);
        assert!(up[7].day > up[0].day);
        // One that stops falling behind improves before it leads.
        let turned = |n: f64| 100.0 + (n * 0.12).cos() * 5.0;
        let places: Vec<Place> = tail(&weekly(200, turned), &flat, 52)
            .iter()
            .map(Point::place)
            .collect();
        for place in [
            Place::Leading,
            Place::Weakening,
            Place::Improving,
            Place::Lagging,
        ] {
            assert!(places.contains(&place), "{place:?}");
        }
    }

    #[test]
    fn weeks_without_two_years_behind_them_are_left_out() {
        let flat = weekly(200, |_| 100.0);
        let sector = weekly(200, |n| 100.0 + (n * 0.3).sin());
        assert!(tail(&sector[..103], &flat, 8).is_empty());
        assert_eq!(tail(&sector[..106], &flat, 8).len(), 3);
        // Several days of one week make one point.
        let daily: Vec<Close> = (0..5)
            .map(|n| Close {
                day: date!(2026 - 01 - 05) + Duration::days(n),
                price: 1.0,
            })
            .collect();
        assert!(tail(&daily, &daily, 8).is_empty());
        assert_eq!(days_for(8), 840);
    }
}
