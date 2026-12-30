//! The screener's scan conditions: what `flinttrade_screener.market_scanner`
//! computed in Python.
//!
//! A scan condition names an indicator, an operator and a threshold (one
//! number, or a low and high pair). This module holds everything a scan does
//! with conditions once the bars are in hand:
//!
//! - [`condition`]: the indicator and operator codes and the check a condition
//!   gets when it is made;
//! - [`figures`]: the scanner's own indicator figures (a simple-average RSI over
//!   the last `period + 1` closes, an SMA-seeded EMA, MACD with its signal line
//!   over the valid MACD values, a simple-average ATR and the Bollinger width
//!   with the sample standard deviation). They are not the catalogue's
//!   indicators in [`crate::indicators`], whose RSI and ATR use Wilder's
//!   smoothing, so a scan matches the same symbols it matched in Python; the
//!   NumPy sums and means come from the indicators' own helpers;
//! - [`evaluate`]: how one condition reads the bars, and how a set of
//!   conditions combines into a match and a score;
//! - [`rank`]: how matched symbols are rounded and ordered.
//!
//! [`list`] is new in Rust: the live scanner's ranked lists. So is [`carry`]:
//! what a share bought and its future sold together would leave.
//!
//! The arithmetic of the others is Python's and NumPy's to the last bit, including Python's
//! slicing and indexing with negative or zero periods. Where Python raised,
//! these answer [`Raise`] with the exception's class; a scan counts such a
//! condition as not matched. Parameters are read through [`evaluate::Params`]
//! in the order Python read them, so the caller can read each one the way
//! Python did. Fetching bars, the symbol universes, the clock and every word
//! of text (condition labels, error messages) stay with the caller.

pub mod carry;
pub mod condition;
pub mod evaluate;
pub mod figures;
pub mod list;
pub mod rank;

/// The Python exception a scan figure stands for, where Python raised one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Raise {
    /// `ZeroDivisionError`: an EMA period of -1 (`2 / (period + 1)`).
    ZeroDivision,
    /// `IndexError`: a period that indexes past the series.
    Index,
    /// `ValueError`: the highest or lowest close of an empty window, or
    /// arrays of different lengths.
    Value,
    /// `TypeError`: a pair where one number was wanted, or the other way round.
    Type,
}

impl Raise {
    /// The Python exception's class name.
    #[must_use]
    pub const fn class(self) -> &'static str {
        match self {
            Self::ZeroDivision => "ZeroDivisionError",
            Self::Index => "IndexError",
            Self::Value => "ValueError",
            Self::Type => "TypeError",
        }
    }
}

/// Python's slice bounds `[start:stop]` (step 1) over a sequence of `len`
/// items, as a range that is empty when the bounds cross.
pub(crate) fn py_slice(
    len: usize,
    start: Option<i128>,
    stop: Option<i128>,
) -> std::ops::Range<usize> {
    let n = i128::try_from(len).unwrap_or(i128::MAX);
    let bound = |b: i128| -> usize {
        let at = if b < 0 { (b + n).max(0) } else { b.min(n) };
        usize::try_from(at).unwrap_or(len)
    };
    let lo = start.map_or(0, bound);
    let hi = stop.map_or(len, bound);
    lo..hi.max(lo)
}

/// Python's index `[i]` into a sequence of `len` items.
pub(crate) fn py_index(len: usize, i: i128) -> Result<usize, Raise> {
    let n = i128::try_from(len).unwrap_or(i128::MAX);
    let at = if i < 0 { i + n } else { i };
    if (0..n).contains(&at) {
        usize::try_from(at).map_err(|_| Raise::Index)
    } else {
        Err(Raise::Index)
    }
}

/// A length as Python's int.
pub(crate) fn len_i(len: usize) -> i128 {
    i128::try_from(len).unwrap_or(i128::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slices_follow_python() {
        assert_eq!(py_slice(5, Some(-3), None), 2..5);
        assert_eq!(py_slice(5, Some(-10), None), 0..5);
        assert_eq!(py_slice(5, Some(0), None), 0..5);
        assert_eq!(py_slice(5, Some(7), None), 5..5);
        assert_eq!(py_slice(5, Some(-1), Some(-1)), 4..4);
        assert_eq!(py_slice(5, Some(-3), Some(-1)), 2..4);
        assert_eq!(py_slice(5, None, Some(-7)), 0..0);
        assert_eq!(py_slice(5, Some(3), Some(1)), 3..3);
        assert_eq!(py_slice(0, Some(-1), None), 0..0);
    }

    #[test]
    fn indexes_follow_python() {
        assert_eq!(py_index(3, -1), Ok(2));
        assert_eq!(py_index(3, -3), Ok(0));
        assert_eq!(py_index(3, -4), Err(Raise::Index));
        assert_eq!(py_index(3, 3), Err(Raise::Index));
        assert_eq!(py_index(0, 0), Err(Raise::Index));
    }
}
