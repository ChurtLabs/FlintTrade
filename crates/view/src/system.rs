//! The System panel's view model: the engine's health, order latency by
//! broker and the audit log, in words.
//!
//! Built from the answers in [`crate::engine`]. Every figure goes through
//! [`crate::en_in`] and every time is shown in IST, whatever zone the engine
//! wrote it in. A part the engine did not measure reads "Not measured", never
//! zero.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use rust_decimal::prelude::FromPrimitive;
use serde_json::Value;
use time::OffsetDateTime;
use time::format_description::well_known::{Rfc2822, Rfc3339};
use time::macros::format_description;

use crate::en_in;
use crate::engine::{
    ActionEntry, ActionLogPage, AuditDay, AuditEvent, BrokerReading, Condition, CpuReading,
    DiskReading, GpuReading, Health, Latency, MemoryReading, NetworkReading, StoreReading,
};
use crate::words::system as w;

/// How a figure should look: plain, fine, worth a look, or wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tone {
    /// Nothing to say about it.
    #[default]
    Plain,
    /// Working.
    Good,
    /// Working with a fault, or slow.
    Warn,
    /// Not working, or refused.
    Bad,
}

impl Tone {
    /// The tone of an engine condition. Not measured is plain, not a fault.
    #[must_use]
    pub const fn of(condition: Condition) -> Self {
        match condition {
            Condition::Ok => Self::Good,
            Condition::Degraded => Self::Warn,
            Condition::Error => Self::Bad,
            Condition::Unavailable | Condition::Unknown => Self::Plain,
        }
    }
}

/// One line of the health list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// What it is.
    pub label: &'static str,
    /// The figure, in words.
    pub value: String,
    /// A second line under the figure, when there is one.
    pub detail: Option<String>,
    /// How the figure looks.
    pub tone: Tone,
}

impl Line {
    fn new(label: &'static str, value: String, tone: Tone) -> Self {
        Self {
            label,
            value,
            detail: None,
            tone,
        }
    }

    fn not_measured(label: &'static str) -> Self {
        Self::new(label, w::NOT_MEASURED.to_owned(), Tone::Plain)
    }
}

/// The engine's health, as the panel lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthView {
    /// The engine's own verdict, first.
    pub overall: Line,
    /// Brokers, storage, then the computer's disk, memory, processor,
    /// graphics card and network.
    pub lines: Vec<Line>,
    /// When the engine measured it, in IST.
    pub read_at: Option<String>,
}

/// The engine's word for a condition.
#[must_use]
pub const fn condition(value: Condition) -> &'static str {
    match value {
        Condition::Ok => w::HEALTHY,
        Condition::Degraded => w::DEGRADED,
        Condition::Error => w::FAULT,
        Condition::Unavailable => w::NOT_MEASURED,
        Condition::Unknown => w::UNKNOWN,
    }
}

/// The health list from [`crate::engine::route::HEALTH`]'s answer.
#[must_use]
pub fn health(value: &Health) -> HealthView {
    let overall = Line::new(
        w::OVERALL,
        condition(value.status).to_owned(),
        Tone::of(value.status),
    );
    let mut lines = vec![
        value
            .broker
            .as_ref()
            .map_or_else(|| Line::not_measured(w::BROKER_SESSIONS), brokers),
        value.duckdb.as_ref().map_or_else(
            || Line::new(w::STORAGE, w::NOT_CHECKED.to_owned(), Tone::Plain),
            storage,
        ),
        value
            .disk
            .as_ref()
            .map_or_else(|| Line::not_measured(w::DISK), disk),
    ];
    match &value.memory {
        Some(memory) => lines.extend(memory_lines(memory)),
        None => {
            lines.push(Line::not_measured(w::MEMORY));
            lines.push(Line::not_measured(w::ENGINE_MEMORY));
        }
    }
    lines.push(
        value
            .cpu
            .as_ref()
            .map_or_else(|| Line::not_measured(w::PROCESSOR), processor),
    );
    lines.push(
        value
            .gpu
            .as_ref()
            .map_or_else(|| Line::not_measured(w::GRAPHICS_MEMORY), graphics),
    );
    lines.push(
        value
            .network
            .as_ref()
            .map_or_else(|| Line::not_measured(w::NETWORK), network),
    );
    let read_at = value.observed_at.and_then(unix_seconds).map(moment_words);
    HealthView {
        overall,
        lines,
        read_at,
    }
}

fn brokers(value: &BrokerReading) -> Line {
    if value.status == Condition::Unavailable {
        return Line::not_measured(w::BROKER_SESSIONS);
    }
    let accounts = value.accounts.as_deref().unwrap_or_default();
    let total = value
        .total
        .unwrap_or_else(|| u32::try_from(accounts.len()).unwrap_or(u32::MAX));
    if total == 0 {
        return Line::new(w::BROKER_SESSIONS, w::NO_BROKERS.to_owned(), Tone::Plain);
    }
    let connected = value.connected.unwrap_or_else(|| {
        u32::try_from(accounts.iter().filter(|account| account.connected).count())
            .unwrap_or(u32::MAX)
    });
    let mut line = Line::new(
        w::BROKER_SESSIONS,
        format!(
            "{} {} {} {}",
            en_in::quantity(i64::from(connected)),
            w::OF,
            en_in::quantity(i64::from(total)),
            w::BROKERS_SIGNED_IN
        ),
        Tone::of(value.status),
    );
    let out: Vec<&str> = accounts
        .iter()
        .filter(|account| !account.connected)
        .map(|account| account.account_id.as_str())
        .collect();
    if !out.is_empty() {
        line.detail = Some(format!("{}: {}", w::NOT_SIGNED_IN, out.join(", ")));
    }
    line
}

fn storage(value: &StoreReading) -> Line {
    if value.status == Condition::Unavailable {
        return Line::new(w::STORAGE, w::NOT_CHECKED.to_owned(), Tone::Plain);
    }
    match (value.readable, value.checked) {
        (Some(readable), Some(checked)) => Line::new(
            w::STORAGE,
            format!(
                "{} {} {} {}",
                en_in::quantity(i64::from(readable)),
                w::OF,
                en_in::quantity(i64::from(checked)),
                w::STORES_OPEN
            ),
            Tone::of(value.status),
        ),
        _ => Line::new(
            w::STORAGE,
            condition(value.status).to_owned(),
            Tone::of(value.status),
        ),
    }
}

fn disk(value: &DiskReading) -> Line {
    let (Some(used), Some(total)) = (value.used_gb, value.total_gb) else {
        return measured_or_fault(w::DISK, value.status);
    };
    match used_of_total(used, total, value.used_pct.or(value.percent_used)) {
        Some(text) => Line::new(w::DISK, text, Tone::of(value.status)),
        None => Line::not_measured(w::DISK),
    }
}

fn memory_lines(value: &MemoryReading) -> [Line; 2] {
    let host = match (value.used_mb, value.total_mb) {
        (Some(used), Some(total)) => used_of_total(used / 1024.0, total / 1024.0, value.used_pct)
            .map_or_else(
                || Line::not_measured(w::MEMORY),
                |text| Line::new(w::MEMORY, text, Tone::of(value.status)),
            ),
        _ => measured_or_fault(w::MEMORY, value.status),
    };
    let own = value
        .process
        .as_ref()
        .and_then(|process| process.rss_mb)
        .and_then(|rss| figure(rss, 0))
        .map_or_else(
            || Line::not_measured(w::ENGINE_MEMORY),
            |rss| Line::new(w::ENGINE_MEMORY, format!("{rss} {}", w::MB), Tone::Plain),
        );
    [host, own]
}

fn processor(value: &CpuReading) -> Line {
    let used = value.used_pct.and_then(|pct| figure(pct, 1));
    let text = match (used, value.cores) {
        (Some(used), Some(cores)) => format!(
            "{used}% · {} {}",
            en_in::quantity(i64::from(cores)),
            w::CORES
        ),
        (Some(used), None) => format!("{used}%"),
        _ => return measured_or_fault(w::PROCESSOR, value.status),
    };
    Line::new(w::PROCESSOR, text, Tone::of(value.status))
}

fn graphics(value: &GpuReading) -> Line {
    let (Some(used), Some(total)) = (value.used_mb, value.total_mb) else {
        return measured_or_fault(w::GRAPHICS_MEMORY, value.status);
    };
    let Some(text) = used_of_total(used / 1024.0, total / 1024.0, value.used_pct) else {
        return Line::not_measured(w::GRAPHICS_MEMORY);
    };
    let mut line = Line::new(w::GRAPHICS_MEMORY, text, Tone::of(value.status));
    line.detail.clone_from(&value.name);
    line
}

fn network(value: &NetworkReading) -> Line {
    let (Some(sent), Some(received)) = (value.bytes_sent, value.bytes_recv) else {
        return measured_or_fault(w::NETWORK, value.status);
    };
    let gigabytes = |bytes: u64| {
        // Byte counters stay far below 2^53, so the conversion is exact
        // enough for two decimals.
        #[allow(clippy::cast_precision_loss)]
        let value = bytes as f64 / 1_073_741_824.0;
        figure(value, 2).map(|text| format!("{text} {}", w::GB))
    };
    match (gigabytes(sent), gigabytes(received)) {
        (Some(sent), Some(received)) => Line::new(
            w::NETWORK,
            format!("{} {sent} · {} {received}", w::SENT, w::RECEIVED),
            Tone::Plain,
        ),
        _ => Line::not_measured(w::NETWORK),
    }
}

/// A fault the engine reported without figures reads as the fault; anything
/// else without figures was not measured.
fn measured_or_fault(label: &'static str, status: Condition) -> Line {
    match status {
        Condition::Error | Condition::Degraded => {
            Line::new(label, condition(status).to_owned(), Tone::of(status))
        }
        _ => Line::not_measured(label),
    }
}

/// `640.0 GB of 1,000.0 GB (64.0%)`, in gigabytes.
fn used_of_total(used: f64, total: f64, pct: Option<f64>) -> Option<String> {
    let used = figure(used, 1)?;
    let total = figure(total, 1)?;
    let mut text = format!("{used} {gb} {of} {total} {gb}", gb = w::GB, of = w::OF);
    if let Some(pct) = pct.and_then(|pct| figure(pct, 1)) {
        text.push_str(&format!(" ({pct}%)"));
    }
    Some(text)
}

/// A measurement with Indian grouping, or nothing when it is not a finite
/// number.
fn figure(value: f64, places: u32) -> Option<String> {
    if !value.is_finite() {
        return None;
    }
    Decimal::from_f64(value).map(|value| en_in::number(value, places))
}

/// One broker's order latency, as the panel's table shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatencyRow {
    /// The broker, as the engine names it.
    pub broker: String,
    /// Orders timed.
    pub orders: String,
    /// The mean, in milliseconds.
    pub average: String,
    /// The median.
    pub p50: String,
    /// The 95th percentile.
    pub p95: String,
    /// The 99th percentile.
    pub p99: String,
    /// Slow above 200 ms at p99, too slow above 500 ms; the same marks the
    /// React terminal used.
    pub tone: Tone,
}

/// Above this p99 an order route is worth a look.
pub const SLOW_MS: f64 = 200.0;
/// Above this p99 an order route is too slow.
pub const TOO_SLOW_MS: f64 = 500.0;

/// The latency table from [`crate::engine::route::LATENCY`]'s answer, by
/// broker name.
#[must_use]
pub fn latency(value: &Latency) -> Vec<LatencyRow> {
    let millis = |value: f64| {
        figure(value, 1).map_or_else(
            || w::NOT_MEASURED.to_owned(),
            |text| format!("{text} {}", w::MS),
        )
    };
    value
        .iter()
        .map(|(broker, stats)| LatencyRow {
            broker: broker.clone(),
            orders: en_in::quantity(i64::try_from(stats.count).unwrap_or(i64::MAX)),
            average: millis(stats.avg_ms),
            p50: millis(stats.p50_ms),
            p95: millis(stats.p95_ms),
            p99: millis(stats.p99_ms),
            tone: if stats.p99_ms > TOO_SLOW_MS {
                Tone::Bad
            } else if stats.p99_ms > SLOW_MS {
                Tone::Warn
            } else {
                Tone::Plain
            },
        })
        .collect()
}

/// One entry of the action log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionRow {
    /// When, in IST, to the second.
    pub time: String,
    /// What was done, in words.
    pub action: String,
    /// Who did it.
    pub by: String,
    /// What the engine noted with it.
    pub details: String,
    /// Refusals and the kill switch stand out.
    pub tone: Tone,
}

/// The action log from [`crate::engine::route::ACTION_LOG`]'s answer, newest
/// first as the engine sends it.
#[must_use]
pub fn actions(page: &ActionLogPage) -> Vec<ActionRow> {
    page.entries.iter().map(action_row).collect()
}

fn action_row(entry: &ActionEntry) -> ActionRow {
    let tone = match entry.action.as_str() {
        "auth.failed_login"
        | "auth.pin_failed"
        | "auth.totp_failed"
        | "auth.rate_limit_hit"
        | "order.rejected"
        | "strategy.errored"
        | "audit.chain_break"
        | "killswitch.engaged" => Tone::Bad,
        _ => Tone::Plain,
    };
    ActionRow {
        time: engine_time(&entry.timestamp).map_or_else(|| w::NO_TIME.to_owned(), moment_words),
        action: w::action(&entry.action).to_owned(),
        by: if entry.user == "system" {
            w::BY_ENGINE.to_owned()
        } else {
            entry.user.clone()
        },
        details: details(&entry.details),
        tone,
    }
}

/// The longest details line the panel shows.
pub const DETAILS_LIMIT: usize = 160;

/// The flat fields of a details object as `key: value · key: value`, nested
/// values left out, cut at [`DETAILS_LIMIT`] characters.
fn details(value: &Value) -> String {
    let Value::Object(fields) = value else {
        return String::new();
    };
    let parts: Vec<String> = fields
        .iter()
        .filter_map(|(key, value)| {
            let text = match value {
                Value::String(text) => text.clone(),
                Value::Number(number) => number.to_string(),
                Value::Bool(flag) => flag.to_string(),
                _ => return None,
            };
            Some(format!("{}: {text}", key.replace('_', " ")))
        })
        .collect();
    cut(&parts.join(" · "))
}

fn cut(text: &str) -> String {
    if text.chars().count() <= DETAILS_LIMIT {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(DETAILS_LIMIT - 1).collect();
    out.push('…');
    out
}

/// One event of today's order and safety audit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditRow {
    /// When, in IST, to the second.
    pub time: String,
    /// What happened, in words.
    pub event: String,
    /// The order, the check and its reason.
    pub details: String,
    /// Refused checks and the kill switch stand out.
    pub tone: Tone,
}

/// The audit rows from [`crate::engine::route::ORDER_AUDIT`]'s answer,
/// newest first as the engine sends them.
#[must_use]
pub fn audit(day: &AuditDay) -> Vec<AuditRow> {
    day.logs.iter().map(audit_row).collect()
}

fn audit_row(event: &AuditEvent) -> AuditRow {
    let mut parts: Vec<String> = Vec::new();
    let verdict = match event.verdict.as_str() {
        "ALLOW" => Some(w::PASSED),
        "BLOCK" => Some(w::REFUSED),
        _ => None,
    };
    if !event.layer.is_empty() {
        parts.push(match verdict {
            Some(verdict) => format!("{} {verdict}", event.layer),
            None => event.layer.clone(),
        });
    }
    if !event.symbol.is_empty() {
        let mut order = Vec::new();
        if !event.action.is_empty() {
            order.push(event.action.clone());
        }
        if event.quantity > 0.0
            && let Some(quantity) = figure(event.quantity, 0)
        {
            order.push(quantity);
        }
        order.push(event.symbol.clone());
        if event.price > 0.0
            && let Some(price) = Decimal::from_f64(event.price)
        {
            order.push(format!("{} {}", w::AT, en_in::rupees(price, 2)));
        }
        parts.push(order.join(" "));
    }
    if !event.reason.is_empty() {
        parts.push(event.reason.clone());
    }
    let tone = if event.verdict == "BLOCK" || event.event_type == "KILL_SWITCH_ACTIVATED" {
        Tone::Bad
    } else {
        Tone::Plain
    };
    AuditRow {
        time: engine_time(&event.timestamp).map_or_else(|| w::NO_TIME.to_owned(), moment_words),
        event: w::audit_event(&event.event_type).to_owned(),
        details: cut(&parts.join(" · ")),
        tone,
    }
}

/// A time as the engine writes it, in IST: RFC 3339 from the audit log
/// (`2026-12-16T10:30:16+05:30`), or the HTTP date Flask writes for a
/// datetime (`Wed, 16 Dec 2026 05:00:08 GMT`).
#[must_use]
pub fn engine_time(text: &str) -> Option<IstDateTime> {
    let http_date = format_description!(
        "[weekday repr:short], [day] [month repr:short] [year] [hour]:[minute]:[second] GMT"
    );
    OffsetDateTime::parse(text, &Rfc3339)
        .or_else(|_| OffsetDateTime::parse(text, &Rfc2822))
        .ok()
        .or_else(|| {
            time::PrimitiveDateTime::parse(text, http_date)
                .ok()
                .map(time::PrimitiveDateTime::assume_utc)
        })
        .map(IstDateTime::from_offset)
}

/// Seconds since the Unix epoch, as the engine's health stamps itself.
fn unix_seconds(seconds: f64) -> Option<IstDateTime> {
    if !seconds.is_finite() {
        return None;
    }
    let millis = Decimal::from_f64(seconds * 1000.0)?.round();
    IstDateTime::from_unix_millis(i64::try_from(millis).ok()?)
}

/// `16 Dec 2026, 10:30:08 IST`.
#[must_use]
pub fn moment_words(moment: IstDateTime) -> String {
    format!(
        "{}, {} IST",
        en_in::date(moment.date()),
        en_in::time(moment.time())
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conditions_read_as_words_and_tones() {
        assert_eq!(condition(Condition::Ok), w::HEALTHY);
        assert_eq!(condition(Condition::Degraded), w::DEGRADED);
        assert_eq!(condition(Condition::Error), w::FAULT);
        assert_eq!(condition(Condition::Unavailable), w::NOT_MEASURED);
        assert_eq!(condition(Condition::Unknown), w::UNKNOWN);
        assert_eq!(Tone::of(Condition::Ok), Tone::Good);
        assert_eq!(Tone::of(Condition::Unavailable), Tone::Plain);
    }

    #[test]
    fn both_time_shapes_read_in_ist() {
        let rfc3339 = engine_time("2026-12-16T10:30:16+05:30").map(moment_words);
        assert_eq!(rfc3339.as_deref(), Some("16 Dec 2026, 10:30:16 IST"));
        let http = engine_time("Wed, 16 Dec 2026 05:00:08 GMT").map(moment_words);
        assert_eq!(http.as_deref(), Some("16 Dec 2026, 10:30:08 IST"));
        let utc = engine_time("2026-12-17T02:30:00+00:00").map(moment_words);
        assert_eq!(utc.as_deref(), Some("17 Dec 2026, 08:00:00 IST"));
        assert_eq!(engine_time("yesterday"), None);
        assert_eq!(engine_time(""), None);
    }

    #[test]
    fn unix_stamps_read_in_ist() {
        let moment = unix_seconds(1_797_399_000.0).map(moment_words);
        assert_eq!(moment.as_deref(), Some("16 Dec 2026, 11:00:00 IST"));
        assert_eq!(unix_seconds(f64::NAN), None);
    }

    #[test]
    fn figures_never_show_nan_or_infinity() {
        assert_eq!(figure(f64::NAN, 1), None);
        assert_eq!(figure(f64::INFINITY, 1), None);
        assert_eq!(figure(123_456.78, 1).as_deref(), Some("1,23,456.8"));
        assert_eq!(used_of_total(f64::NAN, 10.0, None), None);
    }

    #[test]
    fn long_details_are_cut() {
        let long = "x".repeat(DETAILS_LIMIT + 20);
        let text = cut(&long);
        assert_eq!(text.chars().count(), DETAILS_LIMIT);
        assert!(text.ends_with('…'));
        assert_eq!(details(&Value::Null), "");
        let nested = serde_json::json!({"a": {"b": 1}, "c": [1], "d": "e"});
        assert_eq!(details(&nested), "d: e");
    }
}
