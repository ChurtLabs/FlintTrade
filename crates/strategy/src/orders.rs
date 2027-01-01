//! What passes between the runner and whoever fills its orders.

use flinttrade_core::Decimal;
use flinttrade_core::instrument::InstrumentId;
use flinttrade_core::ist::IstDateTime;
use serde::{Deserialize, Serialize};

pub use crate::file::Side;
use crate::file::{Expiry, Right};

/// A finished candle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    /// The options it holds, one for each entry that is open, when the
    /// strategy chooses options. `position` then counts all of them together
    /// as if bought.
    pub legs: Vec<Leg>,
}

/// An option a strategy holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leg {
    /// The name of the entry that opened it.
    pub id: String,
    /// Bought or sold.
    pub side: Side,
    /// Units held, above zero.
    pub units: Decimal,
    /// The average entry price.
    pub average_price: Decimal,
    /// Its last price.
    pub price: Decimal,
}

/// The option an entry asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct OptionAsk {
    /// A call or a put.
    pub right: Right,
    /// Strikes out of the money, below zero for in the money.
    pub strikes: i32,
    /// Which expiry.
    pub expiry: Expiry,
    /// The price its strikes are counted from.
    pub price: Decimal,
}

impl OptionAsk {
    /// The strike it means, out of all of one expiry in any order. Two as
    /// near to the price as each other give the lower one.
    #[must_use]
    pub fn strike(&self, strikes: &[Decimal]) -> Option<Decimal> {
        let mut strikes = strikes.to_vec();
        strikes.sort_unstable();
        strikes.dedup();
        let nearest = (0..strikes.len()).min_by_key(|&at| (strikes[at] - self.price).abs())?;
        let up = match self.right {
            Right::Call => self.strikes,
            Right::Put => self.strikes.checked_neg()?,
        };
        let at = nearest.checked_add_signed(isize::try_from(up).ok()?)?;
        strikes.get(at).copied()
    }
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
    /// The option an entry is for; the instrument itself when `None`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub option: Option<OptionAsk>,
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
        /// Its group. When one entry of a group fills, the others still
        /// waiting are cancelled.
        group: Option<String>,
        /// Its exits, active from the moment it fills.
        exits: ExitLevels,
        /// The most entries open at once in one direction.
        open_entries: u32,
    },
    /// Give open and waiting entries these exits.
    ///
    /// Whoever works them keeps four rules. They replace the entry's exits of
    /// the same name (those in [`Ask::Enter`] have none), and a trailing stop
    /// keeps the best price it has seen. Exits claim their parts in the order
    /// they were first named, each from what the earlier ones left. A part
    /// smaller than a lot is refused with [`PART_TOO_SMALL`] and claims
    /// nothing. An exit that has filled is spent: asking for it again changes
    /// nothing for that entry.
    Protect {
        /// Only this entry; every one when `None`.
        id: Option<String>,
        /// The exit's name.
        name: Option<String>,
        /// How much of the entry it closes; all that is left when `None`.
        part: Option<Part>,
        /// The new exits.
        exits: ExitLevels,
    },
    /// Close at market what is open when this is asked. An entry that fills
    /// after that, such as one asked for on the same candle, stays open.
    Close {
        /// Only this entry; the whole position when `None`.
        id: Option<String>,
        /// How much of each entry, or of all of them together for
        /// [`Part::TotalUnits`]; everything when `None`. A percentage is of
        /// the units still open.
        part: Option<Part>,
    },
    /// Cancel waiting entries.
    Cancel {
        /// Only this entry; every one when `None`.
        id: Option<String>,
    },
}

/// The refusal code for an entry beyond the strategy's `open_entries`.
pub const TOO_MANY_ENTRIES: &str = "too_many_entries";

/// The refusal code for an exit from a part smaller than one lot.
pub const PART_TOO_SMALL: &str = "part_too_small";

/// How much of an entry to close, in whole lots, rounded down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    /// This percentage: of all the units the entry has filled in
    /// [`Ask::Protect`], of those still open in [`Ask::Close`].
    Percent(Decimal),
    /// Units.
    Units(Decimal),
    /// Lots.
    Lots(Decimal),
    /// Units in all, from the oldest entry on. Only in [`Ask::Close`].
    TotalUnits(Decimal),
}

impl Part {
    /// Its units, out of `whole` units in lots of `lot`. Zero when it is
    /// smaller than a lot.
    #[must_use]
    pub fn units(self, whole: Decimal, lot: Decimal) -> Decimal {
        let units = match self {
            Self::Percent(percent) => whole
                .checked_mul(percent)
                .and_then(|units| units.checked_div(Decimal::ONE_HUNDRED)),
            Self::Units(units) | Self::TotalUnits(units) => Some(units),
            // More lots than can be counted are more than any entry has.
            Self::Lots(lots) => lots.checked_mul(lot).or(Some(whole)),
        };
        units
            .and_then(|units| units.min(whole).checked_div(lot))
            .and_then(|lots| lots.floor().checked_mul(lot))
            .unwrap_or_default()
    }
}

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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderUpdate {
    /// The request's number. An exit set off by an entry's own levels
    /// carries the entry's number.
    pub number: u64,
    /// What happened.
    pub state: OrderState,
}

/// What happened to an order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    /// The option expired.
    Expired,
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
