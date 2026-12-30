//! Groww: signing in, reading the account and sending orders, over
//! FlintTrade's own client, as Groww has no official Rust SDK.
//! [`GrowwAccount`] cannot write; [`GrowwAdapter`] does.

mod account;
mod adapter;
mod client;
mod flatten;
mod orders;
mod reads;
mod smart;

pub use account::GrowwAccount;
pub use adapter::GrowwAdapter;
pub use client::GrowwWire;
