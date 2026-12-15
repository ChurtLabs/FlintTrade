//! The OHLCV cache's pure part (`flinttrade_historical.cache`): which TTL
//! an interval takes, whether a cached series is fresh and where an
//! incremental fetch starts. The cache's tables stay in Python's DuckDB
//! file.

use super::pynum::{add_micros, difference, total_seconds};
use crate::journal::isotime::PyDateTime;

/// The intervals that take the intraday TTL; every other takes the daily.
pub const INTRADAY: [&str; 8] = ["1m", "2m", "3m", "5m", "10m", "15m", "30m", "1h"];

/// Whether `interval` takes the intraday TTL.
#[must_use]
pub fn is_intraday(interval: &str) -> bool {
    INTRADAY.contains(&interval)
}

/// Python could not compare a naive time with an aware one: `TypeError`
/// ("can't subtract offset-naive and offset-aware datetimes").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixedTimes;

/// Whether a series fetched at `last_fetch` is still fresh at `now` for a
/// TTL of `ttl` seconds: younger than the TTL. Never fetched is stale.
///
/// # Errors
///
/// [`MixedTimes`] when one time has an offset and the other has none.
pub fn is_fresh(
    last_fetch: Option<&PyDateTime>,
    now: &PyDateTime,
    ttl: f64,
) -> Result<bool, MixedTimes> {
    let Some(last) = last_fetch else {
        return Ok(false);
    };
    let age = difference(now, last).ok_or(MixedTimes)?;
    Ok(total_seconds(age) < ttl)
}

/// Python raised `OverflowError` ("date value out of range"): the newest
/// cached bar is the last second Python's `datetime` holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PastLastDay;

/// Where an incremental fetch starts: the day of the second after the
/// newest cached bar `head`, when that day (as ISO text) is not after `end`
/// as text; otherwise, or with nothing cached, `start`.
///
/// # Errors
///
/// [`PastLastDay`] when `head` is 9999-12-31 23:59:59 or later.
pub fn fetch_start(
    head: Option<&PyDateTime>,
    start: &str,
    end: &str,
) -> Result<String, PastLastDay> {
    let Some(head) = head else {
        return Ok(start.to_owned());
    };
    let next = add_micros(head, 1_000_000).ok_or(PastLastDay)?;
    let day = next.date_text();
    Ok(if day.as_str() <= end {
        day
    } else {
        start.to_owned()
    })
}
