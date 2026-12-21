//! The desk's wall clock.

use std::time::{SystemTime, UNIX_EPOCH};

use flinttrade_core::ist::IstDateTime;

/// The wall-clock moment now, in IST.
#[must_use]
pub fn now() -> IstDateTime {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    IstDateTime::from_unix_millis(millis)
        .unwrap_or_else(|| IstDateTime::from_offset(time::OffsetDateTime::UNIX_EPOCH))
}
