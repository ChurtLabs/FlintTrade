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

use std::path::{Path, PathBuf};

use flinttrade_engine::kill::{AuditAction, AuditEntry, KillAudit};
use flinttrade_store::audit_chain::AuditChain;
use flinttrade_store::pyjson::Value;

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
