//! The kill switch's durable audit: one JSON line per change, appended to
//! `<workspace>/audit/kill_switch.jsonl` and synced to disk before the
//! change is answered.
//!
//! A line names what changed, when (IST), the signed-in subject, the reason,
//! how the emergency writes ended and whether a reset was confirmed with
//! open exposure. It never holds a token, a token id or a broker credential.
//! The file is created owner-only where the system has permissions.

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use flinttrade_engine::kill::{AuditEntry, KillAudit};
use serde_json::json;

/// The audit's folder in the workspace.
pub const AUDIT_DIR: &str = "audit";
/// The audit's file in that folder.
pub const AUDIT_FILE: &str = "kill_switch.jsonl";

/// The audit file in one workspace.
#[derive(Debug)]
pub struct FileAudit {
    path: PathBuf,
    write: Mutex<()>,
}

impl FileAudit {
    /// The audit in the workspace at `root`.
    #[must_use]
    pub fn new(root: &Path) -> Self {
        Self {
            path: root.join(AUDIT_DIR).join(AUDIT_FILE),
            write: Mutex::new(()),
        }
    }

    /// Where the lines go.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn append(&self, line: &[u8]) -> std::io::Result<()> {
        let _held = self.write.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&self.path)?;
        file.write_all(line)?;
        file.sync_all()
    }
}

/// One entry as its line.
#[must_use]
pub fn line(entry: &AuditEntry) -> Vec<u8> {
    let mut text = json!({
        "event": entry.action.code(),
        "at": entry.at.as_offset().format(&time::format_description::well_known::Rfc3339).unwrap_or_default(),
        "actor_id": entry.actor_id,
        "reason": entry.reason,
        "emergency_complete": entry.emergency_complete,
        "override_incomplete": entry.override_incomplete,
        "source": "rust_host",
    })
    .to_string();
    text.push('\n');
    text.into_bytes()
}

impl KillAudit for FileAudit {
    fn record(&self, entry: &AuditEntry) -> bool {
        self.append(&line(entry)).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use flinttrade_core::ist::IstDateTime;
    use flinttrade_engine::kill::AuditAction;
    use serde_json::Value;
    use time::macros::{date, time};

    use super::*;

    fn entry(action: AuditAction) -> AuditEntry {
        AuditEntry {
            action,
            at: IstDateTime::new(date!(2026 - 12 - 22), time!(10:30)),
            actor_id: "owner".to_owned(),
            reason: "flash crash".to_owned(),
            emergency_complete: Some(false),
            override_incomplete: false,
        }
    }

    #[test]
    fn each_change_is_one_line_appended() {
        let dir = tempfile::tempdir().expect("dir");
        let audit = FileAudit::new(dir.path());
        assert!(audit.record(&entry(AuditAction::Activated)));
        assert!(audit.record(&entry(AuditAction::Reset)));
        let text = fs::read_to_string(audit.path()).expect("read");
        let lines: Vec<Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).expect("json"))
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["event"], "kill_switch_activated");
        assert_eq!(lines[0]["at"], "2026-12-22T10:30:00+05:30");
        assert_eq!(lines[0]["actor_id"], "owner");
        assert_eq!(lines[0]["emergency_complete"], false);
        assert_eq!(lines[1]["event"], "kill_switch_reset");
        assert!(!text.contains("jti"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(audit.path())
                .expect("meta")
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "owner-only");
        }
    }

    #[test]
    fn a_file_that_cannot_be_written_says_so() {
        let dir = tempfile::tempdir().expect("dir");
        fs::write(dir.path().join(AUDIT_DIR), b"a file, not a folder").expect("write");
        assert!(!FileAudit::new(dir.path()).record(&entry(AuditAction::Reset)));
    }
}
