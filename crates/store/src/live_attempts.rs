//! The Live orders whose outcome is not known, `live_attempts.sqlite`.
//!
//! A Live order is written here before it goes to the broker and removed once
//! the broker has answered. What is left after a crash or a lost answer is an
//! order that may be at the broker without FlintTrade knowing, and it must
//! hold back new orders on its account after a restart too.
//!
//! Anything unreadable is an error, never an empty list. Rust owns the schema
//! from the start (`user_version` 1), and a commit waits for the disk.

use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use flinttrade_core::safety::lifecycle::{AttemptNotKept, AttemptRecord, DispatchAttempt};
use rusqlite::{Connection, params};

use crate::sqlite::{self, Durability, OpenOptions};

/// The database's file name in the workspace.
pub const DB_NAME: &str = "live_attempts.sqlite";

/// The schema version this store writes.
pub const USER_VERSION: i64 = 1;

/// How long a statement waits for a lock. An order waits with it.
const BUSY: Duration = Duration::from_millis(200);

/// The table: one row for each attempt, whole, as JSON.
pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS live_attempts (
    attempt_id TEXT PRIMARY KEY,
    attempt    TEXT NOT NULL
);
";

/// What went wrong.
#[derive(Debug, thiserror::Error)]
pub enum LiveAttemptsError {
    /// SQLite failed: a locked or corrupt file.
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    /// The parent directory could not be made.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// A saved attempt does not read.
    #[error("live_attempts.sqlite holds an unreadable order")]
    Unreadable,
    /// The file holds a newer schema than this store knows.
    #[error(
        "live_attempts.sqlite has schema version {0}; this FlintTrade knows version {USER_VERSION}"
    )]
    Newer(i64),
}

/// The attempts' database.
#[derive(Debug)]
pub struct LiveAttemptsDb {
    connection: Connection,
}

impl LiveAttemptsDb {
    /// Opens the database at `path`, making its parent directory and the
    /// table if they are missing.
    ///
    /// # Errors
    ///
    /// When the directory cannot be made, the file cannot be opened or is not
    /// a SQLite database, or it holds a newer schema.
    pub fn open(path: &Path) -> Result<Self, LiveAttemptsError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let connection = sqlite::open(
            path,
            OpenOptions {
                durability: Durability::Full,
                cache_size_kib: 1_024,
                ..OpenOptions::default()
            },
        )?;
        connection.busy_timeout(BUSY)?;
        let version: i64 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version > USER_VERSION {
            return Err(LiveAttemptsError::Newer(version));
        }
        if version < USER_VERSION {
            connection.execute_batch(&format!(
                "BEGIN; {SCHEMA} PRAGMA user_version = {USER_VERSION}; COMMIT;"
            ))?;
        }
        Ok(Self { connection })
    }

    /// The connection, for tests and checks.
    #[must_use]
    pub const fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Every attempt kept, oldest first.
    ///
    /// # Errors
    ///
    /// When SQLite fails or one does not read.
    pub fn kept(&self) -> Result<Vec<DispatchAttempt>, LiveAttemptsError> {
        let mut statement = self
            .connection
            .prepare("SELECT attempt_id, attempt FROM live_attempts ORDER BY attempt_id")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (id, text) = row?;
            serde_json::from_str::<DispatchAttempt>(&text)
                .ok()
                .filter(|attempt| attempt.attempt_id == id)
                .ok_or(LiveAttemptsError::Unreadable)
        })
        .collect()
    }
}

impl AttemptRecord for LiveAttemptsDb {
    fn keep(&mut self, attempt: &DispatchAttempt) -> Result<(), AttemptNotKept> {
        let text = serde_json::to_string(attempt).map_err(|_| AttemptNotKept)?;
        self.connection
            .execute(
                "INSERT INTO live_attempts (attempt_id, attempt) VALUES (?1, ?2)
                 ON CONFLICT (attempt_id) DO UPDATE SET attempt = excluded.attempt",
                params![attempt.attempt_id, text],
            )
            .map(|_| ())
            .map_err(|_| AttemptNotKept)
    }

    fn forget(&mut self, attempt_id: &str) -> Result<(), AttemptNotKept> {
        self.connection
            .execute(
                "DELETE FROM live_attempts WHERE attempt_id = ?1",
                [attempt_id],
            )
            .map(|_| ())
            .map_err(|_| AttemptNotKept)
    }
}
