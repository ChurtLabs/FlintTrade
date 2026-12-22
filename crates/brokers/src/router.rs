//! The broker router's write sequence after the gate, ported from the
//! gateway's `BrokerRouter.place_order`, `modify_order` and `cancel_order`.
//!
//! A place runs, in this order, stopping at the first refusal:
//!
//! 0. **Write latches**: while the kill switch (Layer 5) is latched, or the
//!    account's MTM circuit breaker latch holds, no ordinary write starts
//!    (`kill_switch_active`, `mtm_breaker_active`), as the gateway's write
//!    lease (`broker_write_admission`) refuses it before anything else. A
//!    modify and a cancel are refused too: a cancel can remove a protective
//!    exit. The emergency reducing writes are not routed here.
//! 1. **Locked brokers**: only Upstox may write; every other broker is
//!    refused (`broker_locked`) until its own write path passes. New.
//! 2. **Read-only session**: an analytics token is refused.
//! 3. **Gate**: [`verify_at_broker`] checks the context against this
//!    payload, request, adapter, account and clock and consumes its gate id.
//!    The context is spent either way.
//! 4. **Practice**: a Practice request never reaches a broker (new).
//! 5. **Live LIMIT with band** ([`crate::live`]): new.
//! 6. **Order rules and budget**: the block-level order rules
//!    (`orders::rules`) and the broker's order budget and modification cap
//!    (`safety::budget`).
//! 7. **Exit cap**: an exit ticket is cut to the open position, read from
//!    the broker just before the write; a flat or same-side position
//!    refuses it.
//! 8. **Algo tag** (`safety::algo_tag`): a broker whose surface takes a tag
//!    and that has a configured id gets it, counted against its ceiling;
//!    every other order goes untagged.
//! 9. **Rate** (`safety::rate`): ten writes a second per broker and
//!    exchange.
//! 10. **Write**.
//!
//! A modify runs the same steps without the exit cap; a cancel only counts
//! against the budget (it is never refused by it) and skips the Live rule,
//! the order rules and the exit cap, since it only reduces risk.
//!
//! The router keeps each guard's state; the caller passes the clocks (the
//! boundary's IST clock, monotonic seconds for the guards, the IST date for
//! the rules table) and the last traded price for the Live band.

use std::collections::{BTreeMap, VecDeque};

use flinttrade_core::brokers::Broker as BrokerId;
use flinttrade_core::codes::Side;
use flinttrade_core::orders::OrderError;
use flinttrade_core::orders::rules::{
    OrderFacts, RuleResult, blocking, evaluate, exit_open_quantity, normalise_order_type,
    rule_by_id, rules_broker,
};
use flinttrade_core::safety::algo_tag::{AlgoTagGuard, AlgoTagRefusal};
use flinttrade_core::safety::budget::{BudgetRefusal, OrderBudget};
use flinttrade_core::safety::gate::{
    Boundary, BoundaryRefusal, GateLedger, Mode, Payload, RequestIdentity, SafetyContext, Value,
    verify_at_broker,
};
use flinttrade_core::safety::kill::KillSwitch;
use flinttrade_core::safety::mtm::{MtmLatches, MtmWriteRefusal};
use flinttrade_core::safety::rate::{OrderRateExceeded, OrderRateLimiter};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use time::Date;

use crate::broker::{Broker, PlaceAck};
use crate::error::WriteError;
use crate::gated::{GatedCancel, GatedModify, GatedPlace, PlaceFields};
use crate::live::{self, LiveBand, LiveRefusal};
use crate::number::parse_decimal;

/// The brokers whose write path has passed. Every other broker is refused.
pub const UNLOCKED_BROKERS: [BrokerId; 1] = [BrokerId::Upstox];

/// Placed orders remembered so a later modify or cancel is charged to the
/// order's exchange.
const PLACED_ORDER_MEMORY: usize = 10_000;

/// The rule id the gateway gives an order its rules cannot read.
pub const UNREADABLE_RULE_ID: &str = "order-not-readable";

/// The exchange the rules see for an order that names none: only the rows
/// for every exchange speak.
const EVERY_EXCHANGE_ONLY: &str = "CRYPTO";

/// Why the router did not write.
#[derive(Debug, Clone, PartialEq)]
pub enum RouterRefusal {
    /// The kill switch (Layer 5) is latched: no ordinary write starts.
    KillSwitchActive,
    /// The account's MTM circuit breaker latch holds, or its selector is
    /// not one canonical account.
    Mtm(MtmWriteRefusal),
    /// The broker's write path is locked.
    Locked {
        /// The adapter asked for.
        adapter_id: String,
    },
    /// The session may only read.
    ReadOnlySession,
    /// The broker boundary refused the context.
    Gate(BoundaryRefusal),
    /// A Practice request reached a broker write.
    PracticeMode,
    /// The verified payload is not this write's.
    Payload(WriteError),
    /// The Live LIMIT-with-band rule refused the order.
    Live(LiveRefusal),
    /// A block-level order rule refused the order (every result is kept).
    OrderRules(Vec<RuleResult>),
    /// The order rules could not read the order; carries the rules' code.
    RulesUnreadable(&'static str),
    /// The broker's order budget or modification cap is used up.
    Budget(BudgetRefusal),
    /// An exit ticket found no open position to reduce.
    ExitPositionClosed(Vec<RuleResult>),
    /// The open position could not be read, so the exit was not sent.
    PositionUnreadable,
    /// The algo-tag guard refused the order.
    AlgoTag(AlgoTagRefusal),
    /// The per-second order cap refused the write.
    Rate(OrderRateExceeded),
    /// The adapter refused or the broker answered with an error.
    Broker(WriteError),
}

impl RouterRefusal {
    /// The stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::KillSwitchActive => "kill_switch_active",
            Self::Mtm(refusal) => refusal.code(),
            Self::Locked { .. } => "broker_locked",
            Self::ReadOnlySession => "read_only_session",
            Self::Gate(refusal) => refusal.code(),
            Self::PracticeMode => "practice_mode",
            Self::Payload(error) | Self::Broker(error) => error.code(),
            Self::Live(refusal) => refusal.code(),
            Self::OrderRules(_) => "order_rule_refused",
            Self::RulesUnreadable(_) => "order_not_readable",
            Self::Budget(refusal) => refusal.code(),
            Self::ExitPositionClosed(_) => "exit_position_closed",
            Self::PositionUnreadable => "position_unreadable",
            Self::AlgoTag(refusal) => refusal.code(),
            Self::Rate(refusal) => refusal.code(),
        }
    }
}

/// The latches an ordinary write is admitted against, as the caller holds
/// them when the write starts. The caller applies the emergency journal
/// first (a durable Layer 5 or MTM episode latches its switch), as the
/// engine's write lease does.
#[derive(Debug, Clone, Copy)]
pub struct WriteLatches<'a> {
    /// The kill switch (Layer 5).
    pub kill_switch: &'a KillSwitch,
    /// The MTM circuit breaker's per-account latches.
    pub mtm: &'a MtmLatches,
}

/// What one write is checked against: the request, where it goes, the
/// latches, and the caller's clocks and last price.
#[derive(Debug, Clone, Copy)]
pub struct WriteCall<'a> {
    /// The kill switch and MTM latches, read before anything else.
    pub latches: WriteLatches<'a>,
    /// The request's verified identity.
    pub request: &'a RequestIdentity,
    /// The adapter the write goes to.
    pub adapter_id: &'a str,
    /// The account within it.
    pub account_id: &'a str,
    /// The gate secret, the router's backend incarnation and the IST clock.
    pub boundary: Boundary<'a>,
    /// Monotonic seconds, for the budget, the algo tag and the rate cap.
    pub monotonic: Decimal,
    /// The IST date, for the rules table in force.
    pub today: Date,
    /// The contract's last traded price, for the Live band.
    pub last_price: Option<Decimal>,
}

/// The router: each guard's state and the Live band.
#[derive(Debug)]
pub struct WriteRouter {
    ledger: GateLedger,
    budget: OrderBudget,
    algo_tags: AlgoTagGuard,
    rate: OrderRateLimiter,
    live_band: LiveBand,
    placed: VecDeque<((String, String, String), String)>,
}

impl WriteRouter {
    /// A router with these guards and Live band, and an empty gate ledger.
    #[must_use]
    pub fn new(algo_tags: AlgoTagGuard, rate: OrderRateLimiter, live_band: LiveBand) -> Self {
        Self {
            ledger: GateLedger::new(),
            budget: OrderBudget::new(),
            algo_tags,
            rate,
            live_band,
            placed: VecDeque::new(),
        }
    }

    fn admit<B: Broker>(&self, broker: &B, call: &WriteCall<'_>) -> Result<(), RouterRefusal> {
        if call.latches.kill_switch.is_active() {
            return Err(RouterRefusal::KillSwitchActive);
        }
        let selector = format!("{}:{}", call.adapter_id, call.account_id);
        call.latches
            .mtm
            .admit_write(&selector, false)
            .map_err(RouterRefusal::Mtm)?;
        let id = broker.id();
        if !UNLOCKED_BROKERS.contains(&id) || call.adapter_id != id.code() {
            return Err(RouterRefusal::Locked {
                adapter_id: call.adapter_id.to_owned(),
            });
        }
        if broker.read_only() {
            return Err(RouterRefusal::ReadOnlySession);
        }
        Ok(())
    }

    fn verify(
        &mut self,
        context: SafetyContext,
        payload: Payload,
        call: &WriteCall<'_>,
    ) -> Result<flinttrade_core::safety::gate::GatedOrder, RouterRefusal> {
        let gated = verify_at_broker(
            context,
            payload,
            call.request,
            call.adapter_id,
            call.account_id,
            &call.boundary,
            &mut self.ledger,
        )
        .map_err(RouterRefusal::Gate)?;
        if call.request.mode == Mode::Practice {
            return Err(RouterRefusal::PracticeMode);
        }
        Ok(gated)
    }

    fn check_budget(
        &mut self,
        call: &WriteCall<'_>,
        modify_order_id: Option<&str>,
    ) -> Result<(), RouterRefusal> {
        let refusal = self
            .budget
            .check_and_record(
                &rules_broker(call.adapter_id),
                call.monotonic,
                call.today,
                modify_order_id,
            )
            .map_err(|error| RouterRefusal::RulesUnreadable(error.code()))?;
        refusal.map_or(Ok(()), |refusal| Err(RouterRefusal::Budget(refusal)))
    }

    fn tag<B: Broker>(
        &mut self,
        broker: &B,
        call: &WriteCall<'_>,
        exchange: &str,
    ) -> Result<String, RouterRefusal> {
        if !broker.supports_algo_tag() || self.algo_tags.algo_id_for(call.adapter_id).is_none() {
            return Ok(String::new());
        }
        let venue = if exchange.is_empty() { "*" } else { exchange };
        self.algo_tags
            .tag_order(call.adapter_id, venue, call.monotonic)
            .map(str::to_owned)
            .map_err(RouterRefusal::AlgoTag)
    }

    fn throttle(&mut self, call: &WriteCall<'_>, exchange: &str) -> Result<(), RouterRefusal> {
        let exchange = (!exchange.is_empty()).then_some(exchange);
        self.rate
            .admit(call.adapter_id, exchange, call.monotonic)
            .map_err(RouterRefusal::Rate)
    }

    fn remember(&mut self, call: &WriteCall<'_>, exchange: &str, ack: &PlaceAck) {
        if exchange.is_empty() {
            return;
        }
        for order_id in &ack.order_ids {
            let key = (
                call.adapter_id.to_owned(),
                call.account_id.to_owned(),
                order_id.clone(),
            );
            self.placed.retain(|(seen, _)| *seen != key);
            self.placed.push_back((key, exchange.to_owned()));
            while self.placed.len() > PLACED_ORDER_MEMORY {
                self.placed.pop_front();
            }
        }
    }

    fn placed_exchange(&self, call: &WriteCall<'_>, order_id: &str) -> String {
        self.placed
            .iter()
            .rev()
            .find(|((adapter, account, id), _)| {
                adapter == call.adapter_id && account == call.account_id && id == order_id
            })
            .map(|(_, exchange)| exchange.clone())
            .unwrap_or_default()
    }

    /// Places one order: the whole sequence in the module's docs.
    ///
    /// # Errors
    ///
    /// The first [`RouterRefusal`].
    pub async fn place<B: Broker>(
        &mut self,
        broker: &B,
        context: SafetyContext,
        payload: Payload,
        call: &WriteCall<'_>,
    ) -> Result<PlaceAck, RouterRefusal> {
        self.admit(broker, call)?;
        let gated = self.verify(context, payload, call)?;
        let mut order = GatedPlace::new(gated).map_err(RouterRefusal::Payload)?;
        let fields = order.fields().clone();
        live::check(
            &fields.pricetype,
            parse_decimal(&fields.price),
            call.last_price,
            self.live_band,
        )
        .map_err(RouterRefusal::Live)?;
        let input = RuleInput::of_place(&fields);
        admit_rules(&input, call)?;
        self.check_budget(call, None)?;
        if input.exit_only {
            order = cap_exit(broker, order, &input, call).await?;
        }
        let tag = self.tag(broker, call, &fields.exchange)?;
        self.throttle(call, &fields.exchange)?;
        let ack = broker
            .place(order, &tag)
            .await
            .map_err(RouterRefusal::Broker)?;
        self.remember(call, &fields.exchange, &ack);
        Ok(ack)
    }

    /// Modifies one order: the place sequence without the exit cap, the
    /// budget counting the change against the order's modification cap.
    ///
    /// # Errors
    ///
    /// The first [`RouterRefusal`].
    pub async fn modify<B: Broker>(
        &mut self,
        broker: &B,
        context: SafetyContext,
        payload: Payload,
        call: &WriteCall<'_>,
    ) -> Result<(), RouterRefusal> {
        self.admit(broker, call)?;
        let gated = self.verify(context, payload, call)?;
        let order = GatedModify::new(gated).map_err(RouterRefusal::Payload)?;
        let changes = order.changes();
        let order_type = change_order_type(changes);
        live::check(
            &order_type,
            text_of(changes, "price").and_then(|text| parse_decimal(&text)),
            call.last_price,
            self.live_band,
        )
        .map_err(RouterRefusal::Live)?;
        let input = RuleInput::of_changes(changes);
        admit_rules(&input, call)?;
        let order_id = order.order_id().to_owned();
        self.check_budget(call, Some(&order_id))?;
        let exchange = match payload_exchange(changes) {
            exchange if exchange.is_empty() => self.placed_exchange(call, &order_id),
            exchange => exchange,
        };
        // A modify's tag is relayed to the session only; Upstox's modify
        // carries none.
        let _tag = self.tag(broker, call, &exchange)?;
        self.throttle(call, &exchange)?;
        broker.modify(order).await.map_err(RouterRefusal::Broker)
    }

    /// Cancels one order. A cancel only reduces risk: the budget counts it
    /// but never refuses it, and neither the Live rule nor the order rules
    /// apply.
    ///
    /// # Errors
    ///
    /// The first [`RouterRefusal`].
    pub async fn cancel<B: Broker>(
        &mut self,
        broker: &B,
        context: SafetyContext,
        payload: Payload,
        call: &WriteCall<'_>,
    ) -> Result<(), RouterRefusal> {
        self.admit(broker, call)?;
        let gated = self.verify(context, payload, call)?;
        let order = GatedCancel::new(gated).map_err(RouterRefusal::Payload)?;
        self.budget
            .record(&rules_broker(call.adapter_id), call.monotonic, call.today)
            .map_err(|error| RouterRefusal::RulesUnreadable(error.code()))?;
        let exchange = match order.extras().get("exchange") {
            Some(Value::Text(exchange)) if !exchange.is_empty() => exchange.clone(),
            _ => self.placed_exchange(call, order.order_id()),
        };
        let _tag = self.tag(broker, call, &exchange)?;
        self.throttle(call, &exchange)?;
        broker.cancel(order).await.map_err(RouterRefusal::Broker)
    }
}

// ---------------------------------------------------------------------------
// The order rules' view of a payload (`facts_from_order`)
// ---------------------------------------------------------------------------

fn text_of(fields: &BTreeMap<String, Value>, key: &str) -> Option<String> {
    match fields.get(key) {
        Some(Value::Text(text)) if !text.is_empty() => Some(text.clone()),
        Some(Value::Int(number)) => Some(number.to_string()),
        _ => None,
    }
}

fn first_text(fields: &BTreeMap<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| text_of(fields, key))
}

/// A modify's order type as Upstox's modify reads it: `pricetype`, else
/// `order_type`, else LIMIT.
fn change_order_type(changes: &BTreeMap<String, Value>) -> String {
    first_text(changes, &["pricetype", "order_type"]).unwrap_or_else(|| "LIMIT".to_owned())
}

/// The exchange a modify or cancel payload names, directly or on its first
/// nested order or leg.
fn payload_exchange(fields: &BTreeMap<String, Value>) -> String {
    if let Some(exchange) = text_of(fields, "exchange") {
        return exchange;
    }
    for key in ["order", "orders", "legs"] {
        let nested = match fields.get(key) {
            Some(Value::List(items)) => items.first(),
            other => other,
        };
        if let Some(Value::Map(inner)) = nested
            && let Some(exchange) = text_of(inner, "exchange")
        {
            return exchange;
        }
    }
    String::new()
}

/// A price as the rules read it: absent, blank, zero or unreadable is none.
fn rule_price(text: Option<String>) -> Option<Decimal> {
    text.and_then(|text| parse_decimal(&text))
        .filter(|price| !price.is_zero())
}

#[derive(Debug, Clone)]
struct RuleInput {
    symbol: String,
    exchange: String,
    order_type: String,
    action: String,
    price: Option<Decimal>,
    trigger_price: Option<Decimal>,
    product: String,
    quantity: Option<i64>,
    has_stop_loss_or_target: bool,
    exit_only: bool,
}

fn whole_quantity(text: Option<String>) -> Option<i64> {
    let number = parse_decimal(&text?)?;
    (number.fract().is_zero())
        .then(|| number.to_i64())
        .flatten()
}

fn positive(text: Option<String>) -> bool {
    text.and_then(|text| parse_decimal(&text))
        .is_some_and(|value| value > Decimal::ZERO)
}

impl RuleInput {
    fn of_place(fields: &PlaceFields) -> Self {
        let nonblank = |text: &str| (!text.is_empty()).then(|| text.to_owned());
        Self {
            symbol: fields.symbol.clone(),
            exchange: fields.exchange.clone(),
            order_type: fields.pricetype.clone(),
            action: fields.action.clone(),
            price: rule_price(nonblank(&fields.price)),
            trigger_price: rule_price(nonblank(&fields.trigger_price)),
            product: fields.product.to_uppercase(),
            quantity: whole_quantity(nonblank(&fields.quantity)),
            has_stop_loss_or_target: positive(nonblank(&fields.stop_loss_price))
                || positive(nonblank(&fields.target_price)),
            exit_only: fields.exit_only,
        }
    }

    fn of_changes(fields: &BTreeMap<String, Value>) -> Self {
        Self {
            symbol: first_text(fields, &["symbol", "tradingsymbol"]).unwrap_or_default(),
            exchange: text_of(fields, "exchange").unwrap_or_default(),
            order_type: first_text(
                fields,
                &["pricetype", "order_type", "price_type", "orderType"],
            )
            .unwrap_or_default(),
            action: first_text(fields, &["action", "side", "transaction_type"]).unwrap_or_default(),
            price: rule_price(first_text(fields, &["price", "limit_price"])),
            trigger_price: rule_price(first_text(
                fields,
                &["trigger_price", "stop_price", "triggerPrice"],
            )),
            product: text_of(fields, "product")
                .unwrap_or_default()
                .to_uppercase(),
            quantity: whole_quantity(first_text(fields, &["quantity", "qty"])),
            has_stop_loss_or_target: positive(first_text(
                fields,
                &["stop_loss_price", "stoploss", "stop_loss"],
            )) || positive(first_text(
                fields,
                &["target_price", "target"],
            )),
            exit_only: matches!(fields.get("exit_only"), Some(Value::Bool(true))),
        }
    }

    fn side(&self) -> Side {
        // The rules do not read the side; anything but SELL is a BUY.
        if self.action.trim().eq_ignore_ascii_case("SELL") {
            Side::Sell
        } else {
            Side::Buy
        }
    }

    /// Every rule result for the order (`evaluate` in the gateway): a blank
    /// exchange gets only the every-exchange rows, a blank order type is
    /// read as MARKET and keeps only the every-type rows.
    fn evaluate(
        &self,
        broker: &str,
        today: Date,
        open_quantity: Option<i64>,
    ) -> Result<Vec<RuleResult>, OrderError> {
        let blank_type = self.order_type.trim().is_empty();
        let order_type = normalise_order_type(if blank_type {
            "MARKET"
        } else {
            &self.order_type
        })?;
        let exchange = if self.exchange.trim().is_empty() {
            EVERY_EXCHANGE_ONLY
        } else {
            &self.exchange
        };
        let mut facts = OrderFacts::new(&self.symbol, exchange, order_type, self.side());
        facts.price = self.price;
        facts.trigger_price = self.trigger_price;
        facts.broker = broker.to_owned();
        facts.has_stop_loss_or_target = self.has_stop_loss_or_target;
        facts.product.clone_from(&self.product);
        facts.quantity = self.quantity;
        facts.exit_only = self.exit_only || open_quantity.is_some();
        facts.open_quantity = open_quantity;
        let results = evaluate(&facts, today)?;
        if !blank_type {
            return Ok(results);
        }
        Ok(results
            .into_iter()
            .filter(|result| rule_by_id(result.rule_id).is_ok_and(|row| row.order_types.is_none()))
            .collect())
    }
}

fn admit_rules(input: &RuleInput, call: &WriteCall<'_>) -> Result<(), RouterRefusal> {
    let results = input
        .evaluate(&rules_broker(call.adapter_id), call.today, None)
        .map_err(|error| RouterRefusal::RulesUnreadable(error.code()))?;
    if blocking(&results).is_empty() {
        Ok(())
    } else {
        Err(RouterRefusal::OrderRules(results))
    }
}

/// The exit cap (`_cap_exit_order` and `exit_admission`): reads the net
/// position and cuts the ticket to what it may still close.
async fn cap_exit<B: Broker>(
    broker: &B,
    order: GatedPlace,
    input: &RuleInput,
    call: &WriteCall<'_>,
) -> Result<GatedPlace, RouterRefusal> {
    let product = if input.product.is_empty() {
        "MIS"
    } else {
        &input.product
    };
    let net = broker
        .net_position(&input.symbol, &input.exchange, product)
        .await
        .map_err(|_| RouterRefusal::PositionUnreadable)?;
    let open = exit_open_quantity(net, input.side());
    let results = input
        .evaluate("all", call.today, Some(open))
        .map_err(|error| RouterRefusal::RulesUnreadable(error.code()))?;
    let results: Vec<RuleResult> = results
        .into_iter()
        .filter(|result| {
            matches!(
                result.rule_id,
                "exit-position-closed" | "exit-quantity-capped"
            )
        })
        .collect();
    let quantity = input.quantity.unwrap_or(0).min(open);
    if open < 1 || quantity < 1 {
        return Err(RouterRefusal::ExitPositionClosed(results));
    }
    if Some(quantity) == input.quantity {
        return Ok(order);
    }
    Ok(order.cut_to(quantity.unsigned_abs()))
}
