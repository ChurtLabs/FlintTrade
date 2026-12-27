//! Each contract's lot size and freeze for the engine, from Upstox's daily
//! instrument files.
//!
//! One file per exchange (`NSE.json.gz`, `BSE.json.gz`), public and read with
//! no sign-in. Each is read when the engine starts, again soon after the
//! day's file is due ([`FILE_FROM`]) and every [`REFRESH`] after that, in
//! case Upstox was late. A file that cannot be read is tried again every
//! [`RETRY`]; the one held goes on answering until its day ends, and then
//! new orders on that exchange's futures and options are refused. Nothing is
//! kept on disk.

use std::io::Read as _;
use std::sync::Arc;
use std::time::Duration;

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::listing::ContractListing;
use flinttrade_engine::contracts::{FILE_FROM, LoadedListings, file_day};
use flinttrade_engine::market::Exchange;

use crate::prices::hub::Clock;

/// Where Upstox publishes the files.
pub const UPSTOX_FILES: &str = "https://assets.upstox.com/market-quote/instruments/exchange";
/// How often a held file is read again.
pub const REFRESH: Duration = Duration::from_secs(2 * 60 * 60);
/// How soon a file that could not be read is tried again.
pub const RETRY: Duration = Duration::from_secs(5 * 60);
/// How long one download may take.
const CALL_LIMIT: Duration = Duration::from_secs(120);
/// The most bytes read of a compressed file.
const PACKED_LIMIT: usize = 64 << 20;
/// The most bytes a file may unpack to.
const FILE_LIMIT: u64 = 512 << 20;

/// Reads the files from one address.
#[derive(Debug, Clone)]
pub struct ContractFiles {
    base: String,
    http: reqwest::Client,
}

fn unpack(packed: &[u8], limit: u64) -> Option<Vec<u8>> {
    let mut file = Vec::new();
    flate2::read::GzDecoder::new(packed)
        .take(limit + 1)
        .read_to_end(&mut file)
        .ok()?;
    (u64::try_from(file.len()).ok()? <= limit).then_some(file)
}

impl ContractFiles {
    /// The files under `base`.
    ///
    /// # Errors
    ///
    /// When the secure connection cannot be set up on this computer.
    pub fn new(base: &str) -> anyhow::Result<Self> {
        Ok(Self {
            base: base.trim_end_matches('/').to_owned(),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(CALL_LIMIT)
                .build()?,
        })
    }

    /// `exchange`'s contracts, or `None`.
    pub async fn fetch(&self, exchange: Exchange) -> Option<ContractListing> {
        let url = format!("{}/{}.json.gz", self.base, exchange.code());
        let mut response = self.http.get(url).send().await.ok()?;
        if response.status() != reqwest::StatusCode::OK {
            return None;
        }
        let mut packed = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if packed.len() + chunk.len() > PACKED_LIMIT {
                return None;
            }
            packed.extend_from_slice(&chunk);
        }
        tokio::task::spawn_blocking(move || {
            ContractListing::from_upstox(&unpack(&packed, FILE_LIMIT)?).ok()
        })
        .await
        .ok()?
    }
}

/// How long to wait at `now` before the next read of a held file: until the
/// day's file is due, and no longer than [`REFRESH`].
fn wait_after(now: IstDateTime) -> Duration {
    let due = FILE_FROM - now.time();
    let due = if due.is_positive() {
        due
    } else {
        due + time::Duration::DAY
    };
    Duration::try_from(due).unwrap_or(RETRY).min(REFRESH)
}

/// Loads `exchange`'s file into `listings`, and keeps doing so, forever.
pub async fn keep_loaded(
    files: ContractFiles,
    exchange: Exchange,
    listings: Arc<LoadedListings>,
    clock: Arc<dyn Clock>,
) {
    loop {
        let day = file_day(clock.now());
        let wait = if let Some(listing) = files.fetch(exchange).await {
            listings.load(exchange, day, listing);
            wait_after(clock.now())
        } else {
            RETRY
        };
        tokio::time::sleep(wait).await;
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use time::macros::datetime;

    use super::*;

    fn packed(bytes: &[u8]) -> Vec<u8> {
        let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        out.write_all(bytes).expect("write");
        out.finish().expect("finish")
    }

    #[test]
    fn a_file_is_unpacked_up_to_its_limit() {
        assert_eq!(unpack(&packed(b"[1,2]"), 5).as_deref(), Some(&b"[1,2]"[..]));
        assert_eq!(unpack(&packed(b"[1,2]"), 4), None, "too large");
        assert_eq!(unpack(b"[1,2]", 100), None, "not compressed");
        let cut = packed(b"[1,2]");
        assert_eq!(unpack(&cut[..cut.len() - 4], 100), None, "cut short");
    }

    #[test]
    fn the_next_read_is_when_the_days_file_is_due_or_sooner() {
        let at = |when: time::PrimitiveDateTime| IstDateTime::new(when.date(), when.time());
        assert_eq!(
            wait_after(at(datetime!(2026-12-21 6:00))),
            Duration::from_secs(30 * 60)
        );
        assert_eq!(wait_after(at(datetime!(2026-12-21 6:30))), REFRESH);
        assert_eq!(wait_after(at(datetime!(2026-12-21 23:00))), REFRESH);
    }
}
