//! Scan alerts: a saved scan that runs in the background during market hours
//! and sends a notification when a symbol starts to match.
//!
//! An alert is a scan's conditions (the scanner's own condition shape, read
//! by `flinttrade_core::scan`), the symbols it runs over, how often it runs
//! and a cooldown, so a symbol that keeps matching does not notify again
//! within that many minutes. This module holds the rules around one:
//!
//! - [`validate`]: reading an alert from JSON, with the error text the
//!   routes show;
//! - [`is_due`]: whether an alert runs on this tick of the job;
//! - [`new_matches`]: which of a run's matches are new, given when each
//!   symbol last notified;
//! - [`title`] and [`body`]: the notification's text, with IST times and
//!   en-IN numbers.
//!
//! Nothing here reads the clock: "now" is an argument in milliseconds since
//! the Unix epoch. Running the scan, the market-hours gate, the store and the
//! notification sink stay with the caller.
//!
//! A scan alert only notifies: nothing here places, changes or cancels an
//! order, and nothing calls a broker.

use std::collections::{BTreeMap, HashMap, HashSet};

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::journal::money;
use flinttrade_core::scan::condition::{self, CheckFault, Indicator, Operator};
use flinttrade_view::en_in;
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};

/// The job's name in the cron manager.
pub const JOB_NAME: &str = "scan_alert_job";

/// What the job is for, as the cron manager lists it.
pub const JOB_DESCRIPTION: &str =
    "Run enabled scan alerts during market hours and notify on new matches (never places orders)";

/// How often the job ticks; each alert runs on the ticks it is due.
pub const JOB_INTERVAL_MINUTES: u32 = 1;

/// The longest name, in characters.
pub const MAX_NAME_CHARS: usize = 80;
/// The most conditions an alert holds.
pub const MAX_CONDITIONS: usize = 10;
/// The most symbols a custom universe holds.
pub const MAX_SYMBOLS: usize = 200;
/// The longest symbol, in characters.
pub const MAX_SYMBOL_CHARS: usize = 40;
/// The shortest gap between runs, in minutes.
pub const MIN_EVERY_MINUTES: u32 = 5;
/// The longest gap between runs, in minutes.
pub const MAX_EVERY_MINUTES: u32 = 60;
/// The gap between runs when none is given, in minutes.
pub const DEFAULT_EVERY_MINUTES: u32 = 15;
/// The shortest cooldown, in minutes.
pub const MIN_COOLDOWN_MINUTES: u32 = 1;
/// The longest cooldown, in minutes (a day).
pub const MAX_COOLDOWN_MINUTES: u32 = 1440;
/// The cooldown when none is given, in minutes.
pub const DEFAULT_COOLDOWN_MINUTES: u32 = 60;
/// The universe when none is given.
pub const DEFAULT_UNIVERSE: &str = "nifty50";
/// The universe that runs over the alert's own symbols.
pub const CUSTOM_UNIVERSE: &str = "custom";
/// The exchanges an alert can scan.
pub const EXCHANGES: &[&str] = &["NSE", "BSE"];
/// The exchange when none is given.
pub const DEFAULT_EXCHANGE: &str = "NSE";
/// The bar timeframe when none is given, as the scanner names it.
pub const DEFAULT_TIMEFRAME: &str = "1D";
/// The longest timeframe code, in characters.
pub const MAX_TIMEFRAME_CHARS: usize = 10;
/// How many matches the notification names before "and N more".
pub const MAX_SHOWN: usize = 5;

/// The fields an alert's JSON may hold.
const FIELDS: &[&str] = &[
    "name",
    "conditions",
    "universe",
    "symbols",
    "exchange",
    "timeframe",
    "every_minutes",
    "cooldown_minutes",
    "enabled",
];

/// The fields a condition's JSON may hold.
const CONDITION_FIELDS: &[&str] = &["indicator", "operator", "value", "params"];

/// A condition's threshold: one number, or a pair (`between`'s low and high,
/// or `near_support`'s level and band).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ConditionValue {
    /// One number.
    One(f64),
    /// Two numbers.
    Pair([f64; 2]),
}

/// One condition, in the scanner's shape (`ScanCondition`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AlertCondition {
    /// The indicator code (`rsi`, `volume_spike` and the rest).
    pub indicator: String,
    /// The operator code (`above`, `below`, `crosses_above`,
    /// `crosses_below`, `between`).
    pub operator: String,
    /// The threshold.
    pub value: ConditionValue,
    /// Extra figures for the indicator, such as `{"period": 14}`.
    #[serde(default)]
    pub params: BTreeMap<String, Number>,
}

/// A scan alert's definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AlertSpec {
    /// What the user calls it; the notification's title names it.
    pub name: String,
    /// The conditions; a symbol matches when all of them hold.
    pub conditions: Vec<AlertCondition>,
    /// A named universe, or `custom` for [`AlertSpec::symbols`].
    pub universe: String,
    /// The symbols of a custom universe, upper case, each once.
    pub symbols: Vec<String>,
    /// `NSE` or `BSE`.
    pub exchange: String,
    /// The bar timeframe the scan reads, as the scanner names it.
    pub timeframe: String,
    /// How often it runs within market hours, in minutes.
    pub every_minutes: u32,
    /// How long a symbol stays quiet after it notified, in minutes.
    pub cooldown_minutes: u32,
}

/// An alert read from a request: its definition, and whether it is switched
/// on when the request says so.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    /// The definition.
    pub spec: AlertSpec,
    /// `Some` when the request set `enabled`.
    pub enabled: Option<bool>,
}

/// Reads an alert from JSON. `universes` names the scanner's universes
/// (`custom` is always allowed). Fields left out take their defaults; an
/// alert is off unless `enabled` is `true`.
///
/// # Errors
///
/// Every problem found, each as a sentence the user can act on.
pub fn validate(body: &Value, universes: &[&str]) -> Result<Draft, Vec<String>> {
    let Some(object) = body.as_object() else {
        return Err(vec!["The alert must be a JSON object.".to_owned()]);
    };
    let mut errors = Vec::new();
    for key in object.keys() {
        if !FIELDS.contains(&key.as_str()) {
            errors.push(format!(
                "Unknown field '{key}'. Allowed fields: {}.",
                FIELDS.join(", ")
            ));
        }
    }

    let name = read_name(object.get("name"), &mut errors);
    let conditions = read_conditions(object.get("conditions"), &mut errors);
    let universe = read_universe(object.get("universe"), universes, &mut errors);
    let symbols = read_symbols(object.get("symbols"), universe.as_deref(), &mut errors);
    let exchange = read_exchange(object.get("exchange"), &mut errors);
    let timeframe = read_timeframe(object.get("timeframe"), &mut errors);
    let every_minutes = read_minutes(
        object.get("every_minutes"),
        "Run every",
        (MIN_EVERY_MINUTES, MAX_EVERY_MINUTES),
        DEFAULT_EVERY_MINUTES,
        &mut errors,
    );
    let cooldown_minutes = read_minutes(
        object.get("cooldown_minutes"),
        "Cooldown",
        (MIN_COOLDOWN_MINUTES, MAX_COOLDOWN_MINUTES),
        DEFAULT_COOLDOWN_MINUTES,
        &mut errors,
    );
    let enabled = match object.get("enabled") {
        None => None,
        Some(Value::Bool(on)) => Some(*on),
        Some(_) => {
            errors.push("Enabled must be true or false.".to_owned());
            None
        }
    };

    match (
        name,
        conditions,
        universe,
        symbols,
        exchange,
        timeframe,
        every_minutes,
        cooldown_minutes,
    ) {
        (
            Some(name),
            Some(conditions),
            Some(universe),
            Some(symbols),
            Some(exchange),
            Some(timeframe),
            Some(every_minutes),
            Some(cooldown_minutes),
        ) if errors.is_empty() => Ok(Draft {
            spec: AlertSpec {
                name,
                conditions,
                universe,
                symbols,
                exchange,
                timeframe,
                every_minutes,
                cooldown_minutes,
            },
            enabled,
        }),
        _ => Err(errors),
    }
}

fn read_name(value: Option<&Value>, errors: &mut Vec<String>) -> Option<String> {
    let Some(Value::String(text)) = value else {
        errors.push("Give the alert a name.".to_owned());
        return None;
    };
    let name = text.trim();
    if name.is_empty() {
        errors.push("Give the alert a name.".to_owned());
        return None;
    }
    if name.chars().count() > MAX_NAME_CHARS {
        errors.push(format!(
            "The name can be at most {MAX_NAME_CHARS} characters."
        ));
        return None;
    }
    if name.chars().any(char::is_control) {
        errors
            .push("The name cannot hold line breaks, tabs or other control characters.".to_owned());
        return None;
    }
    Some(name.to_owned())
}

fn codes_of<T: Copy>(all: &[T], code: fn(T) -> &'static str) -> String {
    condition::sorted_codes(all, code).join(", ")
}

fn read_conditions(value: Option<&Value>, errors: &mut Vec<String>) -> Option<Vec<AlertCondition>> {
    let Some(Value::Array(items)) = value else {
        errors.push("Add at least one condition.".to_owned());
        return None;
    };
    if items.is_empty() {
        errors.push("Add at least one condition.".to_owned());
        return None;
    }
    if items.len() > MAX_CONDITIONS {
        errors.push(format!(
            "An alert can have at most {MAX_CONDITIONS} conditions."
        ));
        return None;
    }
    let before = errors.len();
    let read: Vec<Option<AlertCondition>> = items
        .iter()
        .enumerate()
        .map(|(i, item)| read_condition(i + 1, item, errors))
        .collect();
    if errors.len() > before {
        return None;
    }
    read.into_iter().collect()
}

fn read_condition(n: usize, item: &Value, errors: &mut Vec<String>) -> Option<AlertCondition> {
    let Some(object) = item.as_object() else {
        errors.push(format!(
            "Condition {n}: must be an object with an indicator, an operator and a value."
        ));
        return None;
    };
    let before = errors.len();
    for key in object.keys() {
        if !CONDITION_FIELDS.contains(&key.as_str()) {
            errors.push(format!(
                "Condition {n}: unknown field '{key}'. Allowed fields: {}.",
                CONDITION_FIELDS.join(", ")
            ));
        }
    }
    let indicator = object.get("indicator").and_then(Value::as_str);
    let operator = object.get("operator").and_then(Value::as_str);
    let value = match object.get("value") {
        Some(Value::Number(number)) => number.as_f64().map(ConditionValue::One),
        Some(Value::Array(pair)) if pair.len() == 2 => match (pair[0].as_f64(), pair[1].as_f64()) {
            (Some(low), Some(high)) => Some(ConditionValue::Pair([low, high])),
            _ => None,
        },
        _ => None,
    };
    let is_pair = matches!(value, Some(ConditionValue::Pair(_)));
    match condition::check(indicator, operator, is_pair) {
        Ok(_) => {}
        Err(CheckFault::UnknownIndicator) => errors.push(format!(
            "Condition {n}: unknown indicator {}. Choose one of: {}.",
            quoted(object.get("indicator")),
            codes_of(Indicator::ALL, Indicator::code)
        )),
        Err(CheckFault::UnknownOperator) => errors.push(format!(
            "Condition {n}: unknown operator {}. Choose one of: {}.",
            quoted(object.get("operator")),
            codes_of(Operator::ALL, Operator::code)
        )),
        Err(CheckFault::BetweenNeedsPair) => errors.push(format!(
            "Condition {n}: 'between' needs a pair of numbers, the low and the high."
        )),
    }
    if value.is_none() {
        errors.push(format!(
            "Condition {n}: the value must be a number or a pair of numbers."
        ));
    }
    let mut params = BTreeMap::new();
    match object.get("params") {
        None | Some(Value::Null) => {}
        Some(Value::Object(map)) => {
            for (key, value) in map {
                match value {
                    Value::Number(number) => {
                        params.insert(key.clone(), number.clone());
                    }
                    _ => errors.push(format!(
                        "Condition {n}: parameter '{key}' must be a number."
                    )),
                }
            }
        }
        Some(_) => errors.push(format!(
            "Condition {n}: parameters must be an object of numbers, such as {{\"period\": 14}}."
        )),
    }
    if errors.len() > before {
        return None;
    }
    Some(AlertCondition {
        indicator: indicator?.to_owned(),
        operator: operator?.to_owned(),
        value: value?,
        params,
    })
}

/// A JSON value as the error text quotes it: text in single quotes, anything
/// else as JSON, and "none" when missing.
fn quoted(value: Option<&Value>) -> String {
    match value {
        None => "(none)".to_owned(),
        Some(Value::String(text)) => format!("'{text}'"),
        Some(other) => other.to_string(),
    }
}

fn read_universe(
    value: Option<&Value>,
    universes: &[&str],
    errors: &mut Vec<String>,
) -> Option<String> {
    let universe = match value {
        None => DEFAULT_UNIVERSE,
        Some(Value::String(text)) => text.trim(),
        Some(_) => "",
    };
    if universe == CUSTOM_UNIVERSE || universes.contains(&universe) {
        return Some(universe.to_owned());
    }
    let mut known: Vec<&str> = universes.to_vec();
    known.push(CUSTOM_UNIVERSE);
    known.sort_unstable();
    known.dedup();
    let named = value.map_or_else(|| format!("'{DEFAULT_UNIVERSE}'"), |v| quoted(Some(v)));
    errors.push(format!(
        "Unknown universe {named}. Choose one of: {}.",
        known.join(", ")
    ));
    None
}

/// Whether `symbol` is written as exchange symbols are: letters, digits and
/// `&`, `-`, `_` or `.`.
fn is_symbol(symbol: &str) -> bool {
    !symbol.is_empty()
        && symbol.chars().count() <= MAX_SYMBOL_CHARS
        && symbol
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '&' | '-' | '_' | '.'))
}

fn read_symbols(
    value: Option<&Value>,
    universe: Option<&str>,
    errors: &mut Vec<String>,
) -> Option<Vec<String>> {
    let items: &[Value] = match value {
        None | Some(Value::Null) => &[],
        Some(Value::Array(items)) => items,
        Some(_) => {
            errors.push(
                "Symbols must be a list of symbols, such as [\"RELIANCE\", \"TCS\"].".to_owned(),
            );
            return None;
        }
    };
    let mut symbols: Vec<String> = Vec::new();
    let mut bad = false;
    for item in items {
        let Some(text) = item.as_str() else {
            errors.push(format!("{item} is not a symbol."));
            bad = true;
            continue;
        };
        let symbol = text.trim().to_ascii_uppercase();
        if !is_symbol(&symbol) {
            errors.push(format!(
                "'{}' is not a valid symbol: use letters, digits and & - _ . (at most {MAX_SYMBOL_CHARS}).",
                text.trim()
            ));
            bad = true;
            continue;
        }
        if !symbols.contains(&symbol) {
            symbols.push(symbol);
        }
    }
    if bad {
        return None;
    }
    match universe {
        Some(CUSTOM_UNIVERSE) if symbols.is_empty() => {
            errors.push("A custom universe needs at least one symbol.".to_owned());
            None
        }
        Some(CUSTOM_UNIVERSE) if symbols.len() > MAX_SYMBOLS => {
            errors.push(format!(
                "A custom universe can hold at most {} symbols.",
                en_in::quantity(i64::try_from(MAX_SYMBOLS).unwrap_or(i64::MAX))
            ));
            None
        }
        Some(CUSTOM_UNIVERSE) | None => Some(symbols),
        Some(_) if symbols.is_empty() => Some(symbols),
        Some(_) => {
            errors.push("Symbols are used only with the custom universe.".to_owned());
            None
        }
    }
}

fn read_exchange(value: Option<&Value>, errors: &mut Vec<String>) -> Option<String> {
    let exchange = match value {
        None => DEFAULT_EXCHANGE.to_owned(),
        Some(Value::String(text)) => text.trim().to_ascii_uppercase(),
        Some(_) => String::new(),
    };
    if EXCHANGES.contains(&exchange.as_str()) {
        Some(exchange)
    } else {
        errors.push(format!("Exchange must be {}.", EXCHANGES.join(" or ")));
        None
    }
}

fn read_timeframe(value: Option<&Value>, errors: &mut Vec<String>) -> Option<String> {
    let timeframe = match value {
        None => DEFAULT_TIMEFRAME,
        Some(Value::String(text)) => text.trim(),
        Some(_) => "",
    };
    if !timeframe.is_empty()
        && timeframe.len() <= MAX_TIMEFRAME_CHARS
        && timeframe.chars().all(|c| c.is_ascii_alphanumeric())
    {
        Some(timeframe.to_owned())
    } else {
        errors.push(format!(
            "Timeframe must be a bar code such as {DEFAULT_TIMEFRAME} or 5m (letters and digits, at most {MAX_TIMEFRAME_CHARS})."
        ));
        None
    }
}

fn read_minutes(
    value: Option<&Value>,
    label: &str,
    (low, high): (u32, u32),
    default: u32,
    errors: &mut Vec<String>,
) -> Option<u32> {
    let read = match value {
        None => Some(default),
        Some(Value::Number(number)) => number
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| (low..=high).contains(n)),
        Some(_) => None,
    };
    if read.is_none() {
        errors.push(format!(
            "{label} must be a whole number of minutes from {} to {}.",
            en_in::quantity(i64::from(low)),
            en_in::quantity(i64::from(high))
        ));
    }
    read
}

/// A run's minute: whole minutes since the Unix epoch. IST is a whole
/// number of minutes ahead of UTC, so these are IST's minutes too.
const fn minute_of(millis: i64) -> i64 {
    millis.div_euclid(60_000)
}

/// Whether an alert that runs every `every_minutes` and last ran at
/// `last_run_ms` runs at `now_ms`. Runs are counted in whole minutes, so a
/// job that ticks a little late or early still runs the alert on time. An
/// alert that never ran is due, and so is one whose last run is after now
/// (the clock moved back).
#[must_use]
pub fn is_due(every_minutes: u32, last_run_ms: Option<i64>, now_ms: i64) -> bool {
    let Some(last) = last_run_ms else {
        return true;
    };
    let (now, last) = (minute_of(now_ms), minute_of(last));
    last > now || now - last >= i64::from(every_minutes)
}

/// When a symbol last notified for an alert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Notified<'a> {
    /// The symbol.
    pub symbol: &'a str,
    /// When it notified, in milliseconds since the Unix epoch.
    pub at_ms: i64,
}

/// Which of a run's `matched` symbols are new: those that never notified, or
/// whose last notification is at least `cooldown_minutes` before `now_ms`.
/// The answer is positions in `matched`, in order, each symbol once (its
/// first position). A notification after `now_ms` (the clock moved back)
/// keeps its symbol quiet.
#[must_use]
pub fn new_matches(
    matched: &[&str],
    previous: &[Notified<'_>],
    cooldown_minutes: u32,
    now_ms: i64,
) -> Vec<usize> {
    let window = i64::from(cooldown_minutes) * 60_000;
    let mut latest: HashMap<&str, i64> = HashMap::new();
    for notified in previous {
        latest
            .entry(notified.symbol)
            .and_modify(|at| *at = (*at).max(notified.at_ms))
            .or_insert(notified.at_ms);
    }
    let mut seen: HashSet<&str> = HashSet::new();
    let mut fresh = Vec::new();
    for (position, &symbol) in matched.iter().enumerate() {
        if !seen.insert(symbol) {
            continue;
        }
        let quiet = latest
            .get(symbol)
            .is_some_and(|&at| at > now_ms || now_ms.saturating_sub(at) < window);
        if !quiet {
            fresh.push(position);
        }
    }
    fresh
}

/// A match as the notification names it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MatchLine<'a> {
    /// The symbol.
    pub symbol: &'a str,
    /// The last close.
    pub ltp: f64,
    /// The change from the close before, in percent.
    pub change_pct: f64,
}

/// The notification's title: `Scan alert: <name>`.
#[must_use]
pub fn title(name: &str) -> String {
    format!("Scan alert: {name}")
}

fn price(value: f64) -> String {
    money::exact(value).map_or_else(|| format!("₹{value}"), |exact| en_in::rupees(exact, 2))
}

fn line(item: &MatchLine<'_>) -> String {
    match money::exact(item.change_pct) {
        Some(change) => format!(
            "{} {} ({}%)",
            item.symbol,
            price(item.ltp),
            en_in::signed(change, 2)
        ),
        None => format!("{} {}", item.symbol, price(item.ltp)),
    }
}

/// The notification's body, one line: how many new matches at what IST
/// time, then the first [`MAX_SHOWN`] with their last price and change, and
/// how many more. `1 new match at 10:30 IST: RELIANCE ₹2,450.50 (+1.25%)`.
#[must_use]
pub fn body(lines: &[MatchLine<'_>], at: IstDateTime) -> String {
    let when = format!("{} IST", en_in::time_hm(at.time()));
    if lines.is_empty() {
        return format!("No new matches at {when}.");
    }
    let count = en_in::quantity(i64::try_from(lines.len()).unwrap_or(i64::MAX));
    let noun = if lines.len() == 1 { "match" } else { "matches" };
    let shown: Vec<String> = lines.iter().take(MAX_SHOWN).map(line).collect();
    let mut text = format!("{count} new {noun} at {when}: {}", shown.join(", "));
    if lines.len() > MAX_SHOWN {
        let more = en_in::quantity(i64::try_from(lines.len() - MAX_SHOWN).unwrap_or(i64::MAX));
        text.push_str(&format!(" and {more} more"));
    }
    text.push('.');
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use time::macros::{date, time};

    const UNIVERSES: &[&str] = &["nifty50", "niftybank", "nifty200", "all_fno"];

    fn rsi_dip() -> Value {
        json!({
            "name": "RSI dip",
            "conditions": [{"indicator": "rsi", "operator": "below", "value": 30}],
        })
    }

    #[test]
    fn defaults_fill_what_is_left_out() {
        let draft = validate(&rsi_dip(), UNIVERSES).expect("valid");
        assert_eq!(draft.enabled, None);
        let spec = draft.spec;
        assert_eq!(spec.name, "RSI dip");
        assert_eq!(spec.universe, "nifty50");
        assert!(spec.symbols.is_empty());
        assert_eq!(spec.exchange, "NSE");
        assert_eq!(spec.timeframe, "1D");
        assert_eq!(spec.every_minutes, DEFAULT_EVERY_MINUTES);
        assert_eq!(spec.cooldown_minutes, DEFAULT_COOLDOWN_MINUTES);
        assert_eq!(spec.conditions[0].value, ConditionValue::One(30.0));
    }

    #[test]
    fn a_custom_universe_keeps_each_symbol_once_in_upper_case() {
        let mut body = rsi_dip();
        body["universe"] = json!("custom");
        body["symbols"] = json!([" reliance ", "TCS", "Reliance", "M&M", "BAJAJ-AUTO"]);
        body["exchange"] = json!("bse");
        body["enabled"] = json!(true);
        let draft = validate(&body, UNIVERSES).expect("valid");
        assert_eq!(draft.spec.symbols, ["RELIANCE", "TCS", "M&M", "BAJAJ-AUTO"]);
        assert_eq!(draft.spec.exchange, "BSE");
        assert_eq!(draft.enabled, Some(true));
    }

    #[test]
    fn every_problem_is_named() {
        let body = json!({
            "name": "  ",
            "conditions": [
                {"indicator": "rsi", "operator": "between", "value": 30},
                {"indicator": "magic", "operator": "above", "value": 1},
                {"indicator": "rsi", "operator": "near", "value": "x", "params": {"period": "14"}},
            ],
            "universe": "nifty500",
            "every_minutes": 1,
            "cooldown_minutes": 0,
            "colour": "red",
            "enabled": "yes",
        });
        let errors = validate(&body, UNIVERSES).expect_err("invalid");
        let want = [
            "Unknown field 'colour'.",
            "Give the alert a name.",
            "Condition 1: 'between' needs a pair of numbers, the low and the high.",
            "Condition 2: unknown indicator 'magic'. Choose one of: atr_expansion, bb_squeeze,",
            "Condition 3: unknown operator 'near'. Choose one of: above, below, between, crosses_above, crosses_below.",
            "Condition 3: the value must be a number or a pair of numbers.",
            "Condition 3: parameter 'period' must be a number.",
            "Unknown universe 'nifty500'. Choose one of: all_fno, custom, nifty200, nifty50, niftybank.",
            "Run every must be a whole number of minutes from 5 to 60.",
            "Cooldown must be a whole number of minutes from 1 to 1,440.",
            "Enabled must be true or false.",
        ];
        for text in want {
            assert!(
                errors.iter().any(|e| e.starts_with(text)),
                "missing {text:?} in {errors:#?}"
            );
        }
        assert_eq!(errors.len(), want.len(), "{errors:#?}");
    }

    #[test]
    fn symbols_belong_to_the_custom_universe() {
        let mut body = rsi_dip();
        body["symbols"] = json!(["TCS"]);
        assert_eq!(
            validate(&body, UNIVERSES).expect_err("invalid"),
            ["Symbols are used only with the custom universe."]
        );
        body["universe"] = json!("custom");
        body["symbols"] = json!([]);
        assert_eq!(
            validate(&body, UNIVERSES).expect_err("invalid"),
            ["A custom universe needs at least one symbol."]
        );
        body["symbols"] = json!(["TCS", "BAD SYMBOL"]);
        let errors = validate(&body, UNIVERSES).expect_err("invalid");
        assert!(
            errors[0].starts_with("'BAD SYMBOL' is not a valid symbol"),
            "{errors:?}"
        );
        let many: Vec<String> = (0..=MAX_SYMBOLS).map(|i| format!("S{i}")).collect();
        body["symbols"] = json!(many);
        assert_eq!(
            validate(&body, UNIVERSES).expect_err("invalid"),
            ["A custom universe can hold at most 200 symbols."]
        );
    }

    #[test]
    fn names_and_condition_counts_have_limits() {
        let mut body = rsi_dip();
        body["name"] = json!("x".repeat(MAX_NAME_CHARS + 1));
        assert_eq!(
            validate(&body, UNIVERSES).expect_err("invalid"),
            ["The name can be at most 80 characters."]
        );
        body["name"] = json!("two\nlines");
        assert!(validate(&body, UNIVERSES).is_err());
        body["name"] = json!("ok");
        body["conditions"] = json!([]);
        assert_eq!(
            validate(&body, UNIVERSES).expect_err("invalid"),
            ["Add at least one condition."]
        );
        let one = json!({"indicator": "rsi", "operator": "above", "value": 70});
        body["conditions"] = json!(vec![one; MAX_CONDITIONS + 1]);
        assert_eq!(
            validate(&body, UNIVERSES).expect_err("invalid"),
            ["An alert can have at most 10 conditions."]
        );
        assert_eq!(
            validate(&json!([1]), UNIVERSES).expect_err("invalid"),
            ["The alert must be a JSON object."]
        );
    }

    #[test]
    fn pairs_and_params_round_trip_through_json() {
        let mut body = rsi_dip();
        body["conditions"] = json!([
            {"indicator": "rsi", "operator": "between", "value": [25, 35.5], "params": {"period": 14}},
            {"indicator": "price_breakout", "operator": "above", "value": 0, "params": {"days": 20}},
        ]);
        let spec = validate(&body, UNIVERSES).expect("valid").spec;
        assert_eq!(spec.conditions[0].value, ConditionValue::Pair([25.0, 35.5]));
        let text = serde_json::to_string(&spec).expect("json");
        assert!(text.contains("\"params\":{\"period\":14}"), "{text}");
        let back: AlertSpec = serde_json::from_str(&text).expect("read back");
        assert_eq!(back, spec);
        // A stored definition reads back through validation unchanged.
        let again = validate(&serde_json::to_value(&spec).expect("value"), UNIVERSES)
            .expect("valid")
            .spec;
        assert_eq!(again, spec);
    }

    #[test]
    fn due_counts_whole_minutes() {
        let at = |h: i64, m: i64, s: i64| ((h * 60 + m) * 60 + s) * 1000;
        assert!(is_due(15, None, at(10, 30, 0)));
        assert!(!is_due(15, Some(at(10, 30, 2)), at(10, 44, 59)));
        assert!(is_due(15, Some(at(10, 30, 2)), at(10, 45, 0)));
        assert!(is_due(5, Some(at(10, 30, 59)), at(10, 35, 0)));
        assert!(is_due(5, Some(at(11, 0, 0)), at(10, 30, 0)));
    }

    #[test]
    fn a_symbol_waits_out_its_cooldown() {
        let minute = 60_000;
        let now = 1_000 * minute;
        let previous = [
            Notified {
                symbol: "TCS",
                at_ms: now - 30 * minute,
            },
            Notified {
                symbol: "INFY",
                at_ms: now - 60 * minute,
            },
            Notified {
                symbol: "SBIN",
                at_ms: now + minute,
            },
            Notified {
                symbol: "TCS",
                at_ms: now - 90 * minute,
            },
        ];
        let matched = ["RELIANCE", "TCS", "INFY", "SBIN", "RELIANCE"];
        assert_eq!(new_matches(&matched, &previous, 60, now), [0, 2]);
        assert_eq!(new_matches(&matched, &previous, 30, now), [0, 1, 2]);
        assert_eq!(new_matches(&matched, &[], 60, now), [0, 1, 2, 3]);
    }

    #[test]
    fn the_text_is_en_in_and_ist() {
        let at = IstDateTime::new(date!(2026 - 12 - 15), time!(10:30:45));
        assert_eq!(title("RSI dip"), "Scan alert: RSI dip");
        let one = [MatchLine {
            symbol: "RELIANCE",
            ltp: 2450.5,
            change_pct: 1.25,
        }];
        assert_eq!(
            body(&one, at),
            "1 new match at 10:30 IST: RELIANCE ₹2,450.50 (+1.25%)."
        );
        let lines: Vec<MatchLine<'_>> = ["A", "B", "C", "D", "E", "F", "G"]
            .iter()
            .map(|s| MatchLine {
                symbol: s,
                ltp: 123_456.7,
                change_pct: -0.4,
            })
            .collect();
        let text = body(&lines, at);
        assert!(
            text.starts_with("7 new matches at 10:30 IST: A ₹1,23,456.70 (-0.40%), B"),
            "{text}"
        );
        assert!(
            text.ends_with("E ₹1,23,456.70 (-0.40%) and 2 more."),
            "{text}"
        );
        let flat = [MatchLine {
            symbol: "TCS",
            ltp: 3210.0,
            change_pct: 0.0,
        }];
        assert_eq!(
            body(&flat, at),
            "1 new match at 10:30 IST: TCS ₹3,210.00 (0.00%)."
        );
        assert_eq!(body(&[], at), "No new matches at 10:30 IST.");
    }
}
