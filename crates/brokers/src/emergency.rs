//! The emergency path: the kill switch's cancel and flatten (Layer 5) and
//! the MTM circuit breaker's flatten of one account, dispatched as gated
//! reducing writes through the broker router.
//!
//! The rules of the engine's `GatedEmergencyBrokerDispatcher`,
//! `KillSwitch.activate` and `MTMCircuitBreaker.check_and_act`:
//!
//! - An emergency changes *when* a write may run, never how it reaches a
//!   broker. Each write is minted by the gate with the intent source
//!   `emergency_reduction` and dispatched by [`WriteRouter`]
//!   ([`WriteRouter::execute_gated`], or [`WriteRouter::emergency_cancel`]
//!   for one order), which admits it past the latches only as a reducing
//!   verb. The account ACL, the lock, the read-only check and the gate
//!   still hold. There is no raw-client path.
//! - For each account the broker plans the writes from one read
//!   ([`Broker::plan_emergency_reduction`]); the dispatcher sends them, then
//!   reads again, until the account reads quiet a number of times in a row.
//!   A broker with no authoritative read-back fails closed
//!   (`authoritative_readback_unavailable`).
//! - Every write is reserved in the intent journal under the resource it
//!   protects (one order, all orders, all positions, one position) before it
//!   is sent. A reservation left unresolved blocks the same write in a later
//!   read (`dispatch_uncertain`), so a lost answer is never replayed.
//! - The kill switch latches first, then runs its policy (cancel every
//!   resting order, then flatten every position) on every account. The MTM
//!   breaker latches the breached account and runs the same policy on that
//!   account alone. If the journal could not record the episode, the
//!   admitted ordinary writes did not drain, or no dispatcher is bound, the
//!   switch stays latched and nothing is sent.
//!
//! Every failure is a bounded code; the latch is never released here.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::safety::emergency::{
    DispatchResult, EMERGENCY_INTENT_SOURCE, EmergencyPlan, EmergencyPolicy, EmergencyWrite,
    L5_EMERGENCY_POLICY, MTM_EMERGENCY_POLICY, VerbOutcome,
};
use flinttrade_core::safety::gate::{
    Boundary, GATE_ID_BYTES, GateOptions, GateSecret, Minting, Mode, Payload, RequestIdentity,
    SafetyContext, Value, gate_broker_write, gate_order,
};
use flinttrade_core::safety::kill::{KillSwitch, activation_failure};
use flinttrade_core::safety::mtm::{MtmLatches, breached, canonical_selector};
use rust_decimal::Decimal;
use time::Date;

use crate::broker::{Broker, WriteSummary};
use crate::error::WriteError;
use crate::router::{AccountAcls, RouterRefusal, WriteCall, WriteLatches, WriteRouter};

/// How long a dispatch waits between two reads of an account.
const READ_WAIT: Duration = Duration::from_millis(250);
/// How long a write waits when its second is full, and how often.
const RATE_WAIT: Duration = Duration::from_secs(1);
const MAX_RATE_WAITS: u32 = 5;
/// Reads of an account that may fail one after another.
const MAX_FAILED_READS: u32 = 20;
/// Times one cancel may be refused before it is left.
const MAX_REFUSALS: u32 = 3;

/// What the planner must leave alone: orders and exits already asked for
/// by an unresolved emergency write.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Protections {
    /// Orders a cancellation already targets or a write already placed.
    pub order_ids: BTreeSet<String>,
    /// Exit orders an earlier flatten placed.
    pub exit_order_ids: BTreeSet<String>,
    /// Exits already asked for, by tag.
    pub exits: BTreeMap<String, ExitAsked>,
    /// A flatten whose exits carry no tag or id is in flight.
    pub unidentified_exit_inflight: bool,
}

/// One tagged exit already asked for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExitAsked {
    /// The units asked for, when the exit named them.
    pub units: Option<i64>,
    /// The broker answered with the orders it made.
    pub acknowledged: bool,
    /// Those orders.
    pub order_ids: Vec<String>,
    /// The broker answered that it did not take the exit.
    pub refused: bool,
    /// It was asked for by the dispatch that is asking now, not by an earlier
    /// one or by the other of the kill switch and the daily loss limit.
    pub this_press: bool,
    /// Looks at the account since.
    pub looks: u32,
}

impl ExitAsked {
    /// Whether nobody knows what became of it.
    #[must_use]
    pub const fn unanswered(&self) -> bool {
        !self.acknowledged && !self.refused
    }
}

/// An account the emergency acts on, with the verified Live principal
/// that may write to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmergencyTarget {
    /// The principal; its mode must be Live and its jti and actor set.
    pub request: RequestIdentity,
    /// The adapter.
    pub adapter_id: String,
    /// The account.
    pub account_id: String,
}

impl EmergencyTarget {
    /// `adapter:account`.
    #[must_use]
    pub fn selector(&self) -> String {
        format!("{}:{}", self.adapter_id, self.account_id)
    }

    fn valid(&self) -> bool {
        canonical_selector(&self.selector()).is_ok()
            && self.request.mode == Mode::Live
            && !self.request.jti.is_empty()
            && !self.request.actor_id.is_empty()
    }

    fn emergency_request(&self) -> RequestIdentity {
        RequestIdentity {
            intent_source: Some(EMERGENCY_INTENT_SOURCE.to_owned()),
            ..self.request.clone()
        }
    }
}

/// What the dispatcher needs to mint and route: the gate secret, the
/// backend's proven incarnation, the clocks and the ACLs, and fresh random
/// bytes for each gate id.
pub struct EmergencyEnv<'a> {
    /// The gate secret.
    pub secret: &'a GateSecret,
    /// The backend's incarnation once its lease is proven.
    pub backend_incarnation: Option<&'a str>,
    /// The IST clock and monotonic seconds, for the router's rate cap. Read
    /// for each write: a dispatch lasts seconds.
    pub clock: &'a dyn Fn() -> (IstDateTime, Decimal),
    /// Waits, between two reads of an account and for the rate cap.
    pub pause: &'a dyn Fn(Duration) -> Pin<Box<dyn Future<Output = ()> + 'a>>,
    /// Which actors may write to which account.
    pub acls: &'a AccountAcls,
    /// Fresh random bytes for each gate id.
    pub gate_bytes: &'a mut dyn FnMut() -> [u8; GATE_ID_BYTES],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IntentState {
    Reserved,
    Acknowledged,
    /// The broker answered that it did not take it.
    Refused,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct IntentRecord {
    selector: String,
    source: &'static str,
    parent_verb: &'static str,
    scope: String,
    target_order_id: String,
    exit_tag: String,
    exit_units: Option<i64>,
    broker_order_ids: Vec<String>,
    state: IntentState,
    /// Times the broker refused it.
    refusals: u32,
    /// The dispatch that asked for it.
    run: u64,
    day: Date,
    /// Looks at the account since.
    looks: u32,
}

impl IntentRecord {
    fn exit(&self, this_press: bool) -> ExitAsked {
        ExitAsked {
            units: self.exit_units,
            acknowledged: self.state == IntentState::Acknowledged,
            order_ids: self.broker_order_ids.clone(),
            refused: self.state == IntentState::Refused,
            this_press,
            looks: self.looks,
        }
    }

    /// Whether the same write may be sent again: the broker refused it, and
    /// not too often.
    fn may_repeat(&self) -> bool {
        self.state == IntentState::Refused && self.refusals < MAX_REFUSALS
    }
}

/// The dispatcher: its intent journal and its read-back bounds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmergencyDispatcher {
    intents: Vec<IntentRecord>,
    readback_attempts: u32,
    quiet_reads: u32,
    runs: u64,
}

impl Default for EmergencyDispatcher {
    fn default() -> Self {
        Self::new(64, 3)
    }
}

fn text(fields: &BTreeMap<String, Value>, key: &str) -> Option<String> {
    match fields.get(key) {
        Some(Value::Text(text)) => Some(text.clone()),
        _ => None,
    }
}

fn canonical_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| !c.is_whitespace() && !c.is_control())
}

pub(crate) fn hash_of(fields: Vec<(&str, Value)>) -> String {
    Payload::new(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
    .order_hash()
}

/// The resource one write protects; a write with none is refused.
fn intent_scope(write: &EmergencyWrite) -> Option<String> {
    let fields = write.payload.fields();
    let verb = write.verb.as_str();
    if verb.starts_with("cancel_") && verb != "cancel_all_orders" {
        let id = text(fields, "order_id").or_else(|| text(fields, "alert_id"))?;
        return canonical_id(&id).then(|| format!("order:{id}"));
    }
    match verb {
        "cancel_all_orders" => match fields.get("_emergency_target_order_ids") {
            None => Some("orders:*".to_owned()),
            Some(Value::List(ids)) if !ids.is_empty() => {
                let ids: Option<Vec<String>> = ids
                    .iter()
                    .map(|id| match id {
                        Value::Text(id) if canonical_id(id) => Some(id.clone()),
                        _ => None,
                    })
                    .collect();
                let ids = ids?;
                let mut sorted = ids.clone();
                sorted.sort();
                sorted.dedup();
                (sorted == ids).then(|| {
                    format!(
                        "orders:{}",
                        hash_of(vec![(
                            "ids",
                            Value::List(ids.into_iter().map(Value::Text).collect())
                        )])
                    )
                })
            }
            Some(_) => None,
        },
        // A tagged exit-all is one of several; the planner says when the next
        // may go.
        "exit_all_positions" => Some(format!(
            "positions:{}",
            text(fields, "emergency_tag").unwrap_or_else(|| "*".to_owned())
        )),
        "place_reducing_order" => {
            let part = |key| text(fields, key).filter(|value| !value.trim().is_empty());
            let (symbol, exchange, product) =
                (part("symbol")?, part("exchange")?, part("product")?);
            // A tagged exit is one exit of the position; the planner says
            // when the next may go.
            let tag = part("emergency_tag").unwrap_or_default();
            Some(format!(
                "position:{}",
                hash_of(vec![
                    ("symbol", Value::Text(symbol)),
                    ("exchange", Value::Text(exchange)),
                    ("product", Value::Text(product)),
                    ("emergency_tag", Value::Text(tag)),
                ])
            ))
        }
        _ => Some(format!("payload:{}", write.payload.order_hash())),
    }
}

/// Why a write's answer does not count as done.
fn result_failure(write: &EmergencyWrite, summary: &WriteSummary) -> &'static str {
    match write.verb.as_str() {
        "cancel_all_orders" | "exit_all_positions"
            if !summary.errors.is_empty() || summary.success != summary.total =>
        {
            "partial_broker_result"
        }
        "place_reducing_order" if summary.order_ids.is_empty() => "invalid_broker_result",
        _ => "",
    }
}

fn refusal_code(refusal: &RouterRefusal) -> &'static str {
    match refusal {
        RouterRefusal::Broker(error) if error.code() == "unsupported_capability" => {
            "unsupported_capability"
        }
        RouterRefusal::Broker(_) => "broker_refused",
        _ => "safety_refused",
    }
}

/// Whether the write was refused only for coming too fast.
fn over_rate(refusal: &RouterRefusal) -> bool {
    match refusal {
        RouterRefusal::Rate(_) => true,
        RouterRefusal::Broker(error) => error.too_fast(),
        _ => false,
    }
}

/// Whether the planner can tell this write from the next one like it: a
/// cancel of one order, or an exit with a tag.
fn repeatable(intent: &IntentRecord) -> bool {
    !intent.target_order_id.is_empty() || !intent.exit_tag.is_empty()
}

fn source_of(policy: EmergencyPolicy) -> &'static str {
    if policy == L5_EMERGENCY_POLICY {
        "l5"
    } else {
        "mtm"
    }
}

impl EmergencyDispatcher {
    /// A dispatcher reading each account up to `readback_attempts` times,
    /// done after `quiet_reads` quiet reads in a row (at least one, and no
    /// more than the attempts).
    #[must_use]
    pub fn new(readback_attempts: u32, quiet_reads: u32) -> Self {
        let quiet_reads = quiet_reads.max(1);
        Self {
            intents: Vec::new(),
            readback_attempts: readback_attempts.max(quiet_reads),
            quiet_reads,
            runs: 0,
        }
    }

    /// The writes reserved for `selector` and not yet settled.
    #[must_use]
    pub fn unresolved(&self, selector: &str) -> usize {
        self.intents
            .iter()
            .filter(|intent| intent.selector == selector)
            .count()
    }

    /// Whether a write for `selector` was sent and nobody knows what became
    /// of it.
    #[must_use]
    pub fn unanswered(&self, selector: &str) -> bool {
        self.intents.iter().any(|intent| {
            intent.selector == selector
                && matches!(intent.state, IntentState::Reserved | IntentState::Unknown)
        })
    }

    fn protections(&self, selector: &str, source: &str) -> Protections {
        let mut protections = Protections::default();
        for intent in self.intents.iter().filter(|i| i.selector == selector) {
            // The kill switch and the daily loss limit close the same
            // positions, so each leaves the other's exits alone. A cancel
            // may be asked for twice.
            if intent.source != source {
                if intent.parent_verb == "exit_all_positions" {
                    protections
                        .exit_order_ids
                        .extend(intent.broker_order_ids.iter().cloned());
                    if !intent.exit_tag.is_empty() {
                        protections
                            .exits
                            .insert(intent.exit_tag.clone(), intent.exit(false));
                    }
                }
                continue;
            }
            if !intent.target_order_id.is_empty() && !intent.may_repeat() {
                protections.order_ids.insert(intent.target_order_id.clone());
            }
            if !intent.exit_tag.is_empty() {
                protections.exits.insert(
                    intent.exit_tag.clone(),
                    intent.exit(intent.run == self.runs),
                );
            }
            let ids = intent.broker_order_ids.iter().cloned();
            if intent.parent_verb == "exit_all_positions" {
                protections.exit_order_ids.extend(ids);
                if intent.exit_tag.is_empty()
                    && intent.broker_order_ids.is_empty()
                    && intent.state != IntentState::Acknowledged
                {
                    protections.unidentified_exit_inflight = true;
                }
            } else {
                protections.order_ids.extend(ids);
            }
        }
        protections
    }

    fn mint(
        env: &mut EmergencyEnv<'_>,
        target: &EmergencyTarget,
        request: &RequestIdentity,
        write: &EmergencyWrite,
        policy: EmergencyPolicy,
        reason_hash: &str,
        now: IstDateTime,
    ) -> Option<(Payload, SafetyContext)> {
        let mut fields = write.payload.fields().clone();
        fields.insert(
            "_emergency_policy".to_owned(),
            Value::Text(policy.name.to_owned()),
        );
        fields.insert(
            "_emergency_reason_hash".to_owned(),
            Value::Text(reason_hash.to_owned()),
        );
        let payload = Payload::new(fields);
        let options = GateOptions {
            account_id: target.account_id.clone(),
            ..GateOptions::default()
        };
        let minting = Minting {
            secret: env.secret,
            backend_incarnation: env.backend_incarnation,
            gate_bytes: (env.gate_bytes)(),
            now,
        };
        let context = if write.verb == "cancel_order" {
            gate_order(&payload, request, &target.adapter_id, &options, &minting)
        } else {
            gate_broker_write(
                &write.verb,
                &payload,
                request,
                &target.adapter_id,
                &options,
                &minting,
            )
        };
        context.ok().map(|context| (payload, context))
    }

    /// Runs `policy` on one account and answers one outcome per policy
    /// verb. `latches` are what the router reads (an emergency write is
    /// admitted past them).
    #[allow(clippy::too_many_lines, clippy::too_many_arguments)]
    pub async fn dispatch_target<B: Broker>(
        &mut self,
        router: &mut WriteRouter,
        broker: &B,
        policy: EmergencyPolicy,
        target: &EmergencyTarget,
        reason: &str,
        latches: WriteLatches<'_>,
        env: &mut EmergencyEnv<'_>,
    ) -> DispatchResult {
        let selector = target.selector();
        if !target.valid() {
            return DispatchResult::failed(policy, &selector, "target_unavailable", false);
        }
        let source = source_of(policy);
        let request = target.emergency_request();
        let reason_hash = hash_of(vec![("reason", Value::Text(reason.to_owned()))]);
        self.runs += 1;
        // An order lives one day, so an earlier day's is over. What the
        // broker refused was never made: a new press may ask again.
        let today = (env.clock)().0.date();
        self.intents.retain(|i| {
            i.day == today && !(i.selector == selector && i.state == IntentState::Refused)
        });
        let mut attempted = false;
        let mut quiet = 0;
        let mut failed_reads = 0;
        let mut successful = 0_u32;
        let mut terminal: BTreeMap<(String, String), &'static str> = BTreeMap::new();

        for read in 0..self.readback_attempts {
            if read > 0 {
                (env.pause)(READ_WAIT).await;
            }
            let protections = self.protections(&selector, source);
            let plan = match broker.plan_emergency_reduction(policy, &protections).await {
                Ok(Some(plan)) => {
                    failed_reads = 0;
                    for intent in self.intents.iter_mut().filter(|i| i.selector == selector) {
                        intent.looks = intent.looks.saturating_add(1);
                    }
                    plan
                }
                Ok(None) => {
                    return DispatchResult::failed(
                        policy,
                        &selector,
                        "authoritative_readback_unavailable",
                        attempted,
                    );
                }
                Err(_) => {
                    quiet = 0;
                    failed_reads += 1;
                    if failed_reads < MAX_FAILED_READS {
                        continue;
                    }
                    return DispatchResult::failed(policy, &selector, "broker_refused", attempted);
                }
            };
            if plan.pending().is_empty() {
                quiet += 1;
                if quiet >= self.quiet_reads {
                    self.intents
                        .retain(|i| !(i.selector == selector && i.source == source));
                    return DispatchResult::succeeded(policy, &selector);
                }
                continue;
            }
            quiet = 0;
            let mut blocked = Vec::new();
            let mut newly_attempted = 0;
            for write in plan.writes() {
                let key = (write.verb.clone(), write.payload.order_hash());
                if let Some(code) = terminal.get(&key) {
                    blocked.push(*code);
                    continue;
                }
                let Some(scope) = intent_scope(write) else {
                    terminal.insert(key, "safety_refused");
                    blocked.push("safety_refused");
                    continue;
                };
                let same = self.intents.iter().position(|i| {
                    i.selector == selector
                        && i.source == source
                        && i.parent_verb == write.parent_verb
                        && i.scope == scope
                });
                let refusals = match same {
                    Some(index) if self.intents[index].may_repeat() => {
                        self.intents.remove(index).refusals
                    }
                    Some(_) => {
                        blocked.push("dispatch_uncertain");
                        continue;
                    }
                    None => 0,
                };
                let target_order_id =
                    if write.verb.starts_with("cancel_") && write.verb != "cancel_all_orders" {
                        scope.trim_start_matches("order:").to_owned()
                    } else {
                        String::new()
                    };
                let exit_tag = if write.parent_verb == "exit_all_positions" {
                    text(write.payload.fields(), "emergency_tag").unwrap_or_default()
                } else {
                    String::new()
                };
                self.intents.push(IntentRecord {
                    selector: selector.clone(),
                    source,
                    parent_verb: write.parent_verb,
                    scope,
                    target_order_id,
                    exit_tag,
                    exit_units: text(write.payload.fields(), "quantity")
                        .and_then(|units| units.parse().ok()),
                    broker_order_ids: Vec::new(),
                    state: IntentState::Reserved,
                    refusals,
                    run: self.runs,
                    day: today,
                    looks: 0,
                });
                let index = self.intents.len() - 1;
                let mut waits = 0;
                let outcome = loop {
                    let (now, monotonic) = (env.clock)();
                    let Some((payload, context)) =
                        Self::mint(env, target, &request, write, policy, &reason_hash, now)
                    else {
                        break None;
                    };
                    let call = WriteCall {
                        latches,
                        acls: env.acls,
                        request: &request,
                        adapter_id: &target.adapter_id,
                        account_id: &target.account_id,
                        boundary: Boundary {
                            secret: env.secret,
                            backend_incarnation: env.backend_incarnation,
                            now,
                        },
                        monotonic,
                        today: now.date(),
                        last_price: None,
                        shares: 0,
                    };
                    let outcome = if write.verb == "cancel_order" {
                        router
                            .emergency_cancel(broker, context, payload, &call)
                            .await
                            .map(|()| WriteSummary::default())
                    } else {
                        router
                            .execute_gated(broker, &write.verb, context, payload, &call)
                            .await
                    };
                    // The second is full, here or at the broker: nothing was
                    // placed, so wait for room.
                    if outcome.as_ref().is_err_and(over_rate) && waits < MAX_RATE_WAITS {
                        waits += 1;
                        (env.pause)(RATE_WAIT).await;
                        continue;
                    }
                    break Some(outcome);
                };
                let Some(outcome) = outcome else {
                    self.intents.remove(index);
                    terminal.insert(key, "safety_refused");
                    blocked.push("safety_refused");
                    continue;
                };
                match outcome {
                    Ok(summary) => {
                        attempted = true;
                        newly_attempted += 1;
                        let failure = result_failure(write, &summary);
                        let record = &mut self.intents[index];
                        if failure.is_empty() {
                            record.state = IntentState::Acknowledged;
                            record.broker_order_ids = summary.order_ids;
                            successful += 1;
                        } else {
                            // A tagged exit-all that closed a part names the
                            // orders it made.
                            let known =
                                write.verb == "exit_all_positions" && !record.exit_tag.is_empty();
                            record.state = if known {
                                IntentState::Acknowledged
                            } else {
                                IntentState::Unknown
                            };
                            if known {
                                record.broker_order_ids = summary.order_ids;
                            }
                            terminal.insert(key, failure);
                        }
                    }
                    Err(refusal) if over_rate(&refusal) => {
                        attempted |= matches!(refusal, RouterRefusal::Broker(_));
                        self.intents.remove(index);
                        blocked.push(refusal_code(&refusal));
                    }
                    Err(RouterRefusal::Broker(error))
                        if error.refused() && repeatable(&self.intents[index]) =>
                    {
                        attempted = true;
                        newly_attempted += 1;
                        let record = &mut self.intents[index];
                        record.state = IntentState::Refused;
                        record.refusals += 1;
                        if !record.may_repeat() || !record.exit_tag.is_empty() {
                            terminal.insert(key, "broker_refused");
                        }
                    }
                    Err(refusal) => {
                        let reached = matches!(&refusal, RouterRefusal::Broker(error) if !error.sent_nothing());
                        if reached {
                            attempted = true;
                            newly_attempted += 1;
                            self.intents[index].state = IntentState::Unknown;
                        } else {
                            self.intents.remove(index);
                        }
                        // A position that moved is planned for again.
                        if !matches!(
                            refusal,
                            RouterRefusal::Broker(WriteError::PositionUnconfirmed)
                        ) {
                            terminal.insert(key, refusal_code(&refusal));
                        }
                    }
                }
            }
            if !blocked.is_empty() && newly_attempted == 0 {
                let code =
                    if successful > 0 || terminal.values().any(|c| *c == "partial_broker_result") {
                        "partial_broker_result"
                    } else {
                        blocked[0]
                    };
                return pending_result(policy, &selector, plan.pending(), code, attempted);
            }
        }
        let code = if successful > 0 || !terminal.is_empty() {
            "partial_broker_result"
        } else {
            "broker_state_not_quiet"
        };
        DispatchResult::failed(policy, &selector, code, attempted)
    }
}

/// Verbs proven quiet succeed; the pending ones fail with `code`.
fn pending_result(
    policy: EmergencyPolicy,
    selector: &str,
    pending: &BTreeSet<&'static str>,
    code: &'static str,
    attempted: bool,
) -> DispatchResult {
    DispatchResult {
        policy,
        outcomes: policy
            .verbs
            .iter()
            .map(|verb| {
                let open = pending.contains(verb);
                VerbOutcome {
                    verb,
                    selector: selector.to_owned(),
                    succeeded: !open,
                    attempted: !open || attempted,
                    failure_code: if open { code } else { "" },
                }
            })
            .collect(),
    }
}

/// What the caller found before an emergency dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Readiness {
    /// The emergency journal (or a process-local stand-in) recorded the
    /// episode.
    pub journal_ready: bool,
    /// The ordinary writes admitted before the latch finished in time.
    pub writes_drained: bool,
}

/// Activates the kill switch and runs its cancel and flatten (row 82 of
/// the parity table): the switch is latched first, whatever follows; then,
/// unless the journal, the drain or the dispatcher fails, every target's
/// resting orders are cancelled and its positions flattened through the
/// router. Answers the activation's sequence number and the result.
#[allow(clippy::too_many_arguments)]
pub async fn activate_kill_switch<B: Broker>(
    kill_switch: &mut KillSwitch,
    mtm: &MtmLatches,
    reason: &str,
    readiness: Readiness,
    dispatcher: Option<&mut EmergencyDispatcher>,
    router: &mut WriteRouter,
    targets: &[(EmergencyTarget, &B)],
    env: &mut EmergencyEnv<'_>,
) -> (u64, DispatchResult) {
    let sequence = kill_switch.activate(reason);
    let failure = activation_failure(
        readiness.journal_ready,
        readiness.writes_drained,
        dispatcher.is_some(),
    );
    let Some(dispatcher) = dispatcher.filter(|_| failure.is_none()) else {
        let code = failure.map_or("dispatcher_unavailable", |f| f.code());
        return (
            sequence,
            DispatchResult::failed(L5_EMERGENCY_POLICY, "", code, false),
        );
    };
    let mut selectors = BTreeSet::new();
    if targets.is_empty()
        || targets
            .iter()
            .any(|(target, _)| !selectors.insert(target.selector()))
    {
        return (
            sequence,
            DispatchResult::failed(L5_EMERGENCY_POLICY, "", "target_unavailable", false),
        );
    }
    let latches = WriteLatches {
        kill_switch: &*kill_switch,
        mtm,
    };
    let mut result = DispatchResult {
        policy: L5_EMERGENCY_POLICY,
        outcomes: Vec::new(),
    };
    for (target, broker) in targets {
        let one = dispatcher
            .dispatch_target(
                router,
                *broker,
                L5_EMERGENCY_POLICY,
                target,
                reason,
                latches,
                env,
            )
            .await;
        result.extend(one);
    }
    (sequence, result)
}

/// What one MTM check reads.
#[derive(Debug, Clone, Copy)]
pub struct MtmCheck<'a> {
    /// The account's total daily MTM P&L (negative is a loss).
    pub pnl: Decimal,
    /// The loss limit (negative).
    pub limit: Decimal,
    /// The IST session the latch is set in.
    pub session: Option<Date>,
    /// Why, for the episode's hash.
    pub reason: &'a str,
}

/// The MTM circuit breaker's check and flatten (row 62): when the
/// account's daily P&L is at or below the limit, its latch is set and its
/// resting orders are cancelled and positions flattened through the
/// router's emergency path, on that account alone. Answers `None` when the
/// limit is not breached; otherwise the result, which fails closed (the
/// latch held) when the journal, the drain or the dispatcher fails.
///
#[allow(clippy::too_many_arguments)]
pub async fn trip_mtm_breaker<B: Broker>(
    kill_switch: &KillSwitch,
    latches: &mut MtmLatches,
    check: MtmCheck<'_>,
    readiness: Readiness,
    dispatcher: Option<&mut EmergencyDispatcher>,
    router: &mut WriteRouter,
    target: &EmergencyTarget,
    broker: &B,
    env: &mut EmergencyEnv<'_>,
) -> Option<DispatchResult> {
    let selector = target.selector();
    if canonical_selector(&selector).is_err() {
        return Some(DispatchResult::failed(
            MTM_EMERGENCY_POLICY,
            &selector,
            "target_unavailable",
            false,
        ));
    }
    if !breached(check.pnl, check.limit) {
        return None;
    }
    latches.latch(&selector, check.session);
    let failure = activation_failure(
        readiness.journal_ready,
        readiness.writes_drained,
        dispatcher.is_some(),
    );
    let Some(dispatcher) = dispatcher.filter(|_| failure.is_none()) else {
        let code = failure.map_or("dispatcher_unavailable", |f| f.code());
        return Some(DispatchResult::failed(
            MTM_EMERGENCY_POLICY,
            &selector,
            code,
            false,
        ));
    };
    let write_latches = WriteLatches {
        kill_switch,
        mtm: &*latches,
    };
    let result = dispatcher
        .dispatch_target(
            router,
            broker,
            MTM_EMERGENCY_POLICY,
            target,
            check.reason,
            write_latches,
            env,
        )
        .await;
    let shaped = result.outcomes.len() == MTM_EMERGENCY_POLICY.verbs.len()
        && result
            .outcomes
            .iter()
            .zip(MTM_EMERGENCY_POLICY.verbs)
            .all(|(outcome, verb)| outcome.verb == *verb && outcome.selector == selector);
    Some(if shaped {
        result
    } else {
        DispatchResult::failed(
            MTM_EMERGENCY_POLICY,
            &selector,
            "invalid_dispatch_result",
            true,
        )
    })
}

/// A plan helper for brokers and tests: a plan with these writes, under
/// their parent verbs, pending.
///
/// # Errors
///
/// The plan's own refusal.
pub fn plan_of(
    writes: Vec<EmergencyWrite>,
) -> Result<EmergencyPlan, flinttrade_core::safety::emergency::PlanRefusal> {
    let pending = writes.iter().map(|write| write.parent_verb).collect();
    EmergencyPlan::new(writes, pending)
}
