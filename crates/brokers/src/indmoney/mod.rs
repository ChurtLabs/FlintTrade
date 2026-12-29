//! INDmoney: signing in and reading the account through its INDstocks API,
//! over FlintTrade's own client, as INDmoney has no official Rust SDK.
//! [`IndMoneyAccount`] cannot write; orders are not here yet.

mod account;
mod client;
mod reads;

pub use account::IndMoneyAccount;
