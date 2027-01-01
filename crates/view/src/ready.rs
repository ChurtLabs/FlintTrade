//! The ready strategies ([`crate::engine::route::READY_STRATEGIES`]): trading
//! rules to read and copy, each with what came of its test, a loss included.

use serde::Deserialize;

/// The engine's answer, inside an [`Answer`](crate::engine::Answer).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ReadyStrategies {
    /// What each was tested on.
    pub tested_on: TestedOn,
    /// Every one.
    pub strategies: Vec<Ready>,
}

/// What they were tested on.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TestedOn {
    /// The first day, `2023-01-11`.
    pub from: String,
    /// The last.
    pub to: String,
    /// The shares' codes.
    pub shares: Vec<String>,
    /// Rupees for each.
    pub money_each: i64,
}

/// One of them.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Ready {
    /// Its short name, which never changes.
    pub code: String,
    /// Its name.
    pub name: String,
    /// How it works.
    pub works: String,
    /// When it loses.
    pub loses: String,
    /// The candle it reads: `1d`, `15m`.
    pub candle: String,
    /// It holds nothing overnight.
    pub closes_each_day: bool,
    /// Its rules as text.
    pub text: String,
    /// What came of its test.
    pub result: ReadyResult,
}

/// What came of a test.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ReadyResult {
    /// It passed every check.
    pub passed: bool,
    /// The checks it failed, by code.
    pub failed: Vec<String>,
    /// How many trades it made.
    pub trades: u64,
    /// Rupees made or lost after every cost.
    pub net: i64,
    /// What the simple rule made on the same days: holding the shares or,
    /// for one that closes each day, buying each morning and selling each
    /// afternoon.
    pub simple: i64,
    /// It did better than the simple rule, by more than luck explains.
    pub beats_simple: bool,
    /// The part of random entries that did better, from 0 to 1.
    pub random_did_better: f64,
}
