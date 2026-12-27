//! The size checks on every order: whole lots and the exchange's freeze from
//! the broker's contract file, never from the order, and FlintTrade's own
//! limit in lots.

mod support;

use flinttrade_core::orders::listing::{ContractListing, ContractTerms};
use flinttrade_engine::contracts::{ContractListings, LoadedListings, file_day};
use flinttrade_engine::live::LivePosition;
use flinttrade_engine::market::Exchange;
use flinttrade_engine::{Engine, Response};
use http::StatusCode;
use serde_json::{Value, json};
use support::*;
use time::macros::{date, time};

const TOO_MANY: &str = "Not placed. Up to 5 lots per order (325 for NIFTY).";
const TOO_MANY_AI: &str = "Not placed. AI orders are up to 1 lot (65 for NIFTY).";

/// The fakes with the option trading at ₹118.
fn engine() -> (Engine, Shared) {
    let (engine, world) = support::engine();
    world.with(|w| w.ltp = Some(d("118")));
    (engine, world)
}

fn send(engine: &Engine, world: &Shared, path: &str, bearer: &str, body: &Value) -> Response {
    world.with(|w| w.monotonic += flinttrade_core::Decimal::ONE);
    engine.handle(&post(path, Some(bearer), body))
}

fn refused(answer: &Response, code: &str, message: &str) {
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{:?}", answer.body);
    assert_eq!(answer.code(), code);
    assert_eq!(answer.message(), message);
}

/// Live and Practice, on the unified and the routed path.
fn places() -> [(&'static str, String); 3] {
    [
        (PLACE, practice_token()),
        (PLACE, live_token()),
        (ROUTED_PLACE, live_token()),
    ]
}

fn passed(answer: &Response) -> bool {
    answer.status == StatusCode::OK || answer.code() == "live_path_locked"
}

#[test]
fn five_lots_are_taken_and_six_refused() {
    for (path, bearer) in places() {
        let (engine, world) = engine();
        let six = send(&engine, &world, path, &bearer, &call_buy(390));
        refused(&six, "order_lots_limit", TOO_MANY);
        assert!(world.with(|w| w.proposals.is_empty()), "before the model");
        let five = send(&engine, &world, path, &bearer, &call_buy(325));
        assert!(passed(&five), "{path}: {:?}", five.body);
    }
}

#[test]
fn an_order_from_automation_is_held_to_one_lot() {
    for (path, bearer) in places() {
        let (engine, world) = engine();
        let api_key = |body: &Value| {
            world.with(|w| w.monotonic += flinttrade_core::Decimal::ONE);
            engine.handle(&request(
                http::Method::POST,
                path,
                Some(&bearer),
                &[("X-API-Key", "k")],
                body,
            ))
        };
        refused(&api_key(&call_buy(130)), "order_lots_limit", TOO_MANY_AI);
        let inside = engine.handle(&in_process(post(path, Some(&bearer), &call_buy(130))));
        refused(&inside, "order_lots_limit", TOO_MANY_AI);
        let one = api_key(&call_buy(65));
        assert!(passed(&one), "{path}: {:?}", one.body);
        assert_eq!(world.with(|w| w.proposals[0].source), "automation");
    }
}

#[test]
fn a_contract_the_file_does_not_list_is_refused() {
    for (path, bearer) in places() {
        let (engine, world) = engine();
        world.with(|w| w.terms.clear());
        // What the order says about itself changes nothing.
        let mut body = call_buy(65);
        body["lot_size"] = json!(65);
        body["freeze_qty"] = json!(1_800);
        let answer = send(&engine, &world, path, &bearer, &body);
        refused(
            &answer,
            "quantity_admission",
            "Not placed. The lot size for NIFTY isn't verified.",
        );
    }
}

#[test]
fn the_lot_and_the_freeze_an_order_names_are_ignored() {
    for (path, bearer) in places() {
        let (engine, world) = engine();
        let mut odd = call_buy(50);
        odd["lot_size"] = json!(50);
        refused(
            &send(&engine, &world, path, &bearer, &odd),
            "quantity_admission",
            "Quantity must be a multiple of the lot size (65).",
        );
        let mut big = call_buy(1_820);
        big["freeze_qty"] = json!(100_000);
        refused(
            &send(&engine, &world, path, &bearer, &big),
            "quantity_admission",
            "Max 1,755 per order for NIFTY. Place smaller orders.",
        );
    }
}

#[test]
fn the_freeze_stays_the_ceiling_under_the_lots_limit() {
    let (engine, world) = engine();
    world.with(|w| {
        w.terms.insert(
            format!("NFO:{NIFTY_CALL}"),
            ContractTerms {
                lot_size: 65,
                freeze: Some(200),
            },
        );
    });
    refused(
        &send(&engine, &world, PLACE, &practice_token(), &call_buy(260)),
        "quantity_admission",
        "Max 195 per order for NIFTY. Place smaller orders.",
    );
}

#[test]
fn commodities_are_refused_and_shares_need_no_lot() {
    let (engine, world) = engine();
    let mut crude = call_buy(1);
    crude["symbol"] = json!("CRUDEOIL18JAN27FUT");
    crude["exchange"] = json!("MCX");
    crude["product"] = json!("NRML");
    refused(
        &send(&engine, &world, PLACE, &live_token(), &crude),
        "quantity_admission",
        "Not placed. The lot size for CRUDEOIL isn't verified.",
    );
    let shares = send(&engine, &world, PLACE, &practice_token(), &limit_buy(150));
    assert_eq!(shares.status, StatusCode::OK, "{:?}", shares.body);
    // A contract named on a cash exchange is still a contract.
    let mut disguised = call_buy(65);
    disguised["exchange"] = json!("NSE");
    let answer = send(&engine, &world, PLACE, &live_token(), &disguised);
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{:?}", answer.body);
}

#[test]
fn a_whole_lot_order_past_five_thousand_units_is_not_stopped_by_an_old_cap() {
    let (engine, world) = engine();
    world.with(|w| {
        w.terms.insert(
            "NFO:IDEA29DEC2610CE".to_owned(),
            ContractTerms {
                lot_size: 71_475,
                freeze: Some(1_600_000),
            },
        );
    });
    let mut body = call_buy(142_950);
    body["symbol"] = json!("IDEA29DEC2610CE");
    body["price"] = json!("0.50");
    world.with(|w| w.ltp = Some(d("0.50")));
    let answer = send(&engine, &world, PLACE, &live_token(), &body);
    assert_eq!(answer.code(), "live_path_locked", "{:?}", answer.body);
}

#[test]
fn a_larger_exit_is_never_held_to_the_lots_limit() {
    let (engine, world) = engine();
    let hold = |quantity: &str| {
        world.with(|w| {
            w.positions = vec![LivePosition {
                symbol: NIFTY_CALL.to_owned(),
                exchange: "NFO".to_owned(),
                product: "MIS".to_owned(),
                quantity: quantity.to_owned(),
            }];
        });
    };
    let mut exit = call_buy(650);
    exit["action"] = json!("SELL");
    hold("650");
    let answer = send(&engine, &world, PLACE, &live_token(), &exit);
    assert_eq!(answer.code(), "live_path_locked", "{:?}", answer.body);
    // It goes on without the file too: it can only reduce.
    world.with(|w| w.terms.clear());
    let answer = send(&engine, &world, PLACE, &live_token(), &exit);
    assert_eq!(answer.code(), "live_path_locked", "{:?}", answer.body);
    // One lot more than is held is an entry.
    world.with(|w| {
        w.terms.insert(
            format!("NFO:{NIFTY_CALL}"),
            ContractTerms {
                lot_size: 65,
                freeze: Some(1_800),
            },
        );
    });
    hold("585");
    let answer = send(&engine, &world, PLACE, &live_token(), &exit);
    refused(&answer, "order_lots_limit", TOO_MANY);
    // Saying it is an exit proves nothing in Live.
    exit["exit_only"] = json!(true);
    let answer = send(&engine, &world, PLACE, &live_token(), &exit);
    refused(&answer, "order_lots_limit", TOO_MANY);
}

#[test]
fn a_practice_exit_of_everything_held_goes_through() {
    let (engine, world) = engine();
    for quantity in [325, 325] {
        let bought = send(
            &engine,
            &world,
            PLACE,
            &practice_token(),
            &call_buy(quantity),
        );
        assert_eq!(bought.status, StatusCode::OK, "{:?}", bought.body);
        engine.on_tick("NFO", NIFTY_CALL, d("117"), open_market());
        world.with(|w| {
            let later = flinttrade_core::ist::IstDateTime::new(date!(2026 - 12 - 21), time!(10:32));
            w.now = Some(later);
        });
    }
    let mut exit = call_buy(650);
    exit["action"] = json!("SELL");
    let sold = send(&engine, &world, PLACE, &practice_token(), &exit);
    assert_eq!(sold.status, StatusCode::OK, "{:?}", sold.body);
}

#[test]
fn a_live_modify_that_changes_the_quantity_is_checked_like_a_new_order() {
    let (engine, world) = engine();
    let live = live_token();
    let mut order = resting(130, "118");
    order.symbol = NIFTY_CALL.to_owned();
    order.exchange = "NFO".to_owned();
    world.with(|w| w.open_order = Some(order));
    let to = |quantity: i64| json!({"order_id": "77", "broker": "upstox", "quantity": quantity});
    let modify = |body: &Value| send(&engine, &world, MODIFY, &live, body);
    refused(
        &modify(&to(100)),
        "quantity_admission",
        "Quantity must be a multiple of the lot size (65).",
    );
    refused(
        &modify(&to(1_820)),
        "quantity_admission",
        "Max 1,755 per order for NIFTY. Place smaller orders.",
    );
    refused(&modify(&to(390)), "order_lots_limit", TOO_MANY);
    assert_eq!(modify(&to(325)).code(), "live_path_locked");
    assert_eq!(modify(&to(65)).code(), "live_path_locked");
    let routed = send(
        &engine,
        &world,
        "/api/v1/orders/upstox/modify",
        &live,
        &to(390),
    );
    refused(&routed, "order_lots_limit", TOO_MANY);
    let by_ai = engine.handle(&in_process(post(MODIFY, Some(&live), &to(195))));
    refused(&by_ai, "order_lots_limit", TOO_MANY_AI);

    // A new price alone is no change of size, whatever the file says.
    world.with(|w| w.terms.clear());
    let price = json!({"order_id": "77", "broker": "upstox", "price": "117"});
    assert_eq!(modify(&price).code(), "live_path_locked");
}

#[test]
fn a_practice_modify_that_changes_the_quantity_is_checked_too() {
    let (engine, world) = engine();
    let practice = practice_token();
    let placed = send(&engine, &world, PLACE, &practice, &call_buy(65));
    let id = placed.body["order_id"].clone();
    let to = |quantity: i64| {
        send(
            &engine,
            &world,
            MODIFY,
            &practice,
            &json!({"order_id": id, "quantity": quantity}),
        )
    };
    refused(
        &to(100),
        "quantity_admission",
        "Quantity must be a multiple of the lot size (65).",
    );
    refused(&to(390), "order_lots_limit", TOO_MANY);
    assert_eq!(to(325).status, StatusCode::OK);
    world.with(|w| w.terms.clear());
    let price = json!({"order_id": id, "price": "117"});
    assert_eq!(
        send(&engine, &world, MODIFY, &practice, &price).status,
        StatusCode::OK
    );
}

#[test]
fn a_contract_file_counts_only_for_its_own_day() {
    let at = |day, clock| flinttrade_core::ist::IstDateTime::new(day, clock);
    let monday = date!(2026 - 12 - 21);
    assert_eq!(file_day(at(monday, time!(6:29))), date!(2026 - 12 - 20));
    assert_eq!(file_day(at(monday, time!(6:30))), monday);

    let expiry = date!(2026 - 12 - 29)
        .with_hms(23, 59, 59)
        .expect("time")
        .assume_offset(time::macros::offset!(+5:30))
        .unix_timestamp()
        * 1_000;
    let file = json!([{
        "segment": "NSE_FO", "instrument_type": "CE", "underlying_symbol": "NIFTY",
        "expiry": expiry, "strike_price": 24500.0, "lot_size": 65, "freeze_quantity": 1800.0
    }]);
    let listing = ContractListing::from_upstox(file.to_string().as_bytes()).expect("listing");
    let held = LoadedListings::new();
    let ask = |day, clock| held.terms("NFO", NIFTY_CALL, at(day, clock));
    assert_eq!(ask(monday, time!(10:00)), None, "nothing loaded");
    held.load(Exchange::Nse, monday, listing);
    assert_eq!(ask(monday, time!(10:00)).map(|t| t.lot_size), Some(65));
    let tuesday = date!(2026 - 12 - 22);
    assert_eq!(ask(tuesday, time!(1:00)).map(|t| t.lot_size), Some(65));
    assert_eq!(ask(tuesday, time!(6:30)), None, "yesterday's file");
    assert_eq!(
        held.terms("BFO", NIFTY_CALL, at(monday, time!(10:00))),
        None
    );
}
