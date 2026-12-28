//! One kill switch for Practice and Live with two buttons: stop new orders,
//! or stop and close everything. It is kept through a restart and turned off
//! with the PIN.

mod support;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::PracticeStatus;
use flinttrade_core::safety::kill::Authorisation;
use flinttrade_engine::{Engine, Response};
use flinttrade_store::EmergencyJournal;
use flinttrade_store::emergency_journal::{EVERY_ACCOUNT, EmergencySource, MANUAL_SESSION};
use http::{Method, StatusCode};
use serde_json::{Value, json};
use support::*;

fn press(engine: &Engine, token: &str, action: &str) -> Response {
    engine.handle(&post(KILL, Some(token), &json!({ "action": action })))
}

fn status(engine: &Engine) -> Value {
    let answer = engine.handle(&request(
        Method::GET,
        KILL,
        Some(&practice_token()),
        &[],
        &json!({}),
    ));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    answer.body["data"].clone()
}

fn turn_off(engine: &Engine, token: &str, body: &Value) -> Response {
    engine.handle(&request(Method::DELETE, KILL, Some(token), &[], body))
}

fn active(engine: &Engine) -> bool {
    engine.with_state(|state| state.kill.switch.is_active())
}

fn place(engine: &Engine, world: &Shared, body: &Value) -> Response {
    world.with(|w| w.monotonic += Decimal::ONE);
    engine.handle(&post(PLACE, Some(&practice_token()), body))
}

fn minutes_on(minutes: i64) -> IstDateTime {
    IstDateTime::from_offset(open_market().as_offset() + time::Duration::minutes(minutes))
}

fn share(symbol: &str, action: &str, quantity: i64) -> Value {
    let mut body = market(action, quantity);
    body["symbol"] = json!(symbol);
    body
}

fn hold(engine: &Engine, world: &Shared, symbol: &str, quantity: i64) {
    let now = world.with(|w| w.now).unwrap_or_else(open_market);
    engine.on_tick("NSE", symbol, d("100"), now);
    let bought = place(engine, world, &share(symbol, "BUY", quantity));
    assert_eq!(bought.status, StatusCode::OK, "{:?}", bought.body);
}

/// Open positions and resting orders.
fn standing(engine: &Engine) -> (usize, usize) {
    engine.with_state(|state| {
        let book = &state.practice.book;
        (
            book.positions.iter().filter(|p| p.net_qty != 0).count(),
            book.orders
                .iter()
                .filter(|o| o.status == PracticeStatus::Pending)
                .count(),
        )
    })
}

#[test]
fn stop_refuses_new_practice_orders_and_leaves_what_is_open() {
    let (engine, world) = engine();
    hold(&engine, &world, "INFY", 10);
    let mut entry = limit_buy(1);
    entry["symbol"] = json!("TCS");
    assert_eq!(place(&engine, &world, &entry).status, StatusCode::OK);
    assert_eq!(standing(&engine), (1, 1));

    let stopped = press(&engine, &practice_token(), "stop");
    assert_eq!(stopped.status, StatusCode::OK, "{:?}", stopped.body);
    assert_eq!(stopped.body["data"]["action"], "stop");
    assert_eq!(standing(&engine), (1, 1), "nothing was closed or cancelled");
    assert_eq!(world.with(|w| w.emergency_runs), 0);

    engine.on_tick("NSE", "WIPRO", d("100"), open_market());
    let refused = place(&engine, &world, &share("WIPRO", "BUY", 1));
    assert_eq!(refused.code(), "kill_switch_active", "{:?}", refused.body);
    let out = place(&engine, &world, &share("INFY", "SELL", 10));
    assert_eq!(out.status, StatusCode::OK, "an exit: {:?}", out.body);

    let now = status(&engine);
    assert_eq!(now["is_active"], true);
    assert_eq!(now["closing"], false);
    assert_eq!(now["reset_needs"], "pin");
    assert_eq!(now["practice"], json!({"positions": 0, "orders": 1}));
}

#[test]
fn close_empties_the_practice_account_and_says_live_was_not_closed() {
    let (engine, world) = engine();
    hold(&engine, &world, "INFY", 10);
    let closed = press(&engine, &practice_token(), "close");
    assert_eq!(closed.status, StatusCode::OK, "{:?}", closed.body);
    assert_eq!(standing(&engine), (0, 0));
    assert_eq!(
        world.with(|w| w.emergency_runs),
        0,
        "Live needs a Live session"
    );
    assert!(
        closed.message().contains("Live accounts were not closed"),
        "{}",
        closed.message()
    );
}

#[test]
fn what_cannot_be_closed_yet_is_closed_later_and_a_stop_does_not_call_it_off() {
    let dir = tempfile::tempdir().expect("dir");
    let limits = dir.path().join("order_limits.sqlite");
    let account = saved_account(dir.path());
    let (engine, world) = engine_with(dir.path(), &account, &limits);
    hold(&engine, &world, "INFY", 10);
    let before = standing(&engine).0;
    world.with(|w| w.session_open = false);
    let partial = press(&engine, &practice_token(), "close");
    assert_eq!(
        partial.status,
        StatusCode::MULTI_STATUS,
        "{:?}",
        partial.body
    );
    assert_eq!(partial.body["data"]["practice"]["positions"], before);
    press(&engine, &practice_token(), "stop");
    assert_eq!(status(&engine)["closing"], true);
    drop(engine);

    // A restart carries on.
    let (engine, world) = engine_with(dir.path(), &account, &limits);
    assert!(active(&engine));
    world.with(|w| w.now = Some(minutes_on(5)));
    engine.on_tick("NSE", "INFY", d("100"), minutes_on(5));
    let _ = engine.practice_loss_check();
    let infy = engine.with_state(|state| {
        let mut open = state.practice.book.positions.iter();
        open.any(|held| held.symbol == "INFY" && held.net_qty != 0)
    });
    assert!(!infy, "closed as soon as it had a price and a market");
    assert_eq!(status(&engine)["is_active"], true);
}

#[test]
fn a_press_from_live_closes_both_and_a_stop_sends_nothing() {
    let (engine, world) = engine();
    world.with(|w| w.emergency_complete = Some(true));
    hold(&engine, &world, "INFY", 10);
    assert_eq!(
        press(&engine, &locked_live_token(), "stop").status,
        StatusCode::OK
    );
    assert_eq!(world.with(|w| w.emergency_runs), 0);
    assert_eq!(standing(&engine).0, 1);
    let closed = press(&engine, &locked_live_token(), "close");
    assert_eq!(closed.status, StatusCode::OK, "{:?}", closed.body);
    assert_eq!(world.with(|w| w.emergency_runs), 1);
    assert_eq!(standing(&engine).0, 0);
    assert_eq!(status(&engine)["reset_needs"], "live");
}

#[test]
fn a_word_that_is_no_button_changes_nothing() {
    let (engine, _) = engine();
    for action in [json!("cancel"), json!(""), json!(1), Value::Null] {
        let answer = engine.handle(&post(
            KILL,
            Some(&practice_token()),
            &json!({ "action": action }),
        ));
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{action}");
    }
    assert!(!active(&engine));
    let unsigned = engine.handle(&request(Method::GET, KILL, None, &[], &json!({})));
    assert_eq!(unsigned.status, StatusCode::UNAUTHORIZED);
}

#[test]
fn practice_turns_it_off_with_the_pin_from_a_screen() {
    let dir = tempfile::tempdir().expect("dir");
    let journal = EmergencyJournal::new(dir.path());
    let (engine, world) = engine_in(dir.path());
    press(&engine, &practice_token(), "stop");
    assert_eq!(journal.all_active().expect("journal").len(), 1);

    let right = json!({ "pin": PIN });
    let agent = in_process(request(
        Method::DELETE,
        KILL,
        Some(&practice_token()),
        &[],
        &right,
    ));
    assert_eq!(engine.handle(&agent).status, StatusCode::FORBIDDEN);
    assert_eq!(world.with(|w| w.pin_tries), 0);
    let wrong = turn_off(&engine, &practice_token(), &json!({"pin": "0000"}));
    assert_eq!(wrong.code(), "pin_wrong");
    assert!(active(&engine));

    let off = turn_off(&engine, &practice_token(), &right);
    assert_eq!(off.status, StatusCode::OK, "{:?}", off.body);
    assert!(!active(&engine));
    assert!(journal.all_active().expect("journal").is_empty());
    assert_eq!(world.with(|w| w.reset_asks), 0, "Live had no part in it");
    engine.on_tick("NSE", "INFY", d("100"), open_market());
    let entry = place(&engine, &world, &share("INFY", "BUY", 1));
    assert_eq!(entry.status, StatusCode::OK, "{:?}", entry.body);
}

#[test]
fn practice_cannot_turn_off_what_live_was_closed_with() {
    let (engine, world) = engine();
    world.with(|w| w.emergency_complete = Some(true));
    press(&engine, &locked_live_token(), "close");
    let refused = turn_off(&engine, &practice_token(), &json!({ "pin": PIN }));
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert_eq!(refused.code(), "reset_needs_live");
    assert!(active(&engine));

    world.with(|w| w.authorise = Some(Authorisation::Granted));
    let off = turn_off(&engine, &live_token(), &json!({}));
    assert_eq!(off.status, StatusCode::OK, "{:?}", off.body);
}

#[test]
fn an_unlocked_live_session_turns_off_a_stop_without_asking_the_broker_side() {
    let (engine, world) = engine();
    press(&engine, &practice_token(), "stop");
    let off = turn_off(&engine, &live_token(), &json!({}));
    assert_eq!(off.status, StatusCode::OK, "{:?}", off.body);
    assert_eq!(world.with(|w| w.reset_asks), 0);
}

#[test]
fn a_latch_made_and_ended_elsewhere_is_followed() {
    let dir = tempfile::tempdir().expect("dir");
    let journal = EmergencyJournal::new(dir.path());
    let (engine, world) = engine_in(dir.path());
    let (episode, _) = journal
        .activate(EmergencySource::L5, EVERY_ACCOUNT, MANUAL_SESSION, "there")
        .expect("latch");
    engine.on_tick("NSE", "INFY", d("100"), open_market());
    let entry = share("INFY", "BUY", 1);
    assert_eq!(place(&engine, &world, &entry).code(), "kill_switch_active");
    assert_eq!(status(&engine)["reset_needs"], "live", "not known here");

    journal.deactivate(&episode).expect("ended");
    let placed = place(&engine, &world, &entry);
    assert_eq!(placed.status, StatusCode::OK, "{:?}", placed.body);
    assert!(!active(&engine));
}

#[test]
fn a_press_the_journal_could_not_keep_outlives_a_restart_and_is_written_later() {
    let dir = tempfile::tempdir().expect("dir");
    let file = dir.path().join("emergency_intents.sqlite");
    let limits = dir.path().join("order_limits.sqlite");
    let account = saved_account(dir.path());
    std::fs::write(&file, b"damaged").expect("damage");
    let (engine, _) = engine_with(dir.path(), &account, &limits);
    let pressed = press(&engine, &practice_token(), "stop");
    assert_eq!(pressed.body["data"]["journal_recorded"], false);
    drop(engine);

    let (engine, world) = engine_with(dir.path(), &account, &limits);
    assert!(active(&engine));
    engine.on_tick("NSE", "INFY", d("100"), open_market());
    let entry = place(&engine, &world, &share("INFY", "BUY", 1));
    assert_eq!(entry.code(), "emergency_journal_unavailable");
    std::fs::remove_file(&file).expect("repair");
    let _ = engine.practice_loss_check();
    let journal = EmergencyJournal::new(dir.path());
    assert_eq!(journal.all_active().expect("journal").len(), 1);
    assert!(active(&engine));
}

#[test]
fn a_press_while_the_pin_is_checked_keeps_it_on() {
    let (engine, world) = engine();
    press(&engine, &practice_token(), "stop");
    let engine = std::sync::Arc::new(engine);
    let second = engine.clone();
    world.with(|w| {
        w.at_pin = Some(Box::new(move || {
            std::thread::spawn(move || press(&second, &practice_token(), "stop"))
                .join()
                .expect("pressed");
        }));
    });
    let off = turn_off(&engine, &practice_token(), &json!({ "pin": PIN }));
    assert_eq!(off.status, StatusCode::CONFLICT, "{:?}", off.body);
    assert!(active(&engine));
}

#[test]
fn a_press_while_live_is_turned_off_stays_in_the_journal() {
    let dir = tempfile::tempdir().expect("dir");
    let journal = EmergencyJournal::new(dir.path());
    let (engine, world) = engine_in(dir.path());
    world.with(|w| {
        w.emergency_complete = Some(true);
        w.authorise = Some(Authorisation::Granted);
        w.owner_journal = Some(journal.clone());
    });
    press(&engine, &locked_live_token(), "close");
    let engine = std::sync::Arc::new(engine);
    let second = engine.clone();
    world.with(|w| {
        w.at_reset = Some(Box::new(move || {
            std::thread::spawn(move || press(&second, &practice_token(), "stop"))
                .join()
                .expect("pressed");
        }));
    });
    let off = turn_off(&engine, &live_token(), &json!({}));
    assert_eq!(off.status, StatusCode::CONFLICT, "{:?}", off.body);
    // The owner ended the older latch after the press was written to it.
    assert_eq!(journal.all_active().expect("journal").len(), 1);
    assert_eq!(status(&engine)["is_active"], true);
}

#[test]
fn a_stop_on_top_of_a_latch_made_elsewhere_still_needs_live_to_turn_off() {
    let dir = tempfile::tempdir().expect("dir");
    let journal = EmergencyJournal::new(dir.path());
    let (engine, _) = engine_in(dir.path());
    journal
        .activate(EmergencySource::L5, EVERY_ACCOUNT, MANUAL_SESSION, "there")
        .expect("latch");
    press(&engine, &practice_token(), "stop");
    assert_eq!(status(&engine)["reset_needs"], "live");
    let refused = turn_off(&engine, &practice_token(), &json!({ "pin": PIN }));
    assert_eq!(refused.code(), "reset_needs_live");
}

#[test]
fn a_press_adds_to_a_kept_one_that_could_not_be_read_before() {
    let dir = tempfile::tempdir().expect("dir");
    let limits = dir.path().join("order_limits.sqlite");
    let account = saved_account(dir.path());
    let (engine, _) = engine_with(dir.path(), &account, &limits);
    press(&engine, &locked_live_token(), "close");
    drop(engine);

    let aside = dir.path().join("aside.sqlite");
    std::fs::rename(&limits, &aside).expect("set aside");
    std::fs::write(&limits, b"damaged").expect("damage");
    let (engine, _) = engine_with(dir.path(), &account, &limits);
    std::fs::rename(&aside, &limits).expect("repaired");
    press(&engine, &practice_token(), "stop");
    let kept = engine.with_state(|state| state.kill.press.clone().expect("pressed"));
    assert!(kept.closing && kept.live, "{kept:?}");
}

#[test]
fn a_live_close_that_did_not_finish_shows_until_it_has() {
    let (engine, world) = engine();
    press(&engine, &practice_token(), "close");
    assert_eq!(status(&engine)["live_closed"], Value::Null);
    world.with(|w| w.emergency_complete = Some(false));
    press(&engine, &locked_live_token(), "close");
    assert_eq!(status(&engine)["live_closed"], false);
    world.with(|w| w.emergency_complete = Some(true));
    press(&engine, &locked_live_token(), "close");
    assert_eq!(status(&engine)["live_closed"], true);
}
