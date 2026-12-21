//! Replays the golden vectors recorded from the engine's Python safety
//! layers (`scripts/record_core_vectors/safety.py`) against
//! `flinttrade_core::safety`.
//!
//! The core answers in codes and numbers; the engine answered in sentences.
//! Each refusal is worded here the way the Python worded it, from the
//! refusal's own values, and compared with the recorded sentence, so every
//! number the Python printed is checked. Money is read through the money
//! wire, exactly. A vector carrying the register entry `safety-exact-ratio`
//! is one where the Python's float division landed on the other side of a
//! limit (or rounded its one decimal the other way) from the exact ratio;
//! there the Rust must give the recorded `rust` answer instead.

use std::collections::{BTreeMap, HashMap, HashSet};

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::safety::kill::{
    Authorisation, JournalAnswer, KillSwitch, ResetInputs, ResetJournal, ResetRefusal,
    WriteRefusal, activation_failure,
};
use flinttrade_core::safety::{
    self, InputError, KillReason, LayerResult, MarketContext, MarketHours, OrderFields,
    PositionFields, Refusal, SafetyConfig, daily, greeks, order, position,
};
use flinttrade_core::session::Calendar;
use serde::Deserialize;
use serde_json::{Value, json};
use time::format_description::well_known::Rfc3339;
use time::{Date, OffsetDateTime, Time};

const REGISTER: &str = "safety-exact-ratio";

fn load(text: &str) -> Value {
    serde_json::from_str(text).expect("vector file")
}

fn s(value: &Value) -> &str {
    value.as_str().unwrap_or_else(|| panic!("string: {value}"))
}

fn list<'a>(value: &'a Value, key: &str) -> &'a Vec<Value> {
    value[key]
        .as_array()
        .unwrap_or_else(|| panic!("list {key}"))
}

#[derive(Deserialize)]
struct Money(
    #[serde(default, with = "flinttrade_core::journal::money::wire::option")] Option<Decimal>,
);

/// A recorded float or `null`, read exactly as the money wire reads it.
fn money(value: &Value) -> Option<Decimal> {
    serde_json::from_value::<Money>(value.clone())
        .expect("amount")
        .0
}

fn instant(value: &Value) -> OffsetDateTime {
    OffsetDateTime::parse(s(value), &Rfc3339).expect("instant")
}

fn date(value: &Value) -> Date {
    let format = time::macros::format_description!("[year]-[month]-[day]");
    Date::parse(s(value), &format).expect("date")
}

// ---------------------------------------------------------------------------
// The Python's sentences
// ---------------------------------------------------------------------------

/// Python's `repr(float)` for the values the vectors hold.
fn py_float(value: f64) -> String {
    if value.is_nan() {
        return "nan".into();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf" } else { "-inf" }.into();
    }
    let text = format!("{value}");
    if text.contains('.') {
        text
    } else {
        format!("{text}.0")
    }
}

fn decimal_float(value: Decimal) -> String {
    py_float(value.to_string().parse::<f64>().expect("float"))
}

/// Python's `f"{x:.1f}"` of the exact value.
fn one_place(value: Decimal) -> String {
    let mut rounded =
        value.round_dp_with_strategy(1, rust_decimal::RoundingStrategy::MidpointNearestEven);
    rounded.rescale(1);
    rounded.to_string()
}

fn py_str_repr(text: &str) -> String {
    if text.contains('\'') && !text.contains('"') {
        format!("\"{text}\"")
    } else {
        format!("'{}'", text.replace('\'', "\\'"))
    }
}

fn hhmm(t: Time) -> String {
    format!("{:02}:{:02}", t.hour(), t.minute())
}

fn hours_text(hours: MarketHours) -> String {
    match hours {
        MarketHours::UnknownExpiry => "closed until the expiry is confirmed".into(),
        MarketHours::ClosedToday(reason) => format!("closed today ({})", reason.code()),
        MarketHours::Unknown => "unknown".into(),
        MarketHours::Window {
            open,
            close,
            cash_auctions,
        } => {
            let window = format!("{}–{} IST", hhmm(open), hhmm(close));
            if cash_auctions {
                format!("{window}, with the pre-open from 09:00 and the closing auction after")
            } else {
                window
            }
        }
    }
}

fn reason_text(refusal: &Refusal) -> String {
    match refusal {
        Refusal::KillSwitchActive { reason } => format!(
            "Kill switch active: {}",
            match reason {
                KillReason::Given(text) => text.as_str(),
                KillReason::RestoredEpisode => "restored durable emergency episode",
            }
        ),
        Refusal::DailyPnlUnavailable => "Current daily P&L is unavailable".into(),
        Refusal::DailyLossLatchUnavailable => {
            "Durable daily-loss latch is unavailable — manual reset required".into()
        }
        Refusal::DailyLossStateUnavailable => {
            "Opening risk capital or durable daily-loss state is unavailable".into()
        }
        Refusal::DailyLossHardStopActive => {
            "Daily-loss hard stop active — manual reset required".into()
        }
        Refusal::DailyLossPauseActive => {
            "Trading paused due to daily P&L limit — manual reset required".into()
        }
        Refusal::DailyLossHardStop {
            loss_pct,
            limit_pct,
        } => format!(
            "Hard stop triggered: daily loss {}% exceeds {}%",
            one_place(*loss_pct),
            py_float(*limit_pct)
        ),
        Refusal::DailyLossPause {
            loss_pct,
            limit_pct,
        } => format!(
            "Pause triggered: daily loss {}% exceeds {}%",
            one_place(*loss_pct),
            py_float(*limit_pct)
        ),
        Refusal::ExchangeNotTradeable { exchange } => {
            format!("Exchange {exchange} is not tradeable")
        }
        Refusal::MarketClosed {
            exchange,
            at,
            hours,
        } => format!(
            "{exchange} is open {}. Current time: {}. Market closed.",
            hours_text(*hours),
            hhmm(*at)
        ),
        Refusal::LimitOrdersOnly { exchange } => format!(
            "{exchange} takes only limit orders now. Market orders are not taken in the last \
             minutes of the pre-open or the closing auction."
        ),
        Refusal::SymbolEmpty => "Symbol is empty".into(),
        Refusal::QuantityNotPositive { quantity } => {
            format!("Quantity must be positive, got {quantity}")
        }
        Refusal::QuantityAboveLimit {
            quantity,
            exchange,
            limit,
        } => format!("Quantity {quantity} exceeds {exchange} limit of {limit}"),
        Refusal::SecondLegNotInteger => "Second-leg quantity must be an integer".into(),
        Refusal::SecondLegNotPositive { quantity } => {
            format!("Second-leg quantity must be positive, got {quantity}")
        }
        Refusal::SecondLegAboveLimit {
            quantity,
            exchange,
            limit,
        } => format!("Second-leg quantity {quantity} exceeds {exchange} limit of {limit}"),
        Refusal::ValidityUnknown { validity } => format!(
            "Validity {} is not one of ['DAY', 'EOS', 'GTC', 'GTD', 'IOC']",
            py_str_repr(validity)
        ),
        Refusal::PriceOutsideBand {
            price,
            ltp,
            deviation_pct,
            limit_pct,
        } => format!(
            "Price {} deviates {}% from LTP {} (max {}%)",
            decimal_float(*price),
            one_place(*deviation_pct),
            decimal_float(*ltp),
            py_float(*limit_pct)
        ),
        Refusal::PriceUnbounded { ltp, limit_pct } => format!(
            "Price inf deviates inf% from LTP {} (max {}%)",
            decimal_float(*ltp),
            py_float(*limit_pct)
        ),
        Refusal::PositionsAtLimit { open, limit } => {
            format!("Already at max positions ({open}/{limit})")
        }
        Refusal::MarginAtLimit {
            margin_pct,
            limit_pct,
        } => format!(
            "Margin usage {}% exceeds limit of {}%",
            one_place(*margin_pct),
            py_float(*limit_pct)
        ),
        Refusal::NetDeltaAboveLimit { delta, limit } => format!(
            "Net delta {delta:.1} exceeds limit of ±{}",
            py_float(*limit)
        ),
        Refusal::NetVegaAboveLimit { vega, limit } => {
            format!("Net vega {vega:.1} exceeds limit of ±{}", py_float(*limit))
        }
    }
}

/// A layer result as the Python recorded one.
fn as_recorded(result: &LayerResult) -> Value {
    json!({
        "passed": result.passed(),
        "layer": result.layer.code(),
        "reason": result.refusal.as_ref().map(reason_text).unwrap_or_default(),
    })
}

/// The recorded answer the Rust must give: the Python's, or the exact one
/// under the register entry.
fn expected<'a>(entry: &'a Value, key: &str) -> &'a Value {
    if entry.get("register").is_some() {
        assert_eq!(s(&entry["register"]), REGISTER, "register entry");
        &entry["rust"]
    } else {
        &entry[key]
    }
}

fn input_error_matches(error: InputError, recorded: &Value) {
    assert_eq!(s(&recorded["raises"]), "ValueError");
    let message = s(&recorded["message"]);
    match error {
        InputError::QuantityNotInteger => {
            assert!(
                message.starts_with("invalid literal for int()"),
                "{message}"
            );
        }
        InputError::PriceNotNumber => {
            assert!(
                message.starts_with("could not convert string to float"),
                "{message}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// L5: the kill switch
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Journal {
    blocking_l5: bool,
    episode: bool,
    unavailable: bool,
    activate_fails: bool,
    deactivate_fails: bool,
}

fn raised(kind: &str, message: &str) -> Value {
    json!({"raises": kind, "message": message})
}

fn write_refusal(refusal: WriteRefusal) -> Value {
    match refusal {
        WriteRefusal::KillSwitchActive => raised(
            "KillSwitchActiveError",
            "kill switch is active; broker write refused",
        ),
        WriteRefusal::JournalUnavailable => raised(
            "SafetyBypassError",
            "emergency journal unavailable; broker write refused",
        ),
    }
}

fn reset_refusal(refusal: ResetRefusal) -> Value {
    let bypass = |message: &str| raised("SafetyBypassError", message);
    let auth = |message: &str| raised("KillSwitchResetAuthorisationError", message);
    match refusal {
        ResetRefusal::WorkInProgress => {
            bypass("emergency broker work is still in progress; kill switch remains active")
        }
        ResetRefusal::EmergencyIncomplete => {
            bypass("emergency broker actions are incomplete; kill switch remains active")
        }
        ResetRefusal::JournalUnavailable => {
            bypass("emergency journal unavailable; kill switch remains active")
        }
        ResetRefusal::EpisodeMissing => {
            bypass("durable kill-switch episode is missing; kill switch remains active")
        }
        ResetRefusal::AuthorisationUnverifiable => {
            auth("kill-switch reset authorisation could not be verified")
        }
        ResetRefusal::NotAuthorised => {
            auth("kill-switch reset is not authorised for every affected account")
        }
    }
}

fn reason_of(switch: &KillSwitch) -> String {
    match switch.reason() {
        KillReason::Given(text) => text.clone(),
        KillReason::RestoredEpisode => "restored durable emergency episode".into(),
    }
}

fn without_selectors(outcome: &Value) -> Value {
    let mut outcome = outcome.clone();
    if let Some(map) = outcome.as_object_mut() {
        map.remove("selectors");
    }
    outcome
}

fn blocks_l5(step: &Value) -> bool {
    step.get("blocking")
        .and_then(Value::as_array)
        .is_some_and(|sources| sources.iter().any(|source| source == "l5"))
}

#[test]
fn kill_switch_vectors() {
    let file = load(include_str!("vectors/safety/kill_switch.json"));
    let mut steps_run = 0;
    for sequence in list(&file, "sequences") {
        let name = s(&sequence["name"]);
        let drain_timeout = sequence["drain_timeout"].as_f64().expect("timeout");
        let mut switch = KillSwitch::new();
        let mut journal: Option<Journal> = None;
        let mut held = 0_usize;
        let mut last_complete: Option<bool> = None;
        for step in list(sequence, "steps") {
            let op = s(&step["op"]);
            let flag = |key: &str| step[key].as_bool().unwrap_or(false);
            let outcome = match op {
                "bind_journal" => {
                    let blocking = blocks_l5(step);
                    let bound = Journal {
                        blocking_l5: blocking,
                        episode: flag("episode"),
                        ..Journal::default()
                    };
                    if bound.episode && bound.blocking_l5 {
                        switch.restore_episode();
                    }
                    journal = Some(bound);
                    json!({})
                }
                "journal" => {
                    let bound = journal.as_mut().expect("journal bound");
                    for (key, field) in [
                        ("unavailable", &mut bound.unavailable),
                        ("activate_fails", &mut bound.activate_fails),
                        ("deactivate_fails", &mut bound.deactivate_fails),
                        ("episode", &mut bound.episode),
                    ] {
                        if let Some(value) = step.get(key).and_then(Value::as_bool) {
                            *field = value;
                        }
                    }
                    if step.get("blocking").is_some() {
                        bound.blocking_l5 = blocks_l5(step);
                    }
                    json!({})
                }
                "activate" => {
                    switch.activate(s(&step["reason"]));
                    let stand_in = step.get("degraded_ready").and_then(Value::as_bool);
                    let journal_ready = match journal.as_mut() {
                        None => true,
                        Some(bound) if bound.activate_fails => stand_in == Some(true),
                        Some(bound) => {
                            bound.episode = true;
                            bound.blocking_l5 = true;
                            true
                        }
                    };
                    let drained = held == 0 || drain_timeout > 0.0;
                    let dispatcher =
                        stand_in.is_some() || flag("dispatcher_bound_without_degraded");
                    // A bound stand-in dispatcher cannot dispatch, so a
                    // dispatch that goes ahead fails as the Python's did.
                    let code = activation_failure(journal_ready, drained, dispatcher)
                        .map_or("dispatch_failed", |failure| failure.code());
                    last_complete = Some(false);
                    json!({"complete": false, "failure_codes": [code]})
                }
                "admit" => {
                    let answer = match &journal {
                        None => JournalAnswer::NotBound,
                        Some(bound) if bound.unavailable => JournalAnswer::Unavailable,
                        Some(bound) => JournalAnswer::Blocking {
                            l5: bound.blocking_l5,
                        },
                    };
                    match switch.admit_write(flag("emergency_reduction"), answer) {
                        Ok(()) => {
                            if flag("hold") {
                                held += 1;
                            }
                            json!({"admitted": true})
                        }
                        Err(refusal) => write_refusal(refusal),
                    }
                }
                "release" => {
                    held -= 1;
                    json!({})
                }
                "complete_last" => {
                    last_complete = Some(true);
                    json!({})
                }
                "reset" => {
                    let authorisation = step.get("authorised").map(|answer| match answer {
                        Value::Bool(true) => Authorisation::Granted,
                        Value::Bool(false) => Authorisation::Denied,
                        _ => Authorisation::Unverifiable,
                    });
                    let inputs = ResetInputs {
                        work_in_progress: held > 0,
                        require_complete: flag("require_complete"),
                        last_result_complete: last_complete,
                        journal: match &journal {
                            None => ResetJournal::NotBound,
                            Some(bound) if bound.unavailable => ResetJournal::Unavailable,
                            Some(bound) => ResetJournal::Episode {
                                active: bound.episode,
                            },
                        },
                        authorisation,
                    };
                    match switch.check_reset(&inputs) {
                        Err(refusal) => reset_refusal(refusal),
                        Ok(plan) => {
                            let bound = journal.as_mut();
                            match bound {
                                Some(bound)
                                    if plan.deactivate_episode && bound.deactivate_fails =>
                                {
                                    reset_refusal(ResetRefusal::JournalUnavailable)
                                }
                                bound => {
                                    if let Some(bound) = bound.filter(|_| plan.deactivate_episode) {
                                        bound.episode = false;
                                        bound.blocking_l5 = false;
                                    }
                                    switch.clear();
                                    json!({"reset": true})
                                }
                            }
                        }
                    }
                }
                other => panic!("{name}: unknown op {other}"),
            };
            assert_eq!(
                outcome,
                without_selectors(&step["outcome"]),
                "{name}: {op} {step}"
            );
            let state = &step["state"];
            assert_eq!(switch.is_active(), state["active"], "{name}: {op} active");
            assert_eq!(
                reason_of(&switch),
                s(&state["reason"]),
                "{name}: {op} reason"
            );
            assert_eq!(
                switch.activation_sequence(),
                state["sequence"].as_u64().expect("sequence"),
                "{name}: {op} sequence"
            );
            assert_eq!(
                as_recorded(&switch.validate()),
                state["validate"],
                "{name}: {op} validate"
            );
            assert_eq!(
                last_complete.map_or(Value::Null, Value::Bool),
                step["last_complete"],
                "{name}: {op} last result"
            );
            steps_run += 1;
        }
    }
    assert!(steps_run >= 50, "only {steps_run} kill-switch steps");
}

// ---------------------------------------------------------------------------
// L4: the daily P&L limit
// ---------------------------------------------------------------------------

fn state_error(error: daily::StateError, selector: &str) -> Value {
    let store = |message: &str| raised("DailyPnLStateError", message);
    match error {
        daily::StateError::InvalidSelector => raised(
            "ValueError",
            &format!(
                "invalid selector {}: must be 'adapter_id:account_id'",
                py_str_repr(selector.trim())
            ),
        ),
        daily::StateError::CapitalUnreadable => store("opening risk capital is invalid"),
        daily::StateError::CapitalNotPositive => store("positive opening risk capital is required"),
        daily::StateError::CapitalAlreadyFrozen => {
            store("opening risk capital is already frozen for this session")
        }
        daily::StateError::NotFrozen => {
            store("opening risk capital has not been frozen for this session")
        }
    }
}

#[test]
fn daily_pnl_vectors() {
    let file = load(include_str!("vectors/safety/daily_pnl.json"));
    let mut steps_run = 0;
    for sequence in list(&file, "sequences") {
        let name = s(&sequence["name"]);
        let limits = daily::Limits {
            pause_pct: sequence["pause_pct"].as_f64().expect("pause"),
            kill_pct: sequence["kill_pct"].as_f64().expect("kill"),
        };
        let mut store: HashMap<(String, Date), daily::State> = HashMap::new();
        let mut faults: HashSet<(String, Date)> = HashSet::new();
        let (mut fail_resolve, mut fail_latch) = (false, false);
        for step in list(sequence, "steps") {
            let op = s(&step["op"]);
            let day = daily::session_date(instant(&step["at"]));
            let selector = step.get("selector").and_then(Value::as_str).unwrap_or("");
            let key = daily::store_selector(selector).map(|canonical| (canonical.to_owned(), day));
            match op {
                "store" => {
                    fail_resolve = step["fail_resolve"].as_bool().expect("flag");
                    fail_latch = step["fail_latch"].as_bool().expect("flag");
                }
                "validate" => {
                    let stored = if fail_resolve {
                        daily::StoredState::Unavailable
                    } else {
                        key.as_ref()
                            .and_then(|key| store.get(key))
                            .cloned()
                            .map_or(daily::StoredState::Missing, daily::StoredState::Present)
                    };
                    let check = daily::check(
                        &limits,
                        &daily::Inputs {
                            daily_pnl: money(&step["daily_pnl"]),
                            observed_opening_capital: money(&step["starting_capital"]),
                            selector,
                            stored,
                            latch_faulted: faults.contains(&(selector.to_owned(), day)),
                        },
                    );
                    assert_eq!(
                        as_recorded(&check.result),
                        *expected(step, "result"),
                        "{name}: {step}"
                    );
                    if let Some(capital) = check.effect.freeze {
                        store.insert(key.clone().expect("valid"), daily::State::frozen(capital));
                    }
                    if let Some(latch) = check.effect.latch {
                        if fail_latch {
                            faults.insert((selector.to_owned(), day));
                        } else {
                            let entry = store.get_mut(key.as_ref().expect("valid")).expect("state");
                            *entry = daily::latched(entry, latch);
                        }
                    }
                }
                "reset" => {
                    let stored = key.as_ref().and_then(|key| store.get(key));
                    let outcome = match daily::reset(selector, stored) {
                        Ok(state) => {
                            store.insert(key.clone().expect("valid"), state);
                            faults.remove(&(selector.to_owned(), day));
                            json!({"reset": true})
                        }
                        Err(error) => state_error(error, selector),
                    };
                    assert_eq!(outcome, step["outcome"], "{name}: {step}");
                }
                "configure" => {
                    let stored = key.as_ref().and_then(|key| store.get(key));
                    let outcome = match daily::configure(selector, stored, money(&step["capital"]))
                    {
                        Ok(state) => {
                            store.insert(key.clone().expect("valid"), state);
                            json!({"configured": true})
                        }
                        Err(error) => state_error(error, selector),
                    };
                    assert_eq!(outcome, *expected(step, "outcome"), "{name}: {step}");
                }
                other => panic!("{name}: unknown op {other}"),
            }
            if step.get("register").is_none() {
                let state = key.as_ref().and_then(|key| store.get(key)).map(|state| {
                    json!({
                        "capital": state.opening_risk_capital,
                        "paused": state.paused,
                        "killed": state.killed,
                    })
                });
                match (&state, &step["state"]) {
                    (None, Value::Null) => {}
                    (Some(state), recorded) => {
                        assert_eq!(
                            money(&recorded["capital"]),
                            Some(
                                state["capital"]
                                    .as_str()
                                    .expect("capital")
                                    .parse()
                                    .expect("decimal")
                            ),
                            "{name}: {op} capital"
                        );
                        assert_eq!(state["paused"], recorded["paused"], "{name}: {op} paused");
                        assert_eq!(state["killed"], recorded["killed"], "{name}: {op} killed");
                    }
                    (None, recorded) => panic!("{name}: {op} has no state, Python had {recorded}"),
                }
                assert_eq!(
                    faults.contains(&(selector.to_owned(), day)),
                    step["faulted"].as_bool().expect("faulted"),
                    "{name}: {op} fault"
                );
            }
            steps_run += 1;
        }
    }
    assert!(steps_run >= 70, "only {steps_run} daily P&L steps");

    for entry in list(&file, "session_keys") {
        assert_eq!(
            daily::session_date(instant(&entry["at"])),
            date(&entry["session"]),
            "{entry}"
        );
    }
}

// ---------------------------------------------------------------------------
// L1: the order's fields
// ---------------------------------------------------------------------------

fn order_fields<'a>(fields: &'a Value) -> OrderFields<'a> {
    OrderFields {
        exchange: s(&fields["exchange"]),
        symbol: s(&fields["symbol"]),
        action: fields
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("BUY"),
        product: fields
            .get("product")
            .and_then(Value::as_str)
            .unwrap_or("MIS"),
        price_type: s(&fields["pricetype"]),
        quantity: s(&fields["quantity"]),
        price: s(&fields["price"]),
        quantity1: fields["quantity1"].as_str(),
        validity: fields["validity"].as_str(),
    }
}

fn calendar(holidays: &Value) -> Calendar {
    let mut calendar = Calendar::default();
    for day in holidays.as_array().into_iter().flatten() {
        calendar.add_holiday(date(day));
    }
    calendar
}

fn expiries(value: &Value) -> Option<Vec<Date>> {
    value.as_array().map(|days| days.iter().map(date).collect())
}

fn qty_limits(value: &Value) -> BTreeMap<String, i64> {
    value
        .as_object()
        .expect("limits")
        .iter()
        .map(|(exchange, limit)| (exchange.clone(), limit.as_i64().expect("limit")))
        .collect()
}

fn record(result: Result<LayerResult, InputError>, recorded: &Value, name: &str) {
    match result {
        Ok(result) => assert_eq!(as_recorded(&result), *recorded, "{name}"),
        Err(error) => input_error_matches(error, recorded),
    }
}

#[test]
fn order_vectors() {
    let file = load(include_str!("vectors/safety/order.json"));
    let cases = list(&file, "cases");
    assert!(cases.len() >= 100, "only {} order cases", cases.len());
    for case in cases {
        let name = s(&case["name"]);
        let limits = order::Limits {
            price_deviation_pct: case["limits"]["price_deviation_pct"].as_f64().expect("pct"),
            qty_limits: qty_limits(&case["limits"]["qty_limits"]),
            check_market_hours: case["limits"]["check_market_hours"]
                .as_bool()
                .expect("flag"),
        };
        let calendar = calendar(&case["holidays"]);
        let expiry = expiries(&case["expiry_calendar"]);
        let market = MarketContext {
            calendar: &calendar,
            at: IstDateTime::from_offset(instant(&case["at"])),
            expiry_calendar: expiry.as_deref(),
            risk_increasing: case["risk_increasing"].as_bool().expect("flag"),
        };
        let result = order::check(
            &limits,
            &order_fields(&case["order"]),
            money(&case["ltp"]),
            &market,
        );
        record(result, expected(case, "result"), name);
    }
}

#[test]
fn defaults_match_the_engine() {
    let config = SafetyConfig::default();
    assert_eq!(config.order_limits(), order::Limits::default());
    assert_eq!(config.daily_limits(), daily::Limits::default());
    assert_eq!(config.position_limits(), position::Limits::default());
    assert_eq!(config.greeks_limits(), greeks::Limits::default());
    assert_eq!(safety::default_qty_limits().len(), 9);
}

// ---------------------------------------------------------------------------
// L2: position limits
// ---------------------------------------------------------------------------

fn positions(value: &Value) -> Vec<PositionFields<'_>> {
    value
        .as_array()
        .expect("positions")
        .iter()
        .map(|p| PositionFields {
            symbol: s(&p["symbol"]),
            exchange: s(&p["exchange"]),
            product: s(&p["product"]),
            quantity: s(&p["quantity"]),
        })
        .collect()
}

fn amount(value: &Value) -> Decimal {
    money(value).expect("amount")
}

#[test]
fn position_vectors() {
    let file = load(include_str!("vectors/safety/positions.json"));
    let cases = list(&file, "cases");
    assert!(cases.len() >= 30, "only {} position cases", cases.len());
    for case in cases {
        let name = s(&case["name"]);
        let limits = position::Limits {
            max_positions: case["limits"]["max_positions"].as_i64().expect("max"),
            max_margin_pct: case["limits"]["max_margin_pct"].as_f64().expect("pct"),
        };
        let open = positions(&case["positions"]);
        let order = (!case["order"].is_null()).then(|| order_fields(&case["order"]));
        assert_eq!(
            position::is_strict_reduction(order.as_ref(), &open),
            case["strict_reduction"].as_bool().expect("flag"),
            "{name}: strict reduction"
        );
        let result = position::check(
            &limits,
            &open,
            amount(&case["used_margin"]),
            amount(&case["total_balance"]),
            order.as_ref(),
        );
        assert_eq!(as_recorded(&result), *expected(case, "result"), "{name}");
    }
}

// ---------------------------------------------------------------------------
// L3: Greeks limits
// ---------------------------------------------------------------------------

#[test]
fn portfolio_vectors() {
    let file = load(include_str!("vectors/safety/portfolio.json"));
    for case in list(&file, "cases") {
        let limits = greeks::Limits {
            max_net_delta: case["limits"]["max_net_delta"].as_f64().expect("delta"),
            max_net_vega: case["limits"]["max_net_vega"].as_f64().expect("vega"),
        };
        let result = greeks::check(
            &limits,
            case["net_delta"].as_f64().expect("delta"),
            case["net_vega"].as_f64().expect("vega"),
        );
        assert_eq!(as_recorded(&result), case["result"], "{case}");
    }
    assert_eq!(
        greeks::check(&greeks::Limits::default(), f64::NAN, f64::NAN).passed(),
        file["nan_passes"].as_bool().expect("flag")
    );
    let defaults = greeks::Limits::default();
    assert_eq!(
        file["defaults"]["max_net_delta"].as_f64(),
        Some(defaults.max_net_delta)
    );
    assert_eq!(
        file["defaults"]["max_net_vega"].as_f64(),
        Some(defaults.max_net_vega)
    );
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

fn config_error(error: &safety::ConfigError) -> String {
    use safety::ConfigError as E;
    match error {
        E::NotAnObject => "not a mapping".into(),
        E::Fields { missing, unknown } => {
            let mut details = Vec::new();
            if !missing.is_empty() {
                details.push(format!("missing {}", missing.join(", ")));
            }
            if !unknown.is_empty() {
                details.push(format!("unknown {}", unknown.join(", ")));
            }
            format!("invalid safety configuration: {}", details.join("; "))
        }
        E::NotNumeric(name) => format!("{name} must be numeric"),
        E::OutOfRange(name) => format!("{name} is outside its permitted range"),
        E::MaxPositionsNotInteger => "max_positions must be an integer".into(),
        E::MaxPositionsNegative => "max_positions cannot be negative".into(),
        E::PnlLimitsOrder => "pnl_kill_pct must be greater than the positive pnl_pause_pct".into(),
        E::CheckMarketHoursNotBoolean => "check_market_hours must be a boolean".into(),
        E::QtyLimitsEmpty => "qty_limits must be a non-empty mapping".into(),
        E::QtyLimitsBlankExchange => "qty_limits contains an empty exchange".into(),
        E::QtyLimitNotPositive(exchange) => {
            format!("qty_limits.{exchange} must be a positive integer")
        }
    }
}

fn config_json(config: &SafetyConfig) -> Value {
    json!({
        "price_deviation_pct": config.price_deviation_pct,
        "qty_limits": config.qty_limits,
        "max_positions": config.max_positions,
        "max_margin_pct": config.max_margin_pct,
        "max_net_delta": config.max_net_delta,
        "max_net_vega": config.max_net_vega,
        "pnl_pause_pct": config.pnl_pause_pct,
        "pnl_kill_pct": config.pnl_kill_pct,
        "check_market_hours": config.check_market_hours,
    })
}

#[test]
fn config_vectors() {
    let file = load(include_str!("vectors/safety/config.json"));
    for case in list(&file, "cases") {
        let name = s(&case["name"]);
        let outcome = match SafetyConfig::from_json(&case["mapping"]) {
            Ok(config) => {
                assert_eq!(
                    config.clone().validated().as_ref(),
                    Ok(&config),
                    "{name}: a read configuration validates"
                );
                json!({"config": config_json(&config)})
            }
            Err(error) => raised("ValueError", &config_error(&error)),
        };
        assert_eq!(outcome, case["outcome"], "{name}");
    }
    assert_eq!(
        SafetyConfig::from_json(&list(&file, "cases")[0]["mapping"]),
        Ok(SafetyConfig::default())
    );
}

// ---------------------------------------------------------------------------
// The composite check
// ---------------------------------------------------------------------------

#[test]
fn check_order_vectors() {
    let file = load(include_str!("vectors/safety/check_order.json"));
    for case in list(&file, "cases") {
        let name = s(&case["name"]);
        let config = SafetyConfig::from_json(&case["config"]).expect("config");
        let mut switch = KillSwitch::new();
        if let Some(reason) = case["kill"].as_str() {
            switch.activate(reason);
        }
        let open = positions(&case["positions"]);
        let calendar = Calendar::default();
        let expiry = expiries(&case["expiry_calendar"]);
        let inputs = safety::OrderCheckInputs {
            selector: "dhan:main",
            ltp: money(&case["ltp"]),
            positions: &open,
            used_margin: amount(&case["used_margin"]),
            total_balance: amount(&case["total_balance"]),
            net_delta: case["net_delta"].as_f64().expect("delta"),
            net_vega: case["net_vega"].as_f64().expect("vega"),
            daily_pnl: money(&case["daily_pnl"]),
            starting_capital: money(&case["starting_capital"]),
            daily_state: daily::StoredState::Missing,
            daily_latch_faulted: false,
            market: MarketContext {
                calendar: &calendar,
                at: IstDateTime::from_offset(instant(&case["at"])),
                expiry_calendar: expiry.as_deref(),
                risk_increasing: true,
            },
        };
        match safety::check_order(&config, &switch, &order_fields(&case["order"]), &inputs) {
            Ok(check) => {
                let results: Vec<Value> = check.results.iter().map(as_recorded).collect();
                assert_eq!(Value::Array(results), case["results"], "{name}");
                assert_eq!(
                    check.passed(),
                    case["results"]
                        .as_array()
                        .expect("results")
                        .iter()
                        .all(|r| r["passed"] == true)
                );
                let state = check.daily_effect.freeze.map(|capital| {
                    let frozen = daily::State::frozen(capital);
                    let state = check
                        .daily_effect
                        .latch
                        .map_or(frozen.clone(), |latch| daily::latched(&frozen, latch));
                    (state.opening_risk_capital, state.paused, state.killed)
                });
                let recorded = (!case["l4_state"].is_null()).then(|| {
                    let r = &case["l4_state"];
                    (
                        amount(&r["capital"]),
                        r["paused"] == true,
                        r["killed"] == true,
                    )
                });
                assert_eq!(state, recorded, "{name}: L4 state");
            }
            Err(error) => input_error_matches(error, &case["results"]),
        }
    }
}
