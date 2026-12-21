//! The desk's connection to Unsloth Studio, below the GPUI model that holds
//! it (the desk's `StudioRunner`).
//!
//! - [`net`]: a plain TCP or TLS connection to the address the user gives.
//! - [`stream`]: Studio's chat and training streams, read as they arrive.

pub mod net;
pub mod stream;
