//! Error types for the backtest engine.

use thiserror::Error;

/// All errors that can be produced by the backtest engine.
///
/// The Python bindings raise every variant as `ValueError` with this
/// diagnostic as its message, so the wording is part of today's Python API.
#[derive(Debug, Error)]
pub enum EngineError {
    /// Invalid aligned input to a simulator or strategy run. The message is
    /// the whole diagnostic.
    #[error("{message}")]
    InvalidInput { message: String },

    #[error("input length mismatch: expected {expected}, got {got}")]
    LengthMismatch { expected: usize, got: usize },

    #[error("empty input: {context}")]
    EmptyInput { context: &'static str },

    #[error("invalid parameter: {message}")]
    InvalidParameter { message: String },

    /// Invalid configuration or aligned input for a spread simulation.
    #[error("{message}")]
    InvalidSpreadInput { message: String },

    #[error("insufficient data: need at least {required} bars, got {got}")]
    InsufficientData { required: usize, got: usize },

    #[error("Cholesky decomposition failed: matrix is not positive semi-definite")]
    CholeskyFailed,

    #[error("Monte Carlo simulation failed: {reason}")]
    SimulationError { reason: String },
}

impl EngineError {
    /// Shorthand for [`EngineError::InvalidInput`].
    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self::InvalidInput {
            message: message.into(),
        }
    }
}
