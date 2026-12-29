//! Delta Exchange: signing in, reading the account and sending orders, over
//! FlintTrade's own client, as Delta has no Rust SDK. [`DeltaAccount`] cannot
//! write; [`DeltaAdapter`] does.
//!
//! Quantities are contracts, never coins, and money is in the contract's own
//! currency, never rupees: a [`Position`] carries both what one contract is
//! worth and the currency.
//!
//! [`Position`]: flinttrade_core::accounts::book::Position

mod account;
mod adapter;
mod client;
mod flatten;
mod orders;
mod reads;

pub use account::DeltaAccount;
pub use adapter::DeltaAdapter;
pub use client::DeltaWire;
