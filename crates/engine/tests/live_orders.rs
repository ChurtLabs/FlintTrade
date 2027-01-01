//! What happens to a Live order once it has passed its checks: it reaches the
//! sender once, on its account's turn, with the engine free meanwhile. The
//! app itself has no sender yet, so Live stays locked there.

mod support;

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::ai_orders::AiSource;
use flinttrade_core::codes::{OrderType, Product, Side};
use flinttrade_core::safety::gate::{ActorType, Mode};
use flinttrade_engine::live_orders::Turns;
use flinttrade_engine::{Engine, InProcess, Response};
use http::{Method, StatusCode};
use serde_json::{Value, json};
use support::*;

/// Longer than anything here takes unless it waits for ever.
const PATIENCE: Duration = Duration::from_secs(10);
/// Long enough to see that something is waiting.
const A_WHILE: Duration = Duration::from_millis(200);

fn ask(engine: &Engine, world: &Shared, path: &str, body: &Value) -> Response {
    world.with(|w| w.monotonic += Decimal::ONE);
    engine.handle(&post(path, Some(&live_token()), body))
}

fn on(symbol: &str) -> Value {
    let mut body = limit_buy(1);
    body["symbol"] = json!(symbol);
    body
}

fn named(extra: &Value) -> Value {
    let mut body = json!({"order_id": "77", "broker": "upstox", "account_id": "A1"});
    for (key, value) in extra.as_object().expect("object") {
        body[key] = value.clone();
    }
    body
}

/// Something that stops half way until it is told to go on.
struct Halfway {
    reached: Receiver<()>,
    go: Sender<()>,
}

impl Halfway {
    fn new() -> (Box<dyn FnOnce() + Send>, Self) {
        let (at, reached) = channel();
        let (go, going) = channel::<()>();
        let stop = move || {
            at.send(()).expect("watched");
            going.recv_timeout(PATIENCE).expect("told to go on");
        };
        (Box::new(stop), Self { reached, go })
    }

    fn wait(&self) {
        self.reached.recv_timeout(PATIENCE).expect("got there");
    }

    fn go_on(&self) {
        self.go.send(()).expect("waiting");
    }
}

/// `ask` on a thread of its own, its answer on a channel.
fn aside(engine: &Arc<Engine>, path: &'static str, body: Value) -> Receiver<Response> {
    let (out, answer) = channel();
    let engine = Arc::clone(engine);
    thread::spawn(move || {
        let _ = out.send(engine.handle(&post(path, Some(&live_token()), &body)));
    });
    answer
}

#[test]
fn an_order_that_passes_is_sent_once_as_it_was_checked() {
    let (engine, world) = engine_sending();
    let answer = ask(&engine, &world, PLACE, &limit_buy(3));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(answer.body["order_id"], "B1");
    let sent = world.with(|w| w.sent.clone());
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].what, "place");
    assert_eq!(sent[0].selector, "upstox:A1");
    assert_eq!(sent[0].last, Some(d("2500")));
    let order = sent[0].order.as_ref().expect("order");
    assert_eq!(
        (order.symbol.as_str(), order.quantity, order.side),
        ("RELIANCE", 3, Side::Buy)
    );
    assert_eq!(sent[0].by.mode, Mode::Live);
    assert_eq!(sent[0].by.actor_type, ActorType::Human);
    assert_eq!(sent[0].by.actor_id, "owner");
    assert!(!sent[0].by.jti.is_empty());

    // By the account's own route too.
    let routed = ask(&engine, &world, ROUTED_PLACE, &on("TCS"));
    assert_eq!(routed.status, StatusCode::OK, "{:?}", routed.body);
    assert_eq!(world.with(|w| w.sent.len()), 2);
}

#[test]
fn a_refused_order_is_never_sent() {
    let (engine, world) = engine_sending();
    let place = |body: &Value| ask(&engine, &world, PLACE, body);

    latch(&engine);
    assert_eq!(place(&limit_buy(1)).code(), "kill_switch_active");
    world.with(|w| w.open_order = Some(resting(10, "2500")));
    let fewer = ask(&engine, &world, MODIFY, &named(&json!({"quantity": 5})));
    assert_eq!(fewer.code(), "kill_switch_active");
    engine.with_state(|state| state.kill.switch.clear());

    world.with(|w| w.inputs_unavailable = true);
    assert_eq!(place(&limit_buy(1)).status, StatusCode::SERVICE_UNAVAILABLE);
    world.with(|w| {
        w.inputs_unavailable = false;
        w.positions = ["A", "B", "C", "D", "E", "F", "G", "H", "I", "J"]
            .iter()
            .map(|s| position(s, "1"))
            .collect();
    });
    assert_eq!(place(&limit_buy(1)).code(), "positions_at_limit");
    assert!(world.with(|w| w.sent.is_empty()));
}

#[test]
fn orders_waiting_to_open_positions_count_towards_the_limit() {
    let (engine, world) = engine_sending();
    let place = |body: &Value| ask(&engine, &world, PLACE, body);
    let waiting = |symbol: &str, id: &str| {
        let mut order = resting(10, "2500");
        symbol.clone_into(&mut order.symbol);
        id.clone_into(&mut order.order_id);
        order
    };
    // Eight open and two waiting in other contracts: ten, the limit.
    world.with(|w| {
        w.positions = ["A", "B", "C", "D", "E", "F", "G", "H"]
            .iter()
            .map(|s| position(s, "1"))
            .collect();
        w.open_orders = Some(vec![
            waiting("Y", "1"),
            waiting("Z", "2"),
            waiting("Z", "3"),
        ]);
    });
    let refused = place(&limit_buy(1));
    assert_eq!(refused.code(), "positions_at_limit");
    assert_eq!(
        refused.body["message"],
        "Not placed. You have 8 positions open and orders waiting to open 2 more, and your limit is 10. Close or cancel one, or change the limit in Settings."
    );
    // One that waits on a position already open opens no other.
    world.with(|w| w.open_orders = Some(vec![waiting("Y", "1"), waiting("A", "2")]));
    assert_eq!(place(&limit_buy(1)).status, StatusCode::OK);
    // The order being changed is not counted beside itself.
    world.with(|w| {
        w.open_order = Some(resting(10, "2500"));
        w.open_orders = Some(vec![waiting("Y", "1"), resting(10, "2500")]);
    });
    let more = ask(&engine, &world, MODIFY, &named(&json!({"quantity": 12})));
    assert_eq!(more.status, StatusCode::OK, "{:?}", more.body);
    // Orders that can't be read may hide one.
    world.with(|w| w.open_orders = None);
    assert_eq!(place(&on("TCS")).status, StatusCode::SERVICE_UNAVAILABLE);
}

#[test]
fn a_change_sends_the_whole_order_and_a_cancel_its_number() {
    let (engine, world) = engine_sending();
    world.with(|w| w.open_order = Some(resting(10, "2500")));
    let fewer = ask(&engine, &world, MODIFY, &named(&json!({"quantity": 5})));
    assert_eq!(fewer.status, StatusCode::OK, "{:?}", fewer.body);
    assert_eq!(fewer.body["risk_increasing"], false);
    let more = ask(&engine, &world, MODIFY, &named(&json!({"quantity": 12})));
    assert_eq!(more.body["risk_increasing"], true, "{:?}", more.body);
    let sent = world.with(|w| w.sent.clone());
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].order_id, "77");
    assert_eq!(sent[0].current, Some(resting(10, "2500")));
    let order = sent[0].order.as_ref().expect("order");
    assert_eq!((order.quantity, order.price), (5, d("2500")));
    // Fewer units need no look at the market; more do.
    assert_eq!((sent[0].last, sent[1].last), (None, Some(d("2500"))));

    let cancelled = ask(&engine, &world, CANCEL, &named(&json!({})));
    assert_eq!(cancelled.status, StatusCode::OK, "{:?}", cancelled.body);
    let all = ask(&engine, &world, CANCEL_ALL, &named(&json!({})));
    assert_eq!(all.status, StatusCode::OK, "{:?}", all.body);
    let sent = world.with(|w| w.sent.clone());
    assert_eq!((sent[2].what, sent[2].order_id.as_str()), ("cancel", "77"));
    assert_eq!(sent[3].what, "cancel_all");
}

fn by_codex(engine: &Engine, world: &Shared, path: &str, body: &Value) -> Response {
    world.with(|w| w.monotonic += Decimal::ONE);
    let mode = [("X-FlintTrade-Mode", "live")];
    let mut request = request(Method::POST, path, None, &mode, body);
    request.in_process = Some(InProcess::Ai(AiSource::Codex));
    engine.handle(&request)
}

fn allow_codex(engine: &Engine) {
    let until = open_market().date() + time::Duration::days(3);
    let answer = engine.handle(&request(
        Method::PUT,
        "/api/v1/safety/ai-permission",
        Some(&practice_token()),
        &[],
        &json!({
            "pin": PIN, "ai": "codex", "broker": "upstox", "account_id": "A1",
            "until": until.to_string()
        }),
    ));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
}

#[test]
fn an_ai_order_is_signed_as_that_ai() {
    let (engine, world) = engine_sending();
    allow_codex(&engine);
    let answer = by_codex(&engine, &world, PLACE, &limit_buy(1));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    world.with(|w| w.open_order = Some(resting(10, "2500")));
    let fewer = named(&json!({"quantity": 5}));
    assert_eq!(
        by_codex(&engine, &world, MODIFY, &fewer).status,
        StatusCode::OK
    );
    let none = named(&json!({}));
    assert_eq!(
        by_codex(&engine, &world, CANCEL, &none).status,
        StatusCode::OK
    );
    let sent = world.with(|w| w.sent.clone());
    assert_eq!(sent.len(), 3);
    for write in &sent {
        assert_eq!(write.by.actor_type, ActorType::Agent, "{}", write.what);
        assert_eq!(write.by.intent_source.as_deref(), Some("ai:codex"));
        assert!(!write.by.actor_id.is_empty() && !write.by.jti.is_empty());
    }
    // An order in the person's session that a run of its own sent is an
    // agent's too.
    let run = independent_run(post(PLACE, Some(&live_token()), &on("TCS")));
    world.with(|w| w.monotonic += Decimal::ONE);
    assert_eq!(engine.handle(&run).status, StatusCode::OK);
    let last = world.with(|w| w.sent.last().cloned()).expect("sent");
    assert_eq!(last.by.actor_type, ActorType::Agent);
}

#[test]
fn an_ai_whose_permission_ends_during_the_checks_sends_nothing() {
    let (engine, world) = engine_sending();
    let engine = Arc::new(engine);
    allow_codex(&engine);
    let take_away = |engine: &Arc<Engine>| {
        let engine = Arc::clone(engine);
        Box::new(move || {
            let answer = engine.handle(&request(
                Method::DELETE,
                "/api/v1/safety/ai-permission",
                Some(&practice_token()),
                &[],
                &json!({}),
            ));
            assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
        })
    };
    world.with(|w| w.while_read = Some(take_away(&engine)));
    let placed = by_codex(&engine, &world, PLACE, &limit_buy(1));
    assert_eq!(placed.code(), "ai_live_not_permitted");
    assert!(world.with(|w| w.sent.is_empty()));

    let (engine, world) = engine_sending();
    let engine = Arc::new(engine);
    allow_codex(&engine);
    world.with(|w| {
        w.open_order = Some(resting(1, "2500"));
        w.while_read = Some(take_away(&engine));
    });
    let dearer = named(&json!({"price": "2510"}));
    let changed = by_codex(&engine, &world, MODIFY, &dearer);
    assert_eq!(
        changed.code(),
        "ai_live_not_permitted",
        "{:?}",
        changed.body
    );
    assert!(world.with(|w| w.sent.is_empty()));
}

#[test]
fn the_engine_goes_on_while_an_account_is_read_and_an_order_is_sent() {
    let (engine, world) = engine_sending();
    let engine = Arc::new(engine);
    for sending in [false, true] {
        let (stop, half) = Halfway::new();
        world.with(|w| {
            if sending {
                w.while_sending = Some(stop);
            } else {
                w.while_read = Some(stop);
            }
        });
        let symbol = if sending { "TCS" } else { "INFY" };
        let answer = aside(&engine, PLACE, on(symbol));
        half.wait();
        // The state is free: this would wait for ever otherwise.
        let (out, free) = channel();
        let other = Arc::clone(&engine);
        thread::spawn(move || {
            let _ = out.send(other.with_state(|state| state.kill.switch.is_active()));
        });
        assert_eq!(free.recv_timeout(PATIENCE), Ok(false), "sending {sending}");
        half.go_on();
        let answer = answer.recv_timeout(PATIENCE).expect("answered");
        assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    }
}

#[test]
fn the_next_order_on_an_account_is_checked_once_the_one_before_is_in() {
    let (engine, world) = engine_sending();
    let engine = Arc::new(engine);
    let (stop, half) = Halfway::new();
    world.with(|w| w.while_sending = Some(stop));
    let first = aside(&engine, PLACE, on("TCS"));
    half.wait();
    let second = aside(&engine, PLACE, on("INFY"));
    // Another account does not wait for this one.
    let mut elsewhere = on("SBIN");
    elsewhere["account_id"] = json!("A2");
    let other = aside(&engine, PLACE, elsewhere);
    let other = other.recv_timeout(PATIENCE).expect("answered");
    assert_eq!(other.status, StatusCode::OK, "{:?}", other.body);
    assert!(second.recv_timeout(A_WHILE).is_err(), "its turn is not yet");
    half.go_on();
    for answer in [first, second] {
        let answer = answer.recv_timeout(PATIENCE).expect("answered");
        assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    }
    let order = world.with(|w| w.order_of.clone());
    let sent: Vec<usize> = (0..order.len()).filter(|i| order[*i] == "sent").collect();
    assert_eq!(sent.len(), 3);
    assert!(
        order[sent[1]..sent[2]].contains(&"read"),
        "the account was read again between them: {order:?}"
    );
}

#[test]
fn the_kill_switch_waits_for_the_order_on_its_way_before_it_closes() {
    let (engine, world) = engine_sending();
    let engine = Arc::new(engine);
    world.with(|w| w.emergency_complete = Some(true));
    let (stop, half) = Halfway::new();
    world.with(|w| w.while_sending = Some(stop));
    let order = aside(&engine, PLACE, limit_buy(1));
    half.wait();

    // The press latches at once, and what has not left yet sees it.
    let press = aside(&engine, KILL, json!({"action": "close"}));
    while !engine.with_state(|state| state.kill.switch.is_active()) {
        thread::sleep(Duration::from_millis(5));
    }
    assert!(press.recv_timeout(A_WHILE).is_err(), "it waits");
    assert_eq!(world.with(|w| w.emergency_runs), 0);
    // It can't be turned off meanwhile.
    let off = engine.handle(&request(
        Method::DELETE,
        KILL,
        Some(&live_token()),
        &[],
        &json!({}),
    ));
    assert_ne!(off.status, StatusCode::OK, "{:?}", off.body);

    half.go_on();
    order.recv_timeout(PATIENCE).expect("answered");
    let pressed = press.recv_timeout(PATIENCE).expect("answered");
    assert_eq!(pressed.status, StatusCode::OK, "{:?}", pressed.body);
    world.with(|w| {
        assert!(w.sent[0].stopped, "asked again just before it left");
        let done: Vec<_> = w.order_of.iter().filter(|w| **w != "read").collect();
        assert_eq!(done, [&"sent", &"emergency"]);
    });
}

fn sell(quantity: i64) -> Value {
    let mut body = limit_buy(quantity);
    body["action"] = json!("SELL");
    body
}

#[test]
fn while_stopped_a_person_can_cancel_and_close_but_not_open() {
    let (engine, world) = engine_sending();
    world.with(|w| w.positions = vec![position("RELIANCE", "10")]);
    latch(&engine);
    for path in [CANCEL, CANCEL_ALL, "/api/v1/orders/upstox/cancel"] {
        let answer = ask(&engine, &world, path, &named(&json!({})));
        assert_eq!(answer.status, StatusCode::OK, "{path} {:?}", answer.body);
    }
    let closed = ask(&engine, &world, PLACE, &sell(10));
    assert_eq!(closed.status, StatusCode::OK, "{:?}", closed.body);
    // An exit's order can be moved.
    let mut held = resting(10, "2500");
    held.side = Side::Sell;
    world.with(|w| w.open_order = Some(held));
    let moved = ask(&engine, &world, MODIFY, &named(&json!({"price": "2495"})));
    assert_eq!(moved.status, StatusCode::OK, "{:?}", moved.body);
    let sent = world.with(|w| w.sent.clone());
    assert_eq!(sent.len(), 5);
    assert!(
        sent.iter().all(|write| !write.stopped),
        "the sender lets them go"
    );

    // More than is held, or the side already held, opens a position.
    for body in [sell(11), limit_buy(1)] {
        let answer = ask(&engine, &world, PLACE, &body);
        assert_eq!(answer.code(), "kill_switch_active", "{body}");
    }
    // An account that can't be read proves no exit.
    world.with(|w| w.inputs_unavailable = true);
    assert_ne!(ask(&engine, &world, PLACE, &sell(1)).status, StatusCode::OK);
    assert_eq!(world.with(|w| w.sent.len()), 5);
}

#[test]
fn a_wrong_clock_holds_what_opens_a_position_and_nothing_that_closes_one() {
    let (engine, world) = engine_sending();
    world.with(|w| {
        w.positions = vec![position("RELIANCE", "10")];
        w.clock_ahead = Some(-12.4);
    });
    let refused = ask(&engine, &world, PLACE, &limit_buy(1));
    assert_eq!(refused.code(), "clock_wrong");
    assert_eq!(
        refused.body["message"],
        "This computer's clock is 12 seconds behind, so new Live orders are on hold. Turn on \
         automatic time in the computer's settings, then try again. You can still close positions."
    );
    // More on a resting order adds to the position; less does not.
    world.with(|w| w.open_order = Some(resting(10, "2500")));
    let more = ask(&engine, &world, MODIFY, &named(&json!({"quantity": 12})));
    assert_eq!(more.code(), "clock_wrong", "{:?}", more.body);
    assert_eq!(world.with(|w| w.sent.len()), 0);

    let fewer = ask(&engine, &world, MODIFY, &named(&json!({"quantity": 5})));
    assert_eq!(fewer.status, StatusCode::OK, "{:?}", fewer.body);
    for (path, body) in [(CANCEL, named(&json!({}))), (PLACE, sell(10))] {
        let answer = ask(&engine, &world, path, &body);
        assert_eq!(answer.status, StatusCode::OK, "{path} {:?}", answer.body);
    }
    // A small gap, or one that is not known, holds nothing.
    for (ahead, symbol) in [(Some(4.9), "TCS"), (Some(-4.9), "INFY"), (None, "SBIN")] {
        world.with(|w| w.clock_ahead = ahead);
        let answer = ask(&engine, &world, PLACE, &on(symbol));
        assert_eq!(answer.status, StatusCode::OK, "{ahead:?} {:?}", answer.body);
    }
}

fn put(engine: &Engine, path: &str, body: &Value) -> Response {
    let owner = live_token();
    engine.handle(&request(Method::PUT, path, Some(&owner), &[], body))
}

const LIMITS: &str = "/api/v1/safety/limits";
const PAUSES: &str = "/api/v1/safety/account-pauses";

#[test]
fn a_days_loss_over_every_account_holds_new_live_orders_until_the_next_day() {
    let (engine, world) = engine_sending();
    world.with(|w| {
        w.positions = vec![position("RELIANCE", "10")];
        w.together = Some(d("-90000"));
    });
    // It is off until the person sets it.
    let answer = ask(&engine, &world, PLACE, &on("TCS"));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);

    let set = json!({"pin": PIN, "limits": {"loss_all_rupees": "40000"}});
    assert_eq!(put(&engine, LIMITS, &set).status, StatusCode::OK);
    world.with(|w| w.together = Some(d("-39999.99")));
    let answer = ask(&engine, &world, PLACE, &on("INFY"));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);

    world.with(|w| w.together = Some(d("-40000")));
    let refused = ask(&engine, &world, PLACE, &on("SBIN"));
    assert_eq!(refused.code(), "loss_all_accounts");
    assert_eq!(
        refused.body["message"],
        "Your Live accounts together have lost the amount you set for a day, so new Live orders \
         are on hold until tomorrow. You can still close positions."
    );
    let closed = ask(&engine, &world, PLACE, &sell(10));
    assert_eq!(closed.status, StatusCode::OK, "{:?}", closed.body);
    // Winning some back, or not being able to tell, does not end it today.
    for together in [Some(d("-100")), None] {
        world.with(|w| w.together = together);
        let refused = ask(&engine, &world, PLACE, &on("SBIN"));
        assert_eq!(refused.code(), "loss_all_accounts");
    }
    let practice = engine.handle(&post(PLACE, Some(&practice_token()), &limit_buy(1)));
    assert_eq!(practice.status, StatusCode::OK, "{:?}", practice.body);
}

#[test]
fn a_paused_account_takes_no_new_live_order_and_still_closes() {
    let (engine, world) = engine_sending();
    world.with(|w| w.positions = vec![position("RELIANCE", "10")]);
    let pause = json!({"account": "upstox:A1", "paused": true});
    let paused = put(&engine, PAUSES, &pause);
    assert_eq!(paused.status, StatusCode::OK, "{:?}", paused.body);
    assert_eq!(paused.body["data"]["paused_accounts"], json!(["upstox:A1"]));

    let refused = ask(&engine, &world, PLACE, &on("TCS"));
    assert_eq!(refused.code(), "account_paused");
    let closed = ask(&engine, &world, PLACE, &sell(10));
    assert_eq!(closed.status, StatusCode::OK, "{:?}", closed.body);
    // Another account goes on.
    let mut other = on("TCS");
    other["account_id"] = json!("B2");
    let other = ask(&engine, &world, PLACE, &other);
    assert_ne!(other.code(), "account_paused", "{:?}", other.body);

    // Pausing needs no PIN; letting orders in again does.
    let resume = |pin: &str| json!({"account": "upstox:A1", "paused": false, "pin": pin});
    assert_eq!(put(&engine, PAUSES, &resume("0000")).code(), "pin_wrong");
    let refused = ask(&engine, &world, PLACE, &on("INFY"));
    assert_eq!(refused.code(), "account_paused");
    let resumed = put(&engine, PAUSES, &resume(PIN));
    assert_eq!(resumed.body["data"]["paused_accounts"], json!([]));
    let answer = ask(&engine, &world, PLACE, &on("INFY"));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
}

#[test]
fn an_account_is_paused_only_from_a_screen() {
    let (engine, _) = engine_sending();
    let owner = live_token();
    let body = json!({"account": "upstox:A1", "paused": true});
    let ask = |bearer: Option<&str>, headers: &[(&'static str, &str)], body: &Value| {
        engine.handle(&request(Method::PUT, PAUSES, bearer, headers, body))
    };
    let key = ask(Some(&owner), &[("X-API-Key", "k")], &body);
    assert_eq!(key.code(), "limits_screen_only");
    assert_eq!(ask(None, &[], &body).status, StatusCode::UNAUTHORIZED);
    for wrong in [
        json!({"paused": true}),
        json!({"account": "upstox", "paused": true}),
        json!({"account": "upstox:A1"}),
    ] {
        let refused = ask(Some(&owner), &[], &wrong);
        assert_eq!(refused.code(), "account_pause_invalid", "{wrong}");
    }
}

#[test]
fn a_makers_hold_stops_what_opens_a_position_at_that_broker_and_nothing_that_closes_one() {
    let (engine, world) = engine_sending();
    world.with(|w| {
        w.positions = vec![position("RELIANCE", "10")];
        w.held_at = Some(("upstox", "On hold at Upstox."));
    });
    let refused = ask(&engine, &world, PLACE, &limit_buy(1));
    assert_eq!(refused.code(), "held_by_safety_notice");
    assert_eq!(refused.body["message"], "On hold at Upstox.");
    world.with(|w| w.open_order = Some(resting(10, "2500")));
    let more = ask(&engine, &world, MODIFY, &named(&json!({"quantity": 12})));
    assert_eq!(more.code(), "held_by_safety_notice", "{:?}", more.body);
    assert_eq!(world.with(|w| w.sent.len()), 0);

    let fewer = ask(&engine, &world, MODIFY, &named(&json!({"quantity": 5})));
    assert_eq!(fewer.status, StatusCode::OK, "{:?}", fewer.body);
    for (path, body) in [(CANCEL, named(&json!({}))), (PLACE, sell(10))] {
        let answer = ask(&engine, &world, path, &body);
        assert_eq!(answer.status, StatusCode::OK, "{path} {:?}", answer.body);
    }
    // Another broker's orders go, and so do all of them once it is lifted.
    for (held_at, symbol) in [(Some(("zerodha", "On hold.")), "TCS"), (None, "INFY")] {
        world.with(|w| w.held_at = held_at);
        let answer = ask(&engine, &world, PLACE, &on(symbol));
        assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    }
    world.with(|w| w.held_at = Some(("upstox", "On hold at Upstox.")));
    let practice = engine.handle(&post(PLACE, Some(&practice_token()), &limit_buy(1)));
    assert_eq!(practice.status, StatusCode::OK, "{:?}", practice.body);
}

#[test]
fn a_wrong_clock_holds_no_practice_order() {
    let (engine, world) = engine_sending();
    world.with(|w| w.clock_ahead = Some(3600.0));
    let answer = engine.handle(&post(PLACE, Some(&practice_token()), &limit_buy(1)));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
}

#[test]
fn a_close_counts_the_closing_orders_already_waiting() {
    let (engine, world) = engine_sending();
    let mut waiting = resting(6, "2500");
    waiting.side = Side::Sell;
    world.with(|w| {
        w.positions = vec![position("RELIANCE", "10")];
        w.open_orders = Some(vec![waiting]);
    });
    latch(&engine);
    // With 6 of the 10 waiting to be sold, a fifth unit could turn it short.
    let over = ask(&engine, &world, PLACE, &sell(5));
    assert_eq!(over.code(), "kill_switch_active", "{:?}", over.body);
    let closed = ask(&engine, &world, PLACE, &sell(4));
    assert_eq!(closed.status, StatusCode::OK, "{:?}", closed.body);
    // Orders that can't be read may be closing it already.
    world.with(|w| w.open_orders = None);
    let unread = ask(&engine, &world, PLACE, &sell(4));
    assert_ne!(unread.status, StatusCode::OK, "{:?}", unread.body);
    assert_eq!(world.with(|w| w.sent.len()), 1);
}

#[test]
fn while_stopped_an_ai_can_neither_cancel_nor_close() {
    let (engine, world) = engine_sending();
    world.with(|w| w.positions = vec![position("RELIANCE", "10")]);
    latch(&engine);
    for (path, body) in [(CANCEL, named(&json!({}))), (PLACE, sell(10))] {
        let run = independent_run(post(path, Some(&live_token()), &body));
        world.with(|w| w.monotonic += Decimal::ONE);
        assert_eq!(engine.handle(&run).code(), "kill_switch_active", "{path}");
    }
    assert!(world.with(|w| w.sent.is_empty()));
}

#[test]
fn nothing_of_ones_own_is_sent_while_everything_is_being_closed() {
    let (engine, world) = engine_sending();
    let engine = Arc::new(engine);
    world.with(|w| {
        w.positions = vec![position("RELIANCE", "10")];
        w.emergency_complete = Some(true);
    });
    let (stop, half) = Halfway::new();
    world.with(|w| w.while_sending = Some(stop));
    let order = aside(&engine, PLACE, on("TCS"));
    half.wait();
    let press = aside(&engine, KILL, json!({"action": "close"}));
    while !engine.with_state(|state| state.kill.switch.is_active()) {
        thread::sleep(Duration::from_millis(5));
    }
    for (path, body) in [(CANCEL, named(&json!({}))), (PLACE, sell(10))] {
        let answer = ask(&engine, &world, path, &body);
        assert_eq!(answer.status, StatusCode::CONFLICT, "{path}");
        assert_eq!(answer.code(), "kill_switch_closing", "{path}");
    }
    half.go_on();
    order.recv_timeout(PATIENCE).expect("answered");
    press.recv_timeout(PATIENCE).expect("answered");
    // What it left open is the person's to close.
    let closed = ask(&engine, &world, PLACE, &sell(10));
    assert_eq!(closed.status, StatusCode::OK, "{:?}", closed.body);
}

#[test]
fn an_account_has_one_turn_and_gives_it_back() {
    let turns = Turns::default();
    let moment = Duration::from_millis(20);
    let held = turns.take("upstox:A1", moment).expect("free");
    assert!(turns.any() && !turns.finished(moment));
    assert!(turns.take("upstox:A1", moment).is_none());
    assert!(turns.take("upstox:A2", moment).is_some());
    drop(held);
    assert!(turns.finished(moment) && !turns.any());
    assert!(turns.take("upstox:A1", moment).is_some());
}

#[test]
fn only_a_person_in_live_settles_an_order_with_no_clear_answer() {
    const UNCLEAR: &str = "/api/v1/orders/unclear";
    const SETTLE: &str = "/api/v1/orders/settle";
    assert!(Engine::serves(UNCLEAR) && Engine::serves(SETTLE));
    let (engine, world) = engine_sending();
    let said = json!({"broker": "upstox", "account_id": "A1", "id": "a-1",
        "seen": ["7", "8"], "found": "8"});
    // Nothing is sent, so a stop does not hold it back.
    latch(&engine);
    assert_eq!(ask(&engine, &world, UNCLEAR, &said).status, StatusCode::OK);
    assert_eq!(ask(&engine, &world, SETTLE, &said).status, StatusCode::OK);
    let mut none = said.clone();
    none["found"] = Value::Null;
    assert_eq!(ask(&engine, &world, SETTLE, &none).status, StatusCode::OK);
    let told: Vec<String> = world.with(|w| w.sent.iter().map(|s| s.order_id.clone()).collect());
    assert_eq!(
        told,
        [
            "",
            "a-1 [\"7\", \"8\"] Some(\"8\")",
            "a-1 [\"7\", \"8\"] None"
        ]
    );
    assert_eq!(world.with(|w| w.sent[1].selector.clone()), "upstox:A1");

    // What is not said is never taken as "none of them".
    for missing in ["id", "seen", "found"] {
        let mut body = said.clone();
        body.as_object_mut().expect("object").remove(missing);
        let answer = ask(&engine, &world, SETTLE, &body);
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{missing}");
    }
    for path in [UNCLEAR, SETTLE] {
        let practice = engine.handle(&post(path, Some(&practice_token()), &said));
        assert_eq!(practice.code(), "live_only");
        for automation in [
            InProcess::Ai(AiSource::Codex),
            InProcess::ExecutionBinding,
            InProcess::PracticeAgent,
        ] {
            let mut request = post(path, Some(&live_token()), &said);
            request.in_process = Some(automation);
            assert_eq!(engine.handle(&request).status, StatusCode::FORBIDDEN);
        }
    }
    assert_eq!(world.with(|w| w.sent.len()), 3);
}

#[test]
fn a_person_closes_a_whole_account_after_a_stop_too() {
    let (engine, world) = engine_sending();
    let all = json!({"confirm": true, "broker": "upstox", "account_id": "A1"});
    let refused = |body: &Value| ask(&engine, &world, EXIT_ALL, body).status;
    assert_eq!(
        refused(&json!({"broker": "upstox", "account_id": "A1"})),
        StatusCode::BAD_REQUEST
    );
    world.with(|w| w.inputs_unavailable = true);
    assert_eq!(refused(&all), StatusCode::SERVICE_UNAVAILABLE);
    world.with(|w| w.inputs_unavailable = false);
    let mut request = post(EXIT_ALL, Some(&live_token()), &all);
    request.in_process = Some(InProcess::ExecutionBinding);
    assert_eq!(engine.handle(&request).code(), "person_only");
    assert!(world.with(|w| w.sent.is_empty()));

    assert_eq!(ask(&engine, &world, EXIT_ALL, &all).status, StatusCode::OK);
    latch(&engine);
    assert_eq!(ask(&engine, &world, EXIT_ALL, &all).status, StatusCode::OK);
    let sent = world.with(|w| w.sent.clone());
    let what: Vec<_> = sent.iter().map(|s| (s.what, s.selector.as_str())).collect();
    assert_eq!(what, [("exit_all", "upstox:A1"); 2]);
}

#[test]
fn closing_an_account_holds_up_no_stop() {
    let (engine, world) = engine_sending();
    let engine = Arc::new(engine);
    world.with(|w| w.emergency_complete = Some(true));
    let (stop, halfway) = Halfway::new();
    world.with(|w| w.while_sending = Some(stop));
    let all = json!({"confirm": true, "broker": "upstox", "account_id": "A1"});
    let answer = aside(&engine, EXIT_ALL, all);
    halfway.wait();
    // It would wait for a write on its way.
    let pressed = aside(&engine, KILL, json!({"action": "close"}))
        .recv_timeout(PATIENCE)
        .expect("not held up");
    assert_eq!(pressed.status, StatusCode::OK, "{:?}", pressed.body);
    halfway.go_on();
    let answer = answer.recv_timeout(PATIENCE).expect("answered");
    assert_eq!(answer.status, StatusCode::OK);
}

#[test]
fn a_bracket_hands_its_entry_and_its_one_exit_over_together() {
    let (engine, world) = engine_sending();
    let place = |extra: &Value| ask(&engine, &world, BRACKET, &bracket_body(extra));
    let answer = place(&json!({"stoploss": "2450"}));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(answer.body["legs"], json!(["entry", "stop_loss"]));
    let sent = world.with(|w| std::mem::take(&mut w.sent));
    assert_eq!(sent.len(), 1);
    assert_eq!((sent[0].what, sent[0].last), ("bracket", Some(d("2500"))));
    let (entry, exit) = (sent[0].order.as_ref(), sent[0].exit.as_ref());
    let (entry, exit) = (entry.expect("entry"), exit.expect("exit"));
    assert_eq!((entry.side, entry.quantity), (Side::Buy, 1));
    assert_eq!((exit.side, exit.quantity), (Side::Sell, 1));
    assert_eq!(exit.order_type, OrderType::StopLimit);
    assert_eq!(exit.trigger_price, d("2450"));
    // Past the trigger, so a quick fall still fills it.
    assert!(exit.price < d("2450"), "{}", exit.price);

    // Afresh: the overtrading guard would hold a second entry back.
    let (engine, world) = engine_sending();
    let place = |extra: &Value| ask(&engine, &world, BRACKET, &bracket_body(extra));
    let answer = place(&json!({"target": "2600"}));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let exit = world.with(|w| w.sent.remove(0)).exit.expect("exit");
    assert_eq!(
        (exit.order_type, exit.price, exit.trigger_price),
        (OrderType::Limit, d("2600"), Decimal::ZERO)
    );
    // The account's turn is given back.
    assert_eq!(
        ask(&engine, &world, PLACE, &on("TCS")).status,
        StatusCode::OK
    );

    let (engine, world) = engine_sending();
    let place = |extra: &Value| ask(&engine, &world, BRACKET, &bracket_body(extra));
    for wrong in [
        json!({"stoploss": "2500"}),
        json!({"stoploss": "2510"}),
        json!({"target": "2500"}),
        json!({"target": "2490"}),
    ] {
        let answer = place(&wrong);
        assert_eq!(
            answer.code(),
            "exit_wrong_side",
            "{wrong} {:?}",
            answer.body
        );
    }
    latch(&engine);
    assert_eq!(
        place(&json!({"stoploss": "2450"})).code(),
        "kill_switch_active"
    );
    assert!(world.with(|w| w.sent.is_empty()));
}

#[test]
fn an_entry_goes_with_its_stop_target_and_trail_where_the_broker_holds_them() {
    let (engine, world) = engine_sending();
    let place = |extra: &Value| ask(&engine, &world, BRACKET, &bracket_body(extra));
    let both = json!({"stoploss": "2450", "target": "2600", "trailing_sl": "5"});
    assert_eq!(place(&both).code(), "trailing_unsupported");
    world.with(|w| w.takes_whole = true);
    for (wrong, code) in [
        (
            json!({"stoploss": "2450", "trailing_sl": "5"}),
            "trailing_needs_both",
        ),
        (
            json!({"target": "2600", "trailing_sl": "5"}),
            "trailing_needs_both",
        ),
        (
            json!({"stoploss": "2510", "target": "2600"}),
            "exit_wrong_side",
        ),
        (
            json!({"stoploss": "2450", "target": "2490"}),
            "exit_wrong_side",
        ),
        (
            json!({"stoploss": "2450", "target": "2600", "trailing_sl": "50.05"}),
            "trail_too_wide",
        ),
    ] {
        let answer = place(&wrong);
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{wrong}");
        assert_eq!(answer.code(), code, "{wrong} {:?}", answer.body);
    }
    assert!(world.with(|w| w.sent.is_empty()));

    let answer = place(&both);
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    assert_eq!(answer.body["legs"], json!(["entry", "stop_loss", "target"]));
    let sent = world.with(|w| w.sent.remove(0));
    assert_eq!((sent.what, sent.trail), ("whole_bracket", Some(d("5"))));
    let exit = sent.kept.expect("exits");
    assert_eq!((exit.side, exit.quantity), (Side::Sell, 1));
    let stop = exit.stop.expect("stop");
    assert_eq!((stop.trigger, exit.target), (d("2450"), Some(d("2600"))));
    assert!(stop.limit < stop.trigger);

    // One of them alone is still sent as the entry fills.
    let (engine, world) = engine_sending();
    world.with(|w| w.takes_whole = true);
    let one = bracket_body(&json!({"stoploss": "2450"}));
    assert_eq!(ask(&engine, &world, BRACKET, &one).status, StatusCode::OK);
    assert_eq!(world.with(|w| w.sent.remove(0)).what, "bracket");
}

#[test]
fn a_brackets_exit_sits_on_the_contracts_own_price_step() {
    let (engine, world) = engine_sending();
    world.with(|w| w.price_steps.insert("NSE:RELIANCE".to_owned(), d("2.5")));
    let place = |extra: &Value| ask(&engine, &world, BRACKET, &bracket_body(extra));
    // Refused before the entry goes, which would leave it unprotected.
    let off = place(&json!({"stoploss": "2451"}));
    assert_eq!(off.code(), "price_step", "{:?}", off.body);
    assert!(world.with(|w| w.sent.is_empty()));
    let answer = place(&json!({"stoploss": "2447.5"}));
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let exit = world.with(|w| w.sent.remove(0)).exit.expect("exit");
    assert_eq!(exit.price % d("2.5"), Decimal::ZERO, "{}", exit.price);
}

#[test]
fn only_a_person_in_live_sees_the_brackets_not_done_yet() {
    const BRACKETS: &str = "/api/v1/orders/brackets";
    let (engine, world) = engine_sending();
    let body = json!({"broker": "upstox", "account_id": "A1"});
    latch(&engine);
    assert_eq!(ask(&engine, &world, BRACKETS, &body).status, StatusCode::OK);
    let practice = engine.handle(&post(BRACKETS, Some(&practice_token()), &body));
    assert_eq!(practice.code(), "live_only");
    assert_eq!(world.with(|w| w.sent.len()), 1);
}

#[test]
fn an_options_bracket_stop_has_the_room_the_exchange_gives_it() {
    let (engine, world) = engine_sending();
    world.with(|w| w.ltp = Some(d("118")));
    let mut entry = call_buy(65);
    entry["product"] = json!("NRML");
    let answer = ask(
        &engine,
        &world,
        BRACKET,
        &bracket_body(&json!({"entry": entry, "stoploss": "100"})),
    );
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let exit = world.with(|w| w.sent.remove(0)).exit.expect("exit");
    // 20% under its trigger, where the price guard would stop at 5%.
    assert_eq!((exit.trigger_price, exit.price), (d("100"), d("80")));
}

const KEPT_EXIT: &str = "/api/v1/orders/kept-exit";

/// Ten shares held for delivery, and the engine that may sell them.
fn holding() -> (Engine, Shared) {
    let (engine, world) = engine_sending();
    let mut shares = position("RELIANCE", "10");
    shares.product = "CNC".to_owned();
    world.with(|w| w.positions = vec![shares]);
    (engine, world)
}

fn kept_exit(extra: &Value) -> Value {
    let mut body = json!({
        "symbol": "RELIANCE", "exchange": "NSE", "action": "SELL", "product": "CNC",
        "quantity": 10, "broker": "upstox", "account_id": "A1",
    });
    for (key, value) in extra.as_object().expect("object") {
        body[key] = value.clone();
    }
    body
}

#[test]
fn a_stop_and_a_target_are_kept_at_the_broker_for_what_is_held() {
    let (engine, world) = holding();
    // Nothing trades now, and a person's exit goes on after a stop.
    world.with(|w| w.session_open = false);
    latch(&engine);
    let both = kept_exit(&json!({"stoploss": "2400", "target": "2900"}));
    let answer = ask(&engine, &world, KEPT_EXIT, &both);
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let sent = world.with(|w| w.sent.remove(0));
    assert_eq!((sent.what, sent.selector.as_str()), ("keep", "upstox:A1"));
    let kept = sent.kept.expect("kept");
    assert_eq!((kept.side, kept.quantity), (Side::Sell, 10));
    assert_eq!(kept.target, Some(d("2900")));
    let stop = kept.stop.expect("stop");
    assert_eq!(stop.trigger, d("2400"));
    assert!(stop.limit < d("2400"), "{}", stop.limit);

    let list = json!({"broker": "upstox", "account_id": "A1"});
    let answer = ask(&engine, &world, "/api/v1/orders/kept-exits", &list);
    assert_eq!(answer.status, StatusCode::OK);
    let cancel = "/api/v1/orders/kept-exit-cancel";
    assert_eq!(ask(&engine, &world, cancel, &list).status, 400);
    let one = named(&json!({"order_id": "GTT-1"}));
    assert_eq!(ask(&engine, &world, cancel, &one).status, StatusCode::OK);
    let sent = world.with(|w| w.sent.clone());
    let what: Vec<_> = sent.iter().map(|s| (s.what, s.order_id.as_str())).collect();
    assert_eq!(what, [("kept", ""), ("cancel_kept", "GTT-1")]);
}

#[test]
fn nothing_is_kept_that_could_open_a_position_or_never_fire() {
    let (engine, world) = holding();
    world.with(|w| w.price_steps.insert("NSE:RELIANCE".to_owned(), d("0.1")));
    for (extra, code) in [
        (json!({}), "exit_missing"),
        (
            json!({"stoploss": "2400", "product": "MIS"}),
            "kept_intraday",
        ),
        (json!({"stoploss": "2400", "quantity": 11}), "not_an_exit"),
        (
            json!({"stoploss": "2400", "product": "NRML", "symbol": "TCS"}),
            "not_an_exit",
        ),
        (json!({"stoploss": "2600", "action": "BUY"}), "not_an_exit"),
        (
            json!({"stoploss": "2900", "target": "2400"}),
            "exit_wrong_side",
        ),
        (json!({"target": "2900.05"}), "price_step"),
    ] {
        let answer = ask(&engine, &world, KEPT_EXIT, &kept_exit(&extra));
        assert_eq!(answer.code(), code, "{extra} {:?}", answer.body);
    }
    // A day's stop already waits to sell four of them.
    let mut waiting = resting(4, "2300");
    waiting.side = Side::Sell;
    waiting.product = Product::Cnc;
    world.with(|w| w.open_orders = Some(vec![waiting]));
    let stop = |quantity: i64| kept_exit(&json!({"stoploss": "2400", "quantity": quantity}));
    assert_eq!(
        ask(&engine, &world, KEPT_EXIT, &stop(7)).code(),
        "not_an_exit"
    );
    assert!(world.with(|w| w.sent.is_empty()));
    assert_eq!(ask(&engine, &world, KEPT_EXIT, &stop(6)).status, 200);

    let practice = post(KEPT_EXIT, Some(&practice_token()), &stop(6));
    assert_eq!(engine.handle(&practice).code(), "practice_unsupported");
    let locked = post(KEPT_EXIT, Some(&locked_live_token()), &stop(6));
    assert_eq!(engine.handle(&locked).code(), "live_locked");
    assert_eq!(world.with(|w| w.sent.len()), 1);
}

#[test]
fn a_person_asks_for_the_brokers_own_loss_exit_and_an_ai_cannot() {
    const LOSS_EXIT: &str = "/api/v1/orders/loss-exit";
    let (engine, world) = engine_sending();
    let body = |on: Option<Value>| {
        let mut body = json!({"broker": "dhan", "account_id": "A1"});
        if let Some(on) = on {
            body["on"] = on;
        }
        body
    };
    for (on, what) in [
        (None, "loss_exit"),
        (Some(json!(true)), "loss_exit_on"),
        (Some(json!(false)), "loss_exit_off"),
    ] {
        let answer = ask(&engine, &world, LOSS_EXIT, &body(on));
        assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
        let sent = world.with(|w| w.sent.remove(0));
        assert_eq!((sent.what, sent.selector.as_str()), (what, "dhan:A1"));
    }
    let answer = ask(&engine, &world, LOSS_EXIT, &body(Some(json!("yes"))));
    assert_eq!(answer.code(), "on_invalid");
    let mut by_ai = post(LOSS_EXIT, Some(&live_token()), &body(Some(json!(false))));
    by_ai.in_process = Some(InProcess::Ai(AiSource::Codex));
    assert_eq!(engine.handle(&by_ai).code(), "ai_route_closed");
    by_ai.in_process = Some(InProcess::ExecutionBinding);
    assert_eq!(engine.handle(&by_ai).code(), "person_only");
    let practice = engine.handle(&post(LOSS_EXIT, Some(&practice_token()), &body(None)));
    assert_eq!(practice.code(), "practice_unsupported");
    assert!(world.with(|w| w.sent.is_empty()));
}
