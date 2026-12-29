//! The record of backtest tries, `backtest_tries.db`.
//!
//! `tries` holds a row for each version of a playbook each time it is tried,
//! and `sealed_openings` the one look each playbook gets at its sealed
//! period. Both only grow: the database itself refuses to change or remove a
//! row. Times are milliseconds since the Unix epoch and come from the caller:
//! the store reads no clock.
//!
//! It keeps an honest user honest. Someone who deletes the file, or gives an
//! old playbook a new name, starts the count again.

use std::fs;
use std::io;
use std::path::Path;

use flinttrade_core::tries::{RecordError, TryHistory, TryRecord};
use rusqlite::{Connection, ErrorCode, TransactionBehavior};
use time::Date;

/// The database's file name in the workspace.
pub const DB_NAME: &str = "backtest_tries.db";

/// The schema version this store writes.
pub const USER_VERSION: i64 = 1;

/// The tables, and the triggers that keep their rows.
pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS tries (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    playbook TEXT NOT NULL,
    version  TEXT NOT NULL,
    tried_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS tries_by_version ON tries (playbook, version);
CREATE TABLE IF NOT EXISTS sealed_openings (
    playbook    TEXT NOT NULL PRIMARY KEY,
    version     TEXT NOT NULL,
    sealed_from TEXT NOT NULL,
    opened_ms   INTEGER NOT NULL
);
CREATE TRIGGER IF NOT EXISTS tries_keep BEFORE DELETE ON tries
BEGIN SELECT RAISE(ABORT, 'tries are permanent'); END;
CREATE TRIGGER IF NOT EXISTS tries_fixed BEFORE UPDATE ON tries
BEGIN SELECT RAISE(ABORT, 'tries are permanent'); END;
CREATE TRIGGER IF NOT EXISTS openings_keep BEFORE DELETE ON sealed_openings
BEGIN SELECT RAISE(ABORT, 'openings are permanent'); END;
CREATE TRIGGER IF NOT EXISTS openings_fixed BEFORE UPDATE ON sealed_openings
BEGIN SELECT RAISE(ABORT, 'openings are permanent'); END;
CREATE TRIGGER IF NOT EXISTS openings_once BEFORE INSERT ON sealed_openings
WHEN EXISTS (SELECT 1 FROM sealed_openings WHERE playbook = NEW.playbook)
BEGIN SELECT RAISE(ABORT, 'openings are permanent'); END;
";

/// What went wrong opening the record.
#[derive(Debug, thiserror::Error)]
pub enum TriesError {
    /// SQLite failed: a locked or corrupt file.
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    /// The parent directory could not be made.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The file holds a newer schema than this store knows.
    #[error("backtest_tries.db has schema version {0}; this FlintTrade knows version 1")]
    Newer(i64),
}

/// The record's database.
#[derive(Debug)]
pub struct TriesDb {
    connection: Connection,
}

impl TriesDb {
    /// Opens the database at `path`, making its parent directory and the
    /// tables if they are missing.
    ///
    /// # Errors
    ///
    /// When the directory cannot be made, the file cannot be opened or is not
    /// a SQLite database, or it holds a newer schema.
    pub fn open(path: &Path) -> Result<Self, TriesError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        // Fully durable: a try is written before it runs, and must still be
        // there if the computer stops in the middle.
        let options = crate::sqlite::OpenOptions {
            durability: crate::sqlite::Durability::Full,
            ..Default::default()
        };
        let connection = crate::sqlite::open(path, options)?;
        let version: i64 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version > USER_VERSION {
            return Err(TriesError::Newer(version));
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

    /// The record, writing `now_ms` as the time.
    pub const fn at(&mut self, now_ms: i64) -> TriesAt<'_> {
        TriesAt { db: self, now_ms }
    }
}

/// The record at one moment.
#[derive(Debug)]
pub struct TriesAt<'a> {
    db: &'a mut TriesDb,
    now_ms: i64,
}

fn failed(error: rusqlite::Error) -> RecordError {
    RecordError::Failed(error.to_string())
}

impl TryRecord for TriesAt<'_> {
    fn record(&mut self, playbook: &str, versions: &[&str]) -> Result<u64, RecordError> {
        let change = self
            .db
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(failed)?;
        for version in versions {
            change
                .execute(
                    "INSERT INTO tries (playbook, version, tried_ms) VALUES (?, ?, ?)",
                    rusqlite::params![playbook, version, self.now_ms],
                )
                .map_err(failed)?;
        }
        let count: i64 = change
            .query_row(
                "SELECT count(DISTINCT version) FROM tries WHERE playbook = ?",
                [playbook],
                |row| row.get(0),
            )
            .map_err(failed)?;
        change.commit().map_err(failed)?;
        u64::try_from(count).map_err(|error| RecordError::Failed(error.to_string()))
    }

    fn open_sealed(
        &mut self,
        playbook: &str,
        version: &str,
        from: Date,
    ) -> Result<(), RecordError> {
        self.db
            .connection
            .execute(
                "INSERT INTO sealed_openings (playbook, version, sealed_from, opened_ms) \
                 VALUES (?, ?, ?, ?)",
                rusqlite::params![playbook, version, from.to_string(), self.now_ms],
            )
            .map(|_| ())
            .map_err(|error| match error.sqlite_error_code() {
                Some(ErrorCode::ConstraintViolation) => RecordError::AlreadyOpened,
                _ => failed(error),
            })
    }
}

impl TryHistory for TriesAt<'_> {
    fn first_tries(&self, playbook: &str) -> Result<Vec<(String, i64)>, RecordError> {
        let mut query = self
            .db
            .connection
            .prepare(
                "SELECT version, min(tried_ms) FROM tries WHERE playbook = ? \
                 GROUP BY version ORDER BY min(id)",
            )
            .map_err(failed)?;
        query
            .query_map([playbook], |row| Ok((row.get(0)?, row.get(1)?)))
            .and_then(Iterator::collect)
            .map_err(failed)
    }
}
