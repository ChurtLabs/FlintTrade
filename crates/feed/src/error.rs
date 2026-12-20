//! What can go wrong reading the feed or planning a subscription.

use crate::subscribe::Mode;

/// A frame that could not be read, or a request that cannot be sent.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FeedError {
    /// The bytes are not a feed message.
    #[error("the feed frame could not be read: {0}")]
    Malformed(String),
    /// A tick size that is zero or negative.
    #[error("a tick size must be more than zero")]
    BadTick,
    /// An instrument key that is not `SEGMENT|TOKEN` for a segment
    /// FlintTrade knows.
    #[error("{0:?} is not an instrument FlintTrade can name on Upstox")]
    BadKey(String),
    /// A mode Upstox does not take, or one FlintTrade cannot use.
    #[error("{0:?} is not a feed mode FlintTrade can subscribe in")]
    ModeNotSupported(String),
    /// More keys in one mode than a connection may hold.
    #[error("{wanted} instruments in {mode} mode is more than the {limit} one connection may hold")]
    OverLimit {
        /// The mode.
        mode: Mode,
        /// How many keys were wanted in it.
        wanted: usize,
        /// The most one connection may hold in it, given the other modes in use.
        limit: usize,
    },
}
