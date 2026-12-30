//! The order lifecycle ledger: every broker write attempt, written before
//! the adapter is called, and the operator's decision on an attempt whose
//! outcome is unknown.
//!
//! The rules of the engine's `OrderLifecycleLedger`
//! (`local_state_provider.py`), as a value the caller owns:
//!
//! - **Attempts.** A write is *prepared* (its intent recorded) before the
//!   adapter is called, *invoked* at the call, then *acknowledged*, *failed
//!   before invoke* or *outcome unknown*. An attempt whose acknowledgement
//!   was lost, or that failed after the call, is `OUTCOME_UNKNOWN`: the order
//!   may have filled and vanished, or carry an id FlintTrade never saw.
//! - **Blocking.** While any attempt is `OUTCOME_UNKNOWN`, or any decision on
//!   one is not yet committed, or the ledger is marked critical, no ordinary
//!   write is ready ([`LifecycleLedger::assert_write_ready`]). A clean broker
//!   snapshot never clears it.
//! - **Restart.** An attempt left prepared by a crash failed before invoke;
//!   one left invoked is `OUTCOME_UNKNOWN`
//!   ([`LifecycleLedger::recover_after_restart`]).
//! - **Snapshots.** Broker snapshots per account come in generations whose
//!   times only move forward: an older snapshot, or one at the same time with
//!   other content, is refused. Each order id keeps the time it was first
//!   seen, and every generation's observations are kept, so a later changed
//!   or empty snapshot cannot erase earlier evidence.
//! - **Decisions.** The operator confirms an attempt applied, not applied or
//!   (for a basket) partly applied against a snapshot taken after the
//!   outcome became unknown. Placements need every broker id present in that
//!   snapshot, first seen after the call and matching every material field
//!   of the intent; a not-applied child must have no matching order seen
//!   since the call. A basket's ids are bound to explicit child indexes that
//!   partition every child. Modify and cancel have their own evidence; an
//!   operation with none, missing broker fields or an `UNKNOWN` marker stays
//!   blocked. The decision is kept as `PENDING_AUDIT`, becomes
//!   `PENDING_ROUTER_CLEAR` once a verified audit receipt binds it (the
//!   attempt then takes its confirmed state), and is `COMMITTED` only once
//!   the current router has cleared that attempt's fault and its receipt
//!   verifies.
//!
//! Attempts are kept on disk through an [`AttemptRecord`], and a kept one
//! comes back with [`LifecycleLedger::of_kept`]. An order that is good for the
//! day only has ended by the next one, so [`LifecycleLedger::end_past_days`]
//! then lets its attempt go.
//!
//! - **A person's own word.** The evidence above needs fields some brokers
//!   never give, and none is left after a restart. So a person may also end an
//!   attempt themselves ([`LifecycleLedger::settle`]): they are shown every
//!   order of a fresh book that may be it, and what they say holds only for
//!   exactly those orders.
//!
//! The storage itself, the audit chain and the operator's session and PIN stay
//! with the caller, which passes their answers in.

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use time::{Date, Duration};

use super::gate::sha256_hex;
use crate::ist::IstDateTime;

/// The placement operations: each places one order, or a basket of them.
pub const PLACEMENT_OPERATIONS: [&str; 4] = [
    "place_order",
    "place_multi_order",
    "place_reducing_order",
    "place_kept_exit",
];

/// The fields a modify's recovery compares.
pub const MODIFY_RECOVERY_FIELDS: [&str; 10] = [
    "symbol",
    "exchange",
    "product",
    "action",
    "quantity",
    "price",
    "trigger_price",
    "price_type",
    "variety",
    "validity",
];

/// What an attempt's id begins with, before its number.
const ATTEMPT_ID: &str = "attempt-";

/// How long after a write its outcome may be settled by looking: an order
/// still on its way would not be in the book yet.
pub const SETTLE_AFTER: Duration = Duration::seconds(30);

/// The longest operator note.
pub const MAX_NOTE_CHARS: usize = 500;

/// Where one write attempt stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DispatchState {
    /// The intent is recorded; the adapter has not been called.
    Prepared,
    /// The adapter was called.
    Invoked,
    /// The broker acknowledged the write.
    Acknowledged,
    /// Nothing reached the broker.
    FailedBeforeInvoke,
    /// The adapter was called and its outcome is not known.
    OutcomeUnknown,
    /// The operator confirmed it applied.
    ConfirmedApplied,
    /// The operator confirmed it did not apply.
    ConfirmedNotApplied,
    /// The operator confirmed part of a basket applied.
    ConfirmedPartial,
}

impl DispatchState {
    /// The engine's name for the state.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Prepared => "PREPARED",
            Self::Invoked => "INVOKED",
            Self::Acknowledged => "ACKNOWLEDGED",
            Self::FailedBeforeInvoke => "FAILED_BEFORE_INVOKE",
            Self::OutcomeUnknown => "OUTCOME_UNKNOWN",
            Self::ConfirmedApplied => "CONFIRMED_APPLIED",
            Self::ConfirmedNotApplied => "CONFIRMED_NOT_APPLIED",
            Self::ConfirmedPartial => "CONFIRMED_PARTIAL",
        }
    }
}

/// One field of a modify, as asked or as it stood before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FieldValue {
    /// A code or a name, compared without regard to case.
    Text(String),
    /// A quantity or a price, compared exactly.
    Number(Decimal),
}

impl FieldValue {
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Text(left), Self::Text(right)) => {
                left.trim().to_uppercase() == right.trim().to_uppercase()
            }
            (Self::Number(left), Self::Number(right)) => left == right,
            _ => false,
        }
    }
}

/// What one placed order was meant to be.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OrderIntent {
    /// Contract symbol.
    pub symbol: String,
    /// Exchange code.
    pub exchange: String,
    /// Product code.
    pub product: String,
    /// BUY or SELL.
    pub action: String,
    /// Order type code.
    pub price_type: String,
    /// Variety (`regular`, ...).
    pub variety: String,
    /// Validity.
    pub validity: String,
    /// Strategy label.
    pub strategy: String,
    /// Units.
    pub quantity: Decimal,
    /// Limit price (0 for none).
    pub price: Decimal,
    /// Stop trigger (0 for none).
    pub trigger_price: Decimal,
}

/// What a write meant to do, recorded before the adapter is called.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DispatchIntent {
    /// The adapter.
    pub adapter_id: String,
    /// The account within it.
    pub account_id: String,
    /// The write verb (`place_order`, `modify_order`, `cancel_order`, an
    /// extended verb).
    pub operation: String,
    /// For a placement, each order in it (one, or a basket's children in
    /// order).
    pub items: Vec<OrderIntent>,
    /// For a modify or cancel, the order it acts on.
    pub target_order_id: Option<String>,
    /// For a modify, the fields asked for and their new values.
    pub modify_requested: BTreeMap<String, FieldValue>,
    /// For a modify, the same fields as they stood before the write.
    pub modify_baseline: BTreeMap<String, FieldValue>,
}

/// One write attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchAttempt {
    /// Its id.
    pub attempt_id: String,
    /// What it meant to do.
    pub intent: DispatchIntent,
    /// The IST trading date it was prepared on.
    pub business_date: Date,
    /// An emergency reducing write.
    pub emergency: bool,
    /// Where it stands.
    pub state: DispatchState,
    /// When it was prepared.
    pub prepared_at: IstDateTime,
    /// When the adapter was called.
    pub invoked_at: Option<IstDateTime>,
    /// When it reached an end state.
    pub completed_at: Option<IstDateTime>,
    /// Why it failed or is unknown.
    pub error_kind: String,
    /// The broker ids it was acknowledged with.
    pub broker_order_ids: Vec<String>,
    /// Whether the ledger holds this account's order history since before
    /// the call; an attempt without it cannot be proven not applied.
    pub history_complete: bool,
}

impl DispatchAttempt {
    /// `adapter:account`.
    #[must_use]
    pub fn selector(&self) -> String {
        format!("{}:{}", self.intent.adapter_id, self.intent.account_id)
    }
}

/// One order as a broker snapshot showed it. A field the broker omitted is
/// `None`, never a made-up zero; a text field the broker marked `UNKNOWN`
/// reads as unknown.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ObservedOrder {
    /// The broker's order id.
    pub broker_order_id: String,
    /// Contract symbol.
    pub symbol: Option<String>,
    /// Exchange.
    pub exchange: Option<String>,
    /// Product.
    pub product: Option<String>,
    /// BUY or SELL.
    pub action: Option<String>,
    /// Order type.
    pub price_type: Option<String>,
    /// Variety.
    pub variety: Option<String>,
    /// Validity.
    pub validity: Option<String>,
    /// Strategy label.
    pub strategy: Option<String>,
    /// Units.
    pub quantity: Option<Decimal>,
    /// Limit price.
    pub price: Option<Decimal>,
    /// Stop trigger.
    pub trigger_price: Option<Decimal>,
    /// The normalised status (`OPEN`, `CANCELLED`, ...).
    pub status: String,
}

impl ObservedOrder {
    fn text(&self, field: &str) -> Option<&str> {
        match field {
            "symbol" => self.symbol.as_deref(),
            "exchange" => self.exchange.as_deref(),
            "product" => self.product.as_deref(),
            "action" => self.action.as_deref(),
            "price_type" => self.price_type.as_deref(),
            "variety" => self.variety.as_deref(),
            "validity" => self.validity.as_deref(),
            "strategy" => self.strategy.as_deref(),
            _ => None,
        }
    }

    fn number(&self, field: &str) -> Option<Decimal> {
        match field {
            "quantity" => self.quantity,
            "price" => self.price,
            "trigger_price" => self.trigger_price,
            _ => None,
        }
    }

    fn field(&self, field: &str) -> Option<FieldValue> {
        self.number(field).map(FieldValue::Number).or_else(|| {
            self.text(field)
                .filter(|text| !is_unknown(text))
                .map(|text| FieldValue::Text(text.to_owned()))
        })
    }

    fn digest_line(&self) -> String {
        let text = |value: &Option<String>| value.clone().unwrap_or_else(|| "\u{0}".into());
        let number =
            |value: Option<Decimal>| value.map_or_else(|| "\u{0}".into(), |v| v.to_string());
        [
            self.broker_order_id.clone(),
            text(&self.symbol),
            text(&self.exchange),
            text(&self.product),
            text(&self.action),
            text(&self.price_type),
            text(&self.variety),
            text(&self.validity),
            text(&self.strategy),
            number(self.quantity),
            number(self.price),
            number(self.trigger_price),
            self.status.clone(),
        ]
        .join("\u{1}")
    }
}

fn is_unknown(text: &str) -> bool {
    text.trim().eq_ignore_ascii_case("UNKNOWN")
}

fn same_text(observed: Option<&str>, intended: &str) -> bool {
    observed
        .is_some_and(|observed| observed.trim().to_uppercase() == intended.trim().to_uppercase())
}

/// Every material field matches the intent exactly; nothing is omitted or
/// `UNKNOWN`.
fn matches_material(order: &ObservedOrder, intent: &OrderIntent) -> bool {
    let texts = [
        ("symbol", &intent.symbol),
        ("exchange", &intent.exchange),
        ("product", &intent.product),
        ("action", &intent.action),
        ("price_type", &intent.price_type),
        ("variety", &intent.variety),
        ("validity", &intent.validity),
        ("strategy", &intent.strategy),
    ];
    texts.iter().all(|(field, intended)| {
        order
            .text(field)
            .is_some_and(|observed| !is_unknown(observed) && same_text(Some(observed), intended))
    }) && order.quantity == Some(intent.quantity)
        && order.price == Some(intent.price)
        && order.trigger_price == Some(intent.trigger_price)
}

/// Close enough to an intent that it could be the intent applied: the same
/// contract, product, side and quantity. An omitted field is treated as a
/// match, so missing evidence never proves an order absent.
fn matches_core(order: &ObservedOrder, intent: &OrderIntent) -> bool {
    let text = |field: &str, intended: &str| {
        order
            .text(field)
            .is_none_or(|observed| is_unknown(observed) || same_text(Some(observed), intended))
    };
    text("symbol", &intent.symbol)
        && text("exchange", &intent.exchange)
        && text("product", &intent.product)
        && text("action", &intent.action)
        && order
            .quantity
            .is_none_or(|quantity| quantity == intent.quantity)
}

/// Whether `order` may be `intent` or a part of it: the same contract and side.
/// What the broker does not say counts as the same. An order over the freeze
/// goes in pieces and a broker may name the product its own way, so neither
/// hides an order: the person sees them and tells.
fn may_be(order: &ObservedOrder, intent: &OrderIntent) -> bool {
    let contract = ObservedOrder {
        quantity: None,
        product: None,
        ..order.clone()
    };
    matches_core(&contract, intent)
}

/// How a modify stands on a fresh order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChangeState {
    Applied,
    NotApplied,
    Partial,
    Unverifiable,
}

fn change_state(order: &ObservedOrder, intent: &DispatchIntent) -> ChangeState {
    let requested = &intent.modify_requested;
    if requested.is_empty()
        || requested
            .keys()
            .any(|field| !MODIFY_RECOVERY_FIELDS.contains(&field.as_str()))
    {
        return ChangeState::Unverifiable;
    }
    let mut all_applied = true;
    let mut all_baseline = true;
    let mut each_either = true;
    for (field, wanted) in requested {
        let Some(observed) = order.field(field) else {
            return ChangeState::Unverifiable;
        };
        let applied = observed.same(wanted);
        let baseline = intent
            .modify_baseline
            .get(field)
            .is_some_and(|before| observed.same(before));
        all_applied &= applied;
        all_baseline &= baseline;
        each_either &= applied || baseline;
    }
    if all_applied {
        ChangeState::Applied
    } else if all_baseline {
        ChangeState::NotApplied
    } else if each_either {
        ChangeState::Partial
    } else {
        ChangeState::Unverifiable
    }
}

/// Where the attempts that a restart must not forget are kept.
pub trait AttemptRecord: std::fmt::Debug + Send {
    /// Keeps `attempt` as it stands, over an earlier copy of it. It is on
    /// disk when this returns.
    ///
    /// # Errors
    ///
    /// When it could not be written.
    fn keep(&mut self, attempt: &DispatchAttempt) -> Result<(), AttemptNotKept>;

    /// Forgets an attempt that ended.
    ///
    /// # Errors
    ///
    /// When it could not be removed: it then comes back at a restart.
    fn forget(&mut self, attempt_id: &str) -> Result<(), AttemptNotKept>;
}

/// The record could not be changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttemptNotKept;

/// Why the ledger refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LifecycleError {
    /// An attempt's outcome is unknown, or a decision on one is not yet
    /// committed: no ordinary write until it is reconciled.
    OutcomeUnresolved,
    /// The ledger was marked critical.
    HealthCritical(String),
    /// No such attempt.
    UnknownAttempt(String),
    /// The attempt cannot move from its state to that one.
    BadTransition {
        /// Where it stands.
        from: DispatchState,
        /// Where it was asked to go.
        to: DispatchState,
    },
    /// The intent names no adapter, account or operation.
    IntentIncomplete,
    /// A snapshot older than the last one for its account.
    SnapshotStale,
    /// A snapshot at the same time as the last one with other content.
    SnapshotConflict,
    /// A snapshot naming one order id twice, or an id that is not canonical.
    SnapshotInvalid,
    /// The decision itself is malformed; the reason.
    DecisionInvalid(&'static str),
    /// The decision does not name the attempt's account and date.
    SelectorMismatch,
    /// The attempt is not waiting for a decision.
    NotAwaitingDecision,
    /// No snapshot for the account taken after the outcome became unknown.
    SnapshotNotFresh,
    /// A pending decision may be retried only against a newer generation.
    NeedsNewerGeneration,
    /// The attempt already has another decision.
    DecisionConflict,
    /// The evidence does not support the decision; the reason.
    Evidence(&'static str),
    /// No such decision.
    UnknownResolution(String),
    /// The decision is not in the state this step needs.
    ResolutionState,
    /// The audit receipt did not verify.
    AuditReceiptInvalid,
    /// The router-clear receipt did not verify or does not match.
    RouterClearInvalid,
    /// It is too soon after the write to say what became of it.
    TooSoon,
    /// The orders that may be the attempt are not the ones the person saw.
    OrdersChanged,
}

impl LifecycleError {
    /// The stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::OutcomeUnresolved => "lifecycle_outcome_unresolved",
            Self::HealthCritical(_) => "lifecycle_critical",
            Self::UnknownAttempt(_) => "lifecycle_unknown_attempt",
            Self::BadTransition { .. } => "lifecycle_bad_transition",
            Self::IntentIncomplete => "lifecycle_intent_incomplete",
            Self::SnapshotStale => "snapshot_stale",
            Self::SnapshotConflict => "snapshot_conflict",
            Self::SnapshotInvalid => "snapshot_invalid",
            Self::DecisionInvalid(_) => "decision_invalid",
            Self::SelectorMismatch => "decision_selector_mismatch",
            Self::NotAwaitingDecision => "decision_not_awaited",
            Self::SnapshotNotFresh => "decision_snapshot_not_fresh",
            Self::NeedsNewerGeneration => "decision_needs_newer_generation",
            Self::DecisionConflict => "decision_conflict",
            Self::Evidence(_) => "decision_evidence_insufficient",
            Self::UnknownResolution(_) => "decision_unknown",
            Self::ResolutionState => "decision_state",
            Self::AuditReceiptInvalid => "audit_receipt_invalid",
            Self::RouterClearInvalid => "router_clear_invalid",
            Self::TooSoon => "settle_too_soon",
            Self::OrdersChanged => "settle_orders_changed",
        }
    }
}

/// The operator's decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolutionOutcome {
    /// The write applied.
    Applied,
    /// The write did not apply.
    NotApplied,
    /// Part of a basket applied.
    Partial,
}

impl ResolutionOutcome {
    /// The engine's name.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Applied => "confirmed_applied",
            Self::NotApplied => "confirmed_not_applied",
            Self::Partial => "confirmed_partial",
        }
    }
}

/// Where a decision stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolutionStatus {
    /// Kept, waiting for its audit receipt.
    PendingAudit,
    /// Audited and applied to the attempt; the router's fault is not yet
    /// cleared.
    PendingRouterClear,
    /// Done.
    Committed,
}

impl ResolutionStatus {
    /// The engine's name.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::PendingAudit => "PENDING_AUDIT",
            Self::PendingRouterClear => "PENDING_ROUTER_CLEAR",
            Self::Committed => "COMMITTED",
        }
    }
}

/// What the operator typed, with who they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// The attempt.
    pub attempt_id: String,
    /// Its adapter, typed again.
    pub adapter_id: String,
    /// Its account, typed again.
    pub account_id: String,
    /// Its IST trading date.
    pub business_date: Date,
    /// The decision.
    pub outcome: ResolutionOutcome,
    /// For a placement applied, its broker ids.
    pub broker_order_ids: Vec<String>,
    /// For a basket, each id's child index (from 0), in the ids' order.
    pub broker_order_item_indexes: Vec<usize>,
    /// For a basket, the children that did not apply.
    pub not_applied_item_indexes: Vec<usize>,
    /// Who decided.
    pub actor_type: String,
    /// Which one.
    pub actor_id: String,
    /// Why; needed for not applied and partial.
    pub note: String,
    /// The forced reconciliation's generation this decision rests on; the
    /// latest when `None`.
    pub required_generation: Option<u64>,
}

/// A decision as the ledger keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    /// Its id.
    pub resolution_id: String,
    /// The decision, its ids and indexes in canonical order.
    pub decision: Decision,
    /// The snapshot it rests on.
    pub snapshot_generation: u64,
    /// That snapshot's time.
    pub snapshot_observed_at: IstDateTime,
    /// That snapshot's content digest.
    pub snapshot_digest: String,
    /// The digest that binds the decision to the snapshot.
    pub evidence_digest: String,
    /// Where it stands.
    pub status: ResolutionStatus,
    /// The audit receipt it was finalised with.
    pub audit_reference: Option<String>,
    /// The router generation that cleared it.
    pub router_generation: Option<String>,
}

/// A router's proof that it cleared one attempt's fault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouterClearReceipt {
    /// The receipt's id.
    pub receipt_id: String,
    /// The decision it clears for.
    pub resolution_id: String,
    /// The attempt.
    pub attempt_id: String,
    /// `adapter:account`.
    pub selector: String,
    /// The router generation that cleared it.
    pub router_generation: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    generation: u64,
    observed_at: IstDateTime,
    digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Observation {
    generation: u64,
    first_seen_at: IstDateTime,
    order: ObservedOrder,
}

/// The ledger.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LifecycleLedger {
    attempts: BTreeMap<String, DispatchAttempt>,
    attempt_sequence: u64,
    critical: Option<String>,
    snapshots: BTreeMap<String, Vec<Snapshot>>,
    observations: BTreeMap<String, Vec<Observation>>,
    first_seen: BTreeMap<(String, String), IstDateTime>,
    resolutions: BTreeMap<String, Resolution>,
    by_attempt: BTreeMap<String, String>,
    archived: Vec<Resolution>,
    resolution_sequence: u64,
}

fn canonical_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| !c.is_whitespace() && !c.is_control())
}

impl LifecycleLedger {
    /// An empty ledger.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A ledger of the attempts an earlier process kept. What the broker
    /// showed before then is gone, so none of them can be proven not applied.
    /// The caller goes on with [`Self::recover_after_restart`].
    #[must_use]
    pub fn of_kept(attempts: Vec<DispatchAttempt>) -> Self {
        let mut ledger = Self::new();
        for mut attempt in attempts {
            attempt.history_complete = false;
            let number = attempt
                .attempt_id
                .strip_prefix(ATTEMPT_ID)
                .and_then(|number| number.parse().ok())
                .unwrap_or(0);
            ledger.attempt_sequence = ledger.attempt_sequence.max(number);
            ledger.attempts.insert(attempt.attempt_id.clone(), attempt);
        }
        ledger
    }

    /// Lets go of every attempt made before `today`, unknown ones too:
    /// an order good for the day has ended with it, and what it did is in the
    /// broker's positions. Answers their ids. One whose order may outlast its
    /// day (`lasts`) stays.
    pub fn end_past_days(
        &mut self,
        today: Date,
        lasts: impl Fn(&DispatchAttempt) -> bool,
    ) -> Vec<String> {
        let past: Vec<String> = self
            .attempts
            .values()
            .filter(|attempt| attempt.business_date < today && !lasts(attempt))
            .map(|attempt| attempt.attempt_id.clone())
            .collect();
        for id in &past {
            self.attempts.remove(id);
            if let Some(resolution) = self.by_attempt.remove(id) {
                self.resolutions.remove(&resolution);
            }
        }
        past
    }

    /// The attempt with this id.
    #[must_use]
    pub fn attempt(&self, attempt_id: &str) -> Option<&DispatchAttempt> {
        self.attempts.get(attempt_id)
    }

    /// Every attempt, by id.
    pub fn attempts(&self) -> impl Iterator<Item = &DispatchAttempt> {
        self.attempts.values()
    }

    /// The attempts still unresolved: `OUTCOME_UNKNOWN`, or with a decision
    /// not yet committed.
    #[must_use]
    pub fn unresolved_outcomes(&self) -> Vec<&DispatchAttempt> {
        self.attempts
            .values()
            .filter(|attempt| {
                attempt.state == DispatchState::OutcomeUnknown
                    || self
                        .by_attempt
                        .get(&attempt.attempt_id)
                        .and_then(|id| self.resolutions.get(id))
                        .is_some_and(|r| r.status != ResolutionStatus::Committed)
            })
            .collect()
    }

    /// Whether an ordinary write may start on `selector`: refused while any
    /// outcome there is unresolved or the ledger is marked critical.
    ///
    /// # Errors
    ///
    /// [`LifecycleError::OutcomeUnresolved`] or
    /// [`LifecycleError::HealthCritical`].
    pub fn assert_write_ready(&self, selector: &str) -> Result<(), LifecycleError> {
        let unresolved = self.unresolved_outcomes();
        if unresolved
            .iter()
            .any(|attempt| attempt.selector() == selector)
        {
            return Err(LifecycleError::OutcomeUnresolved);
        }
        if let Some(reason) = &self.critical {
            return Err(LifecycleError::HealthCritical(reason.clone()));
        }
        Ok(())
    }

    /// Marks the ledger critical: no ordinary write until the caller clears
    /// it after reconciliation.
    pub fn mark_health_critical(&mut self, reason: &str) {
        self.critical = Some(reason.to_owned());
    }

    /// Clears a critical mark (an operator step after reconciliation).
    pub fn clear_health_critical(&mut self) {
        self.critical = None;
    }

    /// Records a write's intent before its adapter is called; answers the
    /// attempt id.
    ///
    /// # Errors
    ///
    /// [`LifecycleError::IntentIncomplete`] for an intent with no adapter,
    /// account or operation.
    pub fn prepare_dispatch(
        &mut self,
        intent: DispatchIntent,
        emergency: bool,
        now: IstDateTime,
    ) -> Result<String, LifecycleError> {
        if intent.adapter_id.trim().is_empty()
            || intent.account_id.trim().is_empty()
            || intent.operation.trim().is_empty()
        {
            return Err(LifecycleError::IntentIncomplete);
        }
        self.attempt_sequence += 1;
        let attempt_id = format!("{ATTEMPT_ID}{:012}", self.attempt_sequence);
        self.attempts.insert(
            attempt_id.clone(),
            DispatchAttempt {
                attempt_id: attempt_id.clone(),
                intent,
                business_date: now.date(),
                emergency,
                state: DispatchState::Prepared,
                prepared_at: now,
                invoked_at: None,
                completed_at: None,
                error_kind: String::new(),
                broker_order_ids: Vec::new(),
                history_complete: true,
            },
        );
        Ok(attempt_id)
    }

    fn transition(
        &mut self,
        attempt_id: &str,
        expected: &[DispatchState],
        to: DispatchState,
        now: IstDateTime,
        error_kind: &str,
    ) -> Result<&mut DispatchAttempt, LifecycleError> {
        let attempt = self
            .attempts
            .get_mut(attempt_id)
            .ok_or_else(|| LifecycleError::UnknownAttempt(attempt_id.to_owned()))?;
        if !expected.contains(&attempt.state) {
            return Err(LifecycleError::BadTransition {
                from: attempt.state,
                to,
            });
        }
        attempt.state = to;
        if to == DispatchState::Invoked {
            attempt.invoked_at = Some(now);
        } else {
            attempt.completed_at = Some(now);
        }
        attempt.error_kind = error_kind.to_owned();
        Ok(attempt)
    }

    /// The adapter is being called.
    ///
    /// # Errors
    ///
    /// [`LifecycleError`] unless the attempt is prepared.
    pub fn mark_invoked(
        &mut self,
        attempt_id: &str,
        now: IstDateTime,
    ) -> Result<(), LifecycleError> {
        self.transition(
            attempt_id,
            &[DispatchState::Prepared],
            DispatchState::Invoked,
            now,
            "",
        )
        .map(|_| ())
    }

    /// Nothing reached the broker.
    ///
    /// # Errors
    ///
    /// [`LifecycleError`] unless the attempt is prepared.
    pub fn mark_failed_before_invoke(
        &mut self,
        attempt_id: &str,
        error_kind: &str,
        now: IstDateTime,
    ) -> Result<(), LifecycleError> {
        self.transition(
            attempt_id,
            &[DispatchState::Prepared],
            DispatchState::FailedBeforeInvoke,
            now,
            error_kind,
        )
        .map(|_| ())
    }

    /// The adapter was called and its outcome is not known.
    ///
    /// # Errors
    ///
    /// [`LifecycleError`] unless the attempt is invoked.
    pub fn mark_outcome_unknown(
        &mut self,
        attempt_id: &str,
        error_kind: &str,
        now: IstDateTime,
    ) -> Result<(), LifecycleError> {
        self.transition(
            attempt_id,
            &[DispatchState::Invoked],
            DispatchState::OutcomeUnknown,
            now,
            error_kind,
        )
        .map(|_| ())
    }

    /// The broker acknowledged the write with these ids.
    ///
    /// # Errors
    ///
    /// [`LifecycleError`] unless the attempt is invoked.
    pub fn acknowledge(
        &mut self,
        attempt_id: &str,
        broker_order_ids: &[String],
        now: IstDateTime,
    ) -> Result<(), LifecycleError> {
        let attempt = self.transition(
            attempt_id,
            &[DispatchState::Invoked],
            DispatchState::Acknowledged,
            now,
            "",
        )?;
        attempt.broker_order_ids = broker_order_ids.to_vec();
        Ok(())
    }

    /// The adapter was entered but returned an error that proves nothing
    /// was sent (it refused the write while building it). Only for such an
    /// error: any other is [`Self::mark_outcome_unknown`].
    ///
    /// # Errors
    ///
    /// [`LifecycleError`] unless the attempt is invoked.
    pub fn mark_not_sent(
        &mut self,
        attempt_id: &str,
        error_kind: &str,
        now: IstDateTime,
    ) -> Result<(), LifecycleError> {
        self.transition(
            attempt_id,
            &[DispatchState::Invoked],
            DispatchState::FailedBeforeInvoke,
            now,
            error_kind,
        )
        .map(|_| ())
    }

    /// After a restart: an attempt left prepared failed before invoke, one
    /// left invoked is `OUTCOME_UNKNOWN`. Answers the attempts now unknown.
    pub fn recover_after_restart(&mut self, now: IstDateTime) -> Vec<String> {
        let mut unknown = Vec::new();
        for attempt in self.attempts.values_mut() {
            match attempt.state {
                DispatchState::Prepared => {
                    attempt.state = DispatchState::FailedBeforeInvoke;
                    attempt.completed_at = Some(now);
                    "process_restart_before_invoke".clone_into(&mut attempt.error_kind);
                }
                DispatchState::Invoked => {
                    attempt.state = DispatchState::OutcomeUnknown;
                    attempt.completed_at = Some(now);
                    "process_restart_after_invoke".clone_into(&mut attempt.error_kind);
                    unknown.push(attempt.attempt_id.clone());
                }
                _ => {}
            }
        }
        unknown
    }

    // ------------------------------------------------------------------
    // A person's own word
    // ------------------------------------------------------------------

    /// The orders of `book`, an account's whole order book, that may be what
    /// `attempt` did, by id: for a change or cancel the order it was for, for
    /// a placement those like it. Orders this process knows the write of are
    /// left out; where the write names no order, every other one may be its.
    #[must_use]
    pub fn may_be<'b>(
        &self,
        attempt: &DispatchAttempt,
        book: &'b [ObservedOrder],
    ) -> Vec<&'b ObservedOrder> {
        let selector = attempt.selector();
        let known: BTreeSet<&str> = self
            .attempts
            .values()
            .filter(|other| other.selector() == selector)
            .flat_map(|other| other.broker_order_ids.iter().map(String::as_str))
            .collect();
        let intent = &attempt.intent;
        let mut found: Vec<&ObservedOrder> = book
            .iter()
            .filter(|order| match &intent.target_order_id {
                Some(target) => order.broker_order_id == *target,
                None => {
                    !known.contains(order.broker_order_id.as_str())
                        && (intent.items.is_empty()
                            || intent.items.iter().any(|item| may_be(order, item)))
                }
            })
            .collect();
        found.sort_by(|left, right| left.broker_order_id.cmp(&right.broker_order_id));
        found
    }

    /// Ends an attempt of `selector` whose outcome is unknown on a person's
    /// word, and answers it. They saw the orders `seen`; it was `found`, one of
    /// them, or none. `book` was read at `read_at`, and those of it that may
    /// be the attempt must still be exactly the ones they saw.
    ///
    /// # Errors
    ///
    /// [`LifecycleError`]; the attempt then stays as it was.
    pub fn settle(
        &mut self,
        attempt_id: &str,
        selector: &str,
        (seen, found): (&[String], Option<&str>),
        (book, read_at): (&[ObservedOrder], IstDateTime),
    ) -> Result<DispatchAttempt, LifecycleError> {
        let attempt = self
            .attempts
            .get(attempt_id)
            .ok_or_else(|| LifecycleError::UnknownAttempt(attempt_id.to_owned()))?;
        if attempt.selector() != selector {
            return Err(LifecycleError::SelectorMismatch);
        }
        if attempt.state != DispatchState::OutcomeUnknown {
            return Err(LifecycleError::NotAwaitingDecision);
        }
        let sent = attempt.invoked_at.unwrap_or(attempt.prepared_at);
        if read_at.as_offset() - sent.as_offset() < SETTLE_AFTER {
            return Err(LifecycleError::TooSoon);
        }
        let there: BTreeSet<&str> = self
            .may_be(attempt, book)
            .into_iter()
            .map(|order| order.broker_order_id.as_str())
            .collect();
        if there != seen.iter().map(String::as_str).collect() {
            return Err(LifecycleError::OrdersChanged);
        }
        if found.is_some_and(|found| !there.contains(found)) {
            return Err(LifecycleError::DecisionInvalid(
                "the order is not one of those shown",
            ));
        }
        if let Some(resolution) = self.by_attempt.remove(attempt_id) {
            self.resolutions.remove(&resolution);
        }
        self.attempts
            .remove(attempt_id)
            .ok_or_else(|| LifecycleError::UnknownAttempt(attempt_id.to_owned()))
    }

    // ------------------------------------------------------------------
    // Snapshots
    // ------------------------------------------------------------------

    /// Records one broker snapshot of an account's orders; answers its
    /// generation. A snapshot at the same time and with the same content as
    /// the last is that generation again.
    ///
    /// # Errors
    ///
    /// [`LifecycleError::SnapshotStale`], [`LifecycleError::SnapshotConflict`]
    /// or [`LifecycleError::SnapshotInvalid`]; nothing is recorded.
    pub fn record_snapshot(
        &mut self,
        adapter_id: &str,
        account_id: &str,
        orders: &[ObservedOrder],
        observed_at: IstDateTime,
    ) -> Result<u64, LifecycleError> {
        let selector = format!("{adapter_id}:{account_id}");
        let mut seen = BTreeSet::new();
        for order in orders {
            if !canonical_id(&order.broker_order_id) || !seen.insert(&order.broker_order_id) {
                return Err(LifecycleError::SnapshotInvalid);
            }
        }
        let mut lines: Vec<String> = orders.iter().map(ObservedOrder::digest_line).collect();
        lines.sort();
        let digest = sha256_hex(&lines.join("\n"));
        let history = self.snapshots.entry(selector.clone()).or_default();
        if let Some(last) = history.last() {
            if observed_at < last.observed_at {
                return Err(LifecycleError::SnapshotStale);
            }
            if observed_at == last.observed_at {
                return if last.digest == digest {
                    Ok(last.generation)
                } else {
                    Err(LifecycleError::SnapshotConflict)
                };
            }
        }
        let generation = history.last().map_or(1, |last| last.generation + 1);
        history.push(Snapshot {
            generation,
            observed_at,
            digest,
        });
        let rows = self.observations.entry(selector.clone()).or_default();
        for order in orders {
            let first_seen_at = *self
                .first_seen
                .entry((selector.clone(), order.broker_order_id.clone()))
                .or_insert(observed_at);
            rows.push(Observation {
                generation,
                first_seen_at,
                order: order.clone(),
            });
        }
        Ok(generation)
    }

    /// The latest snapshot generation for an account.
    #[must_use]
    pub fn latest_generation(&self, adapter_id: &str, account_id: &str) -> Option<u64> {
        self.snapshots
            .get(&format!("{adapter_id}:{account_id}"))
            .and_then(|history| history.last())
            .map(|snapshot| snapshot.generation)
    }

    fn fresh_snapshot(
        &self,
        attempt: &DispatchAttempt,
        required: Option<u64>,
    ) -> Result<Snapshot, LifecycleError> {
        let history = self
            .snapshots
            .get(&attempt.selector())
            .ok_or(LifecycleError::SnapshotNotFresh)?;
        let snapshot = match required {
            None => history.last(),
            Some(generation) => history.iter().find(|s| s.generation == generation),
        }
        .ok_or(LifecycleError::SnapshotNotFresh)?;
        let unknown_at = attempt
            .completed_at
            .or(attempt.invoked_at)
            .ok_or(LifecycleError::SnapshotNotFresh)?;
        if snapshot.observed_at <= unknown_at {
            return Err(LifecycleError::SnapshotNotFresh);
        }
        Ok(snapshot.clone())
    }

    fn validate_evidence(
        &self,
        attempt: &DispatchAttempt,
        decision: &Decision,
        generation: u64,
    ) -> Result<(), LifecycleError> {
        let outcome = decision.outcome;
        if !attempt.history_complete
            && (outcome != ResolutionOutcome::Applied
                || !decision.not_applied_item_indexes.is_empty())
        {
            return Err(LifecycleError::Evidence(
                "broker identity history is incomplete; negative evidence is unavailable",
            ));
        }
        let selector = attempt.selector();
        let rows: &[Observation] = self.observations.get(&selector).map_or(&[], Vec::as_slice);
        let present: BTreeMap<&str, &Observation> = rows
            .iter()
            .filter(|row| row.generation == generation)
            .map(|row| (row.order.broker_order_id.as_str(), row))
            .collect();
        let operation = attempt.intent.operation.as_str();
        let invoked_at = attempt.invoked_at.ok_or(LifecycleError::Evidence(
            "the attempt has no invocation time",
        ))?;

        if PLACEMENT_OPERATIONS.contains(&operation) {
            let intents = &attempt.intent.items;
            let multi = operation == "place_multi_order";
            let applied: Vec<(usize, &str)> = if multi {
                decision
                    .broker_order_item_indexes
                    .iter()
                    .copied()
                    .zip(decision.broker_order_ids.iter().map(String::as_str))
                    .collect()
            } else {
                decision
                    .broker_order_ids
                    .first()
                    .map(|id| vec![(0, id.as_str())])
                    .unwrap_or_default()
            };
            for (index, order_id) in &applied {
                let intent = intents.get(*index).ok_or(LifecycleError::Evidence(
                    "the attempt has no intent for this child",
                ))?;
                let row = present.get(order_id).ok_or(LifecycleError::Evidence(
                    "a broker id is not in the fresh snapshot",
                ))?;
                if !matches_material(&row.order, intent) {
                    return Err(LifecycleError::Evidence(
                        "a broker order does not match the recorded intent",
                    ));
                }
                if row.first_seen_at <= invoked_at {
                    return Err(LifecycleError::Evidence(
                        "a broker order was seen before the write was invoked",
                    ));
                }
            }
            let applied_ids: BTreeSet<&str> = applied.iter().map(|(_, id)| *id).collect();
            let absent: Vec<usize> = if multi {
                decision.not_applied_item_indexes.clone()
            } else if outcome == ResolutionOutcome::NotApplied {
                vec![0]
            } else {
                Vec::new()
            };
            for index in absent {
                let intent = intents.get(index).ok_or(LifecycleError::Evidence(
                    "the attempt has no intent for this child",
                ))?;
                let conflicting = rows.iter().any(|row| {
                    row.generation <= generation
                        && row.first_seen_at > invoked_at
                        && !applied_ids.contains(row.order.broker_order_id.as_str())
                        && matches_core(&row.order, intent)
                });
                if conflicting {
                    return Err(LifecycleError::Evidence(
                        "not-applied evidence conflicts with a matching broker order",
                    ));
                }
            }
            return Ok(());
        }

        let target = || -> Result<&ObservedOrder, LifecycleError> {
            let id = attempt
                .intent
                .target_order_id
                .as_deref()
                .filter(|id| canonical_id(id))
                .ok_or(LifecycleError::Evidence("the target order id is missing"))?;
            present
                .get(id)
                .map(|row| &row.order)
                .ok_or(LifecycleError::Evidence(
                    "the target order is not in the fresh snapshot",
                ))
        };
        match operation {
            "modify_order" => {
                let state = change_state(target()?, &attempt.intent);
                match (outcome, state) {
                    (ResolutionOutcome::Applied, ChangeState::Applied)
                    | (ResolutionOutcome::NotApplied, ChangeState::NotApplied) => Ok(()),
                    _ => Err(LifecycleError::Evidence(
                        "the fresh order does not prove the decision on the modification",
                    )),
                }
            }
            "cancel_order" | "cancel_smart_order" => {
                let status = target()?.status.trim().to_uppercase();
                match outcome {
                    ResolutionOutcome::Applied if status == "CANCELLED" => Ok(()),
                    ResolutionOutcome::NotApplied
                        if matches!(
                            status.as_str(),
                            "OPEN" | "PENDING" | "SUBMITTED" | "PARTIALLY_FILLED"
                        ) =>
                    {
                        Ok(())
                    }
                    _ => Err(LifecycleError::Evidence(
                        "the fresh order does not prove the decision on the cancellation",
                    )),
                }
            }
            _ => Err(LifecycleError::Evidence(
                "this operation has no recovery evidence; it stays blocked",
            )),
        }
    }

    fn canonical_decision(
        attempt: &DispatchAttempt,
        decision: &Decision,
    ) -> Result<Decision, LifecycleError> {
        let mut decision = decision.clone();
        if decision.actor_type.trim().is_empty() || decision.actor_id.trim().is_empty() {
            return Err(LifecycleError::DecisionInvalid(
                "actor_type and actor_id are required",
            ));
        }
        if decision.note.chars().count() > MAX_NOTE_CHARS {
            return Err(LifecycleError::DecisionInvalid("the note is too long"));
        }
        if decision.outcome != ResolutionOutcome::Applied && decision.note.trim().is_empty() {
            return Err(LifecycleError::DecisionInvalid(
                "not applied and partial need an operator note",
            ));
        }
        let mut seen = BTreeSet::new();
        for id in &decision.broker_order_ids {
            if !canonical_id(id) || !seen.insert(id) {
                return Err(LifecycleError::DecisionInvalid(
                    "broker ids must be canonical and not repeated",
                ));
            }
        }
        let operation = attempt.intent.operation.as_str();
        let placement = PLACEMENT_OPERATIONS.contains(&operation);
        if !placement
            && (!decision.broker_order_ids.is_empty()
                || !decision.broker_order_item_indexes.is_empty()
                || !decision.not_applied_item_indexes.is_empty())
        {
            return Err(LifecycleError::DecisionInvalid(
                "a modify or cancel takes no broker ids or child indexes",
            ));
        }
        if decision.outcome == ResolutionOutcome::Partial && operation != "place_multi_order" {
            return Err(LifecycleError::DecisionInvalid(
                "partial is only for a basket",
            ));
        }
        if operation == "place_multi_order" {
            let count = attempt.intent.items.len();
            if count == 0 {
                return Err(LifecycleError::DecisionInvalid(
                    "the basket has no recorded children",
                ));
            }
            if decision.broker_order_ids.len() != decision.broker_order_item_indexes.len() {
                return Err(LifecycleError::DecisionInvalid(
                    "each applied broker id needs one child index",
                ));
            }
            let applied: BTreeSet<usize> =
                decision.broker_order_item_indexes.iter().copied().collect();
            let absent: BTreeSet<usize> =
                decision.not_applied_item_indexes.iter().copied().collect();
            let all: BTreeSet<usize> = (0..count).collect();
            if applied.len() != decision.broker_order_item_indexes.len()
                || absent.len() != decision.not_applied_item_indexes.len()
                || !applied.is_disjoint(&absent)
                || applied.union(&absent).copied().collect::<BTreeSet<_>>() != all
            {
                return Err(LifecycleError::DecisionInvalid(
                    "applied and not-applied children must partition every child",
                ));
            }
            let fits = match decision.outcome {
                ResolutionOutcome::Applied => absent.is_empty(),
                ResolutionOutcome::NotApplied => applied.is_empty(),
                ResolutionOutcome::Partial => !applied.is_empty() && !absent.is_empty(),
            };
            if !fits {
                return Err(LifecycleError::DecisionInvalid(
                    "the children do not fit the decision",
                ));
            }
            let mut pairs: Vec<(usize, String)> = decision
                .broker_order_item_indexes
                .iter()
                .copied()
                .zip(decision.broker_order_ids.iter().cloned())
                .collect();
            pairs.sort();
            decision.broker_order_item_indexes = pairs.iter().map(|(index, _)| *index).collect();
            decision.broker_order_ids = pairs.into_iter().map(|(_, id)| id).collect();
            decision.not_applied_item_indexes.sort_unstable();
        } else if placement {
            if !decision.broker_order_item_indexes.is_empty()
                || !decision.not_applied_item_indexes.is_empty()
            {
                return Err(LifecycleError::DecisionInvalid(
                    "child indexes are only for a basket",
                ));
            }
            let expected = usize::from(decision.outcome == ResolutionOutcome::Applied);
            if decision.broker_order_ids.len() != expected {
                return Err(LifecycleError::DecisionInvalid(
                    "an applied placement needs exactly one broker id, a not-applied one none",
                ));
            }
        }
        Ok(decision)
    }

    fn evidence_digest(
        attempt: &DispatchAttempt,
        decision: &Decision,
        snapshot: &Snapshot,
    ) -> String {
        let indexes = |values: &[usize]| {
            values
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(",")
        };
        sha256_hex(
            &[
                attempt.attempt_id.clone(),
                attempt.intent.adapter_id.clone(),
                attempt.intent.account_id.clone(),
                attempt.business_date.to_string(),
                attempt.intent.operation.clone(),
                decision.outcome.code().to_owned(),
                decision.broker_order_ids.join(","),
                indexes(&decision.broker_order_item_indexes),
                indexes(&decision.not_applied_item_indexes),
                snapshot.generation.to_string(),
                snapshot
                    .observed_at
                    .as_offset()
                    .unix_timestamp_nanos()
                    .to_string(),
                snapshot.digest.clone(),
                decision.actor_type.clone(),
                decision.actor_id.clone(),
                decision.note.clone(),
            ]
            .join("\u{1}"),
        )
    }

    /// Keeps the operator's decision as `PENDING_AUDIT`, against the
    /// account's latest snapshot (or the forced reconciliation's
    /// generation) taken after the outcome became unknown. Nothing is
    /// unblocked. The same decision on an attempt already past audit answers
    /// that decision; a pending one may be retried only against a newer
    /// generation, and the earlier one is archived.
    ///
    /// # Errors
    ///
    /// [`LifecycleError`]: a malformed decision, a selector that does not
    /// match, an attempt not waiting, a stale snapshot or evidence that does
    /// not hold.
    pub fn prepare_resolution(
        &mut self,
        decision: &Decision,
    ) -> Result<Resolution, LifecycleError> {
        let attempt = self
            .attempts
            .get(&decision.attempt_id)
            .ok_or_else(|| LifecycleError::UnknownAttempt(decision.attempt_id.clone()))?;
        if (
            attempt.intent.adapter_id.as_str(),
            attempt.intent.account_id.as_str(),
            attempt.business_date,
        ) != (
            decision.adapter_id.as_str(),
            decision.account_id.as_str(),
            decision.business_date,
        ) {
            return Err(LifecycleError::SelectorMismatch);
        }
        if !matches!(
            attempt.state,
            DispatchState::OutcomeUnknown
                | DispatchState::ConfirmedApplied
                | DispatchState::ConfirmedNotApplied
                | DispatchState::ConfirmedPartial
        ) {
            return Err(LifecycleError::NotAwaitingDecision);
        }
        let decision = Self::canonical_decision(attempt, decision)?;
        let existing = self
            .by_attempt
            .get(&decision.attempt_id)
            .and_then(|id| self.resolutions.get(id))
            .cloned();
        if let Some(existing) = &existing {
            let same = Decision {
                required_generation: None,
                ..existing.decision.clone()
            } == Decision {
                required_generation: None,
                ..decision.clone()
            };
            match existing.status {
                ResolutionStatus::PendingRouterClear | ResolutionStatus::Committed => {
                    return if same {
                        Ok(existing.clone())
                    } else {
                        Err(LifecycleError::DecisionConflict)
                    };
                }
                ResolutionStatus::PendingAudit => {
                    if decision
                        .required_generation
                        .is_none_or(|g| g <= existing.snapshot_generation)
                    {
                        return Err(LifecycleError::NeedsNewerGeneration);
                    }
                }
            }
        }
        let snapshot = self.fresh_snapshot(attempt, decision.required_generation)?;
        self.validate_evidence(attempt, &decision, snapshot.generation)?;
        let evidence_digest = Self::evidence_digest(attempt, &decision, &snapshot);
        if let Some(existing) = existing {
            self.resolutions.remove(&existing.resolution_id);
            self.archived.push(existing);
        }
        self.resolution_sequence += 1;
        let resolution = Resolution {
            resolution_id: format!("resolution-{:012}", self.resolution_sequence),
            decision,
            snapshot_generation: snapshot.generation,
            snapshot_observed_at: snapshot.observed_at,
            snapshot_digest: snapshot.digest,
            evidence_digest,
            status: ResolutionStatus::PendingAudit,
            audit_reference: None,
            router_generation: None,
        };
        self.by_attempt.insert(
            resolution.decision.attempt_id.clone(),
            resolution.resolution_id.clone(),
        );
        self.resolutions
            .insert(resolution.resolution_id.clone(), resolution.clone());
        Ok(resolution)
    }

    /// The decisions archived when a pending one was retried.
    #[must_use]
    pub fn archived_resolutions(&self) -> &[Resolution] {
        &self.archived
    }

    /// The decision with this id.
    #[must_use]
    pub fn resolution(&self, resolution_id: &str) -> Option<&Resolution> {
        self.resolutions.get(resolution_id)
    }

    fn verify_binding(
        &self,
        resolution: &Resolution,
        audit_reference: &str,
        verify_audit: &dyn Fn(&str, &str, &str) -> bool,
    ) -> Result<(), LifecycleError> {
        let attempt = self
            .attempts
            .get(&resolution.decision.attempt_id)
            .ok_or_else(|| {
                LifecycleError::UnknownAttempt(resolution.decision.attempt_id.clone())
            })?;
        let snapshot = self.fresh_snapshot(attempt, Some(resolution.snapshot_generation))?;
        if snapshot.observed_at != resolution.snapshot_observed_at
            || snapshot.digest != resolution.snapshot_digest
            || Self::evidence_digest(attempt, &resolution.decision, &snapshot)
                != resolution.evidence_digest
        {
            return Err(LifecycleError::Evidence(
                "the decision is not bound to its snapshot",
            ));
        }
        self.validate_evidence(attempt, &resolution.decision, snapshot.generation)?;
        if resolution
            .audit_reference
            .as_deref()
            .is_some_and(|stored| stored != audit_reference)
        {
            return Err(LifecycleError::AuditReceiptInvalid);
        }
        if audit_reference.trim().is_empty()
            || !verify_audit(
                audit_reference,
                &resolution.resolution_id,
                &resolution.evidence_digest,
            )
        {
            return Err(LifecycleError::AuditReceiptInvalid);
        }
        Ok(())
    }

    /// Finalises an audited decision: the evidence is checked again, the
    /// audit receipt must verify (`verify_audit(reference, resolution id,
    /// evidence digest)`), the attempt takes its confirmed state and the
    /// decision becomes `PENDING_ROUTER_CLEAR`. Writes stay blocked.
    ///
    /// # Errors
    ///
    /// [`LifecycleError`] when the decision, its evidence or its receipt
    /// does not hold.
    pub fn finalize_resolution(
        &mut self,
        resolution_id: &str,
        audit_reference: &str,
        verify_audit: &dyn Fn(&str, &str, &str) -> bool,
    ) -> Result<Resolution, LifecycleError> {
        let resolution = self
            .resolutions
            .get(resolution_id)
            .cloned()
            .ok_or_else(|| LifecycleError::UnknownResolution(resolution_id.to_owned()))?;
        if resolution.status == ResolutionStatus::Committed {
            return Ok(resolution);
        }
        self.verify_binding(&resolution, audit_reference, verify_audit)?;
        if resolution.status == ResolutionStatus::PendingRouterClear {
            return Ok(resolution);
        }
        let attempt = self
            .attempts
            .get_mut(&resolution.decision.attempt_id)
            .ok_or_else(|| {
                LifecycleError::UnknownAttempt(resolution.decision.attempt_id.clone())
            })?;
        let target = match resolution.decision.outcome {
            ResolutionOutcome::Applied => DispatchState::ConfirmedApplied,
            ResolutionOutcome::NotApplied => DispatchState::ConfirmedNotApplied,
            ResolutionOutcome::Partial => DispatchState::ConfirmedPartial,
        };
        if attempt.state == DispatchState::OutcomeUnknown {
            // The time the outcome became unknown is kept: the decision's
            // snapshot is checked against it again at commit.
            attempt.state = target;
            attempt
                .broker_order_ids
                .clone_from(&resolution.decision.broker_order_ids);
        } else if attempt.state != target {
            return Err(LifecycleError::BadTransition {
                from: attempt.state,
                to: target,
            });
        }
        let stored = self
            .resolutions
            .get_mut(resolution_id)
            .ok_or_else(|| LifecycleError::UnknownResolution(resolution_id.to_owned()))?;
        stored.status = ResolutionStatus::PendingRouterClear;
        stored.audit_reference = Some(audit_reference.to_owned());
        Ok(stored.clone())
    }

    /// The decision waiting for this attempt's router clear:
    /// `(resolution id, selector)` while it is `PENDING_ROUTER_CLEAR`.
    #[must_use]
    pub fn pending_router_clear(&self, attempt_id: &str) -> Option<(String, String)> {
        let resolution = self
            .by_attempt
            .get(attempt_id)
            .and_then(|id| self.resolutions.get(id))?;
        let attempt = self.attempts.get(attempt_id)?;
        (resolution.status == ResolutionStatus::PendingRouterClear)
            .then(|| (resolution.resolution_id.clone(), attempt.selector()))
    }

    /// Commits a decision once the current router has cleared its attempt's
    /// fault: the receipt must name this decision, attempt and selector, and
    /// `verify_clear` (the current router's check) must accept it.
    ///
    /// # Errors
    ///
    /// [`LifecycleError`] before audit, or when the receipt does not hold.
    pub fn complete_resolution(
        &mut self,
        resolution_id: &str,
        receipt: &RouterClearReceipt,
        verify_audit: &dyn Fn(&str, &str, &str) -> bool,
        verify_clear: &dyn Fn(&RouterClearReceipt) -> bool,
    ) -> Result<Resolution, LifecycleError> {
        let resolution = self
            .resolutions
            .get(resolution_id)
            .cloned()
            .ok_or_else(|| LifecycleError::UnknownResolution(resolution_id.to_owned()))?;
        if resolution.status == ResolutionStatus::Committed {
            return Ok(resolution);
        }
        if resolution.status != ResolutionStatus::PendingRouterClear {
            return Err(LifecycleError::ResolutionState);
        }
        let audit = resolution.audit_reference.clone().unwrap_or_default();
        self.verify_binding(&resolution, &audit, verify_audit)?;
        let attempt = self
            .attempts
            .get(&resolution.decision.attempt_id)
            .ok_or_else(|| {
                LifecycleError::UnknownAttempt(resolution.decision.attempt_id.clone())
            })?;
        if receipt.resolution_id != resolution_id
            || receipt.attempt_id != attempt.attempt_id
            || receipt.selector != attempt.selector()
            || receipt.receipt_id.trim().is_empty()
            || receipt.router_generation.trim().is_empty()
            || !verify_clear(receipt)
        {
            return Err(LifecycleError::RouterClearInvalid);
        }
        let stored = self
            .resolutions
            .get_mut(resolution_id)
            .ok_or_else(|| LifecycleError::UnknownResolution(resolution_id.to_owned()))?;
        stored.status = ResolutionStatus::Committed;
        stored.router_generation = Some(receipt.router_generation.clone());
        Ok(stored.clone())
    }
}
