//! The maths of the trade journal: what recorded fills add up to. Nothing
//! here sends an order, reads a clock or opens a file.
//!
//! - [`money`]: money as exact decimals, read from floats and JSON;
//! - [`review`]: the trade review over recorded fills (win rate, profit
//!   factor, streaks, the calendar's days), as the desk's Journal shows it;
//! - [`forward`]: a strategy's own Practice fills as trades, with its score.

pub mod forward;
pub mod money;
pub mod review;

/// The most characters the note of a day holds.
pub const MOST_NOTE_CHARACTERS: usize = 100_000;
