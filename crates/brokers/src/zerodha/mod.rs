//! Zerodha: signing in and reading the account, over its official Kite
//! Connect SDK. [`ZerodhaAccount`] cannot write; orders are not here yet.
//!
//! The SDK's own answer types hold amounts as floats and fail on a field
//! they do not expect, so its untyped answers are read here, field by field.

mod account;
mod reads;

pub use account::ZerodhaAccount;
