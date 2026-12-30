//! An order's prices sit on the exchange's price step, which comes from the
//! broker's contract file. An exit is never held to it, and a step that is
//! not known refuses nothing.

mod support;

use flinttrade_core::codes::Side;
use flinttrade_core::orders::listing::ContractListing;
use flinttrade_engine::contracts::{ContractListings, LoadedListings};
use flinttrade_engine::live::LivePosition;
use flinttrade_engine::market::Exchange;
use flinttrade_engine::{Engine, Response};
use http::StatusCode;
use serde_json::{Value, json};
use support::*;
use time::macros::datetime;

const OFF_STEP: &str =
    "Not placed. NIFTY prices move in steps of \u{20b9}0.05. Try \u{20b9}118 or \u{20b9}118.05.";

/// The fakes with the option trading at ₹118 in steps of 5 paise.
fn engine() -> (Engine, Shared) {
    let (engine, world) = support::engine();
    world.with(|w| {
        w.ltp = Some(d("118"));
        w.price_steps.insert(format!("NFO:{NIFTY_CALL}"), d("0.05"));
    });
    (engine, world)
}

fn send(engine: &Engine, world: &Shared, path: &str, bearer: &str, body: &Value) -> Response {
    world.with(|w| w.monotonic += flinttrade_core::Decimal::ONE);
    engine.handle(&post(path, Some(bearer), body))
}

fn refused(answer: &Response, message: &str) {
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{:?}", answer.body);
    assert_eq!(answer.code(), "price_step");
    assert_eq!(answer.message(), message);
}

fn passed(answer: &Response) -> bool {
    answer.status == StatusCode::OK || answer.code() == "live_path_locked"
}

fn at_price(price: &str) -> Value {
    let mut body = call_buy(65);
    body["price"] = json!(price);
    body
}

#[test]
fn a_price_between_two_steps_is_refused_with_the_nearest_two() {
    for (path, bearer) in [
        (PLACE, practice_token()),
        (PLACE, live_token()),
        (ROUTED_PLACE, live_token()),
    ] {
        let (engine, world) = engine();
        let off = send(&engine, &world, path, &bearer, &at_price("118.02"));
        refused(&off, OFF_STEP);
        assert_eq!(book_orders(&engine), 0);
        let on = send(&engine, &world, path, &bearer, &at_price("118.05"));
        assert!(passed(&on), "{:?}", on.body);
    }
}

#[test]
fn a_stops_trigger_sits_on_the_step_too() {
    let (engine, world) = engine();
    let mut stop = at_price("121");
    stop["order_type"] = json!("SL");
    stop["trigger_price"] = json!("120.51");
    let answer = send(&engine, &world, PLACE, &practice_token(), &stop);
    refused(
        &answer,
        "Not placed. NIFTY prices move in steps of \u{20b9}0.05. For the trigger, try \u{20b9}120.50 or \u{20b9}120.55.",
    );
    stop["trigger_price"] = json!("120.50");
    let answer = send(&engine, &world, PLACE, &practice_token(), &stop);
    assert!(passed(&answer), "{:?}", answer.body);
}

#[test]
fn a_price_below_the_first_step_is_offered_only_the_step() {
    let (engine, world) = engine();
    let answer = send(&engine, &world, PLACE, &practice_token(), &at_price("0.02"));
    refused(
        &answer,
        "Not placed. NIFTY prices move in steps of \u{20b9}0.05. Try \u{20b9}0.05.",
    );
}

#[test]
fn a_market_orders_price_is_no_limit() {
    let (engine, world) = engine();
    world.with(|w| w.price_steps.insert("NSE:RELIANCE".to_owned(), d("0.10")));
    let mut body = market("BUY", 1);
    body["price"] = json!("2500.03");
    let answer = send(&engine, &world, PLACE, &practice_token(), &body);
    assert_ne!(answer.code(), "price_step", "{:?}", answer.body);
}

#[test]
fn an_order_goes_on_when_the_step_is_not_known() {
    for bearer in [practice_token(), live_token()] {
        let (engine, world) = engine();
        world.with(|w| w.price_steps.clear());
        let answer = send(&engine, &world, PLACE, &bearer, &at_price("118.02"));
        assert!(passed(&answer), "{:?}", answer.body);
    }
}

#[test]
fn a_live_exit_is_never_held_to_the_step() {
    let (engine, world) = engine();
    let mut sell = at_price("118.02");
    sell["action"] = json!("SELL");
    refused(
        &send(&engine, &world, PLACE, &live_token(), &sell),
        OFF_STEP,
    );
    world.with(|w| {
        w.positions = vec![LivePosition {
            symbol: NIFTY_CALL.to_owned(),
            exchange: "NFO".to_owned(),
            product: "MIS".to_owned(),
            quantity: "65".to_owned(),
        }];
    });
    let answer = send(&engine, &world, PLACE, &live_token(), &sell);
    assert_eq!(answer.code(), "live_path_locked", "{:?}", answer.body);
    // More than is held opens a position.
    sell["quantity"] = json!(130);
    refused(
        &send(&engine, &world, PLACE, &live_token(), &sell),
        OFF_STEP,
    );
}

#[test]
fn a_brackets_stop_off_the_step_is_refused_before_its_entry() {
    let (engine, world) = engine();
    world.with(|w| {
        w.ltp = Some(d("2500"));
        w.price_steps.insert("NSE:RELIANCE".to_owned(), d("0.10"));
    });
    let body = bracket_body(&json!({"stoploss": "2480.05"}));
    let answer = send(&engine, &world, BRACKET, &live_token(), &body);
    assert_eq!(answer.code(), "price_step", "{:?}", answer.body);
}

#[test]
fn a_live_modify_is_checked_only_when_it_changes_a_price() {
    let (engine, world) = engine();
    let mut order = resting(130, "118.02");
    order.symbol = NIFTY_CALL.to_owned();
    order.exchange = "NFO".to_owned();
    world.with(|w| w.open_order = Some(order));
    let modify = |change: Value| {
        let mut body = json!({"order_id": "77", "broker": "upstox"});
        for (key, value) in change.as_object().expect("object") {
            body[key] = value.clone();
        }
        send(&engine, &world, MODIFY, &live_token(), &body)
    };
    refused(&modify(json!({"price": "118.04"})), OFF_STEP);
    assert_eq!(
        modify(json!({"price": "117.95"})).code(),
        "live_path_locked"
    );
    assert_eq!(modify(json!({"quantity": 65})).code(), "live_path_locked");
    // Nor when the changed order only closes what is held.
    world.with(|w| {
        w.open_order.as_mut().expect("order").side = Side::Sell;
        w.positions = vec![LivePosition {
            symbol: NIFTY_CALL.to_owned(),
            exchange: "NFO".to_owned(),
            product: "MIS".to_owned(),
            quantity: "130".to_owned(),
        }];
    });
    assert_eq!(
        modify(json!({"price": "118.04"})).code(),
        "live_path_locked"
    );
}

#[test]
fn a_practice_modify_is_checked_and_a_practice_exit_is_not() {
    let (engine, world) = engine();
    let practice = practice_token();
    let placed = send(&engine, &world, PLACE, &practice, &at_price("117"));
    let id = placed.body["order_id"].clone();
    let to = |price: &str| {
        let body = json!({"order_id": id, "price": price});
        send(&engine, &world, MODIFY, &practice, &body)
    };
    refused(&to("118.04"), OFF_STEP);
    assert_eq!(to("116.95").status, StatusCode::OK);

    // Filled, it is closed at any price.
    let at = open_market();
    engine.on_tick("NFO", NIFTY_CALL, d("116"), at);
    let mut sell = at_price("125.02");
    sell["action"] = json!("SELL");
    let exit = send(&engine, &world, PLACE, &practice, &sell);
    assert_eq!(exit.status, StatusCode::OK, "{:?}", exit.body);
    let body = json!({"order_id": exit.body["order_id"], "price": "126.02"});
    let moved = send(&engine, &world, MODIFY, &practice, &body);
    assert_eq!(moved.status, StatusCode::OK, "{:?}", moved.body);
}

#[test]
fn a_step_counts_only_on_its_files_own_day() {
    let held = LoadedListings::default();
    let at = |when: time::PrimitiveDateTime| {
        flinttrade_core::ist::IstDateTime::new(when.date(), when.time())
    };
    let expiry = datetime!(2026-12-29 18:29:59 UTC).unix_timestamp() * 1_000;
    let file = json!([
        {"segment": "NSE_FO", "instrument_type": "CE", "underlying_symbol": "NIFTY",
         "expiry": expiry, "strike_price": 24500.0, "lot_size": 65, "tick_size": 5.0},
        {"segment": "NSE_EQ", "instrument_type": "EQ", "trading_symbol": "SBIN", "tick_size": 10.0},
    ]);
    let listing = ContractListing::from_upstox(file.to_string().as_bytes()).expect("listing");
    let monday = at(datetime!(2026-12-28 10:00));
    held.load(Exchange::Nse, monday.date(), listing);
    assert_eq!(held.price_step("NFO", NIFTY_CALL, monday), Some(d("0.05")));
    assert_eq!(held.price_step("NSE", "SBIN", monday), Some(d("0.10")));
    assert_eq!(held.price_step("BSE", "SBIN", monday), None);
    let tuesday = at(datetime!(2026-12-29 10:00));
    assert_eq!(held.price_step("NFO", NIFTY_CALL, tuesday), None);
}
