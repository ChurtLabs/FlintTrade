//! Dhan: signing in and reading the account, over FlintTrade's own client,
//! as Dhan has no official Rust SDK. [`DhanAccount`] cannot write; orders
//! are not here yet.

mod account;
mod client;
mod reads;

pub use account::DhanAccount;
