//! What the stores filled from NSE's daily files share: which days' files
//! were downloaded, and when a day's figures were known.

use std::path::Path;

use duckdb::{Connection, params};
use flinttrade_core::ist::IstDateTime;
use time::format_description::well_known::Iso8601;
use time::{Date, Time};

use crate::candles::{CANDLES_DIR, CandlesError};
use crate::files::create_private_folders;

type Result<T> = std::result::Result<T, CandlesError>;

/// Opens the database `file` beside the candles, made when not there.
pub(crate) fn open(workspace: &Path, file: &str) -> Result<Connection> {
    let folder = workspace.join(CANDLES_DIR);
    create_private_folders(&folder)?;
    let connection = Connection::open(folder.join(file))?;
    connection.execute_batch(
        "SET threads = 1; SET memory_limit = '256MB';
         SET autoinstall_known_extensions = false;
         CREATE TABLE IF NOT EXISTS files (
             day DATE NOT NULL, fetched_at BIGINT NOT NULL);",
    )?;
    Ok(connection)
}

/// When `day`'s figures downloaded at `fetched_at` were first known. NSE
/// makes them that evening and does not say when, so from midnight at the
/// latest.
pub(crate) fn known_at(day: Date, fetched_at: IstDateTime) -> IstDateTime {
    day.next_day()
        .map(|next| IstDateTime::new(next, Time::MIDNIGHT))
        .filter(|next| next.unix_millis() < fetched_at.unix_millis())
        .unwrap_or(fetched_at)
}

/// Marks `day`'s file as downloaded.
pub(crate) fn keep_file(connection: &Connection, day: Date, fetched_at: IstDateTime) -> Result<()> {
    connection.execute(
        "INSERT INTO files VALUES (?::DATE, ?)",
        params![day.to_string(), fetched_at.unix_millis()],
    )?;
    Ok(())
}

/// The days of `days`, both included, with no file downloaded, in order.
pub(crate) fn missing(connection: &Connection, days: (Date, Date)) -> Result<Vec<Date>> {
    let mut statement = connection.prepare(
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

/// A day as the database writes it.
pub(crate) fn day(text: &str) -> Result<Date> {
    Date::parse(text, &Iso8601::DATE).map_err(|_| CandlesError::Unreadable("day"))
}
