//! Where a Practice position closes by itself, as the engine keeps it
//! ([`crate::engine::route::POSITION_EXITS`]): at a stop, at a target or at a
//! time of day, all of it or a part.

use flinttrade_core::Decimal;
use serde::{Deserialize, Serialize};

/// The most exits one position has.
pub const MOST_EXITS: usize = 20;

/// Every exit, the first set first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PositionExits {
    /// The exits.
    pub exits: Vec<PositionExit>,
}

/// The same contract's later expiries
/// ([`crate::engine::route::ROLL_EXPIRIES`]), the soonest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaterExpiries {
    /// The expiries.
    pub expiries: Vec<LaterExpiry>,
}

/// One of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaterExpiry {
    /// Its day.
    #[serde(with = "crate::engine::iso_day")]
    pub expiry: time::Date,
    /// The contract that expires then.
    pub symbol: String,
}

/// How far an exit has come.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitState {
    /// The order it came with has not filled.
    WaitingForEntry,
    /// Watched against its prices and its time.
    Watching,
    /// The position has no price of the last minutes, or its market is shut.
    WaitingForPrices,
    /// One was reached: it is being closed.
    Closing,
    /// It has tried for a minute and goes on trying.
    NotClosed,
    /// One was reached, and it has closed.
    Closed,
    /// The position was closed another way.
    Ended,
    /// A state this version doesn't know.
    #[default]
    #[serde(other)]
    Unknown,
}

/// What was reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitReason {
    /// The stop.
    Stop,
    /// The target.
    Target,
    /// The time.
    Time,
}

/// One exit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PositionExit {
    /// Its number.
    pub id: i64,
    /// How far it has come.
    #[serde(default)]
    pub state: ExitState,
    /// The exchange segment.
    pub exchange: String,
    /// The symbol as the exchange writes it.
    pub symbol: String,
    /// The product.
    pub product: String,
    /// The units it closes; `None` for all there are.
    #[serde(default)]
    pub quantity: Option<u64>,
    /// The price at which a loss is stopped.
    #[serde(default)]
    pub stop: Option<Decimal>,
    /// The price at which a profit is taken.
    #[serde(default)]
    pub target: Option<Decimal>,
    /// How far from the fill the stop will be.
    #[serde(default)]
    pub stop_gap: Option<Decimal>,
    /// How far from the fill the target will be.
    #[serde(default)]
    pub target_gap: Option<Decimal>,
    /// When it closes, in milliseconds since 1970.
    #[serde(default)]
    pub at_ms: Option<i64>,
    /// What was reached.
    #[serde(default)]
    pub reason: Option<ExitReason>,
}
