//! Chart data contracts.
//!
//! The shapes a chart needs, the same for the terminal's chart today and the
//! desk's native chart later, and read and written the same way by Python
//! through `flinttrade-py`:
//!
//! - [`bar`]: candle series.
//! - [`indicator`]: indicator series from the compute route, with gaps.
//! - [`oi`]: the open-interest overlay.
//! - [`drawing`]: drawings and the versioned saved-drawing format.
//! - [`layout`]: the saved view and the per-user chart preferences.
//!
//! Every type reads today's JSON and writes it back value-equal; the golden
//! vectors under `crates/core/tests/vectors/chart/` hold real payloads.
//! Payloads that do not fit fail closed with a [`crate::contract::Fault`]
//! code. See [`crate::contract`] for how prices and times are carried.

pub mod bar;
pub mod drawing;
pub mod indicator;
pub mod layout;
pub mod oi;
