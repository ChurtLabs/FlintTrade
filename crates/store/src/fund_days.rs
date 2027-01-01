//! What foreign and Indian funds bought and sold a day, `fund_days.db`.
//!
//! Upstox gives about the last 45 days, so an older day is only here. A
//! figure is kept with when it was first seen. One that is corrected later
//! gets a row of its own, so a test of a strategy can read the days as they
//! were known at any moment. Times come from the caller: the store reads no
//! clock.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;
use std::str::FromStr as _;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use rusqlite::{Connection, OptionalExtension as _, params};
use time::Date;
use time::format_description::well_known::Iso8601;

/// The database's file name in the workspace.
pub const DB_NAME: &str = "fund_days.db";

/// The schema version this store writes.
pub const USER_VERSION: i64 = 1;

/// The table. Amounts are text, in crore rupees, so none is rounded.
pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS fund_days (
    day     TEXT NOT NULL,
    fund    TEXT NOT NULL CHECK (fund IN ('foreign', 'indian')),
    bought  TEXT NOT NULL,
    sold    TEXT NOT NULL,
    seen_ms INTEGER NOT NULL,
    PRIMARY KEY (day, fund, seen_ms)
) WITHOUT ROWID;
";

/// Whose trades.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fund {
    /// Foreign funds (FII and FPI).
    Foreign,
    /// Indian funds (DII).
    Indian,
}

impl Fund {
    const fn code(self) -> &'static str {
        match self {
            Self::Foreign => "foreign",
            Self::Indian => "indian",
        }
    }
}

/// What was bought and sold, in crore rupees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Traded {
    /// Bought.
    pub bought: Decimal,
    /// Sold.
    pub sold: Decimal,
}

/// The days, each with what foreign and then Indian funds did.
pub type Days = BTreeMap<Date, [Option<Traded>; 2]>;

/// What went wrong.
#[derive(Debug, thiserror::Error)]
pub enum FundDaysError {
    /// SQLite failed: a locked or corrupt file.
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    /// The parent directory could not be made.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// A row is not one this store wrote.
    #[error("fund_days.db has an unreadable row for {0}")]
    Unreadable(String),
    /// The file holds a newer schema than this store knows.
    #[error("fund_days.db has schema version {0}; this FlintTrade knows version 1")]
    Newer(i64),
}

/// The database.
#[derive(Debug)]
pub struct FundDays {
    connection: Connection,
}

impl FundDays {
    /// Opens the database at `path`, making its parent directory and the
    /// table if they are missing.
    ///
    /// # Errors
    ///
    /// When the directory cannot be made, the file cannot be opened or is not
    /// a SQLite database, or it holds a newer schema.
    pub fn open(path: &Path) -> Result<Self, FundDaysError> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let connection = crate::sqlite::open(path, crate::sqlite::OpenOptions::default())?;
        let version: i64 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version > USER_VERSION {
            return Err(FundDaysError::Newer(version));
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

    /// Keeps the figures seen at `seen`, and answers how many were new or
    /// different from the last ones kept. All are kept, or none.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn keep(
        &mut self,
        figures: &[(Date, Fund, Traded)],
        seen: IstDateTime,
    ) -> Result<usize, FundDaysError> {
        let change = self.connection.transaction()?;
        let mut kept = 0;
        for (day, fund, traded) in figures {
            let day = day.to_string();
            let amounts = (
                traded.bought.normalize().to_string(),
                traded.sold.normalize().to_string(),
            );
            let last: Option<(String, String)> = change
                .query_row(
                    "SELECT bought, sold FROM fund_days WHERE day = ? AND fund = ?
                     ORDER BY seen_ms DESC LIMIT 1",
                    params![day, fund.code()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            if last.as_ref() != Some(&amounts) {
                kept += change.execute(
                    "INSERT OR REPLACE INTO fund_days VALUES (?, ?, ?, ?, ?)",
                    params![day, fund.code(), amounts.0, amounts.1, seen.unix_millis()],
                )?;
            }
        }
        change.commit()?;
        Ok(kept)
    }

    /// The days from `from` on, as they were known at `as_of`.
    ///
    /// # Errors
    ///
    /// When SQLite fails, or a row can't be read.
    pub fn since(&self, from: Date, as_of: IstDateTime) -> Result<Days, FundDaysError> {
        let mut statement = self.connection.prepare(
            "SELECT day, fund, bought, sold FROM fund_days
             WHERE day >= ? AND seen_ms <= ? ORDER BY day, fund, seen_ms",
        )?;
        let mut rows = statement.query(params![from.to_string(), as_of.unix_millis()])?;
        let mut days = Days::new();
        while let Some(row) = rows.next()? {
            let text: String = row.get(0)?;
            let amount = |at| {
                let amount: String = row.get(at)?;
                Decimal::from_str(&amount).map_err(|_| FundDaysError::Unreadable(text.clone()))
            };
            let traded = Traded {
                bought: amount(2)?,
                sold: amount(3)?,
            };
            let day = Date::parse(&text, &Iso8601::DATE)
                .map_err(|_| FundDaysError::Unreadable(text.clone()))?;
            let at = usize::from(row.get::<_, String>(1)? == Fund::Indian.code());
            // The latest seen comes last.
            days.entry(day).or_default()[at] = Some(traded);
        }
        Ok(days)
    }
}
