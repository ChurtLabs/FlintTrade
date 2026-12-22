//! The emergency reducing writes: what the kill switch (Layer 5) and the
//! MTM circuit breaker may still send while they hold, and how their
//! dispatch is judged.
//!
//! The rules of the engine's emergency write policy (`safety.py`): an
//! emergency changes *when* a write may run, never how it reaches a broker.
//! Every emergency write is still minted by the gate, with the intent source
//! [`EMERGENCY_INTENT_SOURCE`], and dispatched by the broker router; the
//! router admits it past the latches only for a verb in
//! [`EMERGENCY_REDUCING_VERBS`].

use std::collections::BTreeSet;

use super::gate::Payload;
use super::gate::Value;

/// The intent source every emergency write is minted and verified with.
pub const EMERGENCY_INTENT_SOURCE: &str = "emergency_reduction";

/// The policy verbs: cancel resting orders, then flatten positions.
pub const EMERGENCY_POLICY_VERBS: [&str; 2] = ["cancel_all_orders", "exit_all_positions"];

/// Every verb an emergency write may carry: the policy verbs and the
/// concrete reducing writes a plan breaks them into.
pub const EMERGENCY_REDUCING_VERBS: [&str; 8] = [
    "cancel_all_orders",
    "cancel_conditional_trigger",
    "cancel_forever",
    "cancel_order",
    "cancel_smart_order",
    "cancel_super_order",
    "exit_all_positions",
    "place_reducing_order",
];

/// Whether `verb` is one an emergency write may carry.
#[must_use]
pub fn is_emergency_reducing_verb(verb: &str) -> bool {
    EMERGENCY_REDUCING_VERBS.contains(&verb)
}

/// The most concrete writes one plan may hold.
pub const MAX_PLAN_WRITES: usize = 10;

/// An emergency policy: a name and its verbs, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmergencyPolicy {
    /// Its name.
    pub name: &'static str,
    /// Its verbs, in the order they run.
    pub verbs: &'static [&'static str],
}

/// The kill switch's policy: cancel resting orders, then flatten positions,
/// on every account.
pub const L5_EMERGENCY_POLICY: EmergencyPolicy = EmergencyPolicy {
    name: "l5_emergency_flatten",
    verbs: &EMERGENCY_POLICY_VERBS,
};

/// The MTM breaker's policy: cancel and flatten the breached account only.
pub const MTM_EMERGENCY_POLICY: EmergencyPolicy = EmergencyPolicy {
    name: "mtm_loss_flatten",
    verbs: &EMERGENCY_POLICY_VERBS,
};

/// One concrete reducing write a plan asks for.
#[derive(Debug, Clone, PartialEq)]
pub struct EmergencyWrite {
    /// The policy verb it reduces.
    pub parent_verb: &'static str,
    /// Its own verb.
    pub verb: String,
    /// Its payload, carrying `_op` equal to the verb.
    pub payload: Payload,
}

/// Why a plan was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanRefusal {
    /// A write's verb is not a reducing verb, or its parent not a policy
    /// verb.
    VerbNotReducing,
    /// A write's payload does not carry its own verb as `_op`.
    OpMismatch,
    /// A pending verb is not a policy verb.
    PendingNotPolicy,
    /// A write reduces a policy verb that is not pending.
    ParentNotPending,
    /// More than [`MAX_PLAN_WRITES`] writes.
    TooManyWrites,
}

/// A plan from one read of one account: the writes still needed, and which
/// policy verbs still have something to do. A plan with no pending verb
/// says the account is quiet.
#[derive(Debug, Clone, PartialEq)]
pub struct EmergencyPlan {
    writes: Vec<EmergencyWrite>,
    pending: BTreeSet<&'static str>,
}

impl EmergencyPlan {
    /// A plan, checked as the engine's `EmergencyReductionPlan` is.
    ///
    /// # Errors
    ///
    /// [`PlanRefusal`] for a plan that is not a bounded list of reducing
    /// writes, each under a pending policy verb.
    pub fn new(
        writes: Vec<EmergencyWrite>,
        pending: BTreeSet<&'static str>,
    ) -> Result<Self, PlanRefusal> {
        if pending
            .iter()
            .any(|verb| !EMERGENCY_POLICY_VERBS.contains(verb))
        {
            return Err(PlanRefusal::PendingNotPolicy);
        }
        if writes.len() > MAX_PLAN_WRITES {
            return Err(PlanRefusal::TooManyWrites);
        }
        for write in &writes {
            if !EMERGENCY_POLICY_VERBS.contains(&write.parent_verb)
                || !is_emergency_reducing_verb(&write.verb)
            {
                return Err(PlanRefusal::VerbNotReducing);
            }
            if !matches!(write.payload.get("_op"), Some(Value::Text(op)) if *op == write.verb) {
                return Err(PlanRefusal::OpMismatch);
            }
            if !pending.contains(write.parent_verb) {
                return Err(PlanRefusal::ParentNotPending);
            }
        }
        Ok(Self { writes, pending })
    }

    /// A quiet account: nothing pending, nothing to write.
    #[must_use]
    pub const fn quiet() -> Self {
        Self {
            writes: Vec::new(),
            pending: BTreeSet::new(),
        }
    }

    /// The writes.
    #[must_use]
    pub fn writes(&self) -> &[EmergencyWrite] {
        &self.writes
    }

    /// The policy verbs still pending.
    #[must_use]
    pub const fn pending(&self) -> &BTreeSet<&'static str> {
        &self.pending
    }
}

/// How one policy verb ended for one account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerbOutcome {
    /// The policy verb.
    pub verb: &'static str,
    /// The account selector.
    pub selector: String,
    /// It reached a successful broker result.
    pub succeeded: bool,
    /// A write was attempted.
    pub attempted: bool,
    /// Why it failed, a bounded code; empty on success.
    pub failure_code: &'static str,
}

/// The result of one policy dispatch over one or more accounts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispatchResult {
    /// The policy.
    pub policy: EmergencyPolicy,
    /// One outcome per policy verb per account, in policy order.
    pub outcomes: Vec<VerbOutcome>,
}

impl DispatchResult {
    /// Every verb of `policy` failed with `code` for `selector`.
    #[must_use]
    pub fn failed(
        policy: EmergencyPolicy,
        selector: &str,
        code: &'static str,
        attempted: bool,
    ) -> Self {
        Self {
            policy,
            outcomes: policy
                .verbs
                .iter()
                .map(|verb| VerbOutcome {
                    verb,
                    selector: selector.to_owned(),
                    succeeded: false,
                    attempted,
                    failure_code: code,
                })
                .collect(),
        }
    }

    /// Every verb of `policy` succeeded for `selector`.
    #[must_use]
    pub fn succeeded(policy: EmergencyPolicy, selector: &str) -> Self {
        Self {
            policy,
            outcomes: policy
                .verbs
                .iter()
                .map(|verb| VerbOutcome {
                    verb,
                    selector: selector.to_owned(),
                    succeeded: true,
                    attempted: true,
                    failure_code: "",
                })
                .collect(),
        }
    }

    /// Whether every verb for every account reached a successful result.
    /// An empty result is never complete.
    #[must_use]
    pub fn complete(&self) -> bool {
        !self.outcomes.is_empty() && self.outcomes.iter().all(|outcome| outcome.succeeded)
    }

    /// The failure codes, in order, successes left out.
    #[must_use]
    pub fn failure_codes(&self) -> Vec<&'static str> {
        self.outcomes
            .iter()
            .filter(|outcome| !outcome.succeeded)
            .map(|outcome| outcome.failure_code)
            .collect()
    }

    /// Adds another account's outcomes.
    pub fn extend(&mut self, other: Self) {
        self.outcomes.extend(other.outcomes);
    }
}
