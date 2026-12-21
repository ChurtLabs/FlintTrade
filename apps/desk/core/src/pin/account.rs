//! The two tables of FlintTrade's account database the desk reads and the
//! one row it writes.
//!
//! The database is `auth.db` in the workspace, owned by Python's
//! `AuthService`, which opens it with `flinttrade_core.db.open_sqlite`
//! (`durability="full"`). The desk opens it the same way as
//! `flinttrade-store`'s `sqlite::open` with `strict_existing`: read and
//! write, never created, WAL, `synchronous = FULL`, a five-second busy
//! timeout. It changes no schema and runs no migration. It reads
//! `account.pin_hash` and the failed rows of `login_attempts`, and appends
//! one `login_attempts` row per try with the same statement Python uses.
//!
//! The desk does not take the workspace lease that `flinttrade-store` takes
//! for maintenance, because the running Python backend holds it and the
//! desk must work beside it. It opens a short-lived connection per read or
//! try instead, as Python opens one per thread; SQLite's WAL locking makes
//! that safe beside the backend.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension as _, params};

use super::hash::StoredPin;
use super::lockout;

/// The account database's file name in the workspace (`_DEFAULT_DB_PATH`).
pub const FILE_NAME: &str = "auth.db";

/// The account database could not be used.
#[derive(Debug, PartialEq)]
pub enum AccountError {
    /// SQLite failed: the file is not a database, is locked for too long,
    /// or a statement failed.
    Sqlite(rusqlite::Error),
    /// A table the PIN check needs is missing or lacks a column.
    Layout(&'static str),
    /// `account.pin_hash` is set but is not `"<salt hex>:<hash hex>"`.
    MalformedPin,
}

impl std::fmt::Display for AccountError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sqlite(e) => write!(f, "the account database failed: {e}"),
            Self::Layout(what) => write!(f, "the account database has no {what}"),
            Self::MalformedPin => f.write_str("the stored PIN is not in FlintTrade's format"),
        }
    }
}

impl std::error::Error for AccountError {}

impl From<rusqlite::Error> for AccountError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}

/// `auth.db` in one workspace.
#[derive(Clone, Debug)]
pub struct AccountDb {
    path: PathBuf,
}

impl AccountDb {
    /// The account database in `workspace`, or `None` when the file is not
    /// there.
    #[must_use]
    pub fn find(workspace: &Path) -> Option<Self> {
        let path = workspace.join(FILE_NAME);
        path.is_file().then_some(Self { path })
    }

    /// The database file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Opens the existing file as `open_sqlite(strict_existing=True,
    /// durability="full")` does. Nothing is created.
    fn connect(&self) -> Result<Connection, AccountError> {
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let connection = Connection::open_with_flags(&self.path, flags)?;
        // Python's sqlite3 timeout=10.0 governs the connect; the pragma then
        // sets the five seconds every statement waits for a lock.
        connection.busy_timeout(Duration::from_secs(10))?;
        connection.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             PRAGMA busy_timeout = 5000;
             PRAGMA foreign_keys = ON;
             PRAGMA wal_autocheckpoint = 1000;
             PRAGMA temp_store = MEMORY;",
        )?;
        Ok(connection)
    }

    /// The stored PIN, or `None` when there is no account or no PIN, as
    /// `AuthService.has_pin` decides: an `account` row with id 1 and a
    /// non-empty `pin_hash`. A database without an `account` table has no
    /// account yet.
    ///
    /// # Errors
    ///
    /// When the file cannot be read, the table lacks `pin_hash`, or the
    /// value is malformed.
    pub fn stored_pin(&self) -> Result<Option<StoredPin>, AccountError> {
        let connection = self.connect()?;
        if !has_columns(&connection, "account", &[])? {
            return Ok(None);
        }
        if !has_columns(&connection, "account", &["pin_hash"])? {
            return Err(AccountError::Layout("account.pin_hash column"));
        }
        let stored: Option<Option<String>> = connection
            .query_row("SELECT pin_hash FROM account WHERE id = 1", [], |row| {
                row.get(0)
            })
            .optional()?;
        match stored.flatten() {
            None => Ok(None),
            Some(text) if text.is_empty() => Ok(None),
            Some(text) => StoredPin::parse(&text)
                .map(Some)
                .ok_or(AccountError::MalformedPin),
        }
    }

    /// The timestamps of the failed tries newer than the lockout window at
    /// `now`: the rows `AuthService.is_locked` counts.
    ///
    /// # Errors
    ///
    /// When the file or `login_attempts` cannot be read.
    pub fn recent_failures(&self, now: f64) -> Result<Vec<f64>, AccountError> {
        let connection = self.connect()?;
        check_attempts_table(&connection)?;
        let mut statement = connection
            .prepare("SELECT timestamp FROM login_attempts WHERE timestamp > ? AND success = 0")?;
        let rows = statement.query_map([lockout::cutoff(now)], |row| row.get::<_, f64>(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Appends one try at `at` (Unix seconds), exactly as
    /// `AuthService._record_attempt`: `INSERT INTO login_attempts
    /// (timestamp, success) VALUES (?, ?)` in its own transaction.
    ///
    /// # Errors
    ///
    /// When the row cannot be written.
    pub fn record_attempt(&self, at: f64, success: bool) -> Result<(), AccountError> {
        let connection = self.connect()?;
        check_attempts_table(&connection)?;
        connection.execute(
            "INSERT INTO login_attempts (timestamp, success) VALUES (?, ?)",
            params![at, i64::from(success)],
        )?;
        Ok(())
    }
}

fn check_attempts_table(connection: &Connection) -> Result<(), AccountError> {
    if has_columns(connection, "login_attempts", &["timestamp", "success"])? {
        Ok(())
    } else {
        Err(AccountError::Layout("login_attempts table"))
    }
}

/// Whether `table` exists with every column in `columns`. Read with
/// `pragma_table_info`, which changes nothing.
fn has_columns(
    connection: &Connection,
    table: &str,
    columns: &[&str],
) -> Result<bool, AccountError> {
    let mut statement = connection.prepare("SELECT name FROM pragma_table_info(?)")?;
    let names: Vec<String> = statement
        .query_map([table], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(!names.is_empty() && columns.iter().all(|c| names.iter().any(|n| n == c)))
}
