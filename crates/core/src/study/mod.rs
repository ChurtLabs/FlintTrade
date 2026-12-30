//! What a price's past days say, for the screens that study one: months and
//! weekdays ([`season`]), two shares beside each other ([`pair`]), sectors
//! against the market ([`rotation`]) and how much a price swings
//! ([`swings`]).
//!
//! Each takes daily closes, oldest first, already adjusted for splits and
//! bonuses, and answers `None` or leaves a part out rather than make a figure
//! of too few days. They describe the past; none says what comes next. The
//! figures are ratios and spreads, not money, so they are `f64`.

pub mod pair;
pub mod rotation;
pub mod season;
pub mod swings;

use time::Date;

/// One day's close.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Close {
    /// The day.
    pub day: Date,
    /// Its closing price, above zero.
    pub price: f64,
}

/// The mean of `values`; `None` for none.
#[allow(clippy::cast_precision_loss)]
fn mean(values: &[f64]) -> Option<f64> {
    (!values.is_empty()).then(|| values.iter().sum::<f64>() / values.len() as f64)
}

/// How far `values` stand from their mean, as a sample's standard deviation;
/// `None` for fewer than two, or when they do not move.
#[allow(clippy::cast_precision_loss)]
fn deviation(values: &[f64]) -> Option<f64> {
    let mean = mean(values).filter(|_| values.len() > 1)?;
    let squares: f64 = values.iter().map(|v| (v - mean).powi(2)).sum();
    let deviation = (squares / (values.len() - 1) as f64).sqrt();
    (deviation > f64::EPSILON * mean.abs().max(1.0)).then_some(deviation)
}

/// The value `part` of the way through `sorted`, between its two neighbours
/// where it falls between them; `None` for none.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn part_way(sorted: &[f64], part: f64) -> Option<f64> {
    let last = sorted.len().checked_sub(1)?;
    let at = part.clamp(0.0, 1.0) * last as f64;
    let below = at.floor() as usize;
    let above = (below + 1).min(last);
    Some(sorted[below] + (sorted[above] - sorted[below]) * (at - at.floor()))
}

/// The days on which both `one` and `other` closed.
fn together(one: &[Close], other: &[Close]) -> Vec<(Date, f64, f64)> {
    let mut others = other.iter().peekable();
    let mut both = Vec::new();
    for close in one {
        while others.next_if(|o| o.day < close.day).is_some() {}
        if let Some(o) = others.next_if(|o| o.day == close.day)
            && close.price > 0.0
            && o.price > 0.0
        {
            both.push((close.day, close.price, o.price));
        }
    }
    both
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_middle_falls_between_two() {
        assert_eq!(part_way(&[1.0, 2.0, 4.0, 5.0], 0.5), Some(3.0));
        assert_eq!(part_way(&[7.0], 0.9), Some(7.0));
        assert_eq!(part_way(&[], 0.5), None);
        assert_eq!(deviation(&[3.0, 3.0, 3.0]), None, "nothing moved");
    }

    #[test]
    fn only_days_both_closed_count() {
        let close = |day: u8, price: f64| Close {
            day: Date::from_calendar_date(2026, time::Month::January, day).expect("day"),
            price,
        };
        let one = [close(1, 10.0), close(2, 11.0), close(5, 12.0)];
        let other = [close(2, 5.0), close(3, 6.0), close(5, 7.0), close(6, 8.0)];
        let both: Vec<_> = together(&one, &other)
            .iter()
            .map(|(day, a, b)| (day.day(), *a, *b))
            .collect();
        assert_eq!(both, [(2, 11.0, 5.0), (5, 12.0, 7.0)]);
    }
}
