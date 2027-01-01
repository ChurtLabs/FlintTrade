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
//! - **L2** ([`position`]): the open-position count and the margin in use.
//! - **L3** ([`greeks`]): the portfolio's net delta and net vega.
//!
//! [`check_order`] runs them in that order and stops at the first refusal,
//! as the engine's `SafetySystem.check_order` does.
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
//!
//! # Guards outside the layers
//!
//! Other rules decide whether an order may go out before or beside the five
//! layers, each with its state passed in and returned and the clock as an
//! argument:
//!
//! - [`rate`]: the per-second order cap per broker and exchange.
//! - [`budget`]: a broker's published order budget (per second, minute,
//!   hour and day) and modification cap, from the order rules table.
//! - [`algo_tag`]: the algo id to stamp on an order, and the broker's
//!   per-exchange per-second algo-order ceiling.
//! - [`overtrading`]: the per-symbol cooldown, the loss-streak pause, the
//!   daily count per symbol and the hold warning. [`check_entry`] runs it
//!   after the five layers for a new entry, as the engine's
//!   `SafetySystem.check_order` does with `overtrading_entry`.
//! - [`mtm`]: the MTM circuit breaker's per-account latch.
//! - [`intraday`]: the symbols blocked for intraday (MIS) orders.
//!
//! They are pinned by the golden vectors of
//! `scripts/record_core_vectors/safety_guards.py`. Nothing calls them yet.
//!
//! # The decision model
//!
//! [`decision_model`] holds the rules for the decision model that admits
//! new orders through Unsloth's Decision API: when Studio, the model or its
//! files refuse a new order, when only Live is closed, when the model may
//! be changed, and its note limit, device and licence. Exits, reduce-only
//! orders, the square-off and the kill switch never ask it. They are new
//! rules, with no Python copy to pin them against, and nothing calls them
//! yet.
//!
//! # The gate
//!
//! [`gate`] holds the one-shot `SafetyContext` an order must carry to a
//! broker: minted only by [`gate::gate_order`] after the layers pass, an
//! HMAC over the order's hash and the caller's identity, checked and spent
//! at the broker boundary by [`gate::verify_at_broker`], byte for byte as
//! the engine does (`scripts/record_core_vectors/safety_gate.py`).
//!
//! # The shadow
//!
//! [`shadow`] runs [`check_order`] on one JSON request from the engine's
//! observe-only shadow, which compares it with the Python's own decision on
//! every order and records where they differ. It changes no state.

pub mod algo_tag;
pub mod budget;
pub mod clock;
pub mod closed;
mod config;
pub mod daily;
pub mod emergency;
pub mod gate;
pub mod greeks;
pub mod intraday;
pub mod kill;
pub mod lifecycle;
pub mod limits;
pub mod mtm;
pub mod order;
pub mod overtrading;
pub mod position;
pub mod rate;
mod ratio;
pub mod shadow;
pub mod shock;

// Kept apart from the list above: the decision model's rules are new in
// Rust, with no Python copy behind them.
pub mod decision_model;

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use time::{Date, Time};

pub use config::{ConfigError, SafetyConfig};

use crate::ist::IstDateTime;
use crate::orders::lots::Trader;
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
    /// L2: as many positions are open as allowed.
    PositionsAtLimit {
        /// Open positions.
        open: usize,
        /// More that resting orders would open.
        waiting: usize,
        /// The limit.
        limit: i64,
    },
    /// L2: the margin in use is at or above the limit.
    MarginAtLimit {
        /// Margin in use, in percent of the balance.
        margin_pct: Decimal,
        /// The limit, in percent.
        limit_pct: f64,
    },
    /// L3: the absolute net delta is above the limit.
    NetDeltaAboveLimit {
        /// The net delta.
        delta: f64,
        /// The limit on either side of zero.
        limit: f64,
    },
    /// L3: the absolute net vega is above the limit.
    NetVegaAboveLimit {
        /// The net vega.
        vega: f64,
        /// The limit on either side of zero.
        limit: f64,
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
            Self::PositionsAtLimit { .. } | Self::MarginAtLimit { .. } => Layer::Position,
            Self::NetDeltaAboveLimit { .. } | Self::NetVegaAboveLimit { .. } => Layer::Portfolio,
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
            Self::PositionsAtLimit { .. } => "positions_at_limit",
            Self::MarginAtLimit { .. } => "margin_at_limit",
            Self::NetDeltaAboveLimit { .. } => "net_delta_above_limit",
            Self::NetVegaAboveLimit { .. } => "net_vega_above_limit",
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
    /// The trigger price, as text, when the caller has one.
    pub trigger_price: Option<&'a str>,
    /// An advanced order's second-leg quantity.
    pub quantity1: Option<&'a str>,
    /// The validity, when given.
    pub validity: Option<&'a str>,
}

/// One open position as a broker reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PositionFields<'a> {
    /// The contract symbol.
    pub symbol: &'a str,
    /// The exchange code.
    pub exchange: &'a str,
    /// The product.
    pub product: &'a str,
    /// The signed net quantity, as text.
    pub quantity: &'a str,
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

/// Everything [`check_order`] reads besides the order.
#[derive(Debug, Clone)]
pub struct OrderCheckInputs<'a> {
    /// The account selector (`adapter_id:account_id`).
    pub selector: &'a str,
    /// The last traded price, when known.
    pub ltp: Option<Decimal>,
    /// The account's open positions.
    pub positions: &'a [PositionFields<'a>],
    /// How many more positions the account's resting orders would open.
    pub waiting: usize,
    /// Margin in use.
    pub used_margin: Decimal,
    /// The account balance.
    pub total_balance: Decimal,
    /// The portfolio's net delta.
    pub net_delta: f64,
    /// The portfolio's net vega.
    pub net_vega: f64,
    /// The day's P&L; `None` when it is not a finite number.
    pub daily_pnl: Option<Decimal>,
    /// The opening capital the caller sees now; frozen for the session the
    /// first time the account is checked. `None` when it is not a number.
    pub starting_capital: Option<Decimal>,
    /// The account's L4 state for the session.
    pub daily_state: daily::StoredState,
    /// Whether an L4 latch could not be stored earlier this session.
    pub daily_latch_faulted: bool,
    /// Which side of its reference price a limit may not pass.
    pub price_guard: order::PriceGuard,
    /// The calendar, instant and expiry dates. `risk_increasing` is worked
    /// out from the order and the positions and is ignored here.
    pub market: MarketContext<'a>,
}

/// What [`check_order`] decided.
#[derive(Debug, Clone, PartialEq)]
pub struct OrderCheck {
    /// One result per layer run, in order; the last is the refusal, if any.
    pub results: Vec<LayerResult>,
    /// What L4 asks the caller to store, when it ran.
    pub daily_effect: daily::Effect,
}

impl OrderCheck {
    /// Whether every layer passed.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.results.iter().all(LayerResult::passed)
    }
}

/// A whole check that stopped because L1 met a quantity or price the
/// Python's `int()` or `float()` raises on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckError {
    /// What L1 could not read.
    pub input: InputError,
    /// What L4 asks the caller to store. L4 ran before L1, and the engine
    /// has already stored its change (a frozen opening capital, a latch)
    /// when L1 raises, so the caller stores it too.
    pub daily_effect: daily::Effect,
}

/// Runs the five layers in the engine's order, L5, L4, L1, L2, L3, and
/// stops at the first refusal. L4 and L3 do not refuse an order that only
/// reduces an open position, though L4 still latches the losing day.
///
/// # Errors
///
/// [`CheckError`] when L1 meets a quantity or price the Python's `int()` or
/// `float()` raises on; it carries L4's change, which still has to be stored.
pub fn check_order(
    config: &SafetyConfig,
    kill_switch: &kill::KillSwitch,
    order: &OrderFields<'_>,
    inputs: &OrderCheckInputs<'_>,
) -> Result<OrderCheck, CheckError> {
    let mut results = Vec::with_capacity(5);
    let mut daily_effect = daily::Effect::default();

    let r5 = kill_switch.validate();
    let stop = !r5.passed();
    results.push(r5);
    if stop {
        return Ok(OrderCheck {
            results,
            daily_effect,
        });
    }

    let l4 = daily::check(
        &config.daily_limits(),
        &daily::Inputs {
            daily_pnl: inputs.daily_pnl,
            observed_opening_capital: inputs.starting_capital,
            selector: inputs.selector,
            stored: inputs.daily_state.clone(),
            latch_faulted: inputs.daily_latch_faulted,
        },
    );
    daily_effect = l4.effect;
    // L4 always runs, so a losing day latches whatever the order, but it
    // never blocks a strict reduction: a losing day is when a position most
    // needs closing.
    let reducing = position::is_strict_reduction(Some(order), inputs.positions);
    let l4 = if reducing {
        LayerResult::pass(Layer::DailyPnl)
    } else {
        l4.result
    };
    let stop = !l4.passed();
    results.push(l4);
    if stop {
        return Ok(OrderCheck {
            results,
            daily_effect,
        });
    }

    // The symbol carries the contract's expiry; an exit is not blocked when
    // the calendar does not confirm it.
    let market = MarketContext {
        risk_increasing: !reducing,
        ..inputs.market
    };
    let limits = order::Limits {
        price_guard: inputs.price_guard,
        ..config.order_limits()
    };
    let r1 = order::check(&limits, order, inputs.ltp, &market).map_err(|input| CheckError {
        input,
        daily_effect,
    })?;
    let stop = !r1.passed();
    results.push(r1);
    if stop {
        return Ok(OrderCheck {
            results,
            daily_effect,
        });
    }

    let r2 = position::check(
        &config.position_limits(),
        inputs.positions,
        inputs.waiting,
        inputs.used_margin,
        inputs.total_balance,
        Some(order),
    );
    let stop = !r2.passed();
    results.push(r2);
    if stop {
        return Ok(OrderCheck {
            results,
            daily_effect,
        });
    }

    // Past a Greeks limit is when a position most needs closing too.
    results.push(if reducing {
        LayerResult::pass(Layer::Portfolio)
    } else {
        greeks::check(&config.greeks_limits(), inputs.net_delta, inputs.net_vega)
    });
    Ok(OrderCheck {
        results,
        daily_effect,
    })
}

/// What [`check_entry`] decided: the five layers, then the overtrading
/// guard when it ran and refused.
#[derive(Debug, Clone, PartialEq)]
pub struct EntryCheck {
    /// The five layers, as [`check_order`] answered.
    pub layers: OrderCheck,
    /// The overtrading guard's refusal. `None` when it allowed the entry
    /// (and recorded it) or did not run: a layer refused, or the order is a
    /// strict reduction of an open position.
    pub overtrading: Option<overtrading::OvertradingRefusal>,
}

impl EntryCheck {
    /// Whether every layer passed and the guard did not refuse.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.layers.passed() && self.overtrading.is_none()
    }
}

/// Checks a new order as the engine's `SafetySystem.check_order` does with
/// `overtrading_entry=True`: the five layers ([`check_order`]), then, only
/// when every layer passed and the order is not a strict reduction of an
/// open position, the account's overtrading guard at the check's instant.
/// An entry the guard allows starts its cooldown and counts at once
/// ([`OvertradingGuard::admit`](overtrading::OvertradingGuard::admit)); an
/// order a layer refuses, an exit and an entry the guard refuses are not
/// counted. Giving back an entry that never reached the broker stays the
/// caller's.
///
/// # Errors
///
/// [`CheckError`], as [`check_order`] answers it; the guard is not asked.
pub fn check_entry(
    config: &SafetyConfig,
    kill_switch: &kill::KillSwitch,
    order: &OrderFields<'_>,
    inputs: &OrderCheckInputs<'_>,
    guard: &mut overtrading::OvertradingGuard,
) -> Result<EntryCheck, CheckError> {
    let layers = check_order(config, kill_switch, order, inputs)?;
    let overtrading =
        if layers.passed() && !position::is_strict_reduction(Some(order), inputs.positions) {
            guard.admit(order.symbol, inputs.market.at).err()
        } else {
            None
        };
    Ok(EntryCheck {
        layers,
        overtrading,
    })
}

/// [`check_entry`] on the account's own guard: the guard for `selector`
/// (`adapter:account`) out of `guards`, one per account as the engine keeps
/// them, held to the rules that apply to `trader`. A selector that is not one
/// canonical account has no guard, and an entry that reaches the guard is
/// refused with
/// [`OvertradingRefusal::Unavailable`](overtrading::OvertradingRefusal::Unavailable).
///
/// # Errors
///
/// [`CheckError`], as [`check_order`] answers it; no guard is asked.
pub fn check_account_entry(
    config: &SafetyConfig,
    kill_switch: &kill::KillSwitch,
    order: &OrderFields<'_>,
    inputs: &OrderCheckInputs<'_>,
    guards: &mut overtrading::OvertradingGuards,
    selector: &str,
    trader: Trader,
) -> Result<EntryCheck, CheckError> {
    let layers = check_order(config, kill_switch, order, inputs)?;
    let overtrading =
        if layers.passed() && !position::is_strict_reduction(Some(order), inputs.positions) {
            guards
                .admit(selector, trader, order.symbol, inputs.market.at)
                .err()
        } else {
            None
        };
    Ok(EntryCheck {
        layers,
        overtrading,
    })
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
