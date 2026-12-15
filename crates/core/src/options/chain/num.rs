//! Python's and NumPy's arithmetic, reproduced so the chain analytics give
//! the screener's answers to the last bit: `round`, `np.round`, `sum` of
//! floats, `math.fsum`, `max`/`min` with a key, stable sorts and slices.

use std::collections::HashMap;

/// Python's `round(x, digits)` for `digits >= 0`: the value rounded half to
/// even on its exact decimal expansion. Rust's fixed-precision formatting is
/// exact and rounds half to even, so the round trip through text is Python's.
#[must_use]
pub fn py_round(value: f64, digits: usize) -> f64 {
    if !value.is_finite() {
        return value;
    }
    format!("{value:.digits$}").parse().unwrap_or(value)
}

/// Python's one-argument `round(x)` on a float: the nearest whole number,
/// ties to even. `None` for NaN, an infinity or a value past `i64`.
#[must_use]
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
pub fn py_round_int(value: f64) -> Option<i64> {
    let whole = value.round_ties_even();
    // 2^63 is exactly representable; anything at or past it does not fit.
    (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0)
        .contains(&whole)
        .then_some(whole as i64)
}

/// `np.round(x, digits)` for `digits >= 0`: scale, round half to even, scale
/// back. Unlike Python's `round` this is not exact on the decimal expansion.
#[must_use]
pub fn np_round(value: f64, digits: i32) -> f64 {
    let scale = 10_f64.powi(digits);
    (value * scale).round_ties_even() / scale
}

/// Python's `int / int`: the correctly rounded quotient. For figures up to
/// 2^53, as open interest is, that is the float quotient.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn int_ratio(num: i64, den: i64) -> f64 {
    num as f64 / den as f64
}

/// Neumaier's compensated total, as CPython 3.12+ keeps a float `sum`.
#[derive(Clone, Copy)]
struct Compensated {
    high: f64,
    low: f64,
}

impl Compensated {
    fn add(self, x: f64) -> Self {
        let total = self.high + x;
        let low = if self.high.abs() >= x.abs() {
            self.low + ((self.high - total) + x)
        } else {
            self.low + ((x - total) + self.high)
        };
        Self { high: total, low }
    }

    fn value(self) -> f64 {
        if self.low != 0.0 && self.low.is_finite() {
            self.high + self.low
        } else {
            self.high
        }
    }
}

/// Python's `sum(values)` of floats from the int start `0`: `None` (the int
/// `0`) for no values, else `0 + values[0]` carried on with Neumaier
/// compensation.
#[must_use]
pub fn py_sum(values: &[f64]) -> Option<f64> {
    let (first, rest) = values.split_first()?;
    let mut total = Compensated {
        high: 0.0 + first,
        low: 0.0,
    };
    for &x in rest {
        total = total.add(x);
    }
    Some(total.value())
}

/// Python's `sum(values)` of floats where an empty sum is used as `0.0`.
#[must_use]
pub fn py_sum0(values: &[f64]) -> f64 {
    py_sum(values).unwrap_or(0.0)
}

/// Why `math.fsum` raised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsumError {
    /// `OverflowError("intermediate overflow in fsum")`.
    Overflow,
    /// `ValueError("-inf + inf in fsum")`.
    InfMinusInf,
}

/// `math.fsum`: the correctly rounded sum, CPython's algorithm (Shewchuk's
/// partials with the half-even fix-up) including its handling of NaN and
/// infinities.
///
/// # Errors
///
/// [`FsumError`] where Python raises.
pub fn fsum(values: impl IntoIterator<Item = f64>) -> Result<f64, FsumError> {
    let mut partials: Vec<f64> = Vec::new();
    let mut special = 0.0_f64;
    let mut inf_sum = 0.0_f64;
    for value in values {
        let mut x = value;
        let mut kept = 0;
        for j in 0..partials.len() {
            let mut y = partials[j];
            if x.abs() < y.abs() {
                std::mem::swap(&mut x, &mut y);
            }
            let hi = x + y;
            let lo = y - (hi - x);
            if lo != 0.0 {
                partials[kept] = lo;
                kept += 1;
            }
            x = hi;
        }
        partials.truncate(kept);
        if x != 0.0 {
            if x.is_finite() {
                partials.push(x);
            } else {
                // A non-finite total from finite inputs is an overflow.
                if value.is_finite() {
                    return Err(FsumError::Overflow);
                }
                if value.is_infinite() {
                    inf_sum += value;
                }
                special += value;
                partials.clear();
            }
        }
    }
    if special != 0.0 {
        return if inf_sum.is_nan() {
            Err(FsumError::InfMinusInf)
        } else {
            Ok(special)
        };
    }
    let mut n = partials.len();
    let mut hi = 0.0;
    if n > 0 {
        n -= 1;
        hi = partials[n];
        let mut lo = 0.0;
        while n > 0 {
            let x = hi;
            n -= 1;
            let y = partials[n];
            hi = x + y;
            let yr = hi - x;
            lo = y - yr;
            if lo != 0.0 {
                break;
            }
        }
        if n > 0 && ((lo < 0.0 && partials[n - 1] < 0.0) || (lo > 0.0 && partials[n - 1] > 0.0)) {
            let y = lo * 2.0;
            let x = hi + y;
            let yr = x - hi;
            if y == yr {
                hi = x;
            }
        }
    }
    Ok(hi)
}

/// Python's `max(a, b)` on floats: `b` only when `b > a`.
#[must_use]
pub fn py_max(a: f64, b: f64) -> f64 {
    crate::indicators::numeric::py_max(a, b)
}

/// Python's `min(a, b)` on floats: `b` only when `b < a`.
#[must_use]
pub fn py_min(a: f64, b: f64) -> f64 {
    crate::indicators::numeric::py_min(a, b)
}

/// `np.std(values, ddof=1)`: mean, squared deviations, NumPy's pairwise sum,
/// divided by `n - 1`, square root.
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

/// `np.mean`.
#[must_use]
pub fn np_mean(values: &[f64]) -> f64 {
    crate::indicators::numeric::mean(values)
}

/// `np.sum`.
#[must_use]
pub fn np_sum(values: &[f64]) -> f64 {
    crate::indicators::numeric::sum(values)
}

/// The position Python's `max(items, key=key)` returns: the first whose key
/// no later key beats (`later > best`). `None` for no items.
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

/// The position Python's `min(items, key=key)` returns: the first whose key
/// no later key undercuts (`later < best`). `None` for no items.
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

/// Positions `0..keys.len()` in the order Python's stable
/// `sorted(..., key=key)` puts them, comparing keys only with `<` as Python
/// does. A merge sort, so it never panics on keys that are not totally
/// ordered (NaN); their order then may differ from Python's.
#[must_use]
pub fn sorted_by_key<T: PartialOrd>(keys: &[T]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..keys.len()).collect();
    merge_sort(&mut order, &|a, b| keys[a] < keys[b]);
    order
}

/// As [`sorted_by_key`] with `reverse=True`: Python keeps equal keys in their
/// input order, so this is a stable sort on "greater than".
#[must_use]
pub fn sorted_by_key_desc<T: PartialOrd>(keys: &[T]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..keys.len()).collect();
    merge_sort(&mut order, &|a, b| keys[b] < keys[a]);
    order
}

fn merge_sort(items: &mut [usize], less: &dyn Fn(usize, usize) -> bool) {
    if items.len() < 2 {
        return;
    }
    let mid = items.len() / 2;
    merge_sort(&mut items[..mid], less);
    merge_sort(&mut items[mid..], less);
    let (mut i, mut j) = (0, mid);
    let mut out = Vec::with_capacity(items.len());
    while i < mid && j < items.len() {
        // Take from the right only when strictly less: stable.
        if less(items[j], items[i]) {
            out.push(items[j]);
            j += 1;
        } else {
            out.push(items[i]);
            i += 1;
        }
    }
    out.extend_from_slice(&items[i..mid]);
    out.extend_from_slice(&items[j..]);
    items.copy_from_slice(&out);
}

/// The range Python's `items[:n]` keeps of `len` items.
#[must_use]
pub fn head(len: usize, n: i64) -> std::ops::Range<usize> {
    0..stop(len, n)
}

/// The range Python's `items[-n:]` keeps of `len` items (all of them for
/// `n == 0`, since `-0` is `0`).
#[must_use]
pub fn tail(len: usize, n: i64) -> std::ops::Range<usize> {
    let start = n.checked_neg().map_or(0, |neg| stop(len, neg));
    start..len
}

/// Python's resolution of a slice bound `n` against `len` items.
fn stop(len: usize, n: i64) -> usize {
    let len_i = i64::try_from(len).unwrap_or(i64::MAX);
    let at = if n < 0 {
        (len_i + n).max(0)
    } else {
        n.min(len_i)
    };
    usize::try_from(at).unwrap_or(0)
}

/// Python's `{strike: row for row in rows}` lookup: the last row with an
/// equal strike (`0.0` and `-0.0` are one key; NaN matches nothing).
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
    fn round_matches_python() {
        assert_eq!(py_round(2.675, 2), 2.67);
        assert_eq!(py_round(0.125, 2), 0.12);
        assert_eq!(py_round(0.375, 2), 0.38);
        assert!(py_round(-0.001, 2).is_sign_negative());
        assert_eq!(py_round_int(2.5), Some(2));
        assert_eq!(py_round_int(-3.5), Some(-4));
        assert_eq!(np_round(2.675, 2), 2.68);
    }

    #[test]
    fn sums_match_python() {
        assert_eq!(py_sum(&[]), None);
        assert_eq!(py_sum(&[0.1, 0.2, 0.3]), Some(0.6));
        assert_eq!(fsum([0.1; 10]), Ok(1.0));
        assert_eq!(fsum([1e308, 1e308]), Err(FsumError::Overflow));
        assert_eq!(
            fsum([f64::INFINITY, f64::NEG_INFINITY]),
            Err(FsumError::InfMinusInf)
        );
        assert!(fsum([-0.0]).unwrap().is_sign_positive());
        assert_eq!(fsum([1.0, 1e100, 1.0, -1e100]), Ok(2.0));
    }

    #[test]
    fn picks_and_slices_match_python() {
        assert_eq!(first_max([1, 3, 3, 2]), Some(1));
        assert_eq!(first_min([2, 1, 1]), Some(1));
        assert_eq!(sorted_by_key_desc(&[1, 3, 3, 2]), vec![1, 2, 3, 0]);
        assert_eq!(head(5, -2), 0..3);
        assert_eq!(head(5, 9), 0..5);
        assert_eq!(tail(5, 2), 3..5);
        assert_eq!(tail(5, 0), 0..5);
        assert_eq!(tail(5, -1), 1..5);
    }
}
