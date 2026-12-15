//! The screener's option-chain analytics: open-interest positioning, the IV
//! smile and term structure, the straddle simulations, the futures basis,
//! OI walls and gamma density, and portfolio aggregates.
//!
//! These are moved from the screener's Python (`oi_analysis`, `oi_profile`,
//! `oi_analytics`, `iv_smile`, `iv_analysis`, `straddle_pnl`,
//! `straddle_simulator`, `synthetic_future`, `cash_future_arbitrage`, `gex`,
//! `gamma_density`, `greeks` and `portfolio_greeks`) and give the same
//! answers to the last bit: where Python rounds, these round the same way
//! ([`num`] reproduces `round`, `np.round`, float `sum`, `math.fsum`,
//! `max`/`min` with a key and stable sorts). The vectors in
//! `tests/vectors/chain/` hold Python's answers; `docs/RUST.md` lists the
//! few deliberate differences.
//!
//! Like the rest of `options`, nothing here reads the clock or does input
//! or output, and nothing formats display text: signals and directions are
//! codes, and where Python handed back an input row these answer its
//! position.
//!
//! Open interest and volume are whole numbers (`i64`). A total past `i64`
//! is [`ChainError::Overflow`] where Python's integers would carry on.

pub mod analytics;
pub mod basis;
pub mod gamma;
pub mod num;
pub mod portfolio;
pub mod positioning;
pub mod smile;
pub mod straddle;

use crate::codes::codes;

codes! {
    /// Why a chain calculation has no answer.
    ChainError, "chain error" {
        /// An open-interest or volume total does not fit 64 bits.
        Overflow => "OVERFLOW",
        /// A figure that must be finite is NaN or infinite, such as an IV
        /// reading or a close to round to a strike.
        NotFinite => "NOT_FINITE",
        /// `math.fsum` overflowed in the middle of a sum.
        IntermediateOverflow => "INTERMEDIATE_OVERFLOW",
        /// `math.fsum` met both infinities.
        InfMinusInf => "INF_MINUS_INF",
    }
}

impl From<num::FsumError> for ChainError {
    fn from(error: num::FsumError) -> Self {
        match error {
            num::FsumError::Overflow => Self::IntermediateOverflow,
            num::FsumError::InfMinusInf => Self::InfMinusInf,
        }
    }
}

/// One strike of an option chain, as the screener's `StrikeData` holds it.
/// IVs are in percent (`14.5` is 14.5%).
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ChainRow {
    /// Strike price.
    pub strike: f64,
    /// Call open interest.
    pub ce_oi: i64,
    /// Put open interest.
    pub pe_oi: i64,
    /// Call volume.
    pub ce_volume: i64,
    /// Put volume.
    pub pe_volume: i64,
    /// Call implied volatility, percent; 0 when missing.
    pub ce_iv: f64,
    /// Put implied volatility, percent; 0 when missing.
    pub pe_iv: f64,
    /// Call delta.
    pub ce_delta: f64,
    /// Put delta.
    pub pe_delta: f64,
    /// Call gamma.
    pub ce_gamma: f64,
    /// Put gamma.
    pub pe_gamma: f64,
    /// Call last traded price.
    pub ce_ltp: f64,
    /// Put last traded price.
    pub pe_ltp: f64,
}

/// Python's `sum` of whole numbers, checked.
pub(crate) fn total(values: impl IntoIterator<Item = i64>) -> Result<i64, ChainError> {
    values
        .into_iter()
        .try_fold(0_i64, |acc, v| acc.checked_add(v))
        .ok_or(ChainError::Overflow)
}

/// `a - b` on whole numbers, checked.
pub(crate) fn diff(a: i64, b: i64) -> Result<i64, ChainError> {
    a.checked_sub(b).ok_or(ChainError::Overflow)
}

/// `a + b` on whole numbers, checked.
pub(crate) fn add(a: i64, b: i64) -> Result<i64, ChainError> {
    a.checked_add(b).ok_or(ChainError::Overflow)
}
