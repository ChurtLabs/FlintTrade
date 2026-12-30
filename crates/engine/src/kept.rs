//! Stops and targets the broker keeps for days: `POST
//! /api/v1/orders/kept-exit`, `/kept-exits` and `/kept-exit-cancel`.
//!
//! A day's stop ends with the day. One kept by the broker waits there for up
//! to a year, whether or not FlintTrade runs. Live only, with the PIN unlock,
//! and for a person only.
//!
//! One is placed for a position that is open and that no other order waits to
//! close, so it only ever closes. It does not pass the five layers, which are
//! for what trades now: it may be placed after the market has closed, and it
//! waits for a price of another day. The order rules, the price step and the
//! proof that it closes hold for it, and the sender proves it once more
//! against what the broker already keeps. The kill switch does not hold it,
//! as it holds no exit of a person's.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Product, Side};
use flinttrade_core::orders::lots::Trader;
use flinttrade_core::orders::rules::{rules_broker, stop_loss_limit_price};
use http::StatusCode;

use crate::bracket::{STEP, advanced_guard, optional_price};
use crate::http::{Request, Response};
use crate::live::{OrderBody, live_target, price_step_refusal, rule_refusal};
use crate::mode_switch::trader;
use crate::orders::{
    identity, kill_block, limited, minutes_of, order_id_text, reduces_live, send, step, turn,
};
use crate::session::Session;
use crate::{Body, Held, Services};

/// A stop: the price that wakes it and the worst price it takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stop {
    /// The price that wakes it.
    pub trigger: Decimal,
    /// The limit of the order it then sends.
    pub limit: Decimal,
}

/// A stop, a target, or both as a pair of which one fires.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptOrder {
    /// FlintTrade's symbol.
    pub symbol: String,
    /// The exchange.
    pub exchange: String,
    /// The side that closes the position.
    pub side: Side,
    /// The position's product.
    pub product: Product,
    /// Units.
    pub quantity: i64,
    /// The stop.
    pub stop: Option<Stop>,
    /// The price profit is taken at.
    pub target: Option<Decimal>,
}

/// The stop and target that go to the broker in one order with their entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WithEntry {
    /// Both of them, for the whole of the entry.
    pub exit: KeptOrder,
    /// The steps in which the stop follows the price.
    pub trail: Option<Decimal>,
}

impl KeptOrder {
    /// The day's orders its stop and its target would be.
    fn orders(&self, from: &OrderBody) -> Vec<OrderBody> {
        let order = |order_type, price, trigger_price| OrderBody {
            order_type,
            price,
            trigger_price,
            ..from.clone()
        };
        let stop = self
            .stop
            .map(|stop| order(OrderType::StopLimit, stop.limit, stop.trigger));
        let target = self
            .target
            .map(|price| order(OrderType::Limit, price, Decimal::ZERO));
        stop.into_iter().chain(target).collect()
    }
}

fn refused(code: &str, message: &str) -> Response {
    Response::coded(StatusCode::BAD_REQUEST, code, message)
}

/// A person's Live session, unlocked with the PIN.
fn person(services: &Services, request: &Request) -> Result<Session, Response> {
    let session = advanced_guard(services, request).map_err(|answer| {
        if answer.code() == "practice_unsupported" {
            return Response::coded(
                StatusCode::FORBIDDEN,
                "practice_unsupported",
                "Practice has no broker to keep a stop or target for days. Use a day's stop or target there.",
            );
        }
        answer
    })?;
    if trader(request) != Trader::User {
        return Err(Response::coded(
            StatusCode::FORBIDDEN,
            "person_only",
            "Not sent. Only a person can leave or cancel a stop or target at the broker.",
        ));
    }
    Ok(session)
}

/// The body as an order, whose `action` closes the position, and what is to
/// be kept for it.
fn read(
    services: &Services,
    body: &Body,
    selector: &str,
) -> Result<(OrderBody, KeptOrder), Response> {
    let mut order = OrderBody::read(body)?;
    order.exit_only = true;
    order.validity = None;
    if order.product == Product::Mis {
        return Err(refused(
            "kept_intraday",
            "Not sent. An intraday position ends today, so nothing is kept for it. Use a day's stop or target.",
        ));
    }
    let trigger = optional_price(body, "stoploss")?;
    let target = optional_price(body, "target")?;
    let stop = match trigger {
        None => None,
        Some(trigger) => {
            let limit = stop_loss_limit_price(
                &order.symbol,
                &order.exchange,
                order.side,
                trigger,
                &rules_broker(selector.split(':').next().unwrap_or_default()),
                order.product.code(),
                step(services, &order).unwrap_or(STEP),
                services.clock.now().date(),
            )
            .map_err(|_| {
                refused(
                    "stop_not_priced",
                    "Not sent. A stop-loss for this contract can't be priced. Check its symbol.",
                )
            })?;
            Some(Stop { trigger, limit })
        }
    };
    let crossed = trigger.zip(target).is_some_and(|(stop, target)| {
        stop == target || (stop < target) != (order.side == Side::Sell)
    });
    if crossed {
        return Err(refused(
            "exit_wrong_side",
            "Not sent. The stop-loss and the target are the wrong way round.",
        ));
    }
    if trigger.is_none() && target.is_none() {
        return Err(refused(
            "exit_missing",
            "Give a 'stoploss', a 'target' or both.",
        ));
    }
    let kept = KeptOrder {
        symbol: order.symbol.clone(),
        exchange: order.exchange.clone(),
        side: order.side,
        product: order.product,
        quantity: order.quantity,
        stop,
        target,
    };
    Ok((order, kept))
}

/// Routes `kept-exit`, `kept-exits` and `kept-exit-cancel`.
pub(crate) fn route(
    state: &mut Held<'_>,
    services: &Services,
    request: &Request,
    action: &str,
) -> Response {
    limited(state, services, request, |state| {
        let run = match action {
            "kept-exit" => place,
            "kept-exits" => list,
            _ => cancel,
        };
        run(state, services, request).unwrap_or_else(|refused| refused)
    })
}

fn place(
    state: &mut Held<'_>,
    services: &Services,
    request: &Request,
) -> Result<Response, Response> {
    let session = person(services, request)?;
    let body = request.json_object();
    let selector = live_target(&body, None)?;
    let (order, kept) = read(services, &body, &selector)?;
    let now = services.clock.now();
    let broker = selector.split(':').next().unwrap_or_default();
    // The broker would find a price between two steps only when it fires.
    let wrong = kept.orders(&order).into_iter().find_map(|order| {
        rule_refusal(&order, broker, now.date(), minutes_of(now))
            .or_else(|| price_step_refusal(&order, step(services, &order), || false))
    });
    if let Some(refused) = wrong {
        return Err(refused);
    }
    if let Some(refused) = kill_block(state, services, &selector, true) {
        return Err(refused);
    }
    let _turn = turn(state, services, &selector)?;
    if !state.unlocked(|| reduces_live(services, &selector, &order, None)) {
        return Err(refused(
            "not_an_exit",
            "Not sent. It would close more than is open and free: check the position, and the orders already waiting to close it.",
        ));
    }
    // Asked again: it may have been pressed while the account was read.
    if let Some(refused) = kill_block(state, services, &selector, true) {
        return Err(refused);
    }
    let by = identity(&session, Trader::User);
    Ok(send(
        state,
        services,
        &selector,
        &by,
        true,
        |orders, write| orders.keep(write, &kept),
    ))
}

fn list(
    state: &mut Held<'_>,
    services: &Services,
    request: &Request,
) -> Result<Response, Response> {
    let session = person(services, request)?;
    let selector = live_target(&request.json_object(), None)?;
    let by = identity(&session, Trader::User);
    Ok(send(
        state,
        services,
        &selector,
        &by,
        true,
        |orders, write| orders.kept(write),
    ))
}

fn cancel(
    state: &mut Held<'_>,
    services: &Services,
    request: &Request,
) -> Result<Response, Response> {
    let session = person(services, request)?;
    let body = request.json_object();
    let selector = live_target(&body, None)?;
    let id = order_id_text(&body)
        .ok_or_else(|| Response::error(StatusCode::BAD_REQUEST, "order_id is required"))?;
    if let Some(refused) = kill_block(state, services, &selector, true) {
        return Err(refused);
    }
    let _turn = turn(state, services, &selector)?;
    let by = identity(&session, Trader::User);
    Ok(send(
        state,
        services,
        &selector,
        &by,
        true,
        |orders, write| orders.cancel_kept(write, &id),
    ))
}
