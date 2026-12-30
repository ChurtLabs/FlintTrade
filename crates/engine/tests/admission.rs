//! Admission on every submit route, brackets and Live modifies: one test
//! per rule of `docs/ORDER_SAFETY.md`, named in `docs/ORDER_SAFETY_RUST.md`.

mod support;

use flinttrade_core::codes::Side;
use flinttrade_core::safety::closed::Fill;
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

    // Admission ran: a latched kill switch refuses each one that opens.
    latch(&engine);
    for (path, body) in &submits[..3] {
        let answer = engine.handle(&post(path, Some(&live), body));
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(answer.code(), "kill_switch_active", "{path}");
    }
    engine.with_state(|state| state.kill.switch.clear());

    // The decision model is asked before the layers; on an AI order a denial
    // stops there.
    world.with(|w| {
        w.decision = Some(Verdict {
            allow: false,
            reason: "Not placed. Decision model denied this order: risk".to_owned(),
            max_quantity: Some(0),
            applied_quantity: 0,
        });
    });
    for (path, body) in &submits[..3] {
        let answer = engine.handle(&independent_run(post(path, Some(&live), body)));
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
        // Exit-all says it in words of its own.
        if *path != EXIT_ALL {
            assert_eq!(answer.code(), "account_unread", "{path}");
            assert_eq!(
                answer.message(),
                "Not sent. FlintTrade couldn't read your open positions. Try again in a moment.",
                "{path}"
            );
        }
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
fn losing_live_trades_in_a_row_pause_live_entries() {
    let (engine, world) = engine();
    let live = live_token();
    let fill = |order: &str, side, price, minutes: i64| Fill {
        order_id: order.to_owned(),
        symbol: "SAIL".to_owned(),
        exchange: "NSE".to_owned(),
        product: "MIS".to_owned(),
        side,
        quantity: 10,
        price: d(price),
        at: flinttrade_core::ist::IstDateTime::from_offset(
            open_market().as_offset() - time::Duration::minutes(minutes),
        ),
    };
    let trade = |n: i64, out| {
        [
            fill(&format!("in{n}"), Side::Buy, "100", 20 - n),
            fill(&format!("out{n}"), Side::Sell, out, 20 - n),
        ]
    };
    let place = || engine.handle(&post(PLACE, Some(&live), &limit_buy(1)));
    // Three losses, the last a minute ago: a pause of five minutes.
    let mut fills = [trade(1, "99"), trade(2, "98"), trade(19, "97")].concat();
    world.with(|w| w.fills = fills.clone());
    assert_eq!(place().code(), "overtrading_paused");
    // Reading the same fills again counts none twice, and a trade that did
    // not lose in between breaks the streak.
    fills[3].price = d("101");
    world.with(|w| w.fills = fills);
    assert_eq!(place().code(), "live_path_locked");
}

#[test]
fn a_live_entry_runs_the_overtrading_guard_after_the_five_layers() {
    let (engine, _world) = engine();
    let live = live_token();
    assert_eq!(
        engine
            .handle(&post(PLACE, Some(&live), &limit_buy(1)))
            .code(),
        "live_path_locked"
    );
    // The entry counted at once: the next one inside the cooldown is refused.
    let second = engine.handle(&post(PLACE, Some(&live), &limit_buy(1)));
    assert_eq!(second.status, StatusCode::FORBIDDEN);
    assert_eq!(second.code(), "overtrading_cooldown");
    assert!(
        second
            .message()
            .starts_with("Not placed. You last traded RELIANCE a moment ago. Wait "),
        "{}",
        second.message()
    );
}

#[test]
fn a_live_order_the_layers_refuse_is_403_with_its_layer() {
    let (engine, world) = engine();
    world.with(|w| {
        w.positions = ["A", "B", "C", "D", "E", "F", "G", "H", "I", "J"]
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
fn the_decision_model_reads_a_brackets_note_for_its_entry_only() {
    let (engine, world) = engine();
    let mut body = bracket_body(&json!({"stoploss": "2450"}));
    body["entry"]["note"] = json!("buying the breakout");
    let answer = engine.handle(&post(BRACKET, Some(&live_token()), &body));
    assert_eq!(answer.code(), "live_path_locked", "{:?}", answer.body);
    let sides: Vec<_> = world.with(|w| w.proposals.iter().map(|p| p.side).collect());
    assert_eq!(sides.len(), 1, "the exit leg is not asked about");
}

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

    // One leg: both legs are admitted, the model asked about the entry only,
    // then the lock.
    let one = engine.handle(&independent_run(post(
        BRACKET,
        Some(&live),
        &bracket_body(&json!({"stoploss": "2450"})),
    )));
    assert_eq!(one.code(), "live_path_locked");
    assert_eq!(one.body["legs"], json!(["entry", "stop_loss"]));
    let proposals = world.with(|w| w.proposals.clone());
    assert_eq!(proposals.len(), 1);
    assert_eq!(proposals[0].side.code(), "BUY");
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
        w.positions = ["A", "B", "C", "D", "E", "F", "G", "H", "I", "J"]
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

    // More units: risk-increasing, and L2 refuses at ten open positions.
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
fn while_layer_5_is_latched_a_cancel_goes_on_and_a_change_to_an_entry_does_not() {
    let (engine, world) = engine();
    world.with(|w| w.open_order = Some(resting(10, "2500")));
    latch(&engine);
    let body = json!({"order_id": "77", "quantity": 5, "broker": "upstox"});
    let changed = engine.handle(&post(MODIFY, Some(&live_token()), &body));
    assert_eq!(changed.code(), "kill_switch_active");
    for path in [CANCEL, CANCEL_ALL, "/api/v1/orders/upstox/cancel"] {
        let answer = engine.handle(&post(path, Some(&live_token()), &body));
        assert_eq!(answer.code(), "live_path_locked", "{path}");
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
