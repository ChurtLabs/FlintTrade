//! The download watchlist's database, `watchlist.db`.
//!
//! The table is the one `flinttrade_historical.watchlist` created and every
//! statement is the one it ran, so Rust and Python read and write the same
//! file. A symbol and an exchange are stored in upper case
//! ([`flinttrade_core::history::watchlist::key_text`]); the interval is
//! stored as given, and the column's `TEXT` affinity turns a number into its
//! text, as SQLite always has.

use std::fs;
use std::io;
use std::path::Path;

use flinttrade_core::history::watchlist::key_text;
use rusqlite::Connection;
use rusqlite::types::Value;

/// The database's file name in the workspace.
pub const DB_NAME: &str = "watchlist.db";

/// The table, exactly as the Python watchlist created it.
pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS watchlist (
    symbol      TEXT NOT NULL,
    exchange    TEXT NOT NULL,
    interval    TEXT NOT NULL DEFAULT '1d',
    enabled     INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY (symbol, exchange)
)
";

const UPSERT: &str = "
            INSERT INTO watchlist (symbol, exchange, interval, enabled)
            VALUES (?, ?, ?, 1)
            ON CONFLICT(symbol, exchange) DO UPDATE SET
                interval = excluded.interval,
                enabled  = 1
            ";

/// One row as stored. A row written by anything but the watchlist may hold
/// any SQLite value, so each column comes back as one.
#[derive(Debug, Clone, PartialEq)]
pub struct WatchlistRow {
    /// The symbol, in upper case when the watchlist wrote it.
    pub symbol: Value,
    /// The exchange, in upper case when the watchlist wrote it.
    pub exchange: Value,
    /// The interval, as text when the watchlist wrote it.
    pub interval: Value,
    /// Whether the row is downloaded: the stored value's Python truth.
    pub enabled: bool,
}

/// What went wrong.
#[derive(Debug, thiserror::Error)]
pub enum WatchlistError {
    /// SQLite failed: a constraint (`NOT NULL`), a locked or corrupt file.
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    /// The parent directory could not be made.
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl WatchlistError {
    /// Whether SQLite refused the write for a constraint, as Python's
    /// `sqlite3.IntegrityError`.
    #[must_use]
    pub fn is_constraint(&self) -> bool {
        matches!(self, Self::Sqlite(rusqlite::Error::SqliteFailure(e, _)) if e.code == rusqlite::ErrorCode::ConstraintViolation)
    }
}

/// A `Result` with [`WatchlistError`].
pub type Result<T> = std::result::Result<T, WatchlistError>;

/// Python's `bool()` of a value `sqlite3` read.
fn truth(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Integer(i) => *i != 0,
        Value::Real(f) => *f != 0.0,
        Value::Text(t) => !t.is_empty(),
        Value::Blob(b) => !b.is_empty(),
    }
}

/// The download watchlist.
#[derive(Debug)]
pub struct WatchlistDb {
    connection: Connection,
}

impl WatchlistDb {
    /// Opens the watchlist at `path` with the backend's pragmas, making its
    /// parent directory and the table if they are missing. A DuckDB file
    /// left from before the SQLite move is moved aside, as Python's
    /// `open_sqlite` does.
    ///
    /// # Errors
    ///
    /// When the directory cannot be made, or the file cannot be opened or is
    /// not a SQLite database.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let connection =
            crate::sqlite::open_recovering(path, crate::sqlite::OpenOptions::default())?;
        connection.execute(SCHEMA, [])?;
        Ok(Self { connection })
    }

    /// The connection, for tests and checks.
    #[must_use]
    pub const fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Adds a row, or sets an existing row's interval and enables it. The
    /// symbol and exchange are stored in upper case.
    ///
    /// # Errors
    ///
    /// SQLite's refusal: a `NULL` interval breaks its `NOT NULL`.
    pub fn add(&self, symbol: &str, exchange: &str, interval: &Value) -> Result<()> {
        self.connection.execute(
            UPSERT,
            rusqlite::params![key_text(symbol), key_text(exchange), interval],
        )?;
        Ok(())
    }

    /// Removes a row; a row not there is no error.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn remove(&self, symbol: &str, exchange: &str) -> Result<()> {
        self.connection.execute(
            "DELETE FROM watchlist WHERE symbol = ? AND exchange = ?",
            [key_text(symbol), key_text(exchange)],
        )?;
        Ok(())
    }

    /// Enables or disables a row; a row not there is no error.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn toggle(&self, symbol: &str, exchange: &str, enabled: bool) -> Result<()> {
        self.connection.execute(
            "UPDATE watchlist SET enabled = ? WHERE symbol = ? AND exchange = ?",
            rusqlite::params![i64::from(enabled), key_text(symbol), key_text(exchange)],
        )?;
        Ok(())
    }

    /// Every row, enabled or not, in the table's order.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn list(&self) -> Result<Vec<WatchlistRow>> {
        self.rows("SELECT symbol, exchange, interval, enabled FROM watchlist")
    }

    /// The rows stored with `enabled = 1`, in the table's order.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn enabled(&self) -> Result<Vec<WatchlistRow>> {
        self.rows("SELECT symbol, exchange, interval, 1 FROM watchlist WHERE enabled = 1")
    }

    fn rows(&self, sql: &str) -> Result<Vec<WatchlistRow>> {
        let mut statement = self.connection.prepare(sql)?;
        let rows = statement.query_map([], |row| {
            Ok(WatchlistRow {
                symbol: row.get(0)?,
                exchange: row.get(1)?,
                interval: row.get(2)?,
                enabled: truth(&row.get::<_, Value>(3)?),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
