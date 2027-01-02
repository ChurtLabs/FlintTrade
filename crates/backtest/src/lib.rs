//! FlintTrade's backtests: a strategy run on past candles, and the checks for
//! whether what it made is more than luck.
//!
//! - [`replay`]: a dated replay of one contract that shows a strategy only
//!   what was known, with that day's lots and charges, for rules in code or a
//!   strategy file.
//! - [`proof`]: tests on later dates, a count of every try and eight checks
//!   for whether a result is more than luck.
//! - [`playbooks`]: example sets of trading rules, ready to test.
//! - [`library`]: the ready strategies, with what their own tests gave.
//! - [`money`]: prices, fills, charges, profit and equity as exact decimals.
//! - [`random`]: random numbers that repeat from their seed.

pub mod library;
pub mod money;
pub mod playbooks;
pub mod proof;
pub mod random;
pub mod replay;
