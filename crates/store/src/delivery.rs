//! How much of each share's trading was delivered, kept with when it was
//! known.
//!
//! As with the candles ([`crate::candles`]), a figure NSE later corrects is
//! not overwritten, and reading "as of" a moment gives what was known then.
//! NSE does not say when it publishes a day's file, only that it is that
//! evening, so a figure counts as known from the midnight after its day, or
//! from its download when that was sooner.

use std::path::Path;

use duckdb::{Connection, params};
use flinttrade_core::data::nse_delivery::Delivery;
use flinttrade_core::ist::IstDateTime;
use time::format_description::well_known::Iso8601;
use time::{Date, Time};

use crate::candles::{CANDLES_DIR, CandlesError};
use crate::files::create_private_folders;

const FILE: &str = "delivery.duckdb";

type Result<T> = std::result::Result<T, CandlesError>;

/// One share's trading on one day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivered {
    /// The day.
    pub day: Date,
    /// The series it traded in.
    pub series: String,
    /// The shares traded.
    pub traded: u64,
    /// The shares delivered; `None` when NSE gave no figure.
    pub delivered: Option<u64>,
}

/// The delivery figures of one workspace, beside its candles.
#[derive(Debug)]
pub struct Deliveries {
    connection: Connection,
}

fn known_at(day: Date, fetched_at: IstDateTime) -> IstDateTime {
    day.next_day()
        .map(|next| IstDateTime::new(next, Time::MIDNIGHT))
        .filter(|next| next.unix_millis() < fetched_at.unix_millis())
        .unwrap_or(fetched_at)
}

impl Deliveries {
    /// The figures of the workspace at `workspace`, made when not there.
    ///
    /// # Errors
    ///
    /// When they cannot be made or opened.
    pub fn open(workspace: &Path) -> Result<Self> {
        let folder = workspace.join(CANDLES_DIR);
        create_private_folders(&folder)?;
        let connection = Connection::open(folder.join(FILE))?;
        connection.execute_batch(
            "SET threads = 1; SET memory_limit = '256MB';
             SET autoinstall_known_extensions = false;
             CREATE TABLE IF NOT EXISTS deliveries (
                 day DATE NOT NULL, symbol VARCHAR NOT NULL, series VARCHAR NOT NULL,
                 traded UBIGINT NOT NULL, delivered UBIGINT,
                 known_at BIGINT NOT NULL, fetched_at BIGINT NOT NULL);
             CREATE TABLE IF NOT EXISTS files (
                 day DATE NOT NULL, fetched_at BIGINT NOT NULL);",
        )?;
        Ok(Self { connection })
    }

    /// Keeps the figures of `day` as downloaded at `fetched_at`, all of them
    /// or none; no `rows` for a day NSE did not trade. Those the same as the
    /// last held are not kept again.
    ///
    /// # Errors
    ///
    /// When the database refuses it; nothing is then kept.
    pub fn save(&mut self, day: Date, fetched_at: IstDateTime, rows: &[Delivery]) -> Result<()> {
        let fetched = fetched_at.unix_millis();
        let text = day.to_string();
        let transaction = self.connection.transaction()?;
        transaction.execute_batch(
            "CREATE OR REPLACE TEMP TABLE incoming (
                 symbol VARCHAR, series VARCHAR, traded UBIGINT, delivered UBIGINT);",
        )?;
        {
            let mut incoming = transaction.appender("incoming")?;
            for row in rows {
                incoming.append_row(params![row.symbol, row.series, row.traded, row.delivered])?;
            }
            incoming.flush()?;
        }
        transaction.execute(
            "CREATE OR REPLACE TEMP TABLE held AS
                 SELECT DISTINCT ON (symbol, series) * FROM deliveries WHERE day = ?::DATE
                 ORDER BY symbol, series, known_at DESC, fetched_at DESC",
            params![text],
        )?;
        transaction.execute(
            "INSERT INTO deliveries
             SELECT ?::DATE, n.symbol, n.series, n.traded, n.delivered,
                 CASE WHEN h.symbol IS NULL THEN ? ELSE ? END, ?
             FROM incoming n LEFT JOIN held h USING (symbol, series)
             WHERE h.symbol IS NULL OR h.traded <> n.traded
                 OR h.delivered IS DISTINCT FROM n.delivered",
            params![
                text,
                known_at(day, fetched_at).unix_millis(),
                fetched,
                fetched
            ],
        )?;
        transaction.execute(
            "INSERT INTO files VALUES (?::DATE, ?)",
            params![text, fetched],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// `symbol`'s figures for `days`, both included, in order, each as it
    /// was known at `as_of`.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn read(
        &self,
        symbol: &str,
        days: (Date, Date),
        as_of: IstDateTime,
    ) -> Result<Vec<Delivered>> {
        let mut statement = self.connection.prepare(
            "SELECT DISTINCT ON (day, series) day::VARCHAR, series, traded, delivered
             FROM deliveries
             WHERE symbol = ? AND day BETWEEN ?::DATE AND ?::DATE AND known_at <= ?
             ORDER BY day, series, known_at DESC, fetched_at DESC",
        )?;
        let mut rows = statement.query(params![
            symbol,
            days.0.to_string(),
            days.1.to_string(),
            as_of.unix_millis()
        ])?;
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            found.push(Delivered {
                day: day(&row.get::<_, String>(0)?)?,
                series: row.get(1)?,
                traded: row.get(2)?,
                delivered: row.get(3)?,
            });
        }
        Ok(found)
    }

    /// The days of `days`, both included, with no file downloaded, in order.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn missing(&self, days: (Date, Date)) -> Result<Vec<Date>> {
        let mut statement = self.connection.prepare(
            "SELECT d.day::DATE::VARCHAR
             FROM generate_series(?::DATE, ?::DATE, INTERVAL 1 DAY) d(day)
             WHERE d.day::DATE NOT IN (SELECT day FROM files) ORDER BY 1",
        )?;
        let mut rows = statement.query(params![days.0.to_string(), days.1.to_string()])?;
        let mut missing = Vec::new();
        while let Some(row) = rows.next()? {
            missing.push(day(&row.get::<_, String>(0)?)?);
        }
        Ok(missing)
    }
}

fn day(text: &str) -> Result<Date> {
    Date::parse(text, &Iso8601::DATE).map_err(|_| CandlesError::Unreadable("day"))
}
