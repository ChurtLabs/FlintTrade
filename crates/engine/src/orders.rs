//! The order routes: place, routed place, modify, cancel, cancel-all,
//! exit-all, the smart-route start and named option strategies.
//!
//! Every submit route (place, routed place, exit-all, a bracket) goes
//! through admission before anything is placed (row 8). A Practice place
//! then reaches the Practice book; a Live write stops after its admission
//! with HTTP 403 `live_path_locked` and nothing is sent.

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::PlaceRequest;
use flinttrade_core::safety::kill::WriteRefusal;
use http::StatusCode;
use serde_json::Value;

use crate::http::{Request, Response};
use crate::kill::check_journal;
use crate::live::{
    Check, OrderBody, decision_refusal, live_path_locked, live_target, quantity_refusal,
    rule_refusal, safety_refusal, state_unavailable,
};
use crate::session::{Mode, Session, live_session, order_mode, session};
use crate::{Body, Held, Services, State, bracket, gtt};

/// Every order route starts with this.
pub const ORDERS_PREFIX: &str = "/api/v1/orders/";

/// The exit-all route.
pub const EXIT_ALL_PATH: &str = "/api/v1/positions/exit-all";

/// The answer to a route this engine does not start yet.
const NOT_STARTED: &str = "Not placed. This order type isn't started by the Rust engine yet.";

fn minutes_of(at: IstDateTime) -> u32 {
    let time = at.time();
    u32::from(time.hour()) * 60 + u32::from(time.minute())
}

/// The budget key: the verified subject of a full session, else the peer.
#[must_use]
pub fn rate_identity(services: &Services, request: &Request) -> String {
    session(services.verifier.as_ref(), request)
        .filter(Session::is_full_session)
        .map(|session| session.subject())
        .filter(|subject| !subject.is_empty())
        .map_or_else(
            || format!("unauthenticated:{}", request.peer),
            |subject| format!("jwt:{subject}"),
        )
}

/// Routes one POST under the order paths.
pub fn route(state: &mut Held<'_>, services: &Services, request: &Request) -> Response {
    let path = request.path.as_str();
    if path == EXIT_ALL_PATH {
        return exit_all(state, services, request);
    }
    let Some(rest) = path.strip_prefix(ORDERS_PREFIX) else {
        return Response::error(StatusCode::NOT_FOUND, "Not found");
    };
    match rest {
        "place" => limited(state, services, request, |state| {
            place(state, services, request)
        }),
        "modify" | "cancel" | "cancel-all" => limited(state, services, request, |state| {
            dispatch(state, services, request, rest)
        }),
        "bracket" => bracket::place(state, services, request),
        "smart-route" => smart_route(state, services, request),
        "options-strategy" => options_strategy(state, services, request),
        _ => match rest.split_once('/') {
            Some((broker, action))
                if !broker.is_empty()
                    && broker
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                    && matches!(action, "place" | "modify" | "cancel") =>
            {
                limited(state, services, request, |state| {
                    routed(state, services, request, broker, action)
                })
            }
            _ => Response::error(StatusCode::NOT_FOUND, "Not found"),
        },
    }
}

fn limited(
    state: &mut Held<'_>,
    services: &Services,
    request: &Request,
    then: impl FnOnce(&mut Held<'_>) -> Response,
) -> Response {
    let identity = rate_identity(services, request);
    if let Err(refused) = state
        .order_limiter
        .check(&identity, services.clock.monotonic())
    {
        return refused;
    }
    then(state)
}

/// `POST /api/v1/orders/place`: the GTT refusal, the mode guard, then
/// Practice or Live admission.
fn place(state: &mut Held<'_>, services: &Services, request: &Request) -> Response {
    let body = request.json_object();
    if let Some(refused) = gtt::body_refusal(&body) {
        return refused;
    }
    let (mode, session) = match order_mode(services.verifier.as_ref(), request) {
        Ok(found) => found,
        Err(refused) => return refused,
    };
    match mode {
        Mode::Practice => practice_place(state, services, &body),
        Mode::Live => live_place(state, services, &body, &session, None),
    }
}

/// A Practice place: order rules, Practice's own order budget, the
/// quantity admission, the decision model (an exit the book proves skips
/// it), then the book. The state is let go while the model is asked.
pub fn practice_place(state: &mut Held<'_>, services: &Services, body: &Body) -> Response {
    let now = services.clock.now();
    let order = match OrderBody::read(body) {
        Ok(order) => order,
        Err(refused) => return refused,
    };
    if let Some(refused) = rule_refusal(&order, "practice", now.date(), minutes_of(now)) {
        return refused;
    }
    let exchange = (!order.exchange.is_empty()).then_some(order.exchange.as_str());
    if let Err(refused) = state
        .practice
        .spend_rate(exchange, "place", services.clock.monotonic())
    {
        return refused;
    }
    if let Some(refused) = quantity_refusal(&order) {
        return refused;
    }
    let request = PlaceRequest {
        symbol: order.symbol.clone(),
        exchange: order.exchange.clone(),
        side: order.side,
        quantity: order.quantity,
        price: order.price,
        product: order.product,
        order_type: order.order_type,
        trigger_price: order.trigger_price,
        strategy: order.strategy.clone(),
        price_source: None,
        exit_only: order.exit_only,
        fill_price: None,
    };
    if !state.practice.book.is_exit(&request) {
        let proposal = order.proposal(Mode::Practice, "operator");
        if let Some(refused) =
            state.unlocked(|| decision_refusal(services.decision.as_ref(), &proposal))
        {
            return refused;
        }
    }
    // The book and the time may have moved while the model was asked.
    let now = services.clock.now();
    let exit = state.practice.book.is_exit(&request);
    state.practice.place(
        &order,
        exit,
        services.market.as_ref(),
        services.feed.as_ref(),
        now,
    )
}

/// A Live place's admission, then the lock: the PIN unlock, the target,
/// the order rules, the quantity admission, the account reads, the decision
/// model, then the five layers and the account's overtrading guard.
pub fn live_place(
    state: &mut Held<'_>,
    services: &Services,
    body: &Body,
    session: &Session,
    route_broker: Option<&str>,
) -> Response {
    if !session.live_unlocked() {
        return Response::error(
            StatusCode::FORBIDDEN,
            "Live mode not unlocked. Verify PIN first",
        );
    }
    let selector = match live_target(body, route_broker) {
        Ok(selector) => selector,
        Err(refused) => return refused,
    };
    let order = match OrderBody::read(body) {
        Ok(order) => order,
        Err(refused) => return refused,
    };
    if let Some(refused) = admit_live(state, services, &selector, &order, Check::Entry) {
        return refused;
    }
    live_path_locked()
}

/// The admission one Live leg runs. `None` when it passed every check. The
/// state is let go while the model is asked, and the account is read again
/// after, so the layers check it as it is then.
pub fn admit_live(
    state: &mut Held<'_>,
    services: &Services,
    selector: &str,
    order: &OrderBody,
    check: Check,
) -> Option<Response> {
    let now = services.clock.now();
    let broker = selector.split(':').next().unwrap_or_default();
    if let Some(refused) = rule_refusal(order, broker, now.date(), minutes_of(now)) {
        return Some(refused);
    }
    if let Some(refused) = quantity_refusal(order) {
        return Some(refused);
    }
    if services.live.safety_inputs(selector, order).is_none() {
        return Some(state_unavailable());
    }
    let proposal = order.proposal(Mode::Live, "operator");
    if let Some(refused) =
        state.unlocked(|| decision_refusal(services.decision.as_ref(), &proposal))
    {
        return Some(refused);
    }
    let Some(inputs) = services.live.safety_inputs(selector, order) else {
        return Some(state_unavailable());
    };
    let now = services.clock.now();
    let live = services.live.as_ref();
    let state: &mut State = state;
    if let Some(refused) = journal_block(state, services, selector) {
        return Some(refused);
    }
    safety_refusal(
        &state.safety,
        &state.kill.switch,
        &mut state.live_guards,
        selector,
        order,
        &inputs,
        now,
        check,
        &|effect| live.store_daily_effect(selector, effect),
    )
}

/// `POST /api/v1/orders/<broker>/place|modify|cancel`: Live only.
fn routed(
    state: &mut Held<'_>,
    services: &Services,
    request: &Request,
    broker: &str,
    action: &str,
) -> Response {
    let body = request.json_object();
    if action == "place"
        && let Some(refused) = gtt::body_refusal(&body)
    {
        return refused;
    }
    let session = match live_session(
        services.verifier.as_ref(),
        request,
        true,
        (
            StatusCode::BAD_REQUEST,
            "The routed order path serves live mode only. Use /api/v1/orders/place for Practice.",
        ),
    ) {
        Ok(session) => session,
        Err(refused) => return refused,
    };
    match action {
        "place" => live_place(state, services, &body, &session, Some(broker)),
        _ => {
            let selector = match live_target(&body, Some(broker)) {
                Ok(selector) => selector,
                Err(refused) => return refused,
            };
            if action == "modify" {
                live_modify(state, services, &body, &selector)
            } else {
                live_cancel(state, services, &body, &selector)
            }
        }
    }
}

/// `POST /api/v1/orders/modify|cancel|cancel-all`.
fn dispatch(state: &mut State, services: &Services, request: &Request, action: &str) -> Response {
    let (mode, session) = match order_mode(services.verifier.as_ref(), request) {
        Ok(found) => found,
        Err(refused) => return refused,
    };
    let body = request.json_object();
    let now = services.clock.now();
    if mode == Mode::Practice {
        if action != "cancel-all" {
            let exchange = state.practice.exchange_of(&body);
            if let Err(refused) =
                state
                    .practice
                    .spend_rate(exchange.as_deref(), action, services.clock.monotonic())
            {
                return refused;
            }
        }
        return match action {
            "modify" => state.practice.modify(&body, now),
            "cancel" => state.practice.cancel(&body, now),
            _ => state.practice.cancel_all(now),
        };
    }
    if !session.live_unlocked() {
        return Response::error(
            StatusCode::FORBIDDEN,
            "Live mode not unlocked. Verify PIN first",
        );
    }
    let selector = match live_target(&body, None) {
        Ok(selector) => selector,
        Err(refused) => return refused,
    };
    match action {
        "modify" => live_modify(state, services, &body, &selector),
        "cancel" => live_cancel(state, services, &body, &selector),
        _ => {
            let scoped = body
                .get("strategy")
                .and_then(Value::as_str)
                .is_some_and(|text| !text.trim().is_empty());
            if scoped {
                return Response::error(
                    StatusCode::BAD_REQUEST,
                    "Strategy-scoped cancel-all is not supported for native brokers. It would cancel every open order on the account, including other strategies' orders. Cancel by tag/segment, or cancel orders individually.",
                );
            }
            if let Some(refused) = kill_block(state, services, &selector) {
                return refused;
            }
            live_path_locked()
        }
    }
}

/// HTTP 503 when the emergency journal cannot be read: nothing can then say
/// whether Layer 5 is latched. A latch found there is taken over here.
fn journal_block(state: &mut State, services: &Services, selector: &str) -> Option<Response> {
    let journal = services.journal.as_ref();
    match check_journal(&mut state.kill.switch, journal, selector) {
        Err(refusal @ WriteRefusal::JournalUnavailable) => Some(Response::new(
            StatusCode::SERVICE_UNAVAILABLE,
            serde_json::json!({
                "status": "error",
                "code": refusal.code(),
                "message": "The emergency journal could not be read; nothing was sent",
            }),
        )),
        Err(WriteRefusal::KillSwitchActive) | Ok(()) => None,
    }
}

/// HTTP 403 while Layer 5 is latched, here or in the emergency journal:
/// ordinary writes, cancels included, are blocked.
fn kill_block(state: &mut State, services: &Services, selector: &str) -> Option<Response> {
    if let Some(refused) = journal_block(state, services, selector) {
        return Some(refused);
    }
    let result = state.kill.switch.validate();
    result.refusal.map(|refusal| {
        Response::new(
            StatusCode::FORBIDDEN,
            serde_json::json!({
                "status": "error",
                "code": refusal.code(),
                "layer": refusal.layer().code(),
                "message": format!(
                    "Order blocked by safety system [{}]: {}",
                    refusal.layer().code(),
                    refusal.code()
                ),
            }),
        )
    })
}

fn order_id_text(body: &Body) -> Option<String> {
    ["order_id", "orderid"]
        .iter()
        .find_map(|key| match body.get(*key) {
            Some(Value::String(text)) if !text.trim().is_empty() => Some(text.trim().to_owned()),
            Some(Value::Number(number)) => Some(number.to_string()),
            _ => None,
        })
}

/// A Live cancel: blocked while Layer 5 is latched, then the lock.
fn live_cancel(state: &mut State, services: &Services, body: &Body, selector: &str) -> Response {
    if let Some(refused) = kill_block(state, services, selector) {
        return refused;
    }
    if order_id_text(body).is_none() {
        return Response::error(StatusCode::BAD_REQUEST, "order_id is required");
    }
    live_path_locked()
}

/// The modify a body asks for, applied to the resting order.
fn proposed(current: &crate::live::OpenOrder, body: &Body) -> Result<OrderBody, Response> {
    let text = |key: &str, held: &str| {
        body.get(key)
            .and_then(Value::as_str)
            .map(|text| text.trim().to_uppercase())
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| held.to_owned())
    };
    let side = flinttrade_core::codes::Side::from_code(&text("action", current.side.code()))
        .map_err(|_| Response::error(StatusCode::BAD_REQUEST, "action must be BUY or SELL"))?;
    let product =
        flinttrade_core::codes::Product::from_code(&text("product", current.product.code()))
            .map_err(|_| {
                Response::error(
                    StatusCode::BAD_REQUEST,
                    "product must be MIS, NRML, CNC or MTF",
                )
            })?;
    let named = ["order_type", "pricetype"]
        .iter()
        .any(|key| body.get(*key).is_some_and(|value| !value.is_null()));
    let order_type = if named {
        crate::live::order_type_of(body)?
    } else {
        current.order_type
    };
    let quantity = match body.get("quantity") {
        None | Some(Value::Null) => current.quantity,
        value => crate::live::quantity_of(value)?,
    };
    let price = match body.get("price") {
        None | Some(Value::Null) => current.price,
        value => crate::live::price_of(value, "price")?,
    };
    let trigger_price = match body.get("trigger_price") {
        None | Some(Value::Null) => current.trigger_price,
        value => crate::live::price_of(value, "trigger_price")?,
    };
    Ok(OrderBody {
        symbol: text("symbol", &current.symbol),
        exchange: text("exchange", &current.exchange),
        side,
        quantity,
        product,
        order_type,
        price,
        trigger_price,
        validity: None,
        last_price: None,
        lot_size: None,
        freeze_qty: None,
        strategy: String::new(),
        exit_only: false,
        instrument: None,
        note: String::new(),
    })
}

/// A Live modify (row 30): blocked while Layer 5 is latched; then the
/// resting order is read and the replacement classified. A replacement
/// proven not to add exposure or margin (same contract, side and product,
/// no more units, no more margin) skips the layers; any other runs the five
/// layers on the proposed order. Then the lock.
fn live_modify(state: &mut State, services: &Services, body: &Body, selector: &str) -> Response {
    if let Some(refused) = kill_block(state, services, selector) {
        return refused;
    }
    let Some(order_id) = order_id_text(body) else {
        return Response::error(StatusCode::BAD_REQUEST, "order_id is required");
    };
    let Some(current) = services.live.open_order(selector, &order_id) else {
        return state_unavailable();
    };
    let proposed = match proposed(&current, body) {
        Ok(proposed) => proposed,
        Err(refused) => return refused,
    };
    let held = OrderBody {
        symbol: current.symbol.clone(),
        exchange: current.exchange.clone(),
        side: current.side,
        quantity: current.quantity,
        product: current.product,
        order_type: current.order_type,
        price: current.price,
        trigger_price: current.trigger_price,
        ..proposed.clone()
    };
    let (Some(held_margin), Some(proposed_margin)) = (
        services.live.required_margin(selector, &held),
        services.live.required_margin(selector, &proposed),
    ) else {
        return state_unavailable();
    };
    let same_exposure = held.symbol == proposed.symbol
        && held.exchange == proposed.exchange
        && held.side == proposed.side
        && held.product == proposed.product;
    let no_increase =
        same_exposure && proposed.quantity <= held.quantity && proposed_margin <= held_margin;
    if !no_increase {
        let Some(inputs) = services.live.safety_inputs(selector, &proposed) else {
            return state_unavailable();
        };
        let live = services.live.as_ref();
        let now = services.clock.now();
        if let Some(refused) = safety_refusal(
            &state.safety,
            &state.kill.switch,
            &mut state.live_guards,
            selector,
            &proposed,
            &inputs,
            now,
            Check::Layers,
            &|effect| live.store_daily_effect(selector, effect),
        ) {
            return refused;
        }
    }
    let mut locked = live_path_locked();
    locked.body["risk_increasing"] = Value::Bool(!no_increase);
    locked
}

/// `POST /api/v1/positions/exit-all`: GTT, a Live session unlocked with
/// the PIN, the operator's explicit `confirm`, Layer 5, then a readable
/// position book to prove the exits only reduce. Then the lock.
fn exit_all(state: &mut State, services: &Services, request: &Request) -> Response {
    let body = request.json_object();
    if let Some(refused) = gtt::body_refusal(&body) {
        return refused;
    }
    if let Err(refused) = live_session(
        services.verifier.as_ref(),
        request,
        true,
        (
            StatusCode::FORBIDDEN,
            "This endpoint serves live mode only. Switch to Live mode first.",
        ),
    ) {
        return refused;
    }
    if body.get("confirm") != Some(&Value::Bool(true)) {
        return Response::error(
            StatusCode::BAD_REQUEST,
            "Exit-all requires explicit operator confirmation. Send {\"confirm\": true}. This squares off EVERY open position at market.",
        );
    }
    let selector = match live_target(&body, None) {
        Ok(selector) => selector,
        Err(refused) => return refused,
    };
    if let Some(refused) = kill_block(state, services, &selector) {
        return refused;
    }
    if services.live.positions(&selector).is_none() {
        return Response::error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Exit-all needs a readable position book to prove it only reduces; nothing was sent.",
        );
    }
    live_path_locked()
}

/// `POST /api/v1/orders/smart-route`: 2 a second per user and 20 for the
/// process, then the mode guard; nothing is started.
fn smart_route(state: &mut State, services: &Services, request: &Request) -> Response {
    let identity = rate_identity(services, request);
    if let Err(refused) = state
        .smart_limiter
        .check(&identity, services.clock.monotonic())
    {
        return refused;
    }
    if let Err(refused) = order_mode(services.verifier.as_ref(), request) {
        return refused;
    }
    if let Some(refused) = gtt::body_refusal(&request.json_object()) {
        return refused;
    }
    Response::error(StatusCode::NOT_IMPLEMENTED, NOT_STARTED)
}

/// `POST /api/v1/orders/options-strategy`: the advanced-order guard, then
/// the smart-order budget; nothing is placed.
fn options_strategy(state: &mut State, services: &Services, request: &Request) -> Response {
    if let Err(refused) = bracket::advanced_guard(services, request) {
        return refused;
    }
    let identity = rate_identity(services, request);
    if let Err(refused) = state
        .smart_limiter
        .check(&identity, services.clock.monotonic())
    {
        return refused;
    }
    Response::error(StatusCode::NOT_IMPLEMENTED, NOT_STARTED)
}
