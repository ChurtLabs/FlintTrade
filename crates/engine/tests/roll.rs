//! A Practice future or option rolled to a later expiry: closed and opened
//! again as one order, or left as it was.

mod support;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::listing::ContractTerms;
use flinttrade_engine::{Engine, Response};
use http::StatusCode;
use serde_json::{Value, json};
use support::*;
use time::macros::date;

const PLACE: &str = "/api/v1/orders/place";
const ROLL: &str = "/api/v1/orders/roll";
const EXPIRIES: &str = "/api/v1/orders/roll-expiries";
const DEC: &str = "NIFTY29DEC26FUT";
const JAN: &str = "NIFTY26JAN27FUT";
const FEB: &str = "NIFTY23FEB27FUT";

/// An account long 130 units of the December future.
fn holding(side: &str) -> (Engine, Shared) {
    let (engine, world) = support::engine();
    world.with(|w| {
        w.unit_margin = Some(d("100"));
        for (symbol, key) in [(DEC, "NSE_FO|1"), (JAN, "NSE_FO|2"), (FEB, "NSE_FO|3")] {
            w.keys.insert(format!("NFO:{symbol}"), key.to_owned());
            let terms = ContractTerms {
                lot_size: 65,
                freeze: Some(1_800),
            };
            w.terms.insert(format!("NFO:{symbol}"), terms);
        }
        w.later.insert(
            format!("NFO:{DEC}"),
            vec![
                (date!(2027 - 01 - 26), JAN.to_owned()),
                (date!(2027 - 02 - 23), FEB.to_owned()),
            ],
        );
    });
    tick(&engine, &world, DEC, "24000");
    tick(&engine, &world, JAN, "24100");
    let entry = json!({
        "symbol": DEC, "exchange": "NFO", "action": side, "quantity": 130,
        "product": "NRML", "order_type": "MARKET", "price": 0, "instrument": "NFO:1",
    });
    let placed = send(&engine, &world, PLACE, &entry);
    assert!(placed.status.is_success(), "{:?}", placed.body);
    (engine, world)
}

fn tick(engine: &Engine, world: &Shared, symbol: &str, price: &str) {
    let now = world.with(|w| w.now).unwrap_or_else(open_market);
    engine.on_tick("NFO", symbol, d(price), now);
}

/// Past the wait between entries, with both prices still fresh.
fn wait(engine: &Engine, world: &Shared) {
    let now = world.with(|w| w.now).unwrap_or_else(open_market);
    let later = IstDateTime::from_offset(now.as_offset() + time::Duration::seconds(61));
    world.with(|w| w.now = Some(later));
    tick(engine, world, DEC, "24000");
    tick(engine, world, JAN, "24100");
}

fn send(engine: &Engine, world: &Shared, path: &str, body: &Value) -> Response {
    world.with(|w| w.monotonic += Decimal::ONE);
    engine.handle(&post(path, Some(&practice_token()), body))
}

fn to(symbol: &str) -> Value {
    json!({"exchange": "NFO", "symbol": DEC, "to": symbol})
}

fn net(engine: &Engine) -> [i64; 2] {
    engine.with_state(|state| {
        [DEC, JAN].map(|symbol| {
            let positions = &state.practice.book.positions;
            let held = positions.iter().find(|held| held.symbol == symbol);
            held.map_or(0, |held| held.net_qty)
        })
    })
}

#[test]
fn a_position_moves_whole_or_in_part_to_a_later_expiry_on_its_own_side() {
    for (side, sign) in [("BUY", 1), ("SELL", -1)] {
        let (engine, world) = holding(side);
        wait(&engine, &world);
        let mut part = to(JAN);
        part["quantity"] = json!(65);
        let rolled = send(&engine, &world, ROLL, &part);
        assert_eq!(rolled.status, StatusCode::OK, "{:?}", rolled.body);
        assert_eq!(rolled.body["orders"].as_array().map(Vec::len), Some(2));
        assert_eq!(net(&engine), [65 * sign, 65 * sign]);
        wait(&engine, &world);
        let rest = send(&engine, &world, ROLL, &to(JAN));
        assert_eq!(rest.status, StatusCode::OK, "{:?}", rest.body);
        assert_eq!(net(&engine), [0, 130 * sign]);
    }
}

#[test]
fn the_later_expiries_are_listed() {
    let (engine, world) = holding("BUY");
    let listed = send(&engine, &world, EXPIRIES, &to(""));
    assert_eq!(listed.status, StatusCode::OK);
    assert_eq!(
        listed.body["data"]["expiries"],
        json!([
            {"expiry": "2027-01-26", "symbol": JAN},
            {"expiry": "2027-02-23", "symbol": FEB},
        ])
    );
}

#[test]
fn the_limits_are_read_with_the_old_contract_closed() {
    let (engine, world) = holding("BUY");
    wait(&engine, &world);
    // Either contract fits in the account on its own, and both do not.
    engine.with_state(|state| {
        let book = &mut state.practice.book;
        for held in &mut book.positions {
            held.unit_margin = Some(d("4000"));
        }
        book.capital.used_margin = d("520000");
    });
    world.with(|w| w.unit_margin = Some(d("4000")));
    let rolled = send(&engine, &world, ROLL, &to(JAN));
    assert_eq!(rolled.status, StatusCode::OK, "{:?}", rolled.body);
    assert_eq!(net(&engine), [0, 130]);
}

#[test]
fn a_new_contract_that_is_refused_leaves_the_old_one_open_and_closable() {
    let (engine, world) = holding("BUY");
    wait(&engine, &world);
    let held = engine.with_state(|state| state.practice.book.capital.clone());
    // The new contract's margin is past the whole account.
    world.with(|w| w.unit_margin = Some(d("1000000")));
    let refused = send(&engine, &world, ROLL, &to(JAN));
    assert!(!refused.status.is_success());
    assert_eq!(refused.body["leg"], 1, "{:?}", refused.body);
    assert_eq!(net(&engine), [130, 0]);
    engine.with_state(|state| {
        assert_eq!(state.practice.book.capital, held);
        assert_eq!(state.practice.book.orders.len(), 1, "only the entry");
    });
    // February has no price.
    world.with(|w| w.unit_margin = Some(d("100")));
    let refused = send(&engine, &world, ROLL, &to(FEB));
    assert!(!refused.status.is_success());
    assert_eq!(net(&engine), [130, 0]);
    // Straight after the refusals it still closes.
    let close = json!({
        "symbol": DEC, "exchange": "NFO", "action": "SELL", "quantity": 130,
        "product": "NRML", "order_type": "MARKET", "price": 0, "instrument": "NFO:1",
    });
    let closed = send(&engine, &world, PLACE, &close);
    assert!(closed.status.is_success(), "{:?}", closed.body);
    assert_eq!(net(&engine), [0, 0]);
}

#[test]
fn only_an_open_carried_forward_position_rolls_and_only_later() {
    let (engine, world) = holding("BUY");
    wait(&engine, &world);
    let with = |key: &str, value: Value| {
        let mut body = to(JAN);
        body[key] = value;
        body
    };
    for (body, code) in [
        (to(DEC), "roll_expiry_unknown"),
        (to("BANKNIFTY26JAN27FUT"), "roll_expiry_unknown"),
        (to(""), "roll_invalid"),
        (json!({}), "roll_invalid"),
        (with("quantity", json!(195)), "roll_quantity"),
        (with("symbol", json!(JAN)), "roll_expiry_unknown"),
    ] {
        let refused = send(&engine, &world, ROLL, &body);
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(refused.body["code"], code, "{body}");
    }
    engine.with_state(|state| state.practice.book.positions.clear());
    let none = send(&engine, &world, ROLL, &to(JAN));
    assert_eq!(none.status, StatusCode::NOT_FOUND);
    assert_eq!(none.body["code"], "roll_no_position");
}

#[test]
fn live_and_a_signed_out_caller_roll_nothing() {
    let (engine, world) = holding("BUY");
    for path in [ROLL, EXPIRIES] {
        let live = engine.handle(&post(path, Some(&live_token()), &to(JAN)));
        assert_eq!(live.status, StatusCode::FORBIDDEN);
        assert_eq!(live.body["code"], "roll_practice_only");
        let nobody = engine.handle(&post(path, None, &to(JAN)));
        assert_eq!(nobody.status, StatusCode::UNAUTHORIZED);
    }
    world.with(|w| assert!(w.sent.is_empty()));
    assert_eq!(net(&engine), [130, 0]);
}
