//! Row 74: `POST` and `DELETE /api/v1/safety/kill-switch` latch and reset
//! Layer 5.
//!
//! `POST` needs a verified Live session with its subject and token id, but
//! no fresh PIN unlock: cancelling and closing reduce exposure and must
//! stay possible. It latches the switch first, then asks the emergency
//! runner to cancel every resting order and close every position on every
//! account. The switch stays latched whatever the runner answers; with no
//! runner bound nothing is sent (`dispatcher_unavailable`) and the answer is
//! HTTP 207. Narrowing it to one broker or account is refused: L5 is global.
//!
//! `DELETE` needs a Live session unlocked with the PIN. It is refused with
//! HTTP 409 while the last emergency writes are incomplete, unless the body
//! confirms `RESET WITH OPEN EXPOSURE`, and then runs the kill switch's own
//! reset checks (running work, incomplete writes, the journal, the
//! operator's authority over every affected account) before unlatching.

use flinttrade_core::safety::kill::{
    Authorisation, KillSwitch, ResetInputs, ResetJournal, ResetRefusal, activation_failure,
};
use http::StatusCode;
use serde_json::{Map, Value, json};

use crate::http::{Request, Response};
use crate::session::{TokenVerifier, live_session};

/// The route's path.
pub const KILL_SWITCH_PATH: &str = "/api/v1/safety/kill-switch";

/// The reason recorded when none is given.
pub const DEFAULT_REASON: &str = "Manual kill switch via API";

/// The words a reset with open exposure must carry.
pub const RESET_CONFIRMATION: &str = "RESET WITH OPEN EXPOSURE";

/// What one activation's emergency writes came to.
#[derive(Debug, Clone, PartialEq)]
pub struct EmergencyReport {
    /// Every write completed and every account reads flat.
    pub complete: bool,
    /// Per-verb outcomes, bounded codes only.
    pub actions: Value,
}

impl EmergencyReport {
    /// A report for an activation whose writes could not run at all.
    #[must_use]
    pub fn not_run(code: &str) -> Self {
        Self {
            complete: false,
            actions: json!({"complete": false, "failure": code}),
        }
    }
}

/// Who signed the activation or reset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Principal {
    /// The signed-in subject.
    pub actor_id: String,
    /// The token's id.
    pub token_id: String,
}

/// The emergency path: the broker router's gated reducing writes on every
/// account. It never releases the latch.
pub trait EmergencyRunner: Send + Sync {
    /// Whether a dispatcher is bound at all.
    fn bound(&self) -> bool;
    /// Cancel every resting order and close every position, as `principal`.
    fn run(&self, principal: &Principal) -> EmergencyReport;
    /// Whether `principal` may reset every account the last activation
    /// touched.
    fn authorise_reset(&self, principal: &Principal) -> Authorisation;
}

/// No dispatcher bound: an activation latches and sends nothing, and a
/// reset cannot be authorised.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoEmergency;

impl EmergencyRunner for NoEmergency {
    fn bound(&self) -> bool {
        false
    }

    fn run(&self, _principal: &Principal) -> EmergencyReport {
        EmergencyReport::not_run("dispatcher_unavailable")
    }

    fn authorise_reset(&self, _principal: &Principal) -> Authorisation {
        Authorisation::Unverifiable
    }
}

/// The switch and the last activation's report.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct KillState {
    /// Layer 5.
    pub switch: KillSwitch,
    /// The last activation's emergency report.
    pub last: Option<EmergencyReport>,
}

fn principal(session: &crate::session::Session) -> Result<Principal, Response> {
    let actor_id = session.subject();
    let token_id = session.token_id();
    if actor_id.is_empty() || token_id.is_empty() {
        return Err(Response::error(
            StatusCode::UNAUTHORIZED,
            "Authenticated emergency principal is missing identity claims",
        ));
    }
    Ok(Principal { actor_id, token_id })
}

fn text(body: &Map<String, Value>, key: &str) -> String {
    match body.get(key) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.trim().to_owned(),
        Some(other) => other.to_string(),
    }
}

/// `POST /api/v1/safety/kill-switch`.
pub fn activate(
    state: &mut KillState,
    verifier: &dyn TokenVerifier,
    runner: &dyn EmergencyRunner,
    request: &Request,
) -> Response {
    let session = match live_session(
        verifier,
        request,
        false,
        (
            StatusCode::FORBIDDEN,
            "Protected safety actions require an authenticated Live session",
        ),
    ) {
        Ok(session) => session,
        Err(refused) => return refused,
    };
    let principal = match principal(&session) {
        Ok(principal) => principal,
        Err(refused) => return refused,
    };
    let body = request.json_object();
    let mut reason: String = text(&body, "reason").chars().take(500).collect();
    reason = reason.trim().to_owned();
    if reason.is_empty() {
        DEFAULT_REASON.clone_into(&mut reason);
    }
    let adapter = text(&body, "broker");
    let account = text(&body, "account_id");
    if adapter.is_empty() != account.is_empty() {
        return Response::error(
            StatusCode::BAD_REQUEST,
            "Emergency target requires both broker and account_id, or neither",
        );
    }
    if !adapter.is_empty() {
        return Response::error(
            StatusCode::BAD_REQUEST,
            "The L5 kill switch is global and cannot be narrowed to one account",
        );
    }

    // Latch first: whatever happens next, no ordinary order passes.
    state.switch.activate(reason.clone());
    let report = match activation_failure(true, true, runner.bound()) {
        Some(failure) => EmergencyReport::not_run(failure.code()),
        None => runner.run(&principal),
    };
    let complete = report.complete;
    let message = if complete {
        "Kill switch activated and emergency broker actions completed"
    } else {
        "Kill switch activated, but one or more emergency broker actions did not complete"
    };
    let actions = report.actions.clone();
    state.last = Some(report);
    Response::new(
        if complete {
            StatusCode::OK
        } else {
            StatusCode::MULTI_STATUS
        },
        json!({
            "status": if complete { "success" } else { "partial" },
            "message": message,
            "data": {
                "message": message,
                "reason": reason,
                "is_active": state.switch.is_active(),
                "emergency_actions": actions,
            },
        }),
    )
}

fn incomplete(state: &KillState) -> Response {
    Response::new(
        StatusCode::CONFLICT,
        json!({
            "status": "error",
            "message": "Emergency broker actions are incomplete; retry flattening before reset",
            "data": {
                "is_active": state.switch.is_active(),
                "emergency_actions": state.last.as_ref().map(|report| report.actions.clone()),
            },
        }),
    )
}

/// `DELETE /api/v1/safety/kill-switch`.
pub fn reset(
    state: &mut KillState,
    verifier: &dyn TokenVerifier,
    runner: &dyn EmergencyRunner,
    request: &Request,
) -> Response {
    let session = match live_session(
        verifier,
        request,
        true,
        (
            StatusCode::FORBIDDEN,
            "Protected safety actions require an authenticated Live session",
        ),
    ) {
        Ok(session) => session,
        Err(refused) => return refused,
    };
    let principal = match principal(&session) {
        Ok(principal) => principal,
        Err(refused) => return refused,
    };
    let body = request.json_object();
    let override_incomplete = body.get("confirm_incomplete") == Some(&Value::Bool(true))
        && body.get("confirmation").and_then(Value::as_str) == Some(RESET_CONFIRMATION);
    let last_complete = state.last.as_ref().map(|report| report.complete);
    if state.switch.is_active() && last_complete != Some(true) && !override_incomplete {
        return incomplete(state);
    }
    let inputs = ResetInputs {
        work_in_progress: false,
        require_complete: !override_incomplete,
        last_result_complete: last_complete,
        journal: ResetJournal::NotBound,
        authorisation: Some(runner.authorise_reset(&principal)),
    };
    match state.switch.check_reset(&inputs) {
        Ok(_) => {}
        Err(ResetRefusal::EmergencyIncomplete) => return incomplete(state),
        Err(ResetRefusal::NotAuthorised | ResetRefusal::AuthorisationUnverifiable) => {
            return Response::error(
                StatusCode::FORBIDDEN,
                "Kill-switch reset is not authorised for every affected account",
            );
        }
        Err(ResetRefusal::WorkInProgress) => {
            return Response::error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Emergency work is still running; kill switch remains active",
            );
        }
        Err(ResetRefusal::JournalUnavailable | ResetRefusal::EpisodeMissing) => {
            return Response::error(
                StatusCode::SERVICE_UNAVAILABLE,
                "The emergency journal could not be read; kill switch remains active",
            );
        }
    }
    state.switch.clear();
    let message = "Kill switch reset. Trading may resume";
    Response::new(
        StatusCode::OK,
        json!({"status": "success", "message": message, "data": {"message": message}}),
    )
}
