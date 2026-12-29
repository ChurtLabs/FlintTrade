//! The policy's rules one at a time, and admission's binding to the AI.
//! The whole path to a broker is tested in `flinttrade-brokers`' `ai_tools`
//! tests; the Python agent's behaviour is replayed in
//! `tests/ai_orders_vectors.rs`.

use std::collections::BTreeSet;

use time::macros::{date, time};

use super::*;
use crate::ist::IstDateTime;
use crate::safety::gate::{GateSecret, Mode};
use crate::safety::{MarketContext, daily};
use crate::session::Calendar;

fn d(text: &str) -> Decimal {
    Decimal::from_str(text).unwrap()
}

fn request(source: Option<&str>) -> RequestIdentity {
    RequestIdentity {
        jti: "jti-ai".to_owned(),
        actor_type: ActorType::Agent,
        actor_id: AI_ACTOR_ID.to_owned(),
        mode: Mode::Live,
        intent_source: source.map(str::to_owned),
        external_nonce_hash: None,
    }
}

fn bound() -> RequestIdentity {
    request(Some("ai:codex"))
}

fn on() -> AiOrderPolicy {
    AiOrderPolicy::new(AiSettings {
        enabled: true,
        instruments: BTreeSet::from([
            Instrument {
                exchange: Exchange::Nse,
                symbol: "RELIANCE".to_owned(),
            },
            Instrument {
                exchange: Exchange::Nfo,
                symbol: "NIFTY28JAN2726000CE".to_owned(),
            },
        ]),
        ..AiSettings::default()
    })
    .unwrap()
}

fn order(quantity: &str) -> GateOrder {
    let mut order = GateOrder::new("RELIANCE", "BUY");
    order.pricetype = "LIMIT".into();
    order.price = "2500".into();
    order.quantity = quantity.into();
    order.strategy = AI_STRATEGY_TAG.into();
    order
}

fn option(quantity: &str) -> GateOrder {
    let mut order = order(quantity);
    order.symbol = "NIFTY28JAN2726000CE".into();
    order.exchange = "NFO".into();
    order.price = "120".into();
    order
}

fn facts() -> AiFacts {
    AiFacts {
        lot_size: Some(1),
        account_qty_limit: 50_000,
        ai_day_pnl: Some(Decimal::ZERO),
        account_loss_cap: Some(d("30000")),
        orders_today_for_symbol: 0,
    }
}

fn place(policy: &AiOrderPolicy, order: &GateOrder, facts: &AiFacts) -> Result<(), &'static str> {
    policy
        .check(AiAction::Place(order), AiSource::Codex, &bound(), facts)
        .map_err(|refusal| refusal.code())
}

#[test]
fn the_defaults_are_off_with_one_lot_and_mis() {
    let policy = AiOrderPolicy::default();
    let settings = policy.settings();
    assert!(!settings.enabled);
    assert_eq!(settings.max_lots_per_order, 1);
    assert_eq!(settings.max_orders_per_symbol, 5);
    assert_eq!(settings.products, BTreeSet::from([Product::Mis]));
    assert!(settings.instruments.is_empty());
    assert_eq!(settings.loss_limit, None);
}

#[test]
fn off_refuses_everything() {
    let policy = AiOrderPolicy::default();
    assert_eq!(place(&policy, &order("1"), &facts()), Err("ai_disabled"));
    let modify = policy.check(
        AiAction::Modify(&order("1")),
        AiSource::Codex,
        &bound(),
        &facts(),
    );
    assert_eq!(modify, Err(AiRefusal::Disabled));
    let cancel = policy.clear_cancel("1".into(), AiSource::Studio, &request(Some("ai:studio")));
    assert_eq!(cancel.map(|_| ()), Err(AiRefusal::Disabled));
    // Exits too: off is off.
    let mut exit = order("1");
    exit.exit_only = true;
    assert_eq!(place(&policy, &exit, &facts()), Err("ai_disabled"));
}

#[test]
fn the_request_must_be_this_ais() {
    let policy = on();
    let check = |request: &RequestIdentity, source| {
        policy
            .check(AiAction::Cancel, source, request, &facts())
            .map_err(|refusal| refusal.code())
    };
    assert_eq!(check(&bound(), AiSource::Codex), Ok(()));
    assert_eq!(check(&bound(), AiSource::Studio), Err("ai_not_bound"));
    assert_eq!(check(&request(None), AiSource::Codex), Err("ai_not_bound"));
    assert_eq!(
        check(&request(Some("webhook")), AiSource::Codex),
        Err("ai_not_bound")
    );
    let mut human = bound();
    human.actor_type = ActorType::Human;
    assert_eq!(check(&human, AiSource::Codex), Err("ai_not_bound"));
    assert_eq!(AiSource::from_code("ai:studio"), Some(AiSource::Studio));
    assert_eq!(
        AiSource::from_code(AiSource::Codex.code()),
        Some(AiSource::Codex)
    );
    assert_eq!(AiSource::from_code("ai:other"), None);
}

#[test]
fn tag_instrument_and_product() {
    let policy = on();
    let mut untagged = order("1");
    untagged.strategy = "Flint".into();
    assert_eq!(place(&policy, &untagged, &facts()), Err("ai_not_tagged"));
    let mut other = order("1");
    other.symbol = "TCS".into();
    assert_eq!(
        place(&policy, &other, &facts()),
        Err("ai_instrument_not_allowed")
    );
    let mut wrong_exchange = order("1");
    wrong_exchange.exchange = "BSE".into();
    assert_eq!(
        place(&policy, &wrong_exchange, &facts()),
        Err("ai_instrument_not_allowed")
    );
    let mut lower = order("1");
    lower.symbol = "reliance".into();
    assert_eq!(
        place(&policy, &lower, &facts()),
        Err("ai_instrument_not_allowed")
    );
    let mut cnc = order("1");
    cnc.product = "CNC".into();
    assert_eq!(
        place(&policy, &cnc, &facts()),
        Err("ai_product_not_allowed")
    );
    cnc.product = "mis".into();
    assert_eq!(
        place(&policy, &cnc, &facts()),
        Err("ai_product_not_allowed")
    );
    assert_eq!(place(&policy, &order("1"), &facts()), Ok(()));
}

#[test]
fn the_lot_limit_holds() {
    let policy = on();
    let nifty = AiFacts {
        lot_size: Some(65),
        account_qty_limit: 5_000,
        ..facts()
    };
    assert_eq!(place(&policy, &option("65"), &nifty), Ok(()));
    assert_eq!(
        policy.check(
            AiAction::Place(&option("130")),
            AiSource::Codex,
            &bound(),
            &nifty
        ),
        Err(AiRefusal::LotsAboveLimit { lots: 2, limit: 1 })
    );
    assert_eq!(
        place(&policy, &option("64"), &nifty),
        Err("ai_quantity_not_whole_lots")
    );
    assert_eq!(
        place(&policy, &option("66"), &nifty),
        Err("ai_quantity_not_whole_lots")
    );
    assert_eq!(
        place(&policy, &option("0"), &nifty),
        Err("ai_quantity_not_whole_lots")
    );
    assert_eq!(
        place(&policy, &option("65.5"), &nifty),
        Err("ai_quantity_not_whole_lots")
    );
    assert_eq!(
        place(&policy, &option("x"), &nifty),
        Err("ai_quantity_not_whole_lots")
    );
    let unknown = AiFacts {
        lot_size: None,
        ..nifty
    };
    assert_eq!(
        place(&policy, &option("65"), &unknown),
        Err("ai_lot_size_unknown")
    );
    let zero = AiFacts {
        lot_size: Some(0),
        ..nifty
    };
    assert_eq!(
        place(&policy, &option("65"), &zero),
        Err("ai_lot_size_unknown")
    );
    // A cash share: one lot is one unit, the Python agent's one unit.
    assert_eq!(place(&policy, &order("1"), &facts()), Ok(()));
    assert_eq!(
        place(&policy, &order("2"), &facts()),
        Err("ai_lots_above_limit")
    );
}

#[test]
fn the_account_limit_caps_the_lot_limit() {
    let policy = AiOrderPolicy::new(AiSettings {
        max_lots_per_order: 10,
        ..on().settings().clone()
    })
    .unwrap();
    assert_eq!(policy.lots_limit(65, 5_000), 10);
    // The account takes at most 200 units: 3 whole lots of 65.
    assert_eq!(policy.lots_limit(65, 200), 3);
    assert_eq!(policy.lots_limit(65, 64), 0);
    assert_eq!(policy.lots_limit(65, -1), 0);
    let tight = AiFacts {
        lot_size: Some(65),
        account_qty_limit: 64,
        ..facts()
    };
    assert_eq!(
        policy.check(
            AiAction::Place(&option("65")),
            AiSource::Codex,
            &bound(),
            &tight
        ),
        Err(AiRefusal::LotsAboveLimit { lots: 1, limit: 0 })
    );
}

#[test]
fn the_loss_limit_is_half_the_account_cap_and_at_it_refuses() {
    let policy = on();
    // The account's cap is 30,000, so the AI's limit is 15,000.
    assert_eq!(policy.loss_limit(d("30000")), Some(d("15000")));
    let at = |pnl: &str| AiFacts {
        ai_day_pnl: Some(d(pnl)),
        ..facts()
    };
    assert_eq!(place(&policy, &order("1"), &at("-14999.99")), Ok(()));
    assert_eq!(
        policy.check(
            AiAction::Place(&order("1")),
            AiSource::Codex,
            &bound(),
            &at("-15000")
        ),
        Err(AiRefusal::DailyLossLimit {
            pnl: d("-15000"),
            limit: d("15000"),
        })
    );
    assert_eq!(
        place(&policy, &order("1"), &at("-15000.01")),
        Err("ai_daily_loss_limit")
    );
    assert_eq!(
        place(&policy, &order("1"), &at("-90000")),
        Err("ai_daily_loss_limit")
    );
    assert_eq!(place(&policy, &order("1"), &at("5000")), Ok(()));
    // An odd paisa halves exactly.
    assert_eq!(policy.loss_limit(d("0.01")), Some(d("0.005")));
    // A modify that adds to an order is held to it too.
    let modify = policy.check(
        AiAction::Modify(&order("1")),
        AiSource::Codex,
        &bound(),
        &at("-15000"),
    );
    assert_eq!(
        modify.map_err(|refusal| refusal.code()),
        Err("ai_daily_loss_limit")
    );
}

#[test]
fn an_own_loss_limit_can_only_be_lower() {
    let mut settings = on().settings().clone();
    settings.loss_limit = Some(d("5000"));
    let lower = AiOrderPolicy::new(settings.clone()).unwrap();
    assert_eq!(lower.loss_limit(d("30000")), Some(d("5000")));
    settings.loss_limit = Some(d("25000"));
    let higher = AiOrderPolicy::new(settings.clone()).unwrap();
    assert_eq!(higher.loss_limit(d("30000")), Some(d("15000")));
    settings.loss_limit = Some(Decimal::ZERO);
    assert_eq!(
        AiOrderPolicy::new(settings).map_err(AiSettingsError::code),
        Err("ai_loss_limit_not_positive")
    );
}

#[test]
fn an_unreadable_loss_refuses_new_orders() {
    let policy = on();
    let no_pnl = AiFacts {
        ai_day_pnl: None,
        ..facts()
    };
    assert_eq!(
        place(&policy, &order("1"), &no_pnl),
        Err("ai_loss_cap_unavailable")
    );
    let no_cap = AiFacts {
        account_loss_cap: None,
        ..facts()
    };
    assert_eq!(
        place(&policy, &order("1"), &no_cap),
        Err("ai_loss_cap_unavailable")
    );
    let zero_cap = AiFacts {
        account_loss_cap: Some(Decimal::ZERO),
        ..facts()
    };
    assert_eq!(
        place(&policy, &order("1"), &zero_cap),
        Err("ai_loss_cap_unavailable")
    );
}

#[test]
fn exits_pass_the_loss_limit_and_the_count_but_not_the_rest() {
    let policy = on();
    let mut exit = order("1");
    exit.action = "SELL".into();
    exit.exit_only = true;
    let lost = AiFacts {
        ai_day_pnl: Some(d("-90000")),
        orders_today_for_symbol: 99,
        ..facts()
    };
    assert_eq!(place(&policy, &exit, &lost), Ok(()));
    let unread = AiFacts {
        ai_day_pnl: None,
        ..lost
    };
    assert_eq!(place(&policy, &exit, &unread), Ok(()));
    exit.quantity = "2".into();
    assert_eq!(place(&policy, &exit, &lost), Err("ai_lots_above_limit"));
    exit.quantity = "1".into();
    exit.symbol = "TCS".into();
    assert_eq!(
        place(&policy, &exit, &lost),
        Err("ai_instrument_not_allowed")
    );
}

#[test]
fn five_new_orders_per_symbol() {
    let policy = on();
    let after = |placed| AiFacts {
        orders_today_for_symbol: placed,
        ..facts()
    };
    assert_eq!(place(&policy, &order("1"), &after(4)), Ok(()));
    assert_eq!(
        policy.check(
            AiAction::Place(&order("1")),
            AiSource::Codex,
            &bound(),
            &after(5)
        ),
        Err(AiRefusal::SymbolOrderLimit {
            placed: 5,
            limit: 5,
        })
    );
    // A modify places no new order.
    let modify = policy.check(
        AiAction::Modify(&order("1")),
        AiSource::Codex,
        &bound(),
        &after(5),
    );
    assert_eq!(modify, Ok(()));
}

#[test]
fn the_account_cap_is_the_tighter_of_mtm_and_the_pause() {
    // 3 % of 10 lakh is 30,000, under the MTM breaker's 50,000.
    assert_eq!(
        account_daily_loss_cap(d("-50000"), 3.0, Some(d("1000000"))),
        Some(d("30000"))
    );
    // 3 % of 50 lakh is 1.5 lakh: the MTM breaker's 50,000 is tighter.
    assert_eq!(
        account_daily_loss_cap(d("-50000"), 3.0, Some(d("5000000"))),
        Some(d("50000"))
    );
    assert_eq!(
        account_daily_loss_cap(d("-50000"), 2.5, Some(d("100001"))),
        Some(d("2500.025"))
    );
    assert_eq!(
        account_daily_loss_cap(d("0"), 3.0, Some(d("1000000"))),
        None
    );
    assert_eq!(
        account_daily_loss_cap(d("-50000"), 0.0, Some(d("1000000"))),
        None
    );
    assert_eq!(
        account_daily_loss_cap(d("-50000"), f64::NAN, Some(d("1000000"))),
        None
    );
    assert_eq!(account_daily_loss_cap(d("-50000"), 3.0, Some(d("0"))), None);
    assert_eq!(account_daily_loss_cap(d("-50000"), 3.0, None), None);
}

#[test]
fn settings_are_checked() {
    let base = on().settings().clone();
    let refused = |settings: AiSettings| {
        AiOrderPolicy::new(settings)
            .map(|_| ())
            .map_err(AiSettingsError::code)
    };
    assert_eq!(
        refused(AiSettings {
            max_lots_per_order: 0,
            ..base.clone()
        }),
        Err("ai_max_lots_zero")
    );
    assert_eq!(
        refused(AiSettings {
            max_orders_per_symbol: 0,
            ..base.clone()
        }),
        Err("ai_max_orders_zero")
    );
    assert_eq!(
        refused(AiSettings {
            products: BTreeSet::new(),
            ..base.clone()
        }),
        Err("ai_no_products")
    );
    let with = |exchange, symbol: &str| AiSettings {
        instruments: BTreeSet::from([Instrument {
            exchange,
            symbol: symbol.to_owned(),
        }]),
        ..base.clone()
    };
    assert_eq!(refused(with(Exchange::Nse, " TCS")), Err("ai_blank_symbol"));
    assert_eq!(refused(with(Exchange::Nse, "")), Err("ai_blank_symbol"));
    assert_eq!(
        refused(with(Exchange::NseIndex, "NIFTY")),
        Err("ai_quote_only_exchange")
    );
    assert_eq!(refused(base), Ok(()));
}

// ---------------------------------------------------------------------------
// Admission
// ---------------------------------------------------------------------------

fn secret() -> GateSecret {
    GateSecret::new(&[9; 32]).unwrap()
}

fn now() -> IstDateTime {
    IstDateTime::new(date!(2026 - 12 - 21), time!(10:30))
}

fn inputs(calendar: &Calendar) -> OrderCheckInputs<'_> {
    OrderCheckInputs {
        price_guard: crate::safety::order::PriceGuard::BadSide,
        selector: "upstox:A1",
        ltp: Some(d("2500")),
        positions: &[],
        waiting: 0,
        used_margin: Decimal::ZERO,
        total_balance: d("1000000"),
        net_delta: 0.0,
        net_vega: 0.0,
        daily_pnl: Some(Decimal::ZERO),
        starting_capital: Some(d("1000000")),
        daily_state: daily::StoredState::Missing,
        daily_latch_faulted: false,
        market: MarketContext {
            calendar,
            at: now(),
            expiry_calendar: None,
            risk_increasing: true,
        },
    }
}

fn gate<'a>(request: &'a RequestIdentity, secret: &'a GateSecret) -> AiGate<'a> {
    AiGate {
        request,
        adapter_id: "upstox",
        account_id: "A1",
        minting: Minting {
            secret,
            backend_incarnation: Some("backend-1"),
            gate_bytes: [3; 18],
            now: now(),
        },
    }
}

#[test]
fn a_cleared_order_is_admitted_and_its_context_binds_the_ai() {
    let calendar = Calendar::default();
    let secret = secret();
    let request = bound();
    let cleared = on()
        .clear_place(order("1"), AiSource::Codex, &request, &facts())
        .unwrap();
    let admission = cleared.admit(
        &SafetyConfig::default(),
        &kill::KillSwitch::new(),
        &inputs(&calendar),
        &gate(&request, &secret),
    );
    assert_eq!(admission.daily_effect.freeze, Some(d("1000000")));
    let (context, payload) = admission.outcome.unwrap().into_parts();
    assert_eq!(payload, order("1").payload());
    assert!(context.verify(&payload, &request, "upstox", "A1", &secret, now()));
    // Another intent source does not verify: the context is the AI's.
    let studio = self::request(Some("ai:studio"));
    assert!(!context.verify(&payload, &studio, "upstox", "A1", &secret, now()));
    assert!(context.signed_text().contains("\"ai:codex\""));
}

#[test]
fn the_kill_switch_refuses_after_the_policy() {
    let calendar = Calendar::default();
    let secret = secret();
    let request = bound();
    let mut switch = kill::KillSwitch::new();
    switch.activate("owner");
    let place = on()
        .clear_place(order("1"), AiSource::Codex, &request, &facts())
        .unwrap()
        .admit(
            &SafetyConfig::default(),
            &switch,
            &inputs(&calendar),
            &gate(&request, &secret),
        );
    assert_eq!(
        place.outcome.map(|_| ()).map_err(|refusal| refusal.code()),
        Err("kill_switch_active")
    );
    let modify = on()
        .clear_modify("7".into(), order("1"), AiSource::Codex, &request, &facts())
        .unwrap()
        .admit(
            &SafetyConfig::default(),
            &switch,
            &inputs(&calendar),
            &gate(&request, &secret),
        );
    assert_eq!(
        modify.outcome.map(|_| ()).map_err(|refusal| refusal.code()),
        Err("kill_switch_active")
    );
    let cancel = on()
        .clear_cancel("7".into(), AiSource::Codex, &request)
        .unwrap()
        .admit(&switch, &gate(&request, &secret));
    let refusal = cancel.outcome.map(|_| ()).unwrap_err();
    assert_eq!(refusal.code(), "kill_switch_active");
    assert!(matches!(
        layer_refusal(&refusal),
        Some(Refusal::KillSwitchActive { .. })
    ));
}

#[test]
fn the_request_at_the_gate_must_be_the_cleared_one() {
    let calendar = Calendar::default();
    let secret = secret();
    let request = bound();
    let mut other = bound();
    other.jti = "jti-other".into();
    let admission = on()
        .clear_place(order("1"), AiSource::Codex, &request, &facts())
        .unwrap()
        .admit(
            &SafetyConfig::default(),
            &kill::KillSwitch::new(),
            &inputs(&calendar),
            &gate(&other, &secret),
        );
    assert_eq!(
        admission
            .outcome
            .map(|_| ())
            .map_err(|refusal| refusal.code()),
        Err("ai_request_changed")
    );
}

#[test]
fn modify_and_cancel_payloads() {
    let request = bound();
    let modify = on()
        .clear_modify(
            "250101000000001".into(),
            order("1"),
            AiSource::Codex,
            &request,
            &facts(),
        )
        .unwrap();
    let fields = modify.payload();
    let fields = fields.fields();
    assert_eq!(fields.get("_op"), Some(&Value::Text("modify".into())));
    assert_eq!(
        fields.get("order_id"),
        Some(&Value::Text("250101000000001".into()))
    );
    assert_eq!(fields.get("pricetype"), Some(&Value::Text("LIMIT".into())));
    assert_eq!(fields.get("quantity"), Some(&Value::Text("1".into())));
    let cancel = on()
        .clear_cancel("9".into(), AiSource::Codex, &request)
        .unwrap();
    assert_eq!(cancel.payload().fields().len(), 2);
}
