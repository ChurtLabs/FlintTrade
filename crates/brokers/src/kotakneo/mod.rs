//! Kotak Neo: signing in and reading the account, over FlintTrade's own
//! client, as Kotak has no official Rust SDK. [`KotakNeoAccount`] cannot
//! write; orders are not here yet.

mod account;
mod client;
mod reads;

pub use account::KotakNeoAccount;
