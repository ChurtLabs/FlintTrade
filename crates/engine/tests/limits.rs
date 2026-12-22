//! The order cap, Practice's own budget and the smart-order budget: one
//! test per rule of `docs/ORDER_SAFETY.md`, named in
//! `docs/ORDER_SAFETY_RUST.md`.

mod support;

use flinttrade_core::Decimal;
use http::{Method, StatusCode};
use serde_json::json;
use support::*;

// ---------------------------------------------------------------------------
// Rows 99 and 100: the order cap and Practice's own budget
// ---------------------------------------------------------------------------

#[test]
fn the_eleventh_practice_order_in_a_second_is_429_order_rule_blocked() {
    let (engine, world) = engine();
    engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
    engine.on_tick("BSE", "INFY", d("1500"), open_market());
    engine.on_tick("NSE", "TCS", d("3500"), open_market());
    let practice = practice_token();
    for _ in 0..10 {
        let answer = engine.handle(&post(PLACE, Some(&practice), &market("BUY", 1)));
        assert_ne!(answer.status, StatusCode::TOO_MANY_REQUESTS);
    }
    let refused = engine.handle(&post(PLACE, Some(&practice), &market("BUY", 1)));
    assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(refused.code(), "order_rule_blocked");
    assert_eq!(
        refused.message(),
        "Regulation \u{b7} Not placed. Limit is 10 orders per second per exchange. Retry in 1 second."
    );
    assert_eq!(
        refused.body["rule_results"][0]["rule_id"],
        "order-rate-threshold"
    );

    // Modify and cancel share the budget and name their own action.
    let modify = engine.handle(&post(
        MODIFY,
        Some(&practice),
        &json!({"order_id": "1", "exchange": "NSE", "price": "2400"}),
    ));
    assert_eq!(
        modify.message(),
        "Regulation \u{b7} Not modified. Limit is 10 orders per second per exchange. Retry in 1 second."
    );
    let cancel = engine.handle(&post(CANCEL, Some(&practice), &json!({"order_id": "1"})));
    assert_eq!(
        cancel.message(),
        "Regulation \u{b7} Not cancelled. Limit is 10 orders per second per exchange. Retry in 1 second.",
        "the exchange is read from the order it cancels"
    );

    // Another exchange has its own budget; a second later NSE is open again.
    let mut bse = market("BUY", 1);
    bse["exchange"] = json!("BSE");
    bse["symbol"] = json!("INFY");
    assert_eq!(
        engine.handle(&post(PLACE, Some(&practice), &bse)).status,
        StatusCode::OK
    );
    world.with(|w| w.monotonic = Decimal::ONE);
    let mut tcs = market("BUY", 1);
    tcs["symbol"] = json!("TCS");
    assert_eq!(
        engine.handle(&post(PLACE, Some(&practice), &tcs)).status,
        StatusCode::OK
    );
}

#[test]
fn practice_spends_its_own_budget_not_a_live_brokers() {
    let (engine, _world) = engine();
    engine.with_state(|state| {
        for _ in 0..10 {
            assert!(
                state
                    .practice
                    .rate
                    .admit("upstox", Some("NSE"), Decimal::ZERO)
                    .is_ok()
            );
        }
    });
    engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
    let answer = engine.handle(&post(PLACE, Some(&practice_token()), &market("BUY", 1)));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
}

// ---------------------------------------------------------------------------
// Row 101: smart orders, 2 a second per user and 20 for the process
// ---------------------------------------------------------------------------

#[test]
fn smart_orders_are_held_to_two_a_second_per_user_and_twenty_for_the_process() {
    let (engine, world) = engine();
    let user = practice_token();
    for _ in 0..2 {
        assert_eq!(
            engine.handle(&post(SMART, Some(&user), &json!({}))).status,
            StatusCode::NOT_IMPLEMENTED
        );
    }
    let third = engine.handle(&post(SMART, Some(&user), &json!({})));
    assert_eq!(third.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(third.message(), "Rate limit exceeded");
    assert_eq!(third.headers, vec![("Retry-After", "1".to_owned())]);

    world.with(|w| w.monotonic = Decimal::from(10));
    let mut served = 0;
    for n in 0..30 {
        let someone =
            token(&json!({"mode": "practice", "sub": format!("u{n}"), "type": "session"}));
        if engine
            .handle(&post(SMART, Some(&someone), &json!({})))
            .status
            != StatusCode::TOO_MANY_REQUESTS
        {
            served += 1;
        }
    }
    assert_eq!(served, 20, "twenty a second for the process");

    // Headers a client chooses do not mint a new budget.
    world.with(|w| w.monotonic = Decimal::from(20));
    let mut anonymous = 0;
    for n in 0..5 {
        let answer = engine.handle(&request(
            Method::POST,
            SMART,
            None,
            &[("X-User-ID", &format!("x{n}"))],
            &json!({}),
        ));
        if answer.status != StatusCode::TOO_MANY_REQUESTS {
            anonymous += 1;
        }
    }
    assert_eq!(anonymous, 2);
}
