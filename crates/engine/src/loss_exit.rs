//! The broker's own daily loss exit: `POST /api/v1/orders/loss-exit`.
//!
//! FlintTrade's daily loss limit works while FlintTrade runs. Some brokers
//! close positions by themselves at a loss they were given that day, so a
//! person can ask for that too, as a second line for when the computer has
//! stopped. With `on` it is asked for or ended; without it the answer says
//! how it is. Live only, with the PIN unlock, and for a person only.

use flinttrade_core::orders::lots::Trader;
use http::StatusCode;
use serde_json::Value;

use crate::bracket::advanced_guard;
use crate::http::{Request, Response};
use crate::live::live_target;
use crate::mode_switch::trader;
use crate::orders::{identity, limited, send, turn};
use crate::{Held, Services};

/// Routes `loss-exit`.
pub(crate) fn route(state: &mut Held<'_>, services: &Services, request: &Request) -> Response {
    limited(state, services, request, |state| {
        ask(state, services, request).unwrap_or_else(|refused| refused)
    })
}

fn ask(state: &mut Held<'_>, services: &Services, request: &Request) -> Result<Response, Response> {
    let session = advanced_guard(services, request).map_err(|answer| {
        if answer.code() == "practice_unsupported" {
            return Response::coded(
                StatusCode::FORBIDDEN,
                "practice_unsupported",
                "Practice has no broker to close positions at a loss. Its own daily loss limit does that.",
            );
        }
        answer
    })?;
    if trader(request) != Trader::User {
        return Err(Response::coded(
            StatusCode::FORBIDDEN,
            "person_only",
            "Not changed. Only a person can ask for the broker's daily loss exit or end it.",
        ));
    }
    let body = request.json_object();
    let selector = live_target(&body, None)?;
    let on = match body.get("on") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(on)) => Some(*on),
        Some(_) => {
            return Err(Response::coded(
                StatusCode::BAD_REQUEST,
                "on_invalid",
                "Not changed. `on` must be true or false.",
            ));
        }
    };
    let _turn = on
        .is_some()
        .then(|| turn(state, services, &selector))
        .transpose()?;
    let by = identity(&session, Trader::User);
    Ok(send(
        state,
        services,
        &selector,
        &by,
        true,
        |orders, write| orders.loss_exit(write, on),
    ))
}
