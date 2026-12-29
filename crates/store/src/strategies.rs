//! The user's saved strategies, `strategies.db`.
//!
//! `strategies` holds one row for each strategy, and `strategy_versions` the
//! whole file each time it was saved, so any earlier version can be opened
//! again. `strategy_origins` keeps what an import was made from: the text of
//! the other platform and the report on each of its lines. The database
//! itself refuses to change or remove a saved version or an original.
//! Removing a strategy only takes it off the list, and it can be brought
//! back.
//!
//! Times are milliseconds since the Unix epoch and come from the caller: the
//! store reads no clock. Nothing here starts a strategy or places an order.

use std::fs;
use std::io;
use std::path::Path;

use flinttrade_strategy::StrategyFile;
use flinttrade_strategy::file::{MAX_FILE_BYTES, Problem};
use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior};
use serde::Serialize;
use serde_json::Value;

/// The database's file name in the workspace.
pub const DB_NAME: &str = "strategies.db";

/// The schema version this store writes.
pub const USER_VERSION: i64 = 1;

/// The tables, and the triggers that keep what was saved.
pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS strategies (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT NOT NULL,
    latest     INTEGER NOT NULL,
    created_ms INTEGER NOT NULL,
    updated_ms INTEGER NOT NULL,
    removed_ms INTEGER
);
CREATE TABLE IF NOT EXISTS strategy_versions (
    strategy_id INTEGER NOT NULL REFERENCES strategies (id),
    number      INTEGER NOT NULL,
    file        TEXT NOT NULL,
    saved_ms    INTEGER NOT NULL,
    PRIMARY KEY (strategy_id, number)
);
CREATE TABLE IF NOT EXISTS strategy_origins (
    strategy_id INTEGER NOT NULL PRIMARY KEY REFERENCES strategies (id),
    platform    TEXT NOT NULL,
    source      TEXT NOT NULL,
    report      TEXT NOT NULL
);
CREATE TRIGGER IF NOT EXISTS versions_keep BEFORE DELETE ON strategy_versions
BEGIN SELECT RAISE(ABORT, 'saved versions are permanent'); END;
CREATE TRIGGER IF NOT EXISTS versions_fixed BEFORE UPDATE ON strategy_versions
BEGIN SELECT RAISE(ABORT, 'saved versions are permanent'); END;
CREATE TRIGGER IF NOT EXISTS versions_once BEFORE INSERT ON strategy_versions
WHEN EXISTS (SELECT 1 FROM strategy_versions
             WHERE strategy_id = NEW.strategy_id AND number = NEW.number)
BEGIN SELECT RAISE(ABORT, 'saved versions are permanent'); END;
CREATE TRIGGER IF NOT EXISTS origins_keep BEFORE DELETE ON strategy_origins
BEGIN SELECT RAISE(ABORT, 'originals are permanent'); END;
CREATE TRIGGER IF NOT EXISTS origins_fixed BEFORE UPDATE ON strategy_origins
BEGIN SELECT RAISE(ABORT, 'originals are permanent'); END;
CREATE TRIGGER IF NOT EXISTS origins_once BEFORE INSERT ON strategy_origins
WHEN EXISTS (SELECT 1 FROM strategy_origins WHERE strategy_id = NEW.strategy_id)
BEGIN SELECT RAISE(ABORT, 'originals are permanent'); END;
";

/// What went wrong.
#[derive(Debug, thiserror::Error)]
pub enum StrategiesError {
    /// SQLite failed: a locked or corrupt file.
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    /// The parent directory could not be made.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The file holds a newer schema than this store knows.
    #[error("strategies.db has schema version {0}; this FlintTrade knows version 1")]
    Newer(i64),
    /// No strategy or version has this number, or the strategy was removed.
    #[error("there is no such strategy or version")]
    NotFound,
    /// Someone saved a newer version in the meantime.
    #[error("this strategy was changed elsewhere; its latest version is {latest}")]
    Changed {
        /// The newest version now.
        latest: i64,
    },
    /// The strategy does not pass its checks, so it could not be read back.
    #[error("the strategy has mistakes: {}", list(.0))]
    Problems(Vec<Problem>),
    /// The original is larger than 4 MB.
    #[error("the original is larger than 4 MB")]
    TooLarge,
    /// The report kept with an original could not be read.
    #[error("the import's report could not be read: {0}")]
    Report(#[from] serde_json::Error),
}

fn list(problems: &[Problem]) -> String {
    let texts: Vec<String> = problems.iter().map(ToString::to_string).collect();
    texts.join("; ")
}

/// A `Result` with [`StrategiesError`].
pub type Result<T> = std::result::Result<T, StrategiesError>;

/// What an import was made from.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Origin {
    /// The platform's short name, such as `pine`.
    pub platform: String,
    /// The text as it was imported, byte for byte.
    pub source: String,
    /// The report the import gave on it.
    pub report: Value,
}

/// A strategy in the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Summary {
    /// Its number, never used again for another.
    pub id: i64,
    /// Its name in the latest version.
    pub name: String,
    /// The latest version. The first is 1.
    pub latest: i64,
    /// The platform it was imported from, if it was.
    pub platform: Option<String>,
    /// When it was first saved.
    pub created_ms: i64,
    /// When the latest version was saved.
    pub updated_ms: i64,
}

/// One saved version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Version {
    /// Its number.
    pub number: i64,
    /// When it was saved.
    pub saved_ms: i64,
}

/// The saved strategies.
#[derive(Debug)]
pub struct StrategiesDb {
    connection: Connection,
}

const SUMMARY: &str = "SELECT id, name, latest, platform, created_ms, updated_ms \
     FROM strategies LEFT JOIN strategy_origins ON strategy_id = id";

fn summary(row: &Row<'_>) -> rusqlite::Result<Summary> {
    Ok(Summary {
        id: row.get(0)?,
        name: row.get(1)?,
        latest: row.get(2)?,
        platform: row.get(3)?,
        created_ms: row.get(4)?,
        updated_ms: row.get(5)?,
    })
}

impl StrategiesDb {
    /// Opens the database at `path`, making its parent directory and the
    /// tables if they are missing.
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
        // Fully durable: a strategy that was saved is still there if the
        // computer stops in the next moment.
        let options = crate::sqlite::OpenOptions {
            durability: crate::sqlite::Durability::Full,
            ..Default::default()
        };
        let connection = crate::sqlite::open(path, options)?;
        let version: i64 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version > USER_VERSION {
            return Err(StrategiesError::Newer(version));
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

    /// Saves a new strategy as its version 1, with what it was imported from,
    /// and gives its number.
    ///
    /// # Errors
    ///
    /// When the strategy has mistakes, the original is too large, or SQLite
    /// fails. Nothing is saved then.
    pub fn create(
        &mut self,
        file: &StrategyFile,
        origin: Option<&Origin>,
        now_ms: i64,
    ) -> Result<i64> {
        let text = file.to_json().map_err(StrategiesError::Problems)?;
        if origin.is_some_and(|origin| origin.source.len() > MAX_FILE_BYTES) {
            return Err(StrategiesError::TooLarge);
        }
        let change = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        change.execute(
            "INSERT INTO strategies (name, latest, created_ms, updated_ms) VALUES (?, 1, ?, ?)",
            rusqlite::params![file.name, now_ms, now_ms],
        )?;
        let id = change.last_insert_rowid();
        change.execute(
            "INSERT INTO strategy_versions (strategy_id, number, file, saved_ms) \
             VALUES (?, 1, ?, ?)",
            rusqlite::params![id, text, now_ms],
        )?;
        if let Some(origin) = origin {
            change.execute(
                "INSERT INTO strategy_origins (strategy_id, platform, source, report) \
                 VALUES (?, ?, ?, ?)",
                rusqlite::params![
                    id,
                    origin.platform,
                    origin.source,
                    origin.report.to_string()
                ],
            )?;
        }
        change.commit()?;
        Ok(id)
    }

    /// Saves a change made on version `after` as the next version and gives
    /// its number. A file that is the same as the latest version adds none.
    ///
    /// # Errors
    ///
    /// [`StrategiesError::Changed`] when `after` is no longer the latest
    /// version, so nobody's change is hidden by another; or when the strategy
    /// has mistakes, is not there, or SQLite fails.
    pub fn save(&mut self, id: i64, after: i64, file: &StrategyFile, now_ms: i64) -> Result<i64> {
        let text = file.to_json().map_err(StrategiesError::Problems)?;
        let change = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let latest = latest(&change, id)?;
        if latest != after {
            return Err(StrategiesError::Changed { latest });
        }
        if stored(&change, id, latest)? == text {
            return Ok(latest);
        }
        let number = latest + 1;
        change.execute(
            "INSERT INTO strategy_versions (strategy_id, number, file, saved_ms) \
             VALUES (?, ?, ?, ?)",
            rusqlite::params![id, number, text, now_ms],
        )?;
        change.execute(
            "UPDATE strategies SET name = ?, latest = ?, updated_ms = ? WHERE id = ?",
            rusqlite::params![file.name, number, now_ms, id],
        )?;
        change.commit()?;
        Ok(number)
    }

    /// One version of a strategy, or the latest.
    ///
    /// # Errors
    ///
    /// When it is not there or was removed, or the saved text no longer reads
    /// as a strategy.
    pub fn load(&self, id: i64, version: Option<i64>) -> Result<StrategyFile> {
        let latest = latest(&self.connection, id)?;
        let text = stored(&self.connection, id, version.unwrap_or(latest))?;
        StrategyFile::from_json(&text).map_err(StrategiesError::Problems)
    }

    /// Every version of a strategy, the newest first.
    ///
    /// # Errors
    ///
    /// When the strategy is not there or was removed, or SQLite fails.
    pub fn versions(&self, id: i64) -> Result<Vec<Version>> {
        latest(&self.connection, id)?;
        let mut statement = self.connection.prepare(
            "SELECT number, saved_ms FROM strategy_versions \
             WHERE strategy_id = ? ORDER BY number DESC",
        )?;
        let rows = statement.query_map([id], |row| {
            Ok(Version {
                number: row.get(0)?,
                saved_ms: row.get(1)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// What a strategy was imported from; `None` for one made here.
    ///
    /// # Errors
    ///
    /// When the strategy is not there or was removed, or SQLite fails.
    pub fn origin(&self, id: i64) -> Result<Option<Origin>> {
        latest(&self.connection, id)?;
        let row: Option<(String, String, String)> = self
            .connection
            .query_row(
                "SELECT platform, source, report FROM strategy_origins WHERE strategy_id = ?",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        row.map(|(platform, source, report)| {
            Ok(Origin {
                platform,
                source,
                report: serde_json::from_str(&report)?,
            })
        })
        .transpose()
    }

    /// The strategies, the one saved last first.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn list(&self) -> Result<Vec<Summary>> {
        self.summaries("removed_ms IS NULL ORDER BY updated_ms DESC, id DESC")
    }

    /// The strategies that were removed, the last one first.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn removed(&self) -> Result<Vec<Summary>> {
        self.summaries("removed_ms IS NOT NULL ORDER BY removed_ms DESC, id DESC")
    }

    fn summaries(&self, which: &str) -> Result<Vec<Summary>> {
        let mut statement = self
            .connection
            .prepare(&format!("{SUMMARY} WHERE {which}"))?;
        let rows = statement.query_map([], summary)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Takes a strategy off the list. Its versions stay.
    ///
    /// # Errors
    ///
    /// When it is not there or was removed already, or SQLite fails.
    pub fn remove(&self, id: i64, now_ms: i64) -> Result<()> {
        found(self.connection.execute(
            "UPDATE strategies SET removed_ms = ? WHERE id = ? AND removed_ms IS NULL",
            [now_ms, id],
        )?)
    }

    /// Brings a removed strategy back.
    ///
    /// # Errors
    ///
    /// When no removed strategy has this number, or SQLite fails.
    pub fn restore(&self, id: i64) -> Result<()> {
        found(self.connection.execute(
            "UPDATE strategies SET removed_ms = NULL WHERE id = ? AND removed_ms IS NOT NULL",
            [id],
        )?)
    }
}

const fn found(rows: usize) -> Result<()> {
    if rows == 0 {
        Err(StrategiesError::NotFound)
    } else {
        Ok(())
    }
}

/// The latest version of a strategy that is on the list.
fn latest(connection: &Connection, id: i64) -> Result<i64> {
    connection
        .query_row(
            "SELECT latest FROM strategies WHERE id = ? AND removed_ms IS NULL",
            [id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(StrategiesError::NotFound)
}

fn stored(connection: &Connection, id: i64, version: i64) -> Result<String> {
    connection
        .query_row(
            "SELECT file FROM strategy_versions WHERE strategy_id = ? AND number = ?",
            [id, version],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(StrategiesError::NotFound)
}
