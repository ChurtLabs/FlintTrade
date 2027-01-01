//! AI's Live permission: given on a screen with the PIN, for one AI, one
//! account and an end date, and ended by the kill switch.

mod support;

use flinttrade_core::Decimal;
use flinttrade_core::ai_orders::AiSource;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::live::Verdict;
use flinttrade_engine::{Engine, InProcess, Response};
use flinttrade_store::EmergencyJournal;
use flinttrade_store::emergency_journal::EmergencySource;
use http::{Method, StatusCode};
use serde_json::{Value, json};
use support::*;

const PERMISSION: &str = "/api/v1/safety/ai-permission";

fn ask(engine: &Engine, method: Method, body: &Value) -> Response {
    engine.handle(&request(
        method,
        PERMISSION,
        Some(&practice_token()),
        &[],
        body,
    ))
}

fn read(engine: &Engine) -> Value {
    let answer = ask(engine, Method::GET, &json!({}));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    answer.body["data"].clone()
}

/// The day `days` after the test's own.
fn day(days: i64) -> String {
    (open_market().date() + time::Duration::days(days)).to_string()
}

fn given(days: i64) -> Value {
    json!({
        "pin": PIN, "ai": "codex", "broker": "Upstox", "account_id": "A1", "until": day(days)
    })
}

fn give(engine: &Engine, days: i64) {
    let answer = ask(engine, Method::PUT, &given(days));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
}

/// An order from `ai` in `mode`, with nobody signed in.
fn order(
    engine: &Engine,
    world: &Shared,
    ai: AiSource,
    mode: &str,
    path: &str,
    body: &Value,
) -> Response {
    world.with(|w| w.monotonic += Decimal::ONE);
    let mut request = request(
        Method::POST,
        path,
        None,
        &[("X-FlintTrade-Mode", mode)],
        body,
    );
    request.in_process = Some(InProcess::Ai(ai));
    engine.handle(&request)
}

fn live(engine: &Engine, world: &Shared, body: &Value) -> Response {
    order(engine, world, AiSource::Codex, "live", PLACE, body)
}

fn go_on(world: &Shared, days: i64) {
    world.with(|w| {
        w.now = Some(IstDateTime::from_offset(
            open_market().as_offset() + time::Duration::days(days),
        ));
    });
}

fn sell(quantity: i64) -> Value {
    let mut body = limit_buy(quantity);
    body["action"] = json!("SELL");
    body
}

#[test]
fn it_is_given_only_from_a_screen_with_the_pin() {
    let (engine, world) = engine();
    let first = read(&engine);
    assert_eq!(first["permission"], Value::Null);
    assert_eq!(first["today"], day(0));
    assert_eq!(first["latest"], day(30));

    let put = |bearer: Option<&str>, headers: &[(&'static str, &str)]| {
        engine.handle(&request(
            Method::PUT,
            PERMISSION,
            bearer,
            headers,
            &given(3),
        ))
    };
    let owner = practice_token();
    let key = put(Some(&owner), &[("X-API-Key", "k")]);
    assert_eq!(key.status, StatusCode::FORBIDDEN);
    assert_eq!(key.code(), "ai_permission_screen_only");
    let itself = engine.handle(&in_process(request(
        Method::PUT,
        PERMISSION,
        Some(&owner),
        &[],
        &given(3),
    )));
    assert_eq!(itself.code(), "ai_permission_screen_only");
    assert_eq!(put(None, &[]).status, StatusCode::UNAUTHORIZED);
    assert_eq!(world.with(|w| w.pin_tries), 0, "none of them had a try");
    let mut wrong = given(3);
    wrong["pin"] = json!("0000");
    assert_eq!(ask(&engine, Method::PUT, &wrong).code(), "pin_wrong");
    assert_eq!(read(&engine)["permission"], Value::Null);

    give(&engine, 3);
    let permission = read(&engine)["permission"].clone();
    assert_eq!(permission["ai"], "codex");
    assert_eq!(permission["broker"], "upstox");
    assert_eq!(permission["account_id"], "A1");
    assert_eq!(permission["until"], day(3));
    assert_eq!(permission["in_force"], true);
}

#[test]
fn what_it_covers_is_checked_before_the_pin() {
    let (engine, world) = engine();
    let cases = [
        ("ai", json!("gemini")),
        ("ai", Value::Null),
        ("broker", json!("up:stox")),
        ("account_id", json!(" ")),
        ("account_id", json!("A\n1")),
        ("until", json!("tomorrow")),
        ("until", json!(day(-1))),
        ("until", json!(day(31))),
    ];
    for (name, value) in cases {
        let mut body = given(3);
        body[name] = value.clone();
        let answer = ask(&engine, Method::PUT, &body);
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{name} {value}");
        assert_eq!(answer.code(), "ai_permission_invalid", "{name} {value}");
    }
    assert_eq!(world.with(|w| w.pin_tries), 0);
    give(&engine, 0);
    give(&engine, 30);
}

#[test]
fn an_ai_trades_live_only_where_it_was_allowed() {
    let (engine, world) = engine();
    let buy = limit_buy(1);
    let none = live(&engine, &world, &buy);
    assert_eq!(none.status, StatusCode::FORBIDDEN);
    assert_eq!(none.code(), "ai_live_not_permitted");

    give(&engine, 3);
    let studio = order(&engine, &world, AiSource::Studio, "live", PLACE, &buy);
    assert_eq!(studio.code(), "ai_live_not_permitted");
    let mut other = buy.clone();
    other["account_id"] = json!("B2");
    assert_eq!(
        live(&engine, &world, &other).code(),
        "ai_live_not_permitted"
    );

    // Nobody is signed in and Live was not unlocked: the permission is what
    // it needs. The checks still run, and the Live path is still locked.
    let allowed = live(&engine, &world, &buy);
    assert_eq!(allowed.code(), "live_path_locked", "{:?}", allowed.body);
    assert_eq!(world.with(|w| w.proposals.len()), 1, "the model was asked");
    let routed = order(
        &engine,
        &world,
        AiSource::Codex,
        "live",
        ROUTED_PLACE,
        &other,
    );
    assert_eq!(routed.code(), "ai_live_not_permitted");
    for path in [CANCEL_ALL, EXIT_ALL, BRACKET, SMART] {
        let answer = order(&engine, &world, AiSource::Codex, "live", path, &buy);
        assert_eq!(answer.code(), "ai_route_closed", "{path}");
    }

    // A mode it did not name is never guessed.
    let unsaid = order(&engine, &world, AiSource::Codex, "", PLACE, &buy);
    assert_eq!(unsaid.code(), "mode_invalid");
}

#[test]
fn practice_needs_no_permission() {
    let (engine, world) = engine();
    engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
    let placed = order(
        &engine,
        &world,
        AiSource::Studio,
        "practice",
        PLACE,
        &market("BUY", 1),
    );
    assert_eq!(placed.status, StatusCode::OK, "{:?}", placed.body);
    assert_eq!(book_orders(&engine), 1);
}

#[test]
fn a_practice_agent_never_trades_live() {
    let (engine, _world) = engine();
    give(&engine, 3);
    let agent = engine.handle(&in_process(post(PLACE, Some(&live_token()), &limit_buy(1))));
    assert_eq!(agent.code(), "ai_live_not_permitted");
}

#[test]
fn after_its_last_day_it_may_only_close() {
    let (engine, world) = engine();
    give(&engine, 1);
    go_on(&world, 1);
    assert_eq!(
        live(&engine, &world, &limit_buy(1)).code(),
        "live_path_locked"
    );

    go_on(&world, 2);
    assert_eq!(read(&engine)["permission"]["in_force"], false);
    let ended = live(&engine, &world, &limit_buy(1));
    assert_eq!(ended.code(), "ai_live_permission_ended");
    world.with(|w| {
        w.positions = vec![position("RELIANCE", "5")];
        w.open_orders = Some(Vec::new());
    });
    assert_eq!(live(&engine, &world, &sell(5)).code(), "live_path_locked");
    assert_eq!(
        live(&engine, &world, &sell(6)).code(),
        "ai_live_permission_ended",
        "through flat is no exit"
    );
    let to = |path: &str| {
        let body =
            json!({"order_id": "77", "broker": "upstox", "account_id": "A1", "price": "2400"});
        order(&engine, &world, AiSource::Codex, "live", path, &body)
    };
    assert_eq!(to(CANCEL).code(), "live_path_locked");
    assert_eq!(to(MODIFY).code(), "ai_live_permission_ended");
}

#[test]
fn stopping_it_ends_it_at_once() {
    let (engine, world) = engine();
    give(&engine, 3);
    let nobody = engine.handle(&request(Method::DELETE, PERMISSION, None, &[], &json!({})));
    assert_eq!(nobody.status, StatusCode::UNAUTHORIZED);
    let stopped = ask(&engine, Method::DELETE, &json!({}));
    assert_eq!(stopped.status, StatusCode::OK, "{:?}", stopped.body);
    assert_eq!(read(&engine)["permission"], Value::Null);
    assert_eq!(
        live(&engine, &world, &limit_buy(1)).code(),
        "ai_live_not_permitted"
    );
}

#[test]
fn the_kill_switch_ends_it_for_good() {
    let (engine, world) = engine();
    give(&engine, 3);
    let press = |method: Method, body: &Value| {
        engine.handle(&request(method, KILL, Some(&practice_token()), &[], body))
    };
    let stop = press(Method::POST, &json!({"action": "stop"}));
    assert_eq!(stop.status, StatusCode::OK, "{:?}", stop.body);
    assert_eq!(read(&engine)["permission"], Value::Null);
    assert_eq!(
        live(&engine, &world, &limit_buy(1)).code(),
        "kill_switch_active"
    );
    let now = ask(&engine, Method::PUT, &given(3));
    assert_eq!(now.status, StatusCode::CONFLICT);
    assert_eq!(now.code(), "kill_switch_active");

    let off = press(Method::DELETE, &json!({"pin": PIN}));
    assert_eq!(off.status, StatusCode::OK, "{:?}", off.body);
    assert_eq!(
        live(&engine, &world, &limit_buy(1)).code(),
        "ai_live_not_permitted"
    );
}

/// The history, as event and account, newest first.
fn history(engine: &Engine) -> Vec<(String, String)> {
    let page = read(engine);
    let lines = page["history"].as_array().expect("history");
    lines
        .iter()
        .map(|line| {
            let text = |key: &str| line[key].as_str().expect("text").to_owned();
            (text("event"), text("account_id"))
        })
        .collect()
}

#[test]
fn it_keeps_a_history_of_who_gave_and_ended_it() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("order_limits.sqlite");
    let (engine, _world) = engine_keeping(&path);
    assert!(history(&engine).is_empty());
    let mut wrong = given(3);
    wrong["pin"] = json!("0000");
    assert_eq!(ask(&engine, Method::PUT, &wrong).code(), "pin_wrong");
    give(&engine, 3);
    let mut other = given(5);
    other["account_id"] = json!("B2");
    assert!(ask(&engine, Method::PUT, &other).status.is_success());
    for _ in 0..2 {
        let stopped = ask(&engine, Method::DELETE, &json!({}));
        assert!(stopped.status.is_success(), "{:?}", stopped.body);
    }
    give(&engine, 3);
    let owner = practice_token();
    let stop = json!({"action": "stop"});
    let press = engine.handle(&request(Method::POST, KILL, Some(&owner), &[], &stop));
    assert!(press.status.is_success(), "{:?}", press.body);
    drop(engine);

    // It outlives a restart.
    let (engine, _world) = engine_keeping(&path);
    let line = |event: &str, account: &str| (event.to_owned(), account.to_owned());
    assert_eq!(
        history(&engine),
        [
            line("kill_switch", "A1"),
            line("given", "A1"),
            line("stopped", "B2"),
            line("given", "B2"),
            line("given", "A1"),
        ]
    );
    for line in read(&engine)["history"].as_array().expect("history") {
        assert_eq!(line["ai"], "codex");
        assert_eq!(line["broker"], "upstox");
        assert_eq!(line["at_ms"], open_market().unix_millis(), "{line}");
        assert!(!line["by"].as_str().expect("by").is_empty(), "{line}");
    }
}

#[test]
fn a_stop_while_the_model_is_asked_holds_the_order() {
    let (engine, world) = engine();
    let engine = std::sync::Arc::new(engine);
    give(&engine, 3);
    let other = std::sync::Arc::clone(&engine);
    world.with(|w| {
        w.while_asked = Some(Box::new(move || {
            let _ = ask(&other, Method::DELETE, &json!({}));
        }));
    });
    assert_eq!(
        live(&engine, &world, &limit_buy(1)).code(),
        "ai_live_not_permitted"
    );
}

#[test]
fn a_restart_keeps_it_and_an_unreadable_file_gives_none() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("order_limits.sqlite");
    let (engine, _world) = engine_keeping(&path);
    give(&engine, 3);
    drop(engine);
    let (engine, world) = engine_keeping(&path);
    assert_eq!(read(&engine)["permission"]["until"], day(3));
    assert_eq!(
        live(&engine, &world, &limit_buy(1)).code(),
        "live_path_locked"
    );
    drop(engine);

    let db = flinttrade_store::order_limits::OrderLimitsDb::open(&path).expect("open");
    db.connection()
        .execute("UPDATE ai_permission SET ai = 'other'", [])
        .expect("write");
    drop(db);
    let (engine, world) = engine_keeping(&path);
    assert_eq!(read(&engine)["permission"], Value::Null);
    assert_eq!(
        live(&engine, &world, &limit_buy(1)).code(),
        "ai_live_not_permitted"
    );

    std::fs::write(&path, b"not a database at all, only some text").expect("write");
    let (engine, world) = engine_keeping(&path);
    let answer = ask(&engine, Method::GET, &json!({}));
    assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        ask(&engine, Method::PUT, &given(3)).code(),
        "order_limits_unavailable"
    );
    assert_eq!(
        live(&engine, &world, &limit_buy(1)).code(),
        "order_limits_unavailable"
    );
}

/// A press and its reset that only the shared journal saw.
fn pressed_elsewhere(root: &std::path::Path) {
    let journal = EmergencyJournal::new(root);
    let (episode, _) = journal
        .activate(EmergencySource::L5, "*", "manual", "elsewhere")
        .expect("pressed");
    journal.deactivate(&episode).expect("turned off");
}

#[test]
fn a_press_the_engine_never_saw_ends_it() {
    let dir = tempfile::tempdir().expect("dir");
    let limits = dir.path().join("order_limits.sqlite");
    let account = dir.path().join("state.sqlite");
    let start = || engine_with(dir.path(), &account, &limits);
    let (engine, world) = start();
    give(&engine, 3);
    assert_eq!(
        live(&engine, &world, &limit_buy(1)).code(),
        "live_path_locked"
    );
    pressed_elsewhere(dir.path());
    assert_eq!(
        live(&engine, &world, &limit_buy(1)).code(),
        "ai_live_not_permitted"
    );
    assert_eq!(read(&engine)["permission"], Value::Null);

    // An earlier press does not count against one given after it.
    give(&engine, 3);
    assert_eq!(read(&engine)["permission"]["in_force"], true);
    drop(engine);
    pressed_elsewhere(dir.path());
    let (engine, world) = start();
    assert_eq!(read(&engine)["permission"], Value::Null);
    assert_eq!(
        live(&engine, &world, &limit_buy(1)).code(),
        "ai_live_not_permitted"
    );
}

/// An engine that starts while its limits file, which holds a permission,
/// can't be read; and what puts the file back.
fn starting_unread(dir: &std::path::Path) -> (Engine, Shared, impl FnOnce()) {
    let path = dir.join("order_limits.sqlite");
    let (engine, _world) = engine_keeping(&path);
    give(&engine, 3);
    drop(engine);
    let whole = std::fs::read(&path).expect("read");
    std::fs::write(&path, b"not a database at all, only some text").expect("write");
    let (engine, world) = engine_keeping(&path);
    (engine, world, move || {
        std::fs::write(&path, whole).expect("write");
    })
}

#[test]
fn a_stop_while_the_file_cannot_be_read_still_holds() {
    let dir = tempfile::tempdir().expect("dir");
    let (engine, world, put_back) = starting_unread(dir.path());
    let stop = ask(&engine, Method::DELETE, &json!({}));
    assert_eq!(stop.status, StatusCode::SERVICE_UNAVAILABLE);
    put_back();
    assert_eq!(
        live(&engine, &world, &limit_buy(1)).code(),
        "ai_live_not_permitted"
    );
    drop(engine);
    let (engine, _world) = engine_keeping(&dir.path().join("order_limits.sqlite"));
    assert_eq!(
        read(&engine)["permission"],
        Value::Null,
        "nor after a restart"
    );
}

#[test]
fn a_press_while_the_file_cannot_be_read_still_ends_it() {
    let dir = tempfile::tempdir().expect("dir");
    let (engine, world, put_back) = starting_unread(dir.path());
    let owner = practice_token();
    let press = |method: Method, body: &Value| {
        engine.handle(&request(method, KILL, Some(&owner), &[], body))
    };
    let on = press(Method::POST, &json!({"action": "stop"}));
    assert!(on.status.is_success(), "{:?}", on.body);
    let off = press(Method::DELETE, &json!({"pin": PIN}));
    assert!(off.status.is_success(), "{:?}", off.body);
    put_back();
    assert_eq!(
        live(&engine, &world, &limit_buy(1)).code(),
        "ai_live_not_permitted"
    );
}

#[test]
fn looking_while_the_file_cannot_be_read_ends_nothing() {
    let dir = tempfile::tempdir().expect("dir");
    let (engine, world, put_back) = starting_unread(dir.path());
    let owner = practice_token();
    let seen = engine.handle(&request(Method::GET, KILL, Some(&owner), &[], &json!({})));
    assert_eq!(seen.status, StatusCode::OK, "{:?}", seen.body);
    put_back();
    assert_eq!(
        live(&engine, &world, &limit_buy(1)).code(),
        "live_path_locked"
    );
}

/// What an AI's change of the resting order 77 answers.
fn change(engine: &Engine, world: &Shared, what: &Value) -> Response {
    let mut body = json!({"order_id": "77", "broker": "upstox", "account_id": "A1"});
    for (key, value) in what.as_object().expect("an object") {
        body[key] = value.clone();
    }
    order(engine, world, AiSource::Codex, "live", MODIFY, &body)
}

fn with_resting(world: &Shared, order: flinttrade_engine::live::OpenOrder) {
    world.with(|w| {
        w.open_order = Some(order.clone());
        w.open_orders = Some(vec![order]);
    });
}

#[test]
fn an_ai_changes_an_order_only_as_it_could_place_it() {
    let (engine, world) = engine();
    give(&engine, 3);
    with_resting(&world, resting(10, "2400"));
    for what in [
        json!({"action": "SELL"}),
        json!({"symbol": "INFY"}),
        json!({"product": "CNC"}),
    ] {
        let answer = change(&engine, &world, &what);
        assert_eq!(answer.code(), "ai_change_refused", "{what}");
    }
    // Fewer units at the same price need no check.
    let fewer = change(&engine, &world, &json!({"quantity": 5}));
    assert_eq!(fewer.code(), "live_path_locked", "{:?}", fewer.body);
    assert_eq!(fewer.body["risk_increasing"], false);
    assert_eq!(world.with(|w| w.proposals.len()), 0);

    let priced = change(&engine, &world, &json!({"price": "2399"}));
    assert_eq!(priced.code(), "live_path_locked", "{:?}", priced.body);
    assert_eq!(world.with(|w| w.proposals.len()), 1, "the model was asked");
    // The guard's wait after an entry holds a second change.
    world.with(|w| w.proposals.clear());
    let again = change(&engine, &world, &json!({"quantity": 11}));
    assert_eq!(again.status, StatusCode::FORBIDDEN, "{:?}", again.body);
}

#[test]
fn an_ai_change_the_model_denies_is_refused() {
    let (engine, world) = engine();
    give(&engine, 3);
    with_resting(&world, resting(10, "2400"));
    world.with(|w| {
        w.decision = Some(Verdict {
            allow: false,
            reason: "no edge".to_owned(),
            max_quantity: None,
            applied_quantity: 0,
        });
    });
    let answer = change(&engine, &world, &json!({"quantity": 11}));
    assert_eq!(answer.code(), "decision_model_denied", "{:?}", answer.body);
}

#[test]
fn an_ai_change_is_dropped_when_it_or_the_order_ended_meanwhile() {
    let (engine, world) = engine();
    let engine = std::sync::Arc::new(engine);
    give(&engine, 3);
    with_resting(&world, resting(10, "2400"));
    let filled = world.clone();
    world.with(|w| {
        w.while_asked = Some(Box::new(move || filled.with(|w| w.open_order = None)));
    });
    let gone = change(&engine, &world, &json!({"price": "2399"}));
    assert_eq!(gone.status, StatusCode::SERVICE_UNAVAILABLE);

    with_resting(&world, resting(10, "2400"));
    go_on(&world, 1);
    let other = std::sync::Arc::clone(&engine);
    world.with(|w| {
        w.while_asked = Some(Box::new(move || {
            let _ = ask(&other, Method::DELETE, &json!({}));
        }));
    });
    assert_eq!(
        change(&engine, &world, &json!({"price": "2399"})).code(),
        "ai_live_not_permitted"
    );
}

#[test]
fn an_ai_cannot_reprice_an_order_over_its_own_lots() {
    let (engine, world) = engine();
    give(&engine, 3);
    let mut big = resting(130, "100");
    big.symbol = NIFTY_CALL.to_owned();
    big.exchange = "NFO".to_owned();
    big.side = flinttrade_core::codes::Side::Sell;
    with_resting(&world, big);
    let answer = change(&engine, &world, &json!({"price": "99"}));
    assert_eq!(answer.code(), "order_lots_limit", "{:?}", answer.body);
    let fewer = change(&engine, &world, &json!({"quantity": 65}));
    assert_eq!(fewer.code(), "live_path_locked", "{:?}", fewer.body);
}

#[test]
fn an_ai_may_reprice_its_own_exit() {
    let (engine, world) = engine();
    give(&engine, 3);
    let mut exit = resting(5, "2600");
    exit.side = flinttrade_core::codes::Side::Sell;
    with_resting(&world, exit);
    world.with(|w| w.positions = vec![position("RELIANCE", "5")]);
    let answer = change(&engine, &world, &json!({"price": "2500"}));
    assert_eq!(answer.code(), "live_path_locked", "{:?}", answer.body);
    assert_eq!(
        world.with(|w| w.proposals.len()),
        0,
        "an exit skips the model"
    );
}

#[test]
fn an_api_key_cannot_use_a_persons_live_session() {
    let (engine, world) = engine();
    // A permission names an AI of FlintTrade's own, never a key.
    give(&engine, 3);
    let keyed = |path: &str, body: &Value| {
        world.with(|w| w.monotonic += Decimal::ONE);
        engine.handle(&request(
            Method::POST,
            path,
            Some(&live_token()),
            &[("X-API-Key", "k")],
            body,
        ))
    };
    let buy = limit_buy(1);
    let order = json!({"order_id": "77", "broker": "upstox", "account_id": "A1", "price": "2400"});
    for (path, body) in [
        (PLACE, &buy),
        (ROUTED_PLACE, &buy),
        (BRACKET, &buy),
        (SMART, &buy),
        (MODIFY, &order),
        (CANCEL, &order),
        (CANCEL_ALL, &order),
    ] {
        let answer = keyed(path, body);
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(answer.code(), "api_key_practice_only", "{path}");
    }
    assert_eq!(keyed(EXIT_ALL, &order).code(), "person_only");
    assert_eq!(
        world.with(|w| w.proposals.len()),
        0,
        "nothing was looked at"
    );
    // The person's own order, from the same session, goes as before.
    world.with(|w| w.monotonic += Decimal::ONE);
    let own = engine.handle(&post(PLACE, Some(&live_token()), &buy));
    assert_eq!(own.code(), "live_path_locked", "{:?}", own.body);
}
