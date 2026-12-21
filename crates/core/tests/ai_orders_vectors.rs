//! Replays `tests/vectors/ai_orders.json`, recorded from today's Python agent
//! by `scripts/record_core_vectors/ai_orders.py`.
//!
//! What the Rust policy keeps from the Python is checked to be the same:
//! the principal, the strategy tag, the product, off by default, one lot (the
//! Python's one unit for a cash share), five orders per symbol, and the
//! comparisons of `_assess_risk` (a P&L at the limit refuses; the count at
//! the limit refuses). What the owner changed is checked to differ, each
//! under its register row in `docs/RUST.md`.

use std::collections::BTreeSet;
use std::str::FromStr;

use flinttrade_core::ai_orders::{
    AI_ACTOR_ID, AI_STRATEGY_TAG, AiAction, AiFacts, AiOrderPolicy, AiSettings, AiSource,
    DEFAULT_MAX_LOTS_PER_ORDER, DEFAULT_MAX_ORDERS_PER_SYMBOL, DEFAULT_PRODUCT, Instrument,
};
use flinttrade_core::codes::Exchange;
use flinttrade_core::safety::gate::{ActorType, GateOrder, Mode, RequestIdentity};
use rust_decimal::Decimal;
use serde_json::Value;

const VECTORS: &str = include_str!("vectors/ai_orders.json");

fn vectors() -> Value {
    serde_json::from_str(VECTORS).expect("vectors")
}

fn s(value: &Value) -> &str {
    value.as_str().unwrap_or_else(|| panic!("text: {value}"))
}

fn u(value: &Value) -> u64 {
    value
        .as_u64()
        .unwrap_or_else(|| panic!("whole number: {value}"))
}

fn money(value: &Value) -> Decimal {
    Decimal::from_str(s(value)).expect("decimal")
}

#[test]
fn the_principal_tag_and_defaults_are_the_pythons() {
    let file = vectors();
    let agent = &file["agent"];
    assert_eq!(s(&agent["actor_type"]), ActorType::Agent.code());
    assert_eq!(s(&agent["actor_id"]), AI_ACTOR_ID);
    assert_eq!(s(&agent["mode"]), Mode::Live.code());
    assert_eq!(s(&agent["order"]["strategy"]), AI_STRATEGY_TAG);
    assert_eq!(s(&agent["order"]["product"]), DEFAULT_PRODUCT.code());

    let defaults = AiSettings::default();
    assert_eq!(agent["flag_default"].as_bool(), Some(defaults.enabled));
    let config = &agent["config_defaults"];
    assert_eq!(s(&config["product"]), DEFAULT_PRODUCT.code());
    assert_eq!(u(&config["max_position_size"]), DEFAULT_MAX_LOTS_PER_ORDER);
    assert_eq!(
        u(&config["max_trades_per_symbol"]),
        DEFAULT_MAX_ORDERS_PER_SYMBOL
    );
    assert_eq!(config["symbols"].as_array().map(Vec::len), Some(0));
    assert!(defaults.instruments.is_empty());

    // Register `ai-intent-source`: the Python agent carries no intent
    // source; an AI order here carries its AI's.
    assert!(agent["intent_source"].is_null());
    // Register `live-limit-band`: the Python agent sends MARKET orders; on
    // Live the router refuses them.
    assert_eq!(s(&agent["order"]["pricetype"]), "MARKET");
}

#[test]
fn the_python_gives_a_model_no_order_tools() {
    // Register `ai-order-tools`: the Rust tools add place, modify, cancel
    // and the order book; the Python's only shared tool name is
    // get_positions.
    let file = vectors();
    let tools = &file["tools"];
    let read: Vec<&str> = tools["read"]
        .as_array()
        .expect("read tools")
        .iter()
        .map(s)
        .collect();
    assert!(read.contains(&"get_positions"));
    assert!(!read.contains(&"place_order"));
    assert_eq!(s(&tools["order_tool_asked"]["reason"]), "tool_unavailable");
    assert_eq!(tools["order_tool_asked"]["success"].as_bool(), Some(false));
    for name in ["place_order", "modify_order", "cancel_order", "get_orders"] {
        assert!(
            tools["registration_refused"][name].is_string(),
            "{name} registration"
        );
    }
}

#[test]
fn assess_risk_vectors() {
    let file = vectors();
    let cases = file["assess"].as_array().expect("assess");
    assert_eq!(cases.len(), 24);
    let request = RequestIdentity {
        jti: "jti".to_owned(),
        actor_type: ActorType::Agent,
        actor_id: AI_ACTOR_ID.to_owned(),
        mode: Mode::Live,
        intent_source: Some(AiSource::Studio.code().to_owned()),
        external_nonce_hash: None,
    };
    for case in cases {
        let stop_loss = money(&case["daily_stop_loss"]);
        let policy = AiOrderPolicy::new(AiSettings {
            enabled: true,
            max_lots_per_order: u(&case["max_position_size"]),
            max_orders_per_symbol: u(&case["max_trades_per_symbol"]),
            instruments: BTreeSet::from([Instrument {
                exchange: Exchange::Nse,
                symbol: "RELIANCE".to_owned(),
            }]),
            ..AiSettings::default()
        })
        .expect("settings");
        // The Python's absolute stop-loss is the AI's limit: an account cap
        // of twice it.
        let facts = AiFacts {
            lot_size: Some(1),
            account_qty_limit: 50_000,
            ai_day_pnl: Some(money(&case["daily_pnl"])),
            account_loss_cap: Some(-stop_loss * Decimal::TWO),
            orders_today_for_symbol: u(&case["trade_count"]),
        };
        let mut order = GateOrder::new("RELIANCE", "BUY");
        order.strategy = AI_STRATEGY_TAG.to_owned();
        order.quantity = u(&case["position_qty"]).to_string();
        let verdict = policy.check(AiAction::Place(&order), AiSource::Studio, &request, &facts);
        let reason = s(&case["reason"]);
        let expected = if case["allowed"].as_bool() == Some(true) {
            None
        } else if reason.starts_with("Daily P&L") {
            Some("ai_daily_loss_limit")
        } else if reason.starts_with("Max trades") {
            Some("ai_symbol_order_limit")
        } else {
            panic!("unexpected reason {reason}")
        };
        assert_eq!(
            verdict.err().map(|refusal| refusal.code()),
            expected,
            "{case}"
        );
    }
}
