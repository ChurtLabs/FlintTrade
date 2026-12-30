//! Each NSE and BSE future's and option's settlement price by day, kept with when it
//! was known.
//!
//! The exchange settles on this price, not on the last trade: an option that
//! did not trade still has one. As with the delivery figures
//! ([`crate::delivery`]), a corrected price is kept beside the first, and
//! reading "as of" a moment gives what was known then.

use std::path::Path;

use duckdb::{Connection, params};
use flinttrade_core::Decimal;
use flinttrade_core::data::nse_settlement::Settlement;
use flinttrade_core::ist::IstDateTime;
use time::Date;

use crate::candles::CandlesError;
use crate::nse_days;

const NSE: &str = "settlements-nse.duckdb";
const BSE: &str = "settlements-bse.duckdb";

type Result<T> = std::result::Result<T, CandlesError>;

/// One contract's settlement on one day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settled {
    /// The day.
    pub day: Date,
    /// The settlement price; on an option's last day, what it is worth at
    /// the final level.
    pub price: Decimal,
    /// How many units one lot was that day.
    pub lot: u32,
    /// The level the contract was finally settled at, on its last day.
    pub final_level: Option<Decimal>,
    /// The price of the index or share it is on.
    pub underlying: Option<Decimal>,
    /// When it could first be known.
    pub known_at: IstDateTime,
}

/// What a day's file says of the contracts on one index or share that ended
/// that day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastDay {
    /// The file is not downloaded.
    NoFile,
    /// The exchange did not trade that day.
    Closed,
    /// The level they were finally settled at; `None` when none ended.
    Traded(Option<Decimal>),
}

/// The settlement prices of one exchange, beside the workspace's candles.
#[derive(Debug)]
pub struct Settlements {
    connection: Connection,
}

impl Settlements {
    /// NSE's prices of the workspace at `workspace`, made when not there.
    ///
    /// # Errors
    ///
    /// When they cannot be made or opened.
    pub fn open(workspace: &Path) -> Result<Self> {
        Self::at(workspace, NSE)
    }

    /// BSE's prices, apart from NSE's as each exchange has its own days.
    ///
    /// # Errors
    ///
    /// When they cannot be made or opened.
    pub fn open_bse(workspace: &Path) -> Result<Self> {
        Self::at(workspace, BSE)
    }

    fn at(workspace: &Path, file: &str) -> Result<Self> {
        let connection = nse_days::open(workspace, file)?;
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS settlements (
                 day DATE NOT NULL, contract VARCHAR NOT NULL,
                 price DECIMAL(18,4) NOT NULL, lot UINTEGER NOT NULL, final_level DECIMAL(18,4),
                 underlying DECIMAL(18,4),
                 known_at BIGINT NOT NULL, fetched_at BIGINT NOT NULL);",
        )?;
        Ok(Self { connection })
    }

    /// Keeps the prices of `day` as downloaded at `fetched_at`, all of them
    /// or none; no `rows` for a day NSE did not trade. Those the same as the
    /// last held are not kept again.
    ///
    /// # Errors
    ///
    /// When the database refuses it; nothing is then kept.
    pub fn save(&mut self, day: Date, fetched_at: IstDateTime, rows: &[Settlement]) -> Result<()> {
        let fetched = fetched_at.unix_millis();
        let text = day.to_string();
        let transaction = self.connection.transaction()?;
        transaction.execute_batch(
            "CREATE OR REPLACE TEMP TABLE incoming (
                 contract VARCHAR, price VARCHAR, lot UINTEGER, final_level VARCHAR, underlying VARCHAR);",
        )?;
        {
            let mut incoming = transaction.appender("incoming")?;
            for row in rows {
                incoming.append_row(params![
                    row.contract,
                    row.price.to_string(),
                    row.lot,
                    row.final_level.map(|level| level.to_string()),
                    row.underlying.map(|price| price.to_string())
                ])?;
            }
            incoming.flush()?;
        }
        transaction.execute(
            "CREATE OR REPLACE TEMP TABLE held AS
                 SELECT DISTINCT ON (contract) * FROM settlements WHERE day = ?::DATE
                 ORDER BY contract, known_at DESC, fetched_at DESC",
            params![text],
        )?;
        transaction.execute(
            "INSERT INTO settlements
             SELECT ?::DATE, n.contract, n.price::DECIMAL(18,4), n.lot,
                 n.final_level::DECIMAL(18,4), n.underlying::DECIMAL(18,4),
                 CASE WHEN h.contract IS NULL THEN ? ELSE ? END, ?
             FROM incoming n LEFT JOIN held h USING (contract)
             WHERE h.contract IS NULL OR h.price <> n.price::DECIMAL(18,4)
                 OR h.lot <> n.lot
                 OR h.final_level IS DISTINCT FROM n.final_level::DECIMAL(18,4)
                 OR h.underlying IS DISTINCT FROM n.underlying::DECIMAL(18,4)
             ORDER BY n.contract",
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

    /// The settlements of `contract`, such as `NFO:NIFTY:2026-12-29:26000:CE`
    /// or `NFO:NIFTY:2026-12-29:FUT` (the candles' names), for `days`, both
    /// included, in order, each as it was known at `as_of`.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn read(
        &self,
        contract: &str,
        days: (Date, Date),
        as_of: IstDateTime,
    ) -> Result<Vec<Settled>> {
        let mut statement = self.connection.prepare(
            "SELECT DISTINCT ON (day) day::VARCHAR, price::VARCHAR, final_level::VARCHAR,
                 underlying::VARCHAR, known_at, lot
             FROM settlements
             WHERE contract = ? AND day BETWEEN ?::DATE AND ?::DATE AND known_at <= ?
             ORDER BY day, known_at DESC, fetched_at DESC",
        )?;
        let mut rows = statement.query(params![
            contract,
            days.0.to_string(),
            days.1.to_string(),
            as_of.unix_millis()
        ])?;
        let price = |text: String| {
            text.parse::<Decimal>()
                .map(|price| price.normalize())
                .map_err(|_| CandlesError::Unreadable("price"))
        };
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            found.push(Settled {
                day: nse_days::day(&row.get::<_, String>(0)?)?,
                price: price(row.get(1)?)?,
                lot: row.get(5)?,
                final_level: row.get::<_, Option<String>>(2)?.map(price).transpose()?,
                underlying: row.get::<_, Option<String>>(3)?.map(price).transpose()?,
                known_at: IstDateTime::from_unix_millis(row.get(4)?)
                    .ok_or(CandlesError::Unreadable("time"))?,
            });
        }
        Ok(found)
    }

    /// The level the contracts on `underlying` (`NFO:NIFTY`, `BFO:SENSEX`)
    /// were finally settled at on `day`, by the newest file.
    ///
    /// # Errors
    ///
    /// When the database cannot be read.
    pub fn last_day(&self, underlying: &str, day: Date) -> Result<LastDay> {
        if !self.missing((day, day))?.is_empty() {
            return Ok(LastDay::NoFile);
        }
        let on = day.to_string();
        let traded: bool = self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM settlements WHERE day = ?::DATE)",
            params![on],
            |row| row.get(0),
        )?;
        if !traded {
            return Ok(LastDay::Closed);
        }
        let mut statement = self.connection.prepare(
            "SELECT final_level::VARCHAR FROM (
                 SELECT DISTINCT ON (contract) contract, final_level, known_at
                 FROM settlements WHERE day = ?::DATE AND starts_with(contract, ?)
                 ORDER BY contract, known_at DESC, fetched_at DESC)
             WHERE final_level > 0 ORDER BY known_at DESC, contract LIMIT 1",
        )?;
        let mut rows = statement.query(params![on, format!("{underlying}:")])?;
        let level = match rows.next()? {
            Some(row) => Some(
                row.get::<_, String>(0)?
                    .parse::<Decimal>()
                    .map_err(|_| CandlesError::Unreadable("price"))?
                    .normalize(),
            ),
            None => None,
        };
        Ok(LastDay::Traded(level))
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
