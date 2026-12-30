//! The kill switch's emergency writes, handed to their owner.
//!
//! Until the cutover the Python engine owns every broker session and runs
//! the gated emergency dispatcher (cancel every resting order, flatten every
//! position, read back until each account reads quiet, and fail closed for
//! a broker with no authoritative read-back). The Rust host has no broker
//! session and no Live write of its own, so its kill switch latches its own
//! Layer 5 first and then sends the same signed request to the Python
//! engine's kill switch, which latches the Python Layer 5 and runs that
//! dispatcher. The operator's one press latches both.
//!
//! - Activation: the Python answer's `emergency_actions` become this
//!   route's; the writes count as complete only on HTTP 200 with
//!   `complete: true`. A Python that cannot be reached or does not answer
//!   in time leaves the Rust switch latched with `dispatcher_unavailable`
//!   (HTTP 207), as with no dispatcher at all.
//! - Reset: the Rust checks run first (Live, the PIN, incomplete writes);
//!   then the Python switch is reset with the same request, and only once
//!   that reset held is the Rust one allowed to clear. Any other answer
//!   keeps the Rust switch latched.
//!
//! The request goes to Flask's own loopback port with its headers as they
//! came, so Flask checks the session exactly as it checks any request. It
//! is never logged.
//!
//! Once Live orders are sent from here, [`EveryAccount`] closes the accounts
//! at the brokers signed in to here itself, at the same time as the Python
//! engine closes the rest, and answers for all of them ([`together`]). The
//! Python engine cannot reach an account signed in to here, so what it says
//! of one does not count. An account neither of them closed keeps the press
//! incomplete.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bytes::Bytes;
use flinttrade_core::safety::emergency::DispatchResult;
use flinttrade_core::safety::kill::Authorisation;
use flinttrade_engine::http::Request;
use flinttrade_engine::kill::{
    EmergencyReport, EmergencyRunner, KILL_SWITCH_PATH, Principal, RESET_CONFIRMATION, ResetAnswer,
};
use http::{HeaderName, Method, StatusCode};
use http_body_util::{BodyExt as _, Full, Limited};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use serde_json::{Value, json};

use crate::brokers::live::LiveReads;
use crate::brokers::orders::LiveWriter;
use crate::proxy::flask_client;
use tokio::runtime::Handle;

/// How long the Python engine gets to latch and flatten.
pub const EMERGENCY_LIMIT: Duration = Duration::from_secs(120);

/// The most bytes read of its answer.
const ANSWER_LIMIT: usize = 1 << 20;

/// Headers that describe one connection and are never sent on.
const HOP_BY_HOP: [&str; 9] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "content-length",
];

/// The emergency path through the Python engine on `addr`.
#[derive(Clone)]
pub struct FlaskEmergency {
    addr: SocketAddr,
    runtime: Handle,
    client: Client<HttpConnector, Full<Bytes>>,
    limit: Duration,
}

impl std::fmt::Debug for FlaskEmergency {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FlaskEmergency")
            .field("addr", &self.addr)
            .finish_non_exhaustive()
    }
}

impl FlaskEmergency {
    /// A runner that calls Flask on `addr`, on `runtime`. Its calls block,
    /// so the engine's routes are run off the runtime's own threads.
    #[must_use]
    pub fn new(addr: SocketAddr, runtime: Handle) -> Self {
        Self::with_limit(addr, runtime, EMERGENCY_LIMIT)
    }

    /// The same, waiting at most `limit` for an answer.
    #[must_use]
    pub fn with_limit(addr: SocketAddr, runtime: Handle, limit: Duration) -> Self {
        Self {
            addr,
            runtime,
            // It never sends a write twice on a lost answer.
            client: flask_client(),
            limit,
        }
    }

    /// Sends `request` to Flask's kill switch with `method`; its status and
    /// JSON answer, or `None` when it could not be reached or read.
    fn send(&self, method: Method, request: &Request) -> Option<(StatusCode, Value)> {
        let uri: http::Uri = format!("http://{}{KILL_SWITCH_PATH}", self.addr)
            .parse()
            .ok()?;
        let mut builder = http::Request::builder().method(method).uri(uri);
        for (name, value) in &request.headers {
            if !HOP_BY_HOP.contains(&name.as_str()) && name != http::header::CONTENT_TYPE {
                builder = builder.header(name, value);
            }
        }
        if !request.headers.contains_key(http::header::HOST) {
            builder = builder.header(http::header::HOST, self.addr.to_string());
        }
        let outgoing = builder
            .header(HeaderName::from_static("content-type"), "application/json")
            .body(Full::new(Bytes::from(request.body.clone())))
            .ok()?;
        let call = async {
            let response = self.client.request(outgoing).await.ok()?;
            let status = response.status();
            let body = Limited::new(response.into_body(), ANSWER_LIMIT)
                .collect()
                .await
                .ok()?
                .to_bytes();
            let value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            Some((status, value))
        };
        self.runtime
            .block_on(tokio::time::timeout(self.limit, call))
            .ok()
            .flatten()
    }
}

/// Whether the Python engine's answer says its audit record was written.
fn recorded(answer: &Value) -> bool {
    answer.pointer("/data/audit_recorded") == Some(&Value::Bool(true))
}

/// The report for the Python engine's answer to an activation.
#[must_use]
pub fn activation_report(answer: Option<(StatusCode, Value)>) -> EmergencyReport {
    let Some((status, body)) = answer else {
        return EmergencyReport::not_run("dispatcher_unavailable");
    };
    let actions = body
        .pointer("/data/emergency_actions")
        .filter(|actions| actions.is_object())
        .cloned();
    let recorded_by_owner = recorded(&body);
    match actions {
        Some(actions) => {
            let complete =
                status == StatusCode::OK && actions.get("complete") == Some(&Value::Bool(true));
            let mut actions = actions;
            if !complete {
                actions["complete"] = Value::Bool(false);
            }
            EmergencyReport {
                complete,
                actions,
                recorded_by_owner,
            }
        }
        None => EmergencyReport {
            complete: false,
            actions: json!({
                "complete": false,
                "owner_refused": status.as_u16(),
            }),
            recorded_by_owner,
        },
    }
}

/// What the Python engine's answer to a reset allows here.
#[must_use]
pub fn reset_answer(answer: Option<(StatusCode, Value)>) -> ResetAnswer {
    match answer {
        Some((StatusCode::OK, body)) => ResetAnswer {
            authorisation: Authorisation::Granted,
            recorded_by_owner: recorded(&body),
        },
        Some((StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN, _)) => Authorisation::Denied.into(),
        _ => Authorisation::Unverifiable.into(),
    }
}

impl EmergencyRunner for FlaskEmergency {
    fn bound(&self) -> bool {
        true
    }

    fn run(&self, _principal: &Principal, request: &Request) -> EmergencyReport {
        activation_report(self.send(Method::POST, request))
    }

    fn authorise_reset(&self, _principal: &Principal, request: &Request) -> ResetAnswer {
        reset_answer(self.send(Method::DELETE, request))
    }
}

/// The report for every account: `held`, each with whether it is at a broker
/// signed in to here (`None` when they cannot be read), from what the Python
/// engine answered and what closing the ones `here` came to.
#[must_use]
pub fn together(
    held: Option<&[(String, bool)]>,
    flask: Option<(StatusCode, Value)>,
    here: &[(String, DispatchResult)],
) -> EmergencyReport {
    let answered = flask.is_some();
    let report = activation_report(flask);
    let theirs = report.actions["targets"].as_array().cloned();
    // With no account of its own it names none, and says so for no account.
    let none_there = held.is_some_and(|held| held.iter().all(|(_, here)| *here));
    let nobody = |row: &Value| {
        let outcomes = row["outcomes"].as_array();
        row["selector"].is_null()
            && outcomes.is_some_and(|outcomes| {
                (outcomes.iter()).all(|one| one["failure_code"] == "target_unavailable")
            })
    };
    let listed = theirs.is_some();
    let mut targets: Vec<Value> = theirs
        .unwrap_or_default()
        .into_iter()
        .filter(|row| !here.iter().any(|(name, _)| row["selector"] == *name))
        .filter(|row| !(none_there && nobody(row)))
        .collect();
    targets.extend(here.iter().map(|(name, result)| target(name, result)));
    let done = |row: &&Value| row["complete"] == true;
    let closed = |name: &str| {
        targets
            .iter()
            .any(|row| row["selector"] == *name && done(&row))
    };
    let complete = answered
        && listed
        && !targets.is_empty()
        && targets.iter().all(|row| done(&row))
        && held.is_some_and(|held| held.iter().all(|(name, _)| closed(name)));
    let (all, finished) = (targets.len(), targets.iter().filter(done).count());
    let mut actions = report.actions;
    actions["complete"] = json!(complete);
    actions["target_count"] = json!(all);
    actions["completed_target_count"] = json!(finished);
    actions["summary"] = json!(format!("{finished}/{all} targets complete"));
    actions["outcomes"] = targets
        .iter()
        .filter_map(|row| row["outcomes"].as_array())
        .flatten()
        .cloned()
        .collect();
    actions["targets"] = json!(targets);
    EmergencyReport {
        complete,
        actions,
        recorded_by_owner: report.recorded_by_owner,
    }
}

/// One account's result, as the Python engine words it.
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

/// What a Python engine with no account of its own would answer to a press.
fn nothing_there() -> (StatusCode, Value) {
    let actions = json!({"complete": true, "targets": []});
    (
        StatusCode::OK,
        json!({"data": {"emergency_actions": actions}}),
    )
}

/// The same reset, telling the Python engine that its own writes need not
/// have finished.
fn confirmed(request: &Request) -> Request {
    let mut body = request.json_object();
    body.insert("confirm_incomplete".to_owned(), json!(true));
    body.insert("confirmation".to_owned(), json!(RESET_CONFIRMATION));
    let mut request = request.clone();
    request.body = Value::Object(body).to_string().into_bytes();
    request
}

/// The emergency path over every account: those signed in to here, closed
/// here, and the rest, closed by the Python engine.
#[derive(Debug)]
pub struct EveryAccount {
    /// `None` when there is no Python engine: every account is then here.
    flask: Option<FlaskEmergency>,
    reads: Arc<LiveReads>,
    /// `None` while Live orders are locked: nothing here is then closed.
    writer: Option<Arc<LiveWriter>>,
    /// Whether the last press closed every account.
    closed: AtomicBool,
}

impl EveryAccount {
    /// The accounts of `reads`, closed by `writer` or through `flask`.
    #[must_use]
    pub const fn new(
        flask: Option<FlaskEmergency>,
        reads: Arc<LiveReads>,
        writer: Option<Arc<LiveWriter>>,
    ) -> Self {
        Self {
            flask,
            reads,
            writer,
            closed: AtomicBool::new(false),
        }
    }
}

impl EmergencyRunner for EveryAccount {
    fn bound(&self) -> bool {
        true
    }

    fn run(&self, principal: &Principal, request: &Request) -> EmergencyReport {
        self.closed.store(false, Ordering::SeqCst);
        let (held, flask, here) = std::thread::scope(|scope| {
            let flask = scope.spawn(|| match &self.flask {
                Some(flask) => flask.send(Method::POST, request),
                None => Some(nothing_there()),
            });
            let held = self.reads.accounts();
            let ours = held.iter().flatten().filter(|(_, here)| *here);
            let here: Vec<(String, DispatchResult)> = ours
                .filter_map(|(name, _)| {
                    let writer = self.writer.as_ref()?;
                    let result = writer.close_for_stop(name, &principal.actor_id);
                    Some((name.clone(), result))
                })
                .collect();
            (held, flask.join().ok().flatten(), here)
        });
        let mut report = together(held.as_deref(), flask, &here);
        if self.flask.is_none() && held.is_some_and(|held| held.is_empty()) {
            // No account at all, so none is left open.
            report.complete = true;
            report.actions["complete"] = json!(true);
        }
        self.closed.store(report.complete, Ordering::SeqCst);
        report
    }

    fn authorise_reset(&self, principal: &Principal, request: &Request) -> ResetAnswer {
        let Some(flask) = &self.flask else {
            // The engine asked for the PIN, and for a confirmation where the
            // press did not close everything. No other switch is on.
            return Authorisation::Granted.into();
        };
        // Every account was read back closed. The Python engine may still
        // hold its part as unfinished, over accounts it cannot reach.
        if self.closed.load(Ordering::SeqCst) {
            flask.authorise_reset(principal, &confirmed(request))
        } else {
            flask.authorise_reset(principal, request)
        }
    }
}

#[cfg(test)]
mod tests {
    use flinttrade_core::safety::emergency::L5_EMERGENCY_POLICY;

    use super::*;

    #[test]
    fn an_activation_is_complete_only_on_200_with_every_write_done() {
        let done = json!({"data": {"emergency_actions": {"complete": true, "accounts": []}}});
        let report = activation_report(Some((StatusCode::OK, done.clone())));
        assert!(report.complete);
        assert_eq!(report.actions["accounts"], json!([]));

        let partial = activation_report(Some((StatusCode::MULTI_STATUS, done)));
        assert!(!partial.complete);
        assert_eq!(partial.actions["complete"], false);

        let incomplete = json!({"data": {"emergency_actions": {"complete": false}}});
        assert!(!activation_report(Some((StatusCode::OK, incomplete))).complete);

        let refused = activation_report(Some((StatusCode::FORBIDDEN, json!({"message": "no"}))));
        assert!(!refused.complete);
        assert_eq!(refused.actions["owner_refused"], 403);

        let unreachable = activation_report(None);
        assert!(!unreachable.complete);
        assert_eq!(unreachable.actions["failure"], "dispatcher_unavailable");
    }

    #[test]
    fn a_reset_is_allowed_only_once_the_owner_reset() {
        assert_eq!(
            reset_answer(Some((StatusCode::OK, Value::Null))),
            Authorisation::Granted.into()
        );
        assert_eq!(
            reset_answer(Some((StatusCode::FORBIDDEN, Value::Null))),
            Authorisation::Denied.into()
        );
        for status in [
            StatusCode::CONFLICT,
            StatusCode::SERVICE_UNAVAILABLE,
            StatusCode::INTERNAL_SERVER_ERROR,
        ] {
            assert_eq!(
                reset_answer(Some((status, Value::Null))),
                Authorisation::Unverifiable.into()
            );
        }
        assert_eq!(reset_answer(None), Authorisation::Unverifiable.into());

        let recorded = json!({"data": {"audit_recorded": true}});
        assert!(reset_answer(Some((StatusCode::OK, recorded.clone()))).recorded_by_owner);
        assert!(activation_report(Some((StatusCode::OK, recorded))).recorded_by_owner);
    }

    fn flask_says(targets: Value) -> Option<(StatusCode, Value)> {
        let complete = targets
            .as_array()
            .is_some_and(|rows| rows.iter().all(|row| row["complete"] == true));
        let status = if complete {
            StatusCode::OK
        } else {
            StatusCode::MULTI_STATUS
        };
        let actions = json!({"policy": "l5", "complete": complete, "targets": targets});
        Some((status, json!({"data": {"emergency_actions": actions}})))
    }

    fn row(selector: Option<&str>, failure: Option<&str>) -> Value {
        let outcome = json!({"verb": "cancel_all_orders", "failure_code": failure});
        json!({"selector": selector, "complete": failure.is_none(), "outcomes": [outcome]})
    }

    fn closed(selector: &str) -> (String, DispatchResult) {
        let result = DispatchResult::succeeded(L5_EMERGENCY_POLICY, selector);
        (selector.to_owned(), result)
    }

    fn held(accounts: &[(&str, bool)]) -> Vec<(String, bool)> {
        let accounts = accounts.iter();
        accounts
            .map(|(name, at)| ((*name).to_owned(), *at))
            .collect()
    }

    #[test]
    fn a_press_is_complete_only_when_every_account_was_closed_by_one_of_them() {
        let both = held(&[("upstox:main", true), ("dhan:main", false)]);
        let here = [closed("upstox:main")];
        // The Python engine cannot reach the account signed in to here.
        let theirs = json!([
            row(Some("dhan:main"), None),
            row(Some("upstox:main"), Some("x"))
        ]);
        let report = together(Some(&both), flask_says(theirs), &here);
        assert!(report.complete, "{}", report.actions);
        assert_eq!(report.actions["summary"], "2/2 targets complete");

        let theirs = json!([row(Some("dhan:main"), Some("broker_refused"))]);
        assert!(!together(Some(&both), flask_says(theirs), &here).complete);
        // Its accounts did not load, so it named none.
        let none = json!([row(None, Some("target_unavailable"))]);
        let report = together(Some(&both), flask_says(none), &here);
        assert!(!report.complete);
        assert_eq!(report.actions["summary"], "1/2 targets complete");
        // One it left out.
        assert!(!together(Some(&both), flask_says(json!([])), &here).complete);
        assert!(!together(Some(&both), None, &here).complete);

        let failed = DispatchResult::failed(L5_EMERGENCY_POLICY, "upstox:main", "x", true);
        let failed = [("upstox:main".to_owned(), failed)];
        let theirs = || flask_says(json!([row(Some("dhan:main"), None)]));
        assert!(!together(Some(&both), theirs(), &failed).complete);
        assert!(!together(None, theirs(), &[]).complete);
    }

    #[test]
    fn a_python_engine_with_no_account_of_its_own_holds_nothing_up() {
        let ours = held(&[("upstox:main", true)]);
        let here = [closed("upstox:main")];
        let says = |code| flask_says(json!([row(None, Some(code))]));
        let report = together(Some(&ours), says("target_unavailable"), &here);
        assert!(report.complete, "{}", report.actions);
        assert_eq!(report.actions["targets"].as_array().map(Vec::len), Some(1));
        // Any other failure, no answer or no account at all still counts.
        let other = says("generation_lease_unavailable");
        assert!(!together(Some(&ours), other, &here).complete);
        assert!(!together(Some(&ours), None, &here).complete);
        assert!(!together(Some(&[]), says("target_unavailable"), &[]).complete);
        let refused = Some((StatusCode::FORBIDDEN, json!({"message": "no"})));
        let refused = together(Some(&ours), refused, &here);
        assert!(!refused.complete);
        assert_eq!(refused.actions["owner_refused"], 403);
    }

    #[test]
    fn a_confirmed_reset_keeps_what_the_person_sent() {
        let body = json!({"pin": "sent"}).to_string().into_bytes();
        let headers = http::HeaderMap::new();
        let request = Request::new(Method::DELETE, KILL_SWITCH_PATH, headers, body, "peer");
        let sent = confirmed(&request).json_object();
        assert_eq!(sent["pin"], "sent");
        assert_eq!(sent["confirm_incomplete"], true);
        assert_eq!(sent["confirmation"], RESET_CONFIRMATION);
    }
}
