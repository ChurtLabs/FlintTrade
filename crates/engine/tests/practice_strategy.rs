//! The way in for a user's strategy at work: single orders on the Practice
//! account, and nothing else.

mod support;

use flinttrade_core::Decimal;
use flinttrade_engine::live::Verdict;
use flinttrade_engine::{Engine, InProcess, Response};
use http::{Method, StatusCode};
use serde_json::{Value, json};
use support::*;

/// An order from a strategy that says it is for `mode`, with `bearer`.
fn sent(
    engine: &Engine,
    world: &Shared,
    (mode, bearer): (&str, Option<&str>),
    path: &str,
    body: &Value,
) -> Response {
    world.with(|w| w.monotonic += Decimal::ONE);
    let headers = [("X-FlintTrade-Mode", mode)];
    let mut request = request(Method::POST, path, bearer, &headers, body);
    request.in_process = Some(InProcess::PracticeStrategy);
    engine.handle(&request)
}

fn practice(engine: &Engine, world: &Shared, path: &str, body: &Value) -> Response {
    sent(engine, world, ("practice", None), path, body)
}

#[test]
fn it_places_and_cancels_on_the_practice_account() {
    let (engine, world) = engine();
    engine.on_tick("NSE", "RELIANCE", d("2510"), open_market());
    let bought = practice(&engine, &world, PLACE, &market("BUY", 1));
    assert_eq!(bought.status, StatusCode::OK, "{:?}", bought.body);
    assert_eq!(world.with(|w| w.proposals[0].source), "automation");

    // Another share, as the wait after a trade holds for a strategy too.
    let mut waits = limit_buy(1);
    waits["symbol"] = json!("INFY");
    let resting = practice(&engine, &world, PLACE, &waits);
    assert_eq!(resting.status, StatusCode::OK, "{:?}", resting.body);
    let id = json!({"order_id": resting.body["order_id"]});
    let cancelled = practice(&engine, &world, CANCEL, &id);
    assert_eq!(cancelled.status, StatusCode::OK, "{:?}", cancelled.body);
}

#[test]
fn it_never_reaches_live() {
    let (engine, world) = engine_sending();
    engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
    let live = live_token();
    for (said, path) in [
        (("live", None), PLACE),
        (("live", Some(live.as_str())), PLACE),
        (("practice", Some(live.as_str())), PLACE),
        (("", None), PLACE),
        (("live", Some(live.as_str())), CANCEL),
        (("practice", None), ROUTED_PLACE),
        (("live", Some(live.as_str())), ROUTED_PLACE),
    ] {
        let answer = sent(&engine, &world, said, path, &market("BUY", 1));
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{said:?} {path}");
        assert_eq!(answer.code(), "strategy_practice_only", "{said:?} {path}");
    }
    assert!(world.with(|w| w.sent.is_empty()), "nothing left for Live");
    assert_eq!(book_orders(&engine), 0);
}

#[test]
fn it_reaches_no_route_across_the_account() {
    let (engine, world) = engine();
    for path in [MODIFY, CANCEL_ALL, EXIT_ALL, BRACKET, SMART] {
        let answer = practice(&engine, &world, path, &market("BUY", 1));
        assert_eq!(answer.code(), "strategy_practice_only", "{path}");
    }
}

#[test]
fn the_kill_switch_holds_its_entries_and_lets_it_close() {
    let (engine, world) = engine();
    engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
    let bought = practice(&engine, &world, PLACE, &market("BUY", 1));
    assert_eq!(bought.status, StatusCode::OK, "{:?}", bought.body);
    latch(&engine);
    let more = practice(&engine, &world, PLACE, &market("BUY", 1));
    assert!(more.status.is_client_error(), "{:?}", more.body);
    let mut out = market("SELL", 1);
    out["exit_only"] = json!(true);
    let sold = practice(&engine, &world, PLACE, &out);
    assert_eq!(sold.status, StatusCode::OK, "{:?}", sold.body);
}

#[test]
fn an_entry_waits_on_the_decision_model_like_other_automation() {
    let (engine, world) = engine();
    engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
    world.with(|w| {
        w.decision = Some(Verdict {
            allow: false,
            reason: "no".to_owned(),
            applied_quantity: 0,
            max_quantity: Some(0),
        });
    });
    let answer = practice(&engine, &world, PLACE, &market("BUY", 1));
    assert!(!answer.status.is_success(), "{:?}", answer.body);
    assert_eq!(book_orders(&engine), 0);
}

#[test]
fn it_has_a_budget_of_its_own() {
    let (engine, world) = engine();
    let mut refused = 0;
    for _ in 0..40 {
        let mut order = request(
            Method::POST,
            CANCEL,
            None,
            &[("X-FlintTrade-Mode", "practice")],
            &json!({"order_id": "1"}),
        );
        order.in_process = Some(InProcess::PracticeStrategy);
        refused += usize::from(engine.handle(&order).status == StatusCode::TOO_MANY_REQUESTS);
    }
    assert!(refused > 0);
    // The user's own orders are not held up by it.
    engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
    world.with(|w| w.monotonic += Decimal::ONE);
    let own = engine.handle(&post(PLACE, Some(&practice_token()), &market("BUY", 1)));
    assert_eq!(own.status, StatusCode::OK, "{:?}", own.body);
}
