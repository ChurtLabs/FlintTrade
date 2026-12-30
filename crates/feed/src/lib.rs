//! Live prices from a broker's feed, with no input or output.
//!
//! The engine host streams prices to the desk from a broker's own feed.
//! This crate is the part that needs no socket, no clock and no thread, so
//! every rule in it is tested without a network:
//!
//! - [`model`]: FlintTrade's common price model, the same for every
//!   broker: instruments by FlintTrade's exchange and token, exact
//!   decimals, IST.
//! - `decode` (the `upstox` feature, on by default): one Upstox V3
//!   message (the official SDK's prost types) into [`model::Frame`]: per instrument the last price, quantity and
//!   trade time, the previous close, volume, open interest, the Greeks and
//!   five depth levels; and the market status per segment. Every price
//!   becomes an exact [`flinttrade_core::Decimal`] the moment it is read;
//!   times are IST.
//! - [`price`]: reading a price off the wire without altering it.
//! - [`market`]: whether a feed is worth holding open now, from the
//!   instruments' venues' session hours, and when that changes.
//! - [`candle`]: one-minute OHLCV candles in IST, built from decoded quotes
//!   inside the venue's session hours.
//! - [`flow`]: what traded at each price, by who was in the hurry as far as
//!   it can be told, and the five levels as they stood.
//! - [`subscribe`]: which Upstox mode each instrument is held in, and the
//!   subscribe, change-mode and unsubscribe steps between what a
//!   connection holds and what is wanted, within Upstox's per-connection
//!   limits.
//!
//! Without the `upstox` feature the crate has no Upstox SDK in its tree
//! (no tokio, reqwest or aws-lc): the desk builds it that way for its
//! model and candles.
//!
//! The connection itself (the Upstox SDK's streamer: authorize, WebSocket,
//! subscription replay and reconnects) runs in the engine host,
//! `flinttrade-host`, which holds the access token. Nothing here places,
//! changes or cancels an order, and nothing here holds a credential.

pub mod candle;
#[cfg(feature = "upstox")]
pub mod decode;
pub mod error;
pub mod flow;
pub mod history;
pub mod listed;
pub mod market;
pub mod model;
pub mod price;
pub mod subscribe;

pub use error::FeedError;
