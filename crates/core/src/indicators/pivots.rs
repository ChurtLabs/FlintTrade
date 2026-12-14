//! Floor-trader pivot levels from one bar (usually the previous day): the
//! standard, Fibonacci, Woodie, Camarilla and DeMark methods.

use super::{IndicatorError, IndicatorResult};

/// How the levels are worked out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PivotMethod {
    /// Classic floor pivots.
    Standard,
    /// Fibonacci ratios of the range.
    Fibonacci,
    /// Woodie's, weighting the close twice.
    Woodie,
    /// Camarilla, four levels each side of the close.
    Camarilla,
    /// DeMark's, from where the close sits against the open.
    Demark,
}

impl PivotMethod {
    /// Every method, in the order the screener lists them.
    pub const ALL: &[Self] = &[
        Self::Standard,
        Self::Fibonacci,
        Self::Woodie,
        Self::Camarilla,
        Self::Demark,
    ];

    /// The stable code: `standard`, `fibonacci`, `woodie`, `camarilla` or
    /// `demark`.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Fibonacci => "fibonacci",
            Self::Woodie => "woodie",
            Self::Camarilla => "camarilla",
            Self::Demark => "demark",
        }
    }

    /// Reads a code.
    pub fn from_code(code: &str) -> IndicatorResult<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|m| m.code() == code)
            .ok_or(IndicatorError::BadParameter)
    }
}

/// Pivot levels. Only Camarilla has a fourth level each side. The levels are
/// not rounded: rounding to the paisa or the tick is the caller's job.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PivotLevels {
    /// The method used.
    pub method: PivotMethod,
    /// The pivot.
    pub pivot: f64,
    /// Resistance 1 to 3.
    pub r: [f64; 3],
    /// Support 1 to 3.
    pub s: [f64; 3],
    /// Resistance 4 (Camarilla only).
    pub r4: Option<f64>,
    /// Support 4 (Camarilla only).
    pub s4: Option<f64>,
}

/// The pivot levels of a bar. `open` matters only to DeMark, which uses the
/// close when it is missing. Refuses a high below the low.
pub fn pivot_levels(
    high: f64,
    low: f64,
    close: f64,
    open: Option<f64>,
    method: PivotMethod,
) -> IndicatorResult<PivotLevels> {
    if high < low {
        return Err(IndicatorError::BadParameter);
    }
    let rng = high - low;
    let level = |pivot: f64, r: [f64; 3], s: [f64; 3]| PivotLevels {
        method,
        pivot,
        r,
        s,
        r4: None,
        s4: None,
    };
    Ok(match method {
        PivotMethod::Standard => {
            let p = (high + low + close) / 3.0;
            level(
                p,
                [2.0 * p - low, p + rng, high + 2.0 * (p - low)],
                [2.0 * p - high, p - rng, low - 2.0 * (high - p)],
            )
        }
        PivotMethod::Fibonacci => {
            let p = (high + low + close) / 3.0;
            level(
                p,
                [p + 0.382 * rng, p + 0.618 * rng, p + rng],
                [p - 0.382 * rng, p - 0.618 * rng, p - rng],
            )
        }
        PivotMethod::Woodie => {
            let p = (high + low + 2.0 * close) / 4.0;
            let r1 = 2.0 * p - low;
            let s1 = 2.0 * p - high;
            level(p, [r1, p + rng, r1 + rng], [s1, p - rng, s1 - rng])
        }
        PivotMethod::Camarilla => {
            let p = (high + low + close) / 3.0;
            let step = |d: f64| rng * (1.1 / d);
            PivotLevels {
                r4: Some(close + step(2.0)),
                s4: Some(close - step(2.0)),
                ..level(
                    p,
                    [close + step(12.0), close + step(6.0), close + step(4.0)],
                    [close - step(12.0), close - step(6.0), close - step(4.0)],
                )
            }
        }
        PivotMethod::Demark => {
            let op = open.unwrap_or(close);
            let x = if close < op {
                high + 2.0 * low + close
            } else if close > op {
                2.0 * high + low + close
            } else {
                high + low + 2.0 * close
            };
            let p = x / 4.0;
            let half = x / 2.0;
            let r1 = half - low;
            let s1 = half - high;
            level(p, [r1, p + rng, r1 + rng], [s1, p - rng, s1 - rng])
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_levels() {
        let l = pivot_levels(110.0, 90.0, 100.0, None, PivotMethod::Standard).unwrap();
        assert_eq!(l.pivot, 100.0);
        assert_eq!(l.r, [110.0, 120.0, 130.0]);
        assert_eq!(l.s, [90.0, 80.0, 70.0]);
        assert_eq!(l.r4, None);
    }

    #[test]
    fn codes_round_trip() {
        for &m in PivotMethod::ALL {
            assert_eq!(PivotMethod::from_code(m.code()), Ok(m));
        }
        assert!(PivotMethod::from_code("STANDARD").is_err());
    }

    #[test]
    fn high_below_low_is_refused() {
        assert!(pivot_levels(1.0, 2.0, 1.5, None, PivotMethod::Standard).is_err());
    }
}
