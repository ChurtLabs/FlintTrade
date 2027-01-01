//! Past candles for the charts and, later, the backtests.
//!
//! `GET /api/v1/prices/history?instrument=NSE:INE002A01018&interval=1m&from=2026-12-01&to=2026-12-24`
//! answers from the candles kept in the workspace
//! ([`flinttrade_store::candles`]) and downloads only the days never
//! downloaded, from Upstox. While a day is under way its candles so far are
//! asked for each time and kept as they finish.
//!
//! After a split or a bonus Upstox divides a share's past prices, so those
//! kept from before are on another scale than those downloaded after. Before
//! a share's candles are given for the first time on a day, its daily ones
//! are therefore read again from the first day kept: the days whose own
//! candle changed are downloaded anew, minutes included.
//!
//! Upstox's SDK describes these calls as open to anyone and its pages show
//! them with a token. They are sent without one; should Upstox refuse that,
//! the answer is `history_sign_in_needed`. Those of contracts that have
//! expired need an account; see `history/expired.rs`. A coin's come from Delta
//! Exchange; see `history/crypto.rs`.

mod crypto;
pub(crate) mod expired;
mod options;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::data::time::BarInterval;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::Response as Answer;
use flinttrade_engine::jwt::JwtVerifier;
use flinttrade_engine::session::{Session, session};
use flinttrade_feed::history::{self, Length, Page};
use flinttrade_feed::model::InstrumentId;
use flinttrade_store::candles::{Candles, CandlesError, Downloaded, Kept, Series};
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Value, json};
use time::format_description::well_known::{Iso8601, Rfc3339};
use time::{Date, Duration as Days, Time};

use crate::engine;
use crate::link::decode;
use crate::listed::{ListedBook, refuse, success};
use crate::prices::hub::Clock;
use crate::prices::{PriceService, query};
use crate::proxy::Body;
use crate::upstox::Upstox;

pub(crate) use self::options::{Chains, order_code};

/// The candles' path.
pub const HISTORY_PATH: &str = "/api/v1/prices/history";
/// The path of the lists of contracts that have expired.
pub const EXPIRED_PATH: &str = "/api/v1/prices/expired";
/// Where Upstox answers.
pub const UPSTOX_API: &str = "https://api.upstox.com";
/// The source's name in the store.
const SOURCE: &str = "upstox";
/// How long one ask may take.
const CALL_LIMIT: Duration = Duration::from_secs(30);
/// The most bytes read of an answer.
const ANSWER_LIMIT: usize = 16 << 20;
/// The wait after each ask. Upstox takes 2,000 in 30 minutes from one user,
/// and the user's other reads count towards it.
const PACE: Duration = Duration::from_millis(250);
/// The most days of one-minute candles in one answer.
const MINUTE_DAYS: i64 = 31;
/// The most days of daily candles in one answer.
const DAILY_DAYS: i64 = 3_660;

/// The days a check of a share's daily candles covers at the least, as the
/// last one or two do not count as downloaded yet.
const CHECKED: Days = Days::days(7);
/// What a share's past prices were divided for. Its other falls, as after
/// rights, a dividend or most demergers, are in them.
const ADJUSTED_FOR: [&str; 2] = ["split", "bonus"];

/// Why there are no candles to give.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// Upstox did not answer, or not in its shape.
    Unavailable,
    /// What was asked for does not read.
    Invalid,
    /// Upstox wants a signed-in user.
    SignIn,
    /// Upstox gives it to users of its Plus plan only.
    Plan,
    /// Upstox's limit on asks is reached.
    TooMany,
    /// No list names this future or option, so it can't be kept safely.
    Unlisted,
    /// Upstox does not know the instrument.
    Unknown,
    /// The store refused.
    Store,
}

impl Fault {
    fn answer(self) -> Answer {
        let (status, code) = self.code();
        refuse(status, code)
    }

    const fn code(self) -> (StatusCode, &'static str) {
        match self {
            Self::Unavailable => (StatusCode::BAD_GATEWAY, "history_unavailable"),
            Self::Invalid => (StatusCode::BAD_REQUEST, "history_invalid"),
            Self::SignIn => (StatusCode::CONFLICT, "history_sign_in_needed"),
            Self::Plan => (StatusCode::CONFLICT, "history_plan_needed"),
            Self::TooMany => (StatusCode::TOO_MANY_REQUESTS, "history_busy"),
            Self::Unlisted | Self::Unknown => (StatusCode::NOT_FOUND, "no_history"),
            Self::Store => (StatusCode::INTERNAL_SERVER_ERROR, "history_not_kept"),
        }
    }
}

impl From<CandlesError> for Fault {
    fn from(error: CandlesError) -> Self {
        eprintln!("flinttrade-host: {error}");
        Self::Store
    }
}

/// What one ask names.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Ask {
    instrument: InstrumentId,
    length: Length,
    from: Date,
    to: Date,
}

impl Ask {
    fn parse(text: Option<&str>, today: Date) -> Option<Self> {
        let values = query(text)?;
        let (length, from, to) = Self::days(&values)?;
        let most = match length {
            Length::Minute => MINUTE_DAYS,
            Length::Day => DAILY_DAYS,
        };
        let fits = from <= to && to <= today && (to - from).whole_days() < most;
        fits.then_some(())?;
        Some(Self {
            instrument: decode(values.get("instrument")?, true)?.parse().ok()?,
            length,
            from,
            to,
        })
    }

    /// The length of the candles asked for, and the first and last day.
    fn days(values: &std::collections::BTreeMap<String, String>) -> Option<(Length, Date, Date)> {
        let value = |name| decode(values.get(name)?, true);
        let day = |name| Date::parse(&value(name)?, &Iso8601::DATE).ok();
        let length = match value("interval")?.as_str() {
            "1m" => Length::Minute,
            "1d" => Length::Day,
            _ => return None,
        };
        Some((length, day("from")?, day("to")?))
    }
}

/// The past candles of one workspace.
pub struct History {
    base: String,
    http: reqwest::Client,
    book: Arc<ListedBook>,
    clock: Arc<dyn Clock>,
    workspace: PathBuf,
    /// Opened on the first ask.
    store: Arc<std::sync::Mutex<Option<Candles>>>,
    /// The contracts that have expired, once an account can be asked with.
    expired: Option<expired::Expired>,
    /// Where a coin's candles come from.
    crypto: Option<String>,
    /// One download at a time, so two charts never ask for the same days.
    downloading: tokio::sync::Mutex<()>,
}

impl std::fmt::Debug for History {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("History").finish_non_exhaustive()
    }
}

impl History {
    /// The history of the workspace at `workspace`, downloaded from `base`.
    /// `book` names the contracts.
    ///
    /// # Errors
    ///
    /// When the secure connection cannot be set up on this computer.
    pub(crate) fn book(&self) -> &ListedBook {
        &self.book
    }

    pub fn new(
        base: &str,
        book: Arc<ListedBook>,
        clock: Arc<dyn Clock>,
        workspace: &Path,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            base: base.trim_end_matches('/').to_owned(),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(CALL_LIMIT)
                .build()?,
            book,
            clock,
            workspace: workspace.to_path_buf(),
            store: Arc::default(),
            expired: None,
            crypto: None,
            downloading: tokio::sync::Mutex::default(),
        })
    }

    /// Gives the candles of contracts that have expired too, with an Upstox
    /// account signed in at `prices`.
    ///
    /// # Errors
    ///
    /// When the secure connection cannot be set up on this computer.
    pub fn with_accounts(mut self, prices: Arc<PriceService>) -> anyhow::Result<Self> {
        self.expired = Some(expired::Expired::new(Upstox::new(&self.base, prices)?));
        Ok(self)
    }

    /// Gives coins' candles too, from Delta Exchange at `base`.
    #[must_use]
    pub fn with_crypto(mut self, base: &str) -> Self {
        self.crypto = Some(base.trim_end_matches('/').to_owned());
        self
    }

    /// Runs `work` on the store, off the runtime.
    async fn with_store<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Candles) -> Result<T, CandlesError> + Send + 'static,
    ) -> Result<T, Fault> {
        let store = Arc::clone(&self.store);
        let workspace = self.workspace.clone();
        tokio::task::spawn_blocking(move || {
            let mut store = store.lock().unwrap_or_else(PoisonError::into_inner);
            let open = match store.take() {
                Some(open) => open,
                None => Candles::open(&workspace)?,
            };
            work(store.insert(open))
        })
        .await
        .map_err(|_| Fault::Store)?
        .map_err(Fault::from)
    }

    /// The answer at `url`, asked for without a sign-in.
    async fn ask(&self, url: &str) -> Result<Vec<u8>, Fault> {
        let request = self
            .http
            .get(url)
            .header(http::header::ACCEPT, "application/json");
        let mut response = request.send().await.map_err(|_| Fault::Unavailable)?;
        match response.status() {
            StatusCode::OK => {}
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(Fault::SignIn),
            StatusCode::TOO_MANY_REQUESTS => return Err(Fault::TooMany),
            StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND => return Err(Fault::Unknown),
            _ => return Err(Fault::Unavailable),
        }
        let mut answer = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Fault::Unavailable)? {
            if answer.len() + chunk.len() > ANSWER_LIMIT {
                return Err(Fault::Unavailable);
            }
            answer.extend_from_slice(&chunk);
        }
        Ok(answer)
    }

    /// Downloads `days` with the ask at `path` and keeps them under `name`.
    async fn download(
        &self,
        name: &str,
        instrument: &InstrumentId,
        length: Length,
        path: &str,
        days: (Date, Date),
    ) -> Result<(), Fault> {
        // Taken before the ask: what finishes meanwhile was not yet final.
        let asked_at = self.clock.now();
        let answer = self.ask(&format!("{}{path}", self.base)).await;
        tokio::time::sleep(PACE).await;
        self.keep(name, instrument, length, days, (asked_at, &answer?))
            .await
    }

    /// Keeps the candles of `days` that Upstox answered with when asked at
    /// `asked_at`, under `name`.
    async fn keep(
        &self,
        name: &str,
        instrument: &InstrumentId,
        length: Length,
        days: (Date, Date),
        (asked_at, answer): (IstDateTime, &[u8]),
    ) -> Result<(), Fault> {
        let Page { candles, unread } =
            history::read(answer, instrument, length, days).ok_or(Fault::Unavailable)?;
        if unread > 0 {
            eprintln!("flinttrade-host: price history: {unread} candles of {name} not read");
            if candles.is_empty() {
                return Err(Fault::Unavailable);
            }
        }
        let name = name.to_owned();
        self.with_store(move |store| {
            let candles: Vec<_> = candles
                .into_iter()
                .map(|candle| Downloaded {
                    open_at: candle.open_at,
                    end_at: candle.end_at,
                    bar: candle.bar,
                })
                .collect();
            store.save(series(&name, length), days, asked_at, &candles)
        })
        .await
        .map(drop)
    }

    /// Reads a share's daily candles again, once a day, so that what a split
    /// or bonus changed is known.
    async fn check(&self, name: &str, ask: &Ask) -> Result<(), Fault> {
        let today = self.clock.now().date();
        let Some(yesterday) = today.previous_day() else {
            return Ok(());
        };
        let owned = name.to_owned();
        let first = self
            .with_store(move |store| store.first_day(&owned, SOURCE))
            .await?;
        let from = first
            .map_or(ask.from, |first| first.min(ask.from))
            .min(yesterday - CHECKED);
        let asks = history::asks(Length::Day, from, yesterday);
        let Some(&(from, _)) = asks.first() else {
            return Ok(());
        };
        let owned = name.to_owned();
        let last = self
            .with_store(move |store| store.downloaded_from(series(&owned, Length::Day), from))
            .await?;
        if last.is_some_and(|last| last.date() == today) {
            return Ok(());
        }
        // The oldest last: only once it is kept does the check count.
        for days in asks.into_iter().rev() {
            let path =
                history::path(&ask.instrument, Length::Day, days).map_err(|_| Fault::Unknown)?;
            self.download(name, &ask.instrument, Length::Day, &path, days)
                .await?;
        }
        Ok(())
    }

    /// Downloads what is missing of `ask`, kept under `name`.
    async fn fill(&self, name: &str, ask: &Ask) -> Result<(), Fault> {
        let _one = self.downloading.lock().await;
        let today = self.clock.now().date();
        let checked = if is_share(&ask.instrument) {
            self.check(name, ask).await
        } else {
            Ok(())
        };
        let (length, range) = (ask.length, (ask.from, ask.to));
        let owned = name.to_owned();
        let missing = self
            .with_store(move |store| store.missing(series(&owned, length), range))
            .await?;
        for (from, to) in missing {
            let Some(before) = today.previous_day() else {
                continue;
            };
            // What is kept was all of one scale at the last check, and can
            // serve without this one; what is downloaded now may not be.
            if from <= before {
                checked?;
            }
            for days in history::asks(length, from, to.min(before)) {
                let path =
                    history::path(&ask.instrument, length, days).map_err(|_| Fault::Unknown)?;
                self.download(name, &ask.instrument, length, &path, days)
                    .await?;
            }
            // A day's own candle is not known until the day is over.
            if to == today && length == Length::Minute {
                let path =
                    history::today_path(&ask.instrument, length).map_err(|_| Fault::Unknown)?;
                self.download(name, &ask.instrument, length, &path, (today, today))
                    .await?;
            }
        }
        Ok(())
    }

    /// The days of one ask to the source for candles of `length`, from
    /// `days.0` to `days.1`.
    pub(crate) fn parts(length: Length, days: (Date, Date)) -> Vec<(Date, Date)> {
        history::asks(length, days.0, days.1)
    }

    /// Downloads what was never downloaded of `days`. Pass one of
    /// [`Self::parts`] at a time, so a chart gets its turn in between.
    ///
    /// # Errors
    ///
    /// The code [`HISTORY_PATH`] answers with.
    pub(crate) async fn fetch(
        &self,
        instrument: &InstrumentId,
        length: Length,
        days: (Date, Date),
    ) -> Result<(), &'static str> {
        let ask = Ask {
            instrument: instrument.clone(),
            length,
            from: days.0,
            to: days.1,
        };
        let filled = match self.name(instrument) {
            Ok(name) => self.fill(&name, &ask).await,
            Err(fault) => Err(fault),
        };
        filled.map_err(|fault| fault.code().1)
    }

    /// The finished candles of `days`, `interval` long, after [`Self::fetch`]
    /// got the days or minutes they are made from. Each is as a trader saw it
    /// then. Also the moment they are read as of.
    ///
    /// # Errors
    ///
    /// The code [`HISTORY_PATH`] answers with.
    pub(crate) async fn as_seen(
        &self,
        instrument: &InstrumentId,
        interval: BarInterval,
        days: (Date, Date),
    ) -> Result<(flinttrade_lab::History, IstDateTime), &'static str> {
        let name = self.name(instrument).map_err(|fault| fault.code().1)?;
        self.named_as_seen(name, interval, days).await
    }

    /// [`Self::as_seen`] of what is kept under `name`.
    async fn named_as_seen(
        &self,
        name: String,
        interval: BarInterval,
        days: (Date, Date),
    ) -> Result<(flinttrade_lab::History, IstDateTime), &'static str> {
        let as_of = self.clock.now();
        let read = move |store: &mut Candles| {
            let ask = flinttrade_lab::Ask {
                contract: &name,
                interval,
                days,
                as_of,
            };
            Ok(flinttrade_lab::history(store, ask))
        };
        match self.with_store(read).await {
            Ok(Ok(seen)) => Ok((seen, as_of)),
            Ok(Err(error)) => {
                eprintln!("flinttrade-host: {error}");
                Err(Fault::Unavailable.code().1)
            }
            Err(fault) => Err(fault.code().1),
        }
    }

    /// The name `instrument`'s candles are kept under.
    fn name(&self, instrument: &InstrumentId) -> Result<String, Fault> {
        let today = self.clock.now().date();
        self.book
            .lasting_name(instrument, today)
            .ok_or(Fault::Unlisted)
    }

    /// The day's lists its contracts are named by.
    pub(crate) fn listed(&self) -> &ListedBook {
        &self.book
    }

    /// Today, by the clock the history goes by.
    pub(crate) fn today(&self) -> Date {
        self.clock.now().date()
    }

    async fn candles(&self, ask: &Ask) -> Result<Vec<Kept>, Fault> {
        let name = self.name(&ask.instrument)?;
        self.fill(&name, ask).await?;
        self.kept(name, ask.length, (ask.from, ask.to)).await
    }

    /// The finished candles kept under `name` for the days `from` to `to`.
    async fn kept(
        &self,
        name: String,
        length: Length,
        (from, to): (Date, Date),
    ) -> Result<Vec<Kept>, Fault> {
        let from = IstDateTime::new(from, Time::MIDNIGHT);
        let to = to.next_day().ok_or(Fault::Unknown)?;
        let to = IstDateTime::new(to, Time::MIDNIGHT);
        let as_of = self.clock.now();
        self.with_store(move |store| store.read(series(&name, length), (from, to), as_of))
            .await
    }
}

fn is_share(instrument: &InstrumentId) -> bool {
    matches!(instrument.exchange(), Exchange::Nse | Exchange::Bse)
}

fn series(name: &str, length: Length) -> Series<'_> {
    Series {
        contract: name,
        interval: length.interval(),
        source: SOURCE,
    }
}

/// `[open time, open, high, low, close, volume, open interest]`.
fn row(kept: &Kept) -> Value {
    let whole = |value: Option<Decimal>| value.map(|value| value.to_string());
    let bar = kept.bar;
    let at = kept
        .open_at
        .as_offset()
        .format(&Rfc3339)
        .unwrap_or_default();
    json!([
        at,
        bar.open.to_string(),
        bar.high.to_string(),
        bar.low.to_string(),
        bar.close.to_string(),
        whole(bar.volume),
        whole(bar.oi)
    ])
}

/// The history's route.
#[derive(Clone)]
pub struct HistoryRoutes {
    history: Arc<History>,
    verifier: Arc<JwtVerifier>,
}

impl std::fmt::Debug for HistoryRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HistoryRoutes").finish_non_exhaustive()
    }
}

impl HistoryRoutes {
    /// The route over `history`, for the operator of the workspace at
    /// `root`.
    #[must_use]
    pub fn new(history: Arc<History>, root: &Path) -> Self {
        Self {
            history,
            verifier: Arc::new(engine::verifier(root)),
        }
    }

    /// Whether `method` on `path` is answered here.
    #[must_use]
    pub fn serves(method: &Method, path: &str) -> bool {
        method == Method::GET && matches!(path, HISTORY_PATH | EXPIRED_PATH)
    }

    /// Answers the route for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let query = request.uri().query().map(str::to_owned);
        let listing = request.uri().path() == EXPIRED_PATH;
        let request = match engine::read(request, &peer.ip().to_string()).await {
            Ok(request) => request,
            Err(refused) => return *refused,
        };
        let verifier = Arc::clone(&self.verifier);
        // The session check reads files, so off the runtime.
        let signed_in = tokio::task::spawn_blocking(move || {
            session(verifier.as_ref(), &request)
                .is_some_and(|session| Session::is_full_session(&session))
        })
        .await
        .unwrap_or(false);
        engine::answer(if signed_in {
            self.answer(listing, query.as_deref()).await
        } else {
            refuse(StatusCode::UNAUTHORIZED, "Unauthorized")
        })
    }

    async fn answer(&self, listing: bool, query: Option<&str>) -> Answer {
        let names_contract =
            |text| crate::prices::query(text).is_some_and(|q| q.contains_key("contract"));
        let told =
            |told: Result<Value, Fault>| told.map_or_else(Fault::answer, |data| success(&data));
        if listing {
            return told(self.history.expired_list(query).await);
        }
        if names_contract(query) {
            return told(self.history.of_expired(query).await);
        }
        let today = self.history.clock.now().date();
        let Some(mut ask) = Ask::parse(query, today) else {
            return refuse(StatusCode::BAD_REQUEST, "history_invalid");
        };
        ask.instrument = self.history.book.index_by_name(ask.instrument);
        let candles = if ask.instrument.exchange() == Exchange::Crypto {
            self.history.of_crypto(&ask).await
        } else {
            self.history.candles(&ask).await
        };
        match candles {
            Ok(candles) => success(&json!({
                "instrument": ask.instrument.to_string(),
                "adjusted_for": if is_share(&ask.instrument) { &ADJUSTED_FOR[..] } else { &[] },
                "candles": candles.iter().map(row).collect::<Vec<_>>(),
            })),
            Err(fault) => fault.answer(),
        }
    }
}
