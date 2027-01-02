//! Option-chain analytics: open-interest positioning and changes, the IV
//! smile, gamma density, and portfolio aggregates.
//!
//! Like the rest of `options`, nothing here reads the clock or does input
//! or output, and nothing formats display text: signals and directions are
//! codes.
//!
//! Open interest and volume are whole numbers (`i64`). A total past `i64`
//! is [`ChainError::Overflow`].

pub mod analytics;
pub mod gamma;
pub mod num;
pub mod portfolio;
pub mod positioning;
pub mod smile;

use crate::codes::codes;

codes! {
    /// Why a chain calculation has no answer.
    ChainError, "chain error" {
        /// An open-interest or volume total does not fit 64 bits.
        Overflow => "OVERFLOW",
        /// A figure that must be finite is NaN or infinite, such as an IV
        /// reading or a close to round to a strike.
        NotFinite => "NOT_FINITE",
    }
}

/// One strike of an option chain.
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

/// The sum of whole numbers, checked.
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
