//! Groww: signing in and reading the account, over FlintTrade's own client,
//! as Groww has no official Rust SDK. [`GrowwAccount`] cannot write; orders
//! are not here yet.

mod account;
mod client;
mod reads;

pub use account::GrowwAccount;
