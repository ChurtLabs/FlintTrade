//! The trade journal: what `flinttrade_journal` computed in Python.
//!
//! The journal records trades the trader made and reads them back; it never
//! sends an order. This module holds its logic with no input or output:
//!
//! - [`entry`]: an entry's side and quality checks, its P&L and P&L percent;
//! - [`money`]: money as exact decimals, falling back to Python's float
//!   arithmetic where a value is not finite or does not fit;
//! - [`isotime`]: Python's `datetime.fromisoformat`, `isoformat` and
//!   `fromtimestamp` in IST, which the journal's stored times go through;
//! - [`stats`], [`csv`], [`tags`], [`notes`]: the journal's statistics, CSV
//!   export, stored tags and daily-note listing;
//! - [`import`]: reading one broker tradebook row;
//! - [`screenshot`]: screenshot data URLs and their base64;
//! - [`analytics`]: order execution analytics (fill rate, slippage, speed);
//! - [`tracker`] and [`logger`]: the P&L tracker and the trade logger's sums;
//! - [`review`]: the trade review over recorded fills (win rate, profit
//!   factor, streaks, the calendar's days), as the desk's Journal shows it;
//! - [`forward`]: a strategy's own Practice fills as trades, with its score.
//!
//! Records that come from Python callers (tradebook rows, orders, trades,
//! positions) cross as tagged JSON (see [`crate::brokers::reads`]), so a
//! value is read the way Python read it. Answers are codes and numbers: the
//! messages the journal shows stay with the Python routes.
//!
//! Money (P&L, totals, fees, drawdown, slippage) is worked in exact decimals
//! on each float's shortest text, where Python added and multiplied binary
//! floats: `0.3 - 0.1` is `0.2`, not `0.19999999999999998`. A value that is
//! not finite, or does not fit a 96-bit decimal with at most 28 places, sends
//! that answer back to Python's float arithmetic, so NaN and infinity read as
//! they did. docs/RUST.md lists this as the `journal-money-decimal` row.

pub mod analytics;
pub mod csv;
pub mod entry;
pub mod forward;
pub mod import;
pub mod isotime;
pub mod logger;
pub mod money;
pub mod notes;
pub mod pytext;
pub mod review;
pub mod screenshot;
pub mod stats;
pub mod tags;
pub mod tracker;

use serde::Serialize;

/// The Python exception a journal read stands for, where Python raised one.
///
/// Python callers get the same exception class back; the journal's own
/// messages are not part of the core.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Raise {
    /// `TypeError`: a value of the wrong type (`float(None)`, `None > 0`).
    Type,
    /// `ValueError`: a value of the right type that does not read (`float("x")`).
    Value,
    /// `AttributeError`: a record that is not a dict.
    Attribute,
    /// `OverflowError`: a number past a float or a timestamp past `time_t`.
    Overflow,
    /// `OSError`: a timestamp whose year the C library cannot hold.
    Os,
    /// An object of the caller's own class whose `str()` only Python can
    /// write. Python callers get `TypeError`.
    ObjectText,
}

impl Raise {
    /// The stable code for the exception.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Type => "type_error",
            Self::Value => "value_error",
            Self::Attribute => "attribute_error",
            Self::Overflow => "overflow_error",
            Self::Os => "os_error",
            Self::ObjectText => "object_text",
        }
    }
}
