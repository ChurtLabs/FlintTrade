//! The code view: a strategy as text in Python's writing style.
//!
//! ```text
//! strategy("EMA cross", candle="15m", holding="intraday")
//!
//! fast = setting(9, min=2, max=50)
//! trend = ema(close, fast)
//!
//! exits(square_off="15:15")
//!
//! def on_candle():
//!     # Only before lunch.
//!     if crosses_above(close, trend) and time < "12:00":
//!         buy(lots=1, stop=2 * atr(14))
//! ```
//!
//! It is read here, in Rust, and never run as Python. [`write`] and [`read`]
//! are exact opposites for any strategy that passes its checks: comments,
//! names and settings all come back as they were. Only spacing, blank lines
//! and brackets that change nothing are tidied.

mod lex;
mod parse;
mod print;

pub use parse::{Lines, Mistake, read, read_value, read_with_lines};
pub use print::{write, write_value};
