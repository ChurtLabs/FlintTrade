//! The Practice account's starting money, and starting it again.

mod support;

use flinttrade_engine::practice_account::{CONFIG_PATH, RESET_PATH};
use flinttrade_engine::{Engine, Response};
use http::{Method, StatusCode};
use serde_json::{Value, json};
use support::*;

fn ask(engine: &Engine, path: &str, body: &Value) -> Response {
    engine.handle(&post(path, Some(&practice_token()), body))
}

fn money(answer: &Response) -> (&str, &str) {
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let data = &answer.body["data"];
    (
        data["starting_capital"].as_str().expect("starting"),
        data["current"].as_str().expect("current"),
    )
}

/// An engine with one share of INFY bought at 1500.
fn with_a_position() -> (Engine, Shared) {
    let (engine, world) = engine();
    world.with(|w| w.unit_margin = Some(d("1500")));
    engine.on_tick("NSE", "INFY", d("1500"), open_market());
    let mut body = market("BUY", 1);
    body["symbol"] = json!("INFY");
    body["instrument"] = json!("NSE:INFY");
    let placed = ask(&engine, PLACE, &body);
    assert_eq!(placed.status, StatusCode::OK, "{:?}", placed.body);
    (engine, world)
}

#[test]
fn the_starting_money_moves_by_the_difference_and_keeps_what_is_open() {
    let (engine, _world) = with_a_position();
    let answer = ask(&engine, CONFIG_PATH, &json!({"starting_capital": "500000"}));
    assert_eq!(money(&answer), ("500000", "500000"));
    assert_eq!(engine.with_state(|s| s.practice.book.positions.len()), 1);

    for wrong in [
        json!({}),
        json!({"starting_capital": "999"}),
        json!({"starting_capital": "-5"}),
        json!({"starting_capital": "lots"}),
    ] {
        let answer = ask(&engine, CONFIG_PATH, &wrong);
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{wrong}");
    }
    // The share blocks 1,500.
    let answer = ask(&engine, CONFIG_PATH, &json!({"starting_capital": "1000"}));
    assert_eq!(answer.status, StatusCode::CONFLICT);
    assert_eq!(answer.code(), "practice_money_in_use");
    assert_eq!(
        engine.with_state(|s| s.practice.book.capital.initial),
        d("500000")
    );
}

#[test]
fn starting_again_is_confirmed_and_clears_the_account() {
    let (engine, _world) = with_a_position();
    let counted = engine.with_state(|s| s.practice.book.overtrading.clone());
    let unsure = ask(&engine, RESET_PATH, &json!({}));
    assert_eq!(unsure.code(), "confirm_needed");
    assert_eq!(book_orders(&engine), 1);

    let answer = ask(&engine, RESET_PATH, &json!({"confirm": true}));
    assert_eq!(money(&answer), ("1000000", "1000000"));
    assert_eq!(book_orders(&engine), 0);
    engine.with_state(|s| {
        assert!(s.practice.book.positions.is_empty());
        assert_eq!(s.practice.book.overtrading, counted, "entries stay counted");
    });
}

#[test]
fn a_saved_account_starts_again_too() {
    let dir = tempfile::tempdir().expect("dir");
    let (engine, _world) = engine_trading(&saved_account(dir.path()));
    let answer = ask(&engine, RESET_PATH, &json!({"confirm": true}));
    let (start, current) = money(&answer);
    assert_eq!(start, current);
    let read = engine.handle(&request(
        Method::GET,
        "/v1/sandbox/orders",
        Some(&practice_token()),
        &[],
        &json!({}),
    ));
    assert_eq!(read.body["data"]["orders"], json!([]));
}

#[test]
fn only_a_person_in_practice_changes_it() {
    let (engine, _world) = engine();
    for (path, body) in [
        (CONFIG_PATH, json!({"starting_capital": "500000"})),
        (RESET_PATH, json!({"confirm": true})),
    ] {
        assert!(Engine::routes(&Method::POST, path));
        let nobody = engine.handle(&post(path, None, &body));
        assert_eq!(nobody.status, StatusCode::UNAUTHORIZED);
        let live = engine.handle(&post(path, Some(&live_token()), &body));
        assert_eq!(live.code(), "practice_only");
        let program = engine.handle(&independent_run(post(path, Some(&practice_token()), &body)));
        assert_eq!(program.code(), "person_only");
    }
}
