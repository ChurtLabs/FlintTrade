//! Admission on every submit route, brackets and Live modifies: one test
//! per rule of `docs/ORDER_SAFETY.md`, named in `docs/ORDER_SAFETY_RUST.md`.

mod support;

use flinttrade_engine::live::Verdict;
use http::StatusCode;
use serde_json::json;
use support::*;

// ---------------------------------------------------------------------------
// Row 8: every submit route goes through admission
// ---------------------------------------------------------------------------

#[test]
fn every_submit_route_goes_through_admission_and_live_stays_locked() {
    let (engine, world) = engine();
    let live = live_token();
    let on = |symbol: &str, mut body: serde_json::Value| {
        body["symbol"] = json!(symbol);
        body
    };
    let mut bracket = bracket_body(&json!({"stoploss": "2450"}));
    bracket["entry"]["symbol"] = json!("SBIN");
    let submits = [
        (PLACE, on("RELIANCE", limit_buy(1))),
        (ROUTED_PLACE, on("TCS", limit_buy(1))),
        (BRACKET, bracket),
        (
            EXIT_ALL,
            json!({"confirm": true, "broker": "upstox", "account_id": "A1"}),
        ),
    ];

    // Admission ran: a latched kill switch refuses each one.
    latch(&engine);
    for (path, body) in &submits {
        let answer = engine.handle(&post(path, Some(&live), body));
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(answer.code(), "kill_switch_active", "{path}");
    }
    engine.with_state(|state| state.kill.switch.clear());

    // The decision model is asked before the layers; a denial stops there.
    world.with(|w| {
        w.decision = Some(Verdict {
            allow: false,
            reason: "Not placed. Decision model denied this order: risk".to_owned(),
            max_quantity: Some(0),
            applied_quantity: 0,
        });
    });
    for (path, body) in &submits[..3] {
        let answer = engine.handle(&post(path, Some(&live), body));
        assert_eq!(answer.code(), "decision_model_denied", "{path}");
    }
    world.with(|w| w.decision = None);

    // Passing every check, nothing is sent: the Live path is locked.
    for (path, body) in &submits {
        let answer = engine.handle(&post(path, Some(&live), body));
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(answer.code(), "live_path_locked", "{path}");
    }

    // An unreadable account sends nothing.
    world.with(|w| w.inputs_unavailable = true);
    for (path, body) in &submits {
        let answer = engine.handle(&post(path, Some(&live), body));
        assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE, "{path}");
    }
}

#[test]
fn a_live_place_needs_the_pin_unlock_and_a_named_account() {
    let (engine, _world) = engine();
    let locked = engine.handle(&post(PLACE, Some(&locked_live_token()), &limit_buy(1)));
    assert_eq!(locked.status, StatusCode::FORBIDDEN);
    assert_eq!(locked.message(), "Live mode not unlocked. Verify PIN first");
    let mut unnamed = limit_buy(1);
    unnamed.as_object_mut().expect("object").remove("broker");
    let answer = engine.handle(&post(PLACE, Some(&live_token()), &unnamed));
    assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE);
    let practice_routed =
        engine.handle(&post(ROUTED_PLACE, Some(&practice_token()), &limit_buy(1)));
    assert_eq!(
        practice_routed.status,
        StatusCode::BAD_REQUEST,
        "routed is Live only"
    );
}

#[test]
fn a_live_entry_runs_the_overtrading_guard_after_the_five_layers() {
    let (engine, world) = engine();
    let live = live_token();
    let place = |body: &serde_json::Value| {
        world.with(|w| w.monotonic += flinttrade_core::Decimal::ONE);
        engine.handle(&post(PLACE, Some(&live), body))
    };
    // No wait between entries on one symbol and no daily count of them.
    for _ in 0..12 {
        assert_eq!(place(&limit_buy(1)).code(), "live_path_locked");
    }
    // Three losses in a row pause new entries, and never an exit.
    engine.with_state(|state| {
        for _ in 0..3 {
            state
                .live_guards
                .record_trade_result("upstox:A1", d("-1"), open_market());
        }
    });
    let paused = place(&limit_buy(1));
    assert_eq!(paused.status, StatusCode::FORBIDDEN);
    assert_eq!(paused.code(), "overtrading_paused");
    assert!(
        paused.message().starts_with(
            "Order blocked by safety system [OVERTRADE]: Trading paused after 3 consecutive losses"
        ),
        "{}",
        paused.message()
    );
    world.with(|w| w.positions = vec![position("RELIANCE", "1")]);
    let mut exit = limit_buy(1);
    exit["action"] = json!("SELL");
    assert_eq!(place(&exit).code(), "live_path_locked");
}

#[test]
fn a_live_exit_is_never_put_to_the_decision_model() {
    let (engine, world) = engine();
    world.with(|w| {
        w.positions = vec![position("RELIANCE", "5")];
        w.decision = Some(Verdict {
            allow: false,
            reason: flinttrade_engine::live::DECISION_MODEL_DOWN.to_owned(),
            max_quantity: None,
            applied_quantity: 0,
        });
    });
    let sell = |quantity: i64| {
        let mut body = limit_buy(quantity);
        body["action"] = json!("SELL");
        engine.handle(&post(PLACE, Some(&live_token()), &body))
    };
    assert_eq!(sell(5).code(), "live_path_locked");
    assert!(world.with(|w| w.proposals.is_empty()));
    // More than is held would open a short: that is an entry.
    assert_eq!(sell(6).code(), "decision_model_denied");
}

#[test]
fn no_quantity_cap_of_the_engines_own_stops_an_order() {
    let (engine, _world) = engine();
    // One lot of a low-priced share can be larger than any flat cap.
    let answer = engine.handle(&post(PLACE, Some(&live_token()), &limit_buy(75_000)));
    assert_eq!(answer.code(), "live_path_locked", "{:?}", answer.body);
    // The exchange's freeze quantity still does: NIFTY's is 1,800.
    let mut nifty = limit_buy(1_820);
    nifty["symbol"] = json!("NIFTY29DEC2624500CE");
    nifty["exchange"] = json!("NFO");
    nifty["lot_size"] = json!(65);
    let frozen = engine.handle(&post(PLACE, Some(&live_token()), &nifty));
    assert_eq!(frozen.status, StatusCode::BAD_REQUEST, "{:?}", frozen.body);
}

#[test]
fn a_live_order_the_layers_refuse_is_403_with_its_layer() {
    let (engine, world) = engine();
    world.with(|w| {
        w.positions = ["A", "B", "C", "D", "E"]
            .iter()
            .map(|s| position(s, "1"))
            .collect();
    });
    let answer = engine.handle(&post(PLACE, Some(&live_token()), &limit_buy(1)));
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(answer.code(), "positions_at_limit");
    assert_eq!(answer.body["layer"], "L2_POSITION");
}

// ---------------------------------------------------------------------------
// Row 28: brackets
// ---------------------------------------------------------------------------

#[test]
fn a_bracket_takes_one_stop_loss_or_one_target_and_refuses_the_rest() {
    let (engine, world) = engine();
    let live = live_token();
    let place = |bearer: Option<&str>, body: &serde_json::Value| {
        engine.handle(&post(BRACKET, bearer, body))
    };

    let practice = place(
        Some(&practice_token()),
        &bracket_body(&json!({"stoploss": "2450"})),
    );
    assert_eq!(practice.status, StatusCode::FORBIDDEN);
    assert_eq!(practice.code(), "practice_unsupported");
    let locked = place(
        Some(&locked_live_token()),
        &bracket_body(&json!({"target": "2600"})),
    );
    assert_eq!(locked.code(), "live_locked");
    let anonymous = place(None, &bracket_body(&json!({"target": "2600"})));
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    let explore = place(
        Some(&token(&json!({"mode": "explore"}))),
        &bracket_body(&json!({})),
    );
    assert_eq!(explore.code(), "mode_blocked");

    let cases = [
        (
            json!({"stoploss": "2450", "target": "2600"}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "oco_unsupported",
        ),
        (
            json!({"stoploss": "2450", "trailing_sl": "5"}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "trailing_unsupported",
        ),
        (json!({}), StatusCode::BAD_REQUEST, ""),
        (json!({"stoploss": "abc"}), StatusCode::BAD_REQUEST, ""),
        (json!({"stoploss": "-1"}), StatusCode::BAD_REQUEST, ""),
        (
            json!({"target": "2600", "variety": "gtt"}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "gtt_unsupported",
        ),
        (
            json!({"target": "2600", "variety": "SUPER"}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "broker_held_unsupported",
        ),
        (
            json!({"target": "2600", "variety": "forever"}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "broker_held_unsupported",
        ),
    ];
    for (extra, status, code) in cases {
        let answer = place(Some(&live), &bracket_body(&extra));
        assert_eq!(answer.status, status, "{extra}");
        assert_eq!(answer.code(), code, "{extra}");
    }
    assert!(
        world.with(|w| w.proposals.is_empty()),
        "refused before admission"
    );
    let missing = place(Some(&live), &json!({"stoploss": "2450"}));
    assert_eq!(missing.message(), "'entry' object is required");

    // One leg: both legs are admitted (two proposals), then the lock.
    let one = place(Some(&live), &bracket_body(&json!({"stoploss": "2450"})));
    assert_eq!(one.code(), "live_path_locked");
    assert_eq!(one.body["legs"], json!(["entry", "stop_loss"]));
    let proposals = world.with(|w| w.proposals.clone());
    assert_eq!(proposals.len(), 2);
    assert_eq!(
        proposals[1].side.code(),
        "SELL",
        "the exit leg is the other side"
    );
    assert_eq!(proposals[1].order_type.code(), "SL");
}

// ---------------------------------------------------------------------------
// Row 30: a risk-increasing modify runs the five layers
// ---------------------------------------------------------------------------

#[test]
fn a_risk_increasing_modify_runs_the_layers_and_a_proven_reduction_skips_them() {
    let (engine, world) = engine();
    let live = live_token();
    world.with(|w| {
        w.open_order = Some(resting(10, "2500"));
        w.positions = ["A", "B", "C", "D", "E"]
            .iter()
            .map(|s| position(s, "1"))
            .collect();
    });
    let modify = |body: serde_json::Value| engine.handle(&post(MODIFY, Some(&live), &body));
    let target = json!({"order_id": "77", "broker": "upstox", "account_id": "A1"});
    let with = |extra: serde_json::Value| {
        let mut body = target.clone();
        for (key, value) in extra.as_object().expect("object") {
            body[key] = value.clone();
        }
        body
    };

    // More units: risk-increasing, and L2 refuses at five open positions.
    let bigger = modify(with(json!({"quantity": 20})));
    assert_eq!(bigger.code(), "positions_at_limit");
    // A higher price blocks more margin: risk-increasing too.
    let dearer = modify(with(json!({"price": "2510"})));
    assert_eq!(dearer.code(), "positions_at_limit");
    // Another side is another exposure.
    let flipped = modify(with(json!({"action": "SELL"})));
    assert_eq!(flipped.code(), "positions_at_limit");

    // Fewer units at the same price: proven no increase, no layer runs.
    let reads = world.with(|w| w.live_reads);
    let smaller = modify(with(json!({"quantity": 5})));
    assert_eq!(smaller.code(), "live_path_locked");
    assert_eq!(smaller.body["risk_increasing"], false);
    assert_eq!(
        world.with(|w| w.live_reads),
        reads,
        "the layers' inputs were not read"
    );

    // An unreadable resting order sends nothing.
    world.with(|w| w.open_order = None);
    assert_eq!(
        modify(with(json!({"quantity": 5}))).status,
        StatusCode::SERVICE_UNAVAILABLE
    );
}

#[test]
fn live_modify_cancel_and_cancel_all_are_blocked_while_layer_5_is_latched() {
    let (engine, world) = engine();
    world.with(|w| w.open_order = Some(resting(10, "2500")));
    latch(&engine);
    let body = json!({"order_id": "77", "quantity": 5, "broker": "upstox"});
    for path in [MODIFY, CANCEL, CANCEL_ALL, "/api/v1/orders/upstox/cancel"] {
        let answer = engine.handle(&post(path, Some(&live_token()), &body));
        assert_eq!(answer.code(), "kill_switch_active", "{path}");
    }
    let scoped = engine.handle(&post(
        CANCEL_ALL,
        Some(&live_token()),
        &json!({"broker": "upstox", "strategy": "s1"}),
    ));
    assert_eq!(
        scoped.status,
        StatusCode::BAD_REQUEST,
        "a strategy scope is refused first"
    );
}
