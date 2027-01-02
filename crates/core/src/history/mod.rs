//! Past prices: how a download is split into the parts a broker accepts, and
//! how bars are grouped into a larger interval.
//!
//! Like the rest of the crate this does no input or output: the broker
//! calls, the stores and the clock stay with the caller.

pub mod aggregate;
pub mod chunks;
