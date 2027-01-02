//! Turns strategies from other platforms into FlintTrade's strategy file.
//!
//! [`pine`] reads TradingView's Pine Script, [`python`] scripts and notebooks
//! for Python's trading libraries, [`flow`] OpenAlgo's Flow workflows,
//! [`amibroker`] AmiBroker's formulas, [`chartink`] Chartink's scans, and
//! [`tradetron`] and [`algotest`] those platforms' option strategies.
//! [`Platform::guess`] tells them apart by their text.
//!
//! An import is a [`StrategyFile`] and a [`Report`] that marks every line of
//! the original as converted, changed, not converted or left out. A line that
//! affects orders and could not be converted stays in the file as
//! [`Action::NotConverted`](flinttrade_strategy::file::Action::NotConverted),
//! and a file with one never runs. Nothing is guessed: a difference that can
//! change a trade is named on its line.
//!
//! [`draft`] is for the platforms with no reader here: an AI rewrites the
//! strategy, and its answer is checked like any other import. [`secrets`]
//! takes keys out of a script before that, and [`files`] reads the files such
//! a strategy comes in.
//!
//! [`compare`] then sets the import's trades against the trade list of the
//! platform it came from.
//!
//! Nothing here opens a file, the clock or the network, and the original is
//! only read, never run.

use flinttrade_core::Decimal;
use flinttrade_strategy::StrategyFile;
use flinttrade_strategy::file::CandleSize;

pub mod algotest;
pub mod amibroker;
pub mod chartink;
pub mod compare;
pub mod draft;
mod fence;
pub mod files;
pub mod flow;
mod legs;
pub mod pine;
mod platform;
pub mod python;
mod report;
pub mod secrets;
#[cfg(test)]
mod seen;
mod symbols;
pub mod tradetron;

pub use platform::Platform;
pub use report::{Line, Mark, Report};

/// What a script does not say about itself.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    /// The chart's candle.
    pub candle: CandleSize,
    /// The price step of the instrument it ran on. Exits given in ticks need
    /// it.
    pub tick: Option<Decimal>,
}

/// An imported strategy.
#[derive(Debug, Clone, PartialEq)]
pub struct Import {
    /// The strategy; `None` when the text is not one.
    pub strategy: Option<StrategyFile>,
    /// What happened to each line.
    pub report: Report,
    /// The money the original's test starts with, for sizes given as a part
    /// of the account.
    pub start_money: Option<Decimal>,
}
