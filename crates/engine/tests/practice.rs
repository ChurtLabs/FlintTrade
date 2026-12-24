//! The Practice place route over the Practice book: resting orders fill from
//! live ticks, market orders fill only at a fresh tick, the decision model
//! admits entries, and the MIS square-off prices every open MIS position.

mod support;

use flinttrade_core::Decimal;
use flinttrade_core::practice::PracticeStatus;
use flinttrade_engine::live::Verdict;
use http::StatusCode;
use serde_json::json;
use support::*;
use time::macros::{date, time};

fn order_status(engine: &flinttrade_engine::Engine, id: u64) -> PracticeStatus {
    engine.with_state(|state| state.practice.book.order(id).expect("order").status)
}

fn order_id(answer: &flinttrade_engine::Response) -> u64 {
    answer.body["order_id"]
        .as_str()
        .expect("order id")
        .parse()
        .expect("number")
}

#[test]
fn a_practice_limit_order_rests_and_fills_from_live_ticks() {
    let (engine, world) = engine();
    let mut body = limit_buy(2);
    body["price"] = json!("2490.50");
    let answer = engine.handle(&post(PLACE, Some(&practice_token()), &body));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(answer.body["order_status"], "PENDING");
    let id = order_id(&answer);
    assert_eq!(world.with(|w| w.subscribed.clone()), ["NSE:RELIANCE"]);

    // A tick above the limit leaves it resting; one at the limit fills it.
    assert!(
        engine
            .on_tick("NSE", "RELIANCE", d("2495"), open_market())
            .is_empty()
    );
    assert_eq!(order_status(&engine, id), PracticeStatus::Pending);
    assert_eq!(
        engine.on_tick("NSE", "RELIANCE", d("2490.50"), open_market()),
        vec![id]
    );
    engine.with_state(|state| {
        let order = state.practice.book.order(id).expect("order");
        assert_eq!(order.status, PracticeStatus::Complete);
        assert_eq!(
            order.fill_price,
            Some(d("2490.50")),
            "at the limit, exactly"
        );
        let position = &state.practice.book.positions[0];
        assert_eq!(position.net_qty, 2);
    });
}

#[test]
fn a_practice_stop_order_triggers_then_fills_from_live_ticks() {
    let (engine, _world) = engine();
    engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
    let held = engine.handle(&post(PLACE, Some(&practice_token()), &market("BUY", 4)));
    assert_eq!(held.body["order_status"], "COMPLETE");

    let stop = json!({
        "symbol": "RELIANCE", "exchange": "NSE", "action": "SELL", "quantity": 4,
        "product": "MIS", "order_type": "SL-M", "trigger_price": "2450"
    });
    let answer = engine.handle(&post(PLACE, Some(&practice_token()), &stop));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let id = order_id(&answer);
    assert_eq!(order_status(&engine, id), PracticeStatus::Pending);
    assert!(
        engine
            .on_tick("NSE", "RELIANCE", d("2460"), open_market())
            .is_empty()
    );
    assert_eq!(
        engine.on_tick("NSE", "RELIANCE", d("2449.95"), open_market()),
        vec![id]
    );
    engine.with_state(|state| {
        assert_eq!(state.practice.book.positions[0].net_qty, 0);
        assert_eq!(
            state.practice.book.order(id).expect("order").fill_price,
            Some(d("2449.95"))
        );
    });
}

#[test]
fn a_resting_order_whose_ticks_cannot_be_subscribed_is_cancelled() {
    let (engine, world) = engine();
    world.with(|w| w.feed_up = false);
    let answer = engine.handle(&post(PLACE, Some(&practice_token()), &limit_buy(1)));
    assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        answer.message(),
        "Practice order was cancelled because its tick subscription failed"
    );
    assert_eq!(order_status(&engine, 1), PracticeStatus::Cancelled);
}

#[test]
fn a_practice_market_order_fills_only_at_a_fresh_tick_of_the_engines_own() {
    let (engine, world) = engine();
    let practice = practice_token();
    let mut body = market("BUY", 1);
    body["price"] = json!("1");

    // No tick: refused, whatever price the request carries.
    let answer = engine.handle(&post(PLACE, Some(&practice), &body));
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        answer.message(),
        "No live price for RELIANCE. Market orders need a live price from a connected broker."
    );

    // A tick older than 120 seconds is stale.
    engine.on_tick(
        "NSE",
        "RELIANCE",
        d("2500"),
        flinttrade_core::ist::IstDateTime::new(date!(2026 - 12 - 21), time!(10:27:59)),
    );
    world.with(|w| w.monotonic += Decimal::ONE);
    assert_eq!(
        engine.handle(&post(PLACE, Some(&practice), &body)).status,
        StatusCode::BAD_REQUEST
    );

    // A fresh one is the fill, not the request's price.
    engine.on_tick(
        "NSE",
        "RELIANCE",
        d("2501.25"),
        flinttrade_core::ist::IstDateTime::new(date!(2026 - 12 - 21), time!(10:28)),
    );
    world.with(|w| w.monotonic += Decimal::ONE);
    let filled = engine.handle(&post(PLACE, Some(&practice), &body));
    assert_eq!(filled.status, StatusCode::OK, "{:?}", filled.body);
    assert_eq!(filled.body["order_status"], "COMPLETE");
    assert_eq!(filled.body["price"], "2501.25");
    assert_eq!(filled.body["price_source"], "ltp");
}

#[test]
fn a_practice_market_exit_without_a_price_names_the_limit_exit() {
    let (engine, world) = engine();
    engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
    let _ = engine.handle(&post(PLACE, Some(&practice_token()), &market("BUY", 2)));
    world.with(|w| {
        w.now = Some(flinttrade_core::ist::IstDateTime::new(
            date!(2026 - 12 - 21),
            time!(10:40),
        ));
        w.monotonic += Decimal::ONE;
    });
    let answer = engine.handle(&post(PLACE, Some(&practice_token()), &market("SELL", 2)));
    assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    assert_eq!(answer.code(), "practice_exit_no_live_price");
    assert_eq!(
        answer.message(),
        "No live price for RELIANCE. Use a limit exit."
    );
}

#[test]
fn a_practice_option_takes_no_market_order() {
    let (engine, world) = engine();
    world.with(|w| w.session_open = false);
    engine.on_tick("NFO", "NIFTY29DEC2624500CE", d("120"), open_market());
    let body = json!({
        "symbol": "NIFTY29DEC2624500CE", "exchange": "NFO", "action": "BUY", "quantity": 65,
        "product": "MIS", "order_type": "MARKET", "lot_size": 65
    });
    let answer = engine.handle(&post(PLACE, Some(&practice_token()), &body));
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{:?}", answer.body);
    assert_eq!(answer.code(), "order_rule_blocked");
    assert_eq!(
        answer.message(),
        "FlintTrade \u{b7} Market orders aren't accepted on options. Use a limit price."
    );
}

#[test]
fn practice_options_rest_as_limit_orders_and_fill_from_ticks() {
    let (engine, _world) = engine();
    let body = json!({
        "symbol": "NIFTY29DEC2624500CE", "exchange": "NFO", "action": "BUY", "quantity": 65,
        "product": "MIS", "order_type": "LIMIT", "price": "118.05", "lot_size": 65
    });
    let answer = engine.handle(&post(PLACE, Some(&practice_token()), &body));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(answer.body["order_status"], "PENDING");
    let id = order_id(&answer);
    assert_eq!(
        engine.on_tick("NFO", "NIFTY29DEC2624500CE", d("118"), open_market()),
        vec![id]
    );
}

#[test]
fn a_practice_quantity_off_the_lot_or_over_the_freeze_is_refused() {
    let (engine, _world) = engine();
    let mut body = json!({
        "symbol": "NIFTY29DEC2624500CE", "exchange": "NFO", "action": "BUY", "quantity": 70,
        "product": "MIS", "order_type": "LIMIT", "price": "118", "lot_size": 65
    });
    let off_lot = engine.handle(&post(PLACE, Some(&practice_token()), &body));
    assert_eq!(off_lot.code(), "quantity_admission");
    assert_eq!(
        off_lot.message(),
        "Quantity must be a multiple of the lot size (65)."
    );
    body["quantity"] = json!(1_950);
    let over = engine.handle(&post(PLACE, Some(&practice_token()), &body));
    assert_eq!(over.code(), "quantity_admission");
    assert_eq!(
        over.message(),
        "Max 1,755 per order for NIFTY. Place smaller orders."
    );
}

#[test]
fn the_decision_model_admits_practice_entries_and_exits_skip_it() {
    let (engine, world) = engine();
    engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
    assert_eq!(
        engine
            .handle(&post(PLACE, Some(&practice_token()), &market("BUY", 2)))
            .status,
        StatusCode::OK
    );
    world.with(|w| {
        w.decision = Some(Verdict {
            allow: false,
            reason: flinttrade_engine::live::DECISION_MODEL_DOWN.to_owned(),
            max_quantity: None,
            applied_quantity: 0,
        });
        w.monotonic += Decimal::ONE;
    });
    let mut entry = market("BUY", 1);
    entry["symbol"] = json!("TCS");
    engine.on_tick("NSE", "TCS", d("3500"), open_market());
    let refused = engine.handle(&post(PLACE, Some(&practice_token()), &entry));
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert_eq!(refused.code(), "decision_model_denied");
    assert_eq!(
        refused.message(),
        "Not placed. Decision model is down. Start it from Status."
    );
    assert!(refused.body.get("limits").is_none());

    // Selling what is held is an exit the book proves: it still works.
    let exit = engine.handle(&post(PLACE, Some(&practice_token()), &market("SELL", 2)));
    assert_eq!(exit.status, StatusCode::OK, "{:?}", exit.body);

    // A clamp names the quantity and places nothing.
    world.with(|w| {
        w.decision = Some(Verdict {
            allow: true,
            reason: "size".to_owned(),
            max_quantity: Some(1),
            applied_quantity: 1,
        });
        w.monotonic += Decimal::ONE;
    });
    let mut bigger = market("BUY", 3);
    bigger["symbol"] = json!("TCS");
    let clamp = engine.handle(&post(PLACE, Some(&practice_token()), &bigger));
    assert_eq!(clamp.status, StatusCode::CONFLICT);
    assert_eq!(clamp.code(), "decision_model_clamp");
    assert_eq!(
        clamp.message(),
        "Not placed. Decision model allows up to 1."
    );
}

#[test]
fn practice_entries_have_no_cooldown_and_three_losses_pause_them() {
    let (engine, world) = engine();
    engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
    let place = |action: &str| {
        world.with(|w| w.monotonic += Decimal::ONE);
        engine.handle(&post(PLACE, Some(&practice_token()), &market(action, 1)))
    };
    for _ in 0..12 {
        let answer = place("BUY");
        assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    }
    engine.with_state(|state| {
        for _ in 0..3 {
            state
                .practice
                .book
                .overtrading
                .record_trade_result(d("-1"), open_market());
        }
    });
    let paused = place("BUY");
    assert_eq!(paused.status, StatusCode::FORBIDDEN);
    assert_eq!(paused.code(), "overtrading_paused");
    assert_eq!(place("SELL").status, StatusCode::OK, "an exit still works");
}

#[test]
fn practice_modify_and_cancel_change_resting_orders() {
    let (engine, world) = engine();
    let placed = engine.handle(&post(PLACE, Some(&practice_token()), &limit_buy(1)));
    let id = order_id(&placed);
    world.with(|w| w.monotonic += Decimal::ONE);
    let modified = engine.handle(&post(
        MODIFY,
        Some(&practice_token()),
        &json!({"order_id": id.to_string(), "price": "2480", "pricetype": "LIMIT"}),
    ));
    assert_eq!(modified.status, StatusCode::OK, "{:?}", modified.body);
    assert_eq!(
        engine.with_state(|state| state.practice.book.order(id).expect("order").price),
        d("2480")
    );
    let disagree = engine.handle(&post(
        MODIFY,
        Some(&practice_token()),
        &json!({"order_id": id.to_string(), "order_type": "LIMIT", "pricetype": "SL"}),
    ));
    assert_eq!(disagree.message(), "order_type and pricetype must agree");
    let cancelled = engine.handle(&post(
        CANCEL,
        Some(&practice_token()),
        &json!({"order_id": id}),
    ));
    assert_eq!(cancelled.body["cancel_confirmed"], true);
    assert_eq!(order_status(&engine, id), PracticeStatus::Cancelled);
    let again = engine.handle(&post(
        CANCEL,
        Some(&practice_token()),
        &json!({"order_id": id}),
    ));
    assert_eq!(again.status, StatusCode::BAD_REQUEST);
}

#[test]
fn the_mis_square_off_prices_every_open_mis_position_from_its_latest_tick() {
    let (engine, world) = engine();
    let practice = practice_token();
    for (symbol, price) in [("RELIANCE", "2500"), ("TCS", "3500"), ("INFY", "1500")] {
        engine.on_tick("NSE", symbol, d(price), open_market());
        let mut body = market("BUY", 2);
        body["symbol"] = json!(symbol);
        if symbol == "INFY" {
            body["product"] = json!("NRML");
        }
        world.with(|w| w.monotonic += Decimal::ONE);
        let answer = engine.handle(&post(PLACE, Some(&practice), &body));
        assert_eq!(answer.status, StatusCode::OK, "{symbol} {:?}", answer.body);
    }
    // No position has an exit resting. At 15:15 RELIANCE has a tick from
    // 100 seconds ago, TCS's latest is 10 minutes old.
    let square_off = flinttrade_core::ist::IstDateTime::new(date!(2026 - 12 - 21), time!(15:15));
    engine.on_tick(
        "NSE",
        "RELIANCE",
        d("2510"),
        flinttrade_core::ist::IstDateTime::new(date!(2026 - 12 - 21), time!(15:13:20)),
    );
    engine.on_tick(
        "NSE",
        "TCS",
        d("3490"),
        flinttrade_core::ist::IstDateTime::new(date!(2026 - 12 - 21), time!(15:05)),
    );
    world.with(|w| w.now = Some(square_off));
    let result = engine.practice_square_off();
    assert_eq!(result.closed.len(), 1);
    assert_eq!(result.needs_price, vec!["NSE:TCS".to_owned()]);
    engine.with_state(|state| {
        let book = &state.practice.book;
        let net = |symbol: &str| {
            book.positions
                .iter()
                .find(|p| p.symbol == symbol)
                .map(|p| p.net_qty)
        };
        assert_eq!(net("RELIANCE"), Some(0), "closed at its fresh tick");
        assert_eq!(net("TCS"), Some(2), "stale: stays open, tried again");
        assert_eq!(net("INFY"), Some(2), "NRML is never touched");
        let closing = book.order(result.closed[0]).expect("order");
        assert_eq!(closing.fill_price, Some(d("2510")));
    });

    // A fresh tick for TCS and the next check closes it too.
    engine.on_tick(
        "NSE",
        "TCS",
        d("3495"),
        flinttrade_core::ist::IstDateTime::new(date!(2026 - 12 - 21), time!(15:15)),
    );
    let next = engine.practice_square_off();
    assert_eq!(next.closed.len(), 1);
    assert!(next.needs_price.is_empty());
}

#[test]
fn the_decision_model_cannot_raise_a_quantity() {
    let (engine, world) = engine();
    engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
    world.with(|w| {
        w.decision = Some(Verdict {
            allow: true,
            reason: "room for more".to_owned(),
            max_quantity: Some(50),
            applied_quantity: 50,
        });
    });
    let answer = engine.handle(&post(PLACE, Some(&practice_token()), &market("BUY", 2)));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let id = order_id(&answer);
    assert_eq!(
        engine.with_state(|state| state.practice.book.order(id).expect("order").quantity),
        2,
        "the requested quantity, never the model's"
    );
}
