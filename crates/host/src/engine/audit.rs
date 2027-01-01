//! The kill switch's durable audit: each change is a record in the
//! hash-chained audit log the Python engine keeps too
//! ([`flinttrade_store::audit_chain`]), on the disk before the change is
//! answered.
//!
//! One press latches two switches while the Python engine owns the emergency
//! writes: its own, which it records as `KILL_SWITCH_ACTIVATED` and
//! `KILL_SWITCH_RESET`, and this host's. So the log counts one press once,
//! the host's record is then `KILL_SWITCH_LATCHED` or
//! `KILL_SWITCH_UNLATCHED`; when the Python engine did not record the
//! change, the host's record takes the usual name.
//!
//! A record names when the switch was pressed (IST), the signed-in subject,
//! the reason, whether it stops new
//! orders or closes everything, how the emergency writes ended and whether a reset was
//! confirmed with open exposure. It never holds a token, a token id or a
//! broker credential.
//!
//! [`AuditedOrders`] records every Live order, change and cancel that may
//! have reached the broker, whatever it answered. The record is written off
//! the order's path, so a slow log never holds up the next order or the kill
//! switch; what is waiting is written before the app closes. Each is also kept
//! in `live_attempts.sqlite` from before the order goes until the log has it,
//! so that a crash in between loses nothing: the next start writes what was
//! left. An order that had no answer yet is then written as one whose outcome
//! is not known, whether or not it had left. An order never waits on that file
//! for longer than its lock does, and goes when it cannot be written.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IST;
use flinttrade_core::safety::emergency::DispatchResult;
use flinttrade_engine::Response;
use flinttrade_engine::kept::{KeptOrder, WithEntry};
use flinttrade_engine::kill::{AuditAction, AuditEntry, KillAudit};
use flinttrade_engine::live::{OpenOrder, OrderBody};
use flinttrade_engine::live_orders::{LiveOrders, LiveWrite, Settle};
use flinttrade_store::audit_chain::{AuditChain, AuditError};
use flinttrade_store::live_attempts::{LiveAttemptsDb, LiveAttemptsError};
use flinttrade_store::pyjson::Value;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// The reason a reset is recorded with, as the Python engine words it.
const RESET_REASON: &str = "Manual reset via API";

/// The audit log of one workspace.
#[derive(Debug, Clone)]
pub struct ChainAudit {
    workspace: PathBuf,
}

impl ChainAudit {
    /// The audit log of the workspace at `root`. Its folder is looked up for
    /// each record, as the settings can move it.
    #[must_use]
    pub fn new(root: &Path) -> Self {
        Self {
            workspace: root.to_path_buf(),
        }
    }
}

/// The record's event type.
#[must_use]
pub const fn event_type(entry: &AuditEntry) -> &'static str {
    match (entry.action, entry.recorded_by_owner) {
        (AuditAction::Activated, false) => "KILL_SWITCH_ACTIVATED",
        (AuditAction::Activated, true) => "KILL_SWITCH_LATCHED",
        (AuditAction::Reset, false) => "KILL_SWITCH_RESET",
        (AuditAction::Reset, true) => "KILL_SWITCH_UNLATCHED",
    }
}

fn fields(entry: &AuditEntry) -> Vec<(String, Value)> {
    let reason = match entry.action {
        AuditAction::Reset if entry.reason.is_empty() => RESET_REASON,
        _ => &entry.reason,
    };
    let at = entry
        .at
        .as_offset()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default();
    [
        ("reason", Value::Str(reason.to_owned())),
        ("actor_id", Value::Str(entry.actor_id.clone())),
        ("requested_at", Value::Str(at)),
        (
            "action",
            match entry.action {
                AuditAction::Activated if entry.closing => Value::Str("close".to_owned()),
                AuditAction::Activated => Value::Str("stop".to_owned()),
                AuditAction::Reset => Value::Null,
            },
        ),
        (
            "emergency_complete",
            entry.emergency_complete.map_or(Value::Null, Value::Bool),
        ),
        (
            "override_incomplete",
            Value::Bool(entry.override_incomplete),
        ),
        ("source", Value::Str("rust_host".to_owned())),
    ]
    .map(|(name, value)| (name.to_owned(), value))
    .into()
}

impl KillAudit for ChainAudit {
    fn record(&self, entry: &AuditEntry) -> bool {
        AuditChain::for_workspace(&self.workspace)
            .and_then(|chain| chain.append(event_type(entry), fields(entry)))
            .is_ok()
    }
}

/// The record of one close of a Live account at its daily loss limit: how it
/// ended, never an order number.
#[must_use]
pub fn loss_close(
    selector: &str,
    pnl: Decimal,
    limit: Decimal,
    result: &DispatchResult,
) -> (&'static str, Vec<(String, Value)>) {
    let (adapter, account) = selector.split_once(':').unwrap_or_default();
    let at = OffsetDateTime::now_utc().to_offset(IST);
    let text = |value: String| Value::Str(value);
    let fields = [
        ("adapter_id", text(adapter.to_owned())),
        ("account_id", text(account.to_owned())),
        ("day_profit", text(pnl.normalize().to_string())),
        ("limit", text(limit.normalize().to_string())),
        ("complete", Value::Bool(result.complete())),
        ("failures", text(result.failure_codes().join(","))),
        ("closed_at", text(at.format(&Rfc3339).unwrap_or_default())),
        ("source", text("rust_host".to_owned())),
    ];
    let fields = fields.map(|(name, value)| (name.to_owned(), value));
    ("DAILY_LOSS_CLOSE", fields.into())
}

/// Writes one record to `chain`, trying again while the log is busy. Whether
/// it is there.
pub fn keep_one(
    chain: &dyn Fn() -> Result<AuditChain, AuditError>,
    (event, fields): (&str, Vec<(String, Value)>),
) -> bool {
    for attempt in 1..=TRIES {
        match chain().and_then(|chain| chain.append(event, fields.clone())) {
            Ok(_) => return true,
            Err(error) if attempt == TRIES => {
                eprintln!("flinttrade-host: {event} is not in the audit log: {error}");
            }
            Err(_) => std::thread::sleep(TRY_AGAIN),
        }
    }
    false
}

/// How often a record is tried when the log is busy, and the wait between.
const TRIES: u32 = 3;
const TRY_AGAIN: Duration = Duration::from_secs(1);

/// A record's event and its fields, each of them text.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Record(String, Vec<(String, String)>);

/// What the writer is told of one write.
struct Told {
    /// Its number in `live_attempts.sqlite`, when it could be kept there.
    id: Option<i64>,
    /// `None` when nothing left, so there is nothing to write.
    record: Option<Record>,
}

/// A write on its way: who sent it, and its number in
/// `live_attempts.sqlite`, when it could be kept there.
struct Sending {
    fields: Vec<(&'static str, String)>,
    id: Option<i64>,
}

/// The code of a record whose write had no answer when the app stopped.
const STOPPED: &str = "stopped_before_answer";

/// Live orders sent by `T`, each recorded in the audit log once the broker
/// has answered.
#[derive(Debug)]
pub struct AuditedOrders<T> {
    orders: T,
    /// Where the records wait; `None` when it could not be opened.
    kept: Option<Mutex<LiveAttemptsDb>>,
    /// `None` once this is being dropped, which ends the writer.
    records: Option<Sender<Told>>,
    writer: Option<JoinHandle<()>>,
}

impl<T> AuditedOrders<T> {
    /// Records what `orders` sends in the log `chain` answers, which is
    /// looked up for each record, as the settings can move it. The records
    /// wait in the database at `attempts`, and those an earlier run left
    /// there are written first.
    #[must_use]
    pub fn new(
        orders: T,
        chain: impl Fn() -> Result<AuditChain, AuditError> + Send + 'static,
        attempts: &Path,
    ) -> Self {
        let (records, waiting) = channel();
        let open = || LiveAttemptsDb::open(attempts).inspect_err(not_kept).ok();
        // Read before the first order, so none on its way is among them.
        let writes = open();
        let left = writes
            .as_ref()
            .and_then(|db| db.audit_records().inspect_err(not_kept).ok())
            .unwrap_or_default();
        Self {
            orders,
            kept: open().map(Mutex::new),
            records: Some(records),
            writer: Some(std::thread::spawn(move || {
                keep(&chain, writes.as_ref(), left, &waiting);
            })),
        }
    }

    /// Does `act` on the file the records wait in. What fails is said and
    /// holds nothing up.
    fn waiting<R>(
        &self,
        act: impl FnOnce(&LiveAttemptsDb) -> Result<R, LiveAttemptsError>,
    ) -> Option<R> {
        let db = self.kept.as_ref()?;
        let db = db.lock().unwrap_or_else(PoisonError::into_inner);
        act(&db).inspect_err(not_kept).ok()
    }

    /// Keeps a write before it goes, as it reads if nothing more is heard.
    fn sending(
        &self,
        write: &LiveWrite<'_>,
        operation: &'static str,
        order: &[(&'static str, String)],
    ) -> Sending {
        let (adapter, account) = write.selector.split_once(':').unwrap_or_default();
        let fields = vec![
            ("adapter_id", adapter.to_owned()),
            ("account_id", account.to_owned()),
            ("actor_id", write.by.actor_id.clone()),
            ("actor_type", write.by.actor_type.code().to_owned()),
            ("operation", operation.to_owned()),
            ("source", "rust_host".to_owned()),
        ];
        let mut first = fields.clone();
        first.push(("sent_at", now_text()));
        first.extend(order.iter().cloned());
        first.push(("code", STOPPED.to_owned()));
        let first = record("ORDER_OUTCOME_UNKNOWN", first);
        let id = self.waiting(|db| db.keep_audit_record(&text_of(&first)));
        Sending { fields, id }
    }

    fn record(
        &self,
        Sending { mut fields, id }: Sending,
        operation: &'static str,
        order: Vec<(&'static str, String)>,
        answer: &Response,
    ) {
        let record = order_event(operation, answer).map(|event| {
            fields.push(("answered_at", now_text()));
            fields.extend(order);
            if !answer.status.is_success() {
                fields.push(("code", answer.code().to_owned()));
            }
            record(event, fields)
        });
        if let (Some(id), Some(record)) = (id, &record) {
            self.waiting(|db| db.change_audit_record(id, &text_of(record)));
        }
        if let Some(records) = &self.records {
            let _ = records.send(Told { id, record });
        }
    }
}

fn not_kept(error: &LiveAttemptsError) {
    eprintln!("flinttrade-host: an order's audit record could not be kept aside: {error}");
}

fn now_text() -> String {
    OffsetDateTime::now_utc()
        .to_offset(IST)
        .format(&Rfc3339)
        .unwrap_or_default()
}

fn record(event: &str, fields: Vec<(&'static str, String)>) -> Record {
    let fields = fields
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value));
    Record(event.to_owned(), fields.collect())
}

fn text_of(record: &Record) -> String {
    serde_json::to_string(record).unwrap_or_default()
}

impl<T> Drop for AuditedOrders<T> {
    fn drop(&mut self) {
        self.records = None;
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

/// Writes what an earlier run left, then what comes in. What the log has is
/// forgotten; what it did not take waits for the next start.
fn keep(
    chain: &dyn Fn() -> Result<AuditChain, AuditError>,
    kept: Option<&LiveAttemptsDb>,
    left: Vec<(i64, String)>,
    waiting: &Receiver<Told>,
) {
    let left = left.into_iter().map(|(id, text)| Told {
        id: Some(id),
        // One that does not read can never be written.
        record: serde_json::from_str(&text).ok(),
    });
    for Told { id, record } in left.chain(waiting) {
        let there = record.is_none_or(|Record(event, fields)| {
            let fields = fields
                .into_iter()
                .map(|(name, value)| (name, Value::Str(value)));
            keep_one(chain, (&event, fields.collect()))
        });
        if there && let (Some(db), Some(id)) = (kept, id) {
            let _ = db.forget_audit_record(id).inspect_err(not_kept);
        }
    }
}

/// What to record `answer` to an `operation` as; `None` when nothing left.
fn order_event(operation: &str, answer: &Response) -> Option<&'static str> {
    if answer.body["dispatch_outcome"] == "refused_before_dispatch" {
        return None;
    }
    // Part of a cancel-all may have gone, so it is always recorded.
    if operation == "cancel_all" {
        return Some("ORDERS_CANCELLED_ALL");
    }
    if operation == "exit_all" {
        return Some("POSITIONS_CLOSED_ALL");
    }
    if !answer.status.is_success() {
        return Some(if answer.body["order_outcome"] == "rejected" {
            "ORDER_REJECTED"
        } else if answer.body["order_outcome"] == "unknown" {
            "ORDER_OUTCOME_UNKNOWN"
        } else {
            return None;
        });
    }
    Some(match operation {
        "place" | "keep" => "ORDER_PLACED",
        "modify" => "ORDER_MODIFIED",
        "settle" => "ORDER_OUTCOME_SETTLED",
        _ => "ORDER_CANCELLED",
    })
}

fn order_fields(order: &OrderBody) -> Vec<(&'static str, String)> {
    vec![
        ("symbol", order.symbol.clone()),
        ("exchange", order.exchange.clone()),
        ("action", order.side.code().to_owned()),
        ("quantity", order.quantity.to_string()),
        ("price", order.price.normalize().to_string()),
        ("trigger_price", order.trigger_price.normalize().to_string()),
        ("pricetype", order.order_type.code().to_owned()),
        ("product", order.product.code().to_owned()),
        ("strategy", order.strategy.clone()),
    ]
}

impl<T: LiveOrders> LiveOrders for AuditedOrders<T> {
    fn place(&self, write: &LiveWrite<'_>, order: &OrderBody, last: Option<Decimal>) -> Response {
        let mut fields = order_fields(order);
        let sending = self.sending(write, "place", &fields);
        let answer = self.orders.place(write, order, last);
        // An order over the freeze comes back as several numbers.
        let ids: Vec<&str> = match answer.body["order_ids"].as_array() {
            Some(ids) => ids.iter().filter_map(serde_json::Value::as_str).collect(),
            None => answer.body["order_id"].as_str().into_iter().collect(),
        };
        fields.push(("orderid", ids.join(",")));
        self.record(sending, "place", fields, &answer);
        answer
    }

    fn modify(
        &self,
        write: &LiveWrite<'_>,
        current: &OpenOrder,
        to: &OrderBody,
        last: Option<Decimal>,
    ) -> Response {
        let mut fields = order_fields(to);
        fields.push(("orderid", current.order_id.clone()));
        let sending = self.sending(write, "modify", &fields);
        let answer = self.orders.modify(write, current, to, last);
        self.record(sending, "modify", fields, &answer);
        answer
    }

    fn cancel(&self, write: &LiveWrite<'_>, order_id: &str) -> Response {
        let fields = vec![("orderid", order_id.to_owned())];
        let sending = self.sending(write, "cancel", &fields);
        let answer = self.orders.cancel(write, order_id);
        self.record(sending, "cancel", fields, &answer);
        answer
    }

    fn cancel_all(&self, write: &LiveWrite<'_>) -> Response {
        let sending = self.sending(write, "cancel_all", &[]);
        let answer = self.orders.cancel_all(write);
        let failed: Vec<&str> = answer.body["failed"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| row["order_id"].as_str())
            .collect();
        let fields = vec![
            ("cancelled", answer.body["cancelled"].to_string()),
            ("not_cancelled", failed.join(",")),
        ];
        self.record(sending, "cancel_all", fields, &answer);
        answer
    }

    fn exit_all(&self, write: &LiveWrite<'_>) -> Response {
        let sending = self.sending(write, "exit_all", &[]);
        let answer = self.orders.exit_all(write);
        let fields = vec![
            ("complete", answer.body["complete"].to_string()),
            ("outcomes", answer.body["outcomes"].to_string()),
        ];
        self.record(sending, "exit_all", fields, &answer);
        answer
    }

    fn unclear(&self, write: &LiveWrite<'_>) -> Response {
        self.orders.unclear(write)
    }

    fn settle(&self, write: &LiveWrite<'_>, said: &Settle) -> Response {
        let answer = self.orders.settle(write, said);
        // Only what was settled: a refusal changed nothing.
        if answer.status.is_success() {
            let fields = vec![
                ("attempt_id", said.id.clone()),
                ("seen", said.seen.join(",")),
                ("orderid", said.found.clone().unwrap_or_default()),
            ];
            // It sends nothing, so there was nothing to keep before it.
            let sending = self.sending(write, "settle", &fields);
            self.record(sending, "settle", fields, &answer);
        }
        answer
    }

    fn takes_whole(&self, selector: &str) -> bool {
        self.orders.takes_whole(selector)
    }

    fn whole_bracket(
        &self,
        write: &LiveWrite<'_>,
        entry: &OrderBody,
        last: Option<Decimal>,
        with: &WithEntry,
    ) -> Response {
        let price = |price: Option<Decimal>| {
            price.map_or_else(String::new, |price| price.normalize().to_string())
        };
        let mut fields = order_fields(entry);
        fields.push(("stoploss", price(with.exit.stop.map(|stop| stop.trigger))));
        fields.push(("target", price(with.exit.target)));
        fields.push(("trail", price(with.trail)));
        let sending = self.sending(write, "place", &fields);
        let answer = self.orders.whole_bracket(write, entry, last, with);
        let id = answer.body["order_id"].as_str().unwrap_or_default();
        fields.push(("orderid", id.to_owned()));
        self.record(sending, "place", fields, &answer);
        answer
    }

    fn keep(&self, write: &LiveWrite<'_>, exit: &KeptOrder) -> Response {
        let price = |price: Option<Decimal>| {
            price.map_or_else(String::new, |price| price.normalize().to_string())
        };
        let mut fields = vec![
            ("symbol", exit.symbol.clone()),
            ("exchange", exit.exchange.clone()),
            ("action", exit.side.code().to_owned()),
            ("quantity", exit.quantity.to_string()),
            ("stoploss", price(exit.stop.map(|stop| stop.trigger))),
            ("target", price(exit.target)),
            ("product", exit.product.code().to_owned()),
        ];
        let sending = self.sending(write, "keep", &fields);
        let answer = self.orders.keep(write, exit);
        let id = answer.body["order_id"].as_str().unwrap_or_default();
        fields.push(("orderid", id.to_owned()));
        self.record(sending, "keep", fields, &answer);
        answer
    }

    fn cancel_kept(&self, write: &LiveWrite<'_>, id: &str) -> Response {
        let fields = vec![("orderid", id.to_owned())];
        let sending = self.sending(write, "cancel_kept", &fields);
        let answer = self.orders.cancel_kept(write, id);
        self.record(sending, "cancel_kept", fields, &answer);
        answer
    }

    // `Brackets` stands in front and places each order through `place`.
}

#[cfg(test)]
mod tests {
    use flinttrade_core::ist::IstDateTime;
    use time::macros::{date, time};

    use super::*;

    fn entry(action: AuditAction, recorded_by_owner: bool) -> AuditEntry {
        AuditEntry {
            action,
            at: IstDateTime::new(date!(2026 - 12 - 22), time!(10:30)),
            actor_id: "owner".to_owned(),
            reason: String::new(),
            closing: true,
            emergency_complete: None,
            override_incomplete: true,
            recorded_by_owner,
        }
    }

    #[test]
    fn a_press_the_python_engine_recorded_is_not_counted_twice() {
        let (on, off) = (AuditAction::Activated, AuditAction::Reset);
        assert_eq!(event_type(&entry(on, false)), "KILL_SWITCH_ACTIVATED");
        assert_eq!(event_type(&entry(off, false)), "KILL_SWITCH_RESET");
        assert_eq!(event_type(&entry(on, true)), "KILL_SWITCH_LATCHED");
        assert_eq!(event_type(&entry(off, true)), "KILL_SWITCH_UNLATCHED");
    }

    #[test]
    fn a_record_says_who_when_why_and_how_it_ended() {
        let found = Value::Object(fields(&entry(AuditAction::Reset, false)));
        let text = |name| found.get(name).and_then(Value::as_str);
        assert_eq!(text("reason"), Some(RESET_REASON));
        assert_eq!(text("actor_id"), Some("owner"));
        assert_eq!(text("requested_at"), Some("2026-12-22T10:30:00+05:30"));
        assert_eq!(found.get("emergency_complete"), Some(&Value::Null));
        assert_eq!(found.get("override_incomplete"), Some(&Value::Bool(true)));
    }

    #[test]
    fn a_log_that_cannot_be_written_says_so() {
        let dir = tempfile::tempdir().expect("dir");
        std::fs::write(dir.path().join("workspace.json"), b"{").expect("write");
        let audit = ChainAudit::new(dir.path());
        assert!(!audit.record(&entry(AuditAction::Reset, false)));
    }
}
