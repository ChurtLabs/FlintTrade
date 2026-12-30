//! One Practice order sent in parts: they count as one entry.

mod support;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::{Engine, Response};
use http::StatusCode;
use serde_json::{Value, json};
use support::*;

const PLACE: &str = "/api/v1/orders/place";

fn ready() -> (Engine, Shared) {
    let (engine, world) = support::engine();
    tick(&engine, &world);
    (engine, world)
}

fn tick(engine: &Engine, world: &Shared) {
    let now = world.with(|w| w.now).unwrap_or_else(open_market);
    engine.on_tick("NSE", "RELIANCE", d("500"), now);
}

fn send(engine: &Engine, world: &Shared, body: &Value) -> Response {
    world.with(|w| w.monotonic += Decimal::ONE);
    engine.handle(&post(PLACE, Some(&practice_token()), body))
}

/// The first part of an order for `total`.
fn first(quantity: i64, total: i64) -> Value {
    let mut body = market("BUY", quantity);
    body["parts_total"] = json!(total);
    body
}

fn next(quantity: i64, of: &Response) -> Value {
    let mut body = market("BUY", quantity);
    body["part_of"] = of.body["order_id"].clone();
    body
}

fn code(answer: &Response) -> &str {
    answer.body["code"].as_str().unwrap_or_default()
}

fn held(engine: &Engine) -> i64 {
    engine.with_state(|state| {
        let positions = &state.practice.book.positions;
        positions.iter().map(|position| position.net_qty).sum()
    })
}

#[test]
fn the_parts_of_an_order_count_as_one_entry_and_stop_at_its_size() {
    let (engine, world) = ready();
    let started = send(&engine, &world, &first(10, 30));
    assert_eq!(started.status, StatusCode::OK, "{:?}", started.body);
    for _ in 0..2 {
        let part = send(&engine, &world, &next(10, &started));
        assert_eq!(part.status, StatusCode::OK, "{:?}", part.body);
    }
    assert_eq!(held(&engine), 30);
    // The order is whole: another is a new entry, and waits like one.
    let more = send(&engine, &world, &next(10, &started));
    assert_eq!(code(&more), "overtrading_cooldown", "{:?}", more.body);
    assert_eq!(held(&engine), 30);
}

#[test]
fn a_part_larger_than_what_is_left_is_a_new_entry() {
    let (engine, world) = ready();
    let started = send(&engine, &world, &first(10, 30));
    let large = send(&engine, &world, &next(21, &started));
    assert_eq!(code(&large), "overtrading_cooldown", "{:?}", large.body);
    // What was refused took nothing from the order.
    let rest = send(&engine, &world, &next(20, &started));
    assert_eq!(rest.status, StatusCode::OK, "{:?}", rest.body);
}

#[test]
fn only_the_same_order_goes_on() {
    let (engine, world) = ready();
    let started = send(&engine, &world, &first(10, 30));
    let mut delivery = next(10, &started);
    delivery["product"] = json!("CNC");
    let mut unknown = next(10, &started);
    unknown["part_of"] = json!("99999");
    let mut unnamed = next(10, &started);
    unnamed["part_of"] = json!(null);
    for other in [delivery, unknown, unnamed] {
        let refused = send(&engine, &world, &other);
        assert_eq!(code(&refused), "overtrading_cooldown", "{other}");
    }
    // An order that never said it comes in parts has none.
    let (engine, world) = ready();
    let plain = send(&engine, &world, &market("BUY", 10));
    assert_eq!(plain.status, StatusCode::OK);
    let refused = send(&engine, &world, &next(10, &plain));
    assert_eq!(code(&refused), "overtrading_cooldown");
}

#[test]
fn losing_trades_in_a_row_stop_the_parts_too() {
    let (engine, world) = ready();
    let started = send(&engine, &world, &first(10, 30));
    let now = world.with(|w| w.now).unwrap_or_else(open_market);
    engine.with_state(|state| {
        for _ in 0..3 {
            let guard = &mut state.practice.book.overtrading;
            guard.record_trade_result(d("-1"), now);
        }
    });
    let refused = send(&engine, &world, &next(10, &started));
    assert_eq!(code(&refused), "overtrading_paused", "{:?}", refused.body);
}

#[test]
fn the_parts_end_with_the_day() {
    let (engine, world) = ready();
    // Delivery, so nothing is closed in between.
    let mut body = first(10, 30);
    body["product"] = json!("CNC");
    let started = send(&engine, &world, &body);
    assert_eq!(started.status, StatusCode::OK, "{:?}", started.body);
    let later = IstDateTime::from_unix_millis(open_market().unix_millis() + 86_400_000);
    let later = later.expect("a day later");
    world.with(|w| w.now = Some(later));
    tick(&engine, &world);
    let mut part = next(10, &started);
    part["product"] = json!("CNC");
    let counted = send(&engine, &world, &part);
    assert_eq!(counted.status, StatusCode::OK, "{:?}", counted.body);
    // It was a new entry, so the one after it waits.
    let refused = send(&engine, &world, &part);
    assert_eq!(code(&refused), "overtrading_cooldown", "{:?}", refused.body);
}

#[test]
fn parts_that_close_and_then_open_count_once() {
    let (engine, world) = ready();
    world.with(|w| w.unit_margin = Some(d("100")));
    let bought = send(&engine, &world, &market("BUY", 10));
    assert_eq!(bought.status, StatusCode::OK, "{:?}", bought.body);
    // Past the wait after buying.
    let later = IstDateTime::from_unix_millis(open_market().unix_millis() + 61_000);
    world.with(|w| w.now = Some(later.expect("a minute later")));
    tick(&engine, &world);
    let sale = || {
        let mut body = market("SELL", 10);
        body["instrument"] = json!("NSE:2885");
        body
    };
    let mut body = sale();
    body["parts_total"] = json!(30);
    let started = send(&engine, &world, &body);
    assert_eq!(started.status, StatusCode::OK, "{:?}", started.body);
    let mut part = sale();
    part["part_of"] = started.body["order_id"].clone();
    for _ in 0..2 {
        let opened = send(&engine, &world, &part);
        assert_eq!(opened.status, StatusCode::OK, "{:?}", opened.body);
    }
    assert_eq!(held(&engine), -20);
}

#[test]
fn the_size_of_an_order_in_parts_must_be_a_whole_number_past_its_first() {
    let (engine, world) = ready();
    for total in [json!("many"), json!(-5), json!(10), json!(0)] {
        let mut body = market("BUY", 10);
        body["parts_total"] = total;
        let refused = send(&engine, &world, &body);
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{body}");
    }
    assert_eq!(held(&engine), 0);
}
