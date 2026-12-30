//! A share bought and its future sold as one Practice order: both or neither.

mod support;

use flinttrade_core::Decimal;
use flinttrade_core::orders::listing::ContractTerms;
use flinttrade_engine::{Engine, Response};
use http::StatusCode;
use serde_json::{Value, json};
use support::*;

const PAIR: &str = "/api/v1/orders/pair";
const FUTURE: &str = "RELIANCE29DEC26FUT";

fn ready() -> (Engine, Shared) {
    let (engine, world) = support::engine();
    world.with(|w| {
        w.unit_margin = Some(d("100"));
        w.terms.insert(
            format!("NFO:{FUTURE}"),
            ContractTerms {
                lot_size: 500,
                freeze: Some(40_000),
            },
        );
    });
    tick(&engine, &world, "NSE", "RELIANCE", "500");
    tick(&engine, &world, "NFO", FUTURE, "504");
    (engine, world)
}

fn tick(engine: &Engine, world: &Shared, exchange: &str, symbol: &str, price: &str) {
    let now = world.with(|w| w.now).unwrap_or_else(open_market);
    engine.on_tick(exchange, symbol, d(price), now);
}

fn legs(share: &str, future: &str, units: u32) -> Value {
    let leg = |symbol: &str, exchange: &str, product: &str, action: &str| {
        json!({
            "symbol": symbol, "exchange": exchange, "action": action, "quantity": units,
            "product": product, "order_type": "MARKET", "price": 0,
            "instrument": "NFO:1",
        })
    };
    json!({"legs": [
        leg("RELIANCE", "NSE", "CNC", share),
        leg(FUTURE, "NFO", "NRML", future),
    ]})
}

fn send(engine: &Engine, world: &Shared, body: &Value) -> Response {
    world.with(|w| w.monotonic += Decimal::ONE);
    engine.handle(&post(PAIR, Some(&practice_token()), body))
}

fn net(engine: &Engine) -> [i64; 2] {
    engine.with_state(|state| {
        let positions = &state.practice.book.positions;
        ["RELIANCE", FUTURE].map(|symbol| {
            let held = positions.iter().find(|p| p.symbol == symbol);
            held.map_or(0, |p| p.net_qty)
        })
    })
}

#[test]
fn both_fill_as_one_entry_and_both_close() {
    let (engine, world) = ready();
    let opened = send(&engine, &world, &legs("BUY", "SELL", 500));
    assert_eq!(opened.status, StatusCode::OK, "{:?}", opened.body);
    assert_eq!(opened.body["orders"].as_array().map(Vec::len), Some(2));
    assert_eq!(opened.body["orders"][0]["price"], "500.50");
    assert_eq!(net(&engine), [500, -500]);

    // The second straight after it, as a pair, would be a new entry.
    let again = send(&engine, &world, &legs("BUY", "SELL", 500));
    assert_ne!(again.status, StatusCode::OK, "the wait between entries");
    assert_eq!(net(&engine), [500, -500]);

    let closed = send(&engine, &world, &legs("SELL", "BUY", 500));
    assert_eq!(closed.status, StatusCode::OK, "{:?}", closed.body);
    assert_eq!(net(&engine), [0, 0]);
}

#[test]
fn a_refused_leg_takes_the_other_back() {
    let (engine, world) = ready();
    // The shares alone fit in the account; the future's margin then does not.
    world.with(|w| w.unit_margin = Some(d("1000000")));
    let before = engine.with_state(|state| state.practice.book.capital.clone());
    let refused = send(&engine, &world, &legs("BUY", "SELL", 500));
    assert_ne!(refused.status, StatusCode::OK);
    assert_eq!(refused.body["leg"], 1, "{:?}", refused.body);
    assert_eq!(net(&engine), [0, 0]);
    engine.with_state(|state| {
        assert_eq!(state.practice.book.capital, before);
        assert!(state.practice.book.orders.is_empty());
    });
    // Nor is the share bought when the future has no price.
    let (engine, world) = support::engine();
    world.with(|w| w.unit_margin = Some(d("100")));
    tick(&engine, &world, "NSE", "RELIANCE", "500");
    let refused = send(&engine, &world, &legs("BUY", "SELL", 500));
    assert_ne!(refused.status, StatusCode::OK);
    assert_eq!(net(&engine), [0, 0]);
}

#[test]
fn only_a_share_and_its_own_future_are_a_pair() {
    let (engine, world) = ready();
    let mut other_share = legs("BUY", "SELL", 500);
    other_share["legs"][0]["symbol"] = json!("INFY");
    let mut other_size = legs("BUY", "SELL", 500);
    other_size["legs"][0]["quantity"] = json!(499);
    let mut intraday = legs("BUY", "SELL", 500);
    intraday["legs"][0]["product"] = json!("MIS");
    let mut limit = legs("BUY", "SELL", 500);
    limit["legs"][0]["order_type"] = json!("LIMIT");
    limit["legs"][0]["price"] = json!("990");
    let mut three = legs("BUY", "SELL", 500);
    let third = three["legs"][0].clone();
    three["legs"].as_array_mut().expect("legs").push(third);
    let same_side = legs("BUY", "BUY", 500);
    for body in [
        other_share,
        other_size,
        intraday,
        limit,
        three,
        same_side,
        json!({}),
    ] {
        let refused = send(&engine, &world, &body);
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(refused.body["code"], "pair_invalid", "{body}");
    }
    assert_eq!(net(&engine), [0, 0]);
}

#[test]
fn a_live_session_is_refused() {
    let (engine, _) = ready();
    let refused = engine.handle(&post(PAIR, Some(&live_token()), &legs("BUY", "SELL", 500)));
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert_eq!(refused.body["code"], "pair_practice_only");
}
