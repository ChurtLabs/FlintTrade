//! Delta Exchange: signing in and reading the account, over FlintTrade's own
//! client, as Delta has no Rust SDK. [`DeltaAccount`] cannot write; orders
//! are not here yet.
//!
//! Quantities are contracts, never coins, and money is in the contract's own
//! currency, never rupees: a [`Position`] carries both what one contract is
//! worth and the currency.
//!
//! [`Position`]: flinttrade_core::accounts::book::Position

mod account;
mod client;
mod reads;

pub use account::DeltaAccount;
