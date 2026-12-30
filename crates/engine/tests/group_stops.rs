//! One stop for a group of Practice positions: set, read, changed, removed,
//! kept through a restart, and the group closed with its hedge last.

mod support;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::{Engine, Response};
use http::{Method, StatusCode};
use serde_json::{Value, json};
use support::*;

const GROUPS: &str = "/api/v1/group-stops";

fn ask(engine: &Engine, method: Method, path: &str, body: &Value) -> Response {
    engine.handle(&request(method, path, Some(&practice_token()), &[], body))
}

fn later(world: &Shared, seconds: i64) -> IstDateTime {
    let now =
        IstDateTime::from_offset(open_market().as_offset() + time::Duration::seconds(seconds));
    world.with(|w| w.now = Some(now));
    now
}

/// Trades `quantity` of `symbol` at a live price of `price`.
fn trade(engine: &Engine, world: &Shared, action: &str, symbol: &str, quantity: i64, price: &str) {
    let now = world.with(|w| {
        w.monotonic += Decimal::ONE;
        w.now
    });
    engine.on_tick("NSE", symbol, d(price), now.unwrap_or_else(open_market));
    let mut body = market(action, quantity);
    body["symbol"] = json!(symbol);
    body["instrument"] = json!(format!("NSE:{symbol}"));
    let placed = engine.handle(&post(PLACE, Some(&practice_token()), &body));
    assert_eq!(placed.status, StatusCode::OK, "{:?}", placed.body);
}

/// 10 INFY sold and 10 TCS bought, at 1,000 less or more the slippage.
fn pair(engine: &Engine, world: &Shared) {
    world.with(|w| w.unit_margin = Some(d("200")));
    trade(engine, world, "SELL", "INFY", 10, "1000");
    trade(engine, world, "BUY", "TCS", 10, "1000");
}

fn leg(symbol: &str) -> Value {
    json!({"exchange": "NSE", "symbol": symbol, "product": "MIS"})
}

fn both(loss: &Value, profit: &Value) -> Value {
    json!({"name": "Pair", "legs": [leg("INFY"), leg("TCS")], "loss": loss, "profit": profit})
}

fn set(engine: &Engine, body: &Value) -> Response {
    ask(engine, Method::POST, GROUPS, body)
}

/// The groups as they are read.
fn groups(engine: &Engine) -> Vec<Value> {
    let answer = ask(engine, Method::GET, GROUPS, &json!({}));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    answer.body["data"]["groups"]
        .as_array()
        .expect("groups")
        .clone()
}

fn held(engine: &Engine, symbol: &str) -> i64 {
    engine.with_state(|state| {
        let held = &state.practice.book.positions;
        held.iter()
            .filter(|p| p.symbol == symbol)
            .map(|p| p.net_qty)
            .sum()
    })
}

#[test]
fn a_group_closes_together_when_its_joint_loss_reaches_the_stop() {
    let (engine, world) = engine();
    pair(&engine, &world);
    let made = set(&engine, &both(&json!("500"), &Value::Null));
    assert_eq!(made.status, StatusCode::CREATED, "{:?}", made.body);
    let group = &made.body["data"];
    assert_eq!(group["state"], "watching");
    assert_eq!(group["pnl"], "-20.00", "the slippage of both");
    assert_eq!(group["legs"][0]["quantity"], -10);

    // One leg's loss, made good by the other, closes nothing.
    let now = later(&world, 5);
    engine.on_tick("NSE", "TCS", d("1060"), now);
    engine.on_tick("NSE", "INFY", d("1100"), now);
    assert_eq!((held(&engine, "INFY"), held(&engine, "TCS")), (-10, 10));
    assert_eq!(groups(&engine)[0]["pnl"], "-420.00");

    engine.on_tick("NSE", "INFY", d("1108"), now);
    assert_eq!((held(&engine, "INFY"), held(&engine, "TCS")), (0, 0));
    let group = &groups(&engine)[0];
    assert_eq!(group["state"], "closed");
    assert_eq!(group["reason"], "loss");
    assert_eq!(group["reached_pnl"], "-500.00");
}

#[test]
fn a_group_closes_at_its_profit_and_its_resting_orders_go_with_it() {
    let (engine, world) = engine();
    pair(&engine, &world);
    trade(&engine, &world, "BUY", "SBIN", 1, "800");
    // Past the wait between two trades of one share.
    later(&world, 100);
    let mut resting = limit_buy(1);
    resting["symbol"] = json!("TCS");
    resting["price"] = json!("900");
    world.with(|w| w.monotonic += Decimal::ONE);
    let placed = engine.handle(&post(PLACE, Some(&practice_token()), &resting));
    assert_eq!(placed.body["order_status"], "PENDING", "{:?}", placed.body);
    assert_eq!(
        set(&engine, &both(&Value::Null, &json!(300))).status,
        StatusCode::CREATED
    );

    engine.on_tick("NSE", "TCS", d("1040"), later(&world, 105));
    assert_eq!(held(&engine, "TCS"), 0);
    assert_eq!(held(&engine, "INFY"), 0);
    assert_eq!(held(&engine, "SBIN"), 1, "not in the group");
    assert_eq!(groups(&engine)[0]["reason"], "profit");
    let waiting = engine.with_state(|state| {
        let orders = &state.practice.book.orders;
        orders
            .iter()
            .filter(|o| o.status.code() == "PENDING")
            .count()
    });
    assert_eq!(waiting, 0, "it would have opened TCS again");
}

#[test]
fn what_was_sold_closes_first_and_the_rest_waits_for_it() {
    let (engine, world) = engine();
    pair(&engine, &world);
    assert_eq!(
        set(&engine, &both(&json!(500), &Value::Null)).status,
        StatusCode::CREATED
    );
    // INFY's last price is too old to close at.
    engine.on_tick("NSE", "TCS", d("940"), later(&world, 150));
    assert_eq!((held(&engine, "INFY"), held(&engine, "TCS")), (-10, 10));
    let group = &groups(&engine)[0];
    assert_eq!(group["state"], "closing");
    assert_eq!(group["legs"][0]["needs_price"], true);

    // It says so once it has taken a minute, and still goes on.
    later(&world, 215);
    assert!(engine.practice_loss_check().is_none());
    assert_eq!(groups(&engine)[0]["state"], "not_closed");
    let now = later(&world, 220);
    engine.on_tick("NSE", "TCS", d("1500"), now);
    assert_eq!(
        held(&engine, "TCS"),
        10,
        "a better price does not call it off"
    );
    engine.on_tick("NSE", "INFY", d("1000"), now);
    assert_eq!((held(&engine, "INFY"), held(&engine, "TCS")), (0, 0));
    assert_eq!(groups(&engine)[0]["state"], "closed");
}

#[test]
fn nothing_is_judged_on_yesterdays_prices_or_a_closed_market() {
    let (engine, world) = engine();
    pair(&engine, &world);
    assert_eq!(
        set(&engine, &both(&json!(500), &Value::Null)).status,
        StatusCode::CREATED
    );
    let tomorrow = later(&world, 24 * 3600);
    engine.on_tick("NSE", "TCS", d("900"), tomorrow);
    let group = &groups(&engine)[0];
    assert_eq!(group["state"], "waiting_for_prices");
    assert_eq!(group["pnl"], Value::Null);
    assert_eq!(held(&engine, "TCS"), 10);
    world.with(|w| w.session_open = false);
    engine.on_tick("NSE", "INFY", d("1000"), tomorrow);
    assert_eq!(held(&engine, "TCS"), 10);
    world.with(|w| w.session_open = true);
    engine.on_tick("NSE", "INFY", d("1000"), tomorrow);
    assert_eq!(held(&engine, "TCS"), 0);
}

#[test]
fn a_leg_the_user_closed_keeps_its_result_in_the_group() {
    let (engine, world) = engine();
    pair(&engine, &world);
    assert_eq!(
        set(&engine, &both(&json!(500), &Value::Null)).status,
        StatusCode::CREATED
    );
    // 400 lost on INFY, and it is over even when it is sold again.
    trade(&engine, &world, "BUY", "INFY", 10, "1039");
    let before = groups(&engine)[0].clone();
    assert_eq!(before["legs"][0]["quantity"], 0);
    later(&world, 100);
    trade(&engine, &world, "SELL", "INFY", 10, "1039");
    engine.on_tick("NSE", "INFY", d("2000"), later(&world, 105));
    assert_eq!(groups(&engine)[0]["pnl"], before["pnl"]);
    engine.on_tick("NSE", "TCS", d("980"), later(&world, 106));
    assert_eq!((held(&engine, "INFY"), held(&engine, "TCS")), (-10, 0));

    // One whose every leg the user closed has ended by itself.
    let one = json!({"legs": [leg("INFY")], "loss": 50_000});
    assert_eq!(set(&engine, &one).status, StatusCode::CREATED);
    trade(&engine, &world, "BUY", "INFY", 10, "2000");
    let _ = engine.practice_loss_check();
    assert_eq!(groups(&engine)[1]["state"], "ended");
}

#[test]
fn a_group_is_kept_changed_and_removed() {
    let dir = tempfile::tempdir().expect("dir");
    let account = saved_account(dir.path());
    let limits = dir.path().join("order_limits.sqlite");
    let (engine, world) = engine_with(dir.path(), &account, &limits);
    pair(&engine, &world);
    let made = set(&engine, &both(&json!(500), &json!(900)));
    assert_eq!(made.status, StatusCode::CREATED, "{:?}", made.body);
    drop(engine);

    let (engine, world) = engine_with(dir.path(), &account, &limits);
    let group = groups(&engine)[0].clone();
    assert_eq!(
        (&group["loss"], &group["profit"]),
        (&json!("500"), &json!("900"))
    );
    let one = format!("{GROUPS}/{}", group["id"]);
    let changed = ask(&engine, Method::PUT, &one, &json!({"loss": 200}));
    assert_eq!(changed.status, StatusCode::OK, "{:?}", changed.body);
    assert_eq!(changed.body["data"]["loss"], "200");
    assert_eq!(changed.body["data"]["profit"], Value::Null);

    assert_eq!(
        ask(&engine, Method::DELETE, &one, &json!({})).status,
        StatusCode::OK
    );
    assert!(groups(&engine).is_empty());
    let gone = ask(&engine, Method::DELETE, &one, &json!({}));
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    let now = later(&world, 5);
    engine.on_tick("NSE", "TCS", d("500"), now);
    assert_eq!(held(&engine, "TCS"), 10, "no stop watches it now");
}

#[test]
fn a_group_that_makes_no_sense_is_refused() {
    let (engine, world) = engine();
    pair(&engine, &world);
    for (body, code) in [
        (both(&Value::Null, &Value::Null), "group_stop_empty"),
        (both(&json!(0), &Value::Null), "group_stop_amount"),
        (both(&json!("-5"), &Value::Null), "group_stop_amount"),
        (both(&json!("many"), &Value::Null), "group_stop_amount"),
        (json!({"legs": [], "loss": 500}), "group_stop_legs"),
        (
            json!({"legs": [leg("TCS"), leg("TCS")], "loss": 500}),
            "group_stop_legs",
        ),
        (
            json!({"legs": [leg("TCS"), leg("SBIN")], "loss": 500}),
            "group_stop_not_held",
        ),
        (both(&json!(10), &Value::Null), "group_stop_reached"),
    ] {
        let refused = set(&engine, &body);
        assert_eq!(refused.code(), code, "{body}: {:?}", refused.body);
    }
    assert!(groups(&engine).is_empty());
    assert_eq!(
        set(&engine, &both(&json!(500), &Value::Null)).status,
        StatusCode::CREATED
    );
    let twice = set(&engine, &json!({"legs": [leg("TCS")], "loss": 500}));
    assert_eq!(twice.code(), "group_stop_in_another");
}

#[test]
fn only_a_person_on_practice_sets_one() {
    let (engine, world) = engine();
    pair(&engine, &world);
    let body = both(&json!(500), &Value::Null);
    let nobody = engine.handle(&request(Method::POST, GROUPS, None, &[], &body));
    assert_eq!(nobody.status, StatusCode::UNAUTHORIZED);
    let live = engine.handle(&request(
        Method::POST,
        GROUPS,
        Some(&live_token()),
        &[],
        &body,
    ));
    assert_eq!(live.code(), "group_stop_practice_only");
    let agent = engine.handle(&in_process(post(GROUPS, Some(&practice_token()), &body)));
    assert_eq!(agent.code(), "person_only");
    assert!(groups(&engine).is_empty());
}
