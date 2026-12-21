//! The engine's order-safety layers, as rules with no input or output.
//!
//! A Live order passes five layers before a broker sees it, in this order:
//!
//! - **L5** ([`kill`]): the kill switch. While it is latched no order passes
//!   and no ordinary broker write is admitted; only the emergency reducing
//!   writes are.
//! - **L4** ([`daily`]): the daily P&L limit. A loss of the pause percentage
//!   of the day's frozen opening capital pauses new orders; a loss of the
//!   hard-stop percentage latches a hard stop. Both hold until a manual reset.
//! - **L1** ([`order`]): the order's own fields: a tradeable exchange, the
//!   market open for it, a symbol, quantities inside the exchange limit, a
//!   known validity and a limit price near the last traded price.
//! - **L2**: the open-position count and the margin in use (to follow).
//! - **L3**: the portfolio's net delta and net vega (to follow).
//!
//! These are the decision rules of `flinttrade_engine.safety`, ported with
//! the same inputs, verdicts, defaults and edge cases and pinned by golden
//! vectors recorded from the Python classes
//! (`scripts/record_core_vectors/safety.py`). What the Python does around
//! them stays with the caller: the clock, locks, threads, logging, the
//! durable latch store and the emergency journal and dispatcher. State the
//! rules need arrives as arguments; a change the rules decide on (a latch to
//! persist, capital to freeze) comes back as a value for the caller to apply.
//!
//! # Codes, not text
//!
//! A refusal is a [`Refusal`] with a stable [`code`](Refusal::code) and the
//! numbers it was decided on. The engine's sentences are worded by the UI.
//!
//! # Money
//!
//! P&L, capital, margin, balance and prices are exact
//! [`Decimal`](crate::Decimal)s. Where the Python divides two floats and
//! compares the quotient with a percentage limit, the ratio here is compared
//! exactly, so a loss of exactly the limit trips it and a price exactly at
//! the band's edge is inside it. The few inputs where float rounding put the
//! Python on the other side of a limit are listed as `safety-exact-ratio` in
//! the known-failures register in `docs/RUST.md`. Greeks stay floats.

pub mod daily;
pub mod kill;
pub mod order;
mod ratio;

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use time::{Date, Time};

use crate::ist::IstDateTime;
use crate::session::{Calendar, Reason};

/// One of the five layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Layer {
    /// L1: the order's own fields and the market hours.
    Order,
    /// L2: position count and margin.
    Position,
    /// L3: net Greeks.
    Portfolio,
    /// L4: the daily P&L limit.
    DailyPnl,
    /// L5: the kill switch.
    KillSwitch,
}

impl Layer {
    /// The stable code, as the engine names the layer.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Order => "L1_ORDER",
            Self::Position => "L2_POSITION",
            Self::Portfolio => "L3_PORTFOLIO",
            Self::DailyPnl => "L4_PNL",
            Self::KillSwitch => "L5_KILL",
        }
    }
}

/// One layer's answer: passed, or refused with a reason.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerResult {
    /// The layer that answered.
    pub layer: Layer,
    /// Why it refused; `None` when it passed.
    pub refusal: Option<Refusal>,
}

impl LayerResult {
    /// A pass from `layer`.
    #[must_use]
    pub const fn pass(layer: Layer) -> Self {
        Self {
            layer,
            refusal: None,
        }
    }

    /// A refusal; its layer is the refusal's own.
    #[must_use]
    pub fn fail(refusal: Refusal) -> Self {
        Self {
            layer: refusal.layer(),
            refusal: Some(refusal),
        }
    }

    /// Whether the layer passed.
    #[must_use]
    pub const fn passed(&self) -> bool {
        self.refusal.is_none()
    }
}

/// Why the kill switch was latched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KillReason {
    /// The reason given when it was activated, as given (it may be empty).
    Given(String),
    /// A durable emergency episode was found, and no reason was held.
    RestoredEpisode,
}

impl KillReason {
    /// Whether no reason is held (an empty given reason).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Given(text) if text.is_empty())
    }
}

/// How the market hours that refused an order read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarketHours {
    /// A derivatives contract whose expiry is not confirmed.
    UnknownExpiry,
    /// Closed for the whole day: [`Reason::Weekend`] or [`Reason::Holiday`].
    ClosedToday(Reason),
    /// The hours could not be worked out.
    Unknown,
    /// The session's open and order close on the IST clock.
    Window {
        /// The session's open.
        open: Time,
        /// The first minute orders are no longer taken.
        close: Time,
        /// NSE or BSE cash, with its pre-open and closing auction.
        cash_auctions: bool,
    },
}

/// Why a layer refused, with the values it decided on.
#[derive(Debug, Clone, PartialEq)]
pub enum Refusal {
    /// L5: the kill switch is latched.
    KillSwitchActive {
        /// Why it was latched.
        reason: KillReason,
    },
    /// L4: the day's P&L is not a finite number.
    DailyPnlUnavailable,
    /// L4: a latch could not be stored earlier this session; only a manual
    /// reset clears it.
    DailyLossLatchUnavailable,
    /// L4: the selector, the opening capital or the stored state could not
    /// be read.
    DailyLossStateUnavailable,
    /// L4: the hard stop is latched.
    DailyLossHardStopActive,
    /// L4: the pause is latched.
    DailyLossPauseActive,
    /// L4: this loss reached the hard-stop limit; the hard stop latches.
    DailyLossHardStop {
        /// The loss as a percentage of the opening capital.
        loss_pct: Decimal,
        /// The hard-stop limit, in percent.
        limit_pct: f64,
    },
    /// L4: this loss reached the pause limit; the pause latches.
    DailyLossPause {
        /// The loss as a percentage of the opening capital.
        loss_pct: Decimal,
        /// The pause limit, in percent.
        limit_pct: f64,
    },
    /// L1: the exchange does not take orders (an index segment, or a code
    /// FlintTrade does not trade).
    ExchangeNotTradeable {
        /// The exchange as given.
        exchange: String,
    },
    /// L1: the market is closed for this order.
    MarketClosed {
        /// The exchange.
        exchange: String,
        /// The time asked about, to the minute.
        at: Time,
        /// The hours that apply.
        hours: MarketHours,
    },
    /// L1: only limit orders are taken now, and this order has no limit
    /// price (the last minutes of the pre-open or the closing auction).
    LimitOrdersOnly {
        /// The exchange.
        exchange: String,
    },
    /// L1: the symbol is empty or blank.
    SymbolEmpty,
    /// L1: the quantity is zero or negative.
    QuantityNotPositive {
        /// The quantity.
        quantity: i128,
    },
    /// L1: the quantity is above the exchange's single-order limit.
    QuantityAboveLimit {
        /// The quantity.
        quantity: i128,
        /// The exchange.
        exchange: String,
        /// The limit.
        limit: i64,
    },
    /// L1: the second leg's quantity is not a whole number.
    SecondLegNotInteger,
    /// L1: the second leg's quantity is zero or negative.
    SecondLegNotPositive {
        /// The quantity.
        quantity: i128,
    },
    /// L1: the second leg's quantity is above the exchange's limit.
    SecondLegAboveLimit {
        /// The quantity.
        quantity: i128,
        /// The exchange.
        exchange: String,
        /// The limit.
        limit: i64,
    },
    /// L1: the validity is not one of DAY, IOC, GTC, GTD or EOS.
    ValidityUnknown {
        /// The validity as given.
        validity: String,
    },
    /// L1: a limit price further from the last traded price than the band.
    PriceOutsideBand {
        /// The order's price.
        price: Decimal,
        /// The last traded price.
        ltp: Decimal,
        /// How far the price is from the LTP, in percent of the LTP.
        deviation_pct: Decimal,
        /// The band, in percent.
        limit_pct: f64,
    },
    /// L1: a limit price that is infinite or past the decimal range, so
    /// outside any band.
    PriceUnbounded {
        /// The last traded price.
        ltp: Decimal,
        /// The band, in percent.
        limit_pct: f64,
    },
}

impl Refusal {
    /// The layer that refuses this way.
    #[must_use]
    pub const fn layer(&self) -> Layer {
        match self {
            Self::KillSwitchActive { .. } => Layer::KillSwitch,
            Self::DailyPnlUnavailable
            | Self::DailyLossLatchUnavailable
            | Self::DailyLossStateUnavailable
            | Self::DailyLossHardStopActive
            | Self::DailyLossPauseActive
            | Self::DailyLossHardStop { .. }
            | Self::DailyLossPause { .. } => Layer::DailyPnl,
            Self::ExchangeNotTradeable { .. }
            | Self::MarketClosed { .. }
            | Self::LimitOrdersOnly { .. }
            | Self::SymbolEmpty
            | Self::QuantityNotPositive { .. }
            | Self::QuantityAboveLimit { .. }
            | Self::SecondLegNotInteger
            | Self::SecondLegNotPositive { .. }
            | Self::SecondLegAboveLimit { .. }
            | Self::ValidityUnknown { .. }
            | Self::PriceOutsideBand { .. }
            | Self::PriceUnbounded { .. } => Layer::Order,
        }
    }

    /// The stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::KillSwitchActive { .. } => "kill_switch_active",
            Self::DailyPnlUnavailable => "daily_pnl_unavailable",
            Self::DailyLossLatchUnavailable => "daily_loss_latch_unavailable",
            Self::DailyLossStateUnavailable => "daily_loss_state_unavailable",
            Self::DailyLossHardStopActive => "daily_loss_hard_stop_active",
            Self::DailyLossPauseActive => "daily_loss_pause_active",
            Self::DailyLossHardStop { .. } => "daily_loss_hard_stop",
            Self::DailyLossPause { .. } => "daily_loss_pause",
            Self::ExchangeNotTradeable { .. } => "exchange_not_tradeable",
            Self::MarketClosed { .. } => "market_closed",
            Self::LimitOrdersOnly { .. } => "limit_orders_only",
            Self::SymbolEmpty => "symbol_empty",
            Self::QuantityNotPositive { .. } => "quantity_not_positive",
            Self::QuantityAboveLimit { .. } => "quantity_above_limit",
            Self::SecondLegNotInteger => "second_leg_not_integer",
            Self::SecondLegNotPositive { .. } => "second_leg_not_positive",
            Self::SecondLegAboveLimit { .. } => "second_leg_above_limit",
            Self::ValidityUnknown { .. } => "validity_unknown",
            Self::PriceOutsideBand { .. } => "price_outside_band",
            Self::PriceUnbounded { .. } => "price_unbounded",
        }
    }
}

/// An order's fields as the engine's `Order` model holds them: codes and
/// numbers as text, read here the way the Python reads them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderFields<'a> {
    /// The exchange code.
    pub exchange: &'a str,
    /// The contract symbol.
    pub symbol: &'a str,
    /// BUY or SELL.
    pub action: &'a str,
    /// The product (MIS, CNC, NRML, MTF).
    pub product: &'a str,
    /// MARKET, LIMIT, SL or SL-M.
    pub price_type: &'a str,
    /// The quantity, as text.
    pub quantity: &'a str,
    /// The limit price, as text.
    pub price: &'a str,
    /// An advanced order's second-leg quantity.
    pub quantity1: Option<&'a str>,
    /// The validity, when given.
    pub validity: Option<&'a str>,
}

/// The market an order is checked against: the holiday calendar, the
/// instant, the exchange's expiry dates when known, and whether the order
/// adds risk.
#[derive(Debug, Clone, Copy)]
pub struct MarketContext<'a> {
    /// Holidays and special sessions.
    pub calendar: &'a Calendar,
    /// The instant asked about.
    pub at: IstDateTime,
    /// Expiry dates the exchange lists, when the caller has them.
    pub expiry_calendar: Option<&'a [Date]>,
    /// A new order that adds risk, rather than an exit.
    pub risk_increasing: bool,
}

/// An input the engine's Python raises on, rather than refusing: the order
/// is malformed, not unsafe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputError {
    /// The quantity is not a whole number.
    QuantityNotInteger,
    /// A limit price that is not a number.
    PriceNotNumber,
}

impl InputError {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::QuantityNotInteger => "quantity_not_integer",
            Self::PriceNotNumber => "price_not_number",
        }
    }
}

/// The engine's per-exchange single-order quantity limits.
pub const DEFAULT_QTY_LIMITS: [(&str, i64); 9] = [
    ("NSE", 50_000),
    ("BSE", 50_000),
    ("NFO", 5_000),
    ("BFO", 5_000),
    ("MCX", 1_000),
    ("CDS", 10_000),
    ("BCD", 10_000),
    ("NCDEX", 5_000),
    ("NCO", 5_000),
];

/// The default limits as a map.
#[must_use]
pub fn default_qty_limits() -> BTreeMap<String, i64> {
    DEFAULT_QTY_LIMITS
        .iter()
        .map(|&(exchange, limit)| (exchange.to_owned(), limit))
        .collect()
}
