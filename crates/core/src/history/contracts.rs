//! Master contract sync status (`flinttrade_historical.master_contract_status`):
//! the symbol list's checksum and when a sync is stale. The sync rows stay in
//! Python's DuckDB file.

use sha2::{Digest, Sha256};

use super::pynum::{difference, total_seconds};
use crate::journal::isotime::{self, PyDateTime};

/// `checksum_for_symbols`: SHA-256 of the symbols sorted (by code point) and
/// joined with newlines, as 64 hex digits.
#[must_use]
pub fn checksum<S: AsRef<str>>(symbols: &[S]) -> String {
    let mut sorted: Vec<&str> = symbols.iter().map(AsRef::as_ref).collect();
    sorted.sort_unstable();
    let digest = Sha256::digest(sorted.join("\n").as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// UTC's offset; a sync time without one is UTC.
const UTC: i64 = 0;

/// Whether a sync at `last` (ISO text, as `all_statuses` or `last_sync`
/// gives it) is stale at `now` (an aware time): more than `max_age_hours`
/// old, never recorded (`None`), or unreadable. A time without an offset is
/// UTC.
#[must_use]
pub fn is_stale(last: Option<&str>, now: &PyDateTime, max_age_hours: f64) -> bool {
    let Some(last) = last.and_then(isotime::fromisoformat) else {
        return true;
    };
    let last = last.or_offset(UTC);
    difference(&now.or_offset(UTC), &last)
        .is_none_or(|micros| total_seconds(micros) / 3600.0 > max_age_hours)
}
