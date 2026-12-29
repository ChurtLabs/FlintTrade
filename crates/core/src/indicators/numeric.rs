//! Summation and window helpers that reproduce NumPy's arithmetic.
//!
//! Today's Python computes window means with `np.mean` and `np.sum`, which add
//! with NumPy's pairwise summation, not left to right. Doing the same here
//! keeps the Rust results equal to the Python ones to the last bit for sums,
//! means and population standard deviations, so the vectors can be compared
//! tightly. `np.max` and `np.min` return NaN when the window holds a NaN; the
//! window helpers below do the same.

/// NumPy's pairwise sum for contiguous `float64` data: blocks of eight
/// accumulators up to 128 values, split in halves above that, a plain loop
/// below eight.
fn pairwise(values: &[f64]) -> f64 {
    let n = values.len();
    if n < 8 {
        let mut total = 0.0;
        for &value in values {
            total += value;
        }
        total
    } else if n <= 128 {
        let mut acc = [0.0_f64; 8];
        acc.copy_from_slice(&values[..8]);
        let whole = n - n % 8;
        let mut i = 8;
        while i < whole {
            for (j, slot) in acc.iter_mut().enumerate() {
                *slot += values[i + j];
            }
            i += 8;
        }
        let mut total =
            ((acc[0] + acc[1]) + (acc[2] + acc[3])) + ((acc[4] + acc[5]) + (acc[6] + acc[7]));
        for &value in &values[whole..] {
            total += value;
        }
        total
    } else {
        let mut half = n / 2;
        half -= half % 8;
        pairwise(&values[..half]) + pairwise(&values[half..])
    }
}

/// `np.sum` of a contiguous slice: zero plus the pairwise sum.
pub(crate) fn sum(values: &[f64]) -> f64 {
    0.0 + pairwise(values)
}

/// `np.mean`: the NumPy sum divided by the count. NaN for an empty slice.
pub(crate) fn mean(values: &[f64]) -> f64 {
    sum(values) / values.len() as f64
}

/// `np.nanmean`: NaNs count as zero in the sum and are left out of the count.
pub(crate) fn nan_mean(values: &[f64]) -> f64 {
    let zeroed: Vec<f64> = values
        .iter()
        .map(|v| if v.is_nan() { 0.0 } else { *v })
        .collect();
    let count = values.iter().filter(|v| !v.is_nan()).count();
    sum(&zeroed) / count as f64
}

/// `np.std(values, ddof=0)`: the population standard deviation, computed the
/// way NumPy does (mean, squared deviations, pairwise sum, divide, root).
pub(crate) fn pop_std(values: &[f64]) -> f64 {
    let centre = mean(values);
    let squares: Vec<f64> = values
        .iter()
        .map(|v| {
            let d = v - centre;
            d * d
        })
        .collect();
    (sum(&squares) / values.len() as f64).sqrt()
}

/// `np.max`: the largest value, or NaN when any value is NaN.
pub(crate) fn max(values: &[f64]) -> f64 {
    let mut best = f64::NEG_INFINITY;
    for &value in values {
        if value.is_nan() {
            return f64::NAN;
        }
        if value > best {
            best = value;
        }
    }
    best
}

/// `np.min`: the smallest value, or NaN when any value is NaN.
pub(crate) fn min(values: &[f64]) -> f64 {
    let mut best = f64::INFINITY;
    for &value in values {
        if value.is_nan() {
            return f64::NAN;
        }
        if value < best {
            best = value;
        }
    }
    best
}

/// Python's two-argument `max(a, b)` on floats: `b` only when `b > a`.
pub(crate) fn py_max(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

/// Python's two-argument `min(a, b)` on floats: `b` only when `b < a`.
pub(crate) fn py_min(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

/// Runs `f` over the values that are not NaN and puts its results back at
/// their places; every other place is NaN. Today's Python does this when it
/// smooths a series that starts with a warm-up of NaNs (`ema(valid, p)`
/// scattered back by mask).
pub(crate) fn over_valid(values: &[f64], f: impl FnOnce(&[f64]) -> Vec<f64>) -> Vec<f64> {
    let (places, valid): (Vec<usize>, Vec<f64>) = values
        .iter()
        .enumerate()
        .filter(|(_, v)| !v.is_nan())
        .map(|(i, v)| (i, *v))
        .unzip();
    let mut out = vec![f64::NAN; values.len()];
    for (place, value) in places.into_iter().zip(f(&valid)) {
        out[place] = value;
    }
    out
}

/// A fixed-length window that keeps the last `len` values in arrival order.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Window {
    values: Vec<f64>,
    start: usize,
    len: usize,
}

impl Window {
    pub(crate) fn new(len: usize) -> Self {
        Self {
            values: Vec::with_capacity(len),
            start: 0,
            len,
        }
    }

    pub(crate) fn push(&mut self, value: f64) {
        if self.values.len() < self.len {
            self.values.push(value);
        } else {
            self.values[self.start] = value;
            self.start = (self.start + 1) % self.len;
        }
    }

    pub(crate) fn is_full(&self) -> bool {
        self.values.len() == self.len
    }

    /// The values, oldest first.
    pub(crate) fn ordered(&self) -> Vec<f64> {
        let mut out = Vec::with_capacity(self.values.len());
        out.extend_from_slice(&self.values[self.start..]);
        out.extend_from_slice(&self.values[..self.start]);
        out
    }

    /// The oldest value, once the window is full.
    pub(crate) fn oldest(&self) -> Option<f64> {
        self.is_full().then(|| self.values[self.start])
    }

    pub(crate) fn clear(&mut self) {
        self.values.clear();
        self.start = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairwise_sum_of_small_and_large_slices() {
        assert_eq!(sum(&[]), 0.0);
        assert_eq!(sum(&[1.0, 2.0, 3.0]), 6.0);
        let many: Vec<f64> = (1..=300).map(f64::from).collect();
        assert_eq!(sum(&many), 45_150.0);
    }

    #[test]
    fn max_and_min_propagate_nan() {
        assert!(max(&[1.0, f64::NAN, 3.0]).is_nan());
        assert!(min(&[1.0, f64::NAN]).is_nan());
        assert_eq!(max(&[1.0, 4.0, 3.0]), 4.0);
        assert_eq!(min(&[1.0, 4.0, -3.0]), -3.0);
    }

    #[test]
    fn window_keeps_arrival_order() {
        let mut w = Window::new(3);
        for v in [1.0, 2.0, 3.0, 4.0, 5.0] {
            w.push(v);
        }
        assert!(w.is_full());
        assert_eq!(w.ordered(), vec![3.0, 4.0, 5.0]);
    }

    #[test]
    fn nan_mean_skips_nans() {
        assert_eq!(nan_mean(&[1.0, f64::NAN, 3.0]), 2.0);
        assert!(nan_mean(&[f64::NAN]).is_nan());
    }
}
