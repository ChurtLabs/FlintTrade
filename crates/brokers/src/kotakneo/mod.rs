//! Kotak Neo: signing in, reading the account and sending orders, over
//! FlintTrade's own client, as Kotak has no official Rust SDK.
//! [`KotakNeoAccount`] cannot write; [`KotakNeoAdapter`] does.

mod account;
mod adapter;
mod client;
mod flatten;
mod orders;
mod reads;

pub use account::KotakNeoAccount;
pub use adapter::KotakNeoAdapter;
pub use client::KotakNeoWire;
