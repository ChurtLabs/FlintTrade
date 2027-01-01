//! Rolling a future or option to a later expiry, in Practice:
//! `/api/v1/orders/roll`.
//!
//! - `POST /api/v1/orders/roll-expiries {"exchange", "symbol"}` lists the
//!   same contract's later expiries, from the broker's file for the day;
//! - `POST /api/v1/orders/roll {"exchange", "symbol", "to", "quantity"}`
//!   closes `quantity` units of the position, or all of it, and opens as many
//!   of `to` on the same side, both at the market price.
//!
//! The book takes both orders or neither, so a roll never leaves only one of
//! them done. The new contract passes every check of an order of its own,
//! with the limits read as the closing one leaves the account. Where those
//! checks refuse it the position stays as it was, and closing it on its own
//! is never held up.
//!
//! No broker promises both, so there is none in Live.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Product, Side};
use http::StatusCode;
use serde_json::{Value, json};

use crate::http::{Request, Response};
use crate::live::{OrderBody, quantity_of};
use crate::mode_switch::trader;
use crate::orders::{Beside, of_leg, place_both, practice_admit};
use crate::session::{Mode, order_mode};
use crate::{Body, Held, Services};

/// Answers `roll` or `roll-expiries`, named by `what`.
pub(crate) fn route(
    state: &mut Held<'_>,
    services: &Services,
    request: &Request,
    what: &str,
) -> Response {
    answer(state, services, request, what).unwrap_or_else(|refused| refused)
}

fn bad(code: &str, message: &str) -> Response {
    Response::coded(StatusCode::BAD_REQUEST, code, message)
}

/// A name in `body`, as symbols and exchanges are written.
fn name(body: &Body, key: &str) -> Result<String, Response> {
    let text = body.get(key).and_then(Value::as_str).unwrap_or_default();
    let text = text.trim().to_uppercase();
    if text.is_empty() {
        return Err(bad("roll_invalid", &format!("Not rolled. Send '{key}'.")));
    }
    Ok(text)
}

fn answer(
    state: &mut Held<'_>,
    services: &Services,
    request: &Request,
    what: &str,
) -> Result<Response, Response> {
    let (mode, _) = order_mode(services.verifier.as_ref(), request)?;
    if mode == Mode::Live {
        return Err(Response::coded(
            StatusCode::FORBIDDEN,
            "roll_practice_only",
            "Not rolled. Rolling as one order is for Practice only. A broker can fill one side and not the other.",
        ));
    }
    let body = request.json_object();
    let (exchange, symbol) = (name(&body, "exchange")?, name(&body, "symbol")?);
    let now = services.clock.now();
    let later = services.contracts.later(&exchange, &symbol, now);
    if what == "roll-expiries" {
        let expiries: Vec<Value> = later
            .iter()
            .map(|(expiry, symbol)| json!({"expiry": expiry.to_string(), "symbol": symbol}))
            .collect();
        return Ok(Response::new(
            StatusCode::OK,
            json!({"status": "success", "data": {"expiries": expiries}}),
        ));
    }
    let to = name(&body, "to")?;
    if !later.iter().any(|(_, symbol)| *symbol == to) {
        return Err(bad(
            "roll_expiry_unknown",
            "Not rolled. That isn't a later expiry of the same contract in today's list.",
        ));
    }
    state.practice.sync(now)?;
    // Only what is carried forward has a next expiry to go to.
    let held = state.practice.book.positions.iter().find(|held| {
        held.net_qty != 0
            && held.product == Product::Nrml
            && held.exchange == exchange
            && held.symbol == symbol
    });
    let Some(net) = held.map(|held| held.net_qty) else {
        return Err(Response::coded(
            StatusCode::NOT_FOUND,
            "roll_no_position",
            "Not rolled. There is no carry forward (NRML) position open in that contract.",
        ));
    };
    let open = i64::try_from(net.unsigned_abs()).unwrap_or(i64::MAX);
    let units = match body.get("quantity").filter(|value| !value.is_null()) {
        Some(units) => quantity_of(Some(units))?,
        None => open,
    };
    if units <= 0 || units > open {
        return Err(bad(
            "roll_quantity",
            &format!("Not rolled. The position has {open} units open."),
        ));
    }
    let (opens, closes) = if net > 0 {
        (Side::Buy, Side::Sell)
    } else {
        (Side::Sell, Side::Buy)
    };
    let leg = |symbol: String, side: Side, exit_only: bool| OrderBody {
        symbol,
        exchange: exchange.clone(),
        side,
        quantity: units,
        product: Product::Nrml,
        order_type: OrderType::Market,
        price: Decimal::ZERO,
        trigger_price: Decimal::ZERO,
        validity: None,
        last_price: None,
        strategy: String::new(),
        exit_only,
        instrument: None,
        note: String::new(),
        leverage: None,
        part: None,
    };
    let (old, new) = (leg(symbol, closes, true), leg(to, opens, false));
    let trader = trader(request);
    let old = practice_admit(state, services, old, trader, Beside::Nothing)
        .map_err(|refused| of_leg(0, refused))?;
    let new = practice_admit(state, services, new, trader, Beside::After(&old)).map_err(
        // What the closing order is refused for says so itself.
        |refused| match refused.body.get("leg") {
            Some(_) => refused,
            None => of_leg(1, refused),
        },
    )?;
    Ok(place_both(state, services, [old, new], trader))
}
