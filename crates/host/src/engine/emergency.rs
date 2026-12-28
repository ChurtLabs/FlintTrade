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

use std::net::SocketAddr;
use std::time::Duration;

use bytes::Bytes;
use flinttrade_core::safety::kill::Authorisation;
use flinttrade_engine::http::Request;
use flinttrade_engine::kill::{
    EmergencyReport, EmergencyRunner, KILL_SWITCH_PATH, Principal, ResetAnswer,
};
use http::{HeaderName, Method, StatusCode};
use http_body_util::{BodyExt as _, Full, Limited};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use serde_json::{Value, json};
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
        let client = Client::builder(TokioExecutor::new())
            // Never send an emergency write twice on a lost answer.
            .retry_canceled_requests(false)
            .build_http();
        Self {
            addr,
            runtime,
            client,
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

#[cfg(test)]
mod tests {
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
}
