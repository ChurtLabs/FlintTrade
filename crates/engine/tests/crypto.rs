//! Crypto perpetuals in Practice, from the order to its end, at any hour.

mod support;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::crypto::{LIQUIDATION_STRATEGY, Perpetual};
use flinttrade_engine::{Engine, Response};
use http::StatusCode;
use serde_json::{Value, json};
use support::*;
use time::macros::{date, time};

const PLACE: &str = "/api/v1/orders/place";

fn bitcoin(mark: &str) -> Perpetual {
    Perpetual {
        symbol: "BTCUSD".to_owned(),
        coins: d("0.001"),
        mark: d(mark),
        initial_pct: d("1"),
        maintenance_pct: d("0.5"),
        funding_pct: Some(d("0.01")),
        funding_every: 28_800,
    }
}

/// Sunday night, no Upstox prices.
fn night() -> (Engine, Shared) {
    let (engine, world) = support::engine();
    world.with(|w| {
        w.feed_up = false;
        w.unit_margin = None;
        w.now = Some(IstDateTime::new(date!(2026 - 12 - 27), time!(21:29:50)));
        w.perpetuals.insert("BTCUSD".to_owned(), bitcoin("100000"));
    });
    (engine, world)
}

fn order(action: &str, contracts: u32, more: &Value) -> Value {
    let mut body = json!({
        "symbol": "BTCUSD", "exchange": "CRYPTO", "action": action, "quantity": contracts,
        "product": "NRML", "order_type": "MARKET", "price": 0,
    });
    for (key, value) in more.as_object().expect("object") {
        body[key] = value.clone();
    }
    body
}

fn send(engine: &Engine, world: &Shared, body: &Value) -> Response {
    world.with(|w| w.monotonic += Decimal::ONE);
    engine.handle(&post(PLACE, Some(&practice_token()), body))
}

fn net(engine: &Engine) -> i64 {
    engine.with_state(|state| {
        let mut held = state.practice.book.positions.iter();
        held.find(|p| p.symbol == "BTCUSD").map_or(0, |p| p.net_qty)
    })
}

fn pass(world: &Shared, seconds: i64) {
    world.with(|w| {
        let now = w.now.expect("now").as_offset() + time::Duration::seconds(seconds);
        w.now = Some(IstDateTime::from_offset(now));
    });
}

#[test]
fn a_perpetual_opens_on_leverage_and_closes_on_a_sunday_night() {
    let (engine, world) = night();
    let opened = send(
        &engine,
        &world,
        &order("SELL", 20, &json!({"leverage": 10})),
    );
    assert_eq!(opened.status, StatusCode::OK, "{:?}", opened.body);
    assert_eq!(opened.body["order_status"], "COMPLETE");
    assert_eq!(net(&engine), -20);
    assert_eq!(engine.practice_perpetuals(), ["BTCUSD"]);
    engine.with_state(|state| {
        let used = state.practice.book.capital.used_margin;
        assert_eq!(used, d("17000"), "a tenth of ₹1,70,000");
    });
    assert!(
        world.with(|w| w.margin_asks.is_empty()),
        "no broker is asked"
    );

    let closed = send(&engine, &world, &order("BUY", 20, &json!({})));
    assert_eq!(closed.status, StatusCode::OK, "{:?}", closed.body);
    assert_eq!(net(&engine), 0);
    assert!(engine.practice_perpetuals().is_empty());
}

#[test]
fn funding_is_paid_once_and_a_fall_liquidates() {
    let (engine, world) = night();
    let opened = send(&engine, &world, &order("BUY", 10, &json!({"leverage": 10})));
    assert_eq!(opened.status, StatusCode::OK, "{:?}", opened.body);
    let capital = || engine.with_state(|state| state.practice.book.capital.current);
    let before = capital();
    engine.on_crypto(&[bitcoin("100000")]);
    assert_eq!(capital(), before);
    for _ in 0..3 {
        pass(&world, 8);
        engine.on_crypto(&[bitcoin("100000")]);
    }
    assert_eq!(before - capital(), d("8.5"), "at 21:30, once");

    engine.on_crypto(&[bitcoin("91000")]);
    assert_eq!(net(&engine), 10);
    engine.on_crypto(&[bitcoin("90400")]);
    assert_eq!(net(&engine), 0);
    engine.with_state(|state| {
        let last = state.practice.book.orders.last().expect("order");
        assert_eq!(last.strategy, LIQUIDATION_STRATEGY);
    });
}

#[test]
fn what_the_exchange_would_not_take_is_refused() {
    let (engine, world) = night();
    let refused = |body: Value, code: &str| {
        let answer = send(&engine, &world, &body);
        assert_eq!(answer.body["code"], code, "{:?}", answer.body);
        assert_ne!(answer.status, StatusCode::OK);
    };
    refused(
        order("BUY", 1, &json!({"leverage": 101})),
        "crypto_leverage",
    );
    refused(
        order("BUY", 1, &json!({"product": "MIS"})),
        "crypto_product",
    );
    refused(
        order("BUY", 1, &json!({"symbol": "NOPEUSD"})),
        "crypto_price_unavailable",
    );
    refused(
        order(
            "BUY",
            1,
            &json!({"symbol": "RELIANCE", "exchange": "NSE", "product": "CNC", "leverage": 5}),
        ),
        "leverage_unsupported",
    );
    let zero = send(&engine, &world, &order("BUY", 1, &json!({"leverage": 0})));
    assert_eq!(zero.status, StatusCode::BAD_REQUEST);
    // More than the account has, at no leverage.
    let much = send(&engine, &world, &order("BUY", 1_000, &json!({})));
    assert_ne!(much.status, StatusCode::OK);
    assert_eq!(net(&engine), 0);
    let live = engine.handle(&post(
        PLACE,
        Some(&live_token()),
        &order("BUY", 1, &json!({"leverage": 5})),
    ));
    assert_eq!(live.body["code"], "leverage_unsupported", "{:?}", live.body);
}
