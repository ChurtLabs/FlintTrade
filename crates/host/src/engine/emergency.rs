//! The kill switch's closing of every Live account.
//!
//! [`EveryAccount`] cancels every resting order and closes every position at
//! each account signed in here, and says how each ended. The press counts as
//! complete only when every account was read back closed, or when there is no
//! account at all. Accounts that cannot be read leave it incomplete, and so
//! does a build in which Live orders are locked while an account is held.

use std::sync::Arc;

use flinttrade_core::safety::emergency::DispatchResult;
use flinttrade_core::safety::kill::Authorisation;
use flinttrade_engine::kill::{EmergencyReport, EmergencyRunner, Principal};
use serde_json::{Value, json};

use crate::brokers::live::LiveReads;
use crate::brokers::orders::LiveWriter;

/// The report for the accounts `held` (`None` when they cannot be read) from
/// what closing each came to.
#[must_use]
pub fn together(held: Option<&[String]>, closed: &[(String, DispatchResult)]) -> EmergencyReport {
    let done = |name: &String| (closed.iter()).any(|(at, result)| at == name && result.complete());
    let complete = held.is_some_and(|held| held.iter().all(done))
        && closed.iter().all(|(_, result)| result.complete());
    let targets: Vec<Value> = (closed.iter())
        .map(|(name, result)| target(name, result))
        .collect();
    let (all, finished) = (
        targets.len(),
        (closed.iter().filter(|(_, result)| result.complete())).count(),
    );
    let outcomes: Vec<&Value> = (targets.iter())
        .filter_map(|row| row["outcomes"].as_array())
        .flatten()
        .collect();
    let actions = json!({
        "complete": complete,
        "target_count": all,
        "completed_target_count": finished,
        "summary": format!("{finished}/{all} targets complete"),
        "outcomes": outcomes,
        "targets": targets,
    });
    EmergencyReport { complete, actions }
}

/// One account's result.
fn target(selector: &str, result: &DispatchResult) -> Value {
    let outcomes: Vec<Value> = result
        .outcomes
        .iter()
        .map(|one| {
            json!({
                "verb": one.verb,
                "attempted": one.attempted,
                "succeeded": one.succeeded,
                "failure_code": Some(one.failure_code).filter(|code| !code.is_empty()),
            })
        })
        .collect();
    json!({"selector": selector, "complete": result.complete(), "outcomes": outcomes})
}

/// The emergency path over every account signed in here.
#[derive(Debug)]
pub struct EveryAccount {
    reads: Arc<LiveReads>,
    /// `None` while Live orders are locked: nothing is then closed.
    writer: Option<Arc<LiveWriter>>,
}

impl EveryAccount {
    /// The accounts of `reads`, closed by `writer`.
    #[must_use]
    pub const fn new(reads: Arc<LiveReads>, writer: Option<Arc<LiveWriter>>) -> Self {
        Self { reads, writer }
    }
}

impl EmergencyRunner for EveryAccount {
    fn bound(&self) -> bool {
        true
    }

    fn run(&self, principal: &Principal) -> EmergencyReport {
        let held: Option<Vec<String>> =
            (self.reads.accounts()).map(|held| held.into_iter().map(|(name, _)| name).collect());
        let closed: Vec<(String, DispatchResult)> = match &self.writer {
            Some(writer) => (held.iter().flatten())
                .map(|name| {
                    (
                        name.clone(),
                        writer.close_for_stop(name, &principal.actor_id),
                    )
                })
                .collect(),
            None => Vec::new(),
        };
        together(held.as_deref(), &closed)
    }

    fn authorise_reset(&self, _principal: &Principal) -> Authorisation {
        // The engine asked for the PIN, and for a confirmation where the
        // press did not close everything. No other switch is on.
        Authorisation::Granted
    }
}

#[cfg(test)]
mod tests {
    use flinttrade_core::safety::emergency::L5_EMERGENCY_POLICY;

    use super::*;

    fn held(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn closed(selector: &str) -> (String, DispatchResult) {
        let result = DispatchResult::succeeded(L5_EMERGENCY_POLICY, selector);
        (selector.to_owned(), result)
    }

    #[test]
    fn a_press_is_complete_only_when_every_account_was_closed() {
        let both = held(&["upstox:main", "dhan:main"]);
        let all = [closed("upstox:main"), closed("dhan:main")];
        let report = together(Some(&both), &all);
        assert!(report.complete, "{}", report.actions);
        assert_eq!(report.actions["summary"], "2/2 targets complete");
        assert_eq!(report.actions["targets"][1]["selector"], "dhan:main");

        // One it could not close, and one it did not try.
        let failed = DispatchResult::failed(L5_EMERGENCY_POLICY, "dhan:main", "x", true);
        let some = [closed("upstox:main"), ("dhan:main".to_owned(), failed)];
        let report = together(Some(&both), &some);
        assert!(!report.complete);
        assert_eq!(report.actions["complete"], false);
        assert_eq!(report.actions["summary"], "1/2 targets complete");
        assert!(!together(Some(&both), &all[..1]).complete);
        assert!(!together(Some(&both), &[]).complete);
    }

    #[test]
    fn no_account_leaves_none_open_but_accounts_that_cannot_be_read_may() {
        assert!(together(Some(&[]), &[]).complete);
        assert!(!together(None, &[]).complete);
    }
}
