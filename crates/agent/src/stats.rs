//! Whether one thing did better than another by more than luck.

use flinttrade_backtest::proof::luck_of;

/// How many days back one day's gain may still echo in the next.
const ECHO: usize = 5;

/// The mean of `gains`, one a day in order, and how often luck alone would
/// give a mean this good.
///
/// Good days follow good days, so plain Student's t would see more evidence
/// than there is. Newey and West's correction counts those echoes.
#[must_use]
pub fn mean_and_luck(gains: &[f64]) -> (f64, f64) {
    let days = gains.len();
    if days < 2 {
        return (gains.first().copied().unwrap_or(0.0), 1.0);
    }
    let count = days as f64;
    let mean = gains.iter().sum::<f64>() / count;
    let echo = |back: usize| -> f64 {
        let pairs = gains.iter().zip(&gains[back..]);
        pairs.map(|(a, b)| (a - mean) * (b - mean)).sum::<f64>() / count
    };
    let mut spread = echo(0);
    for back in 1..=ECHO.min(days - 1) {
        spread += 2.0 * (1.0 - back as f64 / (ECHO + 1) as f64) * echo(back);
    }
    if spread <= 0.0 {
        // Every day the same: certain, whichever way it points.
        return (mean, if mean > 0.0 { 0.0 } else { 1.0 });
    }
    let t = mean / (spread / count).sqrt();
    (mean, luck_of(t, count - 1.0))
}

/// The value below which `share` of the sorted `values` lie, between the two
/// nearest ones. `None` when there are none.
#[must_use]
pub fn quantile(sorted: &[f64], share: f64) -> Option<f64> {
    let last = sorted.len().checked_sub(1)?;
    let place = share.clamp(0.0, 1.0) * last as f64;
    let low = place.floor() as usize;
    let high = place.ceil() as usize;
    Some(sorted[low] + (sorted[high] - sorted[low]) * (place - low as f64))
}

/// The mean, or 0 of nothing.
#[must_use]
pub fn mean(values: impl IntoIterator<Item = f64>) -> f64 {
    let (mut sum, mut count) = (0.0, 0.0_f64);
    for value in values {
        sum += value;
        count += 1.0;
    }
    if count > 0.0 { sum / count } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_steady_gain_is_not_luck_and_no_gain_is() {
        let steady: Vec<f64> = (0..200).map(|n| 1.0 + f64::from(n % 3 - 1)).collect();
        assert!(mean_and_luck(&steady).1 < 1e-6);
        let none: Vec<f64> = (0..200).map(|n| f64::from(n % 3 - 1)).collect();
        assert!(mean_and_luck(&none).1 > 0.4);
        assert_eq!(mean_and_luck(&[1.0]).1, 1.0);
        assert_eq!(mean_and_luck(&[1.0, 1.0]).1, 0.0);
        assert_eq!(mean_and_luck(&[0.0, 0.0]).1, 1.0);
    }

    #[test]
    fn echoes_count_as_less_evidence() {
        // Runs of ten good days and ten bad ones, a little better than even.
        let runs: Vec<f64> = (0..200)
            .map(|n| if n / 10 % 2 == 0 { 1.2 } else { -1.0 })
            .collect();
        // The same days, shuffled so that no day echoes the one before.
        let mixed: Vec<f64> = (0..200)
            .map(|n| if n % 2 == 0 { 1.2 } else { -1.0 })
            .collect();
        assert!(mean_and_luck(&runs).1 > mean_and_luck(&mixed).1);
    }

    #[test]
    fn quantiles_lie_between_the_nearest_values() {
        assert_eq!(quantile(&[], 0.5), None);
        assert_eq!(quantile(&[1.0, 2.0, 4.0], 0.5), Some(2.0));
        assert_eq!(quantile(&[1.0, 2.0, 4.0], 0.75), Some(3.0));
        assert_eq!(quantile(&[1.0, 2.0], 1.0), Some(2.0));
    }
}
