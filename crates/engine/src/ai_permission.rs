//! AI's Live permission: which AI may trade Live, on which account and until
//! when.
//!
//! - `GET /api/v1/safety/ai-permission`: the permission given last, the last
//!   day one may be given for, and the `history`: who gave or ended each and
//!   when, newest first (`null` when it can't be read). For a signed-in
//!   session.
//! - `PUT` with `{"pin": …, "ai": "codex", "broker": …, "account_id": …,
//!   "until": "2026-12-31"}`: gives one, in place of any other. Only from a
//!   screen, and only with the PIN.
//! - `DELETE`: ends it at once. It takes no PIN: it only takes away.
//!
//! A person's Live unlock ends each morning. The permission does not, so an
//! AI can trade on a morning nobody signed in; its end date bounds it
//! instead. It stands in for the sign-in and the unlock only: every order
//! check still runs on each order.
//!
//! After its last day the AI may still close or cancel what is open on that
//! account, and open nothing. Ended by hand or by the kill switch it may do
//! nothing there, and it must be given again: turning the kill switch off
//! does not bring it back. The Live path itself is still locked in this
//! engine whatever is given.

use flinttrade_core::ai_orders::AiSource;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::parse_date;
use flinttrade_store::order_limits::{AiEnd, AiEnding, AiPermission, AiPermissionChange};
use http::StatusCode;
use serde_json::{Value, json};
use time::{Date, Duration};

use crate::http::{Request, Response};
use crate::kill::newest_press;
use crate::mode_switch::automation_caller;
use crate::order_limits::{full_session, signed_in};
use crate::{Services, State};

/// The permission's route.
pub const PERMISSION_PATH: &str = "/api/v1/safety/ai-permission";

/// How many days past today a permission may last.
pub const LONGEST_DAYS: i64 = 30;

/// The longest account id taken.
const LONGEST_ACCOUNT: usize = 64;

/// How many lines of the history the route gives, newest first.
const HISTORY: u32 = 50;

const fn name(ai: AiSource) -> &'static str {
    match ai {
        AiSource::Codex => "codex",
        AiSource::Studio => "studio",
    }
}

fn latest(today: Date) -> Date {
    today
        .checked_add(Duration::days(LONGEST_DAYS))
        .unwrap_or(Date::MAX)
}

/// Whether `permission` still lets its AI open positions at `now`.
fn in_force(permission: &AiPermission, now: IstDateTime) -> bool {
    now.date() <= permission.until
}

/// HTTP 503: the permission can't be read or saved.
pub(crate) fn unavailable() -> Response {
    Response::coded(
        StatusCode::SERVICE_UNAVAILABLE,
        "order_limits_unavailable",
        "AI's Live permission could not be read or saved. Try again in a moment.",
    )
}

/// HTTP 403: no permission covers this order.
pub(crate) fn not_permitted() -> Response {
    Response::coded(
        StatusCode::FORBIDDEN,
        "ai_live_not_permitted",
        "Not sent. This AI has no permission to trade Live on this account. You can give it in Settings, Risk and safety.",
    )
}

/// Why `ai` may not send an order for `selector` now, or `None` when it may.
/// After the permission's last day only an order that `closes` may go.
pub(crate) fn check(
    state: &mut State,
    services: &Services,
    ai: AiSource,
    selector: &str,
    closes: impl FnOnce() -> bool,
) -> Option<Response> {
    match state.pressed_since_given(services.journal.as_ref()) {
        Some(false) => {}
        Some(true) => {
            let _ = state.end_ai_as_pressed();
        }
        None => return Some(unavailable()),
    }
    let given = state
        .remembered
        .ai_permission()
        .filter(|given| given.ai == ai && given.account == selector);
    let Some(given) = given else {
        return Some(not_permitted());
    };
    if in_force(given, services.clock.now()) || closes() {
        return None;
    }
    Some(Response::coded(
        StatusCode::FORBIDDEN,
        "ai_live_permission_ended",
        &format!(
            "Not sent. This AI's Live permission ended on {}. It can still close or cancel what is open.",
            given.until
        ),
    ))
}

/// One line of the history as the route gives it.
fn line(change: &AiPermissionChange) -> Value {
    let (broker, account) = change.account.split_once(':').unwrap_or_default();
    json!({
        "event": change.ended.map_or("given", AiEnd::code),
        "ai": name(change.ai),
        "broker": broker,
        "account_id": account,
        "until": change.until.to_string(),
        "at_ms": change.at_ms,
        "by": change.by,
    })
}

fn report(state: &State, now: IstDateTime) -> Response {
    let permission = state.remembered.ai_permission().map(|given| {
        let (broker, account) = given.account.split_once(':').unwrap_or_default();
        json!({
            "ai": name(given.ai),
            "broker": broker,
            "account_id": account,
            "until": given.until.to_string(),
            "given_ms": given.given_ms,
            "in_force": in_force(given, now),
        })
    });
    let history = state
        .remembered
        .ai_permission_log(HISTORY)
        .map(|changes| changes.iter().map(line).collect::<Vec<_>>());
    Response::new(
        StatusCode::OK,
        json!({
            "status": "success",
            "data": {
                "permission": permission,
                "history": history,
                "today": now.date().to_string(),
                "latest": latest(now.date()).to_string(),
            },
        }),
    )
}

/// `GET /api/v1/safety/ai-permission`.
pub fn read(state: &mut State, services: &Services, request: &Request) -> Response {
    if !signed_in(services, request) {
        return Response::error(StatusCode::UNAUTHORIZED, "Unauthorized");
    }
    if !state.open_limits() {
        return unavailable();
    }
    state.follow_kill_switch(services.journal.as_ref());
    report(state, services.clock.now())
}

/// The permission a body asks for, or what is wrong with it.
fn asked(request: &Request, now: IstDateTime) -> Result<AiPermission, String> {
    let body = request.json_object();
    let text = |key: &str| {
        body.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
    };
    let ai = [AiSource::Codex, AiSource::Studio]
        .into_iter()
        .find(|ai| name(*ai) == text("ai"))
        .ok_or("Choose which AI it is for.")?;
    let broker = text("broker").to_lowercase();
    let account = text("account_id");
    let named = !broker.is_empty()
        && broker
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && !account.is_empty()
        && account.len() <= LONGEST_ACCOUNT
        && !account.chars().any(char::is_control);
    if !named {
        return Err("Choose which account it is for.".to_owned());
    }
    let last = latest(now.date());
    let until = parse_date(text("until"))
        .filter(|until| (now.date()..=last).contains(until))
        .ok_or_else(|| format!("The last day must be from {} to {last}.", now.date()))?;
    Ok(AiPermission {
        ai,
        account: format!("{broker}:{account}"),
        until,
        given_ms: now.unix_millis(),
        presses: 0,
    })
}

/// `PUT /api/v1/safety/ai-permission`: who asks, then what they ask, then the
/// PIN. `save` takes the state only once the PIN is right.
pub fn give(
    services: &Services,
    request: &Request,
    save: impl FnOnce(AiPermission, &str) -> Response,
) -> Response {
    if automation_caller(request).is_some() {
        return Response::coded(
            StatusCode::FORBIDDEN,
            "ai_permission_screen_only",
            "AI's Live permission can be given only from the FlintTrade screen you signed in on. Nothing was changed.",
        );
    }
    let Some(session) = full_session(services, request) else {
        return Response::error(StatusCode::UNAUTHORIZED, "Unauthorized");
    };
    let permission = match asked(request, services.clock.now()) {
        Ok(permission) => permission,
        Err(wrong) => {
            return Response::coded(
                StatusCode::BAD_REQUEST,
                "ai_permission_invalid",
                &format!("Not given. {wrong}"),
            );
        }
    };
    let body = request.json_object();
    let pin = body.get("pin").and_then(Value::as_str).unwrap_or_default();
    if let Some(refused) = services.pin.check(pin, &request.peer).refusal() {
        return refused;
    }
    save(permission, &session.subject())
}

/// Gives `permission` for `by`, now that the PIN was right.
pub fn save(
    state: &mut State,
    services: &Services,
    mut permission: AiPermission,
    by: &str,
) -> Response {
    if !state.open_limits() {
        return unavailable();
    }
    state.follow_kill_switch(services.journal.as_ref());
    if state.kill.switch.is_active() {
        return Response::coded(
            StatusCode::CONFLICT,
            "kill_switch_active",
            "Not given. The kill switch is on. Turn it off first.",
        );
    }
    let Some(presses) = newest_press(services.journal.as_ref()) else {
        return unavailable();
    };
    permission.presses = presses;
    if !state.remembered.give_ai(permission, by) {
        return unavailable();
    }
    report(state, services.clock.now())
}

/// `DELETE /api/v1/safety/ai-permission`.
pub fn stop(state: &mut State, services: &Services, request: &Request) -> Response {
    let Some(session) = full_session(services, request) else {
        return Response::error(StatusCode::UNAUTHORIZED, "Unauthorized");
    };
    // Whether or not the file can be read now, it is ended.
    let read = state.open_limits();
    let ending = AiEnding {
        end: AiEnd::Stopped,
        at_ms: Some(services.clock.now().unix_millis()),
        by: session.subject(),
    };
    if !state.remembered.end_ai(ending) || !read {
        return unavailable();
    }
    report(state, services.clock.now())
}
