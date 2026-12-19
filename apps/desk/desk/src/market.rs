//! The desk's market as a GPUI model, which every market widget observes.
//!
//! There is no broker price feed yet, so the shipped desk holds no market:
//! [`Market::feed`] is `None`, nothing ticks, and every market widget shows
//! its empty state. The tests build their market from the test data in
//! [`crate::feed`] ([`crate::feed::Feed::test_market`]).

use crate::feed::Feed;

/// The desk's market.
pub struct Market {
    /// The prices, when a source provides them. Always `None` in the
    /// shipped desk.
    pub feed: Option<Feed>,
}

impl Market {
    /// A desk with no market data.
    #[must_use]
    pub const fn empty() -> Self {
        Self { feed: None }
    }
}
