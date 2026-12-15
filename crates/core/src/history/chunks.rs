//! A download's plan and the combining of what its chunks return.

use std::collections::HashSet;

use time::Date;

use super::intervals::{canonical_interval, is_intraday};
use super::{DateFault, add_days};

/// Why a date range cannot be split.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkFault {
    /// A chunk under one day. Python's loop never ends (or walks back to
    /// `date.min`) for these; the port refuses them.
    NoDays,
    /// A chunk end or the next start leaves Python's date range.
    Date(DateFault),
}

/// Splits `start..=end` into chunks of at most `days` days, in order; none
/// when `start` is after `end`.
///
/// Each chunk starts the day after the one before ends, so the chunks cover
/// the range exactly once.
///
/// # Errors
///
/// [`ChunkFault::NoDays`] for `days` under 1, and [`ChunkFault::Date`]
/// where Python's `date` arithmetic overflows, including a range that ends
/// on `date.max` (the start after the last chunk is past it).
pub fn date_chunks(start: Date, end: Date, days: i64) -> Result<Vec<(Date, Date)>, ChunkFault> {
    if days < 1 {
        return Err(ChunkFault::NoDays);
    }
    let mut chunks = Vec::new();
    let mut current = start;
    while current <= end {
        let chunk_end = add_days(current, days - 1)
            .map_err(ChunkFault::Date)?
            .min(end);
        chunks.push((current, chunk_end));
        current = add_days(chunk_end, 1).map_err(ChunkFault::Date)?;
    }
    Ok(chunks)
}

/// What a download asks the broker for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadPlan {
    /// The interval spelling sent to the broker ([`canonical_interval`]).
    pub interval: String,
    /// The date chunks, in order; empty when the start is after the end.
    pub chunks: Vec<(Date, Date)>,
    /// Whether the start is after the end (the download then fetches
    /// nothing and reports it).
    pub backwards: bool,
}

/// The plan for downloading `interval` bars over `start..=end`: intraday
/// intervals ([`is_intraday`] of the canonical code) in chunks of
/// `intraday_days`, the rest in chunks of `daily_days`.
///
/// # Errors
///
/// As [`date_chunks`].
pub fn plan_download(
    interval: &str,
    start: Date,
    end: Date,
    intraday_days: i64,
    daily_days: i64,
) -> Result<DownloadPlan, ChunkFault> {
    let canonical = canonical_interval(interval).to_owned();
    if start > end {
        return Ok(DownloadPlan {
            interval: canonical,
            chunks: Vec::new(),
            backwards: true,
        });
    }
    let days = if is_intraday(&canonical) {
        intraday_days
    } else {
        daily_days
    };
    Ok(DownloadPlan {
        chunks: date_chunks(start, end, days)?,
        interval: canonical,
        backwards: false,
    })
}

/// Which chunk results to keep, by position: the first bar for each
/// timestamp text, ordered by that text (equal texts cannot remain, so the
/// order is total).
#[must_use]
pub fn combine<S: AsRef<str>>(timestamps: &[S]) -> Vec<usize> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut kept: Vec<usize> = Vec::new();
    for (index, stamp) in timestamps.iter().enumerate() {
        if seen.insert(stamp.as_ref()) {
            kept.push(index);
        }
    }
    kept.sort_by(|a, b| timestamps[*a].as_ref().cmp(timestamps[*b].as_ref()));
    kept
}
