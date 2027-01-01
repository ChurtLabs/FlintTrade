//! What the user's strategies did on the Practice account,
//! `strategy_record.db`.
//!
//! One row for each of a strategy's own fills and refused entries, with the
//! saved version and the settings it ran with. It is apart from the Practice
//! account on purpose: starting that account afresh does not wipe a
//! strategy's record, and the database itself refuses to change or remove a
//! row, so a bad week stays in it.
//!
//! [`flinttrade_core::journal::forward`] turns the rows into trades and a
//! score. Times come from the caller: the store reads no clock.

use std::fs;
use std::io;
use std::path::Path;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::journal::forward::{Event, What};
use rusqlite::{Connection, Row, params};
use serde_json::Value;
use time::OffsetDateTime;

/// The database's file name in the workspace.
pub const DB_NAME: &str = "strategy_record.db";

/// The schema version this store writes.
pub const USER_VERSION: i64 = 1;

/// The table, and the triggers that keep its rows.
pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS events (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    run         TEXT NOT NULL,
    strategy_id INTEGER NOT NULL,
    version     INTEGER NOT NULL,
    name        TEXT NOT NULL,
    settings    TEXT NOT NULL,
    exchange    TEXT NOT NULL,
    symbol      TEXT NOT NULL,
    product     TEXT NOT NULL,
    at_ms       INTEGER NOT NULL,
    kind        TEXT NOT NULL CHECK (kind IN ('filled', 'refused')),
    side        TEXT CHECK (side IN ('buy', 'sell')),
    units       TEXT,
    price       TEXT,
    charges     TEXT,
    reason      TEXT NOT NULL,
    CHECK (kind = 'refused' OR (side IS NOT NULL AND units IS NOT NULL AND charges IS NOT NULL))
);
CREATE INDEX IF NOT EXISTS events_by_strategy ON events (strategy_id, id);
CREATE TRIGGER IF NOT EXISTS events_keep BEFORE DELETE ON events
BEGIN SELECT RAISE(ABORT, 'a strategy''s record is permanent'); END;
CREATE TRIGGER IF NOT EXISTS events_fixed BEFORE UPDATE ON events
BEGIN SELECT RAISE(ABORT, 'a strategy''s record is permanent'); END;
";

/// What went wrong.
#[derive(Debug, thiserror::Error)]
pub enum RecordError {
    /// SQLite failed: a locked or corrupt file.
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    /// The parent directory could not be made.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// The file holds a newer schema than this store knows.
    #[error("strategy_record.db has schema version {0}; this FlintTrade knows version 1")]
    Newer(i64),
    /// A row that this store did not write.
    #[error("the record has a row that can't be read: {0}")]
    Unreadable(i64),
}

/// A `Result` with [`RecordError`].
pub type Result<T> = std::result::Result<T, RecordError>;

/// What ran: a saved version with its settings, on one contract.
#[derive(Debug, Clone, PartialEq)]
pub struct Ran {
    /// The saved strategy.
    pub strategy: i64,
    /// Its version.
    pub version: i64,
    /// Its name then.
    pub name: String,
    /// The settings that were changed for the run.
    pub settings: Value,
    /// The exchange.
    pub exchange: String,
    /// The contract.
    pub symbol: String,
    /// The product, by code.
    pub product: String,
}

/// The record's database.
#[derive(Debug)]
pub struct StrategyRecordDb {
    connection: Connection,
}

impl StrategyRecordDb {
    /// Opens the database at `path`, making its parent directory and the
    /// table if they are missing.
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
            return Err(RecordError::Newer(version));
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

    /// Adds `event` of `ran`.
    ///
    /// # Errors
    ///
    /// When it could not be written.
    pub fn add(&self, ran: &Ran, event: &Event) -> Result<()> {
        let (kind, side, units, price, charges, reason) = match &event.what {
            What::Filled {
                is_buy,
                units,
                price,
                charges,
                reason,
            } => (
                "filled",
                Some(if *is_buy { "buy" } else { "sell" }),
                Some(units.normalize().to_string()),
                price.map(|price| price.normalize().to_string()),
                Some(charges.normalize().to_string()),
                reason,
            ),
            What::Refused { code } => ("refused", None, None, None, None, code),
        };
        let at = event.at.as_offset().unix_timestamp_nanos() / 1_000_000;
        self.connection.execute(
            "INSERT INTO events (run, strategy_id, version, name, settings, exchange, symbol,
                                 product, at_ms, kind, side, units, price, charges, reason)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![
                event.run,
                ran.strategy,
                ran.version,
                ran.name,
                ran.settings.to_string(),
                ran.exchange,
                ran.symbol,
                ran.product,
                i64::try_from(at).unwrap_or(i64::MAX),
                kind,
                side,
                units,
                price,
                charges,
                reason,
            ],
        )?;
        Ok(())
    }

    /// Everything kept of `strategy`, oldest first, grouped by what ran: the
    /// group that did something last comes first.
    ///
    /// # Errors
    ///
    /// When it could not be read.
    pub fn of(&self, strategy: i64) -> Result<Vec<(Ran, Vec<Event>)>> {
        let mut query = self.connection.prepare(
            "SELECT id, version, name, settings, exchange, symbol, product,
                    run, at_ms, kind, side, units, price, charges, reason
             FROM events WHERE strategy_id = ? ORDER BY id",
        )?;
        let mut rows = query.query([strategy])?;
        let mut groups: Vec<(Ran, Vec<Event>)> = Vec::new();
        while let Some(row) = rows.next()? {
            let (ran, event) = read(strategy, row)?;
            let is_same = |(other, _): &(Ran, Vec<Event>)| {
                (&other.settings, &other.exchange, &other.symbol)
                    == (&ran.settings, &ran.exchange, &ran.symbol)
                    && (other.version, &other.product) == (ran.version, &ran.product)
            };
            let mut group = match groups.iter().position(is_same) {
                Some(index) => groups.remove(index),
                None => (ran, Vec::new()),
            };
            group.1.push(event);
            groups.insert(0, group);
        }
        Ok(groups)
    }
}

fn read(strategy: i64, row: &Row<'_>) -> Result<(Ran, Event)> {
    let id: i64 = row.get(0)?;
    let unreadable = || RecordError::Unreadable(id);
    let number = |column: usize| -> Result<Option<Decimal>> {
        let text: Option<String> = row.get(column)?;
        text.map(|text| text.parse().map_err(|_| unreadable()))
            .transpose()
    };
    let settings: String = row.get(3)?;
    let ran = Ran {
        strategy,
        version: row.get(1)?,
        name: row.get(2)?,
        settings: serde_json::from_str(&settings).map_err(|_| unreadable())?,
        exchange: row.get(4)?,
        symbol: row.get(5)?,
        product: row.get(6)?,
    };
    let at = i128::from(row.get::<_, i64>(8)?) * 1_000_000;
    let at = OffsetDateTime::from_unix_timestamp_nanos(at).map_err(|_| unreadable())?;
    let reason: String = row.get(14)?;
    let what = if row.get::<_, String>(9)? == "refused" {
        What::Refused { code: reason }
    } else {
        What::Filled {
            is_buy: row.get::<_, String>(10)? == "buy",
            units: number(11)?.ok_or_else(unreadable)?,
            price: number(12)?,
            charges: number(13)?.unwrap_or_default(),
            reason,
        }
    };
    let event = Event {
        run: row.get(7)?,
        at: IstDateTime::from_offset(at),
        what,
    };
    Ok((ran, event))
}
