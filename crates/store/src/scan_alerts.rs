//! The scan alerts' database, `scan_alerts.db`.
//!
//! Each alert is a row of `scan_alerts`: its definition as JSON
//! ([`flinttrade_automation::scan_alert::AlertSpec`], already checked by
//! `scan_alert::validate`), whether it is switched on, when it last ran and
//! when it was made and changed. `scan_alert_notified` keeps, for each alert,
//! when each symbol last notified, which the cooldown reads. Times are
//! milliseconds since the Unix epoch and always come from the caller: the
//! store reads no clock.
//!
//! The database is new with scan alerts, so Rust owns its schema from the
//! start (`user_version` 1). Nothing here places or changes an order.

use std::fs;
use std::io;
use std::path::Path;

use flinttrade_automation::scan_alert::{AlertSpec, MAX_COOLDOWN_MINUTES};
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;

/// The database's file name in the workspace.
pub const DB_NAME: &str = "scan_alerts.db";

/// The schema version this store writes.
pub const USER_VERSION: i64 = 1;

/// The tables.
pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS scan_alerts (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    definition  TEXT NOT NULL,
    enabled     INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
    last_run_ms INTEGER,
    created_ms  INTEGER NOT NULL,
    updated_ms  INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS scan_alert_notified (
    alert_id    INTEGER NOT NULL REFERENCES scan_alerts (id) ON DELETE CASCADE,
    symbol      TEXT NOT NULL,
    notified_ms INTEGER NOT NULL,
    PRIMARY KEY (alert_id, symbol)
);
";

/// A stored alert.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StoredAlert {
    /// The alert's id, never reused.
    pub id: i64,
    /// Whether it runs.
    pub enabled: bool,
    /// When it last ran, if it has.
    pub last_run_ms: Option<i64>,
    /// When it was made.
    pub created_ms: i64,
    /// When it was last changed.
    pub updated_ms: i64,
    /// Its definition.
    #[serde(flatten)]
    pub spec: AlertSpec,
}

/// What went wrong.
#[derive(Debug, thiserror::Error)]
pub enum ScanAlertError {
    /// SQLite failed: a locked or corrupt file.
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    /// The parent directory could not be made.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// A stored definition is not an alert (written by something else).
    #[error("scan alert {id} has an unreadable definition: {reason}")]
    Definition {
        /// The alert.
        id: i64,
        /// Why it could not be read.
        reason: String,
    },
    /// The file holds a newer schema than this store knows.
    #[error("scan_alerts.db has schema version {0}; this FlintTrade knows version 1")]
    Newer(i64),
}

/// A `Result` with [`ScanAlertError`].
pub type Result<T> = std::result::Result<T, ScanAlertError>;

const COLUMNS: &str = "id, definition, enabled, last_run_ms, created_ms, updated_ms";

/// The scan alerts' database.
#[derive(Debug)]
pub struct ScanAlertDb {
    connection: Connection,
}

impl ScanAlertDb {
    /// Opens the database at `path` with the backend's pragmas, making its
    /// parent directory and the tables if they are missing.
    ///
    /// # Errors
    ///
    /// When the directory cannot be made, the file cannot be opened or is not
    /// a SQLite database, or it holds a newer schema.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let connection = crate::sqlite::open(path, crate::sqlite::OpenOptions::default())?;
        let version: i64 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version > USER_VERSION {
            return Err(ScanAlertError::Newer(version));
        }
        connection.execute_batch(SCHEMA)?;
        if version < USER_VERSION {
            connection.execute_batch(&format!("PRAGMA user_version = {USER_VERSION}"))?;
        }
        Ok(Self { connection })
    }

    /// The connection, for tests and checks.
    #[must_use]
    pub const fn connection(&self) -> &Connection {
        &self.connection
    }

    fn definition(spec: &AlertSpec) -> String {
        // An AlertSpec always serialises: plain strings, numbers and lists.
        serde_json::to_string(spec).unwrap_or_default()
    }

    /// Adds an alert and answers its id.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn create(&self, spec: &AlertSpec, enabled: bool, now_ms: i64) -> Result<i64> {
        self.connection.execute(
            "INSERT INTO scan_alerts (definition, enabled, created_ms, updated_ms) VALUES (?, ?, ?, ?)",
            rusqlite::params![Self::definition(spec), i64::from(enabled), now_ms, now_ms],
        )?;
        Ok(self.connection.last_insert_rowid())
    }

    /// The alert with this id, if there is one.
    ///
    /// # Errors
    ///
    /// When SQLite fails or its definition cannot be read.
    pub fn get(&self, id: i64) -> Result<Option<StoredAlert>> {
        let raw = self
            .connection
            .query_row(
                &format!("SELECT {COLUMNS} FROM scan_alerts WHERE id = ?"),
                [id],
                raw_row,
            )
            .optional()?;
        raw.map(read).transpose()
    }

    /// Every alert, oldest first.
    ///
    /// # Errors
    ///
    /// When SQLite fails or a definition cannot be read.
    pub fn list(&self) -> Result<Vec<StoredAlert>> {
        self.rows(&format!("SELECT {COLUMNS} FROM scan_alerts ORDER BY id"))
    }

    /// The alerts that are switched on, oldest first.
    ///
    /// # Errors
    ///
    /// When SQLite fails or a definition cannot be read.
    pub fn enabled(&self) -> Result<Vec<StoredAlert>> {
        self.rows(&format!(
            "SELECT {COLUMNS} FROM scan_alerts WHERE enabled = 1 ORDER BY id"
        ))
    }

    fn rows(&self, sql: &str) -> Result<Vec<StoredAlert>> {
        let mut statement = self.connection.prepare(sql)?;
        let raws = statement
            .query_map([], raw_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        raws.into_iter().map(read).collect()
    }

    /// Replaces an alert's definition, and its switch when `enabled` is
    /// given. Answers whether the alert exists. When which symbols it scans
    /// or what it looks for changes, the cooldown carries on as before.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn update(
        &self,
        id: i64,
        spec: &AlertSpec,
        enabled: Option<bool>,
        now_ms: i64,
    ) -> Result<bool> {
        let changed = self.connection.execute(
            "UPDATE scan_alerts SET definition = ?, enabled = COALESCE(?, enabled), updated_ms = ? WHERE id = ?",
            rusqlite::params![Self::definition(spec), enabled.map(i64::from), now_ms, id],
        )?;
        Ok(changed > 0)
    }

    /// Switches an alert on or off; answers whether it exists.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn set_enabled(&self, id: i64, enabled: bool, now_ms: i64) -> Result<bool> {
        let changed = self.connection.execute(
            "UPDATE scan_alerts SET enabled = ?, updated_ms = ? WHERE id = ?",
            rusqlite::params![i64::from(enabled), now_ms, id],
        )?;
        Ok(changed > 0)
    }

    /// Deletes an alert and its notification times; answers whether it
    /// existed.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn delete(&self, id: i64) -> Result<bool> {
        let changed = self
            .connection
            .execute("DELETE FROM scan_alerts WHERE id = ?", [id])?;
        Ok(changed > 0)
    }

    /// When each symbol last notified for an alert, by symbol.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn notified(&self, id: i64) -> Result<Vec<(String, i64)>> {
        let mut statement = self.connection.prepare(
            "SELECT symbol, notified_ms FROM scan_alert_notified WHERE alert_id = ? ORDER BY symbol",
        )?;
        let rows = statement
            .query_map([id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Records a run of an alert at `now_ms` that notified `symbols`, in one
    /// transaction: the run's time, each symbol's notification time, and
    /// dropping times older than the longest cooldown, which no longer quiet
    /// anything. Answers whether the alert exists; a deleted alert records
    /// nothing.
    ///
    /// # Errors
    ///
    /// When SQLite fails; nothing is recorded then.
    pub fn record_run(&mut self, id: i64, now_ms: i64, symbols: &[String]) -> Result<bool> {
        let transaction = self.connection.transaction()?;
        let changed = transaction.execute(
            "UPDATE scan_alerts SET last_run_ms = ? WHERE id = ?",
            rusqlite::params![now_ms, id],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        {
            let mut upsert = transaction.prepare(
                "INSERT INTO scan_alert_notified (alert_id, symbol, notified_ms) VALUES (?, ?, ?)
                 ON CONFLICT (alert_id, symbol) DO UPDATE SET notified_ms = excluded.notified_ms",
            )?;
            for symbol in symbols {
                upsert.execute(rusqlite::params![id, symbol, now_ms])?;
            }
        }
        let horizon = now_ms.saturating_sub(i64::from(MAX_COOLDOWN_MINUTES) * 60_000);
        transaction.execute(
            "DELETE FROM scan_alert_notified WHERE alert_id = ? AND notified_ms < ?",
            rusqlite::params![id, horizon],
        )?;
        transaction.commit()?;
        Ok(true)
    }
}

type RawRow = (i64, String, i64, Option<i64>, i64, i64);

fn raw_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
    ))
}

fn read(
    (id, definition, enabled, last_run_ms, created_ms, updated_ms): RawRow,
) -> Result<StoredAlert> {
    let spec: AlertSpec =
        serde_json::from_str(&definition).map_err(|e| ScanAlertError::Definition {
            id,
            reason: e.to_string(),
        })?;
    Ok(StoredAlert {
        id,
        enabled: enabled != 0,
        last_run_ms,
        created_ms,
        updated_ms,
        spec,
    })
}
