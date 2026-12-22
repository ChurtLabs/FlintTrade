//! The rules for orders an AI agent places.
//!
//! The owner's rule: an AI may place orders without asking, Live included,
//! but only inside limits, and the account's risk limits, daily loss cap and
//! kill switch always stay. So an AI order passes this policy **and then**
//! every ordinary step: the five safety layers and the gate
//! ([`admit_order`]), and at the broker the router's own guards (the Live
//! LIMIT-with-band rule among them). The policy only ever adds refusals.
//!
//! # The policy ([`AiOrderPolicy`])
//!
//! - **Off by default.** While it is off every AI order, cancels included,
//!   is refused. Today's Python agent is off unless the workspace sets
//!   `ai.autonomous_agent.enabled`.
//! - **Bound to the AI.** The request must carry the agent actor type and
//!   the intent source of the AI that asked ([`AiSource`]: the cloud model
//!   through the owner's ChatGPT sign-in with Codex, or the local model in
//!   Unsloth Studio). The gate signs both, so the context is bound to it.
//! - **Tagged.** The order carries the strategy tag the Python agent uses
//!   ([`AI_STRATEGY_TAG`]).
//! - **Allowed instruments and products.** Only the instruments listed (none
//!   by default, as the Python agent trades only the symbols it is given)
//!   and the products listed (MIS by default, the Python agent's product).
//! - **A small lot limit per order.** One lot by default, the Python agent's
//!   one unit per order for a cash share. The quantity must be a whole
//!   number of lots, and the limit can only sit below the account's own
//!   single-order quantity limit: the account's limit, in whole lots, caps
//!   it.
//! - **Orders per symbol.** At most five new orders for a symbol in a day,
//!   the Python agent's `max_trades_per_symbol`.
//! - **The AI's own daily loss limit: half the account's daily loss cap.**
//!   The account's cap is the tighter of the MTM circuit breaker's loss limit
//!   and the L4 pause (its percentage of the day's opening capital). An AI
//!   day P&L at or below minus half of it refuses every new order; a lower
//!   limit can be set, never a higher one. Exit-only orders still pass, as
//!   in the Python agent, whose daily stop-loss halts new entries only.
//!
//! The checks run in that order and stop at the first refusal. A cancel is
//! checked only for the switch and the binding: it only reduces risk.
//!
//! # The steps
//!
//! [`AiOrderPolicy::clear_place`], [`clear_modify`](AiOrderPolicy::clear_modify)
//! and [`clear_cancel`](AiOrderPolicy::clear_cancel) are the only makers of a
//! [`ClearedPlace`], [`ClearedModify`] or [`ClearedCancel`], and only those
//! can be admitted ([`ClearedPlace::admit`] and the like): the five layers
//! and then the gate for a place or a modify, the kill switch and then the
//! gate for a cancel. Admission hands back the [`SafetyContext`] and the
//! payload it signed, which go to the broker router together. None of the
//! types can be built any other way, so no step can be skipped.
//!
//! No input or output happens here; the caller passes every fact.

use std::collections::BTreeSet;
use std::str::FromStr;

use rust_decimal::Decimal;

use crate::codes::{Exchange, Product};
use crate::safety::gate::{
    ActorType, AdmissionRefusal, GateCall, GateOptions, GateOrder, GateRefusal, Minting, Payload,
    RequestIdentity, SafetyContext, Value, admit_order, gate_order,
};
use crate::safety::{OrderCheckInputs, Refusal, SafetyConfig, daily, kill};

#[cfg(test)]
mod tests;

/// The strategy tag on every AI order: the Python agent's.
pub const AI_STRATEGY_TAG: &str = "AutonomousAgent";

/// The AI's principal: the Python agent's actor id.
pub const AI_ACTOR_ID: &str = "autonomous-trader";

/// Lots one AI order may hold unless set lower.
pub const DEFAULT_MAX_LOTS_PER_ORDER: u64 = 1;

/// New AI orders for one symbol in one IST day.
pub const DEFAULT_MAX_ORDERS_PER_SYMBOL: u64 = 5;

/// The product AI orders may use unless others are listed.
pub const DEFAULT_PRODUCT: Product = Product::Mis;

/// Which AI asked. FlintTrade has exactly two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AiSource {
    /// The cloud model, through the owner's ChatGPT sign-in with Codex.
    Codex,
    /// The local model in Unsloth Studio.
    Studio,
}

impl AiSource {
    /// The intent source the request carries and the gate signs.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Codex => "ai:codex",
            Self::Studio => "ai:studio",
        }
    }

    /// Reads an intent source.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "ai:codex" => Some(Self::Codex),
            "ai:studio" => Some(Self::Studio),
            _ => None,
        }
    }
}

/// Whether `request` is this AI's: the agent actor type and the source's
/// intent source.
#[must_use]
pub fn is_bound(request: &RequestIdentity, source: AiSource) -> bool {
    request.actor_type == ActorType::Agent
        && request.intent_source.as_deref() == Some(source.code())
}

/// The account's daily loss cap in rupees, as a positive amount: the tighter
/// of the MTM circuit breaker's loss limit (`mtm_loss_limit`, a negative
/// amount) and the L4 pause (`pause_pct` percent of `opening_capital`).
/// `None` when any of them cannot be read: the limit not below zero, the
/// percentage not a positive finite number, or the capital not above zero.
#[must_use]
pub fn account_daily_loss_cap(
    mtm_loss_limit: Decimal,
    pause_pct: f64,
    opening_capital: Option<Decimal>,
) -> Option<Decimal> {
    if mtm_loss_limit >= Decimal::ZERO || !pause_pct.is_finite() || pause_pct <= 0.0 {
        return None;
    }
    let capital = opening_capital.filter(|capital| *capital > Decimal::ZERO)?;
    let pct = Decimal::from_str(&pause_pct.to_string()).ok()?;
    let pause = capital
        .checked_mul(pct)?
        .checked_div(Decimal::ONE_HUNDRED)?;
    Some(pause.min(-mtm_loss_limit))
}

/// One instrument an AI may trade.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Instrument {
    /// Its exchange.
    pub exchange: Exchange,
    /// Its FlintTrade symbol, exactly as orders carry it.
    pub symbol: String,
}

/// What the owner sets. [`Default`] is the policy's defaults: off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiSettings {
    /// Whether AI orders are taken at all.
    pub enabled: bool,
    /// Lots one order may hold (1 or more); the account's single-order
    /// limit caps it.
    pub max_lots_per_order: u64,
    /// A lower daily loss limit for the AI, in rupees (above zero); `None`
    /// is half the account's cap. One above half the cap has no effect.
    pub loss_limit: Option<Decimal>,
    /// New orders per symbol per IST day (1 or more).
    pub max_orders_per_symbol: u64,
    /// Products AI orders may use (one or more).
    pub products: BTreeSet<Product>,
    /// Instruments AI orders may trade.
    pub instruments: BTreeSet<Instrument>,
}

impl Default for AiSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            max_lots_per_order: DEFAULT_MAX_LOTS_PER_ORDER,
            loss_limit: None,
            max_orders_per_symbol: DEFAULT_MAX_ORDERS_PER_SYMBOL,
            products: BTreeSet::from([DEFAULT_PRODUCT]),
            instruments: BTreeSet::new(),
        }
    }
}

/// Why the settings were refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiSettingsError {
    /// The lot limit is zero.
    MaxLotsZero,
    /// The per-symbol limit is zero.
    MaxOrdersZero,
    /// The AI's own loss limit is not above zero.
    LossLimitNotPositive,
    /// No product is listed.
    NoProducts,
    /// An instrument's symbol is blank or has spaces around it.
    BlankSymbol,
    /// An instrument is on an exchange that only quotes.
    QuoteOnlyExchange,
}

impl AiSettingsError {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::MaxLotsZero => "ai_max_lots_zero",
            Self::MaxOrdersZero => "ai_max_orders_zero",
            Self::LossLimitNotPositive => "ai_loss_limit_not_positive",
            Self::NoProducts => "ai_no_products",
            Self::BlankSymbol => "ai_blank_symbol",
            Self::QuoteOnlyExchange => "ai_quote_only_exchange",
        }
    }
}

/// What the caller knows about the order's instrument and the AI's day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AiFacts {
    /// The contract's lot size in units, from the instrument master; `None`
    /// when it is not known.
    pub lot_size: Option<u64>,
    /// The account's single-order quantity limit for the exchange, in units
    /// (L1's).
    pub account_qty_limit: i64,
    /// The P&L of the AI's own orders today; `None` when it cannot be read.
    pub ai_day_pnl: Option<Decimal>,
    /// The account's daily loss cap ([`account_daily_loss_cap`]).
    pub account_loss_cap: Option<Decimal>,
    /// New AI orders for this symbol already placed today.
    pub orders_today_for_symbol: u64,
}

/// What an AI asks for, as the policy reads it.
#[derive(Debug, Clone, Copy)]
pub enum AiAction<'a> {
    /// A new order.
    Place(&'a GateOrder),
    /// A change to an order, as it will stand.
    Modify(&'a GateOrder),
    /// A cancel.
    Cancel,
}

/// Why the policy refused an AI order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiRefusal {
    /// AI orders are switched off.
    Disabled,
    /// The request is not the agent's, or carries another intent source.
    NotBound,
    /// The order does not carry the AI's strategy tag.
    NotTagged,
    /// The instrument is not on the AI's list.
    InstrumentNotAllowed,
    /// The product is not on the AI's list.
    ProductNotAllowed,
    /// The contract's lot size is not known.
    LotSizeUnknown,
    /// The quantity is not a positive whole number of lots.
    QuantityNotWholeLots,
    /// More lots than the AI may put in one order.
    LotsAboveLimit {
        /// Lots asked for.
        lots: u64,
        /// The most allowed.
        limit: u64,
    },
    /// The AI has placed as many orders for the symbol today as it may.
    SymbolOrderLimit {
        /// Orders placed today.
        placed: u64,
        /// The limit.
        limit: u64,
    },
    /// The AI's day P&L or the account's loss cap cannot be read.
    LossCapUnavailable,
    /// The AI's day P&L is at or below its loss limit.
    DailyLossLimit {
        /// The AI's day P&L.
        pnl: Decimal,
        /// The limit, as a positive loss.
        limit: Decimal,
    },
}

impl AiRefusal {
    /// The stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Disabled => "ai_disabled",
            Self::NotBound => "ai_not_bound",
            Self::NotTagged => "ai_not_tagged",
            Self::InstrumentNotAllowed => "ai_instrument_not_allowed",
            Self::ProductNotAllowed => "ai_product_not_allowed",
            Self::LotSizeUnknown => "ai_lot_size_unknown",
            Self::QuantityNotWholeLots => "ai_quantity_not_whole_lots",
            Self::LotsAboveLimit { .. } => "ai_lots_above_limit",
            Self::SymbolOrderLimit { .. } => "ai_symbol_order_limit",
            Self::LossCapUnavailable => "ai_loss_cap_unavailable",
            Self::DailyLossLimit { .. } => "ai_daily_loss_limit",
        }
    }
}

/// The policy an AI order passes before the ordinary steps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiOrderPolicy {
    settings: AiSettings,
}

impl Default for AiOrderPolicy {
    /// The defaults: off.
    fn default() -> Self {
        Self {
            settings: AiSettings::default(),
        }
    }
}

fn whole_units(text: &str) -> Option<u64> {
    let number = Decimal::from_str(text).ok()?;
    if !number.fract().is_zero() || number <= Decimal::ZERO {
        return None;
    }
    u64::try_from(number).ok()
}

impl AiOrderPolicy {
    /// A policy with these settings.
    ///
    /// # Errors
    ///
    /// [`AiSettingsError`] for a zero limit, a loss limit not above zero, no
    /// products, or an instrument that cannot be traded.
    pub fn new(settings: AiSettings) -> Result<Self, AiSettingsError> {
        if settings.max_lots_per_order == 0 {
            return Err(AiSettingsError::MaxLotsZero);
        }
        if settings.max_orders_per_symbol == 0 {
            return Err(AiSettingsError::MaxOrdersZero);
        }
        if settings
            .loss_limit
            .is_some_and(|limit| limit <= Decimal::ZERO)
        {
            return Err(AiSettingsError::LossLimitNotPositive);
        }
        if settings.products.is_empty() {
            return Err(AiSettingsError::NoProducts);
        }
        for instrument in &settings.instruments {
            if instrument.symbol.is_empty() || instrument.symbol.trim() != instrument.symbol {
                return Err(AiSettingsError::BlankSymbol);
            }
            if instrument.exchange.is_quote_only() {
                return Err(AiSettingsError::QuoteOnlyExchange);
            }
        }
        Ok(Self { settings })
    }

    /// The settings.
    #[must_use]
    pub const fn settings(&self) -> &AiSettings {
        &self.settings
    }

    /// The AI's daily loss limit, as a positive loss: half the account's
    /// cap, or the AI's own limit when that is lower. `None` when the cap is
    /// not above zero.
    #[must_use]
    pub fn loss_limit(&self, account_loss_cap: Decimal) -> Option<Decimal> {
        if account_loss_cap <= Decimal::ZERO {
            return None;
        }
        let half = account_loss_cap / Decimal::TWO;
        Some(self.settings.loss_limit.map_or(half, |own| own.min(half)))
    }

    /// The most lots one order may hold for a contract of `lot_size` units
    /// under an account single-order limit of `account_qty_limit` units.
    #[must_use]
    pub fn lots_limit(&self, lot_size: u64, account_qty_limit: i64) -> u64 {
        let account_lots = u64::try_from(account_qty_limit)
            .unwrap_or(0)
            .checked_div(lot_size)
            .unwrap_or(0);
        self.settings.max_lots_per_order.min(account_lots)
    }

    /// Whether the AI may use its tools at all: AI orders are on and the
    /// request is this AI's. The reads ask only this.
    ///
    /// # Errors
    ///
    /// [`AiRefusal::Disabled`] or [`AiRefusal::NotBound`].
    pub fn check_access(
        &self,
        source: AiSource,
        request: &RequestIdentity,
    ) -> Result<(), AiRefusal> {
        if !self.settings.enabled {
            return Err(AiRefusal::Disabled);
        }
        if !is_bound(request, source) {
            return Err(AiRefusal::NotBound);
        }
        Ok(())
    }

    /// The policy's verdict on one action, in the order of the module's
    /// docs.
    ///
    /// # Errors
    ///
    /// The first [`AiRefusal`].
    pub fn check(
        &self,
        action: AiAction<'_>,
        source: AiSource,
        request: &RequestIdentity,
        facts: &AiFacts,
    ) -> Result<(), AiRefusal> {
        let settings = &self.settings;
        self.check_access(source, request)?;
        let (order, new_order) = match action {
            AiAction::Cancel => return Ok(()),
            AiAction::Place(order) => (order, true),
            AiAction::Modify(order) => (order, false),
        };
        if order.strategy != AI_STRATEGY_TAG {
            return Err(AiRefusal::NotTagged);
        }
        let listed = Exchange::from_code(&order.exchange).is_ok_and(|exchange| {
            settings.instruments.contains(&Instrument {
                exchange,
                symbol: order.symbol.clone(),
            })
        });
        if !listed {
            return Err(AiRefusal::InstrumentNotAllowed);
        }
        let product_listed = Product::from_code(&order.product)
            .is_ok_and(|product| settings.products.contains(&product));
        if !product_listed {
            return Err(AiRefusal::ProductNotAllowed);
        }
        let lot_size = facts
            .lot_size
            .filter(|size| *size > 0)
            .ok_or(AiRefusal::LotSizeUnknown)?;
        let units = whole_units(&order.quantity).ok_or(AiRefusal::QuantityNotWholeLots)?;
        if units % lot_size != 0 {
            return Err(AiRefusal::QuantityNotWholeLots);
        }
        let lots = units / lot_size;
        let limit = self.lots_limit(lot_size, facts.account_qty_limit);
        if lots > limit {
            return Err(AiRefusal::LotsAboveLimit { lots, limit });
        }
        if order.exit_only {
            return Ok(());
        }
        if new_order && facts.orders_today_for_symbol >= settings.max_orders_per_symbol {
            return Err(AiRefusal::SymbolOrderLimit {
                placed: facts.orders_today_for_symbol,
                limit: settings.max_orders_per_symbol,
            });
        }
        let (Some(pnl), Some(limit)) = (
            facts.ai_day_pnl,
            facts.account_loss_cap.and_then(|cap| self.loss_limit(cap)),
        ) else {
            return Err(AiRefusal::LossCapUnavailable);
        };
        if pnl <= -limit {
            return Err(AiRefusal::DailyLossLimit { pnl, limit });
        }
        Ok(())
    }

    /// Clears a new order: [`check`](Self::check) on it.
    ///
    /// # Errors
    ///
    /// The first [`AiRefusal`].
    pub fn clear_place(
        &self,
        order: GateOrder,
        source: AiSource,
        request: &RequestIdentity,
        facts: &AiFacts,
    ) -> Result<ClearedPlace, AiRefusal> {
        self.check(AiAction::Place(&order), source, request, facts)?;
        Ok(ClearedPlace {
            order,
            source,
            request: request.clone(),
        })
    }

    /// Clears a change to `order_id`: [`check`](Self::check) on the order as
    /// it will stand.
    ///
    /// # Errors
    ///
    /// The first [`AiRefusal`].
    pub fn clear_modify(
        &self,
        order_id: String,
        order: GateOrder,
        source: AiSource,
        request: &RequestIdentity,
        facts: &AiFacts,
    ) -> Result<ClearedModify, AiRefusal> {
        self.check(AiAction::Modify(&order), source, request, facts)?;
        Ok(ClearedModify {
            order_id,
            order,
            source,
            request: request.clone(),
        })
    }

    /// Clears a cancel of `order_id`.
    ///
    /// # Errors
    ///
    /// [`AiRefusal::Disabled`] or [`AiRefusal::NotBound`].
    pub fn clear_cancel(
        &self,
        order_id: String,
        source: AiSource,
        request: &RequestIdentity,
    ) -> Result<ClearedCancel, AiRefusal> {
        let facts = AiFacts {
            lot_size: None,
            account_qty_limit: 0,
            ai_day_pnl: None,
            account_loss_cap: None,
            orders_today_for_symbol: 0,
        };
        self.check(AiAction::Cancel, source, request, &facts)?;
        Ok(ClearedCancel {
            order_id,
            source,
            request: request.clone(),
        })
    }
}

// ---------------------------------------------------------------------------
// Admission
// ---------------------------------------------------------------------------

/// Where an AI order goes and what the process supplies to mint.
#[derive(Debug, Clone, Copy)]
pub struct AiGate<'a> {
    /// The request's identity; must be the one the order was cleared for.
    pub request: &'a RequestIdentity,
    /// The resolved adapter.
    pub adapter_id: &'a str,
    /// The account within it.
    pub account_id: &'a str,
    /// The secret, the backend's incarnation, the gate bytes and the clock.
    pub minting: Minting<'a>,
}

impl AiGate<'_> {
    /// The gate's options for an AI order: the account, and the agent actor
    /// type and the AI's intent source asserted, so the gate refuses a
    /// request that carries anything else.
    fn options(&self, source: AiSource) -> GateOptions {
        GateOptions {
            account_id: self.account_id.to_owned(),
            actor_type: Some(ActorType::Agent),
            intent_source: Some(source.code().to_owned()),
            ..GateOptions::default()
        }
    }
}

/// Why an AI order was not admitted after the policy cleared it.
#[derive(Debug, Clone, PartialEq)]
pub enum AiAdmissionRefusal {
    /// The request at the gate is not the one the order was cleared for.
    RequestChanged,
    /// The five layers or the gate refused it.
    Admission(AdmissionRefusal),
}

impl AiAdmissionRefusal {
    /// The stable code.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::RequestChanged => "ai_request_changed",
            Self::Admission(AdmissionRefusal::Invalid(error)) => error.code(),
            Self::Admission(AdmissionRefusal::Blocked(refusal)) => refusal.code(),
            Self::Admission(AdmissionRefusal::Gate(refusal)) => refusal.code(),
        }
    }
}

/// An AI order the policy cleared, the layers passed and the gate signed:
/// the context and the very payload it signed. Only admission makes one.
#[derive(Debug)]
#[must_use = "an admitted order's context authorises one broker write"]
pub struct AdmittedOrder {
    context: SafetyContext,
    payload: Payload,
}

impl AdmittedOrder {
    /// The context and the payload, for the broker router.
    pub fn into_parts(self) -> (SafetyContext, Payload) {
        (self.context, self.payload)
    }
}

/// What admission decided.
#[derive(Debug)]
pub struct AiAdmission {
    /// What L4 asks the caller to store, whatever the outcome.
    pub daily_effect: daily::Effect,
    /// The admitted order, or why there is none.
    pub outcome: Result<AdmittedOrder, AiAdmissionRefusal>,
}

impl AiAdmission {
    fn refused(refusal: AiAdmissionRefusal) -> Self {
        Self {
            daily_effect: daily::Effect::default(),
            outcome: Err(refusal),
        }
    }
}

/// A new order the policy cleared.
#[derive(Debug)]
pub struct ClearedPlace {
    order: GateOrder,
    source: AiSource,
    request: RequestIdentity,
}

impl ClearedPlace {
    /// The order.
    #[must_use]
    pub const fn order(&self) -> &GateOrder {
        &self.order
    }

    /// Admits it: [`admit_order`] (the five layers, then the gate) with the
    /// agent actor type and the AI's intent source asserted to the gate.
    pub fn admit(
        self,
        config: &SafetyConfig,
        kill_switch: &kill::KillSwitch,
        inputs: &OrderCheckInputs<'_>,
        gate: &AiGate<'_>,
    ) -> AiAdmission {
        if *gate.request != self.request {
            return AiAdmission::refused(AiAdmissionRefusal::RequestChanged);
        }
        let options = gate.options(self.source);
        let admission = admit_order(
            config,
            kill_switch,
            &self.order,
            inputs,
            &GateCall {
                request: gate.request,
                adapter_id: gate.adapter_id,
                options: &options,
                minting: gate.minting,
            },
        );
        AiAdmission {
            daily_effect: admission.daily_effect,
            outcome: admission
                .outcome
                .map(|context| AdmittedOrder {
                    context,
                    payload: self.order.payload(),
                })
                .map_err(AiAdmissionRefusal::Admission),
        }
    }
}

/// The fields a modify changes, in the order they are signed.
pub const MODIFY_CHANGE_FIELDS: [&str; 4] = ["pricetype", "price", "trigger_price", "quantity"];

/// A change the policy cleared.
#[derive(Debug)]
pub struct ClearedModify {
    order_id: String,
    order: GateOrder,
    source: AiSource,
    request: RequestIdentity,
}

impl ClearedModify {
    /// The payload the gate signs: `_op` `modify`, the order id, the fields
    /// it changes, and the instrument the rules read.
    #[must_use]
    pub fn payload(&self) -> Payload {
        let text = |value: &str| Value::Text(value.to_owned());
        let order = &self.order;
        Payload::new(
            [
                ("_op", text("modify")),
                ("order_id", text(&self.order_id)),
                (
                    "_requested_change_fields",
                    Value::List(MODIFY_CHANGE_FIELDS.iter().map(|key| text(key)).collect()),
                ),
                ("symbol", text(&order.symbol)),
                ("exchange", text(&order.exchange)),
                ("product", text(&order.product)),
                ("pricetype", text(&order.pricetype)),
                ("price", text(&order.price)),
                ("trigger_price", text(&order.trigger_price)),
                ("quantity", text(&order.quantity)),
            ]
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
        )
    }

    /// Admits it: the five layers on the order as it will stand, then the
    /// gate over the modify payload, with the agent actor type and the AI's
    /// intent source asserted.
    pub fn admit(
        self,
        config: &SafetyConfig,
        kill_switch: &kill::KillSwitch,
        inputs: &OrderCheckInputs<'_>,
        gate: &AiGate<'_>,
    ) -> AiAdmission {
        if *gate.request != self.request {
            return AiAdmission::refused(AiAdmissionRefusal::RequestChanged);
        }
        let check =
            match crate::safety::check_order(config, kill_switch, &self.order.fields(), inputs) {
                Ok(check) => check,
                Err(error) => {
                    return AiAdmission {
                        daily_effect: error.daily_effect,
                        outcome: Err(AiAdmissionRefusal::Admission(AdmissionRefusal::Invalid(
                            error.input,
                        ))),
                    };
                }
            };
        let blocked = check
            .results
            .iter()
            .find_map(|result| result.refusal.clone());
        if let Some(refusal) = blocked {
            return AiAdmission {
                daily_effect: check.daily_effect,
                outcome: Err(AiAdmissionRefusal::Admission(AdmissionRefusal::Blocked(
                    refusal,
                ))),
            };
        }
        let payload = self.payload();
        AiAdmission {
            daily_effect: check.daily_effect,
            outcome: mint(&payload, gate, self.source)
                .map(|context| AdmittedOrder { context, payload }),
        }
    }
}

fn mint(
    payload: &Payload,
    gate: &AiGate<'_>,
    source: AiSource,
) -> Result<SafetyContext, AiAdmissionRefusal> {
    gate_order(
        payload,
        gate.request,
        gate.adapter_id,
        &gate.options(source),
        &gate.minting,
    )
    .map_err(|refusal: GateRefusal| AiAdmissionRefusal::Admission(AdmissionRefusal::Gate(refusal)))
}

/// A cancel the policy cleared.
#[derive(Debug)]
pub struct ClearedCancel {
    order_id: String,
    source: AiSource,
    request: RequestIdentity,
}

impl ClearedCancel {
    /// The payload the gate signs: `_op` `cancel` and the order id.
    #[must_use]
    pub fn payload(&self) -> Payload {
        Payload::new(
            [
                ("_op".to_owned(), Value::Text("cancel".to_owned())),
                ("order_id".to_owned(), Value::Text(self.order_id.clone())),
            ]
            .into_iter()
            .collect(),
        )
    }

    /// Admits it: the kill switch (L5), then the gate. A cancel only reduces
    /// risk, so the other layers do not apply; while the switch is latched
    /// only the emergency writes run, as for any ordinary cancel.
    pub fn admit(self, kill_switch: &kill::KillSwitch, gate: &AiGate<'_>) -> AiAdmission {
        if *gate.request != self.request {
            return AiAdmission::refused(AiAdmissionRefusal::RequestChanged);
        }
        if let Some(refusal) = kill_switch.validate().refusal {
            return AiAdmission::refused(AiAdmissionRefusal::Admission(AdmissionRefusal::Blocked(
                refusal,
            )));
        }
        let payload = self.payload();
        AiAdmission {
            daily_effect: daily::Effect::default(),
            outcome: mint(&payload, gate, self.source)
                .map(|context| AdmittedOrder { context, payload }),
        }
    }
}

/// The layer's refusal a caller shows for an admission refusal, when it is
/// one of the five layers'.
#[must_use]
pub const fn layer_refusal(refusal: &AiAdmissionRefusal) -> Option<&Refusal> {
    match refusal {
        AiAdmissionRefusal::Admission(AdmissionRefusal::Blocked(refusal)) => Some(refusal),
        _ => None,
    }
}
