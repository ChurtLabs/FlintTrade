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
//! switch; what is waiting is written before the app closes.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IST;
use flinttrade_engine::Response;
use flinttrade_engine::kill::{AuditAction, AuditEntry, KillAudit};
use flinttrade_engine::live::{OpenOrder, OrderBody};
use flinttrade_engine::live_orders::{LiveOrders, LiveWrite};
use flinttrade_store::audit_chain::{AuditChain, AuditError};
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

/// How often a record is tried when the log is busy, and the wait between.
const TRIES: u32 = 3;
const TRY_AGAIN: Duration = Duration::from_secs(1);

type Record = (&'static str, Vec<(String, Value)>);

/// Live orders sent by `T`, each recorded in the audit log once the broker
/// has answered.
#[derive(Debug)]
pub struct AuditedOrders<T> {
    orders: T,
    /// `None` once this is being dropped, which ends the writer.
    records: Option<Sender<Record>>,
    writer: Option<JoinHandle<()>>,
}

impl<T> AuditedOrders<T> {
    /// Records what `orders` sends in the log `chain` answers, which is
    /// looked up for each record, as the settings can move it.
    #[must_use]
    pub fn new(
        orders: T,
        chain: impl Fn() -> Result<AuditChain, AuditError> + Send + 'static,
    ) -> Self {
        let (records, waiting) = channel();
        Self {
            orders,
            records: Some(records),
            writer: Some(std::thread::spawn(move || keep(&chain, &waiting))),
        }
    }

    fn record(
        &self,
        write: &LiveWrite<'_>,
        operation: &'static str,
        order: Vec<(&str, String)>,
        answer: &Response,
    ) {
        let Some(event) = order_event(operation, answer) else {
            return;
        };
        let (adapter, account) = write.selector.split_once(':').unwrap_or_default();
        let at = OffsetDateTime::now_utc().to_offset(IST);
        let mut fields = vec![
            ("adapter_id", adapter.to_owned()),
            ("account_id", account.to_owned()),
            ("actor_id", write.by.actor_id.clone()),
            ("actor_type", write.by.actor_type.code().to_owned()),
            ("operation", operation.to_owned()),
            ("answered_at", at.format(&Rfc3339).unwrap_or_default()),
            ("source", "rust_host".to_owned()),
        ];
        fields.extend(order);
        if !answer.status.is_success() {
            fields.push(("code", answer.code().to_owned()));
        }
        let fields = fields
            .into_iter()
            .map(|(name, value)| (name.to_owned(), Value::Str(value)))
            .collect();
        if let Some(records) = &self.records {
            let _ = records.send((event, fields));
        }
    }
}

impl<T> Drop for AuditedOrders<T> {
    fn drop(&mut self) {
        self.records = None;
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

fn keep(chain: &dyn Fn() -> Result<AuditChain, AuditError>, waiting: &Receiver<Record>) {
    for (event, fields) in waiting {
        for attempt in 1..=TRIES {
            match chain().and_then(|chain| chain.append(event, fields.clone())) {
                Ok(_) => break,
                Err(error) if attempt == TRIES => {
                    eprintln!("flinttrade-host: {event} is not in the audit log: {error}");
                }
                Err(_) => std::thread::sleep(TRY_AGAIN),
            }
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
        "place" => "ORDER_PLACED",
        "modify" => "ORDER_MODIFIED",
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
        let answer = self.orders.place(write, order, last);
        let mut fields = order_fields(order);
        // An order over the freeze comes back as several numbers.
        let ids: Vec<&str> = match answer.body["order_ids"].as_array() {
            Some(ids) => ids.iter().filter_map(serde_json::Value::as_str).collect(),
            None => answer.body["order_id"].as_str().into_iter().collect(),
        };
        fields.push(("orderid", ids.join(",")));
        self.record(write, "place", fields, &answer);
        answer
    }

    fn modify(
        &self,
        write: &LiveWrite<'_>,
        current: &OpenOrder,
        to: &OrderBody,
        last: Option<Decimal>,
    ) -> Response {
        let answer = self.orders.modify(write, current, to, last);
        let mut fields = order_fields(to);
        fields.push(("orderid", current.order_id.clone()));
        self.record(write, "modify", fields, &answer);
        answer
    }

    fn cancel(&self, write: &LiveWrite<'_>, order_id: &str) -> Response {
        let answer = self.orders.cancel(write, order_id);
        let fields = vec![("orderid", order_id.to_owned())];
        self.record(write, "cancel", fields, &answer);
        answer
    }

    fn cancel_all(&self, write: &LiveWrite<'_>) -> Response {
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
        self.record(write, "cancel_all", fields, &answer);
        answer
    }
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
