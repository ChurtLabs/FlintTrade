//! Technical indicators: moving averages, oscillators, volatility bands,
//! trend and volume studies, and floor-trader pivots.
//!
//! Each indicator is a batch function over slices of `f64` and, where it is
//! cheap, a state type that takes one bar at a time and gives the same
//! numbers as the batch function (the batch functions are built on those
//! states, so the two cannot drift apart). Indicator values are statistics,
//! not money, so they are `f64`; prices kept as [`crate::Decimal`] are
//! converted at the boundary.
//!
//! The definitions follow FlintTrade's indicator package
//! (`packages/core/indicators`), which the indicator route, the screener's
//! multi-timeframe view and the signal pipeline use today:
//!
//! - A batch result has one value per bar. Bars with too little history are
//!   NaN, never zero and never carried forward. A state type returns `None`
//!   for the same bars.
//! - EMA is seeded with the mean of its first `period` values and uses
//!   `k = 2 / (period + 1)`. RSI, ATR, ADX and DMI use Wilder's smoothing,
//!   seeded with a simple mean (`rma` is the same smoothing on any series).
//! - Sums and means add with NumPy's pairwise summation (see `numeric`), so
//!   results match today's Python to the last bit wherever the Python used
//!   `np.sum`, `np.mean` or `np.std`.
//!
//! Where FlintTrade's other copies (strategy helpers, screener, AI agent,
//! chart) disagree, these definitions follow the conventional one and the
//! difference is listed in the known-failures register in `docs/RUST.md`.
//!
//! Errors are [`IndicatorError`] codes, raised where today's Python raises:
//! too few bars for the indicators that refuse a short series, a period below
//! its minimum, series of different lengths, a non-positive price where the
//! formula takes a logarithm or ratio, and a parameter out of range.

pub mod average;
pub mod candle_patterns;
pub mod catalogue;
pub mod frames;
pub mod momentum;
pub(crate) mod numeric;
pub mod pivots;
pub mod swing;
pub mod trend;
pub mod volatility;
pub mod volume;

pub use average::{
    Ema, EmaSeed, Hull, Rma, Sma, Vwma, Wma, alma, dema, ema, ema_seeded, hull, kama,
    mcginley_dynamic, moving_average_envelopes, rma, sma, t3, tema, trima, vwma, wma,
};
pub use candle_patterns::{FoundPattern, Ohlc, PatternKind, candle_patterns};
pub use frames::{Direction, FrameReading, agreement, read_frame};
pub use momentum::{
    Cci, LaguerreRsi, Linreg, Macd, Roc, Rsi, Stochastic, awesome_oscillator, cci, chop,
    coppock_curve, fisher_transform, kst, laguerre_rsi, linreg, macd, mom, roc, rsi,
    squeeze_momentum, stoch_rsi, stochastic, trix, vortex, williams_r,
};
pub use pivots::{PivotLevels, PivotMethod, pivot_levels};
pub use swing::{SwingPoints, Turns, swing_points};
pub use trend::{
    Dmi, ParabolicSar, Supertrend, SupertrendStart, adx, dmi, ichimoku, parabolic_sar, supertrend,
};
pub use volatility::{
    Atr, BollingerBands, StdDev, atr, bollinger_bands, chandelier_exit, donchian_channels,
    historical_volatility, keltner_channels, starc_bands, std_dev, true_range,
};
pub use volume::{
    Mfi, Obv, Vwap, VwapBands, ad, cmf, mfi, obv, pvt, session_anchors, vwap, vwap_anchored,
    vwap_bands,
};

/// Why an indicator refused its input. [`IndicatorError::code`] is the stable
/// code that crosses to Python and the API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndicatorError {
    /// A period or window below its minimum.
    BadPeriod,
    /// Fewer bars than the indicator accepts.
    TooShort {
        /// Bars the indicator needs.
        needed: usize,
        /// Bars it was given.
        got: usize,
    },
    /// Input series of different lengths.
    LengthMismatch,
    /// A price at or below zero where the formula takes a logarithm or ratio.
    NonPositivePrice,
    /// A parameter outside its range (a multiplier, offset, factor or the
    /// order of two periods).
    BadParameter,
}

impl IndicatorError {
    /// The stable code: `bad_period`, `too_short`, `length_mismatch`,
    /// `non_positive_price` or `bad_parameter`.
    pub const fn code(self) -> &'static str {
        match self {
            Self::BadPeriod => "bad_period",
            Self::TooShort { .. } => "too_short",
            Self::LengthMismatch => "length_mismatch",
            Self::NonPositivePrice => "non_positive_price",
            Self::BadParameter => "bad_parameter",
        }
    }
}

/// The result type of every batch indicator.
pub type IndicatorResult<T> = Result<T, IndicatorError>;

/// Refuses a period below `min`.
pub(crate) fn check_period(period: usize, min: usize) -> IndicatorResult<()> {
    if period < min {
        Err(IndicatorError::BadPeriod)
    } else {
        Ok(())
    }
}

/// Refuses a series shorter than `needed` bars.
pub(crate) fn check_len(got: usize, needed: usize) -> IndicatorResult<()> {
    if got < needed {
        Err(IndicatorError::TooShort { needed, got })
    } else {
        Ok(())
    }
}

/// Refuses series of different lengths and, when `needed` is above zero, a
/// series shorter than `needed`. Returns the common length.
pub(crate) fn check_same(series: &[&[f64]], needed: usize) -> IndicatorResult<usize> {
    let n = series.first().map_or(0, |s| s.len());
    if series.iter().any(|s| s.len() != n) {
        return Err(IndicatorError::LengthMismatch);
    }
    check_len(n, needed)?;
    Ok(n)
}

/// Refuses a series with a value at or below zero.
pub(crate) fn check_positive(values: &[f64]) -> IndicatorResult<()> {
    if values.iter().any(|v| *v <= 0.0) {
        Err(IndicatorError::NonPositivePrice)
    } else {
        Ok(())
    }
}

/// `None` as NaN, for building a batch result from a state type.
pub(crate) fn or_nan(value: Option<f64>) -> f64 {
    value.unwrap_or(f64::NAN)
}
