//! Downloaded price history, kept with when each candle was known.
//!
//! A backtest must see only what a trader could have seen at the time. So a
//! candle is known from its end, and one that a later download gives other
//! values for is not overwritten: the new values are added, known from the
//! moment they were downloaded. Reading "as of" a moment gives each candle
//! as it stood then.
//!
//! The days asked for are kept as well as the candles, so a day with none is
//! told apart from a day never downloaded.

use std::fs;
use std::path::Path;

use duckdb::{Connection, params};
use flinttrade_core::Decimal;
use flinttrade_core::data::bar::Bar;
use flinttrade_core::data::time::BarInterval;
use flinttrade_core::ist::IstDateTime;
use time::Date;

/// The folder in the workspace. Snapshots leave it out: it can be
/// downloaded again.
pub const CANDLES_DIR: &str = "candles";
const FILE: &str = "candles.duckdb";
/// How long after its end a day may still be missing at the source: an
/// answer without it before then does not count as the day downloaded.
const SETTLES: time::Duration = time::Duration::hours(8);

/// Why the history could not be kept or read.
#[derive(Debug, thiserror::Error)]
pub enum CandlesError {
    /// The database refused.
    #[error("price history: {0}")]
    Database(#[from] duckdb::Error),
    /// The folder could not be made.
    #[error("price history folder: {0}")]
    Folder(#[from] std::io::Error),
    /// A stored value does not read.
    #[error("price history holds a {0} that does not read")]
    Unreadable(&'static str),
}

type Result<T> = std::result::Result<T, CandlesError>;

/// One series: a contract's candles of one length from one source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Series<'a> {
    /// The contract, by a name that never comes to mean another one. A
    /// broker's token does after an expiry, so it is not one.
    pub contract: &'a str,
    /// The candles' length.
    pub interval: BarInterval,
    /// Where they came from, such as `upstox`.
    pub source: &'a str,
}

/// One downloaded candle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Downloaded {
    /// Its first moment.
    pub open_at: IstDateTime,
    /// Its end, from when it could be known.
    pub end_at: IstDateTime,
    /// Its values.
    pub bar: Bar,
}

/// One candle as it stood at some moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kept {
    /// Its first moment.
    pub open_at: IstDateTime,
    /// Its end.
    pub end_at: IstDateTime,
    /// When these values could first be read.
    pub known_at: IstDateTime,
    /// When they were downloaded.
    pub fetched_at: IstDateTime,
    /// Its values.
    pub bar: Bar,
}

/// What a download changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Saved {
    /// Candles not held before.
    pub added: usize,
    /// Candles held with other values, now kept beside the old.
    pub revised: usize,
}

/// The price history of one workspace.
#[derive(Debug)]
pub struct Candles {
    connection: Connection,
}

impl Candles {
    /// The history of the workspace at `workspace`, made when not there.
    ///
    /// # Errors
    ///
    /// When it cannot be made or opened.
    pub fn open(workspace: &Path) -> Result<Self> {
        let folder = workspace.join(CANDLES_DIR);
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        builder.create(&folder)?;
        let connection = Connection::open(folder.join(FILE))?;
        connection.execute_batch(
            "SET threads = 1; SET memory_limit = '512MB';
             SET autoinstall_known_extensions = false;
             CREATE TABLE IF NOT EXISTS candles (
                 contract VARCHAR NOT NULL, seconds INTEGER NOT NULL, source VARCHAR NOT NULL,
                 open_at BIGINT NOT NULL, end_at BIGINT NOT NULL,
                 known_at BIGINT NOT NULL, fetched_at BIGINT NOT NULL,
                 open DECIMAL(18,4) NOT NULL, high DECIMAL(18,4) NOT NULL,
                 low DECIMAL(18,4) NOT NULL, close DECIMAL(18,4) NOT NULL,
                 volume DECIMAL(24,6), oi DECIMAL(24,6));
             CREATE TABLE IF NOT EXISTS downloads (
                 contract VARCHAR NOT NULL, seconds INTEGER NOT NULL, source VARCHAR NOT NULL,
                 from_day DATE NOT NULL, to_day DATE NOT NULL, fetched_at BIGINT NOT NULL);",
        )?;
        Ok(Self { connection })
    }

    /// Keeps what a download of `days` gave at `fetched_at`, all of it or
    /// none. A candle still running then is left out, and the days count as
    /// downloaded only up to the last one that was over and settled.
    ///
    /// # Errors
    ///
    /// When the database refuses it; nothing is then kept.
    pub fn save(
        &mut self,
        series: Series<'_>,
        days: (Date, Date),
        fetched_at: IstDateTime,
        candles: &[Downloaded],
    ) -> Result<Saved> {
        let fetched = fetched_at.unix_millis();
        let seconds = series.interval.seconds();
        let transaction = self.connection.transaction()?;
        transaction.execute_batch(
            "CREATE OR REPLACE TEMP TABLE incoming (
                 open_at BIGINT, end_at BIGINT, open VARCHAR, high VARCHAR,
                 low VARCHAR, close VARCHAR, volume VARCHAR, oi VARCHAR);",
        )?;
        {
            let mut rows = transaction.appender("incoming")?;
            for candle in candles.iter().filter(|c| c.end_at <= fetched_at) {
                let bar = candle.bar;
                rows.append_row(params![
                    candle.open_at.unix_millis(),
                    candle.end_at.unix_millis(),
                    bar.open.to_string(),
                    bar.high.to_string(),
                    bar.low.to_string(),
                    bar.close.to_string(),
                    bar.volume.map(|v| v.to_string()),
                    bar.oi.map(|v| v.to_string()),
                ])?;
            }
            rows.flush()?;
        }
        // The last values held for each candle, whoever downloads first.
        transaction.execute_batch(
            "CREATE OR REPLACE TEMP TABLE typed AS
                 SELECT DISTINCT ON (open_at) open_at, end_at,
                     open::DECIMAL(18,4) AS open, high::DECIMAL(18,4) AS high,
                     low::DECIMAL(18,4) AS low, close::DECIMAL(18,4) AS close,
                     volume::DECIMAL(24,6) AS volume, oi::DECIMAL(24,6) AS oi
                 FROM incoming ORDER BY open_at;",
        )?;
        transaction.execute(
            "CREATE OR REPLACE TEMP TABLE held AS
                 SELECT DISTINCT ON (open_at) * FROM candles
                 WHERE contract = ? AND seconds = ? AND source = ?
                 ORDER BY open_at, known_at DESC, fetched_at DESC",
            params![series.contract, seconds, series.source],
        )?;
        let columns = "n.open, n.high, n.low, n.close, n.volume, n.oi";
        let added = transaction.execute(
            &format!(
                "INSERT INTO candles
                 SELECT ?, ?, ?, n.open_at, n.end_at, n.end_at, ?, {columns}
                 FROM typed n ANTI JOIN held h USING (open_at)"
            ),
            params![series.contract, seconds, series.source, fetched],
        )?;
        let revised = transaction.execute(
            &format!(
                "INSERT INTO candles
                 SELECT ?, ?, ?, n.open_at, n.end_at, ?, ?, {columns}
                 FROM typed n JOIN held h USING (open_at)
                 WHERE h.fetched_at < ?
                   AND (n.open, n.high, n.low, n.close) <> (h.open, h.high, h.low, h.close)
                    OR h.fetched_at < ? AND n.volume IS DISTINCT FROM h.volume
                    OR h.fetched_at < ? AND n.oi IS DISTINCT FROM h.oi"
            ),
            params![
                series.contract,
                seconds,
                series.source,
                fetched,
                fetched,
                fetched,
                fetched,
                fetched
            ],
        )?;
        let over = IstDateTime::from_offset(fetched_at.as_offset() - SETTLES)
            .date()
            .previous_day()
            .map_or(days.1, |yesterday| days.1.min(yesterday));
        if days.0 <= over {
            transaction.execute(
                "INSERT INTO downloads VALUES (?, ?, ?, ?::DATE, ?::DATE, ?)",
                params![
                    series.contract,
                    seconds,
                    series.source,
                    days.0.to_string(),
                    over.to_string(),
                    fetched
                ],
            )?;
        }
        transaction.commit()?;
        Ok(Saved { added, revised })
    }

    /// The candles that open from `from` up to and not including `to`, in
    /// order, each as it was last known at `as_of`; the ones not yet known
    /// then are left out.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn read(
        &self,
        series: Series<'_>,
        (from, to): (IstDateTime, IstDateTime),
        as_of: IstDateTime,
    ) -> Result<Vec<Kept>> {
        self.select(
            "SELECT DISTINCT ON (open_at) ",
            "ORDER BY open_at, known_at DESC, fetched_at DESC",
            series,
            (from, to),
            as_of,
        )
    }

    /// As [`Self::read`], with every value each candle had up to `as_of`, in
    /// the order they became known.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn versions(
        &self,
        series: Series<'_>,
        (from, to): (IstDateTime, IstDateTime),
        as_of: IstDateTime,
    ) -> Result<Vec<Kept>> {
        self.select(
            "SELECT ",
            "ORDER BY known_at, open_at, fetched_at",
            series,
            (from, to),
            as_of,
        )
    }

    fn select(
        &self,
        select: &str,
        order: &str,
        series: Series<'_>,
        (from, to): (IstDateTime, IstDateTime),
        as_of: IstDateTime,
    ) -> Result<Vec<Kept>> {
        let mut statement = self.connection.prepare(&format!(
            "{select} open_at, end_at, known_at, fetched_at, open::VARCHAR, high::VARCHAR,
                 low::VARCHAR, close::VARCHAR, volume::VARCHAR, oi::VARCHAR
             FROM candles
             WHERE contract = ? AND seconds = ? AND source = ?
               AND open_at >= ? AND open_at < ? AND known_at <= ?
             {order}"
        ))?;
        let mut rows = statement.query(params![
            series.contract,
            series.interval.seconds(),
            series.source,
            from.unix_millis(),
            to.unix_millis(),
            as_of.unix_millis()
        ])?;
        let mut kept = Vec::new();
        while let Some(row) = rows.next()? {
            let at = |column| -> Result<IstDateTime> {
                IstDateTime::from_unix_millis(row.get(column)?)
                    .ok_or(CandlesError::Unreadable("time"))
            };
            let number = |column| -> Result<Option<Decimal>> {
                row.get::<_, Option<String>>(column)?
                    .map(|text| text.parse::<Decimal>().map(|value| value.normalize()))
                    .transpose()
                    .map_err(|_| CandlesError::Unreadable("number"))
            };
            let price = |column| number(column)?.ok_or(CandlesError::Unreadable("price"));
            kept.push(Kept {
                open_at: at(0)?,
                end_at: at(1)?,
                known_at: at(2)?,
                fetched_at: at(3)?,
                bar: Bar {
                    open: price(4)?,
                    high: price(5)?,
                    low: price(6)?,
                    close: price(7)?,
                    volume: number(8)?,
                    oi: number(9)?,
                },
            });
        }
        Ok(kept)
    }

    /// The first day kept of `contract` from `source`, in candles of any
    /// length.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn first_day(&self, contract: &str, source: &str) -> Result<Option<Date>> {
        let first: Option<i64> = self.connection.query_row(
            "SELECT min(open_at) FROM candles WHERE contract = ? AND source = ?",
            params![contract, source],
            |row| row.get(0),
        )?;
        first
            .map(|at| {
                IstDateTime::from_unix_millis(at)
                    .map(IstDateTime::date)
                    .ok_or(CandlesError::Unreadable("time"))
            })
            .transpose()
    }

    /// When a download of `series` that began on `from` or before was last
    /// kept.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn downloaded_from(&self, series: Series<'_>, from: Date) -> Result<Option<IstDateTime>> {
        let last: Option<i64> = self.connection.query_row(
            "SELECT max(fetched_at) FROM downloads
             WHERE contract = ? AND seconds = ? AND source = ? AND from_day <= ?::DATE",
            params![
                series.contract,
                series.interval.seconds(),
                series.source,
                from.to_string()
            ],
            |row| row.get(0),
        )?;
        last.map(|at| IstDateTime::from_unix_millis(at).ok_or(CandlesError::Unreadable("time")))
            .transpose()
    }

    /// The days from `days.0` to `days.1` to download, as ranges in order:
    /// those never downloaded, and those whose own daily candle was given
    /// other values since, as a source does to the days before a split.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn missing(&self, series: Series<'_>, days: (Date, Date)) -> Result<Vec<(Date, Date)>> {
        let mut statement = self.connection.prepare(
            "WITH revised AS (
                 SELECT DATE '1970-01-01' + ((open_at + 19800000) // 86400000)::INTEGER AS day,
                     max(fetched_at) AS at
                 FROM candles
                 WHERE contract = ? AND seconds = ? AND source = ? AND known_at > end_at
                 GROUP BY ALL)
             SELECT d.day::DATE::VARCHAR
             FROM generate_series(?::DATE, ?::DATE, INTERVAL 1 DAY) d(day)
             LEFT JOIN revised r ON r.day = d.day::DATE
             WHERE NOT EXISTS (SELECT 1 FROM downloads
                 WHERE contract = ? AND seconds = ? AND source = ?
                   AND d.day BETWEEN from_day AND to_day
                   AND fetched_at >= coalesce(r.at, 0))
             ORDER BY d.day",
        )?;
        let mut rows = statement.query(params![
            series.contract,
            BarInterval::DAY.seconds(),
            series.source,
            days.0.to_string(),
            days.1.to_string(),
            series.contract,
            series.interval.seconds(),
            series.source
        ])?;
        let mut ranges: Vec<(Date, Date)> = Vec::new();
        while let Some(row) = rows.next()? {
            let text: String = row.get(0)?;
            let day = Date::parse(&text, &time::format_description::well_known::Iso8601::DATE)
                .map_err(|_| CandlesError::Unreadable("day"))?;
            match ranges.last_mut() {
                Some(last) if last.1.next_day() == Some(day) => last.1 = day,
                _ => ranges.push((day, day)),
            }
        }
        Ok(ranges)
    }
}
