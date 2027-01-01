//! Replay: a backtest that uses only what was known at the time.
//!
//! [`Replay::run`] walks one contract's candles in order. After each candle
//! becomes known it asks a [`Strategy`] what to do, showing it a [`View`]:
//! the candles, facts, fills and position up to that moment and nothing
//! later. The rules that keep the result honest:
//!
//! - **Known, then used.** Every [`Candle`] and every value in a
//!   [`KnownSeries`] carries the time it became known. A late one is seen
//!   late, and a corrected one is seen as it stood then.
//! - **Asked, then filled.** An order can fill only on a candle that opened
//!   at or after the moment it was made.
//! - **The day's own rules.** Lot size, charges, the expiry day and the
//!   intraday square-off come from the trade's own date.
//! - **Doubt goes against the strategy.** A limit fills only when the price
//!   trades past it, a jumped stop fills at the worse price, a stop and a
//!   target inside one candle count as the stop, and no order trades more
//!   than the candle did.
//! - **No guesses.** A contract with no charges in the table, or an expiry
//!   with no settlement price, stops the run with a [`PlayError`].
//!
//! [`StrategyReplay::run`] does the same for a saved strategy file.
//!
//! A strategy handed the whole series beforehand could still read ahead.
//! [`find_peek`] catches it: it hides the later candles and checks that the
//! earlier decisions stay the same.
//!
//! Candle prices must be the prices traded that day. Prices adjusted later
//! for a split or bonus were not known then, and give wrong charges.
//!
//! Shares bought with the broker's money (MTF) pay the broker's published
//! interest for every night held, and for the pledge. The broker's margin
//! calls are not played: it can sell the shares when the price falls far.
//!
//! A crypto perpetual pays Delta Exchange India's fee for a trade at the
//! market on every fill, pays or receives each funding, and is taken over by
//! the exchange when its margin is nearly gone ([`Perpetual`]).
//!
//! [`spread`] plays option strategies of several legs, and [`wheel`] puts
//! sold for shares and calls sold on them.
//!
//! Not covered yet: exchange price bands and freeze quantities, and delivery
//! at expiry outside the wheel (a run that would need it stops).

mod book;
mod fill;
mod known;
mod loan;
mod market;
mod order;
mod orders;
mod peek;
mod perpetual;
mod run;
pub mod spread;
mod strategy_file;
pub mod wheel;

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Product, Side};
use flinttrade_core::data::bar::{Bar, BarFault};
use flinttrade_core::instrument::{Instrument, InstrumentError};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::OrderError;
use flinttrade_core::orders::brokerage::Fee;
use flinttrade_core::orders::charges::FundKind;
use flinttrade_strategy::file::Problem;
use flinttrade_strategy::runner::RunError;
use thiserror::Error;
use time::{Date, Time};

pub use known::KnownSeries;
pub use order::{Order, OrderState, Quantity, Refusal, Request, Update, Validity};
pub use peek::{Peek, find_peek};
pub use perpetual::Perpetual;
pub use strategy_file::StrategyReplay;

/// One finished candle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candle {
    /// Its first moment.
    pub open_at: IstDateTime,
    /// The moment it ended.
    pub end_at: IstDateTime,
    /// When it could first be read: its end for a live feed, the evening
    /// for a day's file from the exchange.
    pub known_at: IstDateTime,
    /// Its prices, as traded that day.
    pub bar: Bar,
}

impl Candle {
    /// Whether nothing traded in it. A missing volume does not say so.
    fn is_quiet(&self) -> bool {
        self.bar.volume.is_some_and(|volume| volume.is_zero())
    }
}

/// How far each trade at the market is moved against the trader: the larger
/// of a fraction of the price and a number of ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slippage {
    /// A fraction of the price, such as 0.0005 for 0.05%.
    pub fraction: Decimal,
    /// Ticks.
    pub ticks: u32,
}

impl Slippage {
    /// No slippage.
    pub const NONE: Self = Self {
        fraction: Decimal::ZERO,
        ticks: 0,
    };
}

/// What the broker charges, on top of the state's and the exchange's charges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Brokerage {
    /// Not known, so left out. The result counts every fill it is missing
    /// from.
    LeftOut,
    /// The user's own price for an executed order.
    Own(Fee),
    /// The price the broker publishes for orders by API, with its charges
    /// for taking sold shares out of the demat account and for closing an
    /// intraday position itself. Only today's price is known, so an older
    /// fill is charged at that and counted.
    Published {
        /// The broker's key, such as `zerodha`.
        broker: String,
        /// The plan; the broker's standard one when not given.
        plan: Option<String>,
    },
}

/// The money an open position needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Margin {
    /// Its whole value: delivery, and options bought.
    Full,
    /// A fraction of its value.
    Fraction(Decimal),
    /// Rupees a lot: futures, and options sold.
    PerLot(Decimal),
}

/// What a run trades and what trading costs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setup {
    /// The contract, with its lot sizes over time.
    pub instrument: Instrument,
    /// The product every order uses. MIS never stays overnight.
    pub product: Product,
    /// What kind of fund it is, when it is an exchange-traded fund. Its
    /// symbol does not say so, and `None` charges it a share's higher tax.
    pub fund: Option<FundKind>,
    /// Rupees to begin with.
    pub capital: Decimal,
    /// The money a position needs.
    pub margin: Margin,
    /// The broker's charges.
    pub brokerage: Brokerage,
    /// Slippage on every trade at the market.
    pub slippage: Slippage,
    /// When MIS positions are closed; needed for MIS, unused otherwise.
    pub square_off: Option<Time>,
    /// The underlying's settlement price on the expiry day. It is used only
    /// to settle, and no strategy can see it.
    pub settlement_price: Option<Decimal>,
    /// Multiplies charges, brokerage and slippage, to test whether a result
    /// survives higher costs. 1 is the real cost.
    pub cost_multiple: u32,
    /// Holds every order back this many candles more, to test whether a
    /// result survives late entries. 0 is no delay.
    pub late_candles: u32,
    /// The first day an order may be placed; earlier ones are refused, and
    /// the strategy is told. It still sees the earlier candles, to warm up.
    pub trade_from: Option<Date>,
    /// Uses the lot sizes and charges of this day instead of each trade's
    /// own, to test whether an old result would survive today's rules. The
    /// strategy should ask for lots, since units may no longer fit.
    pub rules_on: Option<Date>,
    /// How a crypto perpetual is run; needed for one, and for nothing else.
    pub perpetual: Option<Perpetual>,
    /// Other inputs by name, each with the time it became known.
    pub facts: BTreeMap<String, KnownSeries>,
}

/// An open position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// Buy for a long position, sell for a short one.
    pub side: Side,
    /// Units held.
    pub units: u64,
    /// The average entry price.
    pub average: Decimal,
}

/// Why a fill happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// The strategy's own order.
    Order,
    /// The stop attached to an entry.
    Stop,
    /// The target attached to an entry.
    Target,
    /// The trailing stop of an entry.
    Trail,
    /// The intraday square-off time.
    SquareOff,
    /// The end of the last candle of the day, for MIS.
    DayEnd,
    /// The contract expired.
    Expiry,
    /// The exchange took the position over because its margin was nearly
    /// gone.
    Liquidation,
}

/// One trade in the market.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fill {
    /// The order's id; empty when the replay closed the position itself.
    pub order: String,
    /// Why.
    pub cause: Cause,
    /// The candle's open for a trade at its open, else its end, since the
    /// moment inside a candle is not known.
    pub at: IstDateTime,
    /// Buy or sell.
    pub side: Side,
    /// Units.
    pub units: u64,
    /// The price, slippage included.
    pub price: Decimal,
    /// Charges and brokerage.
    pub charges: Decimal,
}

/// One position from its first entry to its last exit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trade {
    /// Buy for a long trade, sell for a short one.
    pub side: Side,
    /// Units entered, in all.
    pub units: u64,
    /// The first entry.
    pub opened_at: IstDateTime,
    /// The last exit.
    pub closed_at: IstDateTime,
    /// The average entry price.
    pub entry: Decimal,
    /// The average exit price.
    pub exit: Decimal,
    /// Profit before charges, slippage included.
    pub gross: Decimal,
    /// Charges and brokerage, with what a loan for the shares cost and the
    /// funding a perpetual paid, less what it received.
    pub charges: Decimal,
    /// Profit after charges.
    pub net: Decimal,
}

/// What a strategy is shown.
#[derive(Debug, Clone, Copy)]
pub struct View<'a> {
    now: IstDateTime,
    candles: &'a [Candle],
    facts: &'a BTreeMap<String, KnownSeries>,
    position: Option<Position>,
    updates: &'a [Update],
}

impl<'a> View<'a> {
    /// The moment of the decision.
    #[must_use]
    pub const fn now(&self) -> IstDateTime {
        self.now
    }

    /// Every candle known by now, oldest first; the last is the new one.
    #[must_use]
    pub const fn candles(&self) -> &'a [Candle] {
        self.candles
    }

    /// A named fact's latest value, in the version known by now.
    #[must_use]
    pub fn fact(&self, name: &str) -> Option<Decimal> {
        self.facts.get(name)?.as_of(self.now)
    }

    /// The open position.
    #[must_use]
    pub const fn position(&self) -> Option<Position> {
        self.position
    }

    /// What became of orders since the last decision, oldest first.
    #[must_use]
    pub const fn updates(&self) -> &'a [Update] {
        self.updates
    }
}

/// Something that decides after each candle.
pub trait Strategy {
    /// What to do now.
    fn decide(&mut self, view: &View<'_>) -> Vec<Request>;
}

impl<F: FnMut(&View<'_>) -> Vec<Request>> Strategy for F {
    fn decide(&mut self, view: &View<'_>) -> Vec<Request> {
        self(view)
    }
}

/// The result of a run. The same input gives the same result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replay {
    /// Every fill, in order.
    pub fills: Vec<Fill>,
    /// Every finished trade.
    pub trades: Vec<Trade>,
    /// The position still open after the last candle. `net` counts it at
    /// that candle's close, with no charge for closing it.
    pub open: Option<Position>,
    /// The trade that position belongs to, as if closed at that price and
    /// moment. It is not among `trades`.
    pub unfinished: Option<Trade>,
    /// Every change to every order.
    pub updates: Vec<Update>,
    /// Cash and position value at the end of each candle.
    pub equity: Vec<(IstDateTime, Decimal)>,
    /// Profit after charges: the last equity less the capital.
    pub net: Decimal,
    /// All charges and brokerage.
    pub charges: Decimal,
    /// What slippage cost. It is inside the prices, so already in `net`.
    pub slippage: Decimal,
    /// How often one candle could have ended a trade in two ways and the
    /// worse was taken: its stop and its target both lay inside it, or its
    /// range could have set off a trailing stop it moved itself. A result
    /// that rests on many of these needs smaller candles.
    pub assumed_worst: usize,
    /// Fills dated before the charges table's first row for them, charged at
    /// that first rate. Those costs are an estimate.
    pub estimated_charges: usize,
    /// Intraday positions closed at the day's end at the last known price
    /// because nothing traded any more. Really, they might not have closed.
    pub untraded_closes: usize,
    /// Fills whose brokerage, or the pledge of shares bought with the
    /// broker's money, has no known price. Their costs are too low.
    pub brokerage_left_out: usize,
    /// Fills older than the broker's price they were charged.
    pub later_brokerage: usize,
    /// Candles without a trade that a strategy file was not shown. Its rules
    /// about the time of day can miss them.
    pub hidden_candles: usize,
}

impl Replay {
    /// Runs `strategy` over `candles`.
    ///
    /// # Errors
    ///
    /// [`PlayError`] when the input is not something a replay can be honest
    /// about. An order the market would not take is not an error: it is
    /// refused, and the strategy is told.
    pub fn run(
        setup: &Setup,
        candles: &[Candle],
        strategy: &mut impl Strategy,
    ) -> Result<Self, PlayError> {
        orders::play(setup, candles, candles.len(), strategy).map(|(replay, _)| replay)
    }
}

/// Why a run could not be made.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PlayError {
    /// There are no candles.
    #[error("there are no candles")]
    NoCandles,
    /// A candle's prices or volume are impossible.
    #[error("candle {candle} is refused: {}", fault.code())]
    BadCandle {
        /// Its place, from 0.
        candle: usize,
        /// What is wrong.
        fault: BarFault,
    },
    /// A candle does not follow the one before it, or ends before it opens.
    #[error("candle {candle} is out of order")]
    OutOfOrder {
        /// Its place, from 0.
        candle: usize,
    },
    /// A candle is said to be known before it ended, or before the one
    /// before it was known.
    #[error("candle {candle} is marked known too early")]
    KnownTooEarly {
        /// Its place, from 0.
        candle: usize,
    },
    /// A fact is said to be known before the time it describes.
    #[error("a fact is marked known before the time it describes")]
    FactTooEarly,
    /// A candle is dated after the contract expired.
    #[error("candle {candle} is after the contract's expiry")]
    AfterExpiry {
        /// Its place, from 0.
        candle: usize,
    },
    /// The contract breaks the instrument model.
    #[error(transparent)]
    Instrument(#[from] InstrumentError),
    /// An index is quoted, never traded.
    #[error("an index cannot be traded")]
    NotTraded,
    /// The product does not fit the contract, or its costs are not known.
    #[error("a replay cannot use the product {} for this contract", .0.code())]
    Product(Product),
    /// A setting is outside its range.
    #[error("invalid setting: {0}")]
    Setting(&'static str),
    /// The strategy file has problems.
    #[error("the strategy has {} problems; the first: {}", .0.len(), .0.first().map_or("", |problem| &problem.message))]
    Strategy(Vec<Problem>),
    /// A candle is not of the size the strategy file runs on.
    #[error("candle {candle} is not of the strategy's size")]
    CandleSize {
        /// Its place, from 0.
        candle: usize,
    },
    /// The strategy file's rules had to be stopped.
    #[error("the strategy was stopped at candle {candle}: {reason}")]
    Stopped {
        /// Its place, from 0.
        candle: usize,
        /// Why.
        reason: RunError,
    },
    /// Shares are bought with the broker's money, and it publishes no
    /// interest for the loan.
    #[error("the broker publishes no interest for this loan")]
    NoLoanRate,
    /// A perpetual was held at a funding time whose rate was not given.
    #[error("a position was held at a funding time with no known rate")]
    NoFundingRate,
    /// MIS needs a square-off time.
    #[error("an intraday run needs a square-off time")]
    NoSquareOff,
    /// The charges table does not cover the contract.
    #[error("charges are not known for this contract: {0}")]
    NoCharges(OrderError),
    /// A position was held to expiry and no settlement price was given.
    #[error("a position was held to expiry and there is no settlement price")]
    NoSettlementPrice,
    /// A position was held to the expiry of a contract settled by delivery.
    #[error("a position was held to expiry on a contract settled by delivery")]
    DeliverySettlement,
    /// An amount does not fit.
    #[error("an amount does not fit a decimal")]
    Overflow,
}
