//! How matched symbols are rounded and ordered.

use crate::options::chain::num::py_round;

/// A symbol that matched a scan, before rounding.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    /// The last bar's close.
    pub last_close: f64,
    /// The close of the bar before it, when there is one.
    pub close_before: Option<f64>,
    /// The share of conditions that held.
    pub score: f64,
}

/// A matched symbol's figures as the scan reports them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    /// The last close, rounded to two places.
    pub ltp: f64,
    /// The change from the close before, in percent, rounded to two places
    /// (0 when there is no bar before or its close is zero).
    pub change_pct: f64,
    /// The score, rounded to four places.
    pub score: f64,
}

/// The figures `MarketScanner.scan` reported for a matched symbol, rounded
/// with Python's `round`.
#[must_use]
pub fn row(hit: Hit) -> Row {
    let ltp = hit.last_close;
    let before = hit.close_before.unwrap_or(ltp);
    let change = if before == 0.0 {
        0.0
    } else {
        (ltp - before) / before * 100.0
    };
    Row {
        ltp: py_round(ltp, 2),
        change_pct: py_round(change, 2),
        score: py_round(hit.score, 4),
    }
}

/// The order `MarketScanner.scan` sorted its results in: score high to low,
/// then symbol by code point, ties kept in the order given. `keys` holds each
/// result's rounded score and its symbol's code points; the answer is the
/// positions in order.
#[must_use]
pub fn order(keys: &[(f64, Vec<u32>)]) -> Vec<usize> {
    let mut positions: Vec<usize> = (0..keys.len()).collect();
    positions.sort_by(|&a, &b| {
        let (sa, ref ya) = keys[a];
        let (sb, ref yb) = keys[b];
        let (na, nb) = (-sa, -sb);
        if na == nb {
            ya.cmp(yb)
        } else if na < nb {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Greater
        }
    });
    positions
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cp(s: &str) -> Vec<u32> {
        s.chars().map(u32::from).collect()
    }

    #[test]
    fn rows_round_like_python() {
        let r = row(Hit {
            last_close: 2.675,
            close_before: Some(2.5),
            score: 2.0 / 3.0,
        });
        assert_eq!(r.ltp, 2.67);
        assert_eq!(r.change_pct, 7.0);
        assert_eq!(r.score, 0.6667);
        let alone = row(Hit {
            last_close: 10.0,
            close_before: None,
            score: 1.0,
        });
        assert_eq!(alone.change_pct, 0.0);
    }

    #[test]
    fn order_is_score_then_symbol() {
        let keys = vec![
            (0.5, cp("B")),
            (1.0, cp("Z")),
            (1.0, cp("A")),
            (0.5, cp("A")),
            (1.0, cp("A")),
        ];
        assert_eq!(order(&keys), vec![2, 4, 1, 3, 0]);
    }
}
