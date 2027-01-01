//! FlintTrade's strategies: one saved file, two views of it, one runner.
//!
//! - [`file`] is the saved strategy: a tree of settings, prices,
//!   calculations, rules, exits and test rules, stored as JSON.
//! - [`code`] writes that tree as text in Python's writing style and reads
//!   it back unchanged. The block editor works on the tree itself.
//! - [`words`] lists every word a strategy may use, for both editors.
//! - [`runner`] takes one finished candle at a time and answers with order
//!   requests. A backtest, Practice and Live all use it.
//! - [`orders`] is what passes between the runner and whoever fills its
//!   orders; [`plain`] is a simple filler for comparing an imported strategy
//!   with the platform it came from.
//!
//! Nothing here reads a file, the clock, the network or a key, and a
//! strategy can only ask for orders. The crate never sends one.

pub mod code;
pub mod file;
mod larger;
pub mod legs;
pub mod orders;
pub mod plain;
mod program;
pub mod runner;
mod series;
pub mod words;

pub use file::{Problem, StrategyFile};
pub use larger::candles_of;
pub use runner::Runner;
