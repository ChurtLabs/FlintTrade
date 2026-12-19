//! Upstox's V3 market data feed, with no input or output.
//!
//! The desk shows prices from a broker's own feed. This crate is the part of
//! the Upstox feed that needs no socket, no clock and no thread, so every
//! rule in it is tested without a network:
//!
//! - [`proto`]: the protobuf types of `MarketDataFeedV3.proto`, checked in.
//! - [`decode`]: one binary frame into [`decode::Frame`]: per instrument key
//!   the last price, quantity and trade time, the previous close, volume,
//!   open interest, the Greeks and five depth levels; and the market status
//!   per segment. Every price becomes an exact [`flinttrade_core::Decimal`]
//!   on the tick grid the moment it is read; times are IST.
//! - [`price`]: the tick sizes prices are rounded to.
//! - [`candle`]: one-minute OHLCV candles in IST, built from decoded quotes
//!   inside the venue's session hours.
//! - [`subscribe`]: the subscribe, change-mode and unsubscribe requests that
//!   move a connection from the keys it has to the keys wanted, within
//!   Upstox's per-connection limits.
//!
//! The connection itself (asking the engine for a one-time feed address,
//! the WebSocket, reconnects) belongs to the desk. Nothing here places,
//! changes or cancels an order, and nothing here holds a credential.

pub mod candle;
pub mod decode;
pub mod error;
pub mod price;
pub mod proto;
pub mod subscribe;

pub use error::FeedError;
