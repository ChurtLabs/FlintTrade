//! Zerodha: signing in, reading the account and its orders, over its
//! official Kite Connect SDK. [`ZerodhaAccount`] cannot write;
//! [`ZerodhaAdapter`] places, changes and cancels, behind the router.
//!
//! The SDK's own answer types hold amounts as floats and fail on a field
//! they do not expect, so its untyped answers are read here, field by field.

mod account;
mod adapter;
mod flatten;
mod orders;
mod reads;

pub use account::ZerodhaAccount;
pub use adapter::{KiteWire, ZerodhaAdapter};
