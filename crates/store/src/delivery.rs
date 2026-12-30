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
use time::Date;

use crate::candles::CandlesError;
use crate::nse_days;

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
    /// When these figures could first be known.
    pub known_at: IstDateTime,
}

/// The delivery figures of one workspace, beside its candles.
#[derive(Debug)]
pub struct Deliveries {
    connection: Connection,
}

impl Deliveries {
    /// The figures of the workspace at `workspace`, made when not there.
    ///
    /// # Errors
    ///
    /// When they cannot be made or opened.
    pub fn open(workspace: &Path) -> Result<Self> {
        let connection = nse_days::open(workspace, FILE)?;
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS deliveries (
                 day DATE NOT NULL, symbol VARCHAR NOT NULL, series VARCHAR NOT NULL,
                 traded UBIGINT NOT NULL, delivered UBIGINT,
                 known_at BIGINT NOT NULL, fetched_at BIGINT NOT NULL);",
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
                nse_days::known_at(day, fetched_at).unix_millis(),
                fetched,
                fetched
            ],
        )?;
        nse_days::keep_file(&transaction, day, fetched_at)?;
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
        self.select(
            "SELECT DISTINCT ON (day, series)",
            "ORDER BY day, series, known_at DESC, fetched_at DESC",
            symbol,
            days,
            as_of,
        )
    }

    /// As [`Self::read`], with every value each figure had up to `as_of`, in
    /// the order they became known.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn versions(
        &self,
        symbol: &str,
        days: (Date, Date),
        as_of: IstDateTime,
    ) -> Result<Vec<Delivered>> {
        self.select(
            "SELECT",
            "ORDER BY known_at, day, series, fetched_at",
            symbol,
            days,
            as_of,
        )
    }

    fn select(
        &self,
        select: &str,
        order: &str,
        symbol: &str,
        days: (Date, Date),
        as_of: IstDateTime,
    ) -> Result<Vec<Delivered>> {
        let mut statement = self.connection.prepare(&format!(
            "{select} day::VARCHAR, series, traded, delivered, known_at
             FROM deliveries
             WHERE symbol = ? AND day BETWEEN ?::DATE AND ?::DATE AND known_at <= ?
             {order}"
        ))?;
        let mut rows = statement.query(params![
            symbol,
            days.0.to_string(),
            days.1.to_string(),
            as_of.unix_millis()
        ])?;
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            found.push(Delivered {
                day: nse_days::day(&row.get::<_, String>(0)?)?,
                series: row.get(1)?,
                traded: row.get(2)?,
                delivered: row.get(3)?,
                known_at: IstDateTime::from_unix_millis(row.get(4)?)
                    .ok_or(CandlesError::Unreadable("time"))?,
            });
        }
        Ok(found)
    }

    /// How many shares of each company were traded a day on average, over the
    /// days of `days` it traded on, as known at `as_of`. One that traded on
    /// fewer than `least` of them is left out.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn usual(
        &self,
        days: (Date, Date),
        least: usize,
        as_of: IstDateTime,
    ) -> Result<Vec<(String, u64)>> {
        let mut statement = self.connection.prepare(
            "WITH latest AS (
                 SELECT DISTINCT ON (day, symbol, series) * FROM deliveries
                 WHERE day BETWEEN ?::DATE AND ?::DATE AND known_at <= ?
                 ORDER BY day, symbol, series, known_at DESC, fetched_at DESC),
             daily AS (
                 SELECT symbol, day, sum(traded) AS traded FROM latest
                 GROUP BY symbol, day HAVING sum(traded) > 0)
             SELECT symbol, CAST(round(avg(traded)) AS UBIGINT) FROM daily
             GROUP BY symbol HAVING count(*) >= ? ORDER BY symbol",
        )?;
        let rows = statement.query_map(
            params![
                days.0.to_string(),
                days.1.to_string(),
                as_of.unix_millis(),
                least
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// The days of `days`, both included, with no file downloaded, in order.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn missing(&self, days: (Date, Date)) -> Result<Vec<Date>> {
        nse_days::missing(&self.connection, days)
    }
}
