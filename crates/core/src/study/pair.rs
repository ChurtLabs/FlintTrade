//! Two shares that move together, and how far apart they are now.
//!
//! The first is fitted to the second by least squares on the logarithms of
//! their prices, so the slope says how many rupees of the second stand
//! against each rupee of the first. The gap is what the fit leaves over, in
//! its own standard deviations. How soon a gap halves comes from how much of
//! it was left the day after.
//!
//! The gap is measured on the days the fit was made from, so it looks a
//! little steadier than it will prove to be.

use time::Date;

use super::{Close, deviation, mean, together};

/// The fewest days on which both closed.
pub const FEWEST_DAYS: usize = 60;

/// How two shares moved beside each other.
#[derive(Debug, Clone, PartialEq)]
pub struct Pair {
    /// How closely their daily moves agree, from -1 to 1.
    pub agree: f64,
    /// The rupees of the second against each rupee of the first.
    pub ratio: f64,
    /// Each day's gap in standard deviations, oldest first: above zero the
    /// first is dear beside the second.
    pub gaps: Vec<(Date, f64)>,
    /// The trading days in which half of a gap went; `None` when gaps did not
    /// close.
    pub halves_in: Option<f64>,
}

impl Pair {
    /// The gap on the last day.
    #[must_use]
    pub fn gap(&self) -> f64 {
        self.gaps.last().map_or(0.0, |(_, gap)| *gap)
    }
}

/// The slope and the level of the line through the points `(x, y)`.
fn line(x: &[f64], y: &[f64]) -> Option<(f64, f64)> {
    let (mean_x, mean_y) = (mean(x)?, mean(y)?);
    let spread: f64 = x.iter().map(|x| (x - mean_x).powi(2)).sum();
    let both: f64 = x
        .iter()
        .zip(y)
        .map(|(x, y)| (x - mean_x) * (y - mean_y))
        .sum();
    (spread > f64::EPSILON).then(|| {
        let slope = both / spread;
        (slope, mean_y - slope * mean_x)
    })
}

/// How closely `one` and `other` agree, from -1 to 1.
#[allow(clippy::cast_precision_loss)]
fn agreement(one: &[f64], other: &[f64]) -> Option<f64> {
    let (mean_one, mean_other) = (mean(one)?, mean(other)?);
    let scale = deviation(one)? * deviation(other)? * (one.len() - 1) as f64;
    let both: f64 = one
        .iter()
        .zip(other)
        .map(|(a, b)| (a - mean_one) * (b - mean_other))
        .sum();
    Some((both / scale).clamp(-1.0, 1.0))
}

/// How closely the daily moves of `one` and `other` agree, from -1 to 1;
/// `None` with fewer than [`FEWEST_DAYS`] days in common, or when one of them
/// did not move.
#[must_use]
pub fn agree(one: &[Close], other: &[Close]) -> Option<f64> {
    let both = together(one, other);
    if both.len() < FEWEST_DAYS {
        return None;
    }
    let first: Vec<f64> = both.iter().map(|(_, a, _)| a.ln()).collect();
    let second: Vec<f64> = both.iter().map(|(_, _, b)| b.ln()).collect();
    agreement(&moves(&first), &moves(&second))
}

fn moves(logs: &[f64]) -> Vec<f64> {
    logs.windows(2).map(|two| two[1] - two[0]).collect()
}

/// The days in which half of a gap goes, when gaps close at all.
fn halves_in(gaps: &[f64]) -> Option<f64> {
    let (left, _) = line(&gaps[..gaps.len() - 1], &gaps[1..])?;
    (left > 0.0 && left < 1.0).then(|| 0.5_f64.ln() / left.ln())
}

/// How `one` moved beside `other`; `None` with fewer than [`FEWEST_DAYS`]
/// days in common, or when one of them did not move.
#[must_use]
pub fn compare(one: &[Close], other: &[Close]) -> Option<Pair> {
    let both = together(one, other);
    if both.len() < FEWEST_DAYS {
        return None;
    }
    let first: Vec<f64> = both.iter().map(|(_, a, _)| a.ln()).collect();
    let second: Vec<f64> = both.iter().map(|(_, _, b)| b.ln()).collect();
    let agree = agreement(&moves(&first), &moves(&second))?;
    let (ratio, level) = line(&second, &first)?;
    let over: Vec<f64> = first
        .iter()
        .zip(&second)
        .map(|(a, b)| a - (level + ratio * b))
        .collect();
    // What the fit leaves over has a mean of zero.
    let usual = deviation(&over).filter(|usual| *usual > 1e-9)?;
    let gaps: Vec<f64> = over.iter().map(|over| over / usual).collect();
    Some(Pair {
        agree,
        ratio,
        halves_in: halves_in(&gaps),
        gaps: both.iter().map(|(day, _, _)| *day).zip(gaps).collect(),
    })
}

#[cfg(test)]
#[allow(clippy::cast_precision_loss)]
mod tests {
    use super::*;
    use time::Duration;
    use time::macros::date;

    fn series(prices: impl Iterator<Item = f64>) -> Vec<Close> {
        (0_i64..)
            .zip(prices)
            .map(|(n, price)| Close {
                day: date!(2026 - 01 - 01) + Duration::days(n),
                price,
            })
            .collect()
    }

    /// A second share that wanders, and a first that is twice as steep with a
    /// gap that halves every day.
    fn two() -> (Vec<Close>, Vec<Close>) {
        let second: Vec<f64> = (0..200)
            .map(|n| 6.0 + 0.1 * (f64::from(n) * 0.21).sin() + 0.05 * (f64::from(n) * 0.057).cos())
            .collect();
        let mut gap = 0.0;
        let first: Vec<f64> = (0_u32..)
            .zip(&second)
            .map(|(n, b)| {
                gap = gap * 0.5 + if n % 20 == 10 { 0.02 } else { 0.0 };
                1.0 + 2.0 * b + gap
            })
            .collect();
        (
            series(first.iter().map(|log| log.exp())),
            series(second.iter().map(|log| log.exp())),
        )
    }

    #[test]
    fn a_pair_gives_back_what_it_was_made_with() {
        let (first, second) = two();
        let pair = compare(&first, &second).expect("pair");
        assert!((pair.ratio - 2.0).abs() < 0.02, "{}", pair.ratio);
        assert!(pair.agree > 0.9, "{}", pair.agree);
        let halves = pair.halves_in.expect("closes");
        assert!((halves - 1.0).abs() < 0.25, "{halves}");
        // The day it jumped, the first was dear.
        assert!(pair.gaps[190].1 > 2.0, "{:?}", pair.gaps[190]);
        assert_eq!(pair.gaps.len(), 200);
    }

    #[test]
    fn too_little_makes_no_pair() {
        let (first, second) = two();
        assert!(compare(&first[..59], &second).is_none());
        let still = series((0..200).map(|_| 100.0));
        assert!(compare(&first, &still).is_none());
        assert!(compare(&still, &second).is_none());
        // The same share twice has no gap.
        assert!(compare(&first, &first).is_none());
    }

    #[test]
    fn two_agree_as_their_pair_says_and_not_on_too_few_days() {
        let (one, other) = two();
        let pair = compare(&one, &other).expect("pair");
        assert_eq!(agree(&one, &other), Some(pair.agree));
        let itself = agree(&one, &one).expect("itself");
        assert!((itself - 1.0).abs() < 1e-9);
        let upside_down: Vec<Close> = one
            .iter()
            .map(|c| Close {
                day: c.day,
                price: 1.0 / c.price,
            })
            .collect();
        let against = agree(&one, &upside_down).expect("against");
        assert!((against + 1.0).abs() < 1e-9);
        assert_eq!(agree(&one[..FEWEST_DAYS - 1], &other), None);
    }
}
