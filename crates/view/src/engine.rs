//! The engine's local HTTP API, as a client reads it until the app is one
//! process.
//!
//! Until Phase 10 the engine is Flask behind the temporary Rust host on
//! `127.0.0.1:5100`. The desk reads it over that loopback HTTP API with the
//! same session the React terminal uses; the web client will reuse these
//! shapes through the gateway. Every type here is what a route answers,
//! field for field, recorded from the real handlers in
//! `crates/view/tests/vectors/engine/` by
//! `scripts/record_view_vectors/engine_routes.py`.
//!
//! The answers are read, never trusted: every field the engine may leave
//! out is optional, an unknown status reads as [`Condition::Unknown`], and
//! fields this crate does not know are ignored. Measurements (gigabytes,
//! percentages, milliseconds) are `f64`, as the engine sends them. The one
//! place money arrives as a float is the trade journal ([`JournalFill`]):
//! each amount is read exactly into a decimal before any sum, through
//! [`flinttrade_core::journal::review::Fill::read`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The routes a client reads, as paths on the engine's address.
pub mod route {
    /// Process liveness; public, and answers nothing about the account.
    pub const ALIVE: &str = "/healthz";
    /// Whether an account is set up, locked out, and uses an authenticator;
    /// public, read before a session exists.
    pub const AUTH_STATUS: &str = "/v1/auth/status";
    /// Signing in with the account password (and authenticator code): mints
    /// the session. The same route the React terminal signs in with.
    pub const SIGN_IN: &str = "/v1/auth/login";
    /// Retires the presented session at once.
    pub const SIGN_OUT: &str = "/v1/auth/logout";
    /// The engine's health: brokers, storage, and the host's disk, memory,
    /// processor, graphics card and network. Needs a session. Answers 503
    /// with the same body when anything is degraded.
    pub const HEALTH: &str = "/api/v1/health";
    /// Order latency by broker. Needs a session.
    pub const LATENCY: &str = "/api/v1/latency/stats";
    /// The newest ten entries of the operator's action log: sign-ins, mode
    /// changes, the kill switch. Needs a session with `admin.audit.read`.
    pub const ACTION_LOG: &str = "/v1/audit/log?per_page=10";
    /// The newest ten events of today's order and safety audit (IST). Needs a
    /// session with `admin.audit.read`.
    pub const ORDER_AUDIT: &str = "/v1/audit/events?limit=10";
    /// The fills the engine journalled over a range of IST days, oldest
    /// first, at most [`JOURNAL_LIMIT`]. Needs a session. See
    /// [`journal_fills`] for the query.
    pub const JOURNAL_FILLS: &str = "/api/v1/trades/journal";
    /// The most fills one read returns: the route's own cap.
    pub const JOURNAL_LIMIT: u32 = 1000;
    /// One IST day's note, read with GET and saved with PUT (`{"content":
    /// ...}`; empty content removes it). Needs a session. The note is the
    /// only thing a client writes through these routes, and it is not an
    /// order. See [`journal_note`].
    pub const JOURNAL_NOTE: &str = "/api/v1/journal/notes/";

    /// [`JOURNAL_FILLS`] for the IST days `start` to `end`, both included,
    /// for one strategy when given, at most [`JOURNAL_LIMIT`] fills.
    #[must_use]
    pub fn journal_fills(start: time::Date, end: time::Date, strategy: Option<&str>) -> String {
        let mut path = format!(
            "{JOURNAL_FILLS}?start_date={}&end_date={}&limit={JOURNAL_LIMIT}",
            iso_date(start),
            iso_date(end)
        );
        if let Some(strategy) = strategy.map(str::trim).filter(|s| !s.is_empty()) {
            path.push_str("&strategy=");
            path.push_str(&query_text(strategy));
        }
        path
    }

    /// [`JOURNAL_NOTE`] for one IST day.
    #[must_use]
    pub fn journal_note(day: time::Date) -> String {
        format!("{JOURNAL_NOTE}{}", iso_date(day))
    }

    /// `2026-12-16`.
    #[must_use]
    pub fn iso_date(day: time::Date) -> String {
        format!(
            "{:04}-{:02}-{:02}",
            day.year(),
            u8::from(day.month()),
            day.day()
        )
    }

    /// Text for a query value: unreserved characters as they are, every
    /// other byte as `%XX`.
    #[must_use]
    pub fn query_text(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for byte in text.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                out.push(char::from(byte));
            } else {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
        out
    }
}

/// A successful answer: `{"status": "success", "data": ...}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Answer<T> {
    /// `success`.
    pub status: String,
    /// What was asked for.
    pub data: T,
}

/// A refusal: `{"status": "error", "message": "..."}`. The message is the
/// engine's own English, kept for the log; a client words the refusal from
/// the HTTP status, not from this text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refusal {
    /// `error`.
    pub status: String,
    /// The engine's message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// A stable code, on the few refusals that carry one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

/// [`route::ALIVE`]'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alive {
    /// `ok` while the process answers.
    pub status: String,
}

/// [`route::AUTH_STATUS`]'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthStatus {
    /// Whether an operator account exists.
    pub is_setup: bool,
    /// Whether sign-in is locked after too many wrong passwords.
    pub is_locked: bool,
    /// Whether the account has a PIN.
    pub has_pin: bool,
    /// Whether sign-in also needs an authenticator code.
    #[serde(default)]
    pub totp_enabled: bool,
    /// Whether the credential vault is open on this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault_open: Option<bool>,
    /// Whether first-run setup was finished.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup_finished: Option<bool>,
    /// Whether the vault was already secured when the account was made.
    #[serde(default)]
    pub vault_presecured: Option<bool>,
    /// Why start-up is paused, when it is.
    #[serde(default)]
    pub migration_blocked: Option<String>,
}

/// [`route::SIGN_IN`]'s answer. The session is a bearer credential: a
/// client keeps it in memory only, wipes it when done, and never writes it
/// to a file or a log. `Debug` leaves it out.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedIn {
    /// The session, sent back as `Authorization: Bearer ...`.
    pub token: String,
    /// The account's name.
    #[serde(default)]
    pub username: Option<String>,
    /// When the session ends (RFC 3339): the next 08:00 IST.
    pub expires_at: String,
    /// The mode the session starts in.
    pub mode: String,
}

impl std::fmt::Debug for SignedIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignedIn")
            .field("username", &self.username)
            .field("expires_at", &self.expires_at)
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

/// How a part of the engine is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Condition {
    /// Working.
    Ok,
    /// Working with a fault, or partly measured.
    Degraded,
    /// Not working.
    Error,
    /// Not measured or not reported.
    Unavailable,
    /// A status this client does not know.
    #[default]
    #[serde(other)]
    Unknown,
}

/// Whose figure a reading is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// The computer the engine runs on.
    Host,
    /// The engine's own process.
    Process,
    /// Example figures, never this computer's.
    Sample,
    /// Not measured.
    Unavailable,
    /// A scope this client does not know.
    #[serde(other)]
    Other,
}

/// [`route::HEALTH`]'s answer (a bare document, not an [`Answer`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Health {
    /// The roll-up of brokers, storage, disk and memory. The processor,
    /// graphics card and network never change it.
    pub status: Condition,
    /// When it was read, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<f64>,
    /// Which part of the engine read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vantage: Option<String>,
    /// The broker sessions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broker: Option<BrokerReading>,
    /// The DuckDB stores.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duckdb: Option<StoreReading>,
    /// The data folder's disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<DiskReading>,
    /// The host's memory, with the engine's own beside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<MemoryReading>,
    /// The host's processor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<CpuReading>,
    /// The host's graphics card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<GpuReading>,
    /// The host's network counters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<NetworkReading>,
}

/// The broker sessions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrokerReading {
    /// How they are doing.
    pub status: Condition,
    /// Sessions signed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connected: Option<u32>,
    /// Sessions not signed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disconnected: Option<u32>,
    /// Every session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u32>,
    /// Each account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accounts: Option<Vec<BrokerAccount>>,
    /// Why it is not reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Why the check failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// One broker account's session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrokerAccount {
    /// The account's id in FlintTrade.
    pub account_id: String,
    /// Whether it is signed in.
    pub connected: bool,
}

/// The DuckDB stores. The file list (with paths) is not read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreReading {
    /// How they are doing.
    pub status: Condition,
    /// Files checked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<u32>,
    /// Files that opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readable: Option<u32>,
    /// Files that did not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unreadable: Option<u32>,
    /// Why it is not reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// The data folder's disk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiskReading {
    /// How full it is.
    pub status: Condition,
    /// Whose figure it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    /// Size, GB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_gb: Option<f64>,
    /// Used, GB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_gb: Option<f64>,
    /// Free, GB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_gb: Option<f64>,
    /// Used, percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_pct: Option<f64>,
    /// Used, percent (the older name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent_used: Option<f64>,
    /// Why it is not measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Why the check failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// The host's memory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryReading {
    /// How full it is.
    pub status: Condition,
    /// Whose figure it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    /// Used, MB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_mb: Option<f64>,
    /// Size, MB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_mb: Option<f64>,
    /// Used, percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_pct: Option<f64>,
    /// The engine's own process.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process: Option<ProcessMemory>,
    /// Why it is not measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// The engine's own memory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProcessMemory {
    /// `process`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    /// Resident, MB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rss_mb: Option<f64>,
    /// Virtual, MB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vms_mb: Option<f64>,
    /// Share of the host's memory, percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<f64>,
}

/// The host's processor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CpuReading {
    /// How busy it is.
    pub status: Condition,
    /// Whose figure it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    /// Busy, percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_pct: Option<f64>,
    /// Logical cores.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cores: Option<u32>,
    /// Why it is not measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// The host's graphics card, when one reports.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuReading {
    /// How full its memory is.
    pub status: Condition,
    /// Whose figure it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    /// Its name, or how many there are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// How many cards are summed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    /// Memory used, MB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_mb: Option<f64>,
    /// Memory, MB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_mb: Option<f64>,
    /// Busiest card, percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_pct: Option<f64>,
    /// Why it is not measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// The host's network counters since it started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkReading {
    /// `ok` when read.
    pub status: Condition,
    /// Whose figure it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    /// Bytes sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes_sent: Option<u64>,
    /// Bytes received.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes_recv: Option<u64>,
    /// Why it is not measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// [`route::LATENCY`]'s data: each broker's order round trips since the
/// engine started, by the broker's name.
pub type Latency = BTreeMap<String, BrokerLatency>;

/// One broker's order round trips.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrokerLatency {
    /// Orders timed.
    pub count: u64,
    /// Mean, milliseconds.
    pub avg_ms: f64,
    /// Median, milliseconds.
    pub p50_ms: f64,
    /// 95th percentile, milliseconds.
    pub p95_ms: f64,
    /// 99th percentile, milliseconds.
    pub p99_ms: f64,
}

/// [`route::ACTION_LOG`]'s data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionLogPage {
    /// Newest first.
    pub entries: Vec<ActionEntry>,
    /// Entries in the log.
    pub total: u64,
    /// This page, from 1.
    pub page: u32,
    /// Entries a page.
    pub per_page: u32,
    /// Pages.
    pub pages: u32,
}

/// One action the operator or the engine took.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionEntry {
    /// The entry's id.
    pub log_id: String,
    /// When, as Flask writes a time: `Wed, 16 Dec 2026 05:00:08 GMT`.
    pub timestamp: String,
    /// A dotted code, such as `auth.login`.
    pub action: String,
    /// Who: the account's name, or `system`.
    pub user: String,
    /// Where from, when known.
    #[serde(default)]
    pub ip: Option<String>,
    /// What else was recorded, as the engine wrote it.
    #[serde(default)]
    pub details: serde_json::Value,
}

/// [`route::ORDER_AUDIT`]'s data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditDay {
    /// Newest first.
    pub logs: Vec<AuditEvent>,
    /// Events that day.
    pub total: u64,
}

/// One event of the order and safety audit, from its hash-chained log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditEvent {
    /// When, RFC 3339 in IST.
    pub timestamp: String,
    /// What happened, such as `ORDER_PLACED` or `SAFETY_CHECK`.
    pub event_type: String,
    /// The strategy, or `manual`.
    #[serde(default)]
    pub strategy: String,
    /// The symbol as the exchange writes it.
    #[serde(default)]
    pub symbol: String,
    /// The exchange segment.
    #[serde(default)]
    pub exchange: String,
    /// BUY or SELL, on an order.
    #[serde(default)]
    pub action: String,
    /// Units, on an order; 0 otherwise.
    #[serde(default)]
    pub quantity: f64,
    /// Price, on an order; 0 otherwise.
    #[serde(default)]
    pub price: f64,
    /// The safety layer, on a check.
    #[serde(default)]
    pub layer: String,
    /// ALLOW or BLOCK, on a check.
    #[serde(default)]
    pub verdict: String,
    /// Why, when given.
    #[serde(default)]
    pub reason: String,
}

/// [`route::JOURNAL_FILLS`]'s data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JournalPage {
    /// The fills, oldest first, cut to the limit asked for.
    pub trades: Vec<JournalFill>,
    /// How many fills the range holds before the cut.
    pub total: u64,
}

/// One fill the engine journalled. Amounts are floats on the wire; the
/// review reads each exactly ([`flinttrade_core::journal::review::Fill`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JournalFill {
    /// When it filled: ISO 8601, UTC with no offset, as the trade store
    /// keeps it.
    pub timestamp: String,
    /// The broker's order id.
    #[serde(default)]
    pub orderid: Option<String>,
    /// The symbol as the exchange writes it.
    pub symbol: String,
    /// The exchange segment.
    pub exchange: String,
    /// BUY or SELL.
    pub action: String,
    /// Units.
    pub quantity: i64,
    /// The fill price.
    pub price: f64,
    /// The product (MIS, NRML, CNC).
    #[serde(default)]
    pub product: Option<String>,
    /// The strategy, `manual`, or `Restored from backup`.
    #[serde(default)]
    pub strategy: Option<String>,
    /// The entry price, on a closing leg.
    #[serde(default)]
    pub entry_price: Option<f64>,
    /// The exit price, on a closing leg.
    #[serde(default)]
    pub exit_price: Option<f64>,
    /// The realised P&L, on a closing leg.
    #[serde(default)]
    pub pnl: Option<f64>,
    /// Slippage, when measured.
    #[serde(default)]
    pub slippage: Option<f64>,
    /// Charges.
    #[serde(default)]
    pub fees: Option<f64>,
}

impl JournalFill {
    /// The fill as the review reads it.
    #[must_use]
    pub fn read(&self) -> flinttrade_core::journal::review::Fill {
        flinttrade_core::journal::review::Fill::read(
            &self.timestamp,
            self.orderid.as_deref(),
            &self.symbol,
            &self.exchange,
            &self.action,
            self.quantity,
            self.price,
            self.entry_price,
            self.exit_price,
            self.pnl,
            self.fees,
            self.strategy.as_deref(),
        )
    }
}

/// [`route::JOURNAL_NOTE`]'s data: one day's note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyNote {
    /// The IST day, `YYYY-MM-DD`.
    pub date: String,
    /// The note; empty when there is none.
    pub content: String,
    /// When it was last saved (RFC 3339); `None` when there is no note.
    #[serde(default)]
    pub updated_at: Option<String>,
}
