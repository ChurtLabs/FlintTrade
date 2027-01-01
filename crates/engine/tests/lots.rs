//! The size checks on every order: whole lots and the exchange's freeze from
//! the broker's contract file, never from the order, and FlintTrade's own
//! limit in lots.

mod support;

use flinttrade_core::codes::Side;
use flinttrade_core::orders::listing::{ContractListing, ContractTerms};
use flinttrade_engine::contracts::{ContractListings, LoadedListings, file_day};
use flinttrade_engine::live::{LivePosition, OpenOrder};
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

/// The Live account holds `quantity` of the option.
fn hold(world: &Shared, quantity: &str) {
    world.with(|w| {
        w.positions = vec![LivePosition {
            symbol: NIFTY_CALL.to_owned(),
            exchange: "NFO".to_owned(),
            product: "MIS".to_owned(),
            quantity: quantity.to_owned(),
        }];
    });
}

/// A resting sell of the option.
fn resting_sell(id: &str, quantity: i64) -> OpenOrder {
    OpenOrder {
        order_id: id.to_owned(),
        symbol: NIFTY_CALL.to_owned(),
        exchange: "NFO".to_owned(),
        side: Side::Sell,
        ..resting(quantity, "118")
    }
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
        let from_automation = |body: &Value| {
            world.with(|w| w.monotonic += flinttrade_core::Decimal::ONE);
            engine.handle(&independent_run(post(path, Some(&bearer), body)))
        };
        refused(
            &from_automation(&call_buy(130)),
            "order_lots_limit",
            TOO_MANY_AI,
        );
        let keyed = engine.handle(&request(
            http::Method::POST,
            path,
            Some(&bearer),
            &[("X-API-Key", "k")],
            &call_buy(130),
        ));
        if bearer == practice_token() {
            refused(&keyed, "order_lots_limit", TOO_MANY_AI);
        } else {
            assert_eq!(keyed.code(), "api_key_practice_only", "{path}");
        }
        let one = from_automation(&call_buy(65));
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
fn only_an_order_that_reduces_goes_on_in_a_banned_stock() {
    const IN_BAN: &str = "Not placed. SAIL is in the F&O ban today. \
                          Only orders that reduce your position can go through.";
    let symbol = "SAIL29DEC26150CE";
    let terms = ContractTerms {
        lot_size: 65,
        freeze: None,
    };
    let mut order = call_buy(65);
    order["symbol"] = json!(symbol);
    for (path, bearer) in places() {
        let (engine, world) = engine();
        world.with(|w| {
            w.terms.insert(format!("NFO:{symbol}"), terms);
            w.banned = vec!["SAIL".to_owned()];
        });
        refused(
            &send(&engine, &world, path, &bearer, &order),
            "fno_ban",
            IN_BAN,
        );
        // Another stock and an index are not in it.
        let index = send(&engine, &world, path, &bearer, &call_buy(65));
        assert!(passed(&index), "{path}: {:?}", index.body);
        // The shares themselves still trade.
        let mut shares = limit_buy(10);
        shares["symbol"] = json!("SAIL");
        let shares = send(&engine, &world, path, &bearer, &shares);
        assert_ne!(shares.code(), "fno_ban", "{:?}", shares.body);
    }
    let (engine, world) = engine();
    world.with(|w| {
        w.terms.insert(format!("NFO:{symbol}"), terms);
        w.banned = vec!["SAIL".to_owned()];
    });
    hold(&world, "65");
    world.with(|w| w.positions[0].symbol = symbol.to_owned());
    order["action"] = json!("SELL");
    let exit = send(&engine, &world, PLACE, &live_token(), &order);
    assert_eq!(exit.code(), "live_path_locked", "{:?}", exit.body);
    // One that would turn the position over is no exit.
    order["quantity"] = json!(130);
    refused(
        &send(&engine, &world, PLACE, &live_token(), &order),
        "fno_ban",
        IN_BAN,
    );
}

#[test]
fn a_share_upstox_does_not_take_intraday_is_refused_as_intraday_only() {
    const NOT_INTRADAY: &str = "Not placed. Upstox doesn't allow intraday orders in SAIL today. \
                                Use delivery (CNC) instead.";
    let mut order = limit_buy(10);
    order["symbol"] = json!("SAIL");
    for (path, bearer) in places() {
        let (engine, world) = engine();
        world.with(|w| w.no_intraday = vec!["SAIL".to_owned()]);
        order["product"] = json!("MIS");
        refused(
            &send(&engine, &world, path, &bearer, &order),
            "intraday_blocked",
            NOT_INTRADAY,
        );
        order["product"] = json!("CNC");
        let delivery = send(&engine, &world, path, &bearer, &order);
        assert_ne!(delivery.code(), "intraday_blocked", "{:?}", delivery.body);
    }
    // An open intraday position can still be closed.
    let (engine, world) = engine();
    world.with(|w| w.no_intraday = vec!["SAIL".to_owned()]);
    hold(&world, "10");
    world.with(|w| {
        w.positions[0].symbol = "SAIL".to_owned();
        w.positions[0].exchange = "NSE".to_owned();
    });
    order["product"] = json!("MIS");
    order["action"] = json!("SELL");
    let exit = send(&engine, &world, PLACE, &live_token(), &order);
    assert_eq!(exit.code(), "live_path_locked", "{:?}", exit.body);
}

#[test]
fn an_exit_over_the_freeze_goes_on_for_upstox_to_split() {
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
    hold(&world, "650");
    let mut order = call_buy(650);
    order["action"] = json!("SELL");
    // Only an order that says it is an exit is split.
    refused(
        &send(&engine, &world, PLACE, &live_token(), &order),
        "quantity_admission",
        "Max 195 per order for NIFTY. Place smaller orders.",
    );
    order["exit_only"] = json!(true);
    let exit = send(&engine, &world, PLACE, &live_token(), &order);
    assert_eq!(exit.code(), "live_path_locked", "{:?}", exit.body);
    // Nothing is held on the other side, so this is no exit.
    order["action"] = json!("BUY");
    let entry = send(&engine, &world, PLACE, &live_token(), &order);
    assert_eq!(entry.code(), "quantity_admission", "{:?}", entry.body);
    // An exit still counts in whole lots.
    order["action"] = json!("SELL");
    order["quantity"] = json!(640);
    let odd = send(&engine, &world, PLACE, &live_token(), &order);
    assert_eq!(odd.code(), "quantity_admission", "{:?}", odd.body);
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
    let mut exit = call_buy(650);
    exit["action"] = json!("SELL");
    hold(&world, "650");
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
    hold(&world, "585");
    let answer = send(&engine, &world, PLACE, &live_token(), &exit);
    refused(&answer, "order_lots_limit", TOO_MANY);
    // Saying it is an exit proves nothing in Live.
    exit["exit_only"] = json!(true);
    let answer = send(&engine, &world, PLACE, &live_token(), &exit);
    refused(&answer, "order_lots_limit", TOO_MANY);
}

#[test]
fn a_live_exit_stop_past_the_exchange_range_goes_on() {
    let (engine, world) = engine();
    let future = "NIFTY29DEC26FUT";
    world.with(|w| {
        w.terms.insert(
            format!("NFO:{future}"),
            ContractTerms {
                lot_size: 65,
                freeze: Some(1_800),
            },
        );
        w.positions = vec![LivePosition {
            symbol: future.to_owned(),
            exchange: "NFO".to_owned(),
            product: "MIS".to_owned(),
            quantity: "65".to_owned(),
        }];
        w.ltp = Some(d("26100"));
    });
    let mut stop = call_buy(65);
    stop["symbol"] = json!(future);
    stop["action"] = json!("SELL");
    stop["order_type"] = json!("SL");
    stop["trigger_price"] = json!("26000");
    stop["price"] = json!("25400");
    let answer = send(&engine, &world, PLACE, &live_token(), &stop);
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{:?}", answer.body);
    stop["exit_only"] = json!(true);
    let answer = send(&engine, &world, PLACE, &live_token(), &stop);
    assert_eq!(answer.code(), "live_path_locked", "{:?}", answer.body);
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
    let by_ai = engine.handle(&independent_run(post(MODIFY, Some(&live), &to(195))));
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

#[test]
fn a_live_exit_counts_the_exits_already_resting() {
    let (engine, world) = engine();
    let live = live_token();
    let mut exit = call_buy(650);
    exit["action"] = json!("SELL");
    hold(&world, "650");
    let ask = || send(&engine, &world, PLACE, &live, &exit);
    assert_eq!(ask().code(), "live_path_locked");
    // A second one would turn the position over.
    world.with(|w| w.open_orders = Some(vec![resting_sell("77", 650)]));
    refused(&ask(), "order_lots_limit", TOO_MANY);
    // A resting buy, or a sell of something else, takes nothing from it.
    world.with(|w| {
        let buy = OpenOrder {
            side: Side::Buy,
            ..resting_sell("78", 650)
        };
        let other = OpenOrder {
            symbol: "NIFTY29DEC2624600CE".to_owned(),
            ..resting_sell("79", 650)
        };
        w.open_orders = Some(vec![buy, other]);
    });
    assert_eq!(ask().code(), "live_path_locked");
    // Orders that cannot be read prove nothing.
    world.with(|w| w.open_orders = None);
    refused(&ask(), "order_lots_limit", TOO_MANY);
}

#[test]
fn a_live_modify_does_not_count_the_order_it_changes() {
    let (engine, world) = engine();
    hold(&world, "650");
    let order = resting_sell("77", 585);
    world.with(|w| {
        w.open_order = Some(order.clone());
        w.open_orders = Some(vec![order]);
    });
    let raise = json!({"order_id": "77", "broker": "upstox", "quantity": 650});
    let answer = send(&engine, &world, MODIFY, &live_token(), &raise);
    assert_eq!(answer.code(), "live_path_locked", "{:?}", answer.body);
}

#[test]
fn a_live_modify_cannot_turn_a_large_exit_into_an_entry() {
    let (engine, world) = engine();
    hold(&world, "650");
    let order = resting_sell("77", 650);
    world.with(|w| {
        w.open_order = Some(order.clone());
        w.open_orders = Some(vec![order]);
    });
    for change in [json!({"action": "BUY"}), json!({"product": "NRML"})] {
        let mut body = json!({"order_id": "77", "broker": "upstox"});
        for (key, value) in change.as_object().expect("object") {
            body[key] = value.clone();
        }
        let answer = send(&engine, &world, MODIFY, &live_token(), &body);
        refused(&answer, "order_lots_limit", TOO_MANY);
    }
}

#[test]
fn a_smaller_quantity_is_taken_when_the_lot_is_not_known() {
    let (engine, world) = engine();
    let mut order = resting(325, "118");
    order.symbol = NIFTY_CALL.to_owned();
    order.exchange = "NFO".to_owned();
    world.with(|w| w.open_order = Some(order));
    let placed = send(&engine, &world, PLACE, &practice_token(), &call_buy(325));
    let id = placed.body["order_id"].clone();
    world.with(|w| w.terms.clear());
    let cut = |id: Value| json!({"order_id": id, "broker": "upstox", "quantity": 65});
    let live = send(&engine, &world, MODIFY, &live_token(), &cut(json!("77")));
    assert_eq!(live.code(), "live_path_locked", "{:?}", live.body);
    let practice = send(&engine, &world, MODIFY, &practice_token(), &cut(id));
    assert_eq!(practice.status, StatusCode::OK, "{:?}", practice.body);
}

#[test]
fn a_share_order_of_ais_keeps_its_cap_in_practice_too() {
    let (engine, world) = engine();
    world.with(|w| w.ltp = Some(d("2500")));
    world.with(|w| w.monotonic += flinttrade_core::Decimal::ONE);
    let answer = engine.handle(&request(
        http::Method::POST,
        PLACE,
        Some(&practice_token()),
        &[("X-API-Key", "k")],
        &limit_buy(50_001),
    ));
    refused(
        &answer,
        "quantity_admission",
        "Max 50,000 per order for RELIANCE. Place smaller orders.",
    );
}

#[test]
fn an_exit_goes_on_when_only_the_freeze_is_not_known() {
    let (engine, world) = engine();
    let symbol = "USDINR29DEC2685CE";
    world.with(|w| {
        w.terms.insert(
            format!("BCD:{symbol}"),
            ContractTerms {
                lot_size: 65,
                freeze: None,
            },
        );
    });
    hold(&world, "65");
    world.with(|w| {
        w.positions[0].symbol = symbol.to_owned();
        w.positions[0].exchange = "BCD".to_owned();
    });
    let mut order = call_buy(65);
    order["symbol"] = json!(symbol);
    order["exchange"] = json!("BCD");
    let entry = send(&engine, &world, PLACE, &live_token(), &order);
    assert_eq!(entry.code(), "quantity_admission", "{:?}", entry.body);
    order["action"] = json!("SELL");
    let exit = send(&engine, &world, PLACE, &live_token(), &order);
    assert_eq!(exit.code(), "live_path_locked", "{:?}", exit.body);
}

#[test]
fn an_api_key_that_is_not_text_is_still_automation() {
    let (engine, world) = engine();
    world.with(|w| w.monotonic += flinttrade_core::Decimal::ONE);
    let mut order = post(PLACE, Some(&practice_token()), &call_buy(130));
    order.headers.insert(
        "X-API-Key",
        http::HeaderValue::from_bytes(&[0xff]).expect("header"),
    );
    refused(&engine.handle(&order), "order_lots_limit", TOO_MANY_AI);
}
