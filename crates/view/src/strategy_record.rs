//! What a saved strategy has done on the Practice account
//! ([`crate::engine::route::strategy_record`]). It stays when that account
//! is started afresh.

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use serde::Deserialize;

/// The engine's answer, inside an [`Answer`](crate::engine::Answer).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct StrategyRecord {
    /// One for each version, settings and contract it ran with; the one that
    /// did something last comes first.
    pub versions: Vec<RecordOf>,
}

/// What one version did with one contract.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RecordOf {
    /// The saved version.
    pub version: i64,
    /// Its name then.
    pub name: String,
    /// The settings that were changed for the run.
    #[serde(default)]
    pub settings: serde_json::Value,
    /// The exchange's code.
    pub exchange: String,
    /// What it traded.
    pub symbol: String,
    /// `MIS`, `CNC` or `NRML`.
    pub product: String,
    /// The first thing it did.
    #[serde(default)]
    pub from: Option<IstDateTime>,
    /// The last.
    #[serde(default)]
    pub to: Option<IstDateTime>,
    /// How it did, over every trade.
    pub score: Score,
    /// Its last trades, the newest first.
    pub trades: Vec<RecordTrade>,
}

/// How a strategy did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Score {
    /// Closed trades with a known result.
    pub trades: u64,
    /// Of those, the ones that made money after charges.
    pub wins: u64,
    /// What they made or lost together, after charges.
    pub net: Decimal,
    /// Their charges.
    pub charges: Decimal,
    /// The best one.
    pub best: Decimal,
    /// The worst one.
    pub worst: Decimal,
    /// The deepest fall from a high, above zero.
    pub worst_fall: Decimal,
    /// Trades closed from outside at a price nobody knows; not counted.
    pub unknown: u64,
    /// Entries not closed in their run; not counted.
    pub open: u64,
    /// Entries placed.
    pub entries: u64,
    /// Entries not placed, by why.
    #[serde(default)]
    pub refused: BTreeMap<String, u64>,
}

/// One closed trade.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RecordTrade {
    /// It bought first.
    pub is_long: bool,
    /// Units.
    pub units: Decimal,
    /// When it opened.
    pub opened: IstDateTime,
    /// At what price.
    pub entry: Decimal,
    /// When it closed.
    pub closed: IstDateTime,
    /// At what price, when known.
    pub exit: Option<Decimal>,
    /// The charges of both sides.
    pub charges: Decimal,
    /// What it made or lost after charges, when known.
    pub result: Option<Decimal>,
    /// Why it closed, by code.
    pub reason: String,
}
