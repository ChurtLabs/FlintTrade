//! What a test of an option strategy of several legs, or of the wheel, found
//! ([`crate::engine::route::OPTION_TESTS`],
//! [`crate::engine::route::WHEEL_TESTS`]).

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;
use serde::Deserialize;

/// The result of either.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OptionResult {
    /// Of several legs.
    Options(Rounds),
    /// Of the wheel.
    Wheel(Wheel),
}

/// What an option strategy did, round by round.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Rounds {
    /// Its short name: `iron_condor`.
    pub shape: String,
    /// Made or lost after charges.
    pub net: Decimal,
    /// The charges.
    pub charges: Decimal,
    /// What the worse prices cost.
    pub slippage: Decimal,
    /// Rounds that made money.
    pub won: u64,
    /// The worst round; none when there was none.
    pub worst: Option<Decimal>,
    /// How often rounds with no edge would do this well, from 0 to 1.
    pub luck: f64,
    /// The days nothing was traded, by why.
    #[serde(default)]
    pub skipped: BTreeMap<String, u64>,
    /// Legs closed at their last known price, as they no longer traded.
    #[serde(default)]
    pub untraded_closes: u64,
    /// Orders counted without brokerage.
    #[serde(default)]
    pub brokerage_left_out: u64,
    /// Every round, the oldest first.
    pub rounds: Vec<Round>,
}

/// One round, from its entry to its end.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Round {
    /// When it opened.
    pub opened_at: IstDateTime,
    /// When it closed.
    pub closed_at: IstDateTime,
    /// The expiry of its options, `2026-11-24`.
    pub expiry: String,
    /// What ended it: `stop`, `target`, `trail`, `time` or `expiry`.
    pub ended: String,
    /// The premium taken in, or paid when below zero.
    pub premium: Decimal,
    /// Made or lost after charges.
    pub net: Decimal,
    /// Its options.
    pub legs: Vec<Leg>,
}

/// One option of a round.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Leg {
    /// The option.
    pub symbol: String,
    /// Bought or sold first.
    pub side: Side,
    /// Units.
    pub units: Decimal,
    /// The price it opened at.
    pub entry: Decimal,
    /// The price it closed at.
    pub exit: Decimal,
}

/// What the wheel did.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Wheel {
    /// Made or lost after charges, the shares still held included.
    pub net: Decimal,
    /// The charges.
    pub charges: Decimal,
    /// What simply buying the same shares would have made.
    pub holding: Decimal,
    /// Shares held at the end.
    pub shares: u64,
    /// The days nothing was traded, by why.
    #[serde(default)]
    pub skipped: BTreeMap<String, u64>,
    /// Orders counted without brokerage.
    #[serde(default)]
    pub brokerage_left_out: u64,
    /// Every step, the oldest first.
    pub steps: Vec<Step>,
}

/// One step of the wheel.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Step {
    /// When.
    pub at: IstDateTime,
    /// What: `sold_put`, `took_shares` and so on.
    pub step: String,
    /// The option.
    pub symbol: String,
    /// The option's price, or the strike when shares moved.
    pub price: Decimal,
    /// Units.
    pub units: u64,
}
