//! Crypto options in Practice, from the order to the day they settle.

mod support;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::crypto::LIQUIDATION_STRATEGY;
use flinttrade_core::practice::crypto_options::CoinOption;
use flinttrade_core::practice::{EXPIRY_STRATEGY, PracticeStatus};
use flinttrade_engine::{Engine, Response};
use http::StatusCode;
use serde_json::{Value, json};
use support::*;
use time::macros::{date, time};

const PLACE: &str = "/api/v1/orders/place";
const CALL: &str = "C-BTC-90000-311226";

/// The call at $1,000, bid $10 under and offered $10 over.
fn call(mark: &str, index: &str) -> CoinOption {
    let mark = d(mark);
    CoinOption {
        symbol: CALL.to_owned(),
        coins: d("0.001"),
        mark,
        index: d(index),
        bid: Some(mark - Decimal::TEN),
        ask: Some(mark + Decimal::TEN),
        price_step: Some(d("0.1")),
        initial_pct: d("5"),
        maintenance_pct: d("2.5"),
    }
}

/// Sunday night, no Upstox prices.
fn night() -> (Engine, Shared) {
    let (engine, world) = support::engine();
    world.with(|w| {
        w.feed_up = false;
        w.unit_margin = None;
        w.now = Some(IstDateTime::new(date!(2026 - 12 - 27), time!(23:29:50)));
        w.coin_options
            .insert(CALL.to_owned(), call("1000", "90000"));
    });
    (engine, world)
}

fn order(action: &str, contracts: u32, more: &Value) -> Value {
    let mut body = json!({
        "symbol": CALL, "exchange": "CRYPTO", "action": action, "quantity": contracts,
        "product": "NRML", "order_type": "MARKET", "price": 0,
    });
    for (key, value) in more.as_object().expect("object") {
        body[key] = value.clone();
    }
    body
}

fn send(engine: &Engine, world: &Shared, body: &Value) -> Response {
    world.with(|w| w.monotonic += Decimal::ONE);
    engine.handle(&post(PLACE, Some(&practice_token()), body))
}

fn placed(engine: &Engine, world: &Shared, body: &Value) -> Response {
    let answer = send(engine, world, body);
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    answer
}

fn net(engine: &Engine) -> i64 {
    engine.with_state(|state| {
        let mut held = state.practice.book.positions.iter();
        held.find(|p| p.symbol == CALL).map_or(0, |p| p.net_qty)
    })
}

fn used(engine: &Engine) -> Decimal {
    engine.with_state(|state| state.practice.book.capital.used_margin)
}

#[test]
fn it_is_bought_at_the_offer_and_sold_at_the_bid() {
    let (engine, world) = night();
    placed(&engine, &world, &order("BUY", 10, &json!({"leverage": 1})));
    // $1,010 for a thousandth of a coin, at ₹85.
    assert_eq!(used(&engine), d("858.5"));
    assert_eq!(engine.practice_coin_options(), [CALL]);
    assert!(engine.practice_perpetuals().is_empty());
    placed(&engine, &world, &order("SELL", 10, &json!({})));
    assert_eq!((net(&engine), used(&engine)), (0, Decimal::ZERO));
    engine.with_state(|state| {
        let trades = &state.practice.book.trades;
        assert!(trades[0].price >= d("85.85"), "{}", trades[0].price);
        assert!(trades[1].price <= d("84.15"), "{}", trades[1].price);
        assert_eq!(state.practice.book.total_charges(), d("54.16"));
    });
    assert!(
        world.with(|w| w.margin_asks.is_empty()),
        "no broker is asked"
    );
}

#[test]
fn a_seller_blocks_a_share_of_the_coin_and_can_be_liquidated() {
    let (engine, world) = night();
    placed(
        &engine,
        &world,
        &order("SELL", 10, &json!({"leverage": 10})),
    );
    assert_eq!((net(&engine), used(&engine)), (-10, d("7650")));
    engine.on_coin_options(&[call("7000", "96000")], &[]);
    assert_eq!(net(&engine), -10);
    engine.on_coin_options(&[call("7900", "97000")], &[]);
    assert_eq!(net(&engine), 0);
    engine.with_state(|state| {
        let last = state.practice.book.orders.last().expect("order");
        assert_eq!(last.strategy, LIQUIDATION_STRATEGY);
    });
}

#[test]
fn it_is_held_until_the_exchange_says_what_it_paid() {
    let (engine, world) = night();
    placed(&engine, &world, &order("BUY", 10, &json!({"leverage": 1})));
    // Past the wait between two entries.
    world.with(|w| w.now = Some(IstDateTime::new(date!(2026 - 12 - 28), time!(9:0:0))));
    placed(
        &engine,
        &world,
        &order(
            "BUY",
            1,
            &json!({"leverage": 1, "order_type": "LIMIT", "price": "42.5"}),
        ),
    );
    world.with(|w| w.now = Some(IstDateTime::new(date!(2026 - 12 - 31), time!(17:30:05))));
    let late = send(&engine, &world, &order("BUY", 1, &json!({"leverage": 1})));
    assert_eq!(late.body["code"], "crypto_expired", "{:?}", late.body);
    engine.on_coin_options(&[], &[]);
    assert_eq!(net(&engine), 10);
    engine.with_state(|state| {
        let rested = state.practice.book.orders.last().expect("order");
        assert_eq!(rested.status, PracticeStatus::Cancelled);
    });
    engine.on_coin_options(&[], &[(CALL.to_owned(), d("212.5"))]);
    assert_eq!(net(&engine), 0);
    engine.with_state(|state| {
        let book = &state.practice.book;
        let last = book.orders.last().expect("order");
        assert_eq!(
            (last.strategy.as_str(), last.fill_price),
            (EXPIRY_STRATEGY, Some(d("212.5")))
        );
        assert!(book.positions[0].realised_pnl > d("1260"));
    });
    assert!(engine.practice_coin_options().is_empty());
}

#[test]
fn what_nobody_offers_and_what_the_exchange_would_not_take_is_refused() {
    let (engine, world) = night();
    let refused = |body: Value, code: &str| {
        let answer = send(&engine, &world, &body);
        assert_eq!(answer.body["code"], code, "{:?}", answer.body);
        assert_ne!(answer.status, StatusCode::OK);
    };
    refused(order("BUY", 1, &json!({"leverage": 2})), "crypto_leverage");
    refused(
        order("SELL", 1, &json!({"leverage": 21})),
        "crypto_leverage",
    );
    refused(
        order("BUY", 1, &json!({"symbol": "C-BTC-91000-311226"})),
        "crypto_price_unavailable",
    );
    refused(
        order("BUY", 1, &json!({"order_type": "LIMIT", "price": "42.503"})),
        "price_step",
    );
    world.with(|w| {
        let one = w.coin_options.get_mut(CALL).expect("call");
        (one.bid, one.ask) = (None, None);
    });
    refused(order("BUY", 1, &json!({"leverage": 1})), "crypto_no_quote");
    // One held can still be closed, at the mark price.
    world.with(|w| {
        w.coin_options
            .insert(CALL.to_owned(), call("1000", "90000"))
    });
    placed(&engine, &world, &order("BUY", 1, &json!({"leverage": 1})));
    world.with(|w| w.coin_options.get_mut(CALL).expect("call").bid = None);
    placed(
        &engine,
        &world,
        &order("SELL", 1, &json!({"exit_only": true})),
    );
    assert_eq!(net(&engine), 0);
}
