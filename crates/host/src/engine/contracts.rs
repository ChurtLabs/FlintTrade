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
//!
//! Zerodha's contract file, for the names its orders carry, is one file for
//! every exchange, also public. It is read only where there is an account at
//! Zerodha, and says no day of its own: one read since the day's file was due
//! counts as the day's, and it is read again once Zerodha has made the new
//! one ([`KITE_FROM`]).
//!
//! Dhan's and Groww's are each one file for every exchange too, and are read
//! the same way, where there is an account there.
//!
//! TradeSmart's symbol files, public too, are one zip for each exchange and
//! say no day either; they are read in the same way, where there is an
//! account at TradeSmart. The zips are unpacked by [`super::zip`].
//!
//! INDmoney's come in three, shares, contracts and indices, and are asked for
//! with the token of an account signed in there, as its documents do. So its
//! names are known only once someone has signed in.
//!
//! Kotak Neo's are the same in this: it says where the day's files are only to
//! an account signed in there. The files themselves are public.

use std::io::Read as _;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use flinttrade_brokers::BrokerSession;
use flinttrade_brokers::kotakneo::KotakNeoAccount;
use flinttrade_core::codes::Exchange as Code;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::listing::{ContractListing, ListingFault};
use flinttrade_engine::contracts::{
    BanList, FundedShares, IntradayShares, LoadedListings, file_day,
};
use flinttrade_engine::market::Exchange;
use reqwest::header::{AUTHORIZATION, HeaderValue, IF_MODIFIED_SINCE, LAST_MODIFIED};
use time::{Date, OffsetDateTime, Time};

use super::zip;
use crate::prices::hub::Clock;

/// Where Upstox publishes the files.
pub const UPSTOX_FILES: &str = "https://assets.upstox.com/market-quote/instruments/exchange";
/// Where Zerodha publishes its file.
pub const KITE_INSTRUMENTS: &str = "https://api.kite.trade/instruments";
/// When the day's file is sure to be out: Zerodha asks for it to be read once
/// a day, from half past eight.
pub const KITE_FROM: Time = time::macros::time!(8:30);
/// Where Dhan publishes its file.
pub const DHAN_INSTRUMENTS: &str = "https://images.dhan.co/api-data/api-scrip-master.csv";
/// When Dhan's file is read for the day. Its documents name no time; this is
/// the one its users go by.
pub const DHAN_FROM: Time = time::macros::time!(8:30);
/// Where Groww publishes its file.
pub const GROWW_INSTRUMENTS: &str = "https://growwapi-assets.groww.in/instruments/instrument.csv";
/// When Groww's file is read for the day. Its documents name no time either.
pub const GROWW_FROM: Time = time::macros::time!(8:30);
/// Where TradeSmart publishes its symbol files.
pub const TRADESMART_FILES: &str = "https://v2api.tradesmartonline.in";
/// When TradeSmart's files for the day are out, by its own SDK.
pub const TRADESMART_FROM: Time = time::macros::time!(7:00);
/// Where INDmoney's files are asked for.
pub const INDMONEY_INSTRUMENTS: &str = "https://api.indstocks.com/market/instruments";
/// When INDmoney's files are read for the day. Its documents name no time.
pub const INDMONEY_FROM: Time = time::macros::time!(8:30);
/// When Kotak Neo's files are read for the day. Its documents name no time.
pub const KOTAKNEO_FROM: Time = time::macros::time!(8:30);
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

const UNREACHED: &str = "the server could not be reached";

/// The answer's body, or why there is none: it broke off or is over `limit`.
async fn whole(mut response: reqwest::Response, limit: usize) -> Result<Vec<u8>, &'static str> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| UNREACHED)? {
        if body.len() + chunk.len() > limit {
            return Err("the file is too large");
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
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
        const UNREAD: &str = "the file does not read";
        let url = format!("{}/{name}.json.gz", self.base);
        let mut request = self.http.get(url);
        if let Some(held) = held {
            request = request.header(IF_MODIFIED_SINCE, held);
        }
        let response = request.send().await.map_err(|_| UNREACHED)?;
        match response.status() {
            reqwest::StatusCode::OK => {}
            reqwest::StatusCode::NOT_MODIFIED if held.is_some() => return Ok(Fetched::Unchanged),
            status => return Err(format!("the server answered {status}")),
        }
        let dated = response.headers().get(LAST_MODIFIED).cloned();
        let (changed, day) = dated
            .and_then(|changed| changed_on(&changed).map(|day| (changed, day)))
            .ok_or("the file has no date")?;
        let packed = whole(response, PACKED_LIMIT).await?;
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
        let response = self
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
        let file = whole(response, BAN_LIMIT).await.ok()?;
        BanList::from_nse(std::str::from_utf8(&file).ok()?)
    }
}

/// A broker's file that holds every exchange in one and says no day.
#[derive(Debug, Clone)]
pub struct WholeFile {
    url: String,
    /// When the day's is out.
    from: Time,
    /// A header to ask with.
    header: Option<(&'static str, &'static str)>,
    read: fn(Code, &[u8]) -> Result<ContractListing, ListingFault>,
}

impl WholeFile {
    /// Zerodha's, at `url`.
    #[must_use]
    pub fn zerodha(url: &str) -> Self {
        Self {
            url: url.to_owned(),
            from: KITE_FROM,
            header: Some(("X-Kite-Version", "3")),
            read: ContractListing::from_zerodha,
        }
    }

    /// Dhan's, at `url`.
    #[must_use]
    pub fn dhan(url: &str) -> Self {
        Self {
            url: url.to_owned(),
            from: DHAN_FROM,
            header: None,
            read: ContractListing::from_dhan,
        }
    }

    /// Groww's, at `url`.
    #[must_use]
    pub fn groww(url: &str) -> Self {
        Self {
            url: url.to_owned(),
            from: GROWW_FROM,
            header: None,
            read: ContractListing::from_groww,
        }
    }
}

impl ContractFiles {
    /// NSE's and BSE's part of `file`; `None` when it cannot be read.
    pub async fn whole(&self, file: &WholeFile) -> Option<[(Exchange, ContractListing); 2]> {
        let mut request = self.http.get(&file.url);
        if let Some((name, value)) = file.header {
            request = request.header(name, value);
        }
        let read_part = file.read;
        let response = request.send().await.ok()?;
        if response.status() != reqwest::StatusCode::OK {
            return None;
        }
        let file = whole(response, PACKED_LIMIT).await.ok()?;
        let read = move || {
            // It may come packed, whether or not that was asked for.
            let file = if file.starts_with(&[0x1f, 0x8b]) {
                unpack(&file, FILE_LIMIT)?
            } else {
                file
            };
            let part = |code| read_part(code, &file).ok();
            Some([
                (Exchange::Nse, part(Code::Nse)?),
                (Exchange::Bse, part(Code::Bse)?),
            ])
        };
        tokio::task::spawn_blocking(read).await.ok()?
    }
}

impl ContractFiles {
    /// `exchange`'s part of TradeSmart's files under `base`; `None` when they
    /// cannot be read.
    pub async fn tradesmart(&self, base: &str, exchange: Exchange) -> Option<ContractListing> {
        let (shares, contracts) = match exchange {
            Exchange::Nse => (Code::Nse, Code::Nfo),
            Exchange::Bse => (Code::Bse, Code::Bfo),
            // Their lots are not read from this broker.
            Exchange::Mcx | Exchange::Cds => return None,
        };
        let mut packed = Vec::new();
        for code in [shares, contracts] {
            let url = format!("{base}/{}_symbols.txt.zip", code.code());
            let response = self.http.get(url).send().await.ok()?;
            if response.status() != reqwest::StatusCode::OK {
                return None;
            }
            packed.push(whole(response, PACKED_LIMIT).await.ok()?);
        }
        let read = move || {
            let [of_shares, of_contracts] = packed.as_slice() else {
                return None;
            };
            let of_shares = zip::only_text(of_shares, FILE_LIMIT)?;
            let of_contracts = zip::only_text(of_contracts, FILE_LIMIT)?;
            ContractListing::from_tradesmart(shares, &of_shares, &of_contracts).ok()
        };
        tokio::task::spawn_blocking(read).await.ok()?
    }
}

impl ContractFiles {
    /// NSE's and BSE's part of INDmoney's files at `url`, asked for with
    /// `session`; `None` when they cannot be read.
    pub async fn indmoney(
        &self,
        url: &str,
        session: &BrokerSession,
    ) -> Option<[(Exchange, ContractListing); 2]> {
        let mut token = HeaderValue::from_str(session.token.expose_secret()).ok()?;
        token.set_sensitive(true);
        let mut files = Vec::new();
        for source in ["equity", "fno", "index"] {
            let request = self.http.get(format!("{url}?source={source}"));
            let response = request.header(AUTHORIZATION, &token).send().await.ok()?;
            if response.status() != reqwest::StatusCode::OK {
                return None;
            }
            files.push(whole(response, PACKED_LIMIT).await.ok()?);
        }
        let read = move || {
            let [shares, contracts, indices] = files.as_slice() else {
                return None;
            };
            let part = |code| ContractListing::from_indmoney(code, shares, contracts, indices).ok();
            Some([
                (Exchange::Nse, part(Code::Nse)?),
                (Exchange::Bse, part(Code::Bse)?),
            ])
        };
        tokio::task::spawn_blocking(read).await.ok()?
    }
}

impl ContractFiles {
    /// NSE's and BSE's part of Kotak Neo's files, which `kotak` is asked for
    /// with `session`; `None` when they cannot be read.
    pub async fn kotakneo(
        &self,
        kotak: &KotakNeoAccount,
        session: &BrokerSession,
    ) -> Option<[(Exchange, ContractListing); 2]> {
        let mut files = Vec::new();
        for address in kotak.contract_files(session).await.ok()? {
            let response = self.http.get(address).send().await.ok()?;
            if response.status() != reqwest::StatusCode::OK {
                return None;
            }
            files.push(whole(response, PACKED_LIMIT).await.ok()?);
        }
        let read = move || {
            let [shares, contracts, bse_shares, bse_contracts] = files.as_slice() else {
                return None;
            };
            let part = |code, shares, contracts| {
                ContractListing::from_kotakneo(code, shares, contracts).ok()
            };
            Some([
                (Exchange::Nse, part(Code::Nse, shares, contracts)?),
                (Exchange::Bse, part(Code::Bse, bse_shares, bse_contracts)?),
            ])
        };
        tokio::task::spawn_blocking(read).await.ok()?
    }
}

/// When a file that says no day was asked for, and read.
struct Undated {
    /// When the day's is out.
    from: Time,
    read: Option<IstDateTime>,
    asked: Option<IstDateTime>,
}

impl Undated {
    const fn new(from: Time) -> Self {
        Self {
            from,
            read: None,
            asked: None,
        }
    }

    /// Whether to ask at `now`: when none was read for the day or since the
    /// day's is out, and not within [`RETRY`] of asking.
    fn is_due(&self, now: IstDateTime) -> bool {
        let current = self.read.is_some_and(|read| {
            file_day(read) == file_day(now) && (now.time() < self.from || read.time() >= self.from)
        });
        let waiting = self.asked.is_some_and(|asked| {
            let passed = now.as_offset() - asked.as_offset();
            !passed.is_negative() && passed < RETRY
        });
        !current && !waiting
    }
}

/// Loads a broker's names from `whole` into `names` while `wanted`, and keeps
/// doing so, forever.
pub async fn keep_whole_loaded<W: Future<Output = bool>>(
    files: ContractFiles,
    whole: WholeFile,
    names: Arc<LoadedListings>,
    clock: Arc<dyn Clock>,
    wanted: impl Fn() -> W,
) {
    let mut file = Undated::new(whole.from);
    loop {
        let now = clock.now();
        if file.is_due(now) && wanted().await {
            file.asked = Some(now);
            if let Some(parts) = files.whole(&whole).await {
                for (exchange, listing) in parts {
                    names.load(exchange, file_day(now), listing);
                }
                file.read = Some(now);
            }
        }
        tokio::time::sleep(LOOK).await;
    }
}

/// Loads TradeSmart's names for `exchange` from its files under `base` into
/// `names` while `wanted`, and keeps doing so, forever.
pub async fn keep_tradesmart_loaded<W: Future<Output = bool>>(
    files: ContractFiles,
    base: String,
    exchange: Exchange,
    names: Arc<LoadedListings>,
    clock: Arc<dyn Clock>,
    wanted: impl Fn() -> W,
) {
    let mut file = Undated::new(TRADESMART_FROM);
    loop {
        let now = clock.now();
        if file.is_due(now) && wanted().await {
            file.asked = Some(now);
            if let Some(listing) = files.tradesmart(&base, exchange).await {
                names.load(exchange, file_day(now), listing);
                file.read = Some(now);
            }
        }
        tokio::time::sleep(LOOK).await;
    }
}

/// Loads INDmoney's names from its files at `url` into `names` while there is
/// a `session` to ask with, and keeps doing so, forever.
pub async fn keep_indmoney_loaded<S: Future<Output = Option<Arc<BrokerSession>>>>(
    files: ContractFiles,
    url: String,
    names: Arc<LoadedListings>,
    clock: Arc<dyn Clock>,
    session: impl Fn() -> S,
) {
    let mut file = Undated::new(INDMONEY_FROM);
    loop {
        let now = clock.now();
        if file.is_due(now)
            && let Some(session) = session().await
        {
            file.asked = Some(now);
            if let Some(parts) = files.indmoney(&url, &session).await {
                for (exchange, listing) in parts {
                    names.load(exchange, file_day(now), listing);
                }
                file.read = Some(now);
            }
        }
        tokio::time::sleep(LOOK).await;
    }
}

/// Loads Kotak Neo's names into `names` while there is a `session` to ask
/// `kotak` for its files with, and keeps doing so, forever.
pub async fn keep_kotakneo_loaded<S: Future<Output = Option<Arc<BrokerSession>>>>(
    files: ContractFiles,
    kotak: KotakNeoAccount,
    names: Arc<LoadedListings>,
    clock: Arc<dyn Clock>,
    session: impl Fn() -> S,
) {
    let mut file = Undated::new(KOTAKNEO_FROM);
    loop {
        let now = clock.now();
        if file.is_due(now)
            && let Some(session) = session().await
        {
            file.asked = Some(now);
            if let Some(parts) = files.kotakneo(&kotak, &session).await {
                for (exchange, listing) in parts {
                    names.load(exchange, file_day(now), listing);
                }
                file.read = Some(now);
            }
        }
        tokio::time::sleep(LOOK).await;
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

/// Loads the shares Upstox funds (MTF) into `listings`, and keeps doing so,
/// forever.
pub async fn keep_funded_loaded(
    files: ContractFiles,
    listings: Arc<LoadedListings>,
    clock: Arc<dyn Clock>,
) {
    keep(
        files,
        "MTF".to_owned(),
        clock,
        |packed| FundedShares::from_upstox(&unpacked(packed)?),
        move |day, shares| listings.load_funded(day, shares),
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

    #[test]
    fn zerodhas_file_is_read_when_the_day_begins_and_once_it_is_new() {
        let due = |now, read: Option<_>, asked: Option<_>| {
            let file = Undated {
                from: KITE_FROM,
                read: read.map(at),
                asked: asked.map(at),
            };
            file.is_due(at(now))
        };
        let early = datetime!(2026-12-21 7:00);
        let late = datetime!(2026-12-21 8:31);
        assert!(due(early, None, None));
        assert!(!due(datetime!(2026-12-21 8:29), Some(early), Some(early)));
        assert!(due(datetime!(2026-12-21 8:30), Some(early), Some(early)));
        assert!(!due(datetime!(2026-12-21 23:59), Some(late), Some(late)));
        assert!(!due(datetime!(2026-12-22 6:29), Some(late), Some(late)));
        assert!(due(datetime!(2026-12-22 6:30), Some(late), Some(late)));
        // One read after midnight is the day before's.
        let night = datetime!(2026-12-22 1:00);
        assert!(!due(datetime!(2026-12-22 6:00), Some(night), Some(night)));
        assert!(due(datetime!(2026-12-22 6:30), Some(night), Some(night)));
        // One that did not come is asked for again soon, not at once.
        assert!(!due(datetime!(2026-12-21 7:04), None, Some(early)));
        assert!(due(datetime!(2026-12-21 7:05), None, Some(early)));
    }
}
