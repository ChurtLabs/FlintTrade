//! The order routes: place, routed place, modify, cancel, cancel-all,
//! exit-all, the smart-route start and named option strategies.
//!
//! Every submit route (place, routed place, exit-all, a bracket) goes
//! through admission before anything is placed (row 8). A Practice place
//! then reaches the Practice book; a Live place, change or cancel goes to
//! the sender ([`crate::live_orders`]), which in the app answers HTTP 403
//! `live_path_locked` and sends nothing. So does a bracket, whose exit the
//! sender keeps until the entry fills.

use std::time::{Duration, Instant};

use flinttrade_core::Decimal;
use flinttrade_core::ai_orders::{AI_ACTOR_ID, AiSource};
use flinttrade_core::codes::{OrderType, Product, Side};
use flinttrade_core::instrument::commodity::{Dated, in_tables};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::freeze::{ContractUnderlying, contract_underlying, underlying_name};
use flinttrade_core::orders::lots::Trader;
use flinttrade_core::orders::nse_daily::Measures;
use flinttrade_core::orders::symbol::parse_option_symbol;
use flinttrade_core::practice::crypto::EXCHANGE as CRYPTO;
use flinttrade_core::practice::{PlaceRequest, PracticeBook};
use flinttrade_core::safety::SafetyConfig;
use flinttrade_core::safety::clock;
use flinttrade_core::safety::closed::{Net, closed_results};
use flinttrade_core::safety::gate::{ActorType, Mode as GateMode, RequestIdentity};
use flinttrade_core::safety::kill::KillSwitch;
use flinttrade_core::safety::kill::WriteRefusal;
use flinttrade_core::safety::shock::Leg;
use flinttrade_core::session::Calendar;
use http::StatusCode;
use serde_json::{Value, json};

use crate::contracts::priced_by;
use crate::day_limits::{commodity_refusal, delivery_warning, range_warning, surveillance_warning};
use crate::http::{InProcess, Request, Response};
use crate::live::{
    Check, LiveInputs, LivePosition, OpenOrder, OrderBody, Sizing, Unread, Warnings,
    decision_check, live_target, one_percent_warning, opened_by, order_type_of, price_of,
    price_step_refusal, quantity_of, quantity_refusal, reduces, rule_refusal, safety_refusal,
    state_unavailable, unread, with_warnings,
};
use crate::live_orders::{LiveOrders, LiveWrite, Settle, Turn};
use crate::margins::{self, Opening};
use crate::mode_switch::{Automation, automation_caller, trader};
use crate::order_limits::{PRACTICE_ACCOUNT, loss_steps};
use crate::practice::{FIRST_PRICE_WAIT, MARKET_TICK_MAX_AGE_SECONDS};
use crate::session::{Mode, Session, live_session, order_mode, session};
use crate::{
    Body, Held, Services, State, ai_permission, bracket, crypto, gtt, kept, loss_exit, roll, words,
};

/// Every order route starts with this.
pub const ORDERS_PREFIX: &str = "/api/v1/orders/";

/// The exit-all route.
pub const EXIT_ALL_PATH: &str = "/api/v1/positions/exit-all";

/// How long a Live write waits for the one before it on its account.
const TURN_WAIT: Duration = Duration::from_secs(20);

/// How often a waiting order looks for its first price.
const PRICE_LOOK: Duration = Duration::from_millis(50);

/// The answer to a route this engine does not start yet.
const NOT_STARTED: &str = "Not placed. This order type isn't started by the Rust engine yet.";

/// The order budget every strategy at work shares.
const STRATEGY_BUDGET: &str = "practice_strategies";

pub(crate) fn minutes_of(at: IstDateTime) -> u32 {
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
    match request.in_process {
        Some(InProcess::Ai(ai)) => return by_ai(state, services, request, ai),
        Some(InProcess::PracticeStrategy) => return by_strategy(state, services, request),
        Some(InProcess::PracticeAgent) if live_claim(services, request) => {
            return ai_permission::not_permitted();
        }
        _ => {}
    }
    if path == EXIT_ALL_PATH {
        return exit_all(state, services, request);
    }
    if automation_caller(request) == Some(Automation::ApiKey)
        && live_claim(services, request)
        && sends(path)
    {
        return key_in_live();
    }
    let Some(rest) = path.strip_prefix(ORDERS_PREFIX) else {
        return Response::error(StatusCode::NOT_FOUND, "Not found");
    };
    match rest {
        "place" => limited(state, services, request, |state| {
            place(state, services, request)
        }),
        "pair" => limited(state, services, request, |state| {
            pair(state, services, request)
        }),
        "roll" | "roll-expiries" => limited(state, services, request, |state| {
            roll::route(state, services, request, rest)
        }),
        "modify" | "cancel" | "cancel-all" => limited(state, services, request, |state| {
            dispatch(state, services, request, rest)
        }),
        "unclear" | "settle" | "brackets" => limited(state, services, request, |state| {
            unclear(state, services, request, rest)
        }),
        "kept-exit" | "kept-exits" | "kept-exit-cancel" => {
            kept::route(state, services, request, rest)
        }
        "loss-exit" => loss_exit::route(state, services, request),
        "bracket" => bracket::place(state, services, request),
        "smart-route" => smart_route(state, services, request),
        "options-strategy" => options_strategy(state, services, request),
        _ => match rest.split_once('/') {
            Some((broker, action)) if routed_write(broker, action) => {
                limited(state, services, request, |state| {
                    routed(state, services, request, broker, action)
                })
            }
            _ => Response::error(StatusCode::NOT_FOUND, "Not found"),
        },
    }
}

pub(crate) fn limited(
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

/// Whether `<broker>/<action>` is one of the routed order paths.
fn routed_write(broker: &str, action: &str) -> bool {
    !broker.is_empty()
        && broker
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && matches!(action, "place" | "modify" | "cancel")
}

/// Whether `path` places, changes or cancels orders. The others say
/// themselves that only a person may use them.
fn sends(path: &str) -> bool {
    path.strip_prefix(ORDERS_PREFIX).is_some_and(|rest| {
        matches!(
            rest,
            "place"
                | "pair"
                | "modify"
                | "cancel"
                | "cancel-all"
                | "bracket"
                | "smart-route"
                | "options-strategy"
        ) || rest
            .split_once('/')
            .is_some_and(|(broker, action)| routed_write(broker, action))
    })
}

/// The refusal of an API key with a person's Live session. The unlock was the
/// person's, for their own orders, and AI's Live permission names an AI of
/// FlintTrade's own, never a key.
fn key_in_live() -> Response {
    Response::coded(
        StatusCode::FORBIDDEN,
        "api_key_practice_only",
        "Not sent. An API key can trade in Practice only. Live orders are yours to send from the FlintTrade screen, or for an AI you allowed in Settings, Risk and safety.",
    )
}

/// Whether the session on `request` is a Live one.
fn live_claim(services: &Services, request: &Request) -> bool {
    session(services.verifier.as_ref(), request)
        .is_some_and(|session| session.mode_text() == Mode::Live.code())
}

/// An order `ai` sends on its own: placed, changed or cancelled, and nothing
/// that reaches across an account. There is no session, so it says its mode
/// itself. Practice needs no more; Live needs the permission given to this
/// AI for this account ([`crate::ai_permission`]), in place of the person's
/// sign-in and unlock. The kill switch is looked at first, and the
/// permission again once the checks are done, as they may wait for the
/// decision model.
fn by_ai(state: &mut Held<'_>, services: &Services, request: &Request, ai: AiSource) -> Response {
    let rest = request.path.strip_prefix(ORDERS_PREFIX).unwrap_or_default();
    let (broker, action) = match rest.split_once('/') {
        Some((broker, action)) if routed_write(broker, action) => (Some(broker), action),
        None if matches!(rest, "place" | "modify" | "cancel") => (None, rest),
        _ => {
            return Response::coded(
                StatusCode::FORBIDDEN,
                "ai_route_closed",
                "Not sent. An AI can place, change and cancel single orders only.",
            );
        }
    };
    if let Err(refused) = state
        .order_limiter
        .check(ai.code(), services.clock.monotonic())
    {
        return refused;
    }
    let body = request.json_object();
    if action == "place"
        && let Some(refused) = gtt::body_refusal(&body)
    {
        return refused;
    }
    match (
        request.header("X-FlintTrade-Mode").to_lowercase().as_str(),
        broker,
    ) {
        ("practice", None) if action == "place" => {
            return practice_place(state, services, &body, Trader::Ai);
        }
        ("practice", None) => return practice_change(state, services, &body, action, Trader::Ai),
        ("live", _) => {}
        _ => {
            return Response::coded(
                StatusCode::BAD_REQUEST,
                "mode_invalid",
                "Not sent. The order must say whether it is for practice or live.",
            );
        }
    }
    let selector = match live_target(&body, broker) {
        Ok(selector) => selector,
        Err(refused) => return refused,
    };
    if !state.open_limits() {
        return ai_permission::unavailable();
    }
    if let Some(refused) = kill_block(state, services, &selector, false) {
        return refused;
    }
    let by = ai_identity(ai);
    match action {
        "cancel" => match ai_permission::check(state, services, ai, &selector, || true) {
            Some(refused) => refused,
            None => live_cancel(state, services, &body, &selector, &by),
        },
        "modify" => {
            if let Some(refused) = ai_refused(state, services, ai, &selector, None) {
                return refused;
            }
            match ai_change(state, services, &body, &selector) {
                Ok(change) => ai_refused(state, services, ai, &selector, None)
                    .unwrap_or_else(|| send_change(state, services, &selector, &by, change)),
                Err(refused) => refused,
            }
        }
        _ => {
            let order = match OrderBody::read(&body) {
                Ok(order) => order,
                Err(refused) => return refused,
            };
            if let Some(refused) = ai_refused(state, services, ai, &selector, Some(&order)) {
                return refused;
            }
            let admitted = admit_live(
                state,
                services,
                &selector,
                &order,
                Check::Entry,
                Trader::Ai,
                None,
            );
            match admitted {
                Ok(admitted) => ai_refused(state, services, ai, &selector, Some(&order))
                    .unwrap_or_else(|| {
                        send_place(state, services, &selector, &by, &order, admitted)
                    }),
                Err(refused) => refused,
            }
        }
    }
}

/// An order one of the user's strategies sends: placed or cancelled on the
/// Practice account, with the checks of any other automation. Nothing here
/// leads to Live, whatever the request or a session on it says.
fn by_strategy(state: &mut Held<'_>, services: &Services, request: &Request) -> Response {
    let action = request.path.strip_prefix(ORDERS_PREFIX).unwrap_or_default();
    let mode = request.header("X-FlintTrade-Mode").to_lowercase();
    if !matches!(action, "place" | "cancel") || mode != "practice" || live_claim(services, request)
    {
        return Response::coded(
            StatusCode::FORBIDDEN,
            "strategy_practice_only",
            "Not sent. A strategy can place and cancel single Practice orders only.",
        );
    }
    if let Err(refused) = state
        .order_limiter
        .check(STRATEGY_BUDGET, services.clock.monotonic())
    {
        return refused;
    }
    let body = request.json_object();
    if action == "cancel" {
        return practice_change(state, services, &body, action, Trader::Ai);
    }
    gtt::body_refusal(&body).unwrap_or_else(|| practice_place(state, services, &body, Trader::Ai))
}

/// Why `ai` may not send for `selector` now. After its permission's last day
/// an `order` that closes a position still may, and the account is read for
/// that with the state let go.
fn ai_refused(
    state: &mut Held<'_>,
    services: &Services,
    ai: AiSource,
    selector: &str,
    order: Option<&OrderBody>,
) -> Option<Response> {
    let refused = ai_permission::check(state, services, ai, selector, || false)?;
    let closes =
        order.is_some_and(|order| state.unlocked(|| reduces_live(services, selector, order, None)));
    if !closes {
        return Some(refused);
    }
    ai_permission::check(state, services, ai, selector, || true)
}

/// An AI with no session of the person's, as the gate signs it.
fn ai_identity(ai: AiSource) -> RequestIdentity {
    RequestIdentity {
        jti: ai.code().to_owned(),
        actor_type: ActorType::Agent,
        actor_id: AI_ACTOR_ID.to_owned(),
        mode: GateMode::Live,
        intent_source: Some(ai.code().to_owned()),
        external_nonce_hash: None,
    }
}

/// Whoever is behind an order in `session`, as the gate signs them.
pub fn identity(session: &Session, trader: Trader) -> RequestIdentity {
    RequestIdentity {
        jti: session.token_id(),
        actor_type: match trader {
            Trader::User => ActorType::Human,
            Trader::Ai => ActorType::Agent,
        },
        actor_id: session.subject(),
        mode: GateMode::Live,
        intent_source: None,
        external_nonce_hash: None,
    }
}

/// The account's turn to write, waited for with the state let go.
pub(crate) fn turn<'s>(
    state: &mut Held<'_>,
    services: &'s Services,
    selector: &str,
) -> Result<Turn<'s>, Response> {
    state
        .unlocked(|| services.turns.take(selector, TURN_WAIT))
        .ok_or_else(|| {
            Response::coded(
                StatusCode::SERVICE_UNAVAILABLE,
                "live_account_busy",
                "Not sent. The order before it on this account is still on its way. Try again in a moment.",
            )
        })
}

/// Hands one write to the sender, with the state let go. A write that
/// `reduces` goes on after a stop when a person sends it.
pub fn send(
    state: &mut Held<'_>,
    services: &Services,
    selector: &str,
    by: &RequestIdentity,
    reduces: bool,
    write: impl FnOnce(&dyn LiveOrders, &LiveWrite<'_>) -> Response,
) -> Response {
    let reduces = reduces && by.actor_type == ActorType::Human;
    state.sending_on(services, selector, reduces, |latch| {
        write(
            services.live_orders.as_ref(),
            &LiveWrite::new(selector, by, latch).reducing(reduces),
        )
    })
}

fn send_place(
    state: &mut Held<'_>,
    services: &Services,
    selector: &str,
    by: &RequestIdentity,
    order: &OrderBody,
    admitted: Admitted<'_>,
) -> Response {
    let answer = send(
        state,
        services,
        selector,
        by,
        admitted.exit,
        |orders, write| orders.place(write, order, admitted.last),
    );
    let Admitted {
        mut warnings,
        exit,
        _turn: turn,
        ..
    } = admitted;
    // The account's next order needn't wait for the range.
    drop(turn);
    if answer.status.is_success() && !exit {
        add_day_limits(state, services, order, &mut warnings);
    }
    with_warnings(answer, warnings)
}

fn send_change(
    state: &mut Held<'_>,
    services: &Services,
    selector: &str,
    by: &RequestIdentity,
    change: Change<'_>,
) -> Response {
    let exit = change.admitted.exit;
    let mut answer = send(state, services, selector, by, exit, |orders, write| {
        orders.modify(write, &change.current, &change.to, change.admitted.last)
    });
    answer.body["risk_increasing"] = Value::Bool(change.risk_increasing);
    with_warnings(answer, change.admitted.warnings)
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
        Mode::Practice => practice_place(state, services, &body, trader(request)),
        // The account's own setting at the exchange decides it there.
        Mode::Live if body.get("leverage").is_some_and(|value| !value.is_null()) => {
            Response::coded(
                StatusCode::BAD_REQUEST,
                "leverage_unsupported",
                "Not placed. Leverage can be chosen only for a crypto contract in Practice.",
            )
        }
        Mode::Live => live_place(state, services, &body, &session, None, trader(request)),
    }
}

/// A Practice place: the checks ([`practice_admit`]), then the book.
pub fn practice_place(
    state: &mut Held<'_>,
    services: &Services,
    body: &Body,
    trader: Trader,
) -> Response {
    let ready = OrderBody::read(body)
        .and_then(|order| practice_admit(state, services, order, trader, Beside::Nothing));
    let mut ready = match ready {
        Ok(ready) => ready,
        Err(refused) => return refused,
    };
    let answer = state.practice.place(
        &ready,
        trader,
        services.market.as_ref(),
        services.feed.as_ref(),
        services.clock.now(),
    );
    practice_done(state, services, &mut ready, answer)
}

/// What follows a Practice order the book answered: the guard is kept, and
/// an entry is told what the exchange limits today.
pub(crate) fn practice_done(
    state: &mut Held<'_>,
    services: &Services,
    ready: &mut Ready,
    answer: Response,
) -> Response {
    // Not saved now, it is tried again before the next entry.
    let now = services.clock.now();
    let _ = state.keep_practice_guard(now);
    // A position this order closed takes its exits along, so the next one
    // does not begin with them.
    state.follow_exits(now);
    let mut warnings = std::mem::take(&mut ready.warnings);
    if !answer.status.is_success() {
        warnings.one_percent = None;
    } else if !ready.exit {
        add_day_limits(state, services, &ready.order, &mut warnings);
    }
    with_warnings(answer, warnings)
}

/// `POST /api/v1/orders/pair`: a share bought and its future sold, or both
/// closed again, as one Practice order. Each leg passes every check of an
/// order of its own; then the book takes both or neither. No broker offers
/// that, so there is none in Live.
fn pair(state: &mut Held<'_>, services: &Services, request: &Request) -> Response {
    match order_mode(services.verifier.as_ref(), request) {
        Ok((Mode::Practice, _)) => {}
        Ok((Mode::Live, _)) => {
            return Response::coded(
                StatusCode::FORBIDDEN,
                "pair_practice_only",
                "Not placed. Both orders at once is for Practice only. A broker can fill one and not the other.",
            );
        }
        Err(refused) => return refused,
    }
    let body = request.json_object();
    let legs: Option<[OrderBody; 2]> = body
        .get("legs")
        .and_then(Value::as_array)
        .and_then(|legs| {
            let read = |leg: &Value| OrderBody::read(leg.as_object()?).ok();
            let legs: Option<Vec<OrderBody>> = legs.iter().take(3).map(read).collect();
            legs?.try_into().ok()
        })
        .filter(is_pair);
    let Some([first, second]) = legs else {
        return Response::coded(
            StatusCode::BAD_REQUEST,
            "pair_invalid",
            "Not placed. A pair is a share for delivery and its own future carried forward, as many units of each at MARKET, one bought and one sold.",
        );
    };
    let trader = trader(request);
    let first = match practice_admit(state, services, first, trader, Beside::Nothing) {
        Ok(first) => first,
        Err(refused) => return of_leg(0, refused),
    };
    let second = match practice_admit(
        state,
        services,
        second,
        trader,
        Beside::Blocks(first.blocks),
    ) {
        Ok(second) => second,
        Err(refused) => return of_leg(1, refused),
    };
    place_both(state, services, [first, second], trader)
}

/// `refused` with the leg it is about.
pub(crate) fn of_leg(leg: usize, mut refused: Response) -> Response {
    refused.body["leg"] = Value::from(leg);
    refused
}

/// Has the book take both admitted legs or neither.
pub(crate) fn place_both(
    state: &mut Held<'_>,
    services: &Services,
    mut legs: [Ready; 2],
    trader: Trader,
) -> Response {
    let answers = state.practice.place_pair(
        &legs,
        trader,
        services.market.as_ref(),
        services.clock.now(),
    );
    match answers {
        Ok(answers) => {
            let mut orders = Vec::new();
            for (ready, answer) in legs.iter_mut().zip(answers) {
                // One side covers the other's move.
                ready.warnings.one_percent = None;
                orders.push(practice_done(state, services, ready, answer).body);
            }
            Response::new(
                StatusCode::OK,
                json!({"status": "success", "orders": orders}),
            )
        }
        Err((leg, refused)) => {
            let _ = state.keep_practice_guard(services.clock.now());
            of_leg(leg, refused)
        }
    }
}

/// Whether `legs` are a share for delivery and its own future carried
/// forward, the same units of each at MARKET, on opposite sides.
fn is_pair(legs: &[OrderBody; 2]) -> bool {
    let share = |leg: &OrderBody| {
        matches!(leg.exchange.as_str(), "NSE" | "BSE") && leg.product == Product::Cnc
    };
    let future_of = |leg: &OrderBody| {
        let future = matches!(leg.exchange.as_str(), "NFO" | "BFO")
            && leg.product == Product::Nrml
            && parse_option_symbol(&leg.symbol).is_none()
            && contract_underlying(&leg.symbol) == Ok(ContractUnderlying::Stock);
        future.then(|| underlying_name(&leg.symbol)).flatten()
    };
    let [first, second] = legs;
    let (held, future) = if share(first) {
        (first, second)
    } else {
        (second, first)
    };
    share(held)
        && future_of(future).is_some_and(|name| name == held.symbol)
        && first.side != second.side
        && first.quantity == second.quantity
        && legs.iter().all(|leg| leg.order_type == OrderType::Market)
}

/// A Practice order that passed its checks, for the book.
pub struct Ready {
    /// The order.
    pub order: OrderBody,
    /// Whether the book proves it an exit.
    pub exit: bool,
    /// Whether the decision model let it in as an entry.
    pub admitted: bool,
    /// The broker's margin for each unit it opens, for a contract sold first
    /// or a future.
    pub unit_margin: Option<Decimal>,
    /// The margin it blocks once placed.
    blocks: Decimal,
    warnings: Warnings,
}

impl Ready {
    /// An order that passed its checks with nothing to warn about.
    #[must_use]
    pub fn new(order: OrderBody, exit: bool, admitted: bool, unit_margin: Option<Decimal>) -> Self {
        Self {
            order,
            exit,
            admitted,
            unit_margin,
            blocks: Decimal::ZERO,
            warnings: Warnings::default(),
        }
    }
}

/// What goes with a Practice order while its limits are checked.
#[derive(Clone, Copy)]
pub(crate) enum Beside<'a> {
    /// Nothing.
    Nothing,
    /// An order that blocks this much margin.
    Blocks(Decimal),
    /// An order that closes what it replaces, done first.
    After(&'a Ready),
}

/// The checks on a Practice order: order rules, Practice's own order budget,
/// the quantity admission, the decision model (an exit the book proves skips
/// it), then the layers, with what is placed `beside` it. The state is let go while the model is asked.
pub(crate) fn practice_admit(
    state: &mut Held<'_>,
    services: &Services,
    mut order: OrderBody,
    trader: Trader,
    beside: Beside<'_>,
) -> Result<Ready, Response> {
    let now = services.clock.now();
    if let Some(refused) = rule_refusal(&order, "practice", now.date(), minutes_of(now)) {
        return Err(refused);
    }
    if let Some(refused) = crypto::leverage_refusal(&order) {
        return Err(refused);
    }
    order.instrument = priced_by(
        services.contracts.as_ref(),
        &order.exchange,
        &order.symbol,
        order.instrument.take(),
        now,
    );
    let exchange = (!order.exchange.is_empty()).then_some(order.exchange.as_str());
    state
        .practice
        .spend_rate(exchange, "place", services.clock.monotonic())?;
    let mut request = PlaceRequest {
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
        unit_margin: None,
        trader,
    };
    state.practice.sync(now)?;
    // No larger than what is open, it is an exit, whatever else rests to
    // close it: it is cut to what is left when it fills, and never opens.
    if state.practice.book.reduces(&request) {
        order.exit_only = true;
        request.exit_only = true;
    }
    let sizing = sizing(state, services, &order, trader, true, true);
    if let Some(refused) =
        quantity_refusal(&order, sizing, || state.practice.book.is_exit(&request))
    {
        return Err(refused);
    }
    if let Some(refused) = price_step_refusal(&order, step(services, &order), || order.exit_only) {
        return Err(refused);
    }
    let closes = state.practice.book.config.square_off_time(&order.exchange);
    if !state.practice.book.is_exit(&request)
        && let Some(refused) = commodity_refusal(&order, services.market.as_ref(), now, closes)
    {
        return Err(refused);
    }
    let perpetual = if order.exchange == CRYPTO {
        Some(crypto::ready(state, services, &order)?)
    } else {
        None
    };
    // Asked for first, so the price is waited for while the rest goes on.
    let waited = first_price(state, services, &order);
    let units = state.practice.book.margin_units(&request);
    // No broker says whether it counts a commodity or a currency in lots or in units, so
    // none is asked: a future blocks FlintTrade's own estimate, below, once
    // it has a price.
    let commodity = in_tables(&order.exchange);
    let unit_margin = if units == 0 || commodity {
        None
    } else if let Some(perpetual) = &perpetual {
        crypto::margin(&order, perpetual)
    } else {
        let opening = order.instrument.clone().map(|instrument| Opening {
            instrument,
            side: order.side,
            units,
            product: order.product,
            price: (order.order_type != OrderType::Market && order.price > Decimal::ZERO)
                .then_some(order.price),
        });
        opening.and_then(|opening| {
            state.unlocked(|| margins::per_unit(services.margins.as_ref(), &opening))
        })
    };
    if units > 0
        && commodity
        && order.side == Side::Sell
        && parse_option_symbol(&order.symbol).is_some()
    {
        return Err(Response::coded(
            StatusCode::BAD_REQUEST,
            "practice_commodity_option_sale",
            "Not placed. FlintTrade can't work out the margin for selling a commodity or currency option first. You can buy one, or trade the future.",
        ));
    }
    if units > 0 && unit_margin.is_none() && order.side == Side::Sell && !commodity {
        return Err(Response::coded(
            StatusCode::SERVICE_UNAVAILABLE,
            "practice_margin_unavailable",
            "Not placed. Upstox's margin for selling this first could not be read. Check that Upstox is signed in, then try again.",
        ));
    }
    let mut warnings = Warnings::default();
    let admitted = !state.practice.book.is_exit(&request);
    if admitted {
        let proposal = order.proposal(Mode::Practice, trader);
        warnings.model =
            state.unlocked(|| decision_check(services.decision.as_ref(), &proposal))?;
    }
    if let Some(until) = waited {
        while !state
            .practice
            .has_market_price(&order, services.clock.now())
            && Instant::now() < until
        {
            state.unlocked(|| std::thread::sleep(PRICE_LOOK));
        }
    }
    // The book and the time may have moved while the model was asked.
    let now = services.clock.now();
    state.practice.sync(now)?;
    let exit = state.practice.book.is_exit(&request);
    let unit_margin = if commodity && units > 0 {
        commodity_margin(state, &order)
    } else {
        unit_margin
    };
    let mut blocks = Decimal::ZERO;
    if admitted && !exit {
        let mut request = PlaceRequest {
            unit_margin,
            ..request
        };
        if order.order_type == OrderType::Market {
            request.price = state
                .practice
                .ticks
                .last(&order.exchange, &order.symbol)
                .unwrap_or_default();
        }
        blocks = state.practice.book.margin_for(&request).unwrap_or_default();
        let after = match beside {
            Beside::After(first) => {
                let market = services.market.as_ref();
                let after = state.practice.after(first, trader, market, now);
                Some(after.map_err(|refused| of_leg(0, refused))?)
            }
            Beside::Nothing | Beside::Blocks(_) => None,
        };
        let held = after.as_ref().unwrap_or(&state.practice.book);
        let mut used = held.capital.used_margin + blocks;
        if let Beside::Blocks(more) = beside {
            used += more;
        }
        if let Some(refused) =
            practice_limits(state, services, &order, trader, used, now, after.as_ref())
        {
            return Err(refused);
        }
        warnings.one_percent = practice_move_warning(state, &order, now);
    }
    Ok(Ready {
        order,
        exit,
        admitted,
        unit_margin,
        blocks,
        warnings,
    })
}

/// What each price unit of a commodity or currency future blocks: FlintTrade's estimate
/// of a broker's margin, on the order's price or the latest one. `None` with
/// neither, and for an option, which is bought at its whole price.
fn commodity_margin(state: &State, order: &OrderBody) -> Option<Decimal> {
    let contract = Dated::read(&order.exchange, &order.symbol)?;
    if parse_option_symbol(&order.symbol).is_some() {
        return None;
    }
    let latest = || state.practice.ticks.last(&order.exchange, &order.symbol);
    let price = match order.order_type {
        OrderType::Market => latest(),
        _ => [order.price, order.trigger_price]
            .into_iter()
            .find(|price| *price > Decimal::ZERO)
            .or_else(latest),
    }?;
    contract.commodity.unit_margin(price)
}

/// The five layers on a Practice order that is not an exit, with `used`
/// margin blocked once it is placed. They are the ones Live runs; the book's
/// own overtrading guard follows them. `after` is the account as an order
/// placed with it leaves it, when one is.
fn practice_limits(
    state: &mut State,
    services: &Services,
    order: &OrderBody,
    trader: Trader,
    used: Decimal,
    now: IstDateTime,
    after: Option<&PracticeBook>,
) -> Option<Response> {
    if let Some(refused) = journal_block(state, services, PRACTICE_ACCOUNT) {
        return Some(refused);
    }
    if let Err(refused) = state.limits_ready(now) {
        return Some(refused);
    }
    let loss = state.practice_loss(now, trader);
    let book = after.unwrap_or(&state.practice.book);
    let inputs = LiveInputs {
        rupees: true,
        ltp: state.practice.ticks.fresh(
            &order.exchange,
            &order.symbol,
            now,
            MARKET_TICK_MAX_AGE_SECONDS,
        ),
        positions: book
            .positions
            .iter()
            .filter(|held| held.net_qty != 0)
            .map(|held| LivePosition {
                symbol: held.symbol.clone(),
                exchange: held.exchange.clone(),
                product: held.product.code().to_owned(),
                quantity: held.net_qty.to_string(),
            })
            .collect(),
        waiting: 0,
        used_margin: used,
        total_balance: book.capital.current,
        net_delta: 0.0,
        net_vega: 0.0,
        daily_pnl: Some(loss.pnl),
        starting_capital: Some(loss.opening),
        carried: Vec::new(),
        fills: Vec::new(),
        calendar: Calendar::default(),
        expiry_calendar: None,
    };
    let day = (loss.stored, loss.unsaved);
    // Practice takes an order at any hour, to rest for the next session.
    let config = SafetyConfig {
        check_market_hours: false,
        ..state.safety_for(trader)
    };
    let (refused, effect) = safety_refusal(
        &config,
        &state.kill.switch,
        &mut state.live_guards,
        (PRACTICE_ACCOUNT, trader),
        order,
        &inputs,
        &day,
        false,
        now,
        Check::Layers,
    );
    let kept = state.keep_check(
        (PRACTICE_ACCOUNT, trader),
        now.date(),
        effect,
        &day.0,
        &inputs,
    );
    refused.or_else(|| (!kept).then(state_unavailable))
}

/// The warning about a 1% move for a Practice entry.
fn practice_move_warning(state: &mut State, order: &OrderBody, now: IstDateTime) -> Option<String> {
    let opening = state.practice.book.day(now.date()).opening;
    let ((Some(step), _) | (None, Some(step))) = loss_steps(state.remembered.limits(), opening)
    else {
        return None;
    };
    let ticks = &state.practice.ticks;
    let held = state
        .practice
        .book
        .positions
        .iter()
        .filter(|held| held.net_qty != 0)
        .map(|held| Leg {
            symbol: &held.symbol,
            units: held.net_qty,
            price: ticks
                .last(&held.exchange, &held.symbol)
                .or(held.last_mark)
                .unwrap_or(held.avg_price),
            delta: ticks.delta(&held.exchange, &held.symbol),
        })
        .collect();
    one_percent_warning(held, order_leg(state, order), step)
}

/// `order` as the position it would add, at the last price the feed gave, or
/// its own.
fn order_leg<'a>(state: &State, order: &'a OrderBody) -> Leg<'a> {
    let ticks = &state.practice.ticks;
    Leg {
        symbol: &order.symbol,
        units: match order.side {
            Side::Buy => order.quantity,
            Side::Sell => -order.quantity,
        },
        price: ticks
            .last(&order.exchange, &order.symbol)
            .or(order.last_price)
            .unwrap_or(if order.price.is_zero() {
                order.trigger_price
            } else {
                order.price
            }),
        delta: ticks.delta(&order.exchange, &order.symbol),
    }
}

/// Asks for the prices of a market order's contract when it has none to fill
/// at, and of a limit's in market hours, which may already be met; until when
/// to wait for the first, or `None` for no wait. A limit that names no
/// instrument has no prices to ask for.
fn first_price(state: &mut Held<'_>, services: &Services, order: &OrderBody) -> Option<Instant> {
    let now = services.clock.now();
    let wanted = match order.order_type {
        OrderType::Market => true,
        OrderType::Limit => {
            order.instrument.is_some()
                && services
                    .market
                    .session_open(&order.exchange, &order.symbol, now)
        }
        _ => false,
    };
    if !wanted || state.practice.has_market_price(order, now) {
        return None;
    }
    // Not while the state is held: the feed may answer with a price at once.
    state
        .unlocked(|| {
            services
                .feed
                .subscribe(&order.exchange, &order.symbol, order.instrument.as_deref())
        })
        .then(|| Instant::now() + FIRST_PRICE_WAIT)
}

/// Whether `selector` names an Upstox account, whose own intraday list then
/// applies.
fn upstox(selector: &str) -> bool {
    selector.split(':').next() == Some("upstox")
}

/// What `order`'s quantity is checked against now. `upstox` is whether
/// Upstox's intraday list applies: on its own accounts, and in Practice,
/// which follows Upstox.
fn sizing(
    state: &State,
    services: &Services,
    order: &OrderBody,
    trader: Trader,
    adds: bool,
    upstox: bool,
) -> Sizing {
    let now = services.clock.now();
    Sizing {
        terms: services
            .contracts
            .terms(&order.exchange, &order.symbol, now),
        limits: state.lots,
        trader,
        adds,
        banned: contract_underlying(&order.symbol) == Ok(ContractUnderlying::Stock)
            && underlying_name(&order.symbol)
                .is_some_and(|name| services.contracts.banned(&name, now)),
        no_intraday: upstox
            && order.product == Product::Mis
            && services
                .contracts
                .no_intraday(&order.exchange, &order.symbol, now),
        delivery_only: order.product == Product::Mis
            && measures(services, order).is_some_and(|share| share.delivery_only),
    }
}

/// A Live order that passed its checks, with its account's turn to write.
pub struct Admitted<'s> {
    /// What it is warned about.
    pub warnings: Warnings,
    /// The contract's last price the checks used.
    pub last: Option<Decimal>,
    /// The account proved that it only closes a position.
    exit: bool,
    _turn: Turn<'s>,
}

impl Admitted<'_> {
    /// Ends the order's turn on its account; what it is warned about.
    pub(crate) fn finish(self) -> Warnings {
        self.warnings
    }
}

/// A change to a resting Live order that passed its checks.
struct Change<'s> {
    current: OpenOrder,
    to: OrderBody,
    risk_increasing: bool,
    admitted: Admitted<'s>,
}

/// The surveillance measures on `order`'s share: NSE's own list, for its
/// shares only.
fn measures(services: &Services, order: &OrderBody) -> Option<Measures> {
    (order.exchange == "NSE")
        .then(|| services.day_limits.measures(&order.symbol))
        .flatten()
}

/// Adds to `warnings` what the exchange limits today for an entry that has
/// gone. The state is let go meanwhile.
pub(crate) fn add_day_limits(
    state: &mut Held<'_>,
    services: &Services,
    order: &OrderBody,
    warnings: &mut Warnings,
) {
    warnings.surveillance =
        measures(services, order).and_then(|share| surveillance_warning(order, &share));
    let now = services.clock.now();
    warnings.delivery = delivery_warning(order, services.market.as_ref(), now.date());
    if order.prices().next().is_none() {
        return;
    }
    if let Some(key) = services.contracts.key(&order.exchange, &order.symbol, now) {
        warnings.price_range = state
            .unlocked(|| services.day_limits.range(&key))
            .and_then(|range| range_warning(order, range));
    }
}

/// The step in rupees that prices of `order`'s contract move in now.
pub(crate) fn step(services: &Services, order: &OrderBody) -> Option<Decimal> {
    let now = services.clock.now();
    services
        .contracts
        .price_step(&order.exchange, &order.symbol, now)
}

/// Whether the account's own positions and resting orders prove `order` only
/// reduces a position. `replaces` is the resting order it takes the place of.
/// An unreadable account proves nothing.
pub(crate) fn reduces_live(
    services: &Services,
    selector: &str,
    order: &OrderBody,
    replaces: Option<&str>,
) -> bool {
    let (Some(positions), Some(mut resting)) = (
        services.live.positions(selector),
        services.live.open_orders(selector),
    ) else {
        return false;
    };
    resting.retain(|other| Some(other.order_id.as_str()) != replaces);
    reduces(order, &positions, &resting)
}

/// How many more positions the account's resting orders would open, without
/// the one that is replaced; `None` when they can't be read.
fn waiting_live(
    services: &Services,
    selector: &str,
    inputs: &LiveInputs,
    replaces: Option<&str>,
) -> Result<usize, Unread> {
    let resting = services.live.open_orders(selector);
    let mut resting = resting.ok_or(Unread::Orders)?;
    resting.retain(|other| Some(other.order_id.as_str()) != replaces);
    Ok(opened_by(&resting, &inputs.positions))
}

/// The checks on a Practice modify: a new quantity's size, then, when any
/// of the order would still open a position, the five layers on it as it
/// would rest. A modify that only takes units off skips them. Answers
/// the order as it would rest when it still opens a position; what does not
/// read is the book's to refuse.
fn practice_modify_check(
    state: &mut State,
    services: &Services,
    body: &Body,
    trader: Trader,
    now: IstDateTime,
) -> Result<Option<OrderBody>, Response> {
    let Some(held) = state.practice.named(body).cloned() else {
        return Ok(None);
    };
    let Ok(held_quantity) = i64::try_from(held.quantity) else {
        return Ok(None);
    };
    let given = |key: &str| body.get(key).filter(|value| !value.is_null());
    let quantity = match given("quantity") {
        Some(value) => quantity_of(Some(value)),
        None => Ok(held_quantity),
    };
    let price = given("price").map_or(Ok(held.price), |value| price_of(Some(value), "price"));
    let trigger = given("trigger_price").map_or(Ok(held.trigger_price), |value| {
        price_of(Some(value), "trigger_price")
    });
    let named = given("order_type").or_else(|| given("pricetype")).is_some();
    let order_type = if named {
        order_type_of(body)
    } else {
        Ok(held.order_type)
    };
    let (Ok(quantity), Ok(price), Ok(trigger_price), Ok(order_type)) =
        (quantity, price, trigger, order_type)
    else {
        return Ok(None);
    };
    let order = OrderBody {
        symbol: held.symbol.clone(),
        exchange: held.exchange.clone(),
        side: held.side,
        quantity,
        product: held.product,
        order_type,
        price,
        trigger_price,
        validity: None,
        last_price: None,
        strategy: String::new(),
        exit_only: held.exit_only,
        instrument: None,
        note: String::new(),
        leverage: None,
        part: None,
    };
    if quantity != held_quantity
        && let Some(refused) =
            practice_resize_refusal(state, services, &order, held_quantity, trader)
    {
        return Err(refused);
    }
    let same =
        (price, trigger_price, order_type) == (held.price, held.trigger_price, held.order_type);
    if quantity <= held_quantity && same {
        return Ok(None);
    }
    if !same
        && let Some(refused) =
            price_step_refusal(&order, step(services, &order), || order.exit_only)
    {
        return Err(refused);
    }
    let units = u64::try_from(quantity).unwrap_or(0);
    let margin_price = if price > Decimal::ZERO {
        price
    } else {
        trigger_price
    };
    let Some(used) = state
        .practice
        .book
        .margin_after_change(held.id, units, margin_price)
    else {
        return Ok(None);
    };
    match practice_limits(state, services, &order, trader, used, now, None) {
        Some(refused) => Err(refused),
        None => Ok(Some(order)),
    }
}

/// `modify` in Practice: the checks, the change, then the warning about a 1%
/// move with the order as it now rests.
fn practice_modify(
    state: &mut State,
    services: &Services,
    body: &Body,
    trader: Trader,
    now: IstDateTime,
) -> Response {
    let order = match practice_modify_check(state, services, body, trader, now) {
        Ok(order) => order,
        Err(refused) => return refused,
    };
    let answer = state.practice.modify(body, now);
    let warnings = Warnings {
        one_percent: order
            .filter(|_| answer.status.is_success())
            .and_then(|order| practice_move_warning(state, &order, now)),
        ..Warnings::default()
    };
    with_warnings(answer, warnings)
}

/// The size checks on a Practice order whose quantity changes from
/// `held_quantity`. Added units that only close more of the position are an
/// exit's.
fn practice_resize_refusal(
    state: &State,
    services: &Services,
    order: &OrderBody,
    held_quantity: i64,
    trader: Trader,
) -> Option<Response> {
    let quantity = order.quantity;
    let added = PlaceRequest {
        symbol: order.symbol.clone(),
        exchange: order.exchange.clone(),
        side: order.side,
        quantity: quantity - held_quantity,
        price: order.price,
        product: order.product,
        order_type: order.order_type,
        trigger_price: order.trigger_price,
        strategy: String::new(),
        price_source: None,
        exit_only: order.exit_only,
        fill_price: None,
        unit_margin: None,
        trader,
    };
    let sizing = sizing(
        state,
        services,
        order,
        trader,
        quantity > held_quantity,
        true,
    );
    quantity_refusal(order, sizing, || state.practice.book.is_exit(&added))
}

/// A Live place's admission, then the sender: the PIN unlock, the target,
/// the order rules, the quantity admission, the account reads, the decision
/// model, then the five layers and the account's overtrading guard.
pub fn live_place(
    state: &mut Held<'_>,
    services: &Services,
    body: &Body,
    session: &Session,
    route_broker: Option<&str>,
    trader: Trader,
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
    match admit_live(
        state,
        services,
        &selector,
        &order,
        Check::Entry,
        trader,
        None,
    ) {
        Ok(admitted) => {
            let by = identity(session, trader);
            send_place(state, services, &selector, &by, &order, admitted)
        }
        Err(refused) => refused,
    }
}

/// Why no new Live order may go at all just now, for a reason that is not
/// about the order. Asked only of an order that is not proven to close a
/// position or to make a resting one smaller: those always go.
fn new_order_hold(state: &mut State, services: &Services, selector: &str) -> Option<Response> {
    let held = |status, code, message: &str| Some(Response::coded(status, code, message));
    if let Some(ahead) = services.clock_check.ahead().filter(|a| clock::holds(*a)) {
        let message = format!(
            "This computer's clock is {}, so new Live orders are on hold. Turn on automatic time \
             in the computer's settings, then try again. You can still close positions.",
            clock::gap(ahead)
        );
        return held(StatusCode::SERVICE_UNAVAILABLE, "clock_wrong", &message);
    }
    let broker = selector.split(':').next().unwrap_or_default();
    if let Some(why) = services.makers_hold.why(broker) {
        return held(
            StatusCode::SERVICE_UNAVAILABLE,
            "held_by_safety_notice",
            &why,
        );
    }
    let now = services.clock.now();
    if let Err(refused) = state.limits_ready(now) {
        return Some(refused);
    }
    if state.remembered.is_paused(selector) {
        return held(
            StatusCode::FORBIDDEN,
            "account_paused",
            "You paused this account, so it takes no new Live orders. Let them in again in \
             Settings, Risk and safety. You can still close positions.",
        );
    }
    let together = services.live.together();
    if state.remembered.lost_together(together, now.date()) {
        return held(
            StatusCode::FORBIDDEN,
            "loss_all_accounts",
            "Your Live accounts together have lost the amount you set for a day, so new Live \
             orders are on hold until tomorrow. You can still close positions.",
        );
    }
    None
}

/// The admission one Live leg runs: `Ok` when it passed every check, with
/// the decision model's warning, if any. An order the account proves only
/// reduces a position skips the model, and so does a bracket's exit leg
/// ([`Check::BracketExit`]): the note is about its entry. The state is let go while the model is
/// asked, and the account is read again after, so the layers check it as it
/// is then. That last look is on the account's turn, which the answer keeps
/// until the order has gone. `replaces` is the resting order this one takes the place of, with
/// its id: it closes nothing more by itself, and gives its margin back.
///
/// # Errors
///
/// The first refusal.
pub fn admit_live<'s>(
    state: &mut Held<'_>,
    services: &'s Services,
    selector: &str,
    order: &OrderBody,
    check: Check,
    trader: Trader,
    replaces: Option<(&str, &OrderBody)>,
) -> Result<Admitted<'s>, Response> {
    let replaced = replaces.map(|(id, _)| id);
    let now = services.clock.now();
    let broker = selector.split(':').next().unwrap_or_default();
    if let Some(refused) = rule_refusal(order, broker, now.date(), minutes_of(now)) {
        return Err(refused);
    }
    let sizing = sizing(state, services, order, trader, true, upstox(selector));
    let exit = state.unlocked(|| {
        let reduces = || reduces_live(services, selector, order, replaced);
        if let Some(refused) = quantity_refusal(order, sizing, reduces)
            .or_else(|| price_step_refusal(order, step(services, order), reduces))
        {
            return Err(refused);
        }
        services
            .live
            .safety_inputs(selector, order)
            .map_err(unread)?;
        Ok(reduces_live(services, selector, order, replaced))
    })?;
    if !exit && let Some(refused) = new_order_hold(state, services, selector) {
        return Err(refused);
    }
    // A person's exit goes on after a stop, but doesn't wait for its turn while
    // everything is being closed.
    let persons_exit = exit && trader == Trader::User;
    if persons_exit && let Some(refused) = kill_block(state, services, selector, true) {
        return Err(refused);
    }
    let model = if exit || check != Check::Entry {
        None
    } else {
        let proposal = order.proposal(Mode::Live, trader);
        state.unlocked(|| decision_check(services.decision.as_ref(), &proposal))?
    };
    let mut warnings = Warnings {
        model,
        ..Warnings::default()
    };
    let turn = turn(state, services, selector)?;
    let inputs = state.unlocked(|| {
        let mut inputs = services.live.safety_inputs(selector, order)?;
        if !exit && check == Check::Entry {
            // The margin in use once this order is in, not before it.
            let needed = |order| {
                let margin = services.live.required_margin(selector, order);
                margin.ok_or(Unread::Margin)
            };
            let margin = needed(order)?;
            let back = replaces.map_or(Ok(Decimal::ZERO), |(_, held)| needed(held))?;
            inputs.used_margin += (margin - back).max(Decimal::ZERO);
        }
        if !exit {
            inputs.waiting = waiting_live(services, selector, &inputs, replaced)?;
        }
        // The position may have closed since: this is no longer an exit.
        Ok((!exit || reduces_live(services, selector, order, replaced)).then_some(inputs))
    });
    let Some(inputs) = inputs.map_err(unread)? else {
        return Err(state_unavailable());
    };
    let now = services.clock.now();
    let state: &mut State = state;
    let blocked = if persons_exit {
        kill_block(state, services, selector, true)
    } else {
        journal_block(state, services, selector)
    };
    if let Some(refused) = blocked {
        return Err(refused);
    }
    if !exit {
        state.limits_ready(now)?;
    }
    let account = (selector, trader);
    if let Some(refused) = live_layers(state, account, order, &inputs, exit, now, check) {
        return Err(refused);
    }
    // The warning is in rupees, and counts a unit as one share.
    if !exit && check == Check::Entry && inputs.rupees {
        let opening = inputs.starting_capital.unwrap_or_default();
        let steps = loss_steps(state.remembered.limits(), opening);
        let ticks = &state.practice.ticks;
        let held = inputs
            .positions
            .iter()
            .map(|held| Leg {
                symbol: &held.symbol,
                units: held.quantity.trim().parse().unwrap_or_default(),
                price: ticks.last(&held.exchange, &held.symbol).unwrap_or_default(),
                delta: ticks.delta(&held.exchange, &held.symbol),
            })
            .collect();
        warnings.one_percent = match steps {
            (Some(step), _) | (None, Some(step)) => {
                one_percent_warning(held, order_leg(state, order), step)
            }
            (None, None) => None,
        };
    }
    Ok(Admitted {
        warnings,
        last: inputs.ltp,
        exit,
        _turn: turn,
    })
}

/// The five layers (and the guard, for an entry) on one Live order, with
/// what they ask to be kept saved before the answer. An entry whose day or
/// guard could not be saved is refused.
fn live_layers(
    state: &mut State,
    (selector, trader): (&str, Trader),
    order: &OrderBody,
    inputs: &LiveInputs,
    exit: bool,
    now: IstDateTime,
    check: Check,
) -> Option<Response> {
    let today = now.date();
    let day = state.remembered.day_for((selector, trader), today);
    if !exit
        && check == Check::Entry
        && let Ok(guard) = state.live_guards.guard(selector)
    {
        // A quantity that doesn't read leaves its contract out.
        let held: Vec<Net<'_>> = inputs
            .positions
            .iter()
            .map(|held| Net {
                exchange: &held.exchange,
                symbol: &held.symbol,
                product: &held.product,
                quantity: held.quantity.trim().parse().unwrap_or(i64::MAX),
            })
            .collect();
        guard.follow_results(&closed_results(&inputs.carried, &inputs.fills, &held));
    }
    // A stop is for new orders: a person can still close a position.
    let off = KillSwitch::new();
    let kill = if exit && trader == Trader::User {
        &off
    } else {
        &state.kill.switch
    };
    let mut safety = state.safety_on(trader, inputs.rupees);
    if check == Check::BracketExit && order.order_type == OrderType::StopLimit {
        safety.price_deviation_pct = f64::INFINITY;
    }
    let (refused, effect) = safety_refusal(
        &safety,
        kill,
        &mut state.live_guards,
        (selector, trader),
        order,
        inputs,
        &day,
        exit,
        now,
        check,
    );
    if exit {
        return refused;
    }
    let mut kept = state.keep_check((selector, trader), today, effect, &day.0, inputs);
    if check == Check::Entry
        && let Some(guard) = state.live_guards.get(selector)
    {
        kept &= state.remembered.keep_guard(selector, guard, now);
    }
    refused.or_else(|| (!kept).then(state_unavailable))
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
        "place" => live_place(
            state,
            services,
            &body,
            &session,
            Some(broker),
            trader(request),
        ),
        _ => {
            let selector = match live_target(&body, Some(broker)) {
                Ok(selector) => selector,
                Err(refused) => return refused,
            };
            let trader = trader(request);
            let by = identity(&session, trader);
            if action == "modify" {
                live_modify(state, services, &body, &selector, trader, &by)
            } else {
                live_cancel(state, services, &body, &selector, &by)
            }
        }
    }
}

/// `modify`, `cancel` or `cancel-all` in Practice.
fn practice_change(
    state: &mut State,
    services: &Services,
    body: &Body,
    action: &str,
    trader: Trader,
) -> Response {
    let now = services.clock.now();
    if action != "cancel-all" {
        if let Err(refused) = state.practice.sync(now) {
            return refused;
        }
        let exchange = state.practice.exchange_of(body);
        if let Err(refused) =
            state
                .practice
                .spend_rate(exchange.as_deref(), action, services.clock.monotonic())
        {
            return refused;
        }
    }
    match action {
        "modify" => practice_modify(state, services, body, trader, now),
        "cancel" => state.practice.cancel(body, now),
        _ => state.practice.cancel_all(now),
    }
}

/// `POST /api/v1/orders/modify|cancel|cancel-all`.
fn dispatch(
    state: &mut Held<'_>,
    services: &Services,
    request: &Request,
    action: &str,
) -> Response {
    let (mode, session) = match order_mode(services.verifier.as_ref(), request) {
        Ok(found) => found,
        Err(refused) => return refused,
    };
    let body = request.json_object();
    if mode == Mode::Practice {
        return practice_change(state, services, &body, action, trader(request));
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
    let trader = trader(request);
    let by = identity(&session, trader);
    match action {
        "modify" => live_modify(state, services, &body, &selector, trader, &by),
        "cancel" => live_cancel(state, services, &body, &selector, &by),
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
            let person = trader == Trader::User;
            if let Some(refused) = kill_block(state, services, &selector, person) {
                return refused;
            }
            let _turn = match turn(state, services, &selector) {
                Ok(turn) => turn,
                Err(refused) => return refused,
            };
            send(state, services, &selector, &by, true, |orders, write| {
                orders.cancel_all(write)
            })
        }
    }
}

/// `POST /api/v1/orders/unclear|settle|brackets`: a Live account's orders with
/// no clear answer, a person's word on what became of one, and the brackets
/// not done yet. None sends anything, so the kill switch stops none.
fn unclear(state: &mut Held<'_>, services: &Services, request: &Request, action: &str) -> Response {
    let (mode, session) = match order_mode(services.verifier.as_ref(), request) {
        Ok(found) => found,
        Err(refused) => return refused,
    };
    if mode == Mode::Practice {
        return Response::coded(
            StatusCode::CONFLICT,
            "live_only",
            "Practice orders always get a clear answer. Switch to Live to see a Live account's.",
        );
    }
    if !session.live_unlocked() {
        return Response::error(
            StatusCode::FORBIDDEN,
            "Live mode not unlocked. Verify PIN first",
        );
    }
    let trader = trader(request);
    if trader != Trader::User {
        return Response::coded(
            StatusCode::FORBIDDEN,
            "person_only",
            "Only a person can say what became of an order.",
        );
    }
    let body = request.json_object();
    let selector = match live_target(&body, None) {
        Ok(selector) => selector,
        Err(refused) => return refused,
    };
    let by = identity(&session, trader);
    if action == "brackets" {
        return send(state, services, &selector, &by, true, |orders, write| {
            orders.brackets(write)
        });
    }
    if action == "unclear" {
        return send(state, services, &selector, &by, true, |orders, write| {
            orders.unclear(write)
        });
    }
    let Some(said) = settle_of(&body) else {
        return Response::error(
            StatusCode::BAD_REQUEST,
            "id, seen and found are required; found is null when it was none of them",
        );
    };
    let _turn = match turn(state, services, &selector) {
        Ok(turn) => turn,
        Err(refused) => return refused,
    };
    send(state, services, &selector, &by, true, |orders, write| {
        orders.settle(write, &said)
    })
}

/// What a body says became of an order; `None` when any part is not said.
fn settle_of(body: &Body) -> Option<Settle> {
    let text = |value: &Value| value.as_str().map(str::to_owned);
    Some(Settle {
        id: text(body.get("id")?)?,
        seen: body
            .get("seen")?
            .as_array()?
            .iter()
            .map(text)
            .collect::<Option<_>>()?,
        found: match body.get("found")? {
            Value::Null => None,
            found => Some(text(found)?),
        },
    })
}

/// HTTP 503 when the emergency journal cannot be read: nothing can then say
/// whether Layer 5 is latched. A latch found there is taken over here.
fn journal_block(state: &mut State, services: &Services, selector: &str) -> Option<Response> {
    let journal = services.journal.as_ref();
    match state.kill.admit(journal, selector) {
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

/// HTTP 403 while Layer 5 is latched, here or in the emergency journal. A
/// person's cancel or exit (`reduces`) goes on, unless the accounts are being
/// closed at that moment (HTTP 409).
pub(crate) fn kill_block(
    state: &mut State,
    services: &Services,
    selector: &str,
    reduces: bool,
) -> Option<Response> {
    if let Some(refused) = journal_block(state, services, selector) {
        return Some(refused);
    }
    if reduces {
        return state.kill.closing_live().then(|| {
            Response::coded(
                StatusCode::CONFLICT,
                "kill_switch_closing",
                "Not sent. FlintTrade is closing everything now. Check Orders and Positions when it has finished.",
            )
        });
    }
    let result = state.kill.switch.validate();
    result.refusal.map(|refusal| {
        Response::new(
            StatusCode::FORBIDDEN,
            serde_json::json!({
                "status": "error",
                "code": refusal.code(),
                "layer": refusal.layer().code(),
                "message": format!("Not sent. {}", words::safety_words(&refusal)),
            }),
        )
    })
}

pub(crate) fn order_id_text(body: &Body) -> Option<String> {
    ["order_id", "orderid"]
        .iter()
        .find_map(|key| match body.get(*key) {
            Some(Value::String(text)) if !text.trim().is_empty() => Some(text.trim().to_owned()),
            Some(Value::Number(number)) => Some(number.to_string()),
            _ => None,
        })
}

/// A Live cancel. After a stop only a person may still make one.
fn live_cancel(
    state: &mut Held<'_>,
    services: &Services,
    body: &Body,
    selector: &str,
    by: &RequestIdentity,
) -> Response {
    let person = by.actor_type == ActorType::Human;
    if let Some(refused) = kill_block(state, services, selector, person) {
        return refused;
    }
    let Some(order_id) = order_id_text(body) else {
        return Response::error(StatusCode::BAD_REQUEST, "order_id is required");
    };
    let _turn = match turn(state, services, selector) {
        Ok(turn) => turn,
        Err(refused) => return refused,
    };
    send(state, services, selector, by, true, |orders, write| {
        orders.cancel(write, &order_id)
    })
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
    let product = Product::from_code(&text("product", current.product.code())).map_err(|_| {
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
        strategy: String::new(),
        exit_only: false,
        instrument: None,
        note: String::new(),
        leverage: None,
        part: None,
    })
}

/// `current` as an order body, with what a broker does not report taken from
/// `proposed`.
fn as_held(current: &OpenOrder, proposed: &OrderBody) -> OrderBody {
    OrderBody {
        symbol: current.symbol.clone(),
        exchange: current.exchange.clone(),
        side: current.side,
        quantity: current.quantity,
        product: current.product,
        order_type: current.order_type,
        price: current.price,
        trigger_price: current.trigger_price,
        ..proposed.clone()
    }
}

/// An AI's Live modify. Unlike a person's ([`live_modify`]), nobody looks at
/// it, so it can do no more than a new order from the AI could: the contract,
/// side and product stay, and unless it only takes units off, the whole order
/// as it would rest passes every check a new one does. The order must still
/// rest as it was once they are done.
fn ai_change<'s>(
    state: &mut Held<'_>,
    services: &'s Services,
    body: &Body,
    selector: &str,
) -> Result<Change<'s>, Response> {
    let order_id = order_id_text(body)
        .ok_or_else(|| Response::error(StatusCode::BAD_REQUEST, "order_id is required"))?;
    let current = state
        .unlocked(|| services.live.open_order(selector, &order_id))
        .ok_or_else(state_unavailable)?;
    let proposed = proposed(&current, body)?;
    let held = as_held(&current, &proposed);
    if held.symbol != proposed.symbol
        || held.exchange != proposed.exchange
        || held.side != proposed.side
        || held.product != proposed.product
    {
        return Err(Response::coded(
            StatusCode::FORBIDDEN,
            "ai_change_refused",
            "Not sent. An AI can change only the quantity, type and prices of an order. For anything else it must cancel it and place a new one.",
        ));
    }
    let only_fewer = proposed.quantity <= held.quantity
        && proposed.order_type == held.order_type
        && proposed.price == held.price
        && proposed.trigger_price == held.trigger_price;
    if only_fewer {
        return check_modify(state, services, body, selector, Trader::Ai);
    }
    let admitted = admit_live(
        state,
        services,
        selector,
        &proposed,
        Check::Entry,
        Trader::Ai,
        Some((&order_id, &held)),
    )?;
    let now = state.unlocked(|| services.live.open_order(selector, &order_id));
    if now.as_ref() != Some(&current) {
        return Err(state_unavailable());
    }
    Ok(Change {
        current,
        to: proposed,
        risk_increasing: true,
        admitted,
    })
}

/// A Live modify: its checks, then the sender.
fn live_modify(
    state: &mut Held<'_>,
    services: &Services,
    body: &Body,
    selector: &str,
    trader: Trader,
    by: &RequestIdentity,
) -> Response {
    match check_modify(state, services, body, selector, trader) {
        Ok(change) => send_change(state, services, selector, by, change),
        Err(refused) => refused,
    }
}

/// What a Live modify passes (row 30): blocked while Layer 5 is latched,
/// unless a person changes an order that only closes a position; then the
/// resting order is read, on the account's turn. A changed quantity,
/// contract, side or product is checked as a new order's is. Then the
/// replacement is classified. A replacement proven not to add exposure or
/// margin (same contract, side and product, no more units, no more margin)
/// skips the layers; any other runs the five layers on the proposed order.
fn check_modify<'s>(
    state: &mut Held<'_>,
    services: &'s Services,
    body: &Body,
    selector: &str,
    trader: Trader,
) -> Result<Change<'s>, Response> {
    let person = trader == Trader::User;
    if let Some(refused) = kill_block(state, services, selector, person) {
        return Err(refused);
    }
    let Some(order_id) = order_id_text(body) else {
        return Err(Response::error(
            StatusCode::BAD_REQUEST,
            "order_id is required",
        ));
    };
    let turn = turn(state, services, selector)?;
    let current = state
        .unlocked(|| services.live.open_order(selector, &order_id))
        .ok_or_else(state_unavailable)?;
    let proposed = proposed(&current, body)?;
    let held = as_held(&current, &proposed);
    let same_contract = held.symbol == proposed.symbol && held.exchange == proposed.exchange;
    let same_exposure =
        same_contract && held.side == proposed.side && held.product == proposed.product;
    if !same_exposure || proposed.quantity != held.quantity {
        let adds = !same_exposure || proposed.quantity > held.quantity;
        let sizing = sizing(state, services, &proposed, trader, adds, upstox(selector));
        let refused = state.unlocked(|| {
            quantity_refusal(&proposed, sizing, || {
                reduces_live(services, selector, &proposed, Some(&order_id))
            })
        });
        if let Some(refused) = refused {
            return Err(refused);
        }
    }
    let same_prices = same_contract
        && held.order_type == proposed.order_type
        && held.price == proposed.price
        && held.trigger_price == proposed.trigger_price;
    if !same_prices {
        let refused = state.unlocked(|| {
            price_step_refusal(&proposed, step(services, &proposed), || {
                reduces_live(services, selector, &proposed, Some(&order_id))
            })
        });
        if let Some(refused) = refused {
            return Err(refused);
        }
    }
    let (held_margin, proposed_margin) = state
        .unlocked(|| {
            Some((
                services.live.required_margin(selector, &held)?,
                services.live.required_margin(selector, &proposed)?,
            ))
        })
        .ok_or_else(|| unread(Unread::Margin))?;
    let no_increase =
        same_exposure && proposed.quantity <= held.quantity && proposed_margin <= held_margin;
    let mut last = None;
    if !no_increase {
        let (mut inputs, exit) = state
            .unlocked(|| {
                let mut inputs = services.live.safety_inputs(selector, &proposed)?;
                let exit = reduces_live(services, selector, &proposed, Some(&order_id));
                if !exit {
                    inputs.waiting = waiting_live(services, selector, &inputs, Some(&order_id))?;
                }
                Ok((inputs, exit))
            })
            .map_err(unread)?;
        inputs.used_margin += (proposed_margin - held_margin).max(Decimal::ZERO);
        if !exit && let Some(refused) = new_order_hold(state, services, selector) {
            return Err(refused);
        }
        last = inputs.ltp;
        let now = services.clock.now();
        if let Some(refused) = journal_block(state, services, selector) {
            return Err(refused);
        }
        if !exit {
            state.limits_ready(now)?;
        }
        if let Some(refused) = live_layers(
            state,
            (selector, trader),
            &proposed,
            &inputs,
            exit,
            now,
            Check::Layers,
        ) {
            return Err(refused);
        }
    }
    // Asked again: it may have been pressed while the account was read.
    let exit = person
        && state.kill.switch.is_active()
        && state.unlocked(|| reduces_live(services, selector, &proposed, Some(&order_id)));
    if let Some(refused) = kill_block(state, services, selector, exit) {
        return Err(refused);
    }
    Ok(Change {
        current,
        to: proposed,
        risk_increasing: !no_increase,
        admitted: Admitted {
            warnings: Warnings::default(),
            last,
            exit,
            _turn: turn,
        },
    })
}

/// `POST /api/v1/positions/exit-all`: GTT, a Live session unlocked with
/// the PIN, a person rather than automation, their explicit `confirm`,
/// Layer 5, then a readable position book to prove the exits only reduce. The
/// sender then cancels every resting order, so none can open a position again,
/// and closes every position.
fn exit_all(state: &mut Held<'_>, services: &Services, request: &Request) -> Response {
    let body = request.json_object();
    if let Some(refused) = gtt::body_refusal(&body) {
        return refused;
    }
    let session = match live_session(
        services.verifier.as_ref(),
        request,
        true,
        (
            StatusCode::FORBIDDEN,
            "This endpoint serves live mode only. Switch to Live mode first.",
        ),
    ) {
        Ok(session) => session,
        Err(refused) => return refused,
    };
    let trader = trader(request);
    if trader != Trader::User {
        return Response::coded(
            StatusCode::FORBIDDEN,
            "person_only",
            "Not sent. Only a person can close a whole account.",
        );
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
    if let Some(refused) = kill_block(state, services, &selector, true) {
        return refused;
    }
    let turn = match turn(state, services, &selector) {
        Ok(turn) => turn,
        Err(refused) => return refused,
    };
    let positions = state.unlocked(|| services.live.positions(&selector));
    if positions.is_none() {
        return Response::error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Exit-all needs a readable position book to prove it only reduces; nothing was sent.",
        );
    }
    // Asked again: it may have been pressed while the account was read.
    if let Some(refused) = kill_block(state, services, &selector, true) {
        return refused;
    }
    // Closing an account can take longer than the kill switch waits for the
    // writes on their way, and a press must go on to the other accounts.
    drop(turn);
    let by = identity(&session, trader);
    send(state, services, &selector, &by, true, |orders, write| {
        orders.exit_all(write)
    })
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
