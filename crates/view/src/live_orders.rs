//! What the engine says about a Live account's orders that need the person:
//! those the broker gave no clear answer to, and those with a stop or a
//! target attached that are not done yet, and what the broker keeps for days.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use serde::Deserialize;

/// [`crate::engine::route::UNCLEAR_ORDERS`]'s answer.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct UnclearOrders {
    /// The orders nobody knows the outcome of.
    pub unclear: Vec<UnclearOrder>,
    /// What the daily loss limit did to the account today; nothing from an
    /// engine that does not say.
    #[serde(default)]
    pub loss_close: Option<LossClose>,
}

/// How far the daily loss limit's close of an account is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LossClose {
    /// Everything on it is closed.
    Done,
    /// It began and is not over, or how far it is isn't known.
    #[serde(other)]
    Unfinished,
}

/// One order with no clear answer.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct UnclearOrder {
    /// FlintTrade's own number for it.
    pub id: String,
    /// What was asked of the broker: `place_order`, `cancel_order`.
    pub operation: String,
    /// When it was sent.
    pub sent_at: IstDateTime,
    /// What it asked for; more than one when it went in parts.
    #[serde(default)]
    pub orders: Vec<AskedOrder>,
    /// The broker's number of the order it was to change, for a change.
    #[serde(default)]
    pub order_id: Option<String>,
    /// The broker's orders that may be it.
    pub may_be: Vec<BrokerOrder>,
    /// It was sent on an earlier day, which the broker no longer lists.
    pub sent_before_today: bool,
    /// Long enough ago for the person to say.
    pub can_settle: bool,
}

/// What an order asked for.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AskedOrder {
    /// The contract or share.
    pub symbol: String,
    /// Its exchange.
    pub exchange: String,
    /// `BUY` or `SELL`.
    pub action: String,
    /// Units.
    pub quantity: Decimal,
    /// The limit; zero for none.
    #[serde(default)]
    pub price: Decimal,
    /// The trigger; zero for none.
    #[serde(default)]
    pub trigger_price: Decimal,
}

/// An order as the broker lists it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct BrokerOrder {
    /// The broker's number for it.
    pub order_id: String,
    /// The contract or share.
    pub symbol: String,
    /// `BUY` or `SELL`.
    pub action: String,
    /// Units.
    #[serde(default)]
    pub quantity: Option<Decimal>,
    /// Units filled.
    #[serde(default)]
    pub filled: Option<Decimal>,
    /// The limit; zero for none.
    #[serde(default)]
    pub price: Option<Decimal>,
    /// The broker's word for how it stands.
    #[serde(default)]
    pub status: String,
    /// When the broker got it, as the broker writes it.
    #[serde(default)]
    pub placed_at: Option<serde_json::Value>,
}

/// [`crate::engine::route::BRACKETS`]'s answer.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Brackets {
    /// Those not done yet.
    pub brackets: Vec<Bracket>,
}

/// An order whose stop or target goes out as it fills.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Bracket {
    /// FlintTrade's own number for it.
    pub id: String,
    /// The contract or share.
    pub symbol: String,
    /// Its exchange.
    pub exchange: String,
    /// The side its exit is on: `BUY` or `SELL`.
    pub exit_action: String,
    /// What it exits at.
    pub exit: ExitKind,
    /// The exit's limit.
    pub price: Decimal,
    /// The stop's trigger; zero for a target.
    #[serde(default)]
    pub trigger_price: Decimal,
    /// Units ordered.
    pub quantity: Decimal,
    /// Units filled.
    pub filled: Decimal,
    /// Units filled with no exit at the exchange.
    pub unprotected: Decimal,
    /// How it stands.
    pub state: BracketState,
    /// Why its last exit did not go: `exit_rejected`.
    #[serde(default)]
    pub code: Option<String>,
}

/// The one exit of a bracket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExitKind {
    /// It stops a loss.
    StopLoss,
    /// It takes a profit.
    Target,
}

/// How a bracket stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BracketState {
    /// The entry has not filled in full.
    Waiting,
    /// All that filled has its exit at the exchange.
    Protected,
    /// Units are open with no exit.
    Unprotected,
    /// One of its orders got no clear answer. So does one this desk does
    /// not know: it is looked at, never taken as fine.
    #[serde(other)]
    Unclear,
}

/// [`crate::engine::route::KEPT_EXITS`]'s answer: the stops and targets the
/// broker keeps for days, and how each open position is covered.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct KeptExits {
    /// What this broker keeps.
    pub can: Keeps,
    /// What it keeps now; `None` for a broker that can't be asked.
    pub kept: Option<Vec<KeptExit>>,
    /// Those with no clear answer, or still to be placed again.
    #[serde(default)]
    pub waiting: Vec<WaitingExit>,
    /// The open positions.
    pub positions: Vec<CoveredPosition>,
}

/// What a broker keeps for days.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct Keeps {
    /// A stop or a target.
    pub one: bool,
    /// A stop and a target of which one fires.
    #[serde(default)]
    pub pair: bool,
    /// A stop may sell below its trigger, so that it fills in a fast market.
    #[serde(default)]
    pub own_limit: bool,
}

/// A stop, a target or both, kept by the broker until its price comes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct KeptExit {
    /// The broker's number for it.
    pub order_id: String,
    /// The contract or share.
    pub symbol: String,
    /// Its exchange.
    pub exchange: String,
    /// `MIS`, `NRML`, `CNC` or `MTF`.
    pub product: String,
    /// `BUY` or `SELL`.
    pub action: String,
    /// Units.
    pub quantity: Decimal,
    /// The prices that wake it.
    #[serde(default)]
    pub triggers: Vec<Decimal>,
    /// Its stop, when that is known.
    #[serde(default)]
    pub stoploss: Option<Decimal>,
    /// Its target, when that is known.
    #[serde(default)]
    pub target: Option<Decimal>,
    /// When it ends, as the broker writes it.
    #[serde(default)]
    pub expires_at: Option<String>,
    /// FlintTrade placed it, so it shrinks it with the position.
    pub placed_here: bool,
}

/// [`crate::engine::route::LOSS_EXIT`]'s answer: the broker's own daily loss
/// exit on an account.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct LossExitTold {
    /// The person asked FlintTrade to keep it set each day.
    pub asked_for: bool,
    /// The broker said what it has.
    pub read: bool,
    /// What it has now.
    #[serde(default)]
    pub at_broker: Option<LossExitSet>,
    /// Why the one asked for is not known to be on.
    #[serde(default)]
    pub waiting_for: Option<String>,
}

/// A daily loss exit the broker has.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct LossExitSet {
    /// The loss it closes everything at, in rupees.
    #[serde(default)]
    pub loss: Option<Decimal>,
    /// The profit it closes everything at, in rupees.
    #[serde(default)]
    pub profit: Option<Decimal>,
    /// FlintTrade set it.
    #[serde(default)]
    pub set_here: bool,
}

/// One FlintTrade left with the broker that is not known to be there now.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct WaitingExit {
    /// FlintTrade's own number for it.
    pub order_id: String,
    /// The contract or share.
    pub symbol: String,
    /// `BUY` or `SELL`.
    pub action: String,
    /// Units.
    pub quantity: Decimal,
    /// Its stop.
    #[serde(default)]
    pub stoploss: Option<Decimal>,
    /// Its target.
    #[serde(default)]
    pub target: Option<Decimal>,
    /// Why it is not there.
    pub state: WaitingState,
}

/// Why a kept stop or target is not known to be at the broker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitingState {
    /// It is to be placed again for what is left of the position.
    NotPlaced,
    /// The broker gave no clear answer. So does a word this desk does not
    /// know: it is never taken as fine.
    #[serde(other)]
    Unclear,
}

/// How one open position is covered, in units.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CoveredPosition {
    /// The contract or share.
    pub symbol: String,
    /// Its exchange.
    pub exchange: String,
    /// `MIS`, `NRML`, `CNC` or `MTF`.
    pub product: String,
    /// Net units: negative when short.
    pub quantity: Decimal,
    /// The side that closes it: `BUY` or `SELL`.
    pub exit_action: String,
    /// Under a stop the broker keeps for days; `None` for a broker that
    /// can't be asked.
    pub stop_at_broker: Option<i64>,
    /// Under a stop that ends with the day.
    pub stop_for_the_day: i64,
    /// Under something placed elsewhere, a stop or a target.
    pub not_known: Option<i64>,
    /// Under no stop.
    pub without_stop: i64,
}
