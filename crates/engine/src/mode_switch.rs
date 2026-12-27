//! Row 6: the mode changes only from a screen.
//!
//! `POST /v1/auth/mode` (back to Practice) and `POST /v1/auth/live` (into
//! Live, with the PIN) are for a person at a FlintTrade screen. Before the
//! body, the PIN or the session is read, both refuse with HTTP 403
//! `mode_switch_screen_only`:
//!
//! - a request carrying the REST API key (`X-API-Key`): scripts, webhooks
//!   and strategies sign in with the key, never from a screen;
//! - a request built inside the engine for automation
//!   ([`InProcess`](crate::http::InProcess)), which no HTTP request can
//!   carry.
//!
//! A refused call changes nothing, revokes nothing and spends no PIN
//! attempt: the switch itself ([`ScreenModeSwitch`]) is never called.

use flinttrade_core::orders::lots::Trader;
use http::StatusCode;

use crate::http::{Request, Response};

/// The refusal's code.
pub const SCREEN_ONLY_CODE: &str = "mode_switch_screen_only";

/// The refusal, in words.
pub const SCREEN_ONLY_MESSAGE: &str = "The mode can be changed only from the FlintTrade screen you signed in on. Nothing was changed.";

/// The path that switches back to Practice.
pub const MODE_PATH: &str = "/v1/auth/mode";

/// The path that switches into Live.
pub const LIVE_PATH: &str = "/v1/auth/live";

/// Who is asking, when it is not a person at a screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Automation {
    /// The request carries the REST API key.
    ApiKey,
    /// The request was built inside the engine.
    InProcess,
}

/// The automation behind `request`, or `None` for a screen.
#[must_use]
pub fn automation_caller(request: &Request) -> Option<Automation> {
    if request.headers.contains_key("X-API-Key") {
        return Some(Automation::ApiKey);
    }
    request.in_process.map(|_| Automation::InProcess)
}

/// Who `request`'s order comes from: automation when any is behind it.
#[must_use]
pub fn trader(request: &Request) -> Trader {
    if automation_caller(request).is_some() {
        Trader::Ai
    } else {
        Trader::User
    }
}

/// HTTP 403 `mode_switch_screen_only` for a mode change that does not come
/// from a screen, else `None`.
#[must_use]
pub fn screen_switch_refusal(request: &Request) -> Option<Response> {
    automation_caller(request)
        .map(|_| Response::coded(StatusCode::FORBIDDEN, SCREEN_ONLY_CODE, SCREEN_ONLY_MESSAGE))
}

/// The mode change itself: the sign-in service checks the session, the PIN
/// and the authenticator and mints the new token. It is reached only from a
/// screen.
pub trait ScreenModeSwitch: Send + Sync {
    /// Back to Practice.
    fn to_practice(&self, request: &Request) -> Response;
    /// Into Live.
    fn to_live(&self, request: &Request) -> Response;
}

/// No switch bound: nothing changes, and the screen is told so.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoModeSwitch;

impl ScreenModeSwitch for NoModeSwitch {
    fn to_practice(&self, _request: &Request) -> Response {
        Response::error(
            StatusCode::SERVICE_UNAVAILABLE,
            "The mode can't be changed right now. Nothing was changed.",
        )
    }

    fn to_live(&self, _request: &Request) -> Response {
        Response::error(
            StatusCode::SERVICE_UNAVAILABLE,
            "The mode can't be changed right now. Nothing was changed.",
        )
    }
}

/// Answers `POST /v1/auth/mode` and `POST /v1/auth/live`: the screen-only
/// guard first, then the switch.
#[must_use]
pub fn handle(switch: &dyn ScreenModeSwitch, request: &Request) -> Response {
    if let Some(refused) = screen_switch_refusal(request) {
        return refused;
    }
    if request.path == LIVE_PATH {
        switch.to_live(request)
    } else {
        switch.to_practice(request)
    }
}
