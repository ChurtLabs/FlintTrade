//! The desk's panels. Each one is a dock panel that the saved layout can
//! rebuild by name.

pub mod chain;
pub mod chart;
pub mod order;

/// Notified whenever a panel's saved state changes, so the workspace writes
/// the layout file.
pub struct SaveRequest;
