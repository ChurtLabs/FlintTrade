//! INDmoney: signing in, reading the account and sending orders through its
//! INDstocks API, over FlintTrade's own client, as INDmoney has no official
//! Rust SDK. [`IndMoneyAccount`] cannot write; [`IndMoneyAdapter`] does.

mod account;
mod adapter;
mod client;
mod flatten;
mod orders;
mod reads;

pub use account::IndMoneyAccount;
pub use adapter::IndMoneyAdapter;
pub use client::IndMoneyWire;
