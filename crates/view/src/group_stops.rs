//! One stop for a group of Practice positions, as the engine keeps it
//! ([`crate::engine::route::GROUP_STOPS`]). Every amount is in rupees and
//! before charges.

use flinttrade_core::Decimal;
use serde::{Deserialize, Serialize};

/// The most positions one group has.
pub const MOST_LEGS: usize = 20;

/// Every group, the first set first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupStops {
    /// The groups.
    pub groups: Vec<GroupStop>,
}

/// How far a group has come.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupState {
    /// Watched against its amounts.
    Watching,
    /// A position has no price of today, or its market is shut.
    WaitingForPrices,
    /// An amount was reached: its positions are being closed.
    Closing,
    /// It has tried for a minute and goes on trying.
    NotClosed,
    /// An amount was reached and nothing is left open.
    Closed,
    /// Its positions were closed another way.
    Ended,
    /// A state this version doesn't know.
    #[default]
    #[serde(other)]
    Unknown,
}

/// Which amount was reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupReason {
    /// The loss.
    Loss,
    /// The profit.
    Profit,
}

/// One group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupStop {
    /// Its number.
    pub id: i64,
    /// What the person called it; may be empty.
    #[serde(default)]
    pub name: String,
    /// How far it has come.
    #[serde(default)]
    pub state: GroupState,
    /// The loss at which it closes, when one is set.
    #[serde(default)]
    pub loss: Option<Decimal>,
    /// The profit at which it closes, when one is set.
    #[serde(default)]
    pub profit: Option<Decimal>,
    /// What it has made together; `None` while that can't be told.
    #[serde(default)]
    pub pnl: Option<Decimal>,
    /// Which amount was reached.
    #[serde(default)]
    pub reason: Option<GroupReason>,
    /// What it had made then.
    #[serde(default)]
    pub reached_pnl: Option<Decimal>,
    /// Its positions.
    pub legs: Vec<GroupLeg>,
}

/// One position of a group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupLeg {
    /// The exchange segment.
    pub exchange: String,
    /// The symbol as the exchange writes it.
    pub symbol: String,
    /// The product.
    pub product: String,
    /// Units: below 0 when sold, 0 once closed.
    pub quantity: i64,
    /// The average price of the open units.
    #[serde(default)]
    pub average: Option<Decimal>,
    /// The last price.
    #[serde(default)]
    pub price: Option<Decimal>,
    /// It has no price young enough to close at.
    #[serde(default)]
    pub needs_price: bool,
}
