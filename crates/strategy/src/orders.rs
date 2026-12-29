//! What passes between the runner and whoever fills its orders.

use flinttrade_core::Decimal;
use flinttrade_core::instrument::InstrumentId;
use flinttrade_core::ist::IstDateTime;
use serde::{Deserialize, Serialize};

pub use crate::file::Side;

/// A finished candle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candle {
    /// When it opened.
    pub open_time: IstDateTime,
    /// When it was finished.
    pub close_time: IstDateTime,
    /// Its first price.
    pub open: Decimal,
    /// Its highest price.
    pub high: Decimal,
    /// Its lowest price.
    pub low: Decimal,
    /// Its last price.
    pub close: Decimal,
    /// The quantity traded.
    pub volume: Decimal,
}

/// The account as the runner sees it when a candle finishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// The open position in the strategy's instrument, if any.
    pub position: Option<Position>,
    /// Entries still waiting to fill.
    pub waiting: Vec<WaitingEntry>,
    /// The strategy's money, for sizes given as a percentage of it: with
    /// closed trades settled and an open position valued at the candle's close.
    pub equity: Option<Decimal>,
    /// Units in one lot today; 1 for shares.
    pub lot_size: Decimal,
}

/// An open position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Position {
    /// Buy for long, sell for short.
    pub side: Side,
    /// Units held, above zero.
    pub units: Decimal,
    /// The average entry price.
    pub average_price: Decimal,
    /// Entries still open.
    pub entries: u32,
    /// When it was opened from flat.
    pub opened_at: IstDateTime,
}

/// An entry that has not filled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingEntry {
    /// The request's number.
    pub number: u64,
    /// The entry's name in the strategy.
    pub id: String,
    /// Buy or sell.
    pub side: Side,
}

/// An order the strategy asks for. It may fill only on a later candle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OrderRequest {
    /// Counts up from 1 for one run of a strategy.
    pub number: u64,
    /// The instrument.
    #[serde(serialize_with = "instrument_code")]
    pub instrument: InstrumentId,
    /// The close time of the candle that asked.
    pub asked_at: IstDateTime,
    /// What it asks for.
    pub ask: Ask,
}

fn instrument_code<S: serde::Serializer>(
    id: &InstrumentId,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_str(&format_args!("{}:{}", id.exchange().code(), id.token()))
}

/// What an [`OrderRequest`] asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Ask {
    /// Open or add to a position.
    ///
    /// Whoever fills it keeps three rules. It replaces a waiting entry of
    /// the same id. When it fills, an open position the other way is closed
    /// first. When `open_entries` entries are already open the same way, it
    /// is refused with [`TOO_MANY_ENTRIES`].
    Enter {
        /// The entry's name in the strategy.
        id: String,
        /// Buy or sell.
        side: Side,
        /// How much.
        quantity: Quantity,
        /// The worst price to accept.
        limit: Option<Decimal>,
        /// The price that sets the order off.
        trigger: Option<Decimal>,
        /// Its exits, active from the moment it fills.
        exits: ExitLevels,
        /// The most entries open at once in one direction.
        open_entries: u32,
    },
    /// Give open and waiting entries these exits in place of their old ones.
    /// A trailing stop keeps the best price it has seen.
    Protect {
        /// Only this entry; every one when `None`.
        id: Option<String>,
        /// The new exits.
        exits: ExitLevels,
    },
    /// Close at market.
    Close {
        /// Only this entry; the whole position when `None`.
        id: Option<String>,
    },
    /// Cancel waiting entries.
    Cancel {
        /// Only this entry; every one when `None`.
        id: Option<String>,
    },
}

/// The refusal code for an entry beyond the strategy's `open_entries`.
pub const TOO_MANY_ENTRIES: &str = "too_many_entries";

/// How much an entry asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Quantity {
    /// Lots, to be turned into units with the lot size of the day.
    Lots(Decimal),
    /// Units.
    Units(Decimal),
}

/// The exits of an entry, as numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct ExitLevels {
    /// Where to stop a loss.
    pub stop: Option<ExitLevel>,
    /// Where to take a profit.
    pub target: Option<ExitLevel>,
    /// A stop that follows the best price.
    pub trail: Option<TrailLevel>,
}

impl ExitLevels {
    /// Whether there are no exits at all.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.stop.is_none() && self.target.is_none() && self.trail.is_none()
    }
}

/// Where an exit sits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitLevel {
    /// This far from the entry's fill price.
    Points(Decimal),
    /// This percentage of the fill price from it.
    Percent(Decimal),
    /// At this price.
    Price(Decimal),
}

impl ExitLevel {
    /// How far from `price` the level is; `None` for a fixed price or an
    /// answer too large to hold.
    #[must_use]
    pub fn distance(self, price: Decimal) -> Option<Decimal> {
        match self {
            Self::Points(points) => Some(points),
            Self::Percent(percent) => price
                .checked_mul(percent)?
                .checked_div(Decimal::ONE_HUNDRED),
            Self::Price(_) => None,
        }
    }

    /// The level's price for an entry filled at `fill`: above it when
    /// `above`, else below.
    #[must_use]
    pub fn price(self, fill: Decimal, above: bool) -> Option<Decimal> {
        match self {
            Self::Price(price) => Some(price),
            _ if above => fill.checked_add(self.distance(fill)?),
            _ => fill.checked_sub(self.distance(fill)?),
        }
    }
}

/// A trailing stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct TrailLevel {
    /// How far behind the best price; never [`ExitLevel::Price`].
    pub by: ExitLevel,
    /// The profit or price it starts at; from the entry when `None`.
    pub after: Option<ExitLevel>,
}

/// News of an order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderUpdate {
    /// The request's number. An exit set off by an entry's own levels
    /// carries the entry's number.
    pub number: u64,
    /// What happened.
    pub state: OrderState,
}

/// What happened to an order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrderState {
    /// Still waiting.
    Waiting,
    /// Filled.
    Filled(Fill),
    /// Cancelled or replaced.
    Cancelled,
    /// Refused. Normal, not an error: the strategy carries on.
    Refused {
        /// A stable code.
        code: String,
    },
}

/// A fill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fill {
    /// When.
    pub time: IstDateTime,
    /// Buy or sell.
    pub side: Side,
    /// The price.
    pub price: Decimal,
    /// Units.
    pub units: Decimal,
    /// Why.
    pub reason: FillReason,
    /// The number of the entry it opened or closed.
    pub entry: u64,
    /// The cost of a worse price, included in `price`.
    pub slippage: Decimal,
    /// Brokerage, taxes and fees.
    pub charges: Decimal,
}

/// Why a fill happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FillReason {
    /// An entry.
    Entry,
    /// The strategy closed it.
    Close,
    /// An entry the other way closed it.
    Reverse,
    /// Its stop.
    Stop,
    /// Its target.
    Target,
    /// Its trailing stop.
    Trail,
}

/// Fills a strategy's orders: in a test, on a Practice account or through a
/// broker.
pub trait Filler {
    /// Moves on by one finished candle, filling what waits, before the
    /// strategy sees the candle.
    fn candle(&mut self, candle: &Candle) -> Vec<OrderUpdate>;

    /// The account after the last candle.
    fn account(&self) -> Account;

    /// Takes the orders the strategy asked for on `candle`, in order.
    fn submit(&mut self, candle: &Candle, requests: &[OrderRequest]) -> Vec<OrderUpdate>;
}
