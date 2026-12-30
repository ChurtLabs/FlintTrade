//! The broker router's write sequence after the gate, ported from the
//! gateway's `BrokerRouter.place_order`, `modify_order` and `cancel_order`.
//!
//! A place runs, in this order, stopping at the first refusal:
//!
//! The router keeps the **lifecycle ledger** ([`LifecycleLedger`]): every
//! write's intent is written to it before the adapter is called, as the
//! gateway's `_prepare_lifecycle` does. While an attempt's outcome is
//! unknown, or a decision on one is not yet committed, or a fault this
//! router saw is not cleared, no ordinary write but a cancel starts on its
//! account (`lifecycle_faulted`, `lifecycle_outcome_unresolved`). An adapter error
//! that proves nothing was sent, or the broker's own answer that it did not
//! take the write (a 4xx other than its timeout), fails the attempt; any
//! other error, or an acknowledgement the ledger cannot record, makes it
//! `OUTCOME_UNKNOWN`.
//!
//! 0. **Write latches**: while the kill switch (Layer 5) is latched, or the
//!    account's MTM circuit breaker latch holds, no ordinary write starts
//!    (`kill_switch_active`, `mtm_breaker_active`), as the gateway's write
//!    lease (`broker_write_admission`) refuses it before anything else. A
//!    modify and a cancel are refused too: a cancel can remove a protective
//!    exit. The emergency reducing writes are not routed here.
//! 1. **Locked brokers**: only Upstox and Zerodha may write; every other broker is
//!    refused (`broker_locked`) until its own write path passes. New.
//! 2. **Account ACL and read-only session**: the request's actor must be
//!    listed for the adapter and account in the account ACLs, as the
//!    gateway's session provider checks before every write; an account with
//!    no list, or an empty one, refuses everyone (`account_not_authorised`).
//!    Then an analytics token is refused.
//! 3. **Gate**: [`verify_at_broker`] checks the context against this
//!    payload, request, adapter, account and clock and consumes its gate id.
//!    The context is spent either way.
//! 4. **Practice**: a Practice request never reaches a broker (new).
//! 5. **Quantity unit**: a quantity on a commodity or currency exchange is refused, since
//!    no broker is proven to count it in units rather than lots; so is a
//!    modify that sends a quantity for an order whose exchange is not known.
//!    An emergency write and any other reducing verb go on.
//! 6. **Live LIMIT with band** ([`crate::live`]): new.
//! 7. **Order rules and budget**: the block-level order rules
//!    (`orders::rules`) and the broker's order budget and modification cap
//!    (`safety::budget`).
//! 8. **Exit cap**: an exit ticket is cut to the open position, read from
//!    the broker just before the write, less what orders already waiting
//!    would close; a flat or same-side position refuses it.
//! 9. **Algo tag** (`safety::algo_tag`): a broker whose surface takes a tag
//!    and that has a configured id gets it, counted against its ceiling;
//!    every other order goes untagged.
//! 10. **Rate** (`safety::rate`): ten writes a second per broker and
//!     exchange.
//! 11. **Lifecycle ledger**: the attempt is written, then marked invoked, and
//!     kept on disk where the caller gave a record for it
//!     ([`WriteRouter::keep_attempts`]). One that cannot be kept is not sent
//!     (`attempt_not_kept`), unless it is a cancel.
//! 12. **Write**, and its outcome recorded.
//!
//! An extended verb ([`WriteRouter::execute_gated`]) runs the latches, the
//! lock, the ACL, the read-only check, the gate and the quantity unit, then
//! the algo tag (neither of the last two for an emergency write), the rate cap and the ledger, as the gateway's
//! `execute_gated` does. An emergency write carries the intent source
//! `emergency_reduction`, may only be a reducing verb, and is admitted past
//! the kill switch and MTM latches.
//!
//! A modify runs the same steps without the exit cap; a cancel only counts
//! against the budget (it is never refused by it) and skips the Live rule,
//! the order rules and the exit cap, since it only reduces risk.
//!
//! The router keeps each guard's state; the caller passes the clocks (the
//! boundary's IST clock, monotonic seconds for the guards, the IST date for
//! the rules table) and the last traded price for the Live band.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};

use flinttrade_core::brokers::{Broker as BrokerId, is_uncounted};
use flinttrade_core::codes::{Exchange, Side};
use flinttrade_core::orders::OrderError;
use flinttrade_core::orders::rules::{
    OrderFacts, RuleResult, blocking, evaluate, exit_open_quantity, normalise_order_type,
    rule_by_id, rules_broker,
};
use flinttrade_core::safety::algo_tag::{AlgoTagGuard, AlgoTagRefusal};
use flinttrade_core::safety::budget::{BudgetRefusal, OrderBudget};
use flinttrade_core::safety::emergency::{EMERGENCY_INTENT_SOURCE, is_emergency_reducing_verb};
use flinttrade_core::safety::gate::{
    Boundary, BoundaryRefusal, GATED_WRITE_VERBS, GateLedger, Mode, Payload, RequestIdentity,
    SafetyContext, Value, verify_at_broker,
};
use flinttrade_core::safety::kill::KillSwitch;
use flinttrade_core::safety::lifecycle::{
    AttemptRecord, Decision, DispatchAttempt, DispatchIntent, FieldValue, LifecycleError,
    LifecycleLedger, ObservedOrder, OrderIntent, Resolution, RouterClearReceipt,
};
use flinttrade_core::safety::mtm::{MtmLatches, MtmWriteRefusal};
use flinttrade_core::safety::rate::{OrderRateExceeded, OrderRateLimiter};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use time::Date;

use crate::broker::{Broker, PlaceAck, WriteSummary};
use crate::error::WriteError;
use crate::gated::{GatedCancel, GatedModify, GatedPlace, GatedWrite, PlaceFields};
use crate::kept::KeptExit;
use crate::live::{self, LiveBand, LiveOrder, LiveRefusal};
use crate::number::parse_decimal;

/// The brokers whose write path has passed. A new one is refused until it is
/// added here.
pub const UNLOCKED_BROKERS: [BrokerId; 8] = [
    BrokerId::Upstox,
    BrokerId::Zerodha,
    BrokerId::TradeSmart,
    BrokerId::Delta,
    BrokerId::Dhan,
    BrokerId::Groww,
    BrokerId::IndMoney,
    BrokerId::KotakNeo,
];

/// Placed orders remembered so a later modify or cancel is charged to the
/// order's exchange, and a modify is guarded as the order it changes.
const PLACED_ORDER_MEMORY: usize = 10_000;

/// What the router remembers of an order it placed.
#[derive(Debug, Clone, Default)]
struct PlacedOrder {
    exchange: String,
    side: Option<Side>,
    /// The units of an exit cut to the open position; `None` for an entry.
    exit_units: Option<i64>,
}

/// The rule id the gateway gives an order its rules cannot read.
pub const UNREADABLE_RULE_ID: &str = "order-not-readable";

/// The exchange the rules see for an order that names none: only the rows
/// for every exchange speak.
const EVERY_EXCHANGE_ONLY: &str = "CRYPTO";

/// What the ledger calls an exit left with the broker for days.
pub const KEPT_OPERATION: &str = "place_kept_exit";

/// Each router is one generation: a receipt for clearing a lifecycle fault
/// is good only with the router that made it.
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

/// Which actors may write to which account, by adapter then account: the
/// workspace's `brokers.account_acls`. An account with no entry, or an
/// empty list, lets no one write.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountAcls {
    acls: BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
}

impl AccountAcls {
    /// No one may write anywhere.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the actors listed for `adapter_id:account_id` (an empty list
    /// lets no one write).
    pub fn set<I, S>(&mut self, adapter_id: &str, account_id: &str, actors: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.acls.entry(adapter_id.to_owned()).or_default().insert(
            account_id.to_owned(),
            actors.into_iter().map(Into::into).collect(),
        );
    }

    /// Whether `actor_id` is listed for `adapter_id:account_id`. Names are
    /// compared exactly; an empty actor is never listed.
    #[must_use]
    pub fn allows(&self, adapter_id: &str, account_id: &str, actor_id: &str) -> bool {
        !actor_id.is_empty()
            && self
                .acls
                .get(adapter_id)
                .and_then(|accounts| accounts.get(account_id))
                .is_some_and(|actors| actors.contains(actor_id))
    }
}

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
    /// The actor is not listed for the account.
    NotAuthorised {
        /// `adapter:account`.
        selector: String,
    },
    /// The session may only read.
    ReadOnlySession,
    /// A fault this router saw (an attempt whose outcome became unknown) is
    /// not yet cleared by a committed decision.
    LifecycleFaulted,
    /// The attempt could not be kept on disk, so a restart would forget it.
    AttemptNotKept,
    /// The lifecycle ledger refused: an unresolved outcome, a critical mark,
    /// or the intent could not be written.
    Lifecycle(LifecycleError),
    /// Not one of the extended write verbs.
    UnknownVerb,
    /// The payload's `_op` is not the verb.
    VerbMismatch,
    /// An emergency write that is not a reducing verb.
    EmergencyVerbNotReducing,
    /// The emergency path was asked for a write not minted as an emergency.
    NotEmergency,
    /// The broker boundary refused the context.
    Gate(BoundaryRefusal),
    /// A Practice request reached a broker write.
    PracticeMode,
    /// Whether the broker counts this quantity in lots or in units is not
    /// proven.
    QuantityUnit {
        /// The exchange named; empty when none was.
        exchange: String,
    },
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
    /// Orders already waiting would close the whole position.
    ExitAlreadyWaiting,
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
            Self::NotAuthorised { .. } => "account_not_authorised",
            Self::ReadOnlySession => "read_only_session",
            Self::LifecycleFaulted => "lifecycle_faulted",
            Self::AttemptNotKept => "attempt_not_kept",
            Self::Lifecycle(error) => error.code(),
            Self::UnknownVerb => "unknown_write_verb",
            Self::VerbMismatch => "write_verb_mismatch",
            Self::EmergencyVerbNotReducing => "emergency_verb_not_reducing",
            Self::NotEmergency => "emergency_intent_required",
            Self::Gate(refusal) => refusal.code(),
            Self::PracticeMode => "practice_mode",
            Self::QuantityUnit { .. } => "quantity_unit_unproven",
            Self::Payload(error) | Self::Broker(error) => error.code(),
            Self::Live(refusal) => refusal.code(),
            Self::OrderRules(_) => "order_rule_refused",
            Self::RulesUnreadable(_) => "order_not_readable",
            Self::Budget(refusal) => refusal.code(),
            Self::ExitPositionClosed(_) => "exit_position_closed",
            Self::ExitAlreadyWaiting => "exit_already_waiting",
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
    /// Which actors may write to which account.
    pub acls: &'a AccountAcls,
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
    /// The delivery shares of it the account still owns, for the exit cap: a
    /// broker lists those of earlier days apart from its positions. 0 when
    /// there are none, or when they could not be read.
    pub shares: i64,
}

/// The router: each guard's state and the Live band.
#[derive(Debug)]
pub struct WriteRouter {
    ledger: GateLedger,
    budget: OrderBudget,
    algo_tags: AlgoTagGuard,
    rate: OrderRateLimiter,
    live_band: LiveBand,
    placed: VecDeque<((String, String, String), PlacedOrder)>,
    lifecycle: LifecycleLedger,
    record: Option<Box<dyn AttemptRecord>>,
    faults: BTreeMap<String, String>,
    generation: String,
    clear_receipts: BTreeMap<String, RouterClearReceipt>,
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
            lifecycle: LifecycleLedger::new(),
            record: None,
            faults: BTreeMap::new(),
            generation: format!("router-{}", NEXT_GENERATION.fetch_add(1, Ordering::Relaxed)),
            clear_receipts: BTreeMap::new(),
        }
    }

    /// The Live price guard for `broker`. Delta Exchange prices in dollars.
    fn band(&self, broker: BrokerId) -> LiveBand {
        match broker {
            BrokerId::Delta => self.live_band.not_in_rupees(),
            _ => self.live_band,
        }
    }

    fn admit<B: Broker>(
        &self,
        broker: &B,
        call: &WriteCall<'_>,
        emergency: bool,
    ) -> Result<(), RouterRefusal> {
        let selector = format!("{}:{}", call.adapter_id, call.account_id);
        if !emergency {
            if call.latches.kill_switch.is_active() {
                return Err(RouterRefusal::KillSwitchActive);
            }
            call.latches
                .mtm
                .admit_write(&selector, false)
                .map_err(RouterRefusal::Mtm)?;
        }
        let id = broker.id();
        if !UNLOCKED_BROKERS.contains(&id) || call.adapter_id != id.code() {
            return Err(RouterRefusal::Locked {
                adapter_id: call.adapter_id.to_owned(),
            });
        }
        if !call
            .acls
            .allows(call.adapter_id, call.account_id, &call.request.actor_id)
        {
            return Err(RouterRefusal::NotAuthorised { selector });
        }
        if broker.read_only() {
            return Err(RouterRefusal::ReadOnlySession);
        }
        Ok(())
    }

    /// Writes the attempt to the ledger and marks it invoked, just before
    /// the adapter is called. An ordinary write is refused while its account
    /// has a fault or the ledger is not ready for it. A cancel goes on, since
    /// it opens nothing and sending it twice does no harm; an emergency write goes on even when
    /// its intent cannot be written, as the gateway's does.
    fn begin(
        &mut self,
        intent: DispatchIntent,
        emergency: bool,
        now: flinttrade_core::ist::IstDateTime,
    ) -> Result<Option<String>, RouterRefusal> {
        let opens = !emergency && !intent.operation.starts_with("cancel_");
        if opens {
            let selector = format!("{}:{}", intent.adapter_id, intent.account_id);
            // An attempt the ledger no longer knows could be anyone's.
            let here = |id: &String| {
                self.lifecycle
                    .attempt(id)
                    .is_none_or(|attempt| attempt.selector() == selector)
            };
            if self.faults.keys().any(here) {
                return Err(RouterRefusal::LifecycleFaulted);
            }
            self.lifecycle
                .assert_write_ready(&selector)
                .map_err(RouterRefusal::Lifecycle)?;
        }
        let attempt = match self.lifecycle.prepare_dispatch(intent, emergency, now) {
            Ok(attempt) => attempt,
            Err(_) if emergency => return Ok(None),
            Err(error) => return Err(RouterRefusal::Lifecycle(error)),
        };
        if let Err(error) = self.lifecycle.mark_invoked(&attempt, now)
            && !emergency
        {
            let _ = self
                .lifecycle
                .mark_failed_before_invoke(&attempt, error.code(), now);
            return Err(RouterRefusal::Lifecycle(error));
        }
        if !self.keep(&attempt) && opens {
            let _ =
                self.lifecycle
                    .mark_not_sent(&attempt, RouterRefusal::AttemptNotKept.code(), now);
            self.forget(&attempt);
            return Err(RouterRefusal::AttemptNotKept);
        }
        Ok(Some(attempt))
    }

    /// Keeps the attempt on disk as it stands; `false` when it could not be.
    fn keep(&mut self, attempt: &str) -> bool {
        match (&mut self.record, self.lifecycle.attempt(attempt)) {
            (Some(record), Some(attempt)) => record.keep(attempt).is_ok(),
            (None, _) => true,
            (Some(_), None) => false,
        }
    }

    /// Forgets an attempt that ended. One that stays on disk comes back as
    /// unknown at a restart, which only holds orders back.
    fn forget(&mut self, attempt: &str) {
        if let Some(record) = &mut self.record {
            let _ = record.forget(attempt);
        }
    }

    /// Records how the adapter call ended.
    fn finish(
        &mut self,
        attempt: Option<&str>,
        outcome: Result<&[String], &WriteError>,
        emergency: bool,
        now: flinttrade_core::ist::IstDateTime,
    ) {
        let Some(attempt) = attempt else {
            return;
        };
        let unknown_kind = match outcome {
            Ok(order_ids) => {
                if self.lifecycle.acknowledge(attempt, order_ids, now).is_ok() {
                    self.forget(attempt);
                    return;
                }
                "acknowledgement_not_recorded"
            }
            Err(error) if error.sent_nothing() || error.refused() => {
                if self
                    .lifecycle
                    .mark_not_sent(attempt, error.code(), now)
                    .is_err()
                {
                    self.lifecycle.mark_health_critical("not_sent_not_recorded");
                }
                self.forget(attempt);
                return;
            }
            Err(error) => error.code(),
        };
        if self
            .lifecycle
            .mark_outcome_unknown(attempt, unknown_kind, now)
            .is_err()
        {
            self.lifecycle.mark_health_critical(unknown_kind);
        }
        // The copy kept before the call already says it was sent.
        let _ = self.keep(attempt);
        if !emergency {
            self.faults
                .insert(attempt.to_owned(), unknown_kind.to_owned());
        }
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

    /// Counts the other pieces of a write the broker split: the exchange
    /// sees each as an order.
    fn count_pieces(&mut self, call: &WriteCall<'_>, exchange: &str, orders: usize) {
        let exchange = (!exchange.is_empty()).then_some(exchange);
        for _ in 1..orders {
            self.rate.record(call.adapter_id, exchange, call.monotonic);
        }
    }

    fn remember(&mut self, call: &WriteCall<'_>, order: &PlacedOrder, ack: &PlaceAck) {
        if order.exchange.is_empty() {
            return;
        }
        for order_id in &ack.order_ids {
            let key = (
                call.adapter_id.to_owned(),
                call.account_id.to_owned(),
                order_id.clone(),
            );
            self.placed.retain(|(seen, _)| *seen != key);
            self.placed.push_back((key, order.clone()));
            while self.placed.len() > PLACED_ORDER_MEMORY {
                self.placed.pop_front();
            }
        }
    }

    fn placed_exchange(&self, call: &WriteCall<'_>, order_id: &str) -> String {
        self.placed_order(call, order_id).exchange
    }

    fn placed_order(&self, call: &WriteCall<'_>, order_id: &str) -> PlacedOrder {
        self.placed
            .iter()
            .rev()
            .find(|((adapter, account, id), _)| {
                adapter == call.adapter_id && account == call.account_id && id == order_id
            })
            .map(|(_, order)| order.clone())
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
        self.admit(broker, call, false)?;
        let gated = self.verify(context, payload, call)?;
        let mut order = GatedPlace::new(gated).map_err(RouterRefusal::Payload)?;
        let fields = order.fields().clone();
        if names_uncounted(&fields.exchange) {
            return Err(RouterRefusal::QuantityUnit {
                exchange: fields.exchange,
            });
        }
        let input = RuleInput::of_place(&fields);
        live::check(
            &input.live_order(&fields.pricetype, input.exit_only),
            call.last_price,
            self.band(broker.id()),
        )
        .map_err(RouterRefusal::Live)?;
        admit_rules(&input, call)?;
        self.check_budget(call, None)?;
        if input.exit_only {
            order = cap_exit(broker, order, &input, call).await?;
        }
        let placed = PlacedOrder {
            exchange: fields.exchange.clone(),
            side: input.side(),
            exit_units: input
                .exit_only
                .then(|| order.fields().quantity.trim().parse().ok())
                .flatten(),
        };
        let tag = self.tag(broker, call, &fields.exchange)?;
        self.throttle(call, &fields.exchange)?;
        let intent = place_intent(call, "place_order", order.fields());
        let attempt = self.begin(intent, false, call.boundary.now)?;
        let result = broker.place(order, &tag).await;
        if let Ok(ack) = &result {
            self.count_pieces(call, &fields.exchange, ack.order_ids.len());
        }
        self.finish(
            attempt.as_deref(),
            result.as_ref().map(|ack| ack.order_ids.as_slice()),
            false,
            call.boundary.now,
        );
        let ack = result.map_err(RouterRefusal::Broker)?;
        self.remember(call, &placed, &ack);
        Ok(ack)
    }

    /// Leaves an exit with the broker for days
    /// ([`KeptExit`](crate::kept::KeptExit)): the place sequence, cut to
    /// `room`, the units that are held and that no order, kept or of the
    /// day, waits to close already. The broker does not look at the position
    /// when it fires, so nothing is kept for more.
    ///
    /// # Errors
    ///
    /// The first [`RouterRefusal`].
    pub async fn place_kept<B: Broker>(
        &mut self,
        broker: &B,
        context: SafetyContext,
        payload: Payload,
        call: &WriteCall<'_>,
        room: i64,
    ) -> Result<PlaceAck, RouterRefusal> {
        self.admit(broker, call, false)?;
        let gated = self.verify(context, payload, call)?;
        let mut order = GatedPlace::new(gated).map_err(RouterRefusal::Payload)?;
        let fields = order.fields().clone();
        KeptExit::read(&fields).map_err(RouterRefusal::Payload)?;
        if names_uncounted(&fields.exchange) {
            return Err(RouterRefusal::QuantityUnit {
                exchange: fields.exchange,
            });
        }
        let last = call
            .last_price
            .filter(|last| *last > Decimal::ZERO)
            .ok_or(RouterRefusal::Live(LiveRefusal::NoReference))?;
        let input = RuleInput::of_place(&fields);
        live::check(
            &input.live_order(&fields.pricetype, true),
            Some(last),
            self.band(broker.id()),
        )
        .map_err(RouterRefusal::Live)?;
        admit_rules(&input, call)?;
        self.check_budget(call, None)?;
        order = cut_exit(order, &input, call, room)?;
        self.throttle(call, &fields.exchange)?;
        let intent = place_intent(call, KEPT_OPERATION, order.fields());
        let attempt = self.begin(intent, false, call.boundary.now)?;
        let result = broker.place_kept(order, last).await;
        self.finish(
            attempt.as_deref(),
            result.as_ref().map(|ack| ack.order_ids.as_slice()),
            false,
            call.boundary.now,
        );
        result.map_err(RouterRefusal::Broker)
    }

    /// Modifies one order: the place sequence without the exit cap, the
    /// budget counting the change against the order's modification cap.
    /// Answers the warning that the changes to this order are building up,
    /// when they are.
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
    ) -> Result<Option<RuleResult>, RouterRefusal> {
        self.admit(broker, call, false)?;
        let gated = self.verify(context, payload, call)?;
        let order = GatedModify::new(gated).map_err(RouterRefusal::Payload)?;
        let changes = order.changes();
        let order_id = order.order_id().to_owned();
        let placed = self.placed_order(call, &order_id);
        let placed_on = placed.exchange;
        let exchange = match payload_exchange(changes) {
            exchange if exchange.is_empty() => placed_on.clone(),
            exchange => exchange,
        };
        if changes.contains_key("quantity")
            && (exchange.trim().is_empty()
                || names_uncounted(&exchange)
                || names_uncounted(&placed_on))
        {
            return Err(RouterRefusal::QuantityUnit { exchange });
        }
        let order_type = change_order_type(changes);
        let input = RuleInput::of_changes(changes);
        // A change's own word that it is an exit does not lift the guard: it
        // is one when this router placed the order as an exit, for no more
        // units than that.
        let exit = placed
            .exit_units
            .is_some_and(|units| input.quantity.is_none_or(|quantity| quantity <= units));
        let mut order_read = input.live_order(&order_type, exit);
        order_read.side = order_read.side.or(placed.side);
        live::check(&order_read, call.last_price, self.band(broker.id()))
            .map_err(RouterRefusal::Live)?;
        admit_rules(&input, call)?;
        self.check_budget(call, Some(&order_id))?;
        // A modify's tag is relayed to the session only; Upstox's modify
        // carries none.
        let _tag = self.tag(broker, call, &exchange)?;
        self.throttle(call, &exchange)?;
        let intent = modify_intent(call, &order_id, order.changes());
        let attempt = self.begin(intent, false, call.boundary.now)?;
        let result = broker.modify(order).await;
        self.finish(
            attempt.as_deref(),
            result.as_ref().map(|()| &[][..]),
            false,
            call.boundary.now,
        );
        result.map_err(RouterRefusal::Broker)?;
        // The change has gone out, so a table that cannot be read now is no
        // refusal.
        Ok(self
            .budget
            .change_note(&rules_broker(call.adapter_id), &order_id, call.today)
            .unwrap_or_default())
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
        self.admit(broker, call, false)?;
        let gated = self.verify(context, payload, call)?;
        let order = GatedCancel::new(gated).map_err(RouterRefusal::Payload)?;
        self.cancel_verified(broker, order, call, false).await
    }

    async fn cancel_verified<B: Broker>(
        &mut self,
        broker: &B,
        order: GatedCancel,
        call: &WriteCall<'_>,
        emergency: bool,
    ) -> Result<(), RouterRefusal> {
        self.budget
            .record(&rules_broker(call.adapter_id), call.monotonic, call.today)
            .map_err(|error| RouterRefusal::RulesUnreadable(error.code()))?;
        let exchange = match order.extras().get("exchange") {
            Some(Value::Text(exchange)) if !exchange.is_empty() => exchange.clone(),
            _ => self.placed_exchange(call, order.order_id()),
        };
        if !emergency {
            let _tag = self.tag(broker, call, &exchange)?;
        }
        self.throttle(call, &exchange)?;
        let intent = DispatchIntent {
            adapter_id: call.adapter_id.to_owned(),
            account_id: call.account_id.to_owned(),
            operation: "cancel_order".to_owned(),
            target_order_id: Some(order.order_id().to_owned()),
            ..DispatchIntent::default()
        };
        let attempt = self.begin(intent, emergency, call.boundary.now)?;
        let result = broker.cancel(order).await;
        self.finish(
            attempt.as_deref(),
            result.as_ref().map(|()| &[][..]),
            emergency,
            call.boundary.now,
        );
        result.map_err(RouterRefusal::Broker)
    }

    /// The emergency cancellation of one order (`cancel_order`), minted by
    /// the emergency dispatcher with the intent source
    /// `emergency_reduction`: admitted past the kill switch and MTM latches,
    /// then the lock, the ACL, the read-only check and the gate; never
    /// tagged.
    ///
    /// # Errors
    ///
    /// [`RouterRefusal::NotEmergency`] for a request that is not an
    /// emergency, then the first refusal.
    pub async fn emergency_cancel<B: Broker>(
        &mut self,
        broker: &B,
        context: SafetyContext,
        payload: Payload,
        call: &WriteCall<'_>,
    ) -> Result<(), RouterRefusal> {
        if call.request.intent_source.as_deref() != Some(EMERGENCY_INTENT_SOURCE) {
            return Err(RouterRefusal::NotEmergency);
        }
        self.admit(broker, call, true)?;
        let gated = self.verify(context, payload, call)?;
        let order = GatedCancel::emergency(gated).map_err(RouterRefusal::Payload)?;
        self.cancel_verified(broker, order, call, true).await
    }

    /// Dispatches one extended write verb (`execute_gated`): the verb must
    /// be one of the gate's extended verbs and the payload's `_op` must be
    /// it. An emergency write (intent source `emergency_reduction`) may
    /// only be a reducing verb and is admitted past the latches.
    ///
    /// # Errors
    ///
    /// The first [`RouterRefusal`].
    pub async fn execute_gated<B: Broker>(
        &mut self,
        broker: &B,
        verb: &str,
        context: SafetyContext,
        payload: Payload,
        call: &WriteCall<'_>,
    ) -> Result<WriteSummary, RouterRefusal> {
        if !GATED_WRITE_VERBS.contains(&verb) {
            return Err(RouterRefusal::UnknownVerb);
        }
        if !matches!(payload.get("_op"), Some(Value::Text(op)) if op == verb) {
            return Err(RouterRefusal::VerbMismatch);
        }
        let emergency = call.request.intent_source.as_deref() == Some(EMERGENCY_INTENT_SOURCE);
        if emergency && !is_emergency_reducing_verb(verb) {
            return Err(RouterRefusal::EmergencyVerbNotReducing);
        }
        self.admit(broker, call, emergency)?;
        let gated = self.verify(context, payload, call)?;
        let write = GatedWrite::new(gated, verb).map_err(RouterRefusal::Payload)?;
        let exchange = payload_exchange(write.fields());
        if !emergency {
            let named = (!is_emergency_reducing_verb(verb))
                .then(|| uncounted_leg(write.fields()))
                .flatten();
            if let Some(exchange) = named.or_else(|| unproven_quantity(write.fields(), "")) {
                return Err(RouterRefusal::QuantityUnit { exchange });
            }
        }
        // Counted, as the broker counts it, and never refused by the count.
        self.budget
            .record(&rules_broker(call.adapter_id), call.monotonic, call.today)
            .map_err(|error| RouterRefusal::RulesUnreadable(error.code()))?;
        if !emergency {
            let _tag = self.tag(broker, call, &exchange)?;
        }
        self.throttle(call, &exchange)?;
        let intent = DispatchIntent {
            adapter_id: call.adapter_id.to_owned(),
            account_id: call.account_id.to_owned(),
            operation: verb.to_owned(),
            target_order_id: text_of(write.fields(), "order_id"),
            ..DispatchIntent::default()
        };
        let attempt = self.begin(intent, emergency, call.boundary.now)?;
        let result = broker.execute(write).await;
        if let Ok(summary) = &result {
            self.count_pieces(call, &exchange, summary.order_ids.len());
        }
        self.finish(
            attempt.as_deref(),
            result.as_ref().map(|summary| summary.order_ids.as_slice()),
            emergency,
            call.boundary.now,
        );
        result.map_err(RouterRefusal::Broker)
    }

    // ------------------------------------------------------------------
    // The lifecycle ledger and its reconciliation
    // ------------------------------------------------------------------

    /// The ledger, to read.
    #[must_use]
    pub const fn lifecycle(&self) -> &LifecycleLedger {
        &self.lifecycle
    }

    /// The attempts whose faults this router holds.
    #[must_use]
    pub fn lifecycle_faults(&self) -> Vec<&str> {
        self.faults.keys().map(String::as_str).collect()
    }

    /// This router's generation.
    #[must_use]
    pub fn generation(&self) -> &str {
        &self.generation
    }

    /// Takes a ledger kept from an earlier process: attempts left prepared
    /// failed before invoke, attempts left invoked are `OUTCOME_UNKNOWN`,
    /// and every unresolved attempt is held as this router's fault.
    pub fn restore_lifecycle(
        &mut self,
        mut ledger: LifecycleLedger,
        now: flinttrade_core::ist::IstDateTime,
    ) {
        ledger.recover_after_restart(now);
        for attempt in ledger.unresolved_outcomes() {
            let kind = if attempt.error_kind.is_empty() {
                "durable unresolved broker outcome"
            } else {
                &attempt.error_kind
            };
            self.faults
                .insert(attempt.attempt_id.clone(), kind.to_owned());
        }
        self.lifecycle = ledger;
    }

    /// Keeps every attempt in `record` from now on, so a restart remembers an
    /// order that was sent and never answered.
    pub fn keep_attempts(&mut self, record: Box<dyn AttemptRecord>) {
        self.record = Some(record);
    }

    /// Marks the ledger critical: nothing but a cancel goes until a restart.
    pub fn mark_lifecycle_critical(&mut self, reason: &str) {
        self.lifecycle.mark_health_critical(reason);
    }

    /// Lets go of the attempts of earlier days
    /// ([`LifecycleLedger::end_past_days`]), and of their faults. Delta has no
    /// order for the day: one stays until it fills or is cancelled, so what is
    /// unknown there is held until it is settled. An exit the broker keeps
    /// for days lasts too.
    pub fn end_past_days(&mut self, today: Date) {
        let lasts = |attempt: &DispatchAttempt| {
            attempt.intent.adapter_id == BrokerId::Delta.code()
                || attempt.intent.operation == KEPT_OPERATION
        };
        for attempt in self.lifecycle.end_past_days(today, lasts) {
            if self.faults.remove(&attempt).is_some() {
                self.forget(&attempt);
            }
        }
    }

    /// Ends an attempt on a person's word ([`LifecycleLedger::settle`]), and
    /// with it its fault and its copy on disk.
    ///
    /// # Errors
    ///
    /// The ledger's [`LifecycleError`]; the account then stays held.
    pub fn settle(
        &mut self,
        attempt_id: &str,
        selector: &str,
        said: (&[String], Option<&str>),
        book: (&[ObservedOrder], flinttrade_core::ist::IstDateTime),
    ) -> Result<DispatchAttempt, LifecycleError> {
        let settled = self.lifecycle.settle(attempt_id, selector, said, book)?;
        self.faults.remove(attempt_id);
        self.forget(attempt_id);
        Ok(settled)
    }

    /// Records a broker snapshot of one account's orders in the ledger.
    ///
    /// # Errors
    ///
    /// The ledger's [`LifecycleError`].
    pub fn record_snapshot(
        &mut self,
        adapter_id: &str,
        account_id: &str,
        orders: &[ObservedOrder],
        observed_at: flinttrade_core::ist::IstDateTime,
    ) -> Result<u64, LifecycleError> {
        self.lifecycle
            .record_snapshot(adapter_id, account_id, orders, observed_at)
    }

    /// Keeps the operator's decision ([`LifecycleLedger::prepare_resolution`]).
    ///
    /// # Errors
    ///
    /// The ledger's [`LifecycleError`].
    pub fn prepare_resolution(
        &mut self,
        decision: &Decision,
    ) -> Result<Resolution, LifecycleError> {
        self.lifecycle.prepare_resolution(decision)
    }

    /// Finalises an audited decision
    /// ([`LifecycleLedger::finalize_resolution`]).
    ///
    /// # Errors
    ///
    /// The ledger's [`LifecycleError`].
    pub fn finalize_resolution(
        &mut self,
        resolution_id: &str,
        audit_reference: &str,
        verify_audit: &dyn Fn(&str, &str, &str) -> bool,
    ) -> Result<Resolution, LifecycleError> {
        self.lifecycle
            .finalize_resolution(resolution_id, audit_reference, verify_audit)
    }

    /// Clears one attempt's fault once its decision is durably past audit
    /// (`PENDING_ROUTER_CLEAR` for exactly this decision and selector), and
    /// answers a receipt bound to this router. Asking again for the same
    /// decision answers the same receipt; an attempt this router holds no
    /// fault for answers `None`.
    ///
    /// # Errors
    ///
    /// [`LifecycleError::ResolutionState`] when the attempt is not durably
    /// waiting for this clear.
    pub fn clear_lifecycle_fault(
        &mut self,
        attempt_id: &str,
        resolution_id: &str,
        selector: &str,
    ) -> Result<Option<RouterClearReceipt>, LifecycleError> {
        let binding = self.lifecycle.pending_router_clear(attempt_id);
        if binding
            .as_ref()
            .map(|(id, sel)| (id.as_str(), sel.as_str()))
            != Some((resolution_id, selector))
        {
            return Err(LifecycleError::ResolutionState);
        }
        if let Some(receipt) = self.clear_receipts.get(resolution_id) {
            return Ok(Some(receipt.clone()));
        }
        if self.faults.remove(attempt_id).is_none() {
            return Ok(None);
        }
        let receipt = RouterClearReceipt {
            receipt_id: format!(
                "{}-clear-{}",
                self.generation,
                self.clear_receipts.len() + 1
            ),
            resolution_id: resolution_id.to_owned(),
            attempt_id: attempt_id.to_owned(),
            selector: selector.to_owned(),
            router_generation: self.generation.clone(),
        };
        self.clear_receipts
            .insert(resolution_id.to_owned(), receipt.clone());
        Ok(Some(receipt))
    }

    /// Whether `receipt` is one this router made and still stands by.
    #[must_use]
    pub fn verify_lifecycle_fault_clear(&self, receipt: &RouterClearReceipt) -> bool {
        self.clear_receipts.get(&receipt.resolution_id) == Some(receipt)
            && receipt.router_generation == self.generation
            && !self.faults.contains_key(&receipt.attempt_id)
    }

    /// Commits a decision with this router's clear receipt
    /// ([`LifecycleLedger::complete_resolution`]).
    ///
    /// # Errors
    ///
    /// The ledger's [`LifecycleError`].
    pub fn complete_resolution(
        &mut self,
        resolution_id: &str,
        receipt: &RouterClearReceipt,
        verify_audit: &dyn Fn(&str, &str, &str) -> bool,
    ) -> Result<Resolution, LifecycleError> {
        let verified = self.verify_lifecycle_fault_clear(receipt);
        self.lifecycle
            .complete_resolution(resolution_id, receipt, verify_audit, &|_| verified)
    }
}

// ---------------------------------------------------------------------------
// What the ledger records of a write
// ---------------------------------------------------------------------------

fn place_intent(call: &WriteCall<'_>, operation: &str, fields: &PlaceFields) -> DispatchIntent {
    let number = |text: &str| {
        if text.trim().is_empty() {
            Some(Decimal::ZERO)
        } else {
            parse_decimal(text)
        }
    };
    let item = match (
        number(&fields.quantity),
        number(&fields.price),
        number(&fields.trigger_price),
    ) {
        (Some(quantity), Some(price), Some(trigger_price)) => vec![OrderIntent {
            symbol: fields.symbol.clone(),
            exchange: fields.exchange.clone(),
            product: fields.product.clone(),
            action: fields.action.clone(),
            price_type: fields.pricetype.clone(),
            variety: fields.variety.clone(),
            validity: fields.validity.clone().unwrap_or_default(),
            strategy: String::new(),
            quantity,
            price,
            trigger_price,
        }],
        // A number the ledger cannot read leaves no intent to match, so the
        // attempt can never be proven applied or absent: it stays blocked.
        _ => Vec::new(),
    };
    DispatchIntent {
        adapter_id: call.adapter_id.to_owned(),
        account_id: call.account_id.to_owned(),
        operation: operation.to_owned(),
        items: item,
        ..DispatchIntent::default()
    }
}

/// The recovery field each modify key speaks for.
const MODIFY_KEYS: [(&str, &str); 13] = [
    ("symbol", "symbol"),
    ("exchange", "exchange"),
    ("product", "product"),
    ("action", "action"),
    ("quantity", "quantity"),
    ("qty", "quantity"),
    ("price", "price"),
    ("trigger_price", "trigger_price"),
    ("pricetype", "price_type"),
    ("order_type", "price_type"),
    ("price_type", "price_type"),
    ("variety", "variety"),
    ("validity", "validity"),
];

fn modify_intent(
    call: &WriteCall<'_>,
    order_id: &str,
    changes: &BTreeMap<String, Value>,
) -> DispatchIntent {
    let mut requested = BTreeMap::new();
    for (key, field) in MODIFY_KEYS {
        let Some(text) = text_of(changes, key) else {
            continue;
        };
        let value = if matches!(field, "quantity" | "price" | "trigger_price") {
            match parse_decimal(&text) {
                Some(number) => FieldValue::Number(number),
                None => continue,
            }
        } else {
            FieldValue::Text(text)
        };
        requested.insert(field.to_owned(), value);
    }
    DispatchIntent {
        adapter_id: call.adapter_id.to_owned(),
        account_id: call.account_id.to_owned(),
        operation: "modify_order".to_owned(),
        target_order_id: Some(order_id.to_owned()),
        modify_requested: requested,
        // The router does not read the order before a modify, so no
        // baseline is kept: the modify can be proven applied, never not
        // applied.
        ..DispatchIntent::default()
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

/// Whether `exchange` names one whose quantities no broker is proven to count
/// in units: a commodity or a currency exchange.
pub(crate) fn names_uncounted(exchange: &str) -> bool {
    Exchange::from_code(&exchange.trim().to_uppercase()).is_ok_and(is_uncounted)
}

/// The first such exchange a payload names, on itself or on any nested
/// order or leg.
fn uncounted_leg(fields: &BTreeMap<String, Value>) -> Option<String> {
    fn within(value: &Value) -> Option<String> {
        match value {
            Value::Map(inner) => uncounted_leg(inner),
            Value::List(items) => items.iter().find_map(within),
            _ => None,
        }
    }
    text_of(fields, "exchange")
        .filter(|exchange| names_uncounted(exchange))
        .or_else(|| fields.values().find_map(within))
}

/// The exchange of the first quantity in a payload, on itself or on any
/// nested order or leg, that is on such an exchange or whose exchange nobody named
/// (then empty). `outer` is the exchange the enclosing order names.
fn unproven_quantity(fields: &BTreeMap<String, Value>, outer: &str) -> Option<String> {
    fn within(value: &Value, outer: &str) -> Option<String> {
        match value {
            Value::Map(inner) => unproven_quantity(inner, outer),
            Value::List(items) => items.iter().find_map(|item| within(item, outer)),
            _ => None,
        }
    }
    let exchange = text_of(fields, "exchange").unwrap_or_else(|| outer.to_owned());
    let counted = fields.contains_key("quantity");
    if counted && (exchange.trim().is_empty() || names_uncounted(&exchange)) {
        return Some(exchange);
    }
    fields.values().find_map(|value| within(value, &exchange))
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

    /// The side the order named, if it named one.
    fn side(&self) -> Option<Side> {
        Side::from_code(&self.action.trim().to_uppercase()).ok()
    }

    /// The order as the Live guard reads it.
    fn live_order<'a>(&self, order_type: &'a str, exit_only: bool) -> LiveOrder<'a> {
        LiveOrder {
            order_type,
            side: self.side(),
            price: self.price,
            trigger: self.trigger_price,
            exit_only,
        }
    }

    /// Every rule result for the order (`evaluate` in the gateway): a blank
    /// exchange gets only the every-exchange rows, a blank order type is
    /// read as MARKET and keeps only the every-type rows.
    fn evaluate(
        &self,
        broker: &str,
        today: Date,
        last_price: Option<Decimal>,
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
        let side = self.side();
        let mut facts = OrderFacts::new(
            &self.symbol,
            exchange,
            order_type,
            side.unwrap_or(Side::Buy),
        );
        facts.price = self.price;
        facts.trigger_price = self.trigger_price;
        facts.side_known = side.is_some();
        facts.last_price = last_price;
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
        .evaluate(
            &rules_broker(call.adapter_id),
            call.today,
            call.last_price,
            None,
        )
        .map_err(|error| RouterRefusal::RulesUnreadable(error.code()))?;
    if blocking(&results).is_empty() {
        Ok(())
    } else {
        Err(RouterRefusal::OrderRules(results))
    }
}

/// The exit cap (`_cap_exit_order` and `exit_admission`): reads the net
/// position and cuts the ticket to what it may still close once the exits
/// already waiting have filled. The orders are read first, so one that fills
/// in between is never missed.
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
    let side = input.side().unwrap_or(Side::Buy);
    let waiting = broker
        .exiting_units(&input.symbol, &input.exchange, product, side)
        .await
        .map_err(|_| RouterRefusal::PositionUnreadable)?;
    let net = broker
        .net_position(&input.symbol, &input.exchange, product)
        .await
        .map_err(|_| RouterRefusal::PositionUnreadable)?;
    let mut held = exit_open_quantity(net, side);
    if side == Side::Sell && product.eq_ignore_ascii_case("CNC") {
        held = held.max(call.shares);
    }
    let open = held.saturating_sub(waiting);
    if held > 0 && open < 1 {
        return Err(RouterRefusal::ExitAlreadyWaiting);
    }
    cut_exit(order, input, call, open)
}

/// The exit for no more than the `open` units it may close.
fn cut_exit(
    order: GatedPlace,
    input: &RuleInput,
    call: &WriteCall<'_>,
    open: i64,
) -> Result<GatedPlace, RouterRefusal> {
    let results = input
        .evaluate("all", call.today, None, Some(open))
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
