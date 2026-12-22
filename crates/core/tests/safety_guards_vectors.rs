//! Replays the golden vectors recorded from the Python pre-trade guards
//! (`scripts/record_core_vectors/safety_guards.py`) against
//! `flinttrade_core::safety`'s rate, budget, algo-tag, overtrading, MTM and
//! intraday modules.
//!
//! The core answers in codes and numbers; the Python answered in sentences.
//! Each refusal is worded here the way the Python worded it and compared
//! with the recorded sentence, so every number the Python printed is
//! checked. Recorded floats (monotonic clocks, rates, P&L) are read through
//! the money wire, exactly. A vector carrying the register entry
//! `safety-exact-ratio` is one where the Python's float answer differs from
//! the exact one; there the Rust must give the recorded `rust` answer.

use std::collections::{BTreeMap, HashMap};

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::rules::rule_by_id;
use flinttrade_core::safety::algo_tag::{AlgoTagConfig, AlgoTagGuard, AlgoTagRefusal};
use flinttrade_core::safety::budget::{BudgetRefusal, OrderBudget, broker_key};
use flinttrade_core::safety::intraday::IntradayBlockList;
use flinttrade_core::safety::mtm::{
    self, MtmLatches, MtmWriteRefusal, SelectorError, canonical_selector, selector_scope,
};
use flinttrade_core::safety::overtrading::{
    OvertradingConfig, OvertradingGuard, OvertradingRefusal,
};
use flinttrade_core::safety::rate::{OrderRateLimiter, cap_order_rate, order_venue};
use serde::Deserialize;
use serde_json::Value;
use time::format_description::well_known::Rfc3339;
use time::{Date, OffsetDateTime};

const REGISTER: &str = "safety-exact-ratio";

fn load(text: &str) -> Value {
    serde_json::from_str(text).expect("vector file")
}

fn s(value: &Value) -> &str {
    value.as_str().unwrap_or_else(|| panic!("string: {value}"))
}

fn opt_s(value: &Value) -> Option<&str> {
    value.as_str()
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

/// A recorded float, read exactly as the money wire reads it.
fn num(value: &Value) -> Decimal {
    serde_json::from_value::<Money>(value.clone())
        .expect("number")
        .0
        .unwrap_or_else(|| panic!("number: {value}"))
}

fn instant(value: &Value) -> IstDateTime {
    IstDateTime::from_offset(OffsetDateTime::parse(s(value), &Rfc3339).expect("instant"))
}

fn date(text: &str) -> Date {
    let format = time::macros::format_description!("[year]-[month]-[day]");
    Date::parse(text, &format).expect("date")
}

fn date_text(day: Date) -> String {
    let format = time::macros::format_description!("[year]-[month]-[day]");
    day.format(&format).expect("date text")
}

/// Python's `repr(float)` for the values the vectors hold.
fn py_float(value: Decimal) -> String {
    let float: f64 = value.to_string().parse().expect("float");
    let text = format!("{float}");
    if text.contains('.') {
        text
    } else {
        format!("{text}.0")
    }
}

fn py_str_repr(text: &str) -> String {
    if text.contains('\'') && !text.contains('"') {
        format!("\"{text}\"")
    } else {
        format!("'{}'", text.replace('\'', "\\'"))
    }
}

/// Python's `f"{x:.1f}"` of the exact value.
fn one_place(value: Decimal) -> String {
    let mut rounded =
        value.round_dp_with_strategy(1, rust_decimal::RoundingStrategy::MidpointNearestEven);
    rounded.rescale(1);
    rounded.to_string()
}

/// `flinttrade_core.order_rules._fill`.
fn fill(template: &str, values: &[(&str, String)]) -> String {
    values
        .iter()
        .fold(template.to_owned(), |text, (key, value)| {
            text.replace(&format!("{{{key}}}"), value)
        })
}

/// `flinttrade_core.order_rules._lead_for_action`.
fn lead_for_action(message: &str, action: &str) -> String {
    let lead = match action {
        "place" => "Not placed.",
        "modify" => "Not modified.",
        "cancel" => "Not cancelled.",
        _ => return message.to_owned(),
    };
    match message.split_once(". ") {
        Some((_, rest)) if !rest.is_empty() => format!("{lead} {rest}"),
        _ => message.to_owned(),
    }
}

/// `flinttrade_core.order_rules._wait_label`.
fn wait_label(seconds: u64) -> String {
    if seconds < 60 {
        return if seconds == 1 {
            "1 second".into()
        } else {
            format!("{seconds} seconds")
        };
    }
    if seconds < 3600 {
        let minutes = seconds.div_ceil(60);
        return if minutes == 1 {
            "1 minute".into()
        } else {
            format!("{minutes} minutes")
        };
    }
    let hours = seconds.div_ceil(3600);
    if hours == 1 {
        "1 hour".into()
    } else {
        format!("{hours} hours")
    }
}

// ---------------------------------------------------------------------------
// The per-second order cap
// ---------------------------------------------------------------------------

#[test]
fn order_rate() {
    let file = load(include_str!("vectors/safety/order_rate.json"));
    for case in list(&file, "venues") {
        assert_eq!(
            order_venue(opt_s(&case["exchange"])).as_deref(),
            opt_s(&case["venue"]),
            "{case}"
        );
    }
    for case in list(&file, "caps") {
        assert_eq!(
            cap_order_rate(num(&case["rate"])),
            num(&case["capped"]),
            "{case}"
        );
    }
    let row = rule_by_id("order-rate-threshold").expect("row");
    let mut steps = 0;
    for sequence in list(&file, "sequences") {
        let name = s(&sequence["name"]);
        let limits = sequence["limits"].as_object().expect("limits");
        let mut limiter = OrderRateLimiter::new(
            limits
                .iter()
                .map(|(broker, rate)| (broker.clone(), (!rate.is_null()).then(|| num(rate)))),
        );
        for step in list(sequence, "steps") {
            steps += 1;
            let now = num(&step["now"]);
            match s(&step["op"]) {
                "admit" => {
                    let got = limiter.admit(s(&step["broker"]), opt_s(&step["exchange"]), now);
                    match got {
                        Ok(()) => assert_eq!(step["admitted"], true, "{name}: {step}"),
                        Err(refusal) => {
                            assert_eq!(refusal.code(), "order_rate_exceeded");
                            assert_eq!(s(&step["raises"]), "OrderBudgetExceeded", "{name}: {step}");
                            let message = lead_for_action(&row.message, s(&step["action"]));
                            assert_eq!(
                                s(&step["message"]),
                                format!("{} · {message}", row.source),
                                "{name}: {step}"
                            );
                        }
                    }
                }
                "override" => {
                    let broker = s(&step["broker"]);
                    limiter.set_limit(broker, num(&step["order"]), now);
                    assert_eq!(limiter.limit(broker), num(&step["limit"]), "{name}: {step}");
                }
                "clear" => limiter.clear(),
                other => panic!("op {other}"),
            }
        }
    }
    assert!(steps > 150, "{steps} steps");
}

// ---------------------------------------------------------------------------
// A broker's order budget and modification cap
// ---------------------------------------------------------------------------

fn budget_result(refusal: &BudgetRefusal, step: &Value) -> Value {
    let rule = refusal.rule();
    let broker_name = step["broker_name"].as_str().filter(|n| !n.is_empty());
    let key = broker_key(s(&step["broker"]));
    let source = fill(
        &rule.source,
        &[("broker_name", broker_name.unwrap_or(&key).to_owned())],
    );
    let modify = step["modify"].as_str().is_some_and(|id| !id.is_empty());
    let message = match *refusal {
        BudgetRefusal::WindowFull {
            limit,
            window,
            wait_seconds,
            ..
        } => {
            let text = fill(
                &rule.message,
                &[
                    ("limit", limit.to_string()),
                    ("window", window.code().to_owned()),
                    ("wait", wait_label(wait_seconds)),
                ],
            );
            lead_for_action(&text, if modify { "modify" } else { "place" })
        }
        BudgetRefusal::ModificationsUsed { limit, .. } => {
            fill(&rule.message, &[("limit", limit.to_string())])
        }
    };
    serde_json::json!({
        "level": rule.level.code(),
        "source": source,
        "rule_id": rule.id,
        "message": message,
    })
}

#[test]
fn order_budget() {
    let file = load(include_str!("vectors/safety/order_budget.json"));
    let mut steps = 0;
    for sequence in list(&file, "sequences") {
        let name = s(&sequence["name"]);
        let mut budget = OrderBudget::new();
        for step in list(sequence, "steps") {
            steps += 1;
            let on = date(step["on"].as_str().unwrap_or("2026-12-21"));
            let broker = s(&step["broker"]);
            match s(&step["op"]) {
                "run" => {
                    let start = num(&step["start"]);
                    let every = num(&step["step"]);
                    let count = step["count"].as_u64().expect("count");
                    for i in 0..count {
                        let now = start + Decimal::from(i) * every;
                        let got = budget
                            .check_and_record(broker, now, on, None)
                            .expect("rules");
                        assert_eq!(got, None, "{name}: run {i}");
                    }
                }
                "check" => {
                    let got = budget
                        .check_and_record(broker, num(&step["now"]), on, opt_s(&step["modify"]))
                        .expect("rules");
                    let got = got.map_or(Value::Null, |refusal| budget_result(&refusal, step));
                    assert_eq!(got, step["result"], "{name}: {step}");
                }
                "record" => budget.record(broker, num(&step["now"]), on).expect("rules"),
                other => panic!("op {other}"),
            }
        }
    }
    assert!(steps > 150, "{steps} steps");
}

// ---------------------------------------------------------------------------
// The algo-tag guard
// ---------------------------------------------------------------------------

#[test]
fn algo_tag() {
    let file = load(include_str!("vectors/safety/algo_tag.json"));
    let mut steps = 0;
    for sequence in list(&file, "sequences") {
        let name = s(&sequence["name"]);
        let configs = sequence["configs"].as_object().expect("configs");
        let mut guard = AlgoTagGuard::new(configs.iter().map(|(broker, config)| {
            (
                broker.clone(),
                AlgoTagConfig {
                    algo_id: s(&config["algo_id"]).to_owned(),
                    max_orders_per_sec: config["max_orders_per_sec"].as_i64().expect("max"),
                },
            )
        }));
        let mut now = Decimal::ZERO;
        for step in list(sequence, "steps") {
            steps += 1;
            if !step["now"].is_null() {
                now = num(&step["now"]);
            }
            let broker = s(&step["broker"]);
            match s(&step["op"]) {
                "tag" => match guard.tag_order(broker, s(&step["exchange"]), now) {
                    Ok(id) => assert_eq!(id, s(&step["algo_id"]), "{name}: {step}"),
                    Err(refusal) => {
                        assert_eq!(s(&step["raises"]), "AlgoTagLimitError", "{name}: {step}");
                        let message = match &refusal {
                            AlgoTagRefusal::NotConfigured { broker } => format!(
                                "No algo-tag configuration for broker {}",
                                py_str_repr(broker)
                            ),
                            AlgoTagRefusal::RateExceeded {
                                broker,
                                exchange,
                                limit,
                            } => format!(
                                "Algo-order rate limit for {broker}/{exchange}: {limit}/s would be exceeded"
                            ),
                        };
                        assert_eq!(s(&step["message"]), message, "{name}: {step}");
                    }
                },
                "usage" => assert_eq!(
                    guard.usage(broker, s(&step["exchange"]), now),
                    usize::try_from(step["usage"].as_u64().expect("usage")).expect("usize"),
                    "{name}: {step}"
                ),
                "id" => assert_eq!(guard.algo_id_for(broker), opt_s(&step["algo_id"]), "{name}"),
                other => panic!("op {other}"),
            }
        }
    }
    assert!(steps > 40, "{steps} steps");
}

// ---------------------------------------------------------------------------
// The overtrading guard
// ---------------------------------------------------------------------------

fn overtrading_config(value: &Value) -> OvertradingConfig {
    let mut config = OvertradingConfig::default();
    let whole = |key: &str| value[key].as_i64();
    if let Some(v) = whole("cooldown_seconds") {
        config.cooldown_seconds = v;
    }
    if let Some(v) = whole("max_consecutive_losses") {
        config.max_consecutive_losses = v;
    }
    if let Some(v) = whole("loss_pause_seconds") {
        config.loss_pause_seconds = v;
    }
    if let Some(v) = whole("daily_trade_limit_per_symbol") {
        config.daily_trade_limit_per_symbol = v;
    }
    if !value["max_hold_hours"].is_null() {
        config.max_hold_hours = num(&value["max_hold_hours"]);
    }
    config
}

fn overtrading_reason(refusal: OvertradingRefusal, symbol: &str) -> String {
    match refusal {
        OvertradingRefusal::Paused {
            losses,
            remaining_seconds,
        } => format!(
            "Trading paused after {losses} consecutive losses — resumes in {remaining_seconds}s"
        ),
        OvertradingRefusal::Cooldown { remaining_seconds } => {
            format!("{symbol}: cooldown active — next order allowed in {remaining_seconds}s")
        }
        OvertradingRefusal::DailyLimit { limit } => {
            format!("{symbol}: daily trade limit of {limit} reached")
        }
        OvertradingRefusal::Unavailable => {
            "Overtrading guard unavailable; no order was sent".to_owned()
        }
    }
}

#[test]
fn overtrading() {
    let file = load(include_str!("vectors/safety/overtrading.json"));
    let mut steps = 0;
    let mut registered = 0;
    for sequence in list(&file, "sequences") {
        let name = s(&sequence["name"]);
        let mut guard = OvertradingGuard::new(overtrading_config(&sequence["config"]));
        for step in list(sequence, "steps") {
            steps += 1;
            let at = (!step["at"].is_null()).then(|| instant(&step["at"]));
            match s(&step["op"]) {
                "can_trade" => {
                    let symbol = s(&step["symbol"]);
                    let got = guard.can_trade(symbol, at.expect("at"));
                    assert_eq!(got.is_ok(), step["allowed"] == true, "{name}: {step}");
                    let reason = got
                        .err()
                        .map_or(String::new(), |r| overtrading_reason(r, symbol));
                    assert_eq!(reason, s(&step["reason"]), "{name}: {step}");
                }
                "record_order" => guard.record_order(s(&step["symbol"]), at.expect("at")),
                "result" => guard.record_trade_result(num(&step["pnl"]), at.expect("at")),
                "hold" => {
                    let got = guard.check_hold(instant(&step["opened"]), at.expect("at"));
                    assert_eq!(got.is_some(), step["over"] == true, "{name}: {step}");
                    let Some(warning) = got else {
                        assert_eq!(s(&step["message"]), "", "{name}");
                        continue;
                    };
                    let hours = one_place(warning.held_hours);
                    if step["register"] == REGISTER {
                        registered += 1;
                        assert_eq!(hours, s(&step["rust"]["hours"]), "{name}: {step}");
                    } else {
                        let message = format!(
                            "{}: position held for {hours}h (warning limit {}h)",
                            s(&step["symbol"]),
                            py_float(warning.limit_hours)
                        );
                        assert_eq!(message, s(&step["message"]), "{name}: {step}");
                    }
                }
                "reset_daily" => guard.reset_daily(),
                "paused" => assert_eq!(
                    guard.is_paused(at.expect("at")),
                    step["paused"] == true,
                    "{name}: {step}"
                ),
                other => panic!("op {other}"),
            }
            assert_eq!(
                guard.consecutive_losses(),
                step["losses"].as_u64().expect("losses"),
                "{name}: {step}"
            );
        }
    }
    assert!(steps > 60, "{steps} steps");
    assert_eq!(registered, 2);
}

// ---------------------------------------------------------------------------
// The MTM circuit breaker's latch
// ---------------------------------------------------------------------------

fn selector_message(error: SelectorError) -> &'static str {
    match error {
        SelectorError::Partial => "emergency selector requires both adapter_id and account_id",
        SelectorError::NotSplit => "broker write requires a canonical account selector",
        SelectorError::Adapter => "emergency selector adapter_id is missing or non-canonical",
        SelectorError::Account => "emergency selector account_id is missing or non-canonical",
    }
}

const JOURNAL_DOWN: &str = "emergency journal unavailable; broker write refused";

#[derive(Default)]
struct Journal {
    episodes: Vec<(u64, String, Date)>,
    next_id: u64,
    unavailable: bool,
    conflict: bool,
    deactivate_fails: bool,
    activate_fails: bool,
    episode_session: Option<Date>,
}

impl Journal {
    fn set_episodes(&mut self, value: &Value) {
        self.episodes = value
            .as_array()
            .expect("episodes")
            .iter()
            .map(|e| {
                self.next_id += 1;
                (
                    self.next_id,
                    s(&e["selector"]).to_owned(),
                    date(s(&e["session"])),
                )
            })
            .collect();
    }
}

/// What the engine's breaker holds around [`MtmLatches`]: the journal, the
/// episode each latch came from, the dispatches and the writes in flight.
struct Breaker {
    latches: MtmLatches,
    limit: Decimal,
    journal: Option<Journal>,
    episodes: HashMap<String, u64>,
    dispatching: Vec<String>,
    writes: HashMap<String, u32>,
    held: Vec<String>,
}

impl Breaker {
    fn busy(&self, selector: &str) -> bool {
        self.dispatching.iter().any(|d| d == selector)
            || self.writes.get(selector).copied().unwrap_or(0) > 0
    }

    /// `_roll_over_prior_session_locked`.
    fn roll_over(&mut self, selector: &str, session: Date) -> Result<(), String> {
        if !self
            .latches
            .roll_over_due(selector, session, self.busy(selector))
        {
            return Ok(());
        }
        let expected = self.episodes.get(selector).copied();
        if let Some(journal) = &mut self.journal {
            if journal.conflict {
                return Ok(());
            }
            if journal.deactivate_fails {
                return Err(JOURNAL_DOWN.into());
            }
            journal.episodes.retain(|(id, ..)| Some(*id) != expected);
        }
        self.latches.release(selector);
        self.episodes.remove(selector);
        Ok(())
    }

    fn check(&mut self, step: &Value, session: Date) -> Result<bool, String> {
        let selector = selector_scope(opt_s(&step["adapter"]), opt_s(&step["account"]))
            .map_err(|e| selector_message(e).to_owned())?;
        self.roll_over(&selector, session)?;
        if !mtm::breached(num(&step["pnl"]), self.limit) {
            return Ok(false);
        }
        self.latches.latch(&selector, None);
        if self.dispatching.contains(&selector) {
            return Ok(false);
        }
        match &mut self.journal {
            Some(journal) if journal.activate_fails => {}
            Some(journal) => {
                let found = journal.episodes.iter().find(|(_, sel, _)| *sel == selector);
                let (id, held) = if let Some((id, _, held)) = found {
                    (*id, *held)
                } else {
                    journal.next_id += 1;
                    let held = journal.episode_session.unwrap_or(session);
                    journal
                        .episodes
                        .push((journal.next_id, selector.clone(), held));
                    (journal.next_id, held)
                };
                self.latches.latch(&selector, Some(held));
                self.episodes.insert(selector.clone(), id);
            }
            None => self.latches.latch(&selector, Some(session)),
        }
        Ok(true)
    }

    fn admit(&mut self, step: &Value, session: Date) -> Result<(), String> {
        let selector = s(&step["selector"]);
        if step["emergency"] == true {
            self.latches.admit_write(selector, true).expect("emergency");
            return Ok(());
        }
        canonical_selector(selector).map_err(|e| selector_message(e).to_owned())?;
        self.roll_over(selector, session)?;
        if let Some(journal) = &self.journal {
            if journal.unavailable {
                return Err(JOURNAL_DOWN.into());
            }
            let found = journal
                .episodes
                .iter()
                .find(|(_, sel, _)| sel == selector)
                .map(|(id, _, held)| (*id, *held));
            if let Some((id, held)) = found {
                self.latches.latch(selector, Some(held));
                self.episodes.insert(selector.to_owned(), id);
                self.roll_over(selector, session)?;
            }
        }
        self.latches
            .admit_write(selector, false)
            .map_err(|refusal| match refusal {
                MtmWriteRefusal::Selector(e) => selector_message(e).to_owned(),
                MtmWriteRefusal::Active { selector } => {
                    format!("MTM circuit breaker is active for {selector}; broker write refused")
                }
            })?;
        if step["hold"] == true {
            *self.writes.entry(selector.to_owned()).or_insert(0) += 1;
            self.held.push(selector.to_owned());
        }
        Ok(())
    }

    fn reset(&mut self) -> Result<(), String> {
        let latched: Vec<String> = self
            .latches
            .latched()
            .map(|(sel, _)| sel.to_owned())
            .collect();
        if !self.dispatching.is_empty() || latched.iter().any(|sel| self.busy(sel)) {
            return Err("MTM emergency work is still in progress; daily reset refused".into());
        }
        if let Some(journal) = &mut self.journal {
            let all_held = latched
                .iter()
                .all(|sel| journal.episodes.iter().any(|(_, held, _)| held == sel));
            if journal.unavailable || !all_held || journal.deactivate_fails {
                return Err("emergency journal unavailable; MTM reset refused".into());
            }
            journal
                .episodes
                .retain(|(_, sel, _)| !latched.contains(sel));
        }
        self.latches.reset();
        self.episodes.clear();
        self.dispatching.clear();
        Ok(())
    }

    /// `bind_emergency_journal`.
    fn bind(&mut self, journal: Journal, session: Date) {
        let mut journal = journal;
        if !journal.conflict && !journal.deactivate_fails {
            journal.episodes.retain(|(_, _, held)| *held >= session);
        }
        self.latches.reset();
        self.episodes.clear();
        for (id, selector, held) in &journal.episodes {
            self.latches.latch(selector, Some(*held));
            self.episodes.insert(selector.clone(), *id);
        }
        self.journal = Some(journal);
    }
}

#[test]
fn mtm_breach_and_selectors() {
    let file = load(include_str!("vectors/safety/mtm.json"));
    for case in list(&file, "breach") {
        assert_eq!(
            mtm::breached(num(&case["pnl"]), num(&case["limit"])),
            case["breached"] == true,
            "{case}"
        );
    }
    for case in list(&file, "selectors") {
        match canonical_selector(s(&case["selector"])) {
            Ok(sel) => assert_eq!(sel, s(&case["canonical"]), "{case}"),
            Err(e) => assert_eq!(selector_message(e), s(&case["message"]), "{case}"),
        }
    }
    for case in list(&file, "scopes") {
        match selector_scope(opt_s(&case["adapter"]), opt_s(&case["account"])) {
            Ok(sel) => assert_eq!(sel, s(&case["selector"]), "{case}"),
            Err(e) => assert_eq!(selector_message(e), s(&case["message"]), "{case}"),
        }
    }
    assert_eq!(mtm::DEFAULT_DAILY_LOSS_LIMIT, Decimal::from(-50_000));
}

#[test]
fn mtm_sequences() {
    let file = load(include_str!("vectors/safety/mtm.json"));
    let mut steps = 0;
    for sequence in list(&file, "sequences") {
        let name = s(&sequence["name"]);
        let mut breaker = Breaker {
            latches: MtmLatches::new(),
            limit: num(&sequence["limit"]),
            journal: None,
            episodes: HashMap::new(),
            dispatching: Vec::new(),
            writes: HashMap::new(),
            held: Vec::new(),
        };
        let mut session = date("2026-12-21");
        for step in list(sequence, "steps") {
            steps += 1;
            if let Some(text) = step["session"].as_str() {
                session = date(text);
            }
            let outcome: Result<Value, String> = match s(&step["op"]) {
                "bind_journal" => {
                    let mut journal = Journal::default();
                    if !step["episodes"].is_null() {
                        journal.set_episodes(&step["episodes"]);
                    }
                    breaker.bind(journal, session);
                    Ok(Value::Null)
                }
                "journal" => {
                    let journal = breaker.journal.as_mut().expect("journal");
                    let flag = |key: &str| step[key].as_bool();
                    if let Some(v) = flag("unavailable") {
                        journal.unavailable = v;
                    }
                    if let Some(v) = flag("conflict") {
                        journal.conflict = v;
                    }
                    if let Some(v) = flag("deactivate_fails") {
                        journal.deactivate_fails = v;
                    }
                    if let Some(v) = flag("activate_fails") {
                        journal.activate_fails = v;
                    }
                    if let Some(text) = step["episode_session"].as_str() {
                        journal.episode_session = Some(date(text));
                    }
                    if !step["episodes"].is_null() {
                        journal.set_episodes(&step["episodes"]);
                    }
                    Ok(Value::Null)
                }
                "check" => breaker
                    .check(step, session)
                    .map(|fired| serde_json::json!({ "fired": fired })),
                "admit" => breaker
                    .admit(step, session)
                    .map(|()| serde_json::json!({ "admitted": true })),
                "release" => {
                    for sel in std::mem::take(&mut breaker.held) {
                        if let Some(count) = breaker.writes.get_mut(&sel) {
                            *count -= 1;
                        }
                    }
                    Ok(Value::Null)
                }
                "dispatching" => {
                    breaker.dispatching.push(s(&step["selector"]).to_owned());
                    Ok(Value::Null)
                }
                "dispatched" => {
                    breaker.dispatching.retain(|d| d != s(&step["selector"]));
                    Ok(Value::Null)
                }
                "reset" => breaker
                    .reset()
                    .map(|()| serde_json::json!({ "reset": true })),
                other => panic!("op {other}"),
            };
            match outcome {
                Ok(Value::Object(fields)) => {
                    for (key, value) in fields {
                        assert_eq!(step[&key], value, "{name}: {step}");
                    }
                }
                Ok(_) => {}
                Err(message) => {
                    assert_eq!(s(&step["raises"]), "SafetyBypassError", "{name}: {step}");
                    assert_eq!(s(&step["message"]), message, "{name}: {step}");
                }
            }
            let latched: BTreeMap<String, Value> = breaker
                .latches
                .latched()
                .map(|(sel, held)| {
                    (
                        sel.to_owned(),
                        held.map_or(Value::Null, |day| Value::String(date_text(day))),
                    )
                })
                .collect();
            let recorded: BTreeMap<String, Value> = step["latched"]
                .as_object()
                .expect("latched")
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            assert_eq!(latched, recorded, "{name}: {step}");
            assert_eq!(
                breaker.latches.is_triggered(),
                step["triggered"] == true,
                "{name}: {step}"
            );
        }
    }
    assert!(steps > 70, "{steps} steps");
}

// ---------------------------------------------------------------------------
// The intraday block list
// ---------------------------------------------------------------------------

#[test]
fn intraday() {
    let file = load(include_str!("vectors/safety/intraday.json"));
    for case in list(&file, "cases") {
        let blocked: Vec<&str> = list(case, "blocked").iter().map(s).collect();
        let list_ = IntradayBlockList::new(&blocked);
        let symbol = s(&case["symbol"]);
        let got = list_.check(symbol, s(&case["product"]));
        assert_eq!(got.is_ok(), case["allowed"] == true, "{case}");
        let reason = got.err().map_or(String::new(), |b| {
            assert_eq!(b.code(), "intraday_blocked");
            format!(
                "{} is blocked for intraday (MIS) trading. Use CNC/NRML or remove it from the \
                 blocked list in Settings.",
                b.symbol
            )
        });
        assert_eq!(reason, s(&case["reason"]), "{case}");
        assert_eq!(
            list_.is_blocked(symbol),
            case["is_blocked"] == true,
            "{case}"
        );
        assert_eq!(
            list_.len() as u64,
            case["len"].as_u64().expect("len"),
            "{case}"
        );
    }
    let mut list_ = IntradayBlockList::new(list(&file, "initial").iter().map(s));
    for edit in list(&file, "edits") {
        match s(&edit["op"]) {
            "add" => list_.add(s(&edit["arg"])),
            "remove" => list_.remove(s(&edit["arg"])),
            "update" => list_.replace(list(edit, "arg").iter().map(s)),
            other => panic!("op {other}"),
        }
        let symbols: Vec<&str> = list_.symbols().collect();
        let recorded: Vec<&str> = list(edit, "blocked").iter().map(s).collect();
        assert_eq!(symbols, recorded, "{edit}");
    }
    assert!(list(&file, "cases").len() > 40);
}
