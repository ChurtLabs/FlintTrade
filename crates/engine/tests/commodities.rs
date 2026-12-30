//! MCX and currency contracts in Practice: a lot is counted in price units, a sale first
//! needs no broker's margin, and nobody is left holding one when it ends.

mod support;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::listing::ContractTerms;
use flinttrade_engine::{Engine, Response};
use http::StatusCode;
use serde_json::{Value, json};
use support::*;
use time::macros::{date, time};
use time::{Date, Time};

/// Expires on Thursday 31 December; its three delivery days start on the
/// 29th, so the 28th is the last day in it.
const ZINC: &str = "ZINCMINI31DEC26FUT";
/// Ends in money on 18 January.
const CRUDE: &str = "CRUDEOILM18JAN27FUT";
/// Its lot of 5,000 kg is more units than MCX's old cap on one order.
const LEAD: &str = "LEAD29JAN27FUT";
/// Trades until 12:30 on Tuesday 29 December.
const DOLLAR: &str = "USDINR29DEC26FUT";
const CRUDE_CALL: &str = "CRUDEOILM14JAN276000CE";

fn ready(day: Date, at: Time) -> (Engine, Shared) {
    let (engine, world) = support::engine();
    world.with(|w| {
        w.now = Some(IstDateTime::new(day, at));
        w.unit_margin = None;
        for (symbol, lot_size) in [
            (ZINC, 1_000),
            (CRUDE, 10),
            (CRUDE_CALL, 10),
            (LEAD, 5_000),
            (DOLLAR, 1_000),
        ] {
            w.terms.insert(
                format!("{}:{symbol}", on(symbol)),
                ContractTerms {
                    lot_size,
                    freeze: None,
                },
            );
        }
    });
    (engine, world)
}

fn on(symbol: &str) -> &'static str {
    if symbol == DOLLAR { "CDS" } else { "MCX" }
}

fn tick(engine: &Engine, world: &Shared, symbol: &str, price: &str) {
    let now = world.with(|w| w.now).expect("now");
    engine.on_tick(on(symbol), symbol, d(price), now);
}

fn send(engine: &Engine, world: &Shared, symbol: &str, action: &str, quantity: u32) -> Response {
    world.with(|w| w.monotonic += Decimal::ONE);
    // No market order goes on an option.
    let option = symbol == CRUDE_CALL;
    let body: Value = json!({
        "symbol": symbol, "exchange": on(symbol), "action": action, "quantity": quantity,
        "product": "NRML", "order_type": if option { "LIMIT" } else { "MARKET" },
        "price": if option { 150 } else { 0 },
        "broker": "upstox", "account_id": "A1"
    });
    engine.handle(&post(PLACE, Some(&practice_token()), &body))
}

fn net(engine: &Engine, symbol: &str) -> i64 {
    engine.with_state(|state| {
        let positions = &state.practice.book.positions;
        positions
            .iter()
            .find(|p| p.symbol == symbol)
            .map_or(0, |p| p.net_qty)
    })
}

#[test]
fn a_future_is_bought_and_sold_first_in_whole_lots() {
    let (engine, world) = ready(date!(2026 - 12 - 22), time!(21:00));
    tick(&engine, &world, CRUDE, "6000");
    let answer = send(&engine, &world, CRUDE, "SELL", 20);
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(net(&engine, CRUDE), -20);
    // FlintTrade's estimate of a broker's margin: 35% of ₹1,20,000.
    let blocked = engine.with_state(|state| state.practice.book.capital.used_margin);
    assert!((d("41500")..d("42500")).contains(&blocked), "{blocked}");
    let part = send(&engine, &world, CRUDE, "SELL", 15);
    assert_eq!(part.status, StatusCode::BAD_REQUEST);
}

#[test]
fn a_large_contracts_lots_fit_in_one_order() {
    let (engine, world) = ready(date!(2026 - 12 - 22), time!(21:00));
    tick(&engine, &world, LEAD, "190");
    let answer = send(&engine, &world, LEAD, "BUY", 5_000);
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(net(&engine, LEAD), 5_000);
}

#[test]
fn an_option_is_bought_but_not_sold_first() {
    let (engine, world) = ready(date!(2026 - 12 - 22), time!(21:00));
    tick(&engine, &world, CRUDE_CALL, "150");
    let refused = send(&engine, &world, CRUDE_CALL, "SELL", 10);
    assert_eq!(
        refused.body["code"], "practice_commodity_option_sale",
        "{:?}",
        refused.body
    );
    let bought = send(&engine, &world, CRUDE_CALL, "BUY", 10);
    assert_eq!(bought.status, StatusCode::OK, "{:?}", bought.body);
    let sold = send(&engine, &world, CRUDE_CALL, "SELL", 10);
    assert_eq!(sold.status, StatusCode::OK, "{:?}", sold.body);
    assert_eq!(net(&engine, CRUDE_CALL), 0);
}

#[test]
fn a_position_is_closed_the_evening_before_its_delivery_days() {
    let day = date!(2026 - 12 - 28);
    let (engine, world) = ready(day, time!(12:00));
    tick(&engine, &world, ZINC, "300");
    let answer = send(&engine, &world, ZINC, "BUY", 1_000);
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(
        answer.body["delivery"]["warning"],
        "This Zinc Mini contract ends with the goods changing hands. \
         Practice closes your position on the evening of 28 December."
    );
    assert!(engine.practice_square_off().closed.is_empty(), "too early");

    world.with(|w| w.now = Some(IstDateTime::new(day, time!(23:25))));
    let waiting = engine.practice_square_off();
    assert_eq!(waiting.needs_price, [format!("MCX:{ZINC}")], "an old price");
    tick(&engine, &world, ZINC, "301");
    assert_eq!(engine.practice_square_off().closed.len(), 1);
    assert_eq!(net(&engine, ZINC), 0);

    let late = send(&engine, &world, ZINC, "BUY", 1_000);
    assert_eq!(late.body["code"], "commodity_ending");
}

#[test]
fn one_kept_past_its_expiry_closes_at_its_last_price() {
    let (engine, world) = ready(date!(2026 - 12 - 22), time!(12:00));
    tick(&engine, &world, ZINC, "300");
    let answer = send(&engine, &world, ZINC, "BUY", 1_000);
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    // FlintTrade was not running until a Saturday after it.
    world.with(|w| w.now = Some(IstDateTime::new(date!(2027 - 01 - 02), time!(10:00))));
    let done = engine.practice_square_off();
    assert_eq!((done.closed.len(), done.needs_price.len()), (1, 0));
    assert_eq!(net(&engine, ZINC), 0);
}

#[test]
fn a_currency_future_is_closed_before_midday_on_its_last_day() {
    let day = date!(2026 - 12 - 29);
    let (engine, world) = ready(day, time!(11:00));
    tick(&engine, &world, DOLLAR, "93.8625");
    let answer = send(&engine, &world, DOLLAR, "SELL", 2_000);
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(
        answer.body["delivery"]["warning"],
        "This US Dollar contract is about to expire. \
         Practice closes your position at 12:15 on 29 December."
    );
    // 3% of ₹1,87,725.
    let blocked = engine.with_state(|state| state.practice.book.capital.used_margin);
    assert!((d("5600")..d("5700")).contains(&blocked), "{blocked}");

    world.with(|w| w.now = Some(IstDateTime::new(day, time!(12:14))));
    tick(&engine, &world, DOLLAR, "93.8600");
    assert!(engine.practice_square_off().closed.is_empty(), "too early");
    world.with(|w| w.now = Some(IstDateTime::new(day, time!(12:15))));
    tick(&engine, &world, DOLLAR, "93.8600");
    assert_eq!(engine.practice_square_off().closed.len(), 1);
    assert_eq!(net(&engine, DOLLAR), 0);

    let late = send(&engine, &world, DOLLAR, "BUY", 1_000);
    assert_eq!(late.body["code"], "commodity_ending");
}
