//! L3: the Greeks limits.
//!
//! The portfolio's absolute net delta and absolute net vega must each stay
//! at or under its limit (defaults 500 and 10,000). Delta is checked first.
//! Greeks are floats; a NaN Greek passes, as it compares with nothing.

use super::{LayerResult, Refusal};

/// The engine's net-delta limit, either side of zero.
pub const DEFAULT_MAX_NET_DELTA: f64 = 500.0;
/// The engine's net-vega limit, either side of zero.
pub const DEFAULT_MAX_NET_VEGA: f64 = 10_000.0;

/// L3's settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// The net-delta limit.
    pub max_net_delta: f64,
    /// The net-vega limit.
    pub max_net_vega: f64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_net_delta: DEFAULT_MAX_NET_DELTA,
            max_net_vega: DEFAULT_MAX_NET_VEGA,
        }
    }
}

/// L3's verdict.
#[must_use]
pub fn check(limits: &Limits, net_delta: f64, net_vega: f64) -> LayerResult {
    if net_delta.abs() > limits.max_net_delta {
        return LayerResult::fail(Refusal::NetDeltaAboveLimit {
            delta: net_delta,
            limit: limits.max_net_delta,
        });
    }
    if net_vega.abs() > limits.max_net_vega {
        return LayerResult::fail(Refusal::NetVegaAboveLimit {
            vega: net_vega,
            limit: limits.max_net_vega,
        });
    }
    LayerResult::pass(super::Layer::Portfolio)
}
