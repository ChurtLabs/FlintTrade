//! TradeSmart: signing in and reading the account, over its official SDK for
//! its API V2. [`TradeSmartAccount`] cannot write; orders are not here yet.
//!
//! The SDK's own answer types leave out a figure they cannot read, so its
//! answers are read here from the text TradeSmart sent, field by field.

mod account;
mod reads;

pub use account::TradeSmartAccount;
