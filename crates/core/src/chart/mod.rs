//! Chart data contracts.
//!
//! The shapes a chart needs, the same wherever they are drawn, sent or kept:
//!
//! - [`indicator`]: indicator series from the compute route, with gaps.
//! - [`drawing`]: drawings and the versioned saved-drawing format.
//!
//! Every type reads today's JSON and writes it back value-equal; the golden
//! vectors under `crates/core/tests/vectors/chart/` hold real payloads.
//! Payloads that do not fit fail closed with a [`crate::contract::Fault`]
//! code. See [`crate::contract`] for how prices and times are carried.

pub mod drawing;
