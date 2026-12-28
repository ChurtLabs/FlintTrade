//! The desk's connection to Unsloth Studio, below the GPUI model that holds
//! it (the desk's `StudioRunner`).
//!
//! - [`net`]: a plain TCP or TLS connection to the address the user gives.
//! - [`order_link`]: handing the engine the decision model the user chose.
//! - [`stream`]: Studio's chat and training streams, read as they arrive.

pub mod net;
pub mod order_link;
pub mod stream;
