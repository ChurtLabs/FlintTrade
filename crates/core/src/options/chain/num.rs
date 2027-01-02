//! The small arithmetic the chain analytics share.

use std::collections::HashMap;

/// `value` to `digits` places, half to even on its exact decimal expansion.
#[must_use]
pub fn round_to(value: f64, digits: usize) -> f64 {
    if !value.is_finite() {
        return value;
    }
    format!("{value:.digits$}").parse().unwrap_or(value)
}

/// The quotient of two counts.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn ratio(num: i64, den: i64) -> f64 {
    num as f64 / den as f64
}

/// The sample standard deviation, which divides by one less than the count.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn sample_std(values: &[f64]) -> f64 {
    let centre = crate::indicators::numeric::mean(values);
    let squares: Vec<f64> = values
        .iter()
        .map(|v| {
            let d = v - centre;
            d * d
        })
        .collect();
    (crate::indicators::numeric::sum(&squares) / (values.len() as f64 - 1.0)).sqrt()
}

/// The position of the largest key, the first of equals. `None` for no keys.
pub fn first_max<T: PartialOrd>(keys: impl IntoIterator<Item = T>) -> Option<usize> {
    let mut best: Option<(usize, T)> = None;
    for (i, key) in keys.into_iter().enumerate() {
        match &best {
            Some((_, b)) if key.partial_cmp(b) != Some(std::cmp::Ordering::Greater) => {}
            _ => best = Some((i, key)),
        }
    }
    best.map(|(i, _)| i)
}

/// The position of the smallest key, the first of equals. `None` for no keys.
pub fn first_min<T: PartialOrd>(keys: impl IntoIterator<Item = T>) -> Option<usize> {
    let mut best: Option<(usize, T)> = None;
    for (i, key) in keys.into_iter().enumerate() {
        match &best {
            Some((_, b)) if key.partial_cmp(b) != Some(std::cmp::Ordering::Less) => {}
            _ => best = Some((i, key)),
        }
    }
    best.map(|(i, _)| i)
}

/// Rows by strike: the last row of each. NaN matches nothing.
pub(crate) struct StrikeMap {
    map: HashMap<u64, usize>,
}

impl StrikeMap {
    pub(crate) fn new(strikes: impl IntoIterator<Item = f64>) -> Self {
        let mut map = HashMap::new();
        for (i, strike) in strikes.into_iter().enumerate() {
            if let Some(key) = key(strike) {
                map.insert(key, i);
            }
        }
        Self { map }
    }

    pub(crate) fn get(&self, strike: f64) -> Option<usize> {
        key(strike).and_then(|k| self.map.get(&k).copied())
    }
}

fn key(strike: f64) -> Option<u64> {
    if strike.is_nan() {
        None
    } else if strike == 0.0 {
        Some(0.0_f64.to_bits())
    } else {
        Some(strike.to_bits())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_half_to_even_on_the_exact_value() {
        assert_eq!(round_to(2.675, 2), 2.67);
        assert_eq!(round_to(0.125, 2), 0.12);
        assert_eq!(round_to(0.375, 2), 0.38);
    }

    #[test]
    fn the_first_of_equals_is_picked() {
        assert_eq!(first_max([1, 3, 3, 2]), Some(1));
        assert_eq!(first_min([2, 1, 1]), Some(1));
        assert_eq!(first_min([0_i32; 0]), None);
    }
}
