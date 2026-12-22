//! The engine runner's rules (`flinttrade_engine.reconciliation_runner`):
//! when an account is due, what a persisted report must look like, and when
//! a mismatch is audited.
//!
//! The runner wakes every 30 seconds and reconciles each active
//! `(broker, account)` on first sight and then every
//! `reconcile_recommended_seconds` of its broker (300 when the broker gives
//! none). The next run is booked before the reconcile, so a broker that keeps
//! failing still waits its turn. Each report is appended to
//! `reconciliation/<broker>/<account>.jsonl`; a report that is not clean is
//! audited as `RECONCILIATION_MISMATCH` once per distinct content (its
//! fingerprint is remembered in `<account>.mismatch.json`, across restarts),
//! and a clean report forgets the fingerprint. Nothing here pauses trading,
//! marks orders or repairs a position: reconciliation only reports.
//!
//! The files, the lock, the audit log and the clock stay with the caller;
//! these are the decisions.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

use super::py::{dumps, is_int};
use super::report::isoformat;
use crate::brokers::reads::pyvalue::py_strip;
use crate::safety::gate::canonical::hex;

/// The audit event a report that is not clean raises.
pub const MISMATCH_EVENT: &str = "RECONCILIATION_MISMATCH";

/// The cadence, in seconds, for a broker that recommends none.
pub const DEFAULT_INTERVAL_SECONDS: u32 = 300;

/// How often, in seconds, the runner wakes to see who is due.
pub const DEFAULT_POLL_SECONDS: u32 = 30;

/// A broker's cadence: its recommended seconds read as Python's `int()`
/// reads them (a float truncated, text that is a whole number), or
/// `default_seconds` when that is missing, unreadable or not positive.
#[must_use]
pub fn interval_seconds(recommended: Option<&Value>, default_seconds: u32) -> f64 {
    let seconds = recommended.and_then(py_int).unwrap_or(0);
    if seconds > 0 {
        seconds as f64
    } else {
        f64::from(default_seconds)
    }
}

/// Python's `int(value)`; `None` where it raises.
fn py_int(value: &Value) -> Option<i128> {
    match value {
        Value::Bool(flag) => Some(i128::from(*flag)),
        Value::Number(number) => number
            .as_i64()
            .map(i128::from)
            .or_else(|| number.as_u64().map(i128::from))
            .or_else(|| {
                let f = number.as_f64()?;
                // `as` truncates toward zero, as `int()` does.
                f.is_finite().then_some(f.trunc() as i128)
            }),
        Value::String(text) => crate::schedule::pytext::parse_int(text),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

/// When each `(broker, account)` is next due, in the caller's monotonic
/// seconds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Schedule {
    next_due: BTreeMap<(String, String), f64>,
}

impl Schedule {
    /// An empty schedule: every account is due on first sight.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether `(broker, account)` runs now. When it does, its next run is
    /// booked `interval` seconds on, before the reconcile itself, so a run
    /// that fails still waits its turn. `force` runs it whatever is booked.
    pub fn take_due(
        &mut self,
        broker: &str,
        account: &str,
        now: f64,
        interval: f64,
        force: bool,
    ) -> bool {
        let key = (broker.to_owned(), account.to_owned());
        if !force && self.next_due.get(&key).is_some_and(|due| now < *due) {
            return false;
        }
        self.next_due.insert(key, now + interval);
        true
    }

    /// Every booked run, by broker and account.
    pub fn booked(&self) -> impl Iterator<Item = (&str, &str, f64)> {
        self.next_due
            .iter()
            .map(|((broker, account), due)| (broker.as_str(), account.as_str(), *due))
    }
}

/// The broker id the runner keys an adapter by: its `broker_id` lower-cased,
/// `unknown` when it has none.
#[must_use]
pub fn broker_key(broker_id: &str) -> String {
    if broker_id.is_empty() {
        "unknown".to_owned()
    } else {
        broker_id.to_lowercase()
    }
}

/// A selector the operator's manual run was given that is not exactly
/// `broker:account`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BadSelector;

/// The exact `broker:account` allow list of a manual run: each trimmed, the
/// broker lower-cased.
///
/// # Errors
///
/// [`BadSelector`] when one has no `:`, an empty side, or a second `:` in
/// the account.
pub fn selector_filter<'a>(
    selectors: impl IntoIterator<Item = &'a str>,
) -> Result<BTreeSet<String>, BadSelector> {
    let mut canonical = BTreeSet::new();
    for selector in selectors {
        let raw = py_strip(selector);
        let Some((broker, account)) = raw.split_once(':') else {
            return Err(BadSelector);
        };
        let (broker, account) = (py_strip(broker), py_strip(account));
        if broker.is_empty() || account.is_empty() || account.contains(':') {
            return Err(BadSelector);
        }
        canonical.insert(format!("{}:{account}", broker.to_lowercase()));
    }
    Ok(canonical)
}

/// One path component for a broker or account id: characters other than
/// letters, digits, `.`, `_` and `-` become `_`; an id that changed gets
/// `--` and the first ten hex digits of its SHA-256; an empty id, or one of
/// only dots, underscores and dashes, becomes `fallback`. So no id can climb
/// out of the `reconciliation` folder.
#[must_use]
pub fn safe_component(raw: &str, fallback: &str) -> String {
    let text = py_strip(raw);
    if text.is_empty() {
        return fallback.to_owned();
    }
    let mut cleaned: String = text
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.chars().all(|c| matches!(c, '.' | '_' | '-')) {
        cleaned = fallback.to_owned();
    }
    if cleaned == text {
        return cleaned;
    }
    let digest = hex(&Sha256::digest(text.as_bytes()));
    format!("{cleaned}--{}", &digest[..10])
}

/// The first ten hex digits of the account's SHA-256: what logs name an
/// account by, never the account itself.
#[must_use]
pub fn account_ref(account_id: &str) -> String {
    hex(&Sha256::digest(account_id.as_bytes()))[..10].to_owned()
}

/// Where the runner keeps one account's history and mismatch memory, under
/// the workspace: `reconciliation/<broker>/<account>` (add `.jsonl` or
/// `.mismatch.json`).
#[must_use]
pub fn history_stem(adapter_id: &str, account_id: &str) -> String {
    format!(
        "reconciliation/{}/{}",
        safe_component(adapter_id, "unknown"),
        safe_component(account_id, "default")
    )
}

/// The payload the runner records when the reconcile itself failed: no diffs
/// (there is nothing to diff against), critical, with the failure's class
/// name as the error.
#[must_use]
pub fn error_payload(
    adapter_id: &str,
    account_id: &str,
    generated_at: OffsetDateTime,
    error: &str,
) -> Value {
    json!({
        "adapter_id": adapter_id,
        "account_id": account_id,
        "generated_at": isoformat(generated_at),
        "orders_diff": [],
        "positions_diff": [],
        "holdings_diff": [],
        "error": error,
        "clean": false,
        "severity": "critical",
        "severity_counts": {"info": 0, "warning": 0, "critical": 0},
    })
}

const SEVERITIES: [&str; 3] = ["info", "warning", "critical"];

fn rank(severity: &str) -> usize {
    SEVERITIES.iter().position(|s| *s == severity).unwrap_or(0)
}

struct DiffShape {
    field: &'static str,
    fields: &'static [&'static str],
    numeric: &'static [&'static str],
    severities: &'static [(&'static str, &'static str)],
}

const ORDER_SHAPE: DiffShape = DiffShape {
    field: "orders_diff",
    fields: &[
        "order_id",
        "symbol",
        "discrepancy",
        "severity",
        "flinttrade_status",
        "broker_status",
        "detail",
    ],
    numeric: &[],
    severities: &[
        ("exists_only_on_broker", "warning"),
        ("exists_only_in_flinttrade", "critical"),
        ("status_mismatch", "warning"),
        ("qty_mismatch", "warning"),
    ],
};

const POSITION_SHAPE: DiffShape = DiffShape {
    field: "positions_diff",
    fields: &[
        "symbol",
        "exchange",
        "product",
        "flinttrade_qty",
        "broker_qty",
        "discrepancy",
        "severity",
    ],
    numeric: &["flinttrade_qty", "broker_qty"],
    severities: &[
        ("exists_only_on_broker", "critical"),
        ("exists_only_in_flinttrade", "critical"),
        ("qty_mismatch", "critical"),
    ],
};

const HOLDING_SHAPE: DiffShape = DiffShape {
    field: "holdings_diff",
    fields: &[
        "symbol",
        "exchange",
        "flinttrade_qty",
        "broker_qty",
        "discrepancy",
        "severity",
    ],
    numeric: &["flinttrade_qty", "broker_qty"],
    severities: &[
        ("exists_only_on_broker", "warning"),
        ("exists_only_in_flinttrade", "warning"),
        ("qty_mismatch", "warning"),
    ],
};

fn diff_rows(payload: &Map<String, Value>, shape: &DiffShape) -> Option<Vec<Value>> {
    let Value::Array(rows) = payload.get(shape.field)? else {
        return None;
    };
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let Value::Object(row) = row else {
            return None;
        };
        let mut kept = Map::new();
        for field in shape.fields {
            let value = row.get(*field)?;
            if shape.numeric.contains(field) {
                // `type(number) in (int, float)` and finite: never a bool.
                if !value.is_number() || value.as_f64().is_some_and(|f| !f.is_finite()) {
                    return None;
                }
            } else if !value.is_string() {
                return None;
            }
            kept.insert((*field).to_owned(), value.clone());
        }
        let discrepancy = row.get("discrepancy").and_then(Value::as_str)?;
        let expected = shape
            .severities
            .iter()
            .find(|(d, _)| *d == discrepancy)
            .map(|(_, s)| *s)?;
        if row.get("severity").and_then(Value::as_str) != Some(expected) {
            return None;
        }
        out.push(Value::Object(kept));
    }
    Some(out)
}

/// The runner's check of a report payload before it is persisted or read
/// back from history (`_normalise_report_payload`): the canonical payload,
/// or `None` when it is malformed.
///
/// The identity must be non-empty text (the adapter id is trimmed and
/// lower-cased, the account and time trimmed); every diff row must carry
/// exactly its fields with the severity its discrepancy has; the severity
/// counts must be the diffs' own; an error report must be critical, not
/// clean and without diffs; a report with diffs must carry its worst
/// severity and not be clean; and a report without either must be clean
/// with no severity. Other keys are dropped.
#[must_use]
pub fn normalise_payload(payload: &Value) -> Option<Value> {
    let Value::Object(payload) = payload else {
        return None;
    };
    let identity = |key: &str| payload.get(key).and_then(Value::as_str);
    let adapter_id = py_strip(identity("adapter_id")?).to_lowercase();
    let account_id = py_strip(identity("account_id")?).to_owned();
    let generated_at = py_strip(identity("generated_at")?).to_owned();
    if adapter_id.is_empty() || account_id.is_empty() || generated_at.is_empty() {
        return None;
    }
    let orders = diff_rows(payload, &ORDER_SHAPE)?;
    let positions = diff_rows(payload, &POSITION_SHAPE)?;
    let holdings = diff_rows(payload, &HOLDING_SHAPE)?;

    let Value::Object(raw_counts) = payload.get("severity_counts")? else {
        return None;
    };
    if raw_counts.len() != SEVERITIES.len() {
        return None;
    }
    let mut counts = [0_u64; 3];
    for (slot, name) in counts.iter_mut().zip(SEVERITIES) {
        let value = raw_counts.get(name)?;
        if !is_int(value) {
            return None;
        }
        *slot = value.as_u64()?;
    }

    let clean = payload.get("clean")?.as_bool()?;
    let error = payload.get("error")?.as_str()?;
    let severity = payload.get("severity")?.as_str()?;

    let all: Vec<&Value> = orders.iter().chain(&positions).chain(&holdings).collect();
    let mut actual = [0_u64; 3];
    for row in &all {
        let s = row.get("severity").and_then(Value::as_str).unwrap_or("");
        actual[rank(s)] += 1;
    }
    if counts != actual {
        return None;
    }
    if !error.is_empty() {
        if clean || !all.is_empty() || severity != "critical" {
            return None;
        }
    } else if !all.is_empty() {
        let highest = all
            .iter()
            .map(|row| row.get("severity").and_then(Value::as_str).unwrap_or(""))
            .max_by_key(|s| rank(s))
            .unwrap_or("");
        if clean || severity != highest {
            return None;
        }
    } else if !clean || !severity.is_empty() {
        return None;
    }
    Some(json!({
        "adapter_id": adapter_id,
        "account_id": account_id,
        "generated_at": generated_at,
        "orders_diff": orders,
        "positions_diff": positions,
        "holdings_diff": holdings,
        "error": error,
        "clean": clean,
        "severity": severity,
        "severity_counts": {"info": counts[0], "warning": counts[1], "critical": counts[2]},
    }))
}

/// Whether a report the adapter returned answers for the account the runner
/// asked about; one that does not is recorded as a failed reconcile.
#[must_use]
pub fn identity_matches(
    report_adapter: &str,
    report_account: &str,
    broker: &str,
    account: &str,
) -> bool {
    report_adapter == broker && report_account == account
}

/// The SHA-256 (lower-case hex) the runner remembers a mismatch by: the
/// payload without its time, as `json.dumps` with sorted keys and ASCII
/// escapes writes it. The same mismatch seen again gives the same
/// fingerprint.
#[must_use]
pub fn mismatch_fingerprint(payload: &Value) -> String {
    let mut stable = payload.clone();
    if let Value::Object(map) = &mut stable {
        map.remove("generated_at");
    }
    hex(&Sha256::digest(dumps(&stable, true).as_bytes()))
}

/// The SHA-256 (lower-case hex) of the whole payload that the audit event
/// carries, as `json.dumps` with sorted keys and text as it stands writes it.
#[must_use]
pub fn report_sha256(payload: &Value) -> String {
    hex(&Sha256::digest(dumps(payload, false).as_bytes()))
}

/// The `RECONCILIATION_MISMATCH` audit event's fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MismatchEvent {
    /// The broker.
    pub adapter_id: String,
    /// The account.
    pub account_id: String,
    /// The report's severity.
    pub severity: String,
    /// [`report_sha256`] of the payload.
    pub report_sha256: String,
    /// How many order diffs.
    pub orders_diffs: usize,
    /// How many position diffs.
    pub positions_diffs: usize,
    /// How many holding diffs.
    pub holdings_diffs: usize,
    /// Diffs per severity: info, warning, critical.
    pub severity_counts: [u64; 3],
    /// The report's error, if any.
    pub error: String,
}

/// What the runner does with the mismatch memory after a report is persisted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MismatchStep {
    /// The report is clean: forget any remembered fingerprint.
    Forget,
    /// The same mismatch was already audited: nothing to do.
    AlreadyAudited,
    /// Audit this event, and once the audit log has taken it, remember the
    /// fingerprint (a failed audit remembers nothing, so it is tried again).
    Audit {
        /// The event to log.
        event: MismatchEvent,
        /// The fingerprint to remember afterwards.
        fingerprint: String,
    },
}

/// The mismatch decision for one persisted payload, given the fingerprint
/// remembered for its account (empty when none, or unreadable).
#[must_use]
pub fn mismatch_step(payload: &Value, remembered: &str) -> MismatchStep {
    let field = |key: &str| payload.get(key);
    if field("clean").and_then(Value::as_bool).unwrap_or(false) {
        return MismatchStep::Forget;
    }
    let fingerprint = mismatch_fingerprint(payload);
    if fingerprint == remembered {
        return MismatchStep::AlreadyAudited;
    }
    let text = |key: &str| {
        field(key)
            .map(|v| match v {
                Value::String(s) => s.clone(),
                other => super::py::py_str(other),
            })
            .unwrap_or_default()
    };
    let count = |key: &str| field(key).and_then(Value::as_array).map_or(0, Vec::len);
    let counts = field("severity_counts");
    let level = |name: &str| {
        counts
            .and_then(|c| c.get(name))
            .and_then(Value::as_u64)
            .unwrap_or(0)
    };
    MismatchStep::Audit {
        event: MismatchEvent {
            adapter_id: text("adapter_id"),
            account_id: text("account_id"),
            severity: text("severity"),
            report_sha256: report_sha256(payload),
            orders_diffs: count("orders_diff"),
            positions_diffs: count("positions_diff"),
            holdings_diffs: count("holdings_diff"),
            severity_counts: [level("info"), level("warning"), level("critical")],
            error: text("error"),
        },
        fingerprint,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedule_books_before_running() {
        let mut schedule = Schedule::new();
        assert!(schedule.take_due("upstox", "A1", 0.0, 60.0, false));
        assert!(!schedule.take_due("upstox", "A1", 59.9, 60.0, false));
        assert!(schedule.take_due("upstox", "A1", 59.9, 60.0, true));
        assert!(!schedule.take_due("upstox", "A1", 60.0, 60.0, false));
        assert!(schedule.take_due("upstox", "A1", 119.9, 60.0, false));
    }

    #[test]
    fn components_never_climb_out() {
        assert_eq!(
            safe_component("..", "unknown").split("--").next(),
            Some("unknown")
        );
        assert_eq!(safe_component("upstox", "unknown"), "upstox");
        assert_eq!(safe_component("", "default"), "default");
        assert!(safe_component("a/b", "x").starts_with("a_b--"));
    }
}
