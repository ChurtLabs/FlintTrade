//! The Practice account's own settings: the money it starts with, and
//! starting it again.
//!
//! - `POST /v1/sandbox/config` with `starting_capital` moves the account's
//!   money by the difference and leaves everything in it alone.
//! - `POST /v1/sandbox/reset` with `"confirm": true` clears every order, fill,
//!   position and day. What the user's strategies did is kept in a record of
//!   its own, and the limits on trading too often go on counting.
//!
//! Both are for a person in Practice: never for a program, and never from a
//! Live session.

use flinttrade_core::Decimal;
use flinttrade_core::practice::Refusal;
use flinttrade_core::practice::config::{MAX_CAPITAL, PracticeConfig};
use http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::http::{Request, Response};
use crate::live::price_of;
use crate::mode_switch::automation_caller;
use crate::practice::{unavailable, work};
use crate::session::{Mode, order_mode};
use crate::{Body, Services, State};

/// The path that changes the starting money.
pub const CONFIG_PATH: &str = "/v1/sandbox/config";
/// The path that starts the account again.
pub const RESET_PATH: &str = "/v1/sandbox/reset";

/// The least money a Practice account starts with, in rupees.
const LEAST: Decimal = Decimal::ONE_THOUSAND;

/// Whether `method` on `path` is one of these routes.
#[must_use]
pub fn serves(method: &Method, path: &str) -> bool {
    *method == Method::POST && matches!(path, CONFIG_PATH | RESET_PATH)
}

/// Answers one request.
pub fn handle(state: &mut State, services: &Services, request: &Request) -> Response {
    let answer = person(services, request).and_then(|()| {
        if request.path == RESET_PATH {
            start_again(state, services, request)
        } else {
            change_money(state, services, request)
        }
    });
    answer.unwrap_or_else(|refused| refused)
}

fn person(services: &Services, request: &Request) -> Result<(), Response> {
    let (mode, _) = order_mode(services.verifier.as_ref(), request)?;
    if automation_caller(request).is_some() {
        return Err(Response::coded(
            StatusCode::FORBIDDEN,
            "person_only",
            "Not changed. Only a person can change the Practice account.",
        ));
    }
    if mode == Mode::Live {
        return Err(Response::coded(
            StatusCode::FORBIDDEN,
            "practice_only",
            "Not changed. Go back to Practice first.",
        ));
    }
    Ok(())
}

fn amount(body: &Body) -> Result<Decimal, Response> {
    let key = "starting_capital";
    price_of(body.get(key), key)
        .ok()
        .filter(|money| (LEAST..=MAX_CAPITAL).contains(money))
        .ok_or_else(|| {
            Response::coded(
                StatusCode::BAD_REQUEST,
                "starting_capital_invalid",
                "Not changed. Type an amount of at least ₹1,000.",
            )
        })
}

fn change_money(
    state: &mut State,
    services: &Services,
    request: &Request,
) -> Result<Response, Response> {
    let starting_capital = amount(&request.json_object())?;
    let now = services.clock.now();
    let practice = &mut state.practice;
    let changed = work(
        &mut practice.store,
        &mut practice.book,
        now,
        None,
        |book, _| {
            book.update_config(PracticeConfig {
                starting_capital,
                ..book.config.clone()
            })
        },
    )
    .map_err(|_| unavailable())?;
    match changed {
        Ok(()) => Ok(told(state)),
        Err(Refusal::PolicyBelowMargin(_)) => Err(Response::coded(
            StatusCode::CONFLICT,
            "practice_money_in_use",
            "Not changed. Your open positions and waiting orders need more than that.",
        )),
        Err(_) => Err(unavailable()),
    }
}

fn start_again(
    state: &mut State,
    services: &Services,
    request: &Request,
) -> Result<Response, Response> {
    if request.json_object().get("confirm") != Some(&Value::Bool(true)) {
        return Err(Response::coded(
            StatusCode::BAD_REQUEST,
            "confirm_needed",
            "Nothing was cleared. It has to be confirmed.",
        ));
    }
    state
        .practice
        .start_again(services.clock.now())
        .map_err(|_| unavailable())?;
    Ok(told(state))
}

/// The account's money after a change.
fn told(state: &State) -> Response {
    let money = state.practice.book.capital_view();
    let text = |amount: Decimal| amount.normalize().to_string();
    Response::new(
        StatusCode::OK,
        json!({"status": "success", "data": {
            "starting_capital": text(money.initial),
            "current": text(money.current),
        }}),
    )
}
