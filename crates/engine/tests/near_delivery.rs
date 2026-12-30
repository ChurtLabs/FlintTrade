//! A stock's futures and options are settled by giving or taking its shares.
//! Near the expiry an entry carried overnight is warned about it, never
//! refused.

mod support;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::listing::ContractTerms;
use flinttrade_engine::{Engine, Response};
use http::StatusCode;
use serde_json::{Value, json};
use support::*;
use time::macros::{date, time};

const CALL: &str = "RELIANCE29DEC262500CE";

/// The stock's contracts at ₹50, on `day` at 10:30.
fn ready((engine, world): (Engine, Shared), day: time::Date) -> (Engine, Shared) {
    world.with(|w| {
        w.now = Some(IstDateTime::new(day, time!(10:30)));
        w.ltp = Some(d("50"));
        for symbol in [CALL, "RELIANCEDEC26FUT", "RELIANCE28JAN272500CE"] {
            w.terms.insert(
                format!("NFO:{symbol}"),
                ContractTerms {
                    lot_size: 5,
                    freeze: Some(1_000),
                },
            );
        }
    });
    (engine, world)
}

fn order(symbol: &str, action: &str, product: &str) -> Value {
    json!({
        "symbol": symbol, "exchange": "NFO", "action": action, "quantity": 5,
        "product": product, "order_type": "LIMIT", "price": "50", "broker": "upstox",
        "account_id": "A1"
    })
}

fn send(engine: &Engine, world: &Shared, bearer: &str, body: &Value) -> Response {
    world.with(|w| w.monotonic += Decimal::ONE);
    engine.handle(&post(PLACE, Some(bearer), body))
}

#[test]
fn an_entry_carried_into_the_last_four_days_is_told_that_shares_change_hands() {
    for (made, bearer) in [
        (support::engine(), practice_token()),
        (engine_sending(), live_token()),
    ] {
        // Wednesday, four weekdays before Tuesday's expiry.
        let (engine, world) = ready(made, date!(2026 - 12 - 23));
        let answer = send(&engine, &world, &bearer, &order(CALL, "BUY", "NRML"));
        assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
        assert_eq!(
            answer.body["delivery"]["warning"],
            "This RELIANCE contract expires on 29 December and settles in shares, not cash. \
             If it ends in the money, you must pay for all its shares. \
             Until then brokers ask for more margin each day, and can refuse new orders or close it. \
             Close it before expiry if you don't want that."
        );
        // A future takes them whatever the price ends at.
        let answer = send(
            &engine,
            &world,
            &bearer,
            &order("RELIANCEDEC26FUT", "BUY", "NRML"),
        );
        assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
        let warning = answer.body["delivery"]["warning"].as_str().expect("told");
        assert!(
            warning.contains("not cash. You must pay for all its shares. "),
            "{warning}"
        );
    }
}

#[test]
fn nothing_is_said_earlier_or_where_no_share_changes_hands() {
    let quiet = |day, body: &Value| {
        let (engine, world) = ready(support::engine(), day);
        let answer = send(&engine, &world, &practice_token(), body);
        assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
        assert!(answer.body.get("delivery").is_none(), "{:?}", answer.body);
    };
    // Five weekdays before.
    quiet(date!(2026 - 12 - 22), &order(CALL, "BUY", "NRML"));
    // Closed the same day by its product.
    quiet(date!(2026 - 12 - 23), &order(CALL, "BUY", "MIS"));
    // Next month's contract.
    quiet(
        date!(2026 - 12 - 23),
        &order("RELIANCE28JAN272500CE", "BUY", "NRML"),
    );
    // An index settles in cash.
    let mut index = call_buy(65);
    index["product"] = json!("NRML");
    quiet(date!(2026 - 12 - 28), &index);
}

#[test]
fn an_exit_is_not_warned() {
    let (engine, world) = ready(engine_sending(), date!(2026 - 12 - 28));
    world.with(|w| {
        let mut held = position(CALL, "5");
        "NFO".clone_into(&mut held.exchange);
        "NRML".clone_into(&mut held.product);
        w.positions = vec![held];
    });
    let mut exit = order(CALL, "SELL", "NRML");
    exit["exit_only"] = json!(true);
    let answer = send(&engine, &world, &live_token(), &exit);
    assert!(answer.body.get("delivery").is_none(), "{:?}", answer.body);
}

#[test]
fn a_bracket_entry_is_warned_too() {
    let (engine, _world) = ready(engine_sending(), date!(2026 - 12 - 28));
    let body = bracket_body(&json!({
        "entry": order(CALL, "BUY", "NRML"), "stoploss": "49"
    }));
    let answer = engine.handle(&post(BRACKET, Some(&live_token()), &body));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert!(answer.body["delivery"]["warning"].is_string());
}
