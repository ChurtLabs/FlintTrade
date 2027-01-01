//! Row 28: `POST /api/v1/orders/bracket`, an entry with its stop, its target
//! or, where the broker holds them, both.
//!
//! In Practice the engine watches the stop and the target itself
//! ([`crate::position_exits`]). In Live, in order, as the engine's route:
//!
//! 1. The advanced-order guard ([`advanced_guard`]): no session is 401
//!    `auth_required`; the retired Example claim 403 `mode_blocked`; Live
//!    without the PIN unlock 403 `live_locked`; anything else 400
//!    `mode_invalid`. A disagreeing `X-FlintTrade-Mode` header is 403 too.
//! 2. The bracket budget (10 a second per user).
//! 3. An `entry` object; `stoploss`, `target` and `trailing_sl` as positive
//!    numbers when given.
//! 4. Where the broker takes no entry with its stop and target in one order
//!    ([`LiveOrders::takes_whole`](crate::live_orders::LiveOrders)), a
//!    trailing stop is 422 `trailing_unsupported` and both exits together 422
//!    `oco_unsupported`. Where it does, a trailing stop without both is 400
//!    `trailing_needs_both`. No exit is 400.
//! 5. A GTT variety is 422 `gtt_unsupported`; a broker-held `super` or
//!    `forever` variety 422 `broker_held_unsupported`.
//! 6. Each leg is admitted: a protective exit leg through the five layers
//!    only, as it never reaches the overtrading guard, nor the decision
//!    model (the note is about the entry). Then a stop or target on the wrong
//!    side of the entry's price is 400 `exit_wrong_side`, a trailing step
//!    wider than the stop's distance 400 `trail_too_wide`, and the entry is
//!    admitted as a new entry.
//!
//! Both exits go with their entry in one order, and the broker holds them for
//! what fills. An entry with one exit goes to [`LiveOrders::bracket`](crate::live_orders::LiveOrders):
//! the entry is sent, and its exit only as the entry fills, so an exit never
//! opens a position of its own.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Side};
use flinttrade_core::orders::rules::{rules_broker, stop_loss_limit_price};
use http::StatusCode;
use serde_json::{Map, Value, json};

use crate::gtt;
use crate::http::{Request, Response};
use crate::kept::{KeptOrder, Stop, WithEntry};
use crate::live::{Check, OrderBody, live_path_locked, live_target, price_of, with_warnings};
use crate::mode_switch::trader;
use crate::orders::{add_day_limits, admit_live, identity, rate_identity, send, step};
use crate::session::{Mode, ModeClaim, header_mismatch, mode_claim, order_mode, session};
use crate::{Held, Services, position_exits};

/// The price step a stop's limit is rounded to when the contract's own is not
/// known.
pub(crate) const STEP: Decimal = Decimal::from_parts(5, 0, 0, false, 2);

/// The guard of the routes the Practice book cannot serve (named option
/// strategies, and what a broker keeps): Live with the PIN unlock only.
///
/// # Errors
///
/// The refusal.
pub fn advanced_guard(
    services: &Services,
    request: &Request,
) -> Result<crate::session::Session, Response> {
    let Some(session) = session(services.verifier.as_ref(), request) else {
        return Err(Response::coded(
            StatusCode::UNAUTHORIZED,
            "auth_required",
            "Authentication required. Provide a valid JWT with a mode claim.",
        ));
    };
    if let Some(refused) = header_mismatch(request, &session.mode_text()) {
        return Err(refused);
    }
    match mode_claim(&session) {
        ModeClaim::Explore => Err(Response::coded(
            StatusCode::FORBIDDEN,
            "mode_blocked",
            crate::session::EXAMPLE_ORDERS_REFUSAL,
        )),
        ModeClaim::Mode(crate::session::Mode::Practice) => Err(Response::coded(
            StatusCode::FORBIDDEN,
            "practice_unsupported",
            "Advanced orders (basket, split, options-strategy) are not available in Practice mode. Use single-leg orders, which Practice supports.",
        )),
        ModeClaim::Mode(crate::session::Mode::Live) if !session.live_unlocked() => {
            Err(Response::coded(
                StatusCode::FORBIDDEN,
                "live_locked",
                "Live mode not unlocked. Verify PIN first.",
            ))
        }
        ModeClaim::Mode(crate::session::Mode::Live) => Ok(session),
        ModeClaim::Missing => Err(Response::coded(
            StatusCode::UNAUTHORIZED,
            "auth_required",
            "Authentication required. Provide a valid JWT with a mode claim.",
        )),
        ModeClaim::Unreadable | ModeClaim::Unknown(_) => Err(Response::coded(
            StatusCode::BAD_REQUEST,
            "mode_invalid",
            "Invalid mode in JWT claim. Expected one of: practice, live.",
        )),
    }
}

pub(crate) fn optional_price(
    body: &Map<String, Value>,
    key: &str,
) -> Result<Option<Decimal>, Response> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        value => {
            let price = price_of(value, key)?;
            if price <= Decimal::ZERO {
                return Err(Response::error(
                    StatusCode::BAD_REQUEST,
                    &format!("'{key}' must be a positive number"),
                ));
            }
            Ok(Some(price))
        }
    }
}

/// The refusal for an `exit` that does not fit an entry at the price `from`:
/// one on its wrong side, or a stop that would follow by steps wider than it
/// lies from the entry, which its broker would turn down.
fn misplaced(exit: &OrderBody, from: Decimal, trail: Option<Decimal>) -> Option<Response> {
    let stop = exit.order_type == OrderType::StopLimit;
    let price = if stop { exit.trigger_price } else { exit.price };
    let below = stop == (exit.side == Side::Sell);
    if price == from || (price < from) != below {
        let what = if stop { "stop-loss" } else { "target" };
        let place = if below { "below" } else { "above" };
        return Some(Response::coded(
            StatusCode::BAD_REQUEST,
            "exit_wrong_side",
            &format!(
                "Not sent. A {what} for this order must be {place} {}.",
                from.normalize()
            ),
        ));
    }
    let widest = (from - price).abs().max(Decimal::ONE);
    let wide = stop && trail.is_some_and(|trail| trail > widest);
    wide.then(|| {
        Response::coded(
            StatusCode::BAD_REQUEST,
            "trail_too_wide",
            &format!(
                "Not sent. This stop can follow the price in steps of {} at most.",
                widest.normalize()
            ),
        )
    })
}

/// `POST /api/v1/orders/bracket`.
pub fn place(state: &mut Held<'_>, services: &Services, request: &Request) -> Response {
    if matches!(
        order_mode(services.verifier.as_ref(), request),
        Ok((Mode::Practice, _))
    ) {
        return position_exits::bracket(state, services, request);
    }
    let session = match advanced_guard(services, request) {
        Ok(session) => session,
        Err(refused) => return refused,
    };
    let caller = rate_identity(services, request);
    if let Err(refused) = state
        .bracket_limiter
        .check(&caller, services.clock.monotonic())
    {
        return refused;
    }
    let body = request.json_object();
    let Some(Value::Object(entry)) = body.get("entry") else {
        return Response::error(StatusCode::BAD_REQUEST, "'entry' object is required");
    };
    let (stoploss, target, trailing) = match (
        optional_price(&body, "stoploss"),
        optional_price(&body, "target"),
        optional_price(&body, "trailing_sl"),
    ) {
        (Ok(stoploss), Ok(target), Ok(trailing)) => (stoploss, target, trailing),
        (Err(refused), _, _) | (_, Err(refused), _) | (_, _, Err(refused)) => return refused,
    };
    let routing = {
        let mut routing = body.clone();
        if let Some(Value::String(broker)) = entry.get("broker") {
            routing
                .entry("broker")
                .or_insert_with(|| Value::String(broker.clone()));
        }
        routing
    };
    let takes_whole = || {
        live_target(&routing, None)
            .is_ok_and(|selector| services.live_orders.takes_whole(&selector))
    };
    let both = stoploss.is_some() && target.is_some();
    if trailing.is_some() && !takes_whole() {
        return Response::coded(
            StatusCode::UNPROCESSABLE_ENTITY,
            "trailing_unsupported",
            "Not sent. A stop that follows the price isn't available at this broker. Leave out trailing_sl and move the stop yourself.",
        );
    }
    if both && !takes_whole() {
        return Response::coded(
            StatusCode::UNPROCESSABLE_ENTITY,
            "oco_unsupported",
            "Not sent. This broker doesn't take a stop-loss and a target together with an entry. Give one of them.",
        );
    }
    if trailing.is_some() && !both {
        return Response::coded(
            StatusCode::BAD_REQUEST,
            "trailing_needs_both",
            "Not sent. A stop that follows the price needs both a stop-loss and a target.",
        );
    }
    if stoploss.is_none() && target.is_none() {
        return Response::error(
            StatusCode::BAD_REQUEST,
            "Provide 'stoploss' or 'target' \u{2014} a bracket needs a protective exit leg.",
        );
    }
    let variety = body
        .get("variety")
        .filter(|value| !value.is_null())
        .or_else(|| entry.get("variety"));
    if let Some(refused) = gtt::variety_refusal(variety) {
        return refused;
    }
    if variety
        .and_then(Value::as_str)
        .is_some_and(|text| matches!(gtt::variety_token(text).as_str(), "super" | "forever"))
    {
        return Response::coded(
            StatusCode::UNPROCESSABLE_ENTITY,
            "broker_held_unsupported",
            "Not placed. Broker-held bracket legs aren't supported. Use one stop-loss or one target.",
        );
    }
    let mut entry_order = match OrderBody::read(entry) {
        Ok(order) => order,
        Err(refused) => return refused,
    };
    let named = ["order_type", "pricetype"].iter().any(|key| {
        entry
            .get(*key)
            .and_then(Value::as_str)
            .is_some_and(|t| !t.trim().is_empty())
    });
    if !named {
        entry_order.order_type = if entry_order.price.is_zero() {
            OrderType::Market
        } else {
            OrderType::Limit
        };
    }
    let selector = match live_target(&routing, None) {
        Ok(selector) => selector,
        Err(refused) => return refused,
    };
    // A stop's limit lies past its trigger, or a quick fall would leave the
    // position open. One that cannot be priced is refused before the entry.
    let stop = match stoploss {
        None => None,
        Some(trigger) => {
            let priced = stop_loss_limit_price(
                &entry_order.symbol,
                &entry_order.exchange,
                entry_order.side.opposite(),
                trigger,
                &rules_broker(selector.split(':').next().unwrap_or_default()),
                entry_order.product.code(),
                step(services, &entry_order).unwrap_or(STEP),
                services.clock.now().date(),
            );
            let Ok(limit) = priced else {
                return Response::coded(
                    StatusCode::BAD_REQUEST,
                    "stop_not_priced",
                    "Not sent. A stop-loss for this contract can't be priced. Check its symbol.",
                );
            };
            Some(Stop { trigger, limit })
        }
    };
    let exit = |order_type, price, trigger_price| OrderBody {
        side: entry_order.side.opposite(),
        order_type,
        price,
        trigger_price,
        exit_only: false,
        instrument: None,
        ..entry_order.clone()
    };
    let exits: Vec<OrderBody> = stop
        .map(|stop| exit(OrderType::StopLimit, stop.limit, stop.trigger))
        .into_iter()
        .chain(target.map(|target| exit(OrderType::Limit, target, Decimal::ZERO)))
        .collect();
    let trader = trader(request);
    for exit in &exits {
        let last = match admit_live(
            state,
            services,
            &selector,
            exit,
            Check::BracketExit,
            trader,
            None,
        ) {
            Ok(admitted) => admitted.last,
            Err(refused) => return refused,
        };
        // Before the entry's own checks, which count it as a trade.
        let from = Some(entry_order.price)
            .filter(|price| !price.is_zero())
            .or(last);
        if let Some(from) = from
            && let Some(refused) = misplaced(exit, from, trailing)
        {
            return refused;
        }
    }
    // Last, so that its turn on the account lasts until it has gone.
    let admitted = match admit_live(
        state,
        services,
        &selector,
        &entry_order,
        Check::Entry,
        trader,
        None,
    ) {
        Ok(admitted) => admitted,
        Err(refused) => return refused,
    };
    let by = identity(&session, trader);
    let mut answer = send(state, services, &selector, &by, false, |orders, write| {
        if both {
            let with = WithEntry {
                exit: KeptOrder {
                    symbol: entry_order.symbol.clone(),
                    exchange: entry_order.exchange.clone(),
                    side: entry_order.side.opposite(),
                    product: entry_order.product,
                    quantity: entry_order.quantity,
                    stop,
                    target,
                },
                trail: trailing,
            };
            return orders.whole_bracket(write, &entry_order, admitted.last, &with);
        }
        exits.first().map_or_else(live_path_locked, |exit| {
            orders.bracket(write, &entry_order, admitted.last, exit)
        })
    });
    let legs = [
        Some("entry"),
        stop.map(|_| "stop_loss"),
        target.map(|_| "target"),
    ];
    answer.body["legs"] = json!(legs.into_iter().flatten().collect::<Vec<_>>());
    // The account's next order needn't wait for the range.
    let mut warnings = admitted.finish();
    if answer.status.is_success() {
        add_day_limits(state, services, &entry_order, &mut warnings);
    }
    with_warnings(answer, warnings)
}
