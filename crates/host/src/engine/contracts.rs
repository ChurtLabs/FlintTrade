//! Each contract's lot size and freeze for the engine, from Upstox's daily
//! instrument files.
//!
//! One file per exchange (`NSE.json.gz`, `BSE.json.gz`), public and read with
//! no sign-in. Each is read when the engine starts and again when a new day's
//! file is due (`FILE_FROM`). The day a file is for is the date Upstox last
//! changed it, so one that is late is not taken for today's: it is asked for
//! again every [`RETRY`] until it is there, and new orders on that exchange's
//! futures and options are refused meanwhile. A file held for the day is
//! checked for a correction every [`REFRESH`]. A file that has not changed is
//! not downloaded again.
//!
//! The stocks in the day's F&O ban come from NSE's own list, asked for at the
//! same times. Its heading says the day it is for. The shares Upstox takes
//! intraday come from its `NSE_MIS.json.gz` and `BSE_MIS.json.gz`, read as the
//! contract files are.

use std::io::Read as _;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::listing::ContractListing;
use flinttrade_engine::contracts::{BanList, IntradayShares, LoadedListings, file_day};
use flinttrade_engine::market::Exchange;
use reqwest::header::{HeaderValue, IF_MODIFIED_SINCE, LAST_MODIFIED};
use time::{Date, OffsetDateTime};

use crate::prices::hub::Clock;

/// Where Upstox publishes the files.
pub const UPSTOX_FILES: &str = "https://assets.upstox.com/market-quote/instruments/exchange";
/// Where NSE publishes the stocks in the F&O ban.
pub const NSE_BAN_LIST: &str = "https://nsearchives.nseindia.com/content/fo/fo_secban.csv";
/// How often the day's file is checked for a correction.
pub const REFRESH: time::Duration = time::Duration::hours(2);
/// How soon a file that is late or could not be read is tried again.
pub const RETRY: time::Duration = time::Duration::minutes(5);
/// How often the clock is looked at. The time is compared, not counted, so a
/// computer that slept reads the new day's file as soon as it wakes.
const LOOK: Duration = Duration::from_secs(30);
/// How long one download may take.
const CALL_LIMIT: Duration = Duration::from_secs(120);
/// The most bytes read of a compressed file.
const PACKED_LIMIT: usize = 64 << 20;
/// The most bytes read of the ban list.
const BAN_LIMIT: usize = 64 << 10;
/// The most bytes a file may unpack to.
const FILE_LIMIT: u64 = 512 << 20;

/// How the files' servers are told who asks. Upstox's answers 403 to a
/// caller that does not say.
pub(crate) const CALLER: &str = "FlintTrade";

/// Reads the files from one address.
#[derive(Debug, Clone)]
pub struct ContractFiles {
    base: String,
    http: reqwest::Client,
}

/// What asking for a file answered.
#[derive(Debug)]
pub enum Fetched<T> {
    /// A file, the day it is for and when it changed, as the server wrote it.
    File(Date, HeaderValue, T),
    /// The file read before has not changed.
    Unchanged,
    /// No file, one that cannot be read, or one with no date, and why.
    Failed(String),
}

/// The day in IST a file last changed on.
fn changed_on(changed: &HeaderValue) -> Option<Date> {
    let at: SystemTime = httpdate::parse_http_date(changed.to_str().ok()?).ok()?;
    Some(IstDateTime::from_offset(OffsetDateTime::from(at)).date())
}

/// A packed instrument file's rows.
pub(crate) fn unpacked(packed: &[u8]) -> Option<Vec<u8>> {
    unpack(packed, FILE_LIMIT)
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
                .user_agent(CALLER)
                .redirect(reqwest::redirect::Policy::none())
                .timeout(CALL_LIMIT)
                .build()?,
        })
    }

    /// What `read` makes of the packed file `name`, unless it has not changed since
    /// `held`.
    async fn fetch<T: Send + 'static>(
        &self,
        name: &str,
        held: Option<&HeaderValue>,
        read: impl FnOnce(&[u8]) -> Option<T> + Send + 'static,
    ) -> Fetched<T> {
        self.ask(name, held, read)
            .await
            .unwrap_or_else(Fetched::Failed)
    }

    async fn ask<T: Send + 'static>(
        &self,
        name: &str,
        held: Option<&HeaderValue>,
        read: impl FnOnce(&[u8]) -> Option<T> + Send + 'static,
    ) -> Result<Fetched<T>, String> {
        const UNREACHED: &str = "the server could not be reached";
        const UNREAD: &str = "the file does not read";
        let url = format!("{}/{name}.json.gz", self.base);
        let mut request = self.http.get(url);
        if let Some(held) = held {
            request = request.header(IF_MODIFIED_SINCE, held);
        }
        let mut response = request.send().await.map_err(|_| UNREACHED)?;
        match response.status() {
            reqwest::StatusCode::OK => {}
            reqwest::StatusCode::NOT_MODIFIED if held.is_some() => return Ok(Fetched::Unchanged),
            status => return Err(format!("the server answered {status}")),
        }
        let dated = response.headers().get(LAST_MODIFIED).cloned();
        let (changed, day) = dated
            .and_then(|changed| changed_on(&changed).map(|day| (changed, day)))
            .ok_or("the file has no date")?;
        let mut packed = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| UNREACHED)? {
            if packed.len() + chunk.len() > PACKED_LIMIT {
                return Err("the file is too large".to_owned());
            }
            packed.extend_from_slice(&chunk);
        }
        let file = tokio::task::spawn_blocking(move || read(&packed))
            .await
            .ok()
            .flatten()
            .ok_or(UNREAD)?;
        Ok(Fetched::File(day, changed, file))
    }
}

impl ContractFiles {
    /// NSE's ban list at `url`; `None` when it cannot be read.
    pub async fn ban_list(&self, url: &str) -> Option<BanList> {
        let mut response = self
            .http
            .get(url)
            .header(
                reqwest::header::USER_AGENT,
                "Mozilla/5.0 (compatible; FlintTrade)",
            )
            .send()
            .await
            .ok()?;
        if response.status() != reqwest::StatusCode::OK {
            return None;
        }
        let mut file = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if file.len() + chunk.len() > BAN_LIMIT {
                return None;
            }
            file.extend_from_slice(&chunk);
        }
        BanList::from_nse(std::str::from_utf8(&file).ok()?)
    }
}

/// Loads the ban list at `url` into `listings`, and keeps doing so, forever.
pub async fn keep_ban_loaded(
    files: ContractFiles,
    url: String,
    listings: Arc<LoadedListings>,
    clock: Arc<dyn Clock>,
) {
    let mut held = None;
    let mut asked = None;
    let mut failing = false;
    loop {
        let now = clock.now();
        // The list is out the evening before, so one for a later day must
        // not replace today's.
        if is_due(now, held, asked) {
            asked = Some(now);
            let list = files.ban_list(&url).await;
            if list.is_none() && !failing {
                eprintln!("flinttrade-host: NSE's F&O ban list could not be read; trying again");
            }
            failing = list.is_none();
            if let Some(list) = list
                && list.day <= now.date()
            {
                held = Some(list.day);
                listings.load_ban(list);
            }
        }
        tokio::time::sleep(LOOK).await;
    }
}

/// Whether to ask for a file at `now`: at once when none was asked for or the
/// clock went back, after [`REFRESH`] when the one held is the day's, and
/// after [`RETRY`] when it is not.
fn is_due(now: IstDateTime, held: Option<Date>, asked: Option<IstDateTime>) -> bool {
    let Some(asked) = asked else { return true };
    let passed = now.as_offset() - asked.as_offset();
    let wait = if held == Some(file_day(now)) {
        REFRESH
    } else {
        RETRY
    };
    passed.is_negative() || passed >= wait
}

/// Loads `exchange`'s contracts into `listings`, and keeps doing so, forever.
pub async fn keep_loaded(
    files: ContractFiles,
    exchange: Exchange,
    listings: Arc<LoadedListings>,
    clock: Arc<dyn Clock>,
) {
    keep(
        files,
        exchange.code().to_owned(),
        clock,
        |packed| ContractListing::from_upstox(&unpacked(packed)?).ok(),
        move |day, listing| listings.load(exchange, day, listing),
    )
    .await;
}

/// Loads the shares Upstox takes intraday on `exchange` into `listings`, and
/// keeps doing so, forever.
pub async fn keep_intraday_loaded(
    files: ContractFiles,
    exchange: Exchange,
    listings: Arc<LoadedListings>,
    clock: Arc<dyn Clock>,
) {
    keep(
        files,
        format!("{}_MIS", exchange.code()),
        clock,
        move |packed| IntradayShares::from_upstox(exchange, &unpacked(packed)?),
        move |day, shares| listings.load_intraday(exchange, day, shares),
    )
    .await;
}

/// Hands `load` what `read` makes of the packed file `name`, each time it
/// changes, forever. Why a file could not be read is said in the log, once
/// until it changes.
pub(crate) async fn keep<T: Send + 'static>(
    files: ContractFiles,
    name: String,
    clock: Arc<dyn Clock>,
    read: impl Fn(&[u8]) -> Option<T> + Copy + Send + 'static,
    load: impl Fn(Date, T),
) {
    let mut held: Option<(Date, HeaderValue)> = None;
    let mut asked = None;
    let mut failing = None;
    loop {
        let now = clock.now();
        if is_due(now, held.as_ref().map(|(day, _)| *day), asked) {
            asked = Some(now);
            let changed = held.as_ref().map(|(_, changed)| changed);
            let mut failed = None;
            match files.fetch(&name, changed, read).await {
                Fetched::File(day, changed, file) => {
                    load(day, file);
                    held = Some((day, changed));
                }
                Fetched::Unchanged => {}
                Fetched::Failed(why) => {
                    if failing.as_ref() != Some(&why) {
                        eprintln!(
                            "flinttrade-host: {name}.json.gz could not be read, {why}; trying again"
                        );
                    }
                    failed = Some(why);
                }
            }
            failing = failed;
        }
        tokio::time::sleep(LOOK).await;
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

    /// Upstox's file server: 403 to a caller that does not say who it is,
    /// and 404 for any file but `NSE.json.gz`.
    async fn file_server() -> String {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("address"));
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut asked = Vec::new();
                while !asked.ends_with(b"\r\n\r\n") {
                    asked.push(stream.read_u8().await.expect("request"));
                }
                let asked = String::from_utf8(asked).expect("text").to_lowercase();
                let status = if !asked.contains("\r\nuser-agent: ") {
                    "403 Forbidden"
                } else if asked.starts_with("get /nse.json.gz ") {
                    "200 OK"
                } else {
                    "404 Not Found"
                };
                let file = packed(b"[]");
                let head = format!(
                    "HTTP/1.1 {status}\r\nlast-modified: Mon, 21 Dec 2026 00:32:10 GMT\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n",
                    file.len()
                );
                stream.write_all(head.as_bytes()).await.expect("head");
                stream.write_all(&file).await.expect("file");
            }
        });
        base
    }

    #[tokio::test]
    async fn the_file_server_is_told_who_asks() {
        let files = ContractFiles::new(&file_server().await).expect("files");
        let fetched = files.fetch("NSE", None, unpacked).await;
        assert!(
            matches!(&fetched, Fetched::File(_, _, file) if file == b"[]"),
            "{fetched:?}"
        );
    }

    #[tokio::test]
    async fn a_file_that_is_not_there_says_why() {
        let files = ContractFiles::new(&file_server().await).expect("files");
        let why = |fetched| match fetched {
            Fetched::Failed(why) => why,
            other => panic!("{other:?}"),
        };
        let missing = files.fetch("BSE", None, |_: &[u8]| Some(())).await;
        assert_eq!(why(missing), "the server answered 404 Not Found");
        let unread = files.fetch("NSE", None, |_: &[u8]| None::<()>).await;
        assert_eq!(why(unread), "the file does not read");
        let gone = ContractFiles::new("http://127.0.0.1:9").expect("files");
        let gone = gone.fetch("NSE", None, |_: &[u8]| Some(())).await;
        assert_eq!(why(gone), "the server could not be reached");
    }

    fn at(when: time::PrimitiveDateTime) -> IstDateTime {
        IstDateTime::new(when.date(), when.time())
    }

    #[test]
    fn a_file_is_for_the_day_in_india_it_changed_on() {
        let day = |text: &'static str| changed_on(&HeaderValue::from_static(text));
        let monday = datetime!(2026-12-21 0:00).date();
        assert_eq!(day("Mon, 21 Dec 2026 00:32:10 GMT"), Some(monday));
        assert_eq!(day("Sun, 20 Dec 2026 18:30:00 GMT"), Some(monday));
        assert_eq!(
            day("Sun, 20 Dec 2026 18:29:59 GMT"),
            monday.previous_day(),
            "still the day before in India"
        );
        assert_eq!(day("today"), None);
    }

    #[test]
    fn a_file_is_asked_for_until_it_is_the_days() {
        let monday = datetime!(2026-12-21 0:00).date();
        let due = |now, held, asked| is_due(at(now), held, asked);
        assert!(due(datetime!(2026-12-21 9:00), None, None));
        // Held for the day: only a correction is looked for.
        let asked = Some(at(datetime!(2026-12-21 8:00)));
        assert!(!due(datetime!(2026-12-21 9:59), Some(monday), asked));
        assert!(due(datetime!(2026-12-21 10:00), Some(monday), asked));
        // Late: again soon.
        let friday = Some(datetime!(2026-12-18 0:00).date());
        assert!(!due(datetime!(2026-12-21 8:04), friday, asked));
        assert!(due(datetime!(2026-12-21 8:05), friday, asked));
        // A computer that slept past the day's change asks when it wakes.
        let late = Some(at(datetime!(2026-12-21 23:00)));
        assert!(due(datetime!(2026-12-22 9:10), Some(monday), late));
        // The clock was put back.
        assert!(due(datetime!(2026-12-21 7:00), Some(monday), asked));
    }
}
