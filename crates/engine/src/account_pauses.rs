//! Pausing one Live account: `PUT /api/v1/safety/account-pauses` with
//! `{"account": "upstox:…", "paused": true}`. It takes no new Live order
//! until the person lets them in again, which takes the PIN. What closes a
//! position, and a cancel, always go. Practice is not touched.
//!
//! The paused accounts are kept with the order limits and read with them
//! ([`crate::order_limits`]).

use http::StatusCode;
use serde_json::Value;

use crate::http::{Request, Response};
use crate::mode_switch::automation_caller;
use crate::order_limits::{report, signed_in};
use crate::{Services, State};

/// The route.
pub const PAUSES_PATH: &str = "/api/v1/safety/account-pauses";

/// The account a request names and whether to pause it.
fn asked(request: &Request) -> Option<(String, bool)> {
    let body = request.json_object();
    let account = body.get("account")?.as_str()?.trim().to_owned();
    let (broker, id) = account.split_once(':')?;
    if broker.is_empty() || id.is_empty() {
        return None;
    }
    Some((account, body.get("paused")?.as_bool()?))
}

/// Who asks, then what they ask, then the PIN when a pause is to end.
/// `state` is taken only after that.
pub fn change(
    services: &Services,
    request: &Request,
    state: impl FnOnce() -> Response,
) -> Response {
    if automation_caller(request).is_some() {
        return Response::coded(
            StatusCode::FORBIDDEN,
            "limits_screen_only",
            "An account can be paused only from the FlintTrade screen you signed in on. Nothing was changed.",
        );
    }
    if !signed_in(services, request) {
        return Response::error(StatusCode::UNAUTHORIZED, "Unauthorized");
    }
    let Some((_, paused)) = asked(request) else {
        return Response::coded(
            StatusCode::BAD_REQUEST,
            "account_pause_invalid",
            "Name the account, and whether to pause it. Nothing was changed.",
        );
    };
    if !paused {
        let body = request.json_object();
        let pin = body.get("pin").and_then(Value::as_str).unwrap_or_default();
        if let Some(refused) = services.pin.check(pin, &request.peer).refusal() {
            return refused;
        }
    }
    state()
}

/// Makes the change `request` asks for, now that it may.
pub fn save(state: &mut State, services: &Services, request: &Request) -> Response {
    let now = services.clock.now();
    let read = state.open_limits();
    let saved = asked(request).is_some_and(|(account, paused)| {
        (state.remembered).pause(&account, paused.then(|| now.unix_millis()))
    });
    if read && saved {
        return report(state, now);
    }
    Response::coded(
        StatusCode::SERVICE_UNAVAILABLE,
        "order_limits_unavailable",
        "That could not be saved. Try again in a moment. An account you paused stays paused until FlintTrade stops.",
    )
}
