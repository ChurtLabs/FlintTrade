//! TradeSmart: signing in, reading the account and its orders, over its
//! official SDK for its API V2. [`TradeSmartAccount`] cannot write;
//! [`TradeSmartAdapter`] places, changes and cancels, behind the router.
//!
//! The SDK's own answer types leave out a figure they cannot read, so its
//! answers are read here from the text TradeSmart sent, field by field.

mod account;
mod adapter;
mod flatten;
mod orders;
mod reads;

pub use account::TradeSmartAccount;
pub use adapter::TradeSmartAdapter;
