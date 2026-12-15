//! Bar aggregation: grouping bars into a larger interval and merging each
//! group with Python's numeric rules.
//!
//! A group is every bar whose open ([`bar_open`]) on the larger interval's
//! grid is the same; groups come out by open, and a group's bars by their
//! own time (equal times in input order). The merged bar takes the first
//! bar's open, the highest high and the lowest low (the first of equals, as
//! Python's `max` and `min` keep it), the last bar's close and open
//! interest, and the sum of the volumes as Python's `sum` adds them.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use time::Time;

use crate::data::time::{BarInterval, bar_open};
use crate::ist::IstDateTime;

/// A plain Python number: an `int` (a `bool` counts as 0 or 1) or a
/// `float`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Num {
    /// An int within 128 bits.
    Int(i128),
    /// A float.
    Float(f64),
}

/// A sum past what this port holds: an int beyond 128 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SumOverflow;

/// Python's comparison of two plain numbers: exact between an int and a
/// float; `None` when either is NaN.
#[must_use]
pub fn compare(a: Num, b: Num) -> Option<Ordering> {
    match (a, b) {
        (Num::Int(x), Num::Int(y)) => Some(x.cmp(&y)),
        (Num::Float(x), Num::Float(y)) => x.partial_cmp(&y),
        (Num::Int(x), Num::Float(y)) => compare_int_float(x, y),
        (Num::Float(x), Num::Int(y)) => compare_int_float(y, x).map(Ordering::reverse),
    }
}

fn compare_int_float(int: i128, float: f64) -> Option<Ordering> {
    if float.is_nan() {
        return None;
    }
    // Every finite float at or past 2^127 in size is past every i128.
    let bound = 2f64.powi(127);
    if float >= bound {
        return Some(Ordering::Less);
    }
    if float < -bound {
        return Some(Ordering::Greater);
    }
    let floor = float.floor();
    #[allow(clippy::cast_possible_truncation)]
    let whole = floor as i128;
    match int.cmp(&whole) {
        Ordering::Equal if float > floor => Some(Ordering::Less),
        other => Some(other),
    }
}

/// Python's `max`: the position of the first value no later value is
/// greater than (`later > current` replaces it).
#[must_use]
pub fn first_max(values: &[Num]) -> Option<usize> {
    pick(values, Ordering::Greater)
}

/// Python's `min`: as [`first_max`] with `later < current`.
#[must_use]
pub fn first_min(values: &[Num]) -> Option<usize> {
    pick(values, Ordering::Less)
}

fn pick(values: &[Num], replace: Ordering) -> Option<usize> {
    let mut best = 0;
    for (index, value) in values.iter().enumerate().skip(1) {
        if compare(*value, values[best]) == Some(replace) {
            best = index;
        }
    }
    (!values.is_empty()).then_some(best)
}

/// Neumaier's compensated sum, as CPython's `sum` keeps floats.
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

/// `float(int)`, correctly rounded.
#[allow(clippy::cast_precision_loss)]
fn int_to_float(value: i128) -> f64 {
    value as f64
}

/// Plain Python addition.
fn add(a: Num, b: Num) -> Result<Num, SumOverflow> {
    Ok(match (a, b) {
        (Num::Int(x), Num::Int(y)) => Num::Int(x.checked_add(y).ok_or(SumOverflow)?),
        (Num::Int(x), Num::Float(y)) => Num::Float(int_to_float(x) + y),
        (Num::Float(x), Num::Int(y)) => Num::Float(x + int_to_float(y)),
        (Num::Float(x), Num::Float(y)) => Num::Float(x + y),
    })
}

/// Python 3.14's `sum(values)` from the int `0`.
///
/// While every value is an int and the total fits 64 bits it adds ints;
/// the first float moves it to a compensated float total, to which later
/// ints add as floats; an int total past 64 bits goes on with plain Python
/// addition.
///
/// # Errors
///
/// [`SumOverflow`] for an int total past 128 bits.
pub fn py_sum(values: &[Num]) -> Result<Num, SumOverflow> {
    let mut iter = values.iter().copied();
    let mut small: i64 = 0;
    // The int fast path.
    let mut total = loop {
        match iter.next() {
            None => return Ok(Num::Int(i128::from(small))),
            Some(Num::Int(value)) => {
                if let Some(sum) = i64::try_from(value).ok().and_then(|v| small.checked_add(v)) {
                    small = sum;
                    continue;
                }
                break add(Num::Int(i128::from(small)), Num::Int(value))?;
            }
            Some(float @ Num::Float(_)) => break add(Num::Int(i128::from(small)), float)?,
        }
    };
    if let Num::Float(start) = total {
        let mut sum = Compensated {
            high: start,
            low: 0.0,
        };
        for value in iter {
            sum = sum.add(match value {
                Num::Float(x) => x,
                Num::Int(x) => int_to_float(x),
            });
        }
        return Ok(Num::Float(sum.value()));
    }
    for value in iter {
        total = add(total, value)?;
    }
    Ok(total)
}

/// Groups bars by the open of the `interval` bar each falls in: `(open,
/// positions)` by open, positions ordered by their bar's own time (equal
/// times in input order).
#[must_use]
pub fn group_bars(
    times: &[IstDateTime],
    interval: BarInterval,
    session_open: Time,
) -> Vec<(IstDateTime, Vec<usize>)> {
    let mut groups: BTreeMap<IstDateTime, Vec<usize>> = BTreeMap::new();
    for (index, at) in times.iter().enumerate() {
        groups
            .entry(bar_open(*at, interval, session_open))
            .or_default()
            .push(index);
    }
    groups
        .into_iter()
        .map(|(open, mut members)| {
            members.sort_by_key(|index| times[*index]);
            (open, members)
        })
        .collect()
}

/// One bar of plain numbers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlainBar {
    /// When it opened (for a source bar, its time).
    pub at: IstDateTime,
    /// Open price.
    pub open: Num,
    /// High price.
    pub high: Num,
    /// Low price.
    pub low: Num,
    /// Close price.
    pub close: Num,
    /// Volume (`None` or zero counts as the int 0).
    pub volume: Num,
    /// Open interest.
    pub oi: Num,
}

/// Aggregates plain bars into `interval` bars (see the module notes), each
/// labelled by its open.
///
/// # Errors
///
/// [`SumOverflow`] for a volume sum past 128 bits.
pub fn aggregate(
    bars: &[PlainBar],
    interval: BarInterval,
    session_open: Time,
) -> Result<Vec<PlainBar>, SumOverflow> {
    let times: Vec<IstDateTime> = bars.iter().map(|bar| bar.at).collect();
    group_bars(&times, interval, session_open)
        .into_iter()
        .map(|(open, members)| {
            let group: Vec<&PlainBar> = members.iter().map(|index| &bars[*index]).collect();
            let highs: Vec<Num> = group.iter().map(|bar| bar.high).collect();
            let lows: Vec<Num> = group.iter().map(|bar| bar.low).collect();
            let volumes: Vec<Num> = group.iter().map(|bar| zero_if_false(bar.volume)).collect();
            let (first, last) = (group[0], group[group.len() - 1]);
            Ok(PlainBar {
                at: open,
                open: first.open,
                high: highs[first_max(&highs).unwrap_or(0)],
                low: lows[first_min(&lows).unwrap_or(0)],
                close: last.close,
                volume: py_sum(&volumes)?,
                oi: zero_if_false(last.oi),
            })
        })
        .collect()
}

/// `value or 0`.
#[must_use]
pub fn zero_if_false(value: Num) -> Num {
    match value {
        Num::Int(0) => Num::Int(0),
        // `-0.0` matches too.
        Num::Float(0.0) => Num::Int(0),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sum_follows_python() {
        // Neumaier keeps the small floats Python's sum keeps.
        let floats = [Num::Float(1e16), Num::Int(1), Num::Int(1)];
        assert_eq!(py_sum(&floats), Ok(Num::Float(1.000_000_000_000_000_2e16)));
        // An int total past 64 bits goes on as ints.
        let big = [Num::Int(i128::from(i64::MAX)), Num::Int(1)];
        assert_eq!(py_sum(&big), Ok(Num::Int(i128::from(i64::MAX) + 1)));
        assert_eq!(py_sum(&[]), Ok(Num::Int(0)));
        assert_eq!(py_sum(&[Num::Float(0.5), Num::Int(2)]), Ok(Num::Float(2.5)));
    }

    #[test]
    fn picks_follow_python() {
        let values = [
            Num::Int(2),
            Num::Float(2.0),
            Num::Float(f64::NAN),
            Num::Int(1),
        ];
        assert_eq!(first_max(&values), Some(0));
        assert_eq!(first_min(&values), Some(3));
        let nan_first = [Num::Float(f64::NAN), Num::Int(5)];
        assert_eq!(first_max(&nan_first), Some(0));
        let exact = [
            Num::Int(9_007_199_254_740_993),
            Num::Float(9_007_199_254_740_992.0),
        ];
        assert_eq!(first_max(&exact), Some(0));
        assert_eq!(first_min(&exact), Some(1));
    }
}
