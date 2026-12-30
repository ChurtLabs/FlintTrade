//! How much a price has swung over spans of days, against how much it swung
//! over every span of that length before: the "cone" that option prices are
//! held against.
//!
//! A swing is the standard deviation of the daily moves, made yearly by the
//! square root of [`YEAR_DAYS`], in percent.

use super::{Close, deviation, part_way};

/// Trading days in a year.
pub const YEAR_DAYS: f64 = 252.0;
/// The spans looked at, in trading days.
pub const SPANS: [usize; 6] = [5, 10, 21, 42, 63, 126];

/// The swings over every span of one length.
#[derive(Debug, Clone, PartialEq)]
pub struct Swings {
    /// The span, in trading days.
    pub days: usize,
    /// The span that ends today.
    pub now: f64,
    /// Every one of them, the smallest first.
    pub sorted: Vec<f64>,
}

impl Swings {
    /// The swing that `part` of the spans stayed under.
    #[must_use]
    pub fn at(&self, part: f64) -> f64 {
        part_way(&self.sorted, part).unwrap_or(self.now)
    }

    /// The part of the spans that swung less than `yearly` percent.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn under(&self, yearly: f64) -> f64 {
        let under = self.sorted.partition_point(|swing| *swing < yearly);
        under as f64 / self.sorted.len().max(1) as f64
    }
}

/// The swings over each of [`SPANS`], leaving out a span that fits in the
/// days read fewer than three times over.
#[must_use]
pub fn swings(closes: &[Close]) -> Vec<Swings> {
    let moves: Vec<f64> = closes
        .windows(2)
        .filter(|two| two[0].price > 0.0 && two[1].price > 0.0)
        .map(|two| (two[1].price / two[0].price).ln())
        .collect();
    SPANS
        .into_iter()
        .filter(|days| moves.len() >= days * 3)
        .filter_map(|days| {
            let mut all: Vec<f64> = moves
                .windows(days)
                .map(|span| deviation(span).unwrap_or(0.0) * YEAR_DAYS.sqrt() * 100.0)
                .collect();
            let now = *all.last()?;
            all.sort_by(f64::total_cmp);
            Some(Swings {
                days,
                now,
                sorted: all,
            })
        })
        .collect()
}

/// The span nearest to `trading_days`.
#[must_use]
pub fn nearest(swings: &[Swings], trading_days: usize) -> Option<&Swings> {
    swings
        .iter()
        .min_by_key(|span| span.days.abs_diff(trading_days))
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::Duration;
    use time::macros::date;

    #[test]
    fn a_wild_end_stands_at_the_top_of_its_cone() {
        let mut price = 100.0;
        let closes: Vec<Close> = (0..200_i64)
            .map(|n| {
                let step = if n < 190 { 0.01 } else { 0.04 };
                price *= if n % 2 == 0 { 1.0 + step } else { 1.0 - step };
                Close {
                    day: date!(2026 - 01 - 01) + Duration::days(n),
                    price,
                }
            })
            .collect();
        let cone = swings(&closes);
        let days: Vec<usize> = cone.iter().map(|span| span.days).collect();
        assert_eq!(days, [5, 10, 21, 42, 63], "126 does not fit three times");
        let week = &cone[0];
        assert!(week.now > 60.0 && week.at(0.5) < 20.0, "{week:?}");
        assert!(week.under(week.now) > 0.9);
        assert!(week.at(0.0) <= week.at(0.25) && week.at(0.25) <= week.at(1.0));
        assert_eq!(nearest(&cone, 25).map(|span| span.days), Some(21));
        assert!(swings(&closes[..10]).is_empty());
    }
}
