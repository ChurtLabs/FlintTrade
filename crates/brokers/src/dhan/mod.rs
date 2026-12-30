//! Dhan: signing in, reading the account and sending orders, over
//! FlintTrade's own client, as Dhan has no official Rust SDK.
//! [`DhanAccount`] cannot write; [`DhanAdapter`] does.

mod account;
mod adapter;
mod client;
mod flatten;
mod orders;
mod reads;

pub use account::DhanAccount;
pub use adapter::DhanAdapter;
pub use client::DhanWire;
