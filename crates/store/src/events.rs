//! Companies' dividends, splits, bonuses, board meetings and results days,
//! kept with the days NSE told of them.
//!
//! NSE lists a corporate action again each day until its ex-day, and a board
//! meeting once. So each day's list is kept as it was, and an event read
//! back says on which days it was first and last told. One that changes, such
//! as a corrected dividend, is a new event beside the old, and the old one is
//! marked as replaced. As with the other daily files, a day's list
//! counts as known from the midnight after it, or from its download when
//! that was sooner.

use std::path::Path;

use duckdb::{Connection, params};
use flinttrade_core::data::nse_events::{Event, EventKind};
use flinttrade_core::ist::IstDateTime;
use time::Date;

use crate::candles::CandlesError;
use crate::nse_days;

const FILE: &str = "events.duckdb";

type Result<T> = std::result::Result<T, CandlesError>;

/// An event, and the days it was told on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Told {
    /// The event.
    pub event: Event,
    /// The first day kept that told of it.
    pub first: Date,
    /// The last day kept that told of it.
    pub last: Date,
    /// NSE changed it or took it back: an action no longer listed on its
    /// day or before, or a meeting moved to another day.
    pub replaced: bool,
}

/// The events kept in one workspace, beside its candles.
#[derive(Debug)]
pub struct Events {
    connection: Connection,
}

impl Events {
    /// The events of the workspace at `workspace`, made when not there.
    ///
    /// # Errors
    ///
    /// When they cannot be made or opened.
    pub fn open(workspace: &Path) -> Result<Self> {
        let connection = nse_days::open(workspace, FILE)?;
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS events (
                 told DATE NOT NULL, symbol VARCHAR NOT NULL, kind VARCHAR NOT NULL,
                 day DATE, record_day DATE, moved_from DATE, purpose VARCHAR NOT NULL,
                 known_at BIGINT NOT NULL, fetched_at BIGINT NOT NULL);",
        )?;
        Ok(Self { connection })
    }

    /// Keeps the events NSE told of on `day` as downloaded at `fetched_at`,
    /// all of them or none; no `rows` for a day it did not trade.
    ///
    /// # Errors
    ///
    /// When the database refuses it; nothing is then kept.
    pub fn save(&mut self, day: Date, fetched_at: IstDateTime, rows: &[Event]) -> Result<()> {
        let transaction = self.connection.transaction()?;
        {
            let mut insert = transaction.prepare(
                "INSERT INTO events
                 VALUES (?::DATE, ?, ?, ?::DATE, ?::DATE, ?::DATE, ?, ?, ?)",
            )?;
            let written = |day: Option<Date>| day.map(|day| day.to_string());
            for row in rows {
                insert.execute(params![
                    day.to_string(),
                    row.symbol,
                    row.kind.code(),
                    written(row.day),
                    written(row.record_day),
                    written(row.moved_from),
                    row.purpose,
                    nse_days::known_at(day, fetched_at).unix_millis(),
                    fetched_at.unix_millis()
                ])?;
            }
        }
        nse_days::keep_file(&transaction, day, fetched_at)?;
        transaction.commit()?;
        Ok(())
    }

    /// The events of `symbol` told on any of `days`, both included, as known
    /// at `as_of`: by the day each happens, those without one last.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn read(&self, symbol: &str, days: (Date, Date), as_of: IstDateTime) -> Result<Vec<Told>> {
        self.find(Some(symbol), None, days, as_of)
    }

    /// The events of every company that happen on any of `days`, both
    /// included, as told on any of the days `told` and known at `as_of`: by
    /// the day each happens.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn coming(
        &self,
        days: (Date, Date),
        told: (Date, Date),
        as_of: IstDateTime,
    ) -> Result<Vec<Told>> {
        self.find(None, Some(days), told, as_of)
    }

    fn find(
        &self,
        symbol: Option<&str>,
        happens: Option<(Date, Date)>,
        days: (Date, Date),
        as_of: IstDateTime,
    ) -> Result<Vec<Told>> {
        let mut statement = self.connection.prepare(
            "WITH known AS (SELECT * FROM events WHERE known_at <= $1),
             told AS (
                 SELECT symbol, kind, day, record_day, moved_from, purpose,
                     min(told) AS first, max(told) AS last
                 FROM known WHERE ($2::VARCHAR IS NULL OR symbol = $2)
                     AND ($5::DATE IS NULL OR day BETWEEN $5::DATE AND $6::DATE)
                 GROUP BY ALL
                 HAVING bool_or(told BETWEEN $3::DATE AND $4::DATE))
             SELECT kind, day::VARCHAR, record_day::VARCHAR, moved_from::VARCHAR, purpose,
                 first::VARCHAR, last::VARCHAR,
                 CASE kind
                     WHEN 'action' THEN EXISTS (
                         SELECT 1 FROM known k
                         WHERE k.told > t.last AND k.told <= coalesce(t.day, t.record_day))
                     WHEN 'meeting' THEN EXISTS (
                         SELECT 1 FROM known k
                         WHERE k.symbol = t.symbol AND k.kind = 'meeting'
                             AND k.told >= t.first AND k.moved_from = t.day)
                     ELSE false END, symbol
             FROM told t ORDER BY t.day NULLS LAST, symbol, first, kind, purpose",
        )?;
        let mut rows = statement.query(params![
            as_of.unix_millis(),
            symbol,
            days.0.to_string(),
            days.1.to_string(),
            happens.map(|(from, _)| from.to_string()),
            happens.map(|(_, to)| to.to_string())
        ])?;
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            let day = |at| -> Result<Option<Date>> {
                let text: Option<String> = row.get(at)?;
                text.as_deref().map(nse_days::day).transpose()
            };
            let kind: String = row.get(0)?;
            found.push(Told {
                event: Event {
                    symbol: row.get(8)?,
                    kind: EventKind::from_code(&kind)
                        .map_err(|_| CandlesError::Unreadable("kind"))?,
                    day: day(1)?,
                    record_day: day(2)?,
                    moved_from: day(3)?,
                    purpose: row.get(4)?,
                },
                first: nse_days::day(&row.get::<_, String>(5)?)?,
                last: nse_days::day(&row.get::<_, String>(6)?)?,
                replaced: row.get(7)?,
            });
        }
        Ok(found)
    }

    /// The corporate actions of every company with a day in `days`, both
    /// included, as told on any of the days `told`: each company's code and
    /// NSE's words. One NSE later changed is given too. `None` when nothing
    /// at all was told on those days, so nothing can be said.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn actions(
        &self,
        days: (Date, Date),
        told: (Date, Date),
    ) -> Result<Option<Vec<(String, String)>>> {
        let told = [told.0.to_string(), told.1.to_string()];
        let any: bool = self.connection.query_row(
            "SELECT count(*) > 0 FROM events WHERE told BETWEEN ?::DATE AND ?::DATE",
            params![told[0], told[1]],
            |row| row.get(0),
        )?;
        if !any {
            return Ok(None);
        }
        let mut statement = self.connection.prepare(
            "SELECT DISTINCT symbol, purpose FROM events
             WHERE kind = 'action' AND told BETWEEN ?::DATE AND ?::DATE
                 AND day BETWEEN ?::DATE AND ?::DATE ORDER BY symbol, purpose",
        )?;
        let rows = statement.query_map(
            params![told[0], told[1], days.0.to_string(), days.1.to_string()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(Some(rows.collect::<std::result::Result<_, _>>()?))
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
