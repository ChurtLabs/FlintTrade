//! The Live orders whose outcome is not known, `live_attempts.sqlite`.
//!
//! A Live order is written here before it goes to the broker and removed once
//! the broker has answered. What is left after a crash or a lost answer is an
//! order that may be at the broker without FlintTrade knowing, and it must
//! hold back new orders on its account after a restart too.
//!
//! The accounts that were ever sent an order are kept too, for good: the
//! daily loss limit watches those and no others.
//!
//! So are the brackets not done yet, each as its owner wrote it: an entry
//! whose stop or target still has to be sent must not be forgotten over a
//! restart.
//!
//! So are the stops and targets left with a broker for days, so that each can
//! be cancelled once its position is gone.
//!
//! And what each account was last seen to hold, so that the next start can
//! say what changed while FlintTrade was not looking.
//!
//! And which accounts have the broker's own daily loss exit asked for.
//!
//! And the audit log's records of Live orders until the log has them, so that
//! a crash between an order and its record loses neither.
//!
//! Anything unreadable is an error, never an empty list. Rust owns the schema
//! from the start (`user_version` 1; 2 added what was seen, 3 what brokers
//! keep, 4 their own loss exits, 5 the audit
//! log's records), and a commit waits for the disk.

use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use flinttrade_core::safety::lifecycle::{AttemptNotKept, AttemptRecord, DispatchAttempt};
use rusqlite::{Connection, OptionalExtension as _, params};

use crate::sqlite::{self, Durability, OpenOptions};

/// The database's file name in the workspace.
pub const DB_NAME: &str = "live_attempts.sqlite";

/// The schema version this store writes.
pub const USER_VERSION: i64 = 5;

/// How long a statement waits for a lock. An order waits with it.
const BUSY: Duration = Duration::from_millis(200);

/// The tables: one row for each attempt, whole, as JSON, and one for each
/// account (`adapter:account`) that was sent an order, each bracket, and what each
/// account was last seen to hold.
pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS live_attempts (
    attempt_id TEXT PRIMARY KEY,
    attempt    TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS live_accounts (
    selector TEXT PRIMARY KEY
);
CREATE TABLE IF NOT EXISTS live_brackets (
    bracket_id TEXT PRIMARY KEY,
    bracket    TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS live_seen (
    selector TEXT PRIMARY KEY,
    held     TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS live_kept (
    kept_id  TEXT PRIMARY KEY,
    selector TEXT NOT NULL,
    kept     TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS live_loss_exits (
    selector TEXT PRIMARY KEY,
    asked    TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS live_audit (
    id     INTEGER PRIMARY KEY AUTOINCREMENT,
    record TEXT NOT NULL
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

    /// The accounts a person or an AI has sent an order to, in order.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn accounts(&self) -> Result<Vec<String>, LiveAttemptsError> {
        let mut statement = self
            .connection
            .prepare("SELECT selector FROM live_accounts ORDER BY selector")?;
        let rows = statement.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every bracket not done yet, as it was kept, by its id.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn brackets(&self) -> Result<Vec<(String, String)>, LiveAttemptsError> {
        let mut statement = self
            .connection
            .prepare("SELECT bracket_id, bracket FROM live_brackets ORDER BY bracket_id")?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Keeps the bracket `id` as `text`, or forgets it.
    ///
    /// # Errors
    ///
    /// When SQLite fails; it is then as it was.
    pub fn keep_bracket(&self, id: &str, text: Option<&str>) -> Result<(), LiveAttemptsError> {
        match text {
            Some(text) => self.connection.execute(
                "INSERT INTO live_brackets (bracket_id, bracket) VALUES (?1, ?2)
                 ON CONFLICT (bracket_id) DO UPDATE SET bracket = excluded.bracket",
                [id, text],
            )?,
            None => self
                .connection
                .execute("DELETE FROM live_brackets WHERE bracket_id = ?1", [id])?,
        };
        Ok(())
    }

    /// What the account `selector` was last seen to hold, as it was kept.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn seen(&self, selector: &str) -> Result<Option<String>, LiveAttemptsError> {
        Ok(self
            .connection
            .query_row(
                "SELECT held FROM live_seen WHERE selector = ?1",
                [selector],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Keeps what the account `selector` holds as `text`, or forgets it.
    ///
    /// # Errors
    ///
    /// When SQLite fails; it is then as it was.
    pub fn keep_seen(&self, selector: &str, text: Option<&str>) -> Result<(), LiveAttemptsError> {
        match text {
            Some(text) => self.connection.execute(
                "INSERT INTO live_seen (selector, held) VALUES (?1, ?2)
                 ON CONFLICT (selector) DO UPDATE SET held = excluded.held",
                [selector, text],
            )?,
            None => self
                .connection
                .execute("DELETE FROM live_seen WHERE selector = ?1", [selector])?,
        };
        Ok(())
    }

    /// Every stop or target left with a broker, as it was kept, oldest first.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn kept_exits(&self) -> Result<Vec<String>, LiveAttemptsError> {
        let mut statement = self
            .connection
            .prepare("SELECT kept FROM live_kept ORDER BY rowid")?;
        let rows = statement.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Adds the kept exit `id` on the account `selector` as `text`.
    ///
    /// # Errors
    ///
    /// When SQLite fails, or `id` is there already.
    pub fn add_kept_exit(
        &self,
        id: &str,
        selector: &str,
        text: &str,
    ) -> Result<(), LiveAttemptsError> {
        self.connection.execute(
            "INSERT INTO live_kept (kept_id, selector, kept) VALUES (?1, ?2, ?3)",
            [id, selector, text],
        )?;
        Ok(())
    }

    /// Keeps the kept exit `id` as `text` from here on; whether it is still
    /// there.
    ///
    /// # Errors
    ///
    /// When SQLite fails; it is then as it was.
    pub fn change_kept_exit(&self, id: &str, text: &str) -> Result<bool, LiveAttemptsError> {
        let changed = self.connection.execute(
            "UPDATE live_kept SET kept = ?2 WHERE kept_id = ?1",
            [id, text],
        )?;
        Ok(changed > 0)
    }

    /// Forgets the kept exit `id`.
    ///
    /// # Errors
    ///
    /// When SQLite fails; it is then as it was.
    pub fn forget_kept_exit(&self, id: &str) -> Result<(), LiveAttemptsError> {
        self.connection
            .execute("DELETE FROM live_kept WHERE kept_id = ?1", [id])?;
        Ok(())
    }

    /// Forgets every kept exit on the account `selector`.
    ///
    /// # Errors
    ///
    /// When SQLite fails; they are then as they were.
    pub fn forget_kept_exits(&self, selector: &str) -> Result<(), LiveAttemptsError> {
        self.connection
            .execute("DELETE FROM live_kept WHERE selector = ?1", [selector])?;
        Ok(())
    }

    /// The records the audit log does not have yet, oldest first, each with
    /// its number.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn audit_records(&self) -> Result<Vec<(i64, String)>, LiveAttemptsError> {
        let mut statement = self
            .connection
            .prepare("SELECT id, record FROM live_audit ORDER BY id")?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Keeps `record` until the audit log has it, and answers its number.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn keep_audit_record(&self, record: &str) -> Result<i64, LiveAttemptsError> {
        self.connection
            .execute("INSERT INTO live_audit (record) VALUES (?1)", [record])?;
        Ok(self.connection.last_insert_rowid())
    }

    /// Keeps the record numbered `id` as `record` from here on.
    ///
    /// # Errors
    ///
    /// When SQLite fails; it is then as it was.
    pub fn change_audit_record(&self, id: i64, record: &str) -> Result<(), LiveAttemptsError> {
        self.connection.execute(
            "UPDATE live_audit SET record = ?2 WHERE id = ?1",
            params![id, record],
        )?;
        Ok(())
    }

    /// Forgets the record numbered `id`.
    ///
    /// # Errors
    ///
    /// When SQLite fails; it is then as it was.
    pub fn forget_audit_record(&self, id: i64) -> Result<(), LiveAttemptsError> {
        self.connection
            .execute("DELETE FROM live_audit WHERE id = ?1", [id])?;
        Ok(())
    }

    /// What was asked for of the broker's own daily loss exit on the account
    /// `selector`, as it was kept; `None` when it was not asked for.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn loss_exit(&self, selector: &str) -> Result<Option<String>, LiveAttemptsError> {
        let asked = self.connection.query_row(
            "SELECT asked FROM live_loss_exits WHERE selector = ?1",
            [selector],
            |row| row.get(0),
        );
        Ok(asked.optional()?)
    }

    /// Keeps `text` as what was asked for on the account `selector`; `None`
    /// forgets it.
    ///
    /// # Errors
    ///
    /// When SQLite fails; it is then as it was.
    pub fn keep_loss_exit(
        &self,
        selector: &str,
        text: Option<&str>,
    ) -> Result<(), LiveAttemptsError> {
        match text {
            Some(text) => self.connection.execute(
                "INSERT INTO live_loss_exits (selector, asked) VALUES (?1, ?2)
                 ON CONFLICT (selector) DO UPDATE SET asked = excluded.asked",
                [selector, text],
            )?,
            None => self.connection.execute(
                "DELETE FROM live_loss_exits WHERE selector = ?1",
                [selector],
            )?,
        };
        Ok(())
    }

    fn write(&mut self, attempt: &DispatchAttempt, text: &str) -> rusqlite::Result<()> {
        let write = self.connection.transaction()?;
        write.execute(
            "INSERT INTO live_attempts (attempt_id, attempt) VALUES (?1, ?2)
             ON CONFLICT (attempt_id) DO UPDATE SET attempt = excluded.attempt",
            params![attempt.attempt_id, text],
        )?;
        // One only ever closed by the kill switch was not traded from here.
        if !attempt.emergency {
            write.execute(
                "INSERT OR IGNORE INTO live_accounts (selector) VALUES (?1)",
                [attempt.selector()],
            )?;
        }
        write.commit()
    }
}

impl AttemptRecord for LiveAttemptsDb {
    fn keep(&mut self, attempt: &DispatchAttempt) -> Result<(), AttemptNotKept> {
        let text = serde_json::to_string(attempt).map_err(|_| AttemptNotKept)?;
        self.write(attempt, &text).map_err(|_| AttemptNotKept)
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
