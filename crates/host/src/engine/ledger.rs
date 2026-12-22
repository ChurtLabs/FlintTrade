//! The account state a session is checked against, read from the files the
//! Python engine keeps it in.
//!
//! - `auth_state.sqlite`, table `revoked_jtis`: the tokens signed out or
//!   replaced (`AuthState.is_jti_revoked`).
//! - `auth.db`, table `account` row 1, `password_changed_at`
//!   (`AuthService.get_password_changed_at`), and table `account_session`
//!   row 1, `operator_id` and `epoch` (`AuthService.current_session_binding`).
//!
//! Both are opened read-only for each check, so a sign-out, a password
//! change or a reset counts from the next order on, as it does in the
//! Python. A file or table that cannot be read gives `None`, and the token
//! is refused: the Python reads an unreadable password-change time as none,
//! so here it is stricter.

use std::path::{Path, PathBuf};
use std::time::Duration;

use flinttrade_engine::jwt::SessionLedger;
use rusqlite::{Connection, OpenFlags, OptionalExtension as _};

/// The revocation list's file.
pub const AUTH_STATE_FILE: &str = "auth_state.sqlite";
/// The account's file.
pub const ACCOUNT_FILE: &str = "auth.db";

/// How long a read waits for a writer.
const BUSY: Duration = Duration::from_secs(2);

/// The ledger in one workspace.
#[derive(Debug, Clone)]
pub struct WorkspaceLedger {
    auth_state: PathBuf,
    account: PathBuf,
}

impl WorkspaceLedger {
    /// The ledger in the workspace at `root`.
    #[must_use]
    pub fn new(root: &Path) -> Self {
        Self {
            auth_state: root.join(AUTH_STATE_FILE),
            account: root.join(ACCOUNT_FILE),
        }
    }
}

fn open(path: &Path) -> Option<Connection> {
    if !path.is_file() {
        return None;
    }
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    connection.busy_timeout(BUSY).ok()?;
    Some(connection)
}

fn table_exists(connection: &Connection, table: &str) -> Option<bool> {
    connection
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |_| Ok(()),
        )
        .optional()
        .ok()
        .map(|found| found.is_some())
}

impl SessionLedger for WorkspaceLedger {
    fn jti_revoked(&self, jti: &str) -> Option<bool> {
        let connection = open(&self.auth_state)?;
        connection
            .query_row("SELECT 1 FROM revoked_jtis WHERE jti = ?1", [jti], |_| {
                Ok(())
            })
            .optional()
            .ok()
            .map(|found| found.is_some())
    }

    fn password_changed_at(&self) -> Option<f64> {
        let connection = open(&self.account)?;
        let value: Option<Option<rusqlite::types::Value>> = connection
            .query_row(
                "SELECT password_changed_at FROM account WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .optional()
            .ok()?;
        match value {
            // No account yet, or the column unset: never changed.
            None | Some(None | Some(rusqlite::types::Value::Null)) => Some(0.0),
            Some(Some(rusqlite::types::Value::Real(seconds))) => Some(seconds),
            Some(Some(rusqlite::types::Value::Integer(seconds))) => {
                #[allow(
                    clippy::cast_precision_loss,
                    reason = "seconds since the epoch, as the Python's float"
                )]
                let seconds = seconds as f64;
                Some(seconds)
            }
            Some(Some(rusqlite::types::Value::Text(text))) => text.trim().parse().ok(),
            Some(Some(rusqlite::types::Value::Blob(_))) => None,
        }
    }

    fn session_binding(&self) -> Option<Option<(String, i64)>> {
        let connection = open(&self.account)?;
        if !table_exists(&connection, "account_session")? {
            // The Python reads a missing table as no binding issued yet.
            return Some(None);
        }
        connection
            .query_row(
                "SELECT operator_id, epoch FROM account_session WHERE id = 1",
                [],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .optional()
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("dir");
        let state = Connection::open(dir.path().join(AUTH_STATE_FILE)).expect("state");
        state
            .execute_batch("CREATE TABLE revoked_jtis (jti TEXT PRIMARY KEY, exp REAL NOT NULL); INSERT INTO revoked_jtis VALUES ('gone', 1.0);")
            .expect("schema");
        let account = Connection::open(dir.path().join(ACCOUNT_FILE)).expect("account");
        account
            .execute_batch(
                "CREATE TABLE account (id INTEGER PRIMARY KEY, password_changed_at REAL);
                 INSERT INTO account VALUES (1, 1700000000.5);
                 CREATE TABLE account_session (id INTEGER PRIMARY KEY, operator_id TEXT NOT NULL, epoch INTEGER NOT NULL);
                 INSERT INTO account_session VALUES (1, 'op-1', 3);",
            )
            .expect("schema");
        dir
    }

    #[test]
    fn reads_revocations_the_password_change_and_the_binding() {
        let dir = workspace();
        let ledger = WorkspaceLedger::new(dir.path());
        assert_eq!(ledger.jti_revoked("gone"), Some(true));
        assert_eq!(ledger.jti_revoked("live"), Some(false));
        assert_eq!(ledger.password_changed_at(), Some(1_700_000_000.5));
        assert_eq!(ledger.session_binding(), Some(Some(("op-1".to_owned(), 3))));
    }

    #[test]
    fn before_an_account_nothing_changed_and_nothing_is_bound() {
        let dir = tempfile::tempdir().expect("dir");
        Connection::open(dir.path().join(ACCOUNT_FILE))
            .expect("account")
            .execute_batch(
                "CREATE TABLE account (id INTEGER PRIMARY KEY, password_changed_at REAL);",
            )
            .expect("schema");
        let ledger = WorkspaceLedger::new(dir.path());
        assert_eq!(ledger.password_changed_at(), Some(0.0));
        assert_eq!(ledger.session_binding(), Some(None));
    }

    #[test]
    fn a_missing_or_broken_file_reads_as_unavailable() {
        let dir = tempfile::tempdir().expect("dir");
        let ledger = WorkspaceLedger::new(dir.path());
        assert_eq!(ledger.jti_revoked("any"), None);
        assert_eq!(ledger.password_changed_at(), None);
        assert_eq!(ledger.session_binding(), None);
        std::fs::write(dir.path().join(AUTH_STATE_FILE), b"not a database").expect("write");
        assert_eq!(ledger.jti_revoked("any"), None);
        Connection::open(dir.path().join(ACCOUNT_FILE))
            .expect("account")
            .execute_batch("CREATE TABLE other (x);")
            .expect("schema");
        assert_eq!(ledger.password_changed_at(), None, "no account table");
    }

    #[test]
    fn reading_never_writes() {
        let dir = workspace();
        let ledger = WorkspaceLedger::new(dir.path());
        let before = std::fs::read(dir.path().join(ACCOUNT_FILE)).expect("read");
        let _ = ledger.session_binding();
        let _ = ledger.password_changed_at();
        assert_eq!(
            std::fs::read(dir.path().join(ACCOUNT_FILE)).expect("read"),
            before
        );
    }
}
