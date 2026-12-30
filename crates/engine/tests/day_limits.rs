//! Today's price range and a share's surveillance measures: warned about once
//! the order has gone, never a reason to refuse one. Only an intraday entry
//! in a share that settles by delivery is refused.

mod support;

use flinttrade_core::orders::nse_daily::Measures;
use flinttrade_engine::{Engine, Response};
use http::StatusCode;
use serde_json::{Value, json};
use support::*;

const KEY: &str = "NSE_EQ|INE002A01018";

/// The share at ₹2,500, its range from ₹2,250 to ₹2,750.
fn ready((engine, world): (Engine, Shared)) -> (Engine, Shared) {
    world.with(|w| {
        w.ltp = Some(d("2500"));
        w.keys.insert("NSE:RELIANCE".to_owned(), KEY.to_owned());
        w.ranges.insert(KEY.to_owned(), (d("2250"), d("2750")));
    });
    (engine, world)
}

fn send(engine: &Engine, world: &Shared, bearer: &str, body: &Value) -> Response {
    world.with(|w| w.monotonic += flinttrade_core::Decimal::ONE);
    engine.handle(&post(PLACE, Some(bearer), body))
}

fn buy(price: &str) -> Value {
    let mut body = limit_buy(1);
    body["price"] = json!(price);
    body
}

fn sell(price: &str) -> Value {
    let mut body = buy(price);
    body["action"] = json!("SELL");
    body
}

fn under(world: &Shared, measures: Measures) {
    world.with(|w| w.measures.insert("RELIANCE".to_owned(), measures));
}

#[test]
fn a_price_outside_todays_range_is_placed_with_a_warning() {
    for (made, bearer) in [
        (support::engine(), practice_token()),
        (engine_sending(), live_token()),
    ] {
        let (engine, world) = ready(made);
        world.with(|w| w.ranges.insert(KEY.to_owned(), (d("2490"), d("2510.50"))));
        let low = send(&engine, &world, &bearer, &buy("2480"));
        assert_eq!(low.status, StatusCode::OK, "{:?}", low.body);
        assert_eq!(
            low.body["price_range"]["warning"],
            "\u{20b9}2480 is outside today's price range for RELIANCE (\u{20b9}2490 to \u{20b9}2510.50). \
             The exchange refuses orders outside it."
        );
    }
    for within in ["2490", "2500", "2510.50"] {
        let (engine, world) = ready(support::engine());
        world.with(|w| w.ranges.insert(KEY.to_owned(), (d("2490"), d("2510.50"))));
        let answer = send(&engine, &world, &practice_token(), &buy(within));
        assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
        assert!(answer.body.get("price_range").is_none());
    }
}

#[test]
fn a_stops_trigger_is_held_to_the_range_too() {
    let (engine, world) = ready(support::engine());
    world.with(|w| w.ranges.insert(KEY.to_owned(), (d("2250"), d("2520"))));
    let mut stop = buy("2520");
    stop["order_type"] = json!("SL");
    stop["trigger_price"] = json!("2530");
    stop["action"] = json!("BUY");
    stop["price"] = json!("2515");
    let answer = send(&engine, &world, &practice_token(), &stop);
    let warning = answer.body["price_range"]["warning"].to_string();
    assert!(warning.contains("2530 is outside"), "{:?}", answer.body);
}

#[test]
fn the_range_is_asked_for_only_after_the_order_has_gone() {
    let (engine, world) = ready(engine_sending());
    send(&engine, &world, &live_token(), &buy("2500"));
    let order_of = world.with(|w| w.order_of.clone());
    let at = |what| order_of.iter().position(|done| *done == what);
    assert!(at("sent").expect("sent") < at("range").expect("asked"));
    // Nor is it asked for an order that never went.
    world.with(|w| {
        w.order_of.clear();
        w.positions = Vec::new();
    });
    let refused = send(&engine, &world, &live_token(), &buy("9000"));
    assert_ne!(refused.status, StatusCode::OK);
    assert!(world.with(|w| !w.order_of.contains(&"range")));
}

#[test]
fn an_order_with_no_known_range_or_measure_has_no_warning() {
    let (engine, world) = ready(support::engine());
    world.with(|w| w.ranges.clear());
    let answer = send(&engine, &world, &practice_token(), &buy("2490"));
    assert_eq!(answer.status, StatusCode::OK);
    assert!(answer.body.get("price_range").is_none());
    assert!(answer.body.get("surveillance").is_none());
}

#[test]
fn a_share_under_surveillance_is_named_with_its_stages() {
    let (engine, world) = ready(support::engine());
    under(
        &world,
        Measures {
            gsm: Some(2),
            short_term_asm: Some(1),
            insolvency: Some(0),
            ..Measures::default()
        },
    );
    let answer = send(&engine, &world, &practice_token(), &buy("2500"));
    assert_eq!(answer.status, StatusCode::OK);
    assert_eq!(
        answer.body["surveillance"]["warning"],
        "RELIANCE is under exchange surveillance: GSM stage 2, short-term ASM stage 1, insolvency. \
         It can need full margin and be hard to sell."
    );
    // One under none is not.
    under(&world, Measures::default());
    let answer = send(&engine, &world, &practice_token(), &buy("2500"));
    assert!(answer.body.get("surveillance").is_none());
}

#[test]
fn an_intraday_entry_in_a_delivery_only_share_is_refused() {
    let delivery_only = Measures {
        delivery_only: true,
        ..Measures::default()
    };
    for bearer in [practice_token(), live_token()] {
        let (engine, world) = ready(support::engine());
        under(&world, delivery_only.clone());
        let mut order = buy("2500");
        let answer = send(&engine, &world, &bearer, &order);
        assert_eq!(answer.code(), "delivery_only", "{:?}", answer.body);
        assert_eq!(
            answer.message(),
            "Not placed. RELIANCE trades for delivery only. Use delivery (CNC) instead."
        );
        order["product"] = json!("CNC");
        let answer = send(&engine, &world, &bearer, &order);
        assert_ne!(answer.code(), "delivery_only");
        // BSE's shares are in other groups.
        order["product"] = json!("MIS");
        order["exchange"] = json!("BSE");
        let answer = send(&engine, &world, &bearer, &order);
        assert_ne!(answer.code(), "delivery_only");
    }
}

#[test]
fn an_exit_is_neither_refused_nor_warned() {
    let (engine, world) = ready(engine_sending());
    under(
        &world,
        Measures {
            gsm: Some(4),
            delivery_only: true,
            ..Measures::default()
        },
    );
    world.with(|w| {
        w.positions = vec![position("RELIANCE", "1")];
        w.ranges.insert(KEY.to_owned(), (d("2490"), d("2495")));
    });
    let answer = send(&engine, &world, &live_token(), &sell("2500"));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert!(answer.body.get("price_range").is_none());
    assert!(answer.body.get("surveillance").is_none());
    assert!(world.with(|w| !w.order_of.contains(&"range")));
}
