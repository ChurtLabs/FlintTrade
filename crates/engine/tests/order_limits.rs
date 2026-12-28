//! FlintTrade's own order limits: read and changed behind the PIN, kept
//! through a restart, checked on Practice entries as on Live ones, and the
//! two steps of the day's loss.

mod support;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::PracticeStatus;
use flinttrade_engine::{Engine, Response};
use http::{Method, StatusCode};
use serde_json::{Value, json};
use support::*;

const LIMITS: &str = "/api/v1/safety/limits";

fn read(engine: &Engine) -> Response {
    engine.handle(&request(
        Method::GET,
        LIMITS,
        Some(&practice_token()),
        &[],
        &json!({}),
    ))
}

fn change(engine: &Engine, pin: &str, limits: &Value) -> Response {
    engine.handle(&request(
        Method::PUT,
        LIMITS,
        Some(&practice_token()),
        &[],
        &json!({"pin": pin, "limits": limits}),
    ))
}

fn place(engine: &Engine, world: &Shared, body: &Value) -> Response {
    world.with(|w| w.monotonic += Decimal::ONE);
    engine.handle(&post(PLACE, Some(&practice_token()), body))
}

fn minutes_on(minutes: i64) -> IstDateTime {
    IstDateTime::from_offset(open_market().as_offset() + time::Duration::minutes(minutes))
}

/// Buys `quantity` shares of `symbol` at a live price of `price`.
fn hold(engine: &Engine, world: &Shared, symbol: &str, quantity: i64, price: &str) -> Response {
    let now = world.with(|w| w.now).unwrap_or_else(open_market);
    engine.on_tick("NSE", symbol, d(price), now);
    let mut body = market("BUY", quantity);
    body["symbol"] = json!(symbol);
    place(engine, world, &body)
}

fn day(engine: &Engine) -> Value {
    read(engine).body["data"]["practice_day"].clone()
}

#[test]
fn the_limits_are_read_by_anyone_signed_in() {
    let (engine, _world) = engine();
    let answer = read(&engine);
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let data = &answer.body["data"];
    assert_eq!(data["limits"]["lots_per_order"], 5);
    assert_eq!(data["limits"]["loss_pause_pct"], "3");
    assert_eq!(data["changed_ms"], Value::Null);
    assert_eq!(data["ranges"]["margin_pct"]["most"], "100");
    assert_eq!(data["practice_day"]["opening"], "1000000");
    assert_eq!(data["practice_day"]["pauses_at_loss"], "30000");
    assert_eq!(data["practice_day"]["closes_at_loss"], "50000");

    let nobody = engine.handle(&request(Method::GET, LIMITS, None, &[], &json!({})));
    assert_eq!(nobody.status, StatusCode::UNAUTHORIZED);
}

#[test]
fn a_limit_changes_only_from_a_screen_with_the_pin() {
    let (engine, world) = engine();
    let more = json!({"lots_per_order": 8});
    let body = json!({"pin": PIN, "limits": more});
    let ask = |bearer: Option<&str>, headers: &[(&'static str, &str)], body: &Value| {
        engine.handle(&request(Method::PUT, LIMITS, bearer, headers, body))
    };
    let owner = practice_token();
    let key = ask(Some(&owner), &[("X-API-Key", "k")], &body);
    assert_eq!(key.code(), "limits_screen_only");
    let agent = engine.handle(&in_process(request(
        Method::PUT,
        LIMITS,
        Some(&owner),
        &[],
        &body,
    )));
    assert_eq!(agent.code(), "limits_screen_only");
    assert_eq!(ask(None, &[], &body).status, StatusCode::UNAUTHORIZED);
    assert_eq!(world.with(|w| w.pin_tries), 0, "none of them had a try");

    assert_eq!(change(&engine, "0000", &more).code(), "pin_wrong");
    assert_eq!(engine.with_state(|state| state.lots.user), 5);
    let zero = change(&engine, PIN, &json!({"lots_per_order": 0}));
    assert_eq!(zero.code(), "limit_out_of_range");
    assert_eq!(
        zero.message(),
        "Not changed. Lots per order must be from 1 to 500."
    );

    let changed = change(&engine, PIN, &more);
    assert_eq!(changed.status, StatusCode::OK, "{:?}", changed.body);
    assert_eq!(changed.body["data"]["limits"]["lots_per_order"], 8);
    assert_eq!(engine.with_state(|state| state.lots.user), 8);
}

#[test]
fn a_restart_keeps_the_limits_the_wait_and_the_day() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("order_limits.sqlite");
    let (engine, world) = engine_keeping(&path);
    let limits = json!({"entry_wait_seconds": 120, "lots_per_order": 8});
    assert_eq!(change(&engine, PIN, &limits).status, StatusCode::OK);
    let bought = hold(&engine, &world, "RELIANCE", 1, "2500");
    assert_eq!(bought.status, StatusCode::OK, "{:?}", bought.body);
    drop(engine);

    let (engine, world) = engine_keeping(&path);
    assert_eq!(engine.with_state(|state| state.lots.user), 8);
    world.with(|w| w.now = Some(minutes_on(1)));
    let again = hold(&engine, &world, "RELIANCE", 1, "2500");
    assert_eq!(again.code(), "overtrading_cooldown", "{:?}", again.body);
    world.with(|w| w.now = Some(minutes_on(3)));
    let later = hold(&engine, &world, "RELIANCE", 1, "2500");
    assert_eq!(later.status, StatusCode::OK, "{:?}", later.body);
}

#[test]
fn no_entry_goes_in_while_the_limits_cannot_be_read_and_an_exit_does() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("order_limits.sqlite");
    std::fs::write(&path, b"not a database at all, only some text").expect("write");
    let (engine, world) = engine_keeping(&path);
    let refused = hold(&engine, &world, "RELIANCE", 1, "2500");
    assert_eq!(refused.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(refused.code(), "order_limits_unavailable");
    assert_eq!(read(&engine).code(), "order_limits_unavailable");
    let live = engine.handle(&post(PLACE, Some(&live_token()), &limit_buy(1)));
    assert_eq!(live.code(), "order_limits_unavailable");
    world.with(|w| w.positions = vec![position("RELIANCE", "1")]);
    let mut exit = limit_buy(1);
    exit["action"] = json!("SELL");
    let live = engine.handle(&post(PLACE, Some(&live_token()), &exit));
    assert_eq!(live.code(), "live_path_locked", "{:?}", live.body);

    // Readable again, the next entry goes in.
    std::fs::remove_file(&path).expect("remove");
    let placed = hold(&engine, &world, "RELIANCE", 1, "2500");
    assert_eq!(placed.status, StatusCode::OK, "{:?}", placed.body);
}

#[test]
fn a_practice_entry_is_held_to_the_positions_and_margin_limits() {
    let (engine, world) = engine();
    let limits = json!({"open_positions": 2, "margin_pct": 10});
    assert_eq!(change(&engine, PIN, &limits).status, StatusCode::OK);
    for symbol in ["RELIANCE", "TCS"] {
        let bought = hold(&engine, &world, symbol, 1, "2500");
        assert_eq!(bought.status, StatusCode::OK, "{:?}", bought.body);
    }
    let third = hold(&engine, &world, "INFY", 1, "2500");
    assert_eq!(third.code(), "positions_at_limit");
    assert_eq!(
        third.message(),
        "Not placed. You have 2 positions open, and your limit is 2. Close one, or change the limit in Settings."
    );
    // An exit is never held up.
    let out = place(&engine, &world, &{
        let mut body = market("SELL", 1);
        body["symbol"] = json!("TCS");
        body
    });
    assert_eq!(out.status, StatusCode::OK, "{:?}", out.body);

    // 10% of ₹10 lakh is ₹1,00,000: 40 shares at ₹2,500.
    let big = hold(&engine, &world, "INFY", 45, "2500");
    assert_eq!(big.code(), "margin_at_limit", "{:?}", big.body);
    let fits = hold(&engine, &world, "INFY", 30, "2500");
    assert_eq!(fits.status, StatusCode::OK, "{:?}", fits.body);
}

#[test]
fn a_resting_practice_entry_cannot_grow_past_the_margin_limit() {
    let (engine, world) = engine();
    let placed = place(&engine, &world, &{
        let mut body = limit_buy(10);
        body["price"] = json!("2400");
        body
    });
    assert_eq!(placed.status, StatusCode::OK, "{:?}", placed.body);
    let id = placed.body["order_id"].clone();
    assert_eq!(
        change(&engine, PIN, &json!({"margin_pct": 4})).status,
        StatusCode::OK
    );
    let modify = |extra: Value| {
        world.with(|w| w.monotonic += Decimal::ONE);
        let mut body = extra;
        body["order_id"] = id.clone();
        engine.handle(&post(MODIFY, Some(&practice_token()), &body))
    };
    // ₹40,000 is 16 shares at ₹2,400.
    assert_eq!(modify(json!({"quantity": 20})).code(), "margin_at_limit");
    assert_eq!(modify(json!({"quantity": 15})).status, StatusCode::OK);
    assert_eq!(modify(json!({"price": "2450"})).status, StatusCode::OK);
    // Taking units off is never held up.
    let less = json!({"margin_pct": "1", "open_positions": 1});
    assert_eq!(change(&engine, PIN, &less).status, StatusCode::OK);
    assert_eq!(modify(json!({"quantity": 5})).status, StatusCode::OK);
}

#[test]
fn a_day_of_loss_pauses_entries_then_closes_everything() {
    let (engine, world) = engine();
    let bought = hold(&engine, &world, "RELIANCE", 200, "2500");
    assert_eq!(bought.status, StatusCode::OK, "{:?}", bought.body);
    let resting = place(&engine, &world, &{
        let mut body = limit_buy(1);
        body["symbol"] = json!("TCS");
        body["price"] = json!("100");
        body
    });
    assert_eq!(resting.status, StatusCode::OK, "{:?}", resting.body);

    // About ₹32,500 down on ₹10 lakh: past 3%, short of 5%.
    let _ = engine.on_tick("NSE", "RELIANCE", d("2340"), open_market());
    let paused = day(&engine);
    assert_eq!(
        (&paused["paused"], &paused["closed"]),
        (&json!(true), &json!(false))
    );
    let entry = hold(&engine, &world, "INFY", 1, "1500");
    assert_eq!(entry.code(), "daily_loss_pause_active", "{:?}", entry.body);

    // A better price does not lift the pause.
    let _ = engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
    assert_eq!(day(&engine)["paused"], true);
    // Selling is still open.
    let out = place(&engine, &world, &market("SELL", 20));
    assert_eq!(out.status, StatusCode::OK, "{:?}", out.body);

    // Past ₹50,000 everything closes at the live price.
    let _ = engine.on_tick("NSE", "RELIANCE", d("2200"), open_market());
    engine.with_state(|state| {
        let book = &state.practice.book;
        assert!(book.positions.iter().all(|held| held.net_qty == 0));
        assert!(
            book.orders
                .iter()
                .all(|order| order.status != PracticeStatus::Pending)
        );
    });
    assert_eq!(day(&engine)["closed"], true);
    let entry = hold(&engine, &world, "INFY", 1, "1500");
    assert_eq!(entry.code(), "daily_loss_hard_stop_active");

    // Tomorrow starts on what is left, with nothing latched.
    world.with(|w| w.now = Some(minutes_on(24 * 60)));
    let tomorrow = day(&engine);
    assert_eq!(
        (&tomorrow["paused"], &tomorrow["pnl"]),
        (&json!(false), &json!("0"))
    );
    let entry = hold(&engine, &world, "INFY", 1, "1500");
    assert_eq!(entry.status, StatusCode::OK, "{:?}", entry.body);
}

#[test]
fn what_has_no_live_price_is_closed_on_a_later_check() {
    let (engine, world) = engine();
    for symbol in ["RELIANCE", "TCS"] {
        let bought = hold(&engine, &world, symbol, 100, "2500");
        assert_eq!(bought.status, StatusCode::OK, "{:?}", bought.body);
    }
    let later = minutes_on(10);
    world.with(|w| w.now = Some(later));
    let _ = engine.on_tick("NSE", "RELIANCE", d("1990"), later);
    let open = || {
        engine.with_state(|state| {
            let book = &state.practice.book;
            let held = book.positions.iter().filter(|held| held.net_qty != 0);
            held.map(|held| held.symbol.clone()).collect::<Vec<_>>()
        })
    };
    assert_eq!(open(), ["TCS"], "its last price is ten minutes old");
    let tried = engine.practice_loss_check().expect("tried");
    assert_eq!(tried.needs_price, ["NSE:TCS"]);
    let _ = engine.on_tick("NSE", "TCS", d("2499"), later);
    assert!(open().is_empty());
    assert_eq!(engine.practice_loss_check(), None);
}

#[test]
fn an_entry_is_warned_when_one_percent_could_lose_more_than_the_pause() {
    let (engine, world) = engine();
    let small = hold(&engine, &world, "RELIANCE", 10, "2500");
    assert_eq!(small.body.get("one_percent_move"), None);
    assert_eq!(
        change(&engine, PIN, &json!({"loss_pause_pct": "0.1"})).status,
        StatusCode::OK
    );
    // ₹1,000 pauses; 60 shares of ₹2,500 move ₹1,500 on 1%.
    let big = hold(&engine, &world, "TCS", 50, "2500");
    assert_eq!(big.status, StatusCode::OK, "{:?}", big.body);
    assert_eq!(
        big.body["one_percent_move"]["warning"],
        "A 1% move against you could lose about \u{20b9}1,500. New orders stop for the day at a loss of \u{20b9}1,000."
    );
}

fn stop(symbol: &str, quantity: i64, at: &str) -> Value {
    let mut body = limit_buy(quantity);
    body["symbol"] = json!(symbol);
    body["action"] = json!("SELL");
    body["order_type"] = json!("SL");
    body["price"] = json!(at);
    body["trigger_price"] = json!(at);
    body
}

/// What is open, and how many orders rest.
fn standing(engine: &Engine) -> (Vec<(String, i64)>, usize) {
    engine.with_state(|state| {
        let book = &state.practice.book;
        let open = book.positions.iter().filter(|held| held.net_qty != 0);
        let resting = |order: &&flinttrade_core::practice::PracticeOrder| {
            order.status == PracticeStatus::Pending
        };
        (
            open.map(|held| (held.symbol.clone(), held.net_qty))
                .collect(),
            book.orders.iter().filter(resting).count(),
        )
    })
}

#[test]
fn a_position_that_cannot_be_closed_yet_keeps_its_stop_and_closes_the_next_day() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("order_limits.sqlite");
    let (engine, world) = engine_keeping(&path);
    for symbol in ["RELIANCE", "TCS"] {
        let bought = hold(&engine, &world, symbol, 100, "2500");
        assert_eq!(bought.status, StatusCode::OK, "{:?}", bought.body);
    }
    let rests = place(&engine, &world, &stop("RELIANCE", 100, "2400"));
    assert_eq!(rests.status, StatusCode::OK, "{:?}", rests.body);
    let later = minutes_on(10);
    world.with(|w| w.now = Some(later));
    let _ = engine.on_tick("NSE", "TCS", d("1990"), later);
    assert_eq!(standing(&engine), (vec![("RELIANCE".to_owned(), 100)], 1));

    // The next day, a new entry waits for the close; then it finishes.
    let next = minutes_on(24 * 60);
    world.with(|w| w.now = Some(next));
    let entry = hold(&engine, &world, "INFY", 1, "1500");
    assert_eq!(entry.code(), "daily_loss_hard_stop_active");
    assert_eq!(day(&engine)["closed"], true);
    let _ = engine.on_tick("NSE", "RELIANCE", d("2450"), next);
    assert_eq!(standing(&engine), (Vec::new(), 0));
    assert_eq!(engine.practice_loss_check(), None);
    let entry = hold(&engine, &world, "INFY", 1, "1500");
    assert_eq!(entry.status, StatusCode::OK, "{:?}", entry.body);
}

#[test]
fn an_unfinished_close_outlives_a_restart() {
    let dir = tempfile::tempdir().expect("dir");
    let db = flinttrade_store::order_limits::OrderLimitsDb::open(
        &dir.path().join("order_limits.sqlite"),
    )
    .expect("db");
    let closing = flinttrade_core::safety::daily::Effect {
        freeze: Some(d("1000000")),
        latch: Some(flinttrade_core::safety::daily::Latch::HardStop),
    };
    let yesterday = minutes_on(-24 * 60).date();
    db.apply_day("practice:default", yesterday, closing)
        .expect("saved");
    drop(db);
    let (engine, world) = engine_keeping(&dir.path().join("order_limits.sqlite"));
    let entry = hold(&engine, &world, "INFY", 1, "1500");
    assert_eq!(entry.code(), "daily_loss_hard_stop_active");
    // Nothing is held, so the next check finds it finished.
    assert_eq!(engine.practice_loss_check(), None);
    let entry = hold(&engine, &world, "INFY", 1, "1500");
    assert_eq!(entry.status, StatusCode::OK, "{:?}", entry.body);
}

#[test]
fn an_exit_goes_in_while_paused_whatever_else_rests_to_close_it() {
    let (engine, world) = engine();
    let bought = hold(&engine, &world, "RELIANCE", 200, "2500");
    assert_eq!(bought.status, StatusCode::OK, "{:?}", bought.body);
    let first = place(&engine, &world, &stop("RELIANCE", 200, "2300"));
    assert_eq!(first.status, StatusCode::OK, "{:?}", first.body);
    let _ = engine.on_tick("NSE", "RELIANCE", d("2340"), open_market());
    assert_eq!(day(&engine)["paused"], true);
    // A target beside the stop, and either one moved.
    let mut target = limit_buy(200);
    target["action"] = json!("SELL");
    target["price"] = json!("2450");
    let second = place(&engine, &world, &target);
    assert_eq!(second.status, StatusCode::OK, "{:?}", second.body);
    world.with(|w| w.monotonic += Decimal::ONE);
    let moved =
        json!({"order_id": first.body["order_id"], "price": "2310", "trigger_price": "2310"});
    let moved = engine.handle(&post(MODIFY, Some(&practice_token()), &moved));
    assert_eq!(moved.status, StatusCode::OK, "{:?}", moved.body);
    // Out at the market with both resting; neither opens a short later.
    let out = place(&engine, &world, &market("SELL", 200));
    assert_eq!(out.status, StatusCode::OK, "{:?}", out.body);
    for price in ["2300", "2460"] {
        let _ = engine.on_tick("NSE", "RELIANCE", d(price), open_market());
    }
    assert_eq!(standing(&engine), (Vec::new(), 0));
}

#[test]
fn a_loss_step_that_could_not_be_saved_is_saved_later_and_ends_with_its_day() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("order_limits.sqlite");
    let (engine, world) = engine_keeping(&path);
    let bought = hold(&engine, &world, "RELIANCE", 200, "2500");
    assert_eq!(bought.status, StatusCode::OK, "{:?}", bought.body);
    let next = minutes_on(24 * 60);
    world.with(|w| w.now = Some(next));
    let other = rusqlite::Connection::open(&path).expect("open");
    other.execute_batch("BEGIN IMMEDIATE").expect("lock");
    let begun = std::time::Instant::now();
    let _ = engine.on_tick("NSE", "RELIANCE", d("2330"), next);
    assert!(begun.elapsed() < std::time::Duration::from_secs(2));
    other.execute_batch("ROLLBACK").expect("unlock");
    drop(other);
    let entry = hold(&engine, &world, "TCS", 1, "2500");
    assert_eq!(entry.code(), "daily_loss_pause_active", "{:?}", entry.body);
    world.with(|w| w.now = Some(minutes_on(2 * 24 * 60)));
    let entry = hold(&engine, &world, "TCS", 1, "2500");
    assert_eq!(entry.status, StatusCode::OK, "{:?}", entry.body);
}

#[test]
fn a_resting_entry_that_grows_is_warned_about_a_one_percent_move() {
    let (engine, world) = engine();
    assert_eq!(
        change(&engine, PIN, &json!({"loss_pause_pct": "0.1"})).status,
        StatusCode::OK
    );
    let _ = engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
    let placed = place(&engine, &world, &{
        let mut body = limit_buy(10);
        body["price"] = json!("2400");
        body
    });
    assert_eq!(
        placed.body.get("one_percent_move"),
        None,
        "{:?}",
        placed.body
    );
    world.with(|w| w.monotonic += Decimal::ONE);
    let grown = json!({"order_id": placed.body["order_id"], "quantity": 60});
    let grown = engine.handle(&post(MODIFY, Some(&practice_token()), &grown));
    assert_eq!(grown.status, StatusCode::OK, "{:?}", grown.body);
    assert!(grown.body["one_percent_move"]["warning"].is_string());
}
