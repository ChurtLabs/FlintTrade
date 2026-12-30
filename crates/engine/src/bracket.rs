//! Row 28: `POST /api/v1/orders/bracket`, an entry with exactly one
//! protective exit leg.
//!
//! In order, as the engine's route:
//!
//! 1. The advanced-order guard ([`advanced_guard`]): no session is 401
//!    `auth_required`; the retired Example claim 403 `mode_blocked`;
//!    Practice 403 `practice_unsupported` (the book has no bracket); Live
//!    without the PIN unlock 403 `live_locked`; anything else 400
//!    `mode_invalid`. A disagreeing `X-FlintTrade-Mode` header is 403 too.
//! 2. The bracket budget (10 a second per user).
//! 3. An `entry` object; `stoploss`, `target` and `trailing_sl` as positive
//!    numbers when given.
//! 4. A trailing stop is 422 `trailing_unsupported`; a stop-loss and a
//!    target together 422 `oco_unsupported`; neither is 400.
//! 5. A GTT variety is 422 `gtt_unsupported`; a broker-held `super` or
//!    `forever` variety 422 `broker_held_unsupported`.
//! 6. Each leg is admitted: the protective exit leg through the five layers
//!    only, as it never reaches the overtrading guard, nor the decision
//!    model (the note is about the entry). Then a stop or target on the wrong
//!    side of the entry's price is 400 `exit_wrong_side`, and the entry is
//!    admitted as a new entry.
//!
//! Then both go to [`LiveOrders::bracket`](crate::live_orders::LiveOrders):
//! the entry is sent, and its exit only as the entry fills, so an exit never
//! opens a position of its own.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Side};
use flinttrade_core::orders::rules::{rules_broker, stop_loss_limit_price};
use http::StatusCode;
use serde_json::{Map, Value, json};

use crate::gtt;
use crate::http::{Request, Response};
use crate::live::{Check, OrderBody, live_target, price_of, with_warnings};
use crate::mode_switch::trader;
use crate::orders::{add_day_limits, admit_live, identity, rate_identity, send, step};
use crate::session::{ModeClaim, header_mismatch, mode_claim, session};
use crate::{Held, Services};

/// The price step a stop's limit is rounded to when the contract's own is not
/// known.
pub(crate) const STEP: Decimal = Decimal::from_parts(5, 0, 0, false, 2);

/// The guard of the routes the Practice book cannot serve (brackets, named
/// option strategies): Live with the PIN unlock only.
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
            "Advanced orders (basket, split, options-strategy, bracket) are not available in Practice mode. Use single-leg orders, which Practice supports.",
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

/// `POST /api/v1/orders/bracket`.
pub fn place(state: &mut Held<'_>, services: &Services, request: &Request) -> Response {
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
    if trailing.is_some() {
        return Response::coded(
            StatusCode::UNPROCESSABLE_ENTITY,
            "trailing_unsupported",
            "trailing_sl is not supported yet: nothing trails the stop. Omit trailing_sl and manage the stop manually.",
        );
    }
    let exit_price = match (stoploss, target) {
        (Some(_), Some(_)) => {
            return Response::coded(
                StatusCode::UNPROCESSABLE_ENTITY,
                "oco_unsupported",
                "stoploss and target together (an OCO pair) are not supported yet: without a fill monitor the sibling leg cannot be cancelled when one leg fills, which would leave both exit legs live. Provide exactly one of stoploss or target.",
            );
        }
        (None, None) => {
            return Response::error(
                StatusCode::BAD_REQUEST,
                "Provide exactly one of 'stoploss' or 'target' \u{2014} a bracket needs one protective exit leg.",
            );
        }
        (Some(price), None) | (None, Some(price)) => price,
    };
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
    let routing = {
        let mut routing = body.clone();
        if let Some(Value::String(broker)) = entry.get("broker") {
            routing
                .entry("broker")
                .or_insert_with(|| Value::String(broker.clone()));
        }
        routing
    };
    let selector = match live_target(&routing, None) {
        Ok(selector) => selector,
        Err(refused) => return refused,
    };
    let stop = stoploss.is_some();
    // A stop's limit lies past its trigger, or a quick fall would leave the
    // position open. One that cannot be priced is refused before the entry.
    let limit = if stop {
        let priced = stop_loss_limit_price(
            &entry_order.symbol,
            &entry_order.exchange,
            entry_order.side.opposite(),
            exit_price,
            &rules_broker(selector.split(':').next().unwrap_or_default()),
            entry_order.product.code(),
            step(services, &entry_order).unwrap_or(STEP),
            services.clock.now().date(),
        );
        match priced {
            Ok(limit) => limit,
            Err(_) => {
                return Response::coded(
                    StatusCode::BAD_REQUEST,
                    "stop_not_priced",
                    "Not sent. A stop-loss for this contract can't be priced. Check its symbol.",
                );
            }
        }
    } else {
        exit_price
    };
    let exit_order = OrderBody {
        side: entry_order.side.opposite(),
        order_type: if stop {
            OrderType::StopLimit
        } else {
            OrderType::Limit
        },
        price: limit,
        trigger_price: if stop { exit_price } else { Decimal::ZERO },
        exit_only: false,
        instrument: None,
        ..entry_order.clone()
    };
    let trader = trader(request);
    let last = match admit_live(
        state,
        services,
        &selector,
        &exit_order,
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
        && ((exit_price < from) != (stop == (entry_order.side == Side::Buy)) || exit_price == from)
    {
        return Response::coded(
            StatusCode::BAD_REQUEST,
            "exit_wrong_side",
            &format!(
                "Not sent. A {} for this order must be {} {}.",
                if stop { "stop-loss" } else { "target" },
                if stop == (entry_order.side == Side::Buy) {
                    "below"
                } else {
                    "above"
                },
                from.normalize()
            ),
        );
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
        orders.bracket(write, &entry_order, admitted.last, &exit_order)
    });
    answer.body["legs"] = json!(["entry", if stop { "stop_loss" } else { "target" }]);
    // The account's next order needn't wait for the range.
    let mut warnings = admitted.finish();
    if answer.status.is_success() {
        add_day_limits(state, services, &entry_order, &mut warnings);
    }
    with_warnings(answer, warnings)
}
