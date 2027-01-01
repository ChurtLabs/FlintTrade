//! Reads what the engine's own Practice agent answered in a run of its
//! tests, in which it bought one share because its model chose to, was
//! stopped, and sold it again. Ids are replaced by fixed ones.

use std::path::PathBuf;

use flinttrade_view::agent::{
    AgentEvent, AgentPlan, AgentRun, AgentState, Stage, StartBox, StartForm, Trades, deeds, fault,
    refusal,
};
use flinttrade_view::engine::{Answer, route};
use flinttrade_view::system::Tone;
use flinttrade_view::words::agent as w;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn recorded<T: DeserializeOwned>(name: &str) -> T {
    let path: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "tests/vectors/agent",
        &format!("{name}.json"),
    ]
    .iter()
    .collect();
    let text = std::fs::read_to_string(path).expect("vector file");
    let mut value: Value = serde_json::from_str(&text).expect("vector JSON");
    let answer: Answer<T> =
        serde_json::from_value(value["body"].take()).unwrap_or_else(|e| panic!("{name}: {e}"));
    answer.data
}

fn event(seq: u64, kind: &str, data: Value) -> AgentEvent {
    AgentEvent {
        seq,
        kind: kind.to_owned(),
        data,
        created_at: format!("2026-12-29T04:{:02}:00+00:00", seq % 60),
    }
}

#[test]
fn the_state_says_where_the_agent_is_and_what_it_holds() {
    let idle: AgentState = recorded("status_idle");
    assert_eq!(idle.stage(), Stage::Off);
    assert!(idle.enabled && idle.stage().may_start() && !idle.stage().at_work());
    assert_eq!(idle.plan_rows().len(), 0);

    let running: AgentState = recorded("status_running");
    assert_eq!(running.stage(), Stage::Trading);
    assert!(running.stage().at_work() && !running.stage().may_start());
    let held = &running.position_details["RELIANCE"];
    assert_eq!((held.action.as_str(), held.quantity), ("BUY", 1));
    assert_eq!(
        held.stop_loss.map(|p| p.to_string()).as_deref(),
        Some("121.03")
    );
    assert_eq!((running.entries(), running.cycle_count), (1, 1));
    assert_eq!(running.model_usage.model_calls_used, Some(1));
    let rows = running.plan_rows();
    assert_eq!(rows[0], (w::MAY_TRADE, "RELIANCE".to_owned()));
    assert_eq!(rows[1], (w::LARGEST, "1 unit".to_owned()));
    assert!(rows.contains(&(w::STOP, "2%".to_owned())));
    assert!(rows.contains(&(w::DAY_LOSS, "₹10,000".to_owned())));

    let stopped: AgentState = recorded("status_stopped");
    assert_eq!(stopped.stage(), Stage::Off);
    assert!(stopped.position_details.is_empty());

    let runs: Vec<AgentRun> = recorded("runs");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].config.symbols, ["RELIANCE"]);
    assert_eq!(runs[0].snapshot.entries(), 1);
}

#[test]
fn a_state_the_desk_does_not_know_is_not_called_stopped() {
    assert_eq!(Stage::of("paused_by_moon"), Stage::Unknown);
    assert!(!Stage::Unknown.may_start() && !Stage::Unsure.may_start());
    assert_eq!(Stage::of("reconciliation_required"), Stage::Unsure);
}

#[test]
fn the_record_reads_as_what_it_did_and_why() {
    let events: Vec<AgentEvent> = recorded("events");
    let told = deeds(&events);
    let lines: Vec<(&str, &str)> = told
        .iter()
        .map(|d| (d.what.as_str(), d.why.as_str()))
        .collect();
    assert_eq!(
        lines,
        [
            (w::DID_FLAT, "The day's result is ₹0."),
            ("Sold 1 RELIANCE at ₹123.50", w::BY_RULE),
            (w::DID_END, w::ENDING_ASKED),
            ("Bought 1 RELIANCE at ₹123.50", w::model_chose(true)),
            (w::DID_START, ""),
        ]
    );
    assert!(told.iter().all(|d| d.at.is_some() && d.times == 1));
}

#[test]
fn a_share_left_alone_every_minute_is_one_line_with_a_count() {
    let hold = json!({"actions": {
        "INFY": {"signal": "HOLD", "order": {}},
        "TCS": {"signal": "HOLD", "order": {}},
    }});
    let events: Vec<AgentEvent> = (1..=40)
        .map(|seq| event(seq, "cycle_finished", hold.clone()))
        .collect();
    let told = deeds(&events);
    assert_eq!(told.len(), 1);
    assert_eq!((told[0].times, told[0].seq), (40, 40));
    assert_eq!(told[0].what, "Left INFY and TCS alone");
    assert_eq!(told[0].why, w::MODEL_HELD);
}

#[test]
fn an_order_with_no_clear_end_is_not_called_refused() {
    let order = json!({"symbol": "TCS", "action": "BUY", "quantity": 3});
    let sent = |response: Value| {
        let told = deeds(&[event(
            1,
            "dispatch_result",
            json!({"order": order, "response": response}),
        )]);
        (told[0].what.clone(), told[0].why.clone(), told[0].tone)
    };
    let (what, why, _) = sent(json!({"status": "error", "message": "The kill switch is on."}));
    assert_eq!(what, "Did not buy 3 TCS: the order was refused");
    assert_eq!(why, "The kill switch is on.");
    for unclear in [
        json!({"status": "error", "order_outcome": "unknown", "message": "?"}),
        json!({"status": "error", "code": "practice_reconciliation_required"}),
        json!({"status": "PENDING"}),
        json!({}),
    ] {
        let (what, why, tone) = sent(unclear);
        assert_eq!(what, "Sent an order to buy 3 TCS, with no clear answer");
        assert_eq!((why.as_str(), tone), (w::UNSURE_WHY, Tone::Bad));
    }
}

#[test]
fn its_own_rules_and_the_engines_brakes_are_worded() {
    let told = deeds(&[
        event(
            1,
            "cycle_finished",
            json!({"actions": {"TCS": {"signal": "BUY", "order":
                {"status": "blocked", "reason": "Max trades (5) reached for TCS"}}}}),
        ),
        event(
            2,
            "cycle_finished",
            json!({"actions": {"TCS": {"signal": "SELL", "order":
                {"status": "blocked", "reason": "A rule from a newer engine"}}}}),
        ),
        event(3, "data_unavailable", json!({"symbol": "TCS"})),
        event(4, "model_unavailable", json!({"operation": "analysis"})),
        event(5, "safety_brake", json!({"code": "kill_switch"})),
        event(6, "status_changed", json!({"status": "failed"})),
        event(7, "something_newer", json!({})),
    ]);
    let whats: Vec<(&str, &str)> = told
        .iter()
        .rev()
        .map(|d| (d.what.as_str(), d.why.as_str()))
        .collect();
    assert_eq!(
        whats,
        [
            (
                "Did not buy TCS, though the AI model chose to",
                w::BLOCKED_ENTRIES
            ),
            (
                "Did not sell TCS, though the AI model chose to",
                "A rule from a newer engine"
            ),
            ("Had no price for TCS", w::NO_PRICE_WHY),
            (w::NO_MODEL, w::NO_MODEL_WHY),
            (w::BRAKE, w::BRAKE_WHY),
            (w::DID_FAIL, w::FAULT_MODEL),
        ]
    );
}

#[test]
fn why_the_ai_gave_no_answer_is_worded_where_the_engine_knows() {
    let silent = json!({"operation": "analysis", "reason": "key_refused"});
    let told = deeds(&[
        event(1, "model_unavailable", silent),
        event(2, "status_changed", json!({"status": "failed"})),
    ]);
    let whys: Vec<_> = told.iter().map(|deed| deed.why.as_str()).collect();
    assert_eq!(whys, [flinttrade_view::words::ai_models::KEY_REFUSED; 2]);
}

#[test]
fn a_start_is_sent_only_once_every_box_is_right() {
    let mut form = StartForm::default();
    assert_eq!(form.fault(StartBox::Symbols), Some(w::FAULT_SYMBOLS));
    assert_eq!(form.start(), None);
    form.typed("symbols", " reliance, TCS ,m&m, tcs".to_owned());
    form.typed("day-loss", "₹ 2,500".to_owned());
    form.typed("stop-loss", "1.5%".to_owned());
    let start = form.start().expect("every box is right");
    assert_eq!(
        serde_json::to_value(&start).expect("json"),
        json!({
            "trades": "shares",
            "mode": "practice",
            "symbols": ["RELIANCE", "TCS", "M&M"],
            "exchange": "NSE",
            "product": "MIS",
            "max_position_size": 1,
            "stop_loss_pct": 1.5,
            "take_profit_pct": 4.0,
            "daily_stop_loss": -2500.0,
            "max_trades_per_symbol": 5,
            "entry_rationale": "",
        })
    );
    for (one, bad, fault) in [
        (StartBox::Symbols, "TCS;DROP", w::FAULT_SYMBOLS),
        (StartBox::Symbols, " , ", w::FAULT_SYMBOLS),
        (StartBox::Units, "0", w::FAULT_WHOLE),
        (StartBox::Units, "1.5", w::FAULT_WHOLE),
        (StartBox::Units, "", w::FAULT_WHOLE),
        (StartBox::Stop, "0", w::FAULT_PERCENT),
        (StartBox::Stop, "101", w::FAULT_PERCENT),
        (StartBox::Target, "1e1", w::FAULT_PERCENT),
        (StartBox::Target, "-4", w::FAULT_PERCENT),
        (StartBox::DayLoss, "-100", w::FAULT_AMOUNT),
        (StartBox::DayLoss, "inf", w::FAULT_AMOUNT),
        (StartBox::Entries, "2000", w::FAULT_WHOLE),
    ] {
        let mut form = form.clone();
        form.typed(one.id(), bad.to_owned());
        assert_eq!(form.fault(one), Some(fault), "{one:?} {bad:?}");
        assert_eq!(form.start(), None);
    }
    form.typed("plan", "x".repeat(2001));
    assert_eq!(form.fault(StartBox::Plan), Some(w::FAULT_PLAN));
}

#[test]
fn the_engines_refusals_are_worded_and_an_unknown_one_is_kept() {
    let flat = "Practice positions and pending orders must be flat before starting";
    assert_eq!(refusal(Some(flat)), w::REFUSED_NOT_FLAT);
    assert_eq!(refusal(None), w::REFUSED);
    assert_eq!(
        refusal(Some("Market calendar is unavailable")),
        "Market calendar is unavailable"
    );
    assert_eq!(
        route::agent_events("a b", 7),
        "/api/v1/ai/agent/practice/runs/a%20b/events?after=7&limit=1000"
    );
}

#[test]
fn a_fault_says_what_was_missing_and_never_shows_a_code() {
    let price = "Configured market data unavailable: practice_market_data_unavailable";
    assert_eq!(fault(price).as_deref(), Some(w::FAULT_PRICE));
    let model = "Configured model unavailable; configure a working provider in Settings";
    assert_eq!(fault(model).as_deref(), Some(w::FAULT_MODEL));
    assert_eq!(
        fault("Practice worker stopped: KeyError").as_deref(),
        Some(w::DID_FAIL_WHY)
    );
    assert_eq!(fault(""), None);
    assert_eq!(fault("some_new_code"), None);

    let failed = |before: &str| {
        let events = [
            event(1, before, json!({"symbol": "TCS"})),
            event(2, "status_changed", json!({"status": "failed"})),
        ];
        deeds(&events)[0].why.clone()
    };
    assert_eq!(failed("data_unavailable"), w::FAULT_PRICE);
    assert_eq!(failed("cycle_started"), w::DID_FAIL_WHY);
}

/// The engine's own agent gives the model's reason, and the rule that closed
/// a position.
#[test]
fn an_order_is_told_with_the_reason_it_was_given() {
    let order = |seq, action: &str, by: &str, reason: &str| AgentEvent {
        seq,
        kind: "dispatch_result".to_owned(),
        data: json!({
            "order": {"symbol": "ITC", "action": action, "quantity": 5},
            "response": {"status": "COMPLETE", "fill_price": "400.5"},
            "by": by,
            "reason": reason,
        }),
        created_at: "2026-12-18T05:00:00Z".to_owned(),
    };
    let gone = AgentEvent {
        kind: "closed_elsewhere".to_owned(),
        data: json!({"symbol": "ITC", "quantity": 5}),
        ..order(3, "", "", "")
    };
    let told = deeds(&[
        order(1, "BUY", "model", "It rose all morning."),
        order(2, "SELL", "rule", "stop_loss"),
        gone,
    ]);
    let whys: Vec<_> = told.iter().map(|deed| deed.why.as_str()).collect();
    assert_eq!(
        whys,
        [
            w::CLOSED_ELSEWHERE_WHY,
            w::RULE_STOP,
            "The AI model chose to buy. It said: It rose all morning.",
        ]
    );
}

#[test]
fn on_an_index_it_is_started_with_one_lot_and_wider_exits() {
    let mut form = StartForm::default();
    form.trade(Trades::IndexOptions);
    assert!(!form.asks(StartBox::Symbols) && !form.asks(StartBox::Units));
    form.pick("SENSEX");
    let start = form.start().expect("no symbol is asked for");
    assert_eq!(
        (start.trades, start.max_position_size),
        ("index_options", 1)
    );
    assert_eq!(start.symbols, ["NIFTY"]);
    assert_eq!((start.stop_loss_pct, start.take_profit_pct), (20.0, 40.0));
    form.pick("NIFTY");
    assert!(form.needs_index());
    assert_eq!(form.start(), None);

    form.typed("stop-loss", "15".to_owned());
    form.trade(Trades::Shares);
    assert_eq!(form.text(StartBox::Stop), "15", "what was typed stays");

    let plan: AgentPlan = serde_json::from_value(json!({
        "trades": "index_options", "symbols": ["NIFTY"], "max_position_size": 1,
    }))
    .expect("plan");
    let rows = plan.rows();
    assert_eq!(rows[0], (w::MAY_TRADE, "Options on NIFTY".to_owned()));
    assert_eq!(rows[1], (w::LARGEST, "1 lot".to_owned()));
}

#[test]
fn a_put_is_bought_because_a_fall_was_expected() {
    let order = json!({"symbol": "NIFTY05JAN2726000PE", "action": "BUY", "quantity": 65});
    let filled = json!({"status": "COMPLETE", "fill_price": "120.5"});
    let blocked = json!({"status": "blocked", "reason": "Max trades (1) reached for NIFTY"});
    let told = deeds(&[
        event(
            1,
            "dispatch_result",
            json!({"order": order, "response": filled, "by": "model", "reason": "Under VWAP.",
                "index": "NIFTY", "view": "FALL"}),
        ),
        event(
            2,
            "cycle_finished",
            json!({"actions": {"NIFTY": {"signal": "RISE", "order": blocked}}}),
        ),
    ]);
    assert_eq!(told[1].what, "Bought 65 NIFTY05JAN2726000PE at ₹120.50");
    assert_eq!(
        told[1].why,
        "The AI model expected NIFTY to fall. It said: Under VWAP."
    );
    assert_eq!(
        told[0].what,
        "Did not trade NIFTY, though the AI model expected it to rise"
    );
}
