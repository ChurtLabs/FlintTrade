//! The Practice (paper trading) book: how a Practice order is accepted,
//! fills on a live price, blocks and releases margin, and moves the
//! position book, as the engine's sandbox does it today.
//!
//! [`PracticeBook`] is the whole account as a value: capital, orders,
//! positions, fills with their estimated charges and the daily P&L. Every
//! operation takes the book, the request and "now" (IST), and changes the
//! book in place or answers a [`Refusal`] and leaves it as it was. There is
//! no clock, storage or id generator: the caller stores the book, passes the
//! time and live prices, and the book numbers its own orders and fills from
//! 1.
//!
//! The rules, as the sandbox keeps them:
//!
//! - **Acceptance.** A symbol, an exchange and a positive quantity; the
//!   order rules for the `practice` broker (an option takes no market or
//!   stop-market order); a positive live price for a market order, a
//!   positive limit for LIMIT and SL, a positive trigger for SL and SL-M. An
//!   exit ticket may only reduce the open position and is cut to its size.
//!   A buy needs its margin free, except for the units that cover a short. A
//!   sell needs a long position that covers it and every sell already
//!   resting; the units past that open a short, which needs the broker's
//!   margin for it ([`PlaceRequest::unit_margin`]) free. Without that margin
//!   no short opens, and shares for delivery (CNC) are never sold short. A
//!   future bought blocks the broker's margin too, when it is given.
//! - **Fills.** MARKET fills at once, in full, at the live price the caller
//!   gives. LIMIT, SL and SL-M rest until a live price meets them: a buy
//!   limit when the price is at or below the limit, a sell limit at or above,
//!   both at the limit price; SL triggers when the price reaches the trigger
//!   (at or above for a buy, at or below for a sell), stays triggered, and
//!   then fills at the limit as a limit does; SL-M fills at the live price
//!   once it reaches the trigger. A resting order given an immediate fill
//!   price fills at once at that price. There are no partial fills. A
//!   market order, an SL-M and the MIS square-off fill
//!   [`PracticeBook::slippage`] away from the live price, against the trader
//!   (none unless it is set). Resting orders are checked oldest first; at fill a buy needs
//!   its margin within the capital and a sell its covering position, or its
//!   short's margin within the capital, else it is rejected.
//! - **Margin.** Notional over the policy's leverage for the instrument
//!   class ([`margin`]): open positions at their average price and resting
//!   buys at their limit (or trigger). A short, and a resting sale that opens
//!   one, blocks the broker's margin for it instead. It is worked out again after every
//!   change.
//! - **Positions.** One per contract and product. Buys and sells add to the
//!   buy and sell totals; the average moves only when a position grows;
//!   closing realises (exit − average) × quantity, which goes into capital;
//!   a buy that crosses a short through flat starts the long at its price.
//! - **Charges.** Each fill's statutory charges are estimated from the
//!   shared table on its IST date ([`crate::orders::charges`]), with no
//!   brokerage; a fill the table cannot price records the refusal code. They
//!   are reported, never taken from capital.
//! - **Square-off and expiry.** [`PracticeBook::square_off_all`] closes every
//!   position at a live price the caller gives and cancels every resting
//!   order. [`PracticeBook::square_off_intraday`] is the daily MIS
//!   square-off: on each exchange whose square-off time has come on a
//!   trading day it cancels the resting MIS orders and closes each open MIS
//!   position at a tick no older than
//!   [`SQUARE_OFF_MARK_MAX_AGE_SECONDS`]; a position without one stays open
//!   and is tried again on the next check, while the others close.
//!   [`PracticeBook::settle_expired`] closes options and futures after their
//!   expiry day at the underlying's closing price: an option exercised pays
//!   the exercise tax, and a stock's contracts end in shares.
//! - **Crypto.** A perpetual counts in contracts, each priced at what it is
//!   worth in rupees ([`crypto`]): leverage by the order, liquidation and
//!   funding as Delta Exchange India has them.
//! - **Overtrading.** Each book has its own overtrading guard
//!   ([`PracticeBook::admit_entry`]): a new entry is checked and counted; an
//!   exit (an exit ticket, or an order the book proves only reduces its
//!   position) is never checked. Every fill that closes quantity feeds the
//!   loss streak with its gross realised P&L, from any source: orders,
//!   resting fills, exits, square-off and settlement.
//!
//! Money is exact: `Decimal` throughout, where the sandbox used floats
//! (register: `practice-exact-money`).

mod book;
pub mod config;
pub mod crypto;
pub mod crypto_options;
pub mod margin;

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use time::Date;

pub use book::{
    DayMoney, Delivery, EntryRefusal, Expired, IntradaySquareOff, ModifyRequest, PlaceRequest,
    Placed, Settled, Settlement,
};
pub use config::{ConfigRefusal, LeverageSetting, PracticeConfig};

use crate::codes::{OrderType, Product, Side};
use crate::ist::IstDateTime;
use crate::orders::charges::ChargeBreakdown;
use crate::orders::rules::RuleResult;
use crate::safety::overtrading::OvertradingGuard;

crate::codes::codes! {
    /// Where a Practice order stands.
    PracticeStatus, "practice order status" {
        /// Resting until a live price meets it.
        Pending => "PENDING",
        /// Filled in full.
        Complete => "COMPLETE",
        /// Refused when it came to fill.
        Rejected => "REJECTED",
        /// Cancelled while resting.
        Cancelled => "CANCELLED",
    }
}

crate::codes::codes! {
    /// Where a fill's price came from, when the book knows.
    PriceSource, "price source" {
        /// The live last traded price.
        Ltp => "ltp",
    }
}

/// The strategy label of the orders an all-positions square-off places.
pub const SQUARE_OFF_STRATEGY: &str = "SQUAREOFF";

/// The strategy name on the closing trades of a group's own stop.
pub const GROUP_STOP_STRATEGY: &str = "GROUPSTOP";

/// What the strategy name on the closing trade of one position's own exit
/// begins with; its number follows.
pub const EXIT_STRATEGY: &str = "EXIT";

/// The oldest tick, in seconds, the intraday square-off closes a position
/// at; a position without a tick this fresh stays open and is tried again.
pub const SQUARE_OFF_MARK_MAX_AGE_SECONDS: i64 = 120;

/// The strategy label of the orders that settle expired options.
pub const EXPIRY_STRATEGY: &str = "EXPIRY";

/// The strategy label of orders restored from a backup. A resting order with
/// it never fills.
pub const RESTORED_FROM_BACKUP: &str = "Restored from backup";

/// The largest quantity, in units, an order may carry.
pub const MAX_QUANTITY: u64 = 1_000_000_000;

/// The largest price the book takes: ₹10^12.
pub const MAX_PRICE: Decimal = Decimal::from_parts(3_567_587_328, 232, 0, false, 0);

/// One Practice order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PracticeOrder {
    /// The book's number for it, from 1.
    pub id: u64,
    /// Contract symbol, upper-case.
    pub symbol: String,
    /// Exchange, upper-case.
    pub exchange: String,
    /// Buy or sell.
    pub side: Side,
    /// Units.
    pub quantity: u64,
    /// The live price for a market order, else the limit (0 when none).
    pub price: Decimal,
    /// The stop trigger (0 when none).
    pub trigger_price: Decimal,
    /// Whether an SL order's trigger has been reached.
    pub stop_triggered: bool,
    /// Order type.
    pub order_type: OrderType,
    /// Product.
    pub product: Product,
    /// The caller's label, or one of the book's own.
    pub strategy: String,
    /// Where it stands.
    pub status: PracticeStatus,
    /// Units filled: all or none.
    pub filled_qty: u64,
    /// The fill price, once filled.
    pub fill_price: Option<Decimal>,
    /// When it filled.
    pub fill_time: Option<IstDateTime>,
    /// Where the fill price came from.
    pub price_source: Option<PriceSource>,
    /// The broker's margin for each unit this order opens. `None` for shares
    /// and options bought, and for a sale that may not open a short.
    pub unit_margin: Option<Decimal>,
    /// It may only close what is open: it is cut to that, or cancelled, when
    /// its price comes.
    pub exit_only: bool,
    /// When it was placed.
    pub created_at: IstDateTime,
    /// When it last changed.
    pub updated_at: IstDateTime,
}

/// One contract and product's position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PracticePosition {
    /// Contract symbol, upper-case.
    pub symbol: String,
    /// Exchange, upper-case.
    pub exchange: String,
    /// Product.
    pub product: Product,
    /// Net units: positive long, negative short, 0 flat (the row stays).
    pub net_qty: i64,
    /// Average price of the open quantity (kept when flat).
    pub avg_price: Decimal,
    /// Units bought in all.
    pub buy_qty: u64,
    /// Value bought in all.
    pub buy_value: Decimal,
    /// Units sold in all.
    pub sell_qty: u64,
    /// Value sold in all.
    pub sell_value: Decimal,
    /// P&L realised by closing.
    pub realised_pnl: Decimal,
    /// P&L on the open quantity at the last fill or mark.
    pub unrealised_pnl: Decimal,
    /// Where the opening fill's price came from; cleared by any later change.
    pub price_source: Option<PriceSource>,
    /// The last live price that marked it.
    pub last_mark: Option<Decimal>,
    /// The margin each unit of a short or a future blocks, from the broker
    /// when it was opened; averaged as the position grows. `None` when the
    /// policy's margin is blocked instead.
    pub unit_margin: Option<Decimal>,
    /// When it last changed.
    pub updated_at: IstDateTime,
}

/// A fill's estimated statutory charges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FillCharges {
    /// From the shared table.
    Estimated(ChargeBreakdown),
    /// The table cannot price this fill; the refusal's code.
    Unavailable(&'static str),
    /// None: a contract that expired without being exercised, or a perpetual
    /// that was liquidated.
    NotEstimated,
    /// The total only: of a fill read back from the saved account, or Delta
    /// Exchange's fee with its GST.
    Recorded(Decimal),
}

impl FillCharges {
    /// The charges counted against the fill.
    #[must_use]
    pub fn total(&self) -> Decimal {
        match self {
            Self::Estimated(breakdown) => breakdown.total,
            Self::Recorded(total) => *total,
            Self::Unavailable(_) | Self::NotEstimated => Decimal::ZERO,
        }
    }
}

/// One fill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PracticeTrade {
    /// The book's number for it, from 1.
    pub id: u64,
    /// The order it filled.
    pub order_id: u64,
    /// Contract symbol.
    pub symbol: String,
    /// Exchange.
    pub exchange: String,
    /// Buy or sell.
    pub side: Side,
    /// Units.
    pub quantity: u64,
    /// Fill price.
    pub price: Decimal,
    /// Product.
    pub product: Product,
    /// The order's strategy label.
    pub strategy: String,
    /// Where the price came from.
    pub price_source: Option<PriceSource>,
    /// When it filled.
    pub traded_at: IstDateTime,
    /// Estimated charges.
    pub charges: FillCharges,
}

/// The account's capital.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capital {
    /// The starting capital.
    pub initial: Decimal,
    /// Starting capital plus realised P&L and adjustments; blocked margin is
    /// still inside it.
    pub current: Decimal,
    /// Margin blocked by open positions and resting buys, as last worked out.
    pub used_margin: Decimal,
}

/// One IST session's P&L snapshot, updated by every fill and mark that day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DailyPnl {
    /// The IST session date.
    pub session_date: Date,
    /// Realised P&L over every position.
    pub realised: Decimal,
    /// Unrealised P&L over every position.
    pub unrealised: Decimal,
    /// Realised plus unrealised.
    pub gross: Decimal,
    /// Charges of the day's fills.
    pub charges: Decimal,
    /// Gross less the day's charges.
    pub net: Decimal,
    /// Fills that day.
    pub total_trades: u64,
    /// The highest net seen that day.
    pub high_water_mark: Decimal,
    /// The largest fall from the high-water mark that day.
    pub max_drawdown: Decimal,
    /// When it was last updated.
    pub updated_at: IstDateTime,
}

/// The capital as the funds view shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapitalView {
    /// The starting capital.
    pub initial: Decimal,
    /// The ledger: starting capital plus realised P&L and adjustments.
    pub current: Decimal,
    /// Capital left after blocked margin, never below zero.
    pub available: Decimal,
    /// Blocked margin.
    pub used_margin: Decimal,
    /// Estimated charges of every fill.
    pub estimated_charges: Decimal,
}

/// The account's P&L.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PnlView {
    /// Realised over every position.
    pub realised: Decimal,
    /// Unrealised over every position.
    pub unrealised: Decimal,
    /// Realised plus unrealised.
    pub gross: Decimal,
    /// Estimated charges of every fill.
    pub charges: Decimal,
    /// Gross less charges.
    pub net: Decimal,
}

/// Why the book refuses a request. The UI words each one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The order names no symbol.
    SymbolRequired,
    /// The order names no exchange.
    ExchangeRequired,
    /// The quantity is not positive.
    QuantityNotPositive,
    /// A quantity, price or amount past what the book takes
    /// ([`MAX_QUANTITY`], [`MAX_PRICE`], [`config::MAX_CAPITAL`]).
    OutOfRange,
    /// The order rules block it; every result, most serious first.
    OrderRules(Vec<RuleResult>),
    /// The order rules cannot read the order; the reason's code.
    Unreadable(&'static str),
    /// A market order with no positive live price.
    NoLivePrice,
    /// A limit price that is not positive.
    LimitPriceNotPositive,
    /// A stop order whose trigger is not positive.
    TriggerNotPositive,
    /// An exit ticket that cannot reduce the position; the exit rules'
    /// results.
    ExitRefused(Vec<RuleResult>),
    /// A buy whose margin is more than the capital left.
    InsufficientCapital {
        /// The margin it needs.
        need: Decimal,
        /// The capital left.
        available: Decimal,
    },
    /// A sell the long position does not cover.
    InsufficientPosition {
        /// Units asked for.
        need: u64,
        /// The long position.
        held: u64,
        /// Units already resting to sell.
        pending: u64,
    },
    /// The order is not resting (or does not exist).
    NotPending,
    /// A modification to an order type that cannot rest (MARKET).
    InvalidModification,
    /// A modified sell the uncovered position cannot hold.
    ModifiedQuantityExceedsPosition,
    /// A modified buy whose margin, with everything else blocked, is more
    /// than the capital.
    ModifiedOrderExceedsCapital,
    /// A square-off without a live price for these `EXCHANGE:SYMBOL`s.
    MissingMarks(Vec<String>),
    /// A settlement price for this underlying that is not positive.
    SettlementPriceNotPositive(String),
    /// A capital removal larger than the capital.
    RemovesMoreThanCapital {
        /// The amount asked to remove (its size).
        amount: Decimal,
        /// The capital.
        current: Decimal,
    },
    /// A capital change that would leave less than the blocked margin.
    BelowCommittedMargin(Decimal),
    /// A configuration that is refused.
    Config(ConfigRefusal),
    /// A policy change whose margin would be more than the capital it
    /// leaves.
    PolicyBelowMargin(Decimal),
}

impl Refusal {
    /// The refusal's stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::SymbolRequired => "symbol_required",
            Self::ExchangeRequired => "exchange_required",
            Self::QuantityNotPositive => "quantity_not_positive",
            Self::OutOfRange => "out_of_range",
            Self::OrderRules(_) | Self::ExitRefused(_) => "order_rule_blocked",
            Self::Unreadable(_) => "order_not_readable",
            Self::NoLivePrice => "practice_no_live_price",
            Self::LimitPriceNotPositive => "limit_price_not_positive",
            Self::TriggerNotPositive => "trigger_not_positive",
            Self::InsufficientCapital { .. } => "insufficient_capital",
            Self::InsufficientPosition { .. } => "insufficient_position",
            Self::NotPending => "not_pending",
            Self::InvalidModification => "invalid_modification",
            Self::ModifiedQuantityExceedsPosition => "modified_quantity_exceeds_position",
            Self::ModifiedOrderExceedsCapital => "modified_order_exceeds_capital",
            Self::MissingMarks(_) => "square_off_needs_ltp",
            Self::SettlementPriceNotPositive(_) => "settlement_price_not_positive",
            Self::RemovesMoreThanCapital { .. } => "removes_more_than_capital",
            Self::BelowCommittedMargin(_) => "below_committed_margin",
            Self::Config(_) => "config_invalid",
            Self::PolicyBelowMargin(_) => "policy_below_margin",
        }
    }
}

/// The whole Practice account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PracticeBook {
    /// The policy.
    pub config: PracticeConfig,
    /// The capital.
    pub capital: Capital,
    /// Every order, oldest first.
    pub orders: Vec<PracticeOrder>,
    /// Every position, flat ones included, in the order they opened.
    pub positions: Vec<PracticePosition>,
    /// Every fill, oldest first.
    pub trades: Vec<PracticeTrade>,
    /// The daily P&L, oldest session first.
    pub daily: Vec<DailyPnl>,
    /// The number the next order takes.
    pub next_order_id: u64,
    /// The number the next fill takes.
    pub next_trade_id: u64,
    /// The book's own overtrading guard: one per Practice book, checked by
    /// [`PracticeBook::admit_entry`] on every new entry and fed by every
    /// fill that closes quantity, with that fill's gross realised P&L.
    pub overtrading: OvertradingGuard,
    /// How far a market or triggered stop-market order fills from the live
    /// price, against the trader, as a fraction of it: 0 when not set.
    pub slippage: Decimal,
    /// What the coins in one contract of a crypto option are worth, by its
    /// symbol: the fee on a fill is a part of it. Not saved: it is told again
    /// with every price.
    pub coins_worth: BTreeMap<String, Decimal>,
}

impl PracticeBook {
    /// A new account with the policy's starting capital and nothing in it.
    ///
    /// # Errors
    ///
    /// [`Refusal::Config`] when the policy is refused.
    pub fn new(config: PracticeConfig) -> Result<Self, Refusal> {
        config.validate().map_err(Refusal::Config)?;
        let capital = Capital {
            initial: config.starting_capital,
            current: config.starting_capital,
            used_margin: Decimal::ZERO,
        };
        Ok(Self {
            config,
            capital,
            orders: Vec::new(),
            positions: Vec::new(),
            trades: Vec::new(),
            daily: Vec::new(),
            next_order_id: 1,
            next_trade_id: 1,
            overtrading: OvertradingGuard::default(),
            slippage: Decimal::ZERO,
            coins_worth: BTreeMap::new(),
        })
    }

    /// The order with this number.
    #[must_use]
    pub fn order(&self, id: u64) -> Option<&PracticeOrder> {
        self.orders.iter().find(|order| order.id == id)
    }

    /// The position for this contract and product.
    #[must_use]
    pub fn position(
        &self,
        symbol: &str,
        exchange: &str,
        product: Product,
    ) -> Option<&PracticePosition> {
        self.positions.iter().find(|position| {
            position.symbol == symbol
                && position.exchange == exchange
                && position.product == product
        })
    }

    /// Estimated charges of every fill.
    #[must_use]
    pub fn total_charges(&self) -> Decimal {
        self.trades.iter().map(|trade| trade.charges.total()).sum()
    }

    /// The capital as the funds view shows it.
    #[must_use]
    pub fn capital_view(&self) -> CapitalView {
        CapitalView {
            initial: self.capital.initial,
            current: self.capital.current,
            available: (self.capital.current - self.capital.used_margin).max(Decimal::ZERO),
            used_margin: self.capital.used_margin,
            estimated_charges: self.total_charges(),
        }
    }

    /// The account's P&L over every position.
    #[must_use]
    pub fn pnl(&self) -> PnlView {
        let realised: Decimal = self.positions.iter().map(|p| p.realised_pnl).sum();
        let unrealised: Decimal = self.positions.iter().map(|p| p.unrealised_pnl).sum();
        let charges = self.total_charges();
        let gross = realised + unrealised;
        PnlView {
            realised,
            unrealised,
            gross,
            charges,
            net: gross - charges,
        }
    }

    /// Cash for net worth: the ledger less the signed entry value of every
    /// open option and equity position, whose cash moves only when realised.
    /// Futures are left out, since nothing settles their daily
    /// mark-to-market into the ledger.
    #[must_use]
    pub fn ledger_balance(&self) -> Decimal {
        self.positions
            .iter()
            .filter(|p| p.net_qty != 0 && !margin::is_future_position(&p.symbol, &p.exchange))
            .fold(self.capital.current, |ledger, p| {
                ledger - Decimal::from(p.net_qty) * p.avg_price
            })
    }

    /// Open intraday (MIS) positions whose exchange's square-off time has
    /// come at `now`.
    #[must_use]
    pub fn intraday_due(&self, now: IstDateTime) -> Vec<&PracticePosition> {
        self.positions
            .iter()
            .filter(|p| {
                p.net_qty != 0
                    && p.product == Product::Mis
                    && self.config.square_off_due(&p.exchange, now)
            })
            .collect()
    }
}
