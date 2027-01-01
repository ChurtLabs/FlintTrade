//! The mode guard, the GTT refusal and the kill switch: one test per rule
//! of `docs/ORDER_SAFETY.md`, named in `docs/ORDER_SAFETY_RUST.md`.

mod support;

use flinttrade_core::Decimal;
use flinttrade_core::safety::kill::Authorisation;
use flinttrade_engine::http::Response;
use flinttrade_store::EmergencyJournal;
use http::{Method, StatusCode};
use serde_json::json;
use support::*;

// ---------------------------------------------------------------------------
// Row 6: the mode changes only from a screen
// ---------------------------------------------------------------------------

#[test]
fn the_mode_switch_refuses_the_api_key_and_in_process_automation_before_reading_anything() {
    let (engine, world) = engine();
    for path in ["/v1/auth/mode", "/v1/auth/live"] {
        let keyed = request(
            Method::POST,
            path,
            Some(&live_token()),
            &[("X-API-Key", "k")],
            &json!({"pin": "1234"}),
        );
        let refused = engine.handle(&keyed);
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(refused.code(), "mode_switch_screen_only");
        assert_eq!(
            refused.message(),
            "The mode can be changed only from the FlintTrade screen you signed in on. Nothing was changed."
        );

        let automated = in_process(post(path, Some(&live_token()), &json!({})));
        assert_eq!(engine.handle(&automated).code(), "mode_switch_screen_only");
    }
    assert!(
        world.with(|w| w.switch_calls.is_empty()),
        "a refused call changes nothing"
    );

    let screen = post("/v1/auth/live", Some(&practice_token()), &json!({}));
    assert_eq!(engine.handle(&screen).status, StatusCode::OK);
    let back = post("/v1/auth/mode", Some(&live_token()), &json!({}));
    assert_eq!(engine.handle(&back).status, StatusCode::OK);
    assert_eq!(world.with(|w| w.switch_calls.clone()), ["live", "practice"]);
}

// ---------------------------------------------------------------------------
// Row 7: a mode that cannot be read sends nothing
// ---------------------------------------------------------------------------

#[test]
fn a_missing_claim_is_401_and_an_unknown_or_unreadable_one_400() {
    let (engine, world) = engine();
    let body = market("BUY", 1);
    let cases = [
        (None, StatusCode::UNAUTHORIZED, ""),
        (Some("garbage".to_owned()), StatusCode::UNAUTHORIZED, ""),
        (
            Some(token(&json!({"sub": "owner"}))),
            StatusCode::UNAUTHORIZED,
            "",
        ),
        (
            Some(token(&json!({"mode": ""}))),
            StatusCode::UNAUTHORIZED,
            "",
        ),
        (
            Some(token(&json!({"mode": 5}))),
            StatusCode::BAD_REQUEST,
            "",
        ),
        (
            Some(token(&json!({"mode": ["live"]}))),
            StatusCode::BAD_REQUEST,
            "",
        ),
        (
            Some(token(&json!({"mode": "paper"}))),
            StatusCode::BAD_REQUEST,
            "",
        ),
        (
            Some(token(&json!({"mode": "Live"}))),
            StatusCode::BAD_REQUEST,
            "",
        ),
        (
            Some(token(&json!({"mode": "explore"}))),
            StatusCode::FORBIDDEN,
            "mode_blocked",
        ),
    ];
    for path in [PLACE, MODIFY, CANCEL, CANCEL_ALL] {
        for (bearer, status, code) in &cases {
            world.with(|w| w.monotonic += Decimal::ONE);
            let answer = engine.handle(&post(path, bearer.as_deref(), &body));
            assert_eq!(answer.status, *status, "{path} {bearer:?}");
            assert_eq!(answer.code(), *code, "{path} {bearer:?}");
        }
    }
    assert_eq!(book_orders(&engine), 0, "nothing was placed");
}

// ---------------------------------------------------------------------------
// Row 9: the mode guard runs first; a disagreeing header is 403
// ---------------------------------------------------------------------------

#[test]
fn a_mode_header_that_disagrees_with_the_signed_claim_is_403() {
    let (engine, world) = engine();
    engine.on_tick("NSE", "RELIANCE", d("2500"), open_market());
    let practice = practice_token();
    let live = live_token();
    for (bearer, header) in [
        (&practice, "live"),
        (&live, "practice"),
        (&practice, "LIVE"),
    ] {
        for path in [
            PLACE,
            MODIFY,
            CANCEL,
            CANCEL_ALL,
            ROUTED_PLACE,
            EXIT_ALL,
            SMART,
        ] {
            world.with(|w| w.monotonic += Decimal::ONE);
            let answer = engine.handle(&request(
                Method::POST,
                path,
                Some(bearer),
                &[("X-FlintTrade-Mode", header)],
                &json!({"confirm": true, "broker": "upstox"}),
            ));
            assert_eq!(answer.status, StatusCode::FORBIDDEN, "{path} {header}");
            assert_eq!(
                answer.message(),
                "X-FlintTrade-Mode does not match the authenticated mode"
            );
        }
    }
    // Before the decision model or the book.
    assert!(world.with(|w| w.proposals.is_empty()));
    assert_eq!(book_orders(&engine), 0);

    // A header that agrees (in any case) changes nothing.
    let agreeing = request(
        Method::POST,
        PLACE,
        Some(&practice),
        &[("X-FlintTrade-Mode", " Practice ")],
        &market("BUY", 1),
    );
    assert_eq!(engine.handle(&agreeing).status, StatusCode::OK);
}

// ---------------------------------------------------------------------------
// Row 26: GTT is refused on every submit route
// ---------------------------------------------------------------------------

#[test]
fn a_gtt_body_is_422_on_every_submit_route_before_anything_else() {
    let (engine, world) = engine();
    let mut body = limit_buy(1);
    body["variety"] = json!("G.T.T");
    body["confirm"] = json!(true);
    for (path, bearer) in [
        (PLACE, None),
        (PLACE, Some(practice_token())),
        (PLACE, Some(live_token())),
        (ROUTED_PLACE, Some(live_token())),
        (EXIT_ALL, Some(live_token())),
        (SMART, Some(practice_token())),
    ] {
        let answer = engine.handle(&post(path, bearer.as_deref(), &body));
        assert_eq!(answer.status, StatusCode::UNPROCESSABLE_ENTITY, "{path}");
        assert_eq!(answer.code(), "gtt_unsupported");
        assert_eq!(
            answer.message(),
            "Not placed. GTT orders aren't supported right now."
        );
    }
    let bracket = engine.handle(&post(
        BRACKET,
        Some(&live_token()),
        &bracket_body(&json!({"stoploss": "2450", "variety": "gtt"})),
    ));
    assert_eq!(bracket.code(), "gtt_unsupported");
    assert!(
        world.with(|w| w.proposals.is_empty()),
        "before the decision model"
    );
    assert_eq!(world.with(|w| w.live_reads), 0, "before any account read");
    assert_eq!(book_orders(&engine), 0);
}

// ---------------------------------------------------------------------------
// Row 74: POST and DELETE /api/v1/safety/kill-switch
// ---------------------------------------------------------------------------

#[test]
fn the_kill_switch_post_latches_layer_5_first_and_delete_resets_it() {
    let (engine, world) = engine();
    let active = || engine.with_state(|state| state.kill.switch.is_active());

    assert_eq!(
        engine.handle(&post(KILL, None, &json!({}))).status,
        StatusCode::UNAUTHORIZED
    );
    let anonymous = token(&json!({"mode": "live"}));
    assert_eq!(
        engine
            .handle(&post(KILL, Some(&anonymous), &json!({})))
            .status,
        StatusCode::UNAUTHORIZED,
        "an emergency needs the subject and token id"
    );
    let narrowed = engine.handle(&post(
        KILL,
        Some(&locked_live_token()),
        &json!({"broker": "upstox", "account_id": "A1"}),
    ));
    assert_eq!(narrowed.status, StatusCode::BAD_REQUEST, "L5 is global");
    assert!(!active());

    // No dispatcher bound: latched anyway, nothing sent, 207. No PIN needed.
    let latched = engine.handle(&post(
        KILL,
        Some(&locked_live_token()),
        &json!({"reason": "test"}),
    ));
    assert_eq!(latched.status, StatusCode::MULTI_STATUS);
    assert_eq!(latched.body["data"]["is_active"], true);
    assert_eq!(latched.body["data"]["reason"], "test");
    assert_eq!(
        latched.body["data"]["emergency_actions"]["failure"],
        "dispatcher_unavailable"
    );
    assert!(active());
    assert_eq!(world.with(|w| w.emergency_runs), 0);

    // A latched switch refuses every Live order.
    let refused = engine.handle(&post(PLACE, Some(&live_token()), &limit_buy(1)));
    assert_eq!(refused.code(), "kill_switch_active");

    // Reset needs the PIN unlock, then complete emergency writes.
    let locked = request(
        Method::DELETE,
        KILL,
        Some(&locked_live_token()),
        &[],
        &json!({}),
    );
    assert_eq!(engine.handle(&locked).status, StatusCode::FORBIDDEN);
    let reset = request(Method::DELETE, KILL, Some(&live_token()), &[], &json!({}));
    assert_eq!(engine.handle(&reset).status, StatusCode::CONFLICT);
    assert!(active());

    // Overriding the incomplete writes still needs authority over every account.
    let override_body = json!({
        "confirm_incomplete": true, "confirmation": "RESET WITH OPEN EXPOSURE"
    });
    let forced = request(
        Method::DELETE,
        KILL,
        Some(&live_token()),
        &[],
        &override_body,
    );
    assert_eq!(engine.handle(&forced).status, StatusCode::FORBIDDEN);
    assert!(active());

    // With a dispatcher that completes, activation runs it and a reset passes.
    world.with(|w| {
        w.emergency_complete = Some(true);
        w.authorise = Some(Authorisation::Granted);
    });
    let again = engine.handle(&post(KILL, Some(&locked_live_token()), &json!({})));
    assert_eq!(again.status, StatusCode::OK);
    assert_eq!(again.body["data"]["reason"], "Manual kill switch via API");
    assert_eq!(world.with(|w| w.emergency_runs), 1);
    // Not automation, even with the person's own unlocked session.
    let keyed = engine.handle(&request(
        Method::DELETE,
        KILL,
        Some(&live_token()),
        &[("X-API-Key", "k")],
        &json!({}),
    ));
    assert_eq!(keyed.status, StatusCode::FORBIDDEN, "{:?}", keyed.body);
    assert_eq!(keyed.code(), "reset_screen_only");
    assert!(active());
    let reset = engine.handle(&request(
        Method::DELETE,
        KILL,
        Some(&live_token()),
        &[],
        &json!({}),
    ));
    assert_eq!(reset.status, StatusCode::OK);
    assert_eq!(reset.message(), "Kill switch reset. Trading may resume");
    assert!(!active());
}

#[test]
fn every_kill_switch_change_is_audited_and_a_reset_waits_for_its_record() {
    use flinttrade_engine::kill::AuditAction;

    let (engine, world) = engine();
    let active = || engine.with_state(|state| state.kill.switch.is_active());
    world.with(|w| {
        w.emergency_complete = Some(true);
        w.authorise = Some(Authorisation::Granted);
        w.audit_down = true;
    });

    // An activation is never held back by its audit.
    let latched = engine.handle(&post(
        KILL,
        Some(&locked_live_token()),
        &json!({"reason": "flash crash"}),
    ));
    assert_eq!(latched.status, StatusCode::OK);
    assert_eq!(latched.body["data"]["audit_recorded"], false);
    assert!(active());

    // A reset is: with no record written, the switch stays latched.
    let reset = || {
        engine.handle(&request(
            Method::DELETE,
            KILL,
            Some(&live_token()),
            &[],
            &json!({}),
        ))
    };
    let refused = reset();
    assert_eq!(refused.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(active());

    world.with(|w| w.audit_down = false);
    let again = engine.handle(&post(
        KILL,
        Some(&locked_live_token()),
        &json!({"reason": "flash crash"}),
    ));
    assert_eq!(again.body["data"]["audit_recorded"], true);
    assert_eq!(reset().status, StatusCode::OK);
    assert!(!active());

    let audits = world.with(|w| w.audits.clone());
    assert_eq!(audits.len(), 2);
    assert_eq!(audits[0].action, AuditAction::Activated);
    assert_eq!(audits[0].actor_id, "owner");
    assert_eq!(audits[0].reason, "flash crash");
    assert_eq!(audits[0].emergency_complete, Some(true));
    assert_eq!(audits[1].action, AuditAction::Reset);
    assert_eq!(audits[1].emergency_complete, Some(true));
    assert!(!audits[1].override_incomplete);
    assert_eq!(audits[1].at, open_market());
}

fn reset_with(engine: &flinttrade_engine::Engine, body: &serde_json::Value) -> Response {
    engine.handle(&request(
        Method::DELETE,
        KILL,
        Some(&live_token()),
        &[],
        body,
    ))
}

#[test]
fn the_latch_outlives_a_restart_and_a_reset_ends_it() {
    let dir = tempfile::tempdir().expect("dir");
    let journal = EmergencyJournal::new(dir.path());
    let durable = || !journal.all_active().expect("journal").is_empty();
    let (engine, _) = engine_in(dir.path());
    assert_eq!(
        engine
            .handle(&post(PLACE, Some(&live_token()), &limit_buy(1)))
            .code(),
        "live_path_locked",
        "nothing is latched yet"
    );
    let latched = engine.handle(&post(KILL, Some(&locked_live_token()), &json!({})));
    assert_eq!(latched.body["data"]["journal_recorded"], true);
    assert!(durable());

    // A new process: the first Live write of any kind finds the latch. Only a
    // cancel goes on, to the lock.
    let named = json!({"order_id": "1", "broker": "upstox", "account_id": "A1"});
    for (path, body, code) in [
        (PLACE, limit_buy(1), "kill_switch_active"),
        (MODIFY, named.clone(), "kill_switch_active"),
        (CANCEL, named, "live_path_locked"),
    ] {
        let (engine, world) = engine_in(dir.path());
        world.with(|w| w.open_order = Some(resting(10, "2500")));
        let answer = engine.handle(&post(path, Some(&live_token()), &body));
        assert_eq!(answer.code(), code, "{path}");
        assert!(engine.with_state(|state| state.kill.switch.is_active()));
    }

    // Nor does a reset take a new process for an unlatched one.
    let (engine, world) = engine_in(dir.path());
    let plain = json!({});
    assert_eq!(reset_with(&engine, &plain).status, StatusCode::CONFLICT);
    assert!(durable());
    let over = json!({
        "confirm_incomplete": true, "confirmation": "RESET WITH OPEN EXPOSURE"
    });
    world.with(|w| w.authorise = Some(Authorisation::Denied));
    assert_eq!(reset_with(&engine, &over).status, StatusCode::FORBIDDEN);
    assert!(durable());

    // With no audit record the latch stays, the durable one too.
    world.with(|w| {
        w.authorise = Some(Authorisation::Granted);
        w.audit_down = true;
    });
    assert_eq!(
        reset_with(&engine, &over).status,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert!(durable());
    assert!(engine.with_state(|state| state.kill.switch.is_active()));

    world.with(|w| w.audit_down = false);
    assert_eq!(reset_with(&engine, &over).status, StatusCode::OK);
    assert!(!durable());
    assert_eq!(
        engine
            .handle(&post(PLACE, Some(&live_token()), &limit_buy(1)))
            .code(),
        "live_path_locked"
    );
}

#[test]
fn a_journal_that_cannot_be_read_refuses_live_writes_and_resets_but_no_press() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("emergency_intents.sqlite");
    std::fs::write(&path, b"damaged").expect("damage");
    let (engine, world) = engine_in(dir.path());
    let place = post(PLACE, Some(&live_token()), &limit_buy(1));
    let refused = engine.handle(&place);
    assert_eq!(refused.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(refused.code(), "emergency_journal_unavailable");

    world.with(|w| {
        w.emergency_complete = Some(true);
        w.authorise = Some(Authorisation::Granted);
    });
    let pressed = engine.handle(&post(KILL, Some(&locked_live_token()), &json!({})));
    assert_eq!(pressed.status, StatusCode::OK);
    assert_eq!(pressed.body["data"]["journal_recorded"], false);
    assert_eq!(world.with(|w| w.emergency_runs), 1);

    let plain = json!({});
    assert_eq!(
        reset_with(&engine, &plain).status,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        world.with(|w| w.reset_asks),
        0,
        "the writes' owner is asked only once the reset may go ahead"
    );
    // Usable again: the press is written there first, then ended.
    std::fs::remove_file(&path).expect("repair");
    assert_eq!(reset_with(&engine, &plain).status, StatusCode::OK);
    assert!(
        EmergencyJournal::new(dir.path())
            .all_active()
            .expect("journal")
            .is_empty()
    );
}

#[test]
fn an_owner_that_ended_the_shared_latch_itself_is_no_conflict_but_a_new_press_is() {
    let dir = tempfile::tempdir().expect("dir");
    let journal = EmergencyJournal::new(dir.path());
    let (engine, world) = engine_in(dir.path());
    world.with(|w| {
        w.emergency_complete = Some(true);
        w.authorise = Some(Authorisation::Granted);
        w.owner_journal = Some(journal.clone());
        w.pressed_again = true;
    });
    let plain = json!({});
    let press = post(KILL, Some(&locked_live_token()), &plain);
    assert_eq!(engine.handle(&press).status, StatusCode::OK);
    assert_eq!(
        reset_with(&engine, &plain).status,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert!(engine.with_state(|state| state.kill.switch.is_active()));
    assert_eq!(journal.all_active().expect("journal").len(), 1);

    world.with(|w| w.pressed_again = false);
    assert_eq!(reset_with(&engine, &plain).status, StatusCode::OK);
    assert!(!engine.with_state(|state| state.kill.switch.is_active()));
    assert!(journal.all_active().expect("journal").is_empty());
}

#[test]
fn a_host_hands_the_engine_exactly_the_routes_it_answers() {
    use flinttrade_engine::Engine;

    let (engine, _world) = engine();
    let served = [
        (Method::POST, PLACE),
        (Method::POST, MODIFY),
        (Method::POST, CANCEL),
        (Method::POST, CANCEL_ALL),
        (Method::POST, ROUTED_PLACE),
        (Method::POST, "/api/v1/orders/upstox/modify"),
        (Method::POST, "/api/v1/orders/upstox/cancel"),
        (Method::POST, BRACKET),
        (Method::POST, SMART),
        (Method::POST, "/api/v1/orders/options-strategy"),
        (Method::POST, EXIT_ALL),
        (Method::GET, KILL),
        (Method::POST, KILL),
        (Method::DELETE, KILL),
        (Method::GET, "/api/v1/safety/ai-permission"),
        (Method::PUT, "/api/v1/safety/ai-permission"),
        (Method::DELETE, "/api/v1/safety/ai-permission"),
        (Method::POST, "/v1/auth/mode"),
        (Method::POST, "/v1/auth/live"),
    ];
    for (method, path) in &served {
        assert!(Engine::routes(method, path), "{method} {path}");
        let answer = engine.handle(&request(method.clone(), path, None, &[], &json!({})));
        assert_ne!(answer.status, StatusCode::NOT_FOUND, "{method} {path}");
        assert_ne!(
            answer.status,
            StatusCode::METHOD_NOT_ALLOWED,
            "{method} {path}"
        );
    }
    let left = [
        (Method::GET, "/api/v1/orders/brackets"),
        (Method::GET, "/api/v1/orders/smart-route"),
        (Method::POST, "/api/v1/orders/gtt-place"),
        (Method::POST, "/api/v1/orders/basket"),
        (Method::POST, "/api/v1/orders/multi"),
        (Method::POST, "/api/v1/orders/smart-route/j1/cancel"),
        (Method::DELETE, "/api/v1/orders/bracket/b1"),
        (Method::POST, "/api/v1/orders/Upstox/place"),
        (Method::POST, "/api/v1/orders/upstox/exit"),
        (Method::GET, "/v1/auth/mode"),
        (Method::POST, "/v1/auth/login"),
        (Method::POST, "/api/v1/positions"),
    ];
    for (method, path) in &left {
        assert!(!Engine::routes(method, path), "{method} {path}");
    }
}
