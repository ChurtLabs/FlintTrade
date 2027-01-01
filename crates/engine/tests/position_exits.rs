//! Where one Practice position closes by itself: a stop, a target and a time
//! of day, for all of it or a part, set on it or sent with its entry.

mod support;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::listing::ContractTerms;
use flinttrade_engine::{Engine, Response};
use flinttrade_store::order_limits::OrderLimitsDb;
use http::{Method, StatusCode};
use serde_json::{Value, json};
use support::*;
use time::macros::{date, time};

const EXITS: &str = "/api/v1/position-exits";
const BRACKET: &str = "/api/v1/orders/bracket";

fn ask(engine: &Engine, method: Method, path: &str, body: &Value) -> Response {
    engine.handle(&request(method, path, Some(&practice_token()), &[], body))
}

fn later(world: &Shared, seconds: i64) -> IstDateTime {
    let now =
        IstDateTime::from_offset(open_market().as_offset() + time::Duration::seconds(seconds));
    world.with(|w| w.now = Some(now));
    now
}

fn tick(engine: &Engine, world: &Shared, price: &str) {
    let now = world.with(|w| w.now).unwrap_or_else(open_market);
    engine.on_tick("NSE", "INFY", d(price), now);
}

/// An order for `quantity` of INFY with the last price at `price`.
fn order(engine: &Engine, world: &Shared, action: &str, quantity: i64, price: &str) -> Value {
    world.with(|w| {
        w.monotonic += Decimal::ONE;
        w.unit_margin = Some(d("200"));
    });
    tick(engine, world, price);
    let mut body = market(action, quantity);
    body["symbol"] = json!("INFY");
    body["instrument"] = json!("NSE:INFY");
    body
}

fn trade(engine: &Engine, world: &Shared, action: &str, quantity: i64, price: &str) {
    let body = order(engine, world, action, quantity, price);
    let placed = engine.handle(&post(PLACE, Some(&practice_token()), &body));
    assert_eq!(placed.status, StatusCode::OK, "{:?}", placed.body);
}

/// An exit on INFY with `more` in its body.
fn set(engine: &Engine, more: &Value) -> Response {
    let mut body = json!({"exchange": "NSE", "symbol": "INFY", "product": "MIS"});
    let fields = more.as_object().expect("object").clone();
    body.as_object_mut().expect("object").extend(fields);
    ask(engine, Method::POST, EXITS, &body)
}

/// Sets it and answers its number.
fn made(engine: &Engine, more: &Value) -> i64 {
    let made = set(engine, more);
    assert_eq!(made.status, StatusCode::CREATED, "{:?}", made.body);
    made.body["data"]["id"].as_i64().expect("id")
}

fn exits(engine: &Engine) -> Vec<Value> {
    let answer = ask(engine, Method::GET, EXITS, &json!({}));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    answer.body["data"]["exits"]
        .as_array()
        .expect("exits")
        .clone()
}

fn held(engine: &Engine) -> i64 {
    engine.with_state(|state| {
        let held = &state.practice.book.positions;
        held.iter()
            .filter(|p| p.symbol == "INFY")
            .map(|p| p.net_qty)
            .sum()
    })
}

fn resting(engine: &Engine) -> usize {
    engine.with_state(|state| {
        let orders = &state.practice.book.orders;
        let waiting = orders.iter().filter(|o| o.status.code() == "PENDING");
        waiting.count()
    })
}

#[test]
fn a_position_closes_at_its_stop_on_either_side() {
    for (side, near, past) in [("BUY", "981", "980"), ("SELL", "1019", "1020")] {
        let (engine, world) = engine();
        trade(&engine, &world, side, 10, "1000");
        let stop = if side == "BUY" { "980" } else { "1020" };
        let exit = set(&engine, &json!({"stop": stop}));
        assert_eq!(exit.body["data"]["state"], "watching", "{:?}", exit.body);
        tick(&engine, &world, near);
        assert_eq!(held(&engine).abs(), 10);
        tick(&engine, &world, past);
        assert_eq!(held(&engine), 0);
        let exit = &exits(&engine)[0];
        assert_eq!(
            (&exit["state"], &exit["reason"]),
            (&json!("closed"), &json!("stop"))
        );
        assert_eq!(exit["reached_price"], past);
    }
}

#[test]
fn parts_close_at_targets_of_their_own_and_the_rest_at_the_stop() {
    let (engine, world) = engine();
    trade(&engine, &world, "BUY", 10, "1000");
    made(&engine, &json!({"quantity": 4, "target": "1010"}));
    made(&engine, &json!({"quantity": 4, "target": "1020"}));
    made(&engine, &json!({"stop": "990"}));
    tick(&engine, &world, "1012");
    assert_eq!(held(&engine), 6);
    tick(&engine, &world, "1015");
    assert_eq!(held(&engine), 6, "each closes once");
    tick(&engine, &world, "1020");
    assert_eq!(held(&engine), 2);
    tick(&engine, &world, "990");
    assert_eq!(held(&engine), 0);
    let states: Vec<_> = exits(&engine)
        .iter()
        .map(|exit| exit["state"].clone())
        .collect();
    assert_eq!(states, ["closed", "closed", "closed"]);
}

#[test]
fn a_position_closes_at_its_time_with_every_order_on_it() {
    let (engine, world) = engine();
    trade(&engine, &world, "BUY", 10, "1000");
    later(&world, 100);
    let mut more = order(&engine, &world, "BUY", 1, "1000");
    more["order_type"] = json!("LIMIT");
    more["price"] = json!("900");
    let placed = engine.handle(&post(PLACE, Some(&practice_token()), &more));
    assert_eq!(placed.body["order_status"], "PENDING", "{:?}", placed.body);
    made(&engine, &json!({"time": "11:00"}));
    assert_eq!(
        exits(&engine)[0]["at_ms"],
        IstDateTime::new(date!(2026 - 12 - 21), time!(11:00)).unix_millis()
    );

    // 10:59:59, then 11:00 without a price young enough.
    later(&world, 1_799);
    tick(&engine, &world, "1001");
    assert_eq!((held(&engine), resting(&engine)), (10, 1));
    later(&world, 1_930);
    let _ = engine.practice_loss_check();
    assert_eq!(held(&engine), 10);
    assert_eq!(exits(&engine)[0]["state"], "closing");
    later(&world, 1_995);
    assert_eq!(exits(&engine)[0]["state"], "not_closed");
    tick(&engine, &world, "1001");
    assert_eq!((held(&engine), resting(&engine)), (0, 0));
    let exit = &exits(&engine)[0];
    assert_eq!(
        (&exit["state"], &exit["reason"]),
        (&json!("closed"), &json!("time"))
    );
}

#[test]
fn a_time_is_the_next_one_its_market_is_open_at() {
    let (engine, world) = engine();
    trade(&engine, &world, "BUY", 10, "1000");
    // Before now, and after the day's own close.
    for time in ["10:30", "15:20", "9:45", "25:00", "noon"] {
        let refused = set(&engine, &json!({ "time": time }));
        assert_eq!(refused.code(), "position_exit_time", "{time}");
    }
    later(&world, 100);
    let mut carried = order(&engine, &world, "BUY", 5, "1000");
    carried["product"] = json!("CNC");
    let placed = engine.handle(&post(PLACE, Some(&practice_token()), &carried));
    assert_eq!(placed.status, StatusCode::OK, "{:?}", placed.body);
    let exit = set(&engine, &json!({"product": "CNC", "time": "10:00"}));
    let tomorrow = IstDateTime::new(date!(2026 - 12 - 22), time!(10:00));
    assert_eq!(exit.body["data"]["at_ms"], tomorrow.unix_millis());
    world.with(|w| w.session_open = false);
    let refused = set(
        &engine,
        &json!({"product": "CNC", "quantity": 1, "time": "10:00"}),
    );
    assert_eq!(refused.code(), "position_exit_time");
}

#[test]
fn nothing_is_judged_on_an_old_price_or_a_shut_market() {
    let (engine, world) = engine();
    trade(&engine, &world, "BUY", 10, "1000");
    made(&engine, &json!({"stop": "990"}));
    world.with(|w| w.session_open = false);
    tick(&engine, &world, "900");
    assert_eq!(held(&engine), 10);
    assert_eq!(exits(&engine)[0]["state"], "waiting_for_prices");
    world.with(|w| w.session_open = true);
    later(&world, 121);
    let _ = engine.practice_loss_check();
    assert_eq!(held(&engine), 10, "that price is two minutes old");
    tick(&engine, &world, "989");
    assert_eq!(held(&engine), 0);
}

#[test]
fn an_exit_ends_with_its_position() {
    let (engine, world) = engine();
    trade(&engine, &world, "BUY", 10, "1000");
    made(&engine, &json!({"stop": "990", "time": "14:00"}));
    trade(&engine, &world, "SELL", 10, "1000");
    later(&world, 100);
    trade(&engine, &world, "BUY", 10, "1000");
    assert_eq!(exits(&engine)[0]["state"], "ended");
    tick(&engine, &world, "900");
    assert_eq!(held(&engine), 10, "the new position has no stop");

    // Forgotten the next day.
    later(&world, 24 * 3600);
    assert!(exits(&engine).is_empty());
}

#[test]
fn what_would_close_at_once_or_makes_no_sense_is_refused() {
    let (engine, world) = engine();
    assert_eq!(
        set(&engine, &json!({"stop": "990"})).code(),
        "position_exit_not_held"
    );
    trade(&engine, &world, "BUY", 10, "1000");
    for (body, code) in [
        (json!({}), "position_exit_empty"),
        (json!({"stop": "0"}), "position_exit_price"),
        (json!({"stop": "1000"}), "position_exit_reached"),
        (json!({"target": "999"}), "position_exit_reached"),
        (
            json!({"stop": "1005", "target": "1001"}),
            "position_exit_order",
        ),
        (
            json!({"stop": "990", "quantity": 11}),
            "position_exit_quantity",
        ),
        (
            json!({"stop": "990", "quantity": 0}),
            "position_exit_quantity",
        ),
    ] {
        assert_eq!(set(&engine, &body).code(), code, "{body}");
    }
    world.with(|w| {
        let terms = ContractTerms {
            lot_size: 5,
            freeze: None,
        };
        w.terms.insert("NSE:INFY".to_owned(), terms);
    });
    let part = json!({"stop": "990", "quantity": 4});
    assert_eq!(set(&engine, &part).code(), "position_exit_quantity");
    made(&engine, &json!({"stop": "990"}));
    let again = set(&engine, &json!({"stop": "980"}));
    assert_eq!(again.code(), "position_exit_exists");
    made(&engine, &json!({"stop": "995", "quantity": 5}));
}

#[test]
fn only_a_person_on_practice_sets_one() {
    let (engine, world) = engine();
    trade(&engine, &world, "BUY", 10, "1000");
    let body = json!({"exchange": "NSE", "symbol": "INFY", "product": "MIS", "stop": "990"});
    let live = request(Method::POST, EXITS, Some(&live_token()), &[], &body);
    assert_eq!(engine.handle(&live).code(), "position_exit_practice_only");
    let nobody = request(Method::GET, EXITS, None, &[], &json!({}));
    assert_eq!(engine.handle(&nobody).status, StatusCode::UNAUTHORIZED);
    let key = [("X-API-Key", "k")];
    let automated = request(Method::POST, EXITS, Some(&practice_token()), &key, &body);
    assert_eq!(engine.handle(&automated).code(), "person_only");
    assert!(exits(&engine).is_empty());
    let wrong = request(Method::POST, "/api/v1/position-exits/1", None, &[], &body);
    assert_eq!(engine.handle(&wrong).status, StatusCode::METHOD_NOT_ALLOWED);
    for (method, path, ours) in [
        (Method::GET, EXITS, true),
        (Method::PUT, "/api/v1/position-exits/7", true),
        (Method::PUT, "/api/v1/position-exits/x", false),
        (Method::GET, "/api/v1/position-exits/7", false),
    ] {
        assert_eq!(Engine::routes(&method, path), ours, "{method} {path}");
    }
}

#[test]
fn an_exit_is_kept_changed_and_removed() {
    let dir = tempfile::tempdir().expect("dir");
    let account = saved_account(dir.path());
    let limits = dir.path().join("order_limits.sqlite");
    let (engine, world) = engine_with(dir.path(), &account, &limits);
    trade(&engine, &world, "BUY", 10, "1000");
    let id = made(&engine, &json!({"stop": "990", "time": "14:00"}));
    drop(engine);

    let (engine, world) = engine_with(dir.path(), &account, &limits);
    world.with(|w| w.now = Some(open_market()));
    assert_eq!(exits(&engine)[0]["stop"], "990");
    let path = format!("{EXITS}/{id}");
    let changed = ask(&engine, Method::PUT, &path, &json!({"stop": "980"}));
    assert_eq!(changed.status, StatusCode::OK, "{:?}", changed.body);
    assert_eq!(changed.body["data"]["at_ms"], Value::Null);
    tick(&engine, &world, "985");
    assert_eq!(held(&engine), 10);
    let gone = ask(&engine, Method::DELETE, &path, &json!({}));
    assert_eq!(gone.status, StatusCode::OK);
    tick(&engine, &world, "900");
    assert_eq!(held(&engine), 10);
    let gone = ask(&engine, Method::DELETE, &path, &json!({}));
    assert_eq!(gone.code(), "position_exit_not_found");
}

#[test]
fn a_part_closed_just_before_a_stop_of_the_app_is_not_closed_again() {
    let dir = tempfile::tempdir().expect("dir");
    let account = saved_account(dir.path());
    let limits = dir.path().join("order_limits.sqlite");
    let (engine, world) = engine_with(dir.path(), &account, &limits);
    world.with(|w| w.now = Some(open_market()));
    trade(&engine, &world, "BUY", 10, "1000");
    let id = made(&engine, &json!({"stop": "990", "quantity": 4}));
    tick(&engine, &world, "990");
    assert_eq!(held(&engine), 6);
    drop(engine);
    // As if the app had gone before that was written down.
    let db = OrderLimitsDb::open(&limits).expect("open");
    let mut exit = db.position_exits().expect("read")[0].1.clone();
    exit.finished_ms = None;
    db.save_position_exit(id, Some(&exit)).expect("save");
    drop(db);

    let (engine, world) = engine_with(dir.path(), &account, &limits);
    world.with(|w| w.now = Some(open_market()));
    assert_eq!(exits(&engine)[0]["state"], "closing");
    tick(&engine, &world, "989");
    assert_eq!(held(&engine), 6);
    assert_eq!(exits(&engine)[0]["state"], "closed");
}

/// An entry of `quantity` INFY with `more` beside it.
fn bracket(engine: &Engine, entry: &Value, more: &Value) -> Response {
    let mut body = more.clone();
    body["entry"] = entry.clone();
    ask(engine, Method::POST, BRACKET, &body)
}

#[test]
fn an_entry_brings_its_stop_and_target_measured_from_its_fill() {
    let (engine, world) = engine();
    let entry = order(&engine, &world, "BUY", 10, "1000");
    let placed = bracket(
        &engine,
        &entry,
        &json!({"stop_gap": "10", "target_gap": "20"}),
    );
    assert_eq!(placed.status, StatusCode::OK, "{:?}", placed.body);
    assert_eq!(placed.body["price"], "1001.00");
    let exit = &placed.body["exit"];
    assert_eq!(
        (&exit["stop"], &exit["target"]),
        (&json!("991.00"), &json!("1021.00"))
    );
    assert_eq!(
        (&exit["state"], &exit["quantity"]),
        (&json!("watching"), &json!(10))
    );

    // A second entry has its own, and each closes what it brought.
    later(&world, 100);
    let entry = order(&engine, &world, "BUY", 5, "1010");
    let placed = bracket(&engine, &entry, &json!({"stoploss": "1005"}));
    assert_eq!(placed.status, StatusCode::OK, "{:?}", placed.body);
    tick(&engine, &world, "1005");
    assert_eq!(held(&engine), 10);
    tick(&engine, &world, "1021");
    assert_eq!(held(&engine), 0);
}

#[test]
fn a_resting_entry_has_its_exits_once_it_fills_and_none_when_it_is_cancelled() {
    let (engine, world) = engine();
    let mut entry = order(&engine, &world, "SELL", 10, "1000");
    entry["price"] = json!("1010");
    entry["order_type"] = json!("LIMIT");
    let placed = bracket(&engine, &entry, &json!({"stop_gap": "10"}));
    assert_eq!(
        placed.body["exit"]["state"], "waiting_for_entry",
        "{:?}",
        placed.body
    );
    let path = format!("{EXITS}/{}", placed.body["exit"]["id"]);
    let early = ask(&engine, Method::PUT, &path, &json!({"stop": "1100"}));
    assert_eq!(early.code(), "position_exit_waiting");
    tick(&engine, &world, "1010");
    assert_eq!(held(&engine), -10);
    assert_eq!(exits(&engine)[0]["stop"], "1020");
    tick(&engine, &world, "1020");
    assert_eq!(held(&engine), 0);

    later(&world, 100);
    let mut entry = order(&engine, &world, "SELL", 10, "1000");
    entry["price"] = json!("1010");
    entry["order_type"] = json!("LIMIT");
    let placed = bracket(&engine, &entry, &json!({"stop_gap": "10"}));
    assert_eq!(placed.status, StatusCode::OK, "{:?}", placed.body);
    let id = json!({"order_id": placed.body["order_id"]});
    let cancelled = ask(&engine, Method::POST, "/api/v1/orders/cancel", &id);
    assert_eq!(cancelled.status, StatusCode::OK, "{:?}", cancelled.body);
    assert_eq!(exits(&engine).len(), 1, "only the one that closed");
}

#[test]
fn a_bracket_that_makes_no_sense_places_nothing() {
    let (engine, world) = engine();
    let entry = order(&engine, &world, "BUY", 10, "1000");
    for (more, code) in [
        (json!({"stoploss": "1000"}), "exit_wrong_side"),
        (json!({"target": "990"}), "exit_wrong_side"),
        (json!({"stop_gap": "1000"}), "exit_wrong_side"),
        (json!({"stop_gap": "10", "stoploss": "990"}), "exit_twice"),
        (
            json!({"stoploss": "990", "trailing_sl": "5"}),
            "trailing_unsupported",
        ),
        (
            json!({"stoploss": "990", "variety": "gtt"}),
            "gtt_unsupported",
        ),
    ] {
        world.with(|w| w.monotonic += Decimal::ONE);
        assert_eq!(bracket(&engine, &entry, &more).code(), code, "{more}");
    }
    assert_eq!(
        bracket(&engine, &entry, &json!({})).status,
        StatusCode::BAD_REQUEST
    );
    world.with(|w| w.monotonic += Decimal::ONE);
    let mut dear = entry.clone();
    dear["quantity"] = json!(40_000);
    let refused = bracket(&engine, &dear, &json!({"stoploss": "990"}));
    assert!(!refused.status.is_success(), "{:?}", refused.body);
    assert_eq!(held(&engine), 0);
    assert!(exits(&engine).is_empty());
}

#[test]
fn a_bracket_that_closes_a_position_is_placed_without_exits() {
    let (engine, world) = engine();
    trade(&engine, &world, "BUY", 10, "1000");
    let entry = order(&engine, &world, "SELL", 10, "1000");
    // For a sale to open, this stop would be on the wrong side.
    let placed = bracket(&engine, &entry, &json!({"stoploss": "990"}));
    assert_eq!(placed.status, StatusCode::OK, "{:?}", placed.body);
    assert_eq!(placed.body["exit"], Value::Null);
    assert_eq!(held(&engine), 0);
    assert!(exits(&engine).is_empty());
}
