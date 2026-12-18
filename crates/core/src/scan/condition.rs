//! Scan condition codes and the check a condition gets when it is made.

/// What a condition measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Indicator {
    /// The RSI of the closes.
    Rsi,
    /// The MACD line against its signal line.
    MacdCrossover,
    /// The last volume as a multiple of the average before it.
    VolumeSpike,
    /// A fast EMA of the closes against a slow one.
    EmaCross,
    /// The last close against the highest or lowest of the closes before it.
    PriceBreakout,
    /// The Bollinger width against its recent low.
    BbSqueeze,
    /// The last open above the close before it, in percent.
    GapUp,
    /// The last open below the close before it, in percent.
    GapDown,
    /// The ATR as a multiple of its recent average.
    AtrExpansion,
    /// The last close's distance from a support level, in percent.
    NearSupport,
    /// The last close's distance from a resistance level, in percent.
    NearResistance,
}

impl Indicator {
    /// Every indicator, in the order the scanner lists them.
    pub const ALL: &'static [Self] = &[
        Self::Rsi,
        Self::MacdCrossover,
        Self::VolumeSpike,
        Self::EmaCross,
        Self::PriceBreakout,
        Self::BbSqueeze,
        Self::GapUp,
        Self::GapDown,
        Self::AtrExpansion,
        Self::NearSupport,
        Self::NearResistance,
    ];

    /// The indicator's code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Rsi => "rsi",
            Self::MacdCrossover => "macd_crossover",
            Self::VolumeSpike => "volume_spike",
            Self::EmaCross => "ema_cross",
            Self::PriceBreakout => "price_breakout",
            Self::BbSqueeze => "bb_squeeze",
            Self::GapUp => "gap_up",
            Self::GapDown => "gap_down",
            Self::AtrExpansion => "atr_expansion",
            Self::NearSupport => "near_support",
            Self::NearResistance => "near_resistance",
        }
    }

    /// The indicator a code names, exactly as written.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|i| i.code() == code)
    }
}

/// How a condition compares its figure with its threshold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Operator {
    /// Above the threshold.
    Above,
    /// Below the threshold.
    Below,
    /// Crossed above on the last bar.
    CrossesAbove,
    /// Crossed below on the last bar.
    CrossesBelow,
    /// Between a low and a high, both included.
    Between,
}

impl Operator {
    /// Every operator.
    pub const ALL: &'static [Self] = &[
        Self::Above,
        Self::Below,
        Self::CrossesAbove,
        Self::CrossesBelow,
        Self::Between,
    ];

    /// The operator's code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Above => "above",
            Self::Below => "below",
            Self::CrossesAbove => "crosses_above",
            Self::CrossesBelow => "crosses_below",
            Self::Between => "between",
        }
    }

    /// The operator a code names, exactly as written.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|o| o.code() == code)
    }
}

/// A condition's threshold: one number, or a `(low, high)` pair.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Threshold {
    /// One number.
    One(f64),
    /// A low and a high (for `near_support` and `near_resistance`, the level
    /// and the band).
    Pair(f64, f64),
}

/// A scan condition, read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Condition {
    /// What it measures.
    pub indicator: Indicator,
    /// How it compares.
    pub operator: Operator,
    /// What it compares with.
    pub threshold: Threshold,
}

/// Why a condition is refused when it is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckFault {
    /// The indicator code is not one of [`Indicator::ALL`].
    UnknownIndicator,
    /// The operator code is not one of [`Operator::ALL`].
    UnknownOperator,
    /// `between` needs a `(low, high)` pair.
    BetweenNeedsPair,
}

impl CheckFault {
    /// The fault's code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::UnknownIndicator => "unknown_indicator",
            Self::UnknownOperator => "unknown_operator",
            Self::BetweenNeedsPair => "between_needs_pair",
        }
    }
}

/// The check `ScanCondition` makes: the indicator first, then the operator,
/// then that `between` has a pair. `indicator` and `operator` are `None` when
/// the caller's value is not text that can be read.
///
/// # Errors
///
/// The first [`CheckFault`] that applies.
pub fn check(
    indicator: Option<&str>,
    operator: Option<&str>,
    is_pair: bool,
) -> Result<(Indicator, Operator), CheckFault> {
    let indicator = indicator
        .and_then(Indicator::from_code)
        .ok_or(CheckFault::UnknownIndicator)?;
    let operator = operator
        .and_then(Operator::from_code)
        .ok_or(CheckFault::UnknownOperator)?;
    if operator == Operator::Between && !is_pair {
        return Err(CheckFault::BetweenNeedsPair);
    }
    Ok((indicator, operator))
}

/// Codes sorted by code point, as Python's `sorted` lists them.
#[must_use]
pub fn sorted_codes<T: Copy>(all: &[T], code: fn(T) -> &'static str) -> Vec<&'static str> {
    let mut codes: Vec<&'static str> = all.iter().map(|&v| code(v)).collect();
    codes.sort_unstable();
    codes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip() {
        for &i in Indicator::ALL {
            assert_eq!(Indicator::from_code(i.code()), Some(i));
        }
        for &o in Operator::ALL {
            assert_eq!(Operator::from_code(o.code()), Some(o));
        }
        assert_eq!(Indicator::from_code("RSI"), None);
    }

    #[test]
    fn check_order() {
        assert_eq!(
            check(Some("x"), Some("y"), false),
            Err(CheckFault::UnknownIndicator)
        );
        assert_eq!(
            check(Some("rsi"), None, false),
            Err(CheckFault::UnknownOperator)
        );
        assert_eq!(
            check(Some("rsi"), Some("between"), false),
            Err(CheckFault::BetweenNeedsPair)
        );
        assert_eq!(
            check(Some("rsi"), Some("between"), true),
            Ok((Indicator::Rsi, Operator::Between))
        );
    }
}
