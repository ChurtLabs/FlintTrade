//! What NSE's daily files say of past days, and BSE's of its contracts: how
//! much of each share's trading was delivered, each future's and option's
//! settlement price, and companies'
//! dividends, splits, bonuses, board meetings and results days.
//!
//! - `GET /api/v1/prices/delivery?symbol=ITC&from=2026-12-01&to=2026-12-28`
//! - `GET /api/v1/prices/settlement?contract=NFO:NIFTY:2026-12-29:26000:CE&from=...&to=...`
//! - `GET /api/v1/prices/events?symbol=IOC&from=...&to=...`, where the days are
//!   those NSE told of the events, which happen on days of their own
//!
//! All answer from the workspace ([`flinttrade_store::delivery`],
//! [`flinttrade_store::settlement`], [`flinttrade_store::events`]) and download the exchange's file for each day
//! never downloaded, one file for the whole market. A day whose file could
//! not be had is named in the answer as missing, never given as zero.

use std::collections::{BTreeMap, HashSet};
use std::io::Read as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::data::nse_delivery::{self, Delivery, ShareCloses};
use flinttrade_core::data::nse_events::{self, Event, EventKind, Term, Terms};
use flinttrade_core::data::nse_market_day::{self, MarketDay};
use flinttrade_core::data::nse_participants::{self, Held};
use flinttrade_core::data::nse_settlement::{self, Settlement};
use flinttrade_core::instrument::symbol::normalise_symbol;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::nse_daily::DailyFileError;
use flinttrade_engine::Response as Answer;
use flinttrade_engine::jwt::JwtVerifier;
use flinttrade_engine::session::{Session, session};
use flinttrade_engine::settlement::FinalLevel;
use flinttrade_store::candles::CandlesError;
use flinttrade_store::delivery::{Delivered, Deliveries};
use flinttrade_store::events::{Events, Told};
use flinttrade_store::settlement::{LastDay, Settled, Settlements};
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Value, json};
use time::format_description::well_known::Iso8601;
use time::macros::{format_description, time};
use time::{Date, Time, Weekday};

use crate::engine;
use crate::link::decode;
use crate::listed::{refuse, success};
use crate::nse_lists::NseArchive;
use crate::prices::hub::Clock;
use crate::prices::query;
use crate::reply::Body;

/// Where BSE publishes its daily files.
pub const BSE_FILES: &str = "https://www.bseindia.com";
/// The delivery figures' path.
pub const DELIVERY_PATH: &str = "/api/v1/prices/delivery";
/// The settlement prices' path.
pub const SETTLEMENT_PATH: &str = "/api/v1/prices/settlement";
/// The companies' events' path.
pub const EVENTS_PATH: &str = "/api/v1/prices/events";
/// The most bytes a file may unpack to.
const FILE_LIMIT: u64 = 64 << 20;
/// The most days in one answer.
const DAYS: i64 = 31;
/// From when a day's own file is looked for.
pub(crate) const MADE_FROM: Time = time!(18:00);
/// How old a day with no file is before it counts as one NSE did not trade.
const LATE: i64 = 2;
/// The most days before an expiry its last trading day is looked for.
const LOOK_BACK: u8 = 10;
/// How many days before a corporate action NSE has told of it.
const TOLD_BEFORE: time::Duration = time::Duration::days(7);
/// The wait after each file.
const PACE: Duration = Duration::from_millis(250);

type Kept<T> = Result<T, CandlesError>;

/// One kind of daily file, and the store it fills.
trait Daily: Send + Sized + 'static {
    /// One row of the file.
    type Row: Send;
    /// What the store gives for one share or contract on one day.
    type Found: Send;

    /// Whether NSE's files can have `name` in them.
    fn covers(name: &str) -> bool;
    fn path(day: Date) -> String;
    /// Whether `file` is a web page sent in place of a file not there.
    fn is_page(_file: &[u8]) -> bool {
        false
    }
    /// The day the file is of and its rows, or why it does not read.
    fn parse(file: Vec<u8>) -> Result<(Date, Vec<Self::Row>), String>;
    fn open(workspace: &Path) -> Kept<Self>;
    fn save(&mut self, day: Date, at: IstDateTime, rows: &[Self::Row]) -> Kept<()>;
    fn missing(&self, days: (Date, Date)) -> Kept<Vec<Date>>;
    fn read(&self, name: &str, days: (Date, Date), as_of: IstDateTime) -> Kept<Vec<Self::Found>>;
}

impl Daily for Deliveries {
    type Row = Delivery;
    type Found = Delivered;

    fn covers(_: &str) -> bool {
        true
    }

    fn path(day: Date) -> String {
        let (year, month, day) = day.to_calendar_date();
        let month = u8::from(month);
        format!("products/content/sec_bhavdata_full_{day:02}{month:02}{year:04}.csv")
    }

    fn parse(file: Vec<u8>) -> Result<(Date, Vec<Delivery>), String> {
        nse_delivery::from_nse(&String::from_utf8_lossy(&file)).map_err(unread)
    }

    fn open(workspace: &Path) -> Kept<Self> {
        Self::open(workspace)
    }

    fn save(&mut self, day: Date, at: IstDateTime, rows: &[Delivery]) -> Kept<()> {
        self.save(day, at, rows)
    }

    fn missing(&self, days: (Date, Date)) -> Kept<Vec<Date>> {
        self.missing(days)
    }

    fn read(&self, name: &str, days: (Date, Date), as_of: IstDateTime) -> Kept<Vec<Delivered>> {
        self.read(name, days, as_of)
    }
}

/// The settlement prices of BSE, or of NSE.
struct Settling<const BSE: bool>(Settlements);

impl<const BSE: bool> Daily for Settling<BSE> {
    type Row = Settlement;
    type Found = Settled;

    fn covers(name: &str) -> bool {
        name.starts_with(if BSE { "BFO:" } else { "NFO:" })
    }

    fn path(day: Date) -> String {
        let (year, month, day) = day.to_calendar_date();
        let day = format!("{year:04}{:02}{day:02}", u8::from(month));
        if BSE {
            format!("download/Bhavcopy/Derivative/BhavCopy_BSE_FO_0_0_0_{day}_F_0000.CSV")
        } else {
            format!("content/fo/BhavCopy_NSE_FO_0_0_0_{day}_F_0000.csv.zip")
        }
    }

    fn is_page(file: &[u8]) -> bool {
        BSE && file.trim_ascii_start().starts_with(b"<!DOCTYPE")
    }

    fn parse(file: Vec<u8>) -> Result<(Date, Vec<Settlement>), String> {
        if BSE {
            let text = String::from_utf8_lossy(&file);
            return nse_settlement::from_exchange(&text, Exchange::Bfo).map_err(unread);
        }
        let files = unpack(file, |_| true).ok_or(PACKED)?;
        let [(_, text)] = files.as_slice() else {
            return Err(PACKED.to_owned());
        };
        nse_settlement::from_exchange(text, Exchange::Nfo).map_err(unread)
    }

    fn open(workspace: &Path) -> Kept<Self> {
        if BSE {
            Settlements::open_bse(workspace).map(Self)
        } else {
            Settlements::open(workspace).map(Self)
        }
    }

    fn save(&mut self, day: Date, at: IstDateTime, rows: &[Settlement]) -> Kept<()> {
        self.0.save(day, at, rows)
    }

    fn missing(&self, days: (Date, Date)) -> Kept<Vec<Date>> {
        self.0.missing(days)
    }

    fn read(&self, name: &str, days: (Date, Date), as_of: IstDateTime) -> Kept<Vec<Settled>> {
        self.0.read(name, days, as_of)
    }
}

impl Daily for Events {
    type Row = Event;
    type Found = Told;

    fn covers(_: &str) -> bool {
        true
    }

    fn path(day: Date) -> String {
        pr_file(day)
    }

    fn parse(file: Vec<u8>) -> Result<(Date, Vec<Event>), String> {
        let files = unpack(file, |name| dated(name).is_some()).ok_or(PACKED)?;
        let of = |kind| {
            let mut named = files.iter().filter_map(|(name, text)| {
                let (of, day) = dated(name)?;
                (of == kind).then_some((day, text.as_str()))
            });
            named.next().filter(|_| named.next().is_none())
        };
        let (Some((day, actions)), Some((met, meetings)), Some((said, announcements))) =
            (of("bc"), of("bm"), of("an"))
        else {
            return Err("a file is not in it".to_owned());
        };
        if met != day || said != day {
            return Err("its files are of different days".to_owned());
        }
        let events = nse_events::from_nse(day, actions, meetings, announcements);
        events.map(|events| (day, events)).map_err(unread)
    }

    fn open(workspace: &Path) -> Kept<Self> {
        Self::open(workspace)
    }

    fn save(&mut self, day: Date, at: IstDateTime, rows: &[Event]) -> Kept<()> {
        self.save(day, at, rows)
    }

    fn missing(&self, days: (Date, Date)) -> Kept<Vec<Date>> {
        self.missing(days)
    }

    fn read(&self, name: &str, days: (Date, Date), as_of: IstDateTime) -> Kept<Vec<Told>> {
        self.read(name, days, as_of)
    }
}

/// Where NSE has its packed file of `day`'s prices, sizes and events.
pub(crate) fn pr_file(day: Date) -> String {
    let (year, month, day) = day.to_calendar_date();
    let (year, month) = (year.rem_euclid(100), u8::from(month));
    format!("archives/equities/bhavcopy/pr/PR{day:02}{month:02}{year:02}.zip")
}

/// Which of the three files read `name` is, and of which day: `bc28122026.csv`,
/// or `Bc140624.csv` as they were named until 2025.
fn dated(name: &str) -> Option<(&'static str, Date)> {
    const NAMED: [(&str, &str); 3] = [("bc", ".csv"), ("bm", ".txt"), ("an", ".txt")];
    NAMED
        .into_iter()
        .find_map(|(kind, ending)| Some((kind, day_of(name, kind, ending)?)))
}

/// The day of the file `name`, if it is one of this kind.
fn day_of(name: &str, kind: &str, ending: &str) -> Option<Date> {
    let name = name.to_ascii_lowercase();
    let day = name.strip_prefix(kind)?.strip_suffix(ending)?;
    let day = match day.len() {
        6 => format!("{}20{}", day.get(..4)?, day.get(4..)?),
        _ => day.to_owned(),
    };
    Date::parse(&day, format_description!("[day][month][year]")).ok()
}

pub(crate) const PACKED: &str = "it does not unpack";

/// The name and text of each file `wanted` in the zip `file`; `None` when it
/// does not unpack or they are too large.
pub(crate) fn unpack(
    file: Vec<u8>,
    wanted: impl Fn(&str) -> bool,
) -> Option<Vec<(String, String)>> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(file)).ok()?;
    let mut left = FILE_LIMIT;
    let mut found = Vec::new();
    for at in 0..archive.len() {
        let packed = archive.by_index(at).ok()?;
        let name = packed.name().ok()?.into_owned();
        if !wanted(&name) {
            continue;
        }
        let mut text = Vec::new();
        packed.take(left + 1).read_to_end(&mut text).ok()?;
        left = left.checked_sub(u64::try_from(text.len()).ok()?)?;
        found.push((name, String::from_utf8_lossy(&text).into_owned()));
    }
    Some(found)
}

pub(crate) fn unread(error: DailyFileError) -> String {
    let (fault, line) = (error.fault.code(), error.line);
    format!("it does not read ({fault} on line {line})")
}

/// The figures of one workspace.
struct Figures<T> {
    archive: NseArchive,
    clock: Arc<dyn Clock>,
    workspace: PathBuf,
    /// Opened on the first ask.
    store: Arc<std::sync::Mutex<Option<T>>>,
    /// One download at a time, so two asks never fetch the same day.
    downloading: tokio::sync::Mutex<()>,
}

impl<T: Daily> Figures<T> {
    fn new(base: &str, clock: Arc<dyn Clock>, workspace: &Path) -> anyhow::Result<Self> {
        Ok(Self {
            archive: NseArchive::new(base)?,
            clock,
            workspace: workspace.to_path_buf(),
            store: Arc::default(),
            downloading: tokio::sync::Mutex::default(),
        })
    }

    /// Runs `work` on the store, off the runtime. `None` when it refuses,
    /// which is said in the log.
    async fn with_store<A: Send + 'static>(
        &self,
        work: impl FnOnce(&mut T) -> Kept<A> + Send + 'static,
    ) -> Option<A> {
        let store = Arc::clone(&self.store);
        let workspace = self.workspace.clone();
        tokio::task::spawn_blocking(move || {
            let mut store = store.lock().unwrap_or_else(PoisonError::into_inner);
            let open = match store.take() {
                Some(open) => open,
                None => T::open(&workspace)?,
            };
            work(store.insert(open))
        })
        .await
        .ok()?
        .inspect_err(|error: &CandlesError| {
            eprintln!("flinttrade-host: the exchanges' daily figures: {error}")
        })
        .ok()
    }

    /// Downloads and keeps `day`'s file. `Ok(None)` when the store refuses.
    async fn download(&self, day: Date) -> Result<Option<()>, String> {
        let asked_at = self.clock.now();
        let path = T::path(day);
        let failed = |why: String| format!("{path} could not be read, {why}");
        let file = self.archive.download(&path).await.map_err(failed)?;
        // A page does not say why there is no file, so only a weekend is taken
        // as a day without trading; any other day stays missing.
        let page = file.as_deref().is_some_and(T::is_page);
        if page && !matches!(day.weekday(), Weekday::Saturday | Weekday::Sunday) {
            return Ok(Some(()));
        }
        let file = file.filter(|_| !page);
        let read = tokio::task::spawn_blocking(move || file.map(T::parse).transpose());
        let read = read
            .await
            .unwrap_or_else(|error| Err(error.to_string()))
            .map_err(failed)?;
        // NSE can send the last session's file for a day it did not trade.
        let rows = match read {
            Some((made, rows)) if made == day => rows,
            _ if (asked_at.date() - day).whole_days() >= LATE => Vec::new(),
            _ => return Ok(Some(())),
        };
        Ok(self
            .with_store(move |store| store.save(day, asked_at, &rows))
            .await)
    }

    /// Downloads the days of `days` not kept yet.
    async fn fill(&self, days: (Date, Date)) -> Option<()> {
        let _one = self.downloading.lock().await;
        let now = self.clock.now();
        for day in self.with_store(move |store| store.missing(days)).await? {
            if day == now.date() && now.time() < MADE_FROM {
                continue;
            }
            match self.download(day).await {
                Ok(kept) => kept?,
                Err(why) => {
                    eprintln!("flinttrade-host: the exchange's {why}");
                    break;
                }
            }
            tokio::time::sleep(PACE).await;
        }
        Some(())
    }

    /// The figures of `name`, and the days with no file.
    async fn read(&self, name: String, days: (Date, Date)) -> Option<(Vec<T::Found>, Vec<Date>)> {
        self.fill(days).await?;
        let as_of: IstDateTime = self.clock.now();
        self.with_store(move |store| Ok((store.read(&name, days, as_of)?, store.missing(days)?)))
            .await
    }
}

impl<const BSE: bool> Figures<Settling<BSE>> {
    /// The settlement prices of `contracts` on `day`, of those that have one.
    async fn settled(&self, contracts: Vec<String>, day: Date) -> BTreeMap<String, Decimal> {
        if contracts.is_empty() || self.fill((day, day)).await.is_none() {
            return BTreeMap::new();
        }
        let as_of = self.clock.now();
        let read = move |store: &mut Settling<BSE>| {
            let mut found = BTreeMap::new();
            for contract in contracts {
                if let Some(settled) = store.0.read(&contract, (day, day), as_of)?.pop() {
                    found.insert(contract, settled.price);
                }
            }
            Ok(found)
        };
        self.with_store(read).await.unwrap_or_default()
    }

    /// The final level of the contracts on `underlying` (`NFO:NIFTY`) on their
    /// last trading day up to `expiry`. A day without trading moves it back,
    /// but only once that day is certain to have no file.
    async fn final_level(&self, underlying: &str, expiry: Date) -> FinalLevel {
        let late = (self.clock.now().date() - expiry).whole_days() > LATE;
        let wait = if late {
            FinalLevel::Unavailable
        } else {
            FinalLevel::Later
        };
        let mut day = expiry;
        for _ in 0..LOOK_BACK {
            if self.fill((day, day)).await.is_none() {
                return wait;
            }
            let name = underlying.to_owned();
            let read = move |store: &mut Settling<BSE>| store.0.last_day(&name, day);
            match self.with_store(read).await {
                Some(LastDay::Traded(level)) => {
                    return level.map_or(FinalLevel::Unavailable, FinalLevel::Known);
                }
                Some(LastDay::Closed) => {}
                Some(LastDay::NoFile) | None => return wait,
            }
            let Some(before) = day.previous_day() else {
                break;
            };
            day = before;
        }
        FinalLevel::Unavailable
    }
}

/// What an ask names under `key`, in capitals, and its days; `None` when it
/// does not read.
fn parse(text: Option<&str>, key: &str, today: Date) -> Option<(String, (Date, Date))> {
    let values = query(text)?;
    let value = |name| decode(values.get(name)?, true);
    let day = |name| Date::parse(&value(name)?, &Iso8601::DATE).ok();
    let named = value(key)?.trim().to_uppercase();
    let (from, to) = (day("from")?, day("to")?);
    let fits = !named.is_empty() && from <= to && to <= today && (to - from).whole_days() < DAYS;
    fits.then_some((named, (from, to)))
}

/// Whether an action changes what one share is, and so its price and volume.
/// One whose words name nothing known may.
pub(crate) fn changes_shares(purpose: &str) -> bool {
    let does = Terms::read(purpose).does;
    does.is_empty()
        || does.iter().any(|term| {
            matches!(
                term,
                Term::Split
                    | Term::Consolidation
                    | Term::Bonus
                    | Term::Rights
                    | Term::CapitalReduction
                    | Term::Restructure
            )
        })
}

/// The routes.
#[derive(Clone)]
pub struct DailyRoutes {
    delivery: Arc<Figures<Deliveries>>,
    settlement: Arc<Figures<Settling<false>>>,
    bse_settlement: Arc<Figures<Settling<true>>>,
    events: Arc<Figures<Events>>,
    verifier: Arc<JwtVerifier>,
}

impl std::fmt::Debug for DailyRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DailyRoutes").finish_non_exhaustive()
    }
}

impl DailyRoutes {
    /// The routes over the figures of the workspace at `root`, downloaded
    /// from NSE at `base` and BSE at `bse`, for its operator.
    ///
    /// # Errors
    ///
    /// When the secure connection cannot be set up on this computer.
    pub fn new(base: &str, bse: &str, clock: Arc<dyn Clock>, root: &Path) -> anyhow::Result<Self> {
        Ok(Self {
            delivery: Arc::new(Figures::new(base, Arc::clone(&clock), root)?),
            settlement: Arc::new(Figures::new(base, Arc::clone(&clock), root)?),
            bse_settlement: Arc::new(Figures::new(bse, Arc::clone(&clock), root)?),
            events: Arc::new(Figures::new(base, clock, root)?),
            verifier: Arc::new(engine::verifier(root)),
        })
    }

    /// The level `exchange` (`NFO` or `BFO`) finally settled the contracts on
    /// `underlying` at on their last trading day up to `expiry`. No other
    /// exchange's daily file is read.
    pub async fn final_level(&self, exchange: &str, underlying: &str, expiry: Date) -> FinalLevel {
        let name = format!("{exchange}:{underlying}");
        match exchange {
            "NFO" => self.settlement.final_level(&name, expiry).await,
            "BFO" => self.bse_settlement.final_level(&name, expiry).await,
            _ => FinalLevel::Unavailable,
        }
    }

    /// Whether NSE's futures and options traded on `day`, by its file; `None`
    /// when that is not to be had.
    pub(crate) async fn traded(&self, day: Date) -> Option<bool> {
        self.settlement.fill((day, day)).await?;
        let read = move |store: &mut Settling<false>| store.0.last_day("NFO", day);
        match self.settlement.with_store(read).await? {
            LastDay::Traded(_) => Some(true),
            LastDay::Closed => Some(false),
            LastDay::NoFile => None,
        }
    }

    /// The settlement prices of `contracts` (`NFO:NIFTY:2026-12-29:26000:CE`)
    /// on `day`, of those that have one.
    pub(crate) async fn settled(
        &self,
        contracts: Vec<String>,
        day: Date,
    ) -> BTreeMap<String, Decimal> {
        let (bse, nse) = contracts
            .into_iter()
            .partition(|contract| Settling::<true>::covers(contract));
        let mut found = self.settlement.settled(nse, day).await;
        found.extend(self.bse_settlement.settled(bse, day).await);
        found
    }

    /// What each NSE share closed at on `day`; `None` when that day's file is
    /// not to be had.
    pub(crate) async fn share_closes(&self, day: Date) -> Option<ShareCloses> {
        let path = Deliveries::path(day);
        let file = self.delivery.archive.download(&path).await;
        let file = file.map_err(|why| eprintln!("flinttrade-host: {path}: {why}"));
        let text = file.ok()??;
        let read = ShareCloses::from_nse(&String::from_utf8_lossy(&text));
        let read = read.map_err(|error| eprintln!("flinttrade-host: {path}: {}", unread(error)));
        let (made, closes) = read.ok()?;
        (made == day).then_some(closes)
    }

    /// How `day` went for every share and index; `Ok(None)` when NSE has no
    /// file of it.
    pub(crate) async fn market_day(&self, day: Date) -> Result<Option<MarketDay>, String> {
        let path = Events::path(day);
        let Some(file) = self.events.archive.download(&path).await? else {
            return Ok(None);
        };
        let read = move || {
            let is_prices = |name: &str| day_of(name, "pd", ".csv") == Some(day);
            let files = unpack(file, is_prices).ok_or(PACKED)?;
            // A file of another day under this day's name is none of its.
            let Some((_, text)) = files.first() else {
                return Ok(None);
            };
            nse_market_day::from_nse(text).map(Some).map_err(unread)
        };
        tokio::task::spawn_blocking(read)
            .await
            .unwrap_or_else(|error| Err(error.to_string()))
            .map_err(|why| format!("{path} could not be read, {why}"))
    }

    /// Who held NSE's open futures and options at the end of `day`;
    /// `Ok(None)` when NSE has no file of it.
    pub(crate) async fn participants(&self, day: Date) -> Result<Option<Vec<Held>>, String> {
        let (year, month, date) = day.to_calendar_date();
        let month = u8::from(month);
        let path = format!("content/nsccl/fao_participant_oi_{date:02}{month:02}{year:04}.csv");
        let Some(file) = self.events.archive.download(&path).await? else {
            return Ok(None);
        };
        let (made, held) = nse_participants::from_nse(&String::from_utf8_lossy(&file))
            .map_err(|error| format!("{path} could not be read, {}", unread(error)))?;
        Ok((made == day).then_some(held))
    }

    /// The companies whose shares split, gave a bonus or otherwise changed
    /// on `day`, as NSE told up to `session`, the last one before it. `None`
    /// unless that session's own file is there; the days before it are read
    /// too, as an action can go from the list a few days early.
    pub(crate) async fn changed(&self, day: Date, session: Date) -> Option<HashSet<String>> {
        let told = (day - TOLD_BEFORE, day.previous_day()?);
        self.events.fill((session, told.1)).await?;
        self.events.fill(told).await?;
        let read = move |store: &mut Events| {
            if store.missing((session, session))?.is_empty() {
                store.actions((day, day), told)
            } else {
                Ok(None)
            }
        };
        let actions = self.events.with_store(read).await??;
        let changing = |(symbol, purpose): (String, String)| {
            changes_shares(&purpose).then(|| normalise_symbol(&symbol))
        };
        Some(actions.into_iter().filter_map(changing).collect())
    }

    /// How many shares of each company are traded in a usual day: the average
    /// of the days of `days` it traded on, `least` at the fewest. `None` when
    /// the store refuses.
    pub(crate) async fn usual_volumes(
        &self,
        days: (Date, Date),
        least: usize,
    ) -> Option<Vec<(String, u64)>> {
        self.delivery.fill(days).await?;
        let as_of = self.delivery.clock.now();
        self.delivery
            .with_store(move |store| store.usual(days, least, as_of))
            .await
    }

    /// What NSE told of these companies on the days `told`, and the days with
    /// no file. `None` when the store refuses.
    pub(crate) async fn told(
        &self,
        symbols: Vec<String>,
        told: (Date, Date),
    ) -> Option<(Vec<Told>, Vec<Date>)> {
        self.events.fill(told).await?;
        let as_of = self.events.clock.now();
        self.events
            .with_store(move |store| {
                let mut found = Vec::new();
                for symbol in &symbols {
                    found.extend(store.read(symbol, told, as_of)?);
                }
                Ok((found, store.missing(told)?))
            })
            .await
    }

    /// What NSE told of every company on the days `told` that happens on one
    /// of `days`, and the days with no file. `None` when the store refuses.
    pub(crate) async fn coming(
        &self,
        days: (Date, Date),
        told: (Date, Date),
    ) -> Option<(Vec<Told>, Vec<Date>)> {
        self.events.fill(told).await?;
        let as_of = self.events.clock.now();
        self.events
            .with_store(move |store| Ok((store.coming(days, told, as_of)?, store.missing(told)?)))
            .await
    }

    /// The corporate actions with a day in `days`, as told on the days
    /// `told`. `None` when nothing can be said.
    pub(crate) async fn actions(
        &self,
        days: (Date, Date),
        told: (Date, Date),
    ) -> Option<Vec<(String, String)>> {
        self.events.fill(told).await?;
        self.events
            .with_store(move |store| store.actions(days, told))
            .await?
    }

    /// What NSE wrote of `day` that moves the price of `symbol` for no one's
    /// loss or gain; `None` when that day's file is not to be had.
    pub(crate) async fn breaks(&self, symbol: &str, day: Date) -> Option<Vec<String>> {
        self.events.fill((day, day)).await?;
        let as_of = self.events.clock.now();
        let symbol = symbol.to_owned();
        let read = move |events: &mut Events| {
            let is_kept = events.missing((day, day))?.is_empty();
            Ok(is_kept.then(|| flinttrade_lab::breaks(events, &symbol, (day, day), as_of)))
        };
        let mut found = self
            .events
            .with_store(read)
            .await??
            .inspect_err(|error| eprintln!("flinttrade-host: {error}"))
            .ok()?;
        Some(found.remove(&day).unwrap_or_default())
    }

    /// Whether `method` on `path` is answered here.
    #[must_use]
    pub fn serves(method: &Method, path: &str) -> bool {
        method == Method::GET && [DELIVERY_PATH, SETTLEMENT_PATH, EVENTS_PATH].contains(&path)
    }

    /// Answers one of the routes for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let query = request.uri().query().map(str::to_owned);
        let request = match engine::read(request, &peer.ip().to_string()).await {
            Ok(request) => request,
            Err(refused) => return *refused,
        };
        let path = request.path.clone();
        let verifier = Arc::clone(&self.verifier);
        // The session check reads files, so off the runtime.
        let signed_in = tokio::task::spawn_blocking(move || {
            session(verifier.as_ref(), &request)
                .is_some_and(|session| Session::is_full_session(&session))
        })
        .await
        .unwrap_or(false);
        let query = query.as_deref();
        engine::answer(if !signed_in {
            refuse(StatusCode::UNAUTHORIZED, "Unauthorized")
        } else if path == SETTLEMENT_PATH {
            let rows = |found: &[Settled]| days(found, settled);
            let of_bse = parse(query, "contract", self.settlement.clock.now().date())
                .is_some_and(|(name, _)| Settling::<true>::covers(&name));
            if of_bse {
                answer(&self.bse_settlement, query, "contract", "settlement", rows).await
            } else {
                answer(&self.settlement, query, "contract", "settlement", rows).await
            }
        } else if path == EVENTS_PATH {
            answer(&self.events, query, "symbol", "events", events).await
        } else {
            answer(&self.delivery, query, "symbol", "delivery", |found| {
                days(found, delivered)
            })
            .await
        })
    }
}

async fn answer<T: Daily>(
    figures: &Figures<T>,
    query: Option<&str>,
    key: &str,
    route: &str,
    fields: fn(&[T::Found]) -> Value,
) -> Answer {
    let today = figures.clock.now().date();
    let Some((name, days)) = parse(query, key, today) else {
        return refuse(StatusCode::BAD_REQUEST, &format!("{route}_invalid"));
    };
    if !T::covers(&name) {
        return refuse(StatusCode::NOT_FOUND, &format!("no_{route}"));
    }
    let Some((found, missing)) = figures.read(name.clone(), days).await else {
        let code = format!("{route}_not_kept");
        return refuse(StatusCode::INTERNAL_SERVER_ERROR, &code);
    };
    let mut answer = fields(&found);
    answer[key] = json!(name);
    answer["missing"] = missing.iter().map(ToString::to_string).collect();
    success(&answer)
}

fn days<T>(found: &[T], row: fn(&T) -> Value) -> Value {
    json!({"days": found.iter().map(row).collect::<Vec<_>>()})
}

/// The events, with those replaced apart so that none is counted twice.
fn events(found: &[Told]) -> Value {
    let (replaced, events): (Vec<_>, Vec<_>) = found.iter().partition(|told| told.replaced);
    let rows = |found: Vec<&Told>| found.into_iter().map(told).collect::<Vec<_>>();
    json!({"events": rows(events), "replaced": rows(replaced)})
}

fn delivered(found: &Delivered) -> Value {
    json!({
        "day": found.day.to_string(),
        "series": found.series,
        "traded": found.traded,
        "delivered": found.delivered,
    })
}

fn settled(found: &Settled) -> Value {
    json!({
        "day": found.day.to_string(),
        "price": found.price.to_string(),
        "lot": found.lot,
        "final_level": found.final_level.map(|level| level.to_string()),
        "underlying": found.underlying.map(|price| price.to_string()),
    })
}

pub(crate) fn told(found: &Told) -> Value {
    let event = &found.event;
    let day = |day: Option<Date>| day.map(|day| day.to_string());
    let mut row = json!({
        "kind": event.kind.code(),
        "day": day(event.day),
        "purpose": event.purpose,
        "told_first": found.first.to_string(),
        "told_last": found.last.to_string(),
    });
    let more = match event.kind {
        EventKind::Action => {
            let terms = Terms::read(&event.purpose);
            json!({
                "record_day": day(event.record_day),
                "does": terms.does.iter().map(|term| term.code()).collect::<Vec<_>>(),
                "pays": terms.pays.map(|amount| amount.to_string()),
                "shares": terms.shares.map(|change| json!({
                    "before": change.before.to_string(),
                    "after": change.after.to_string(),
                })),
            })
        }
        EventKind::Meeting => json!({
            "moved_from": day(event.moved_from),
            "for_results": event.is_for_results(),
        }),
        EventKind::Results => json!({}),
    };
    if let (Value::Object(row), Value::Object(more)) = (&mut row, more) {
        row.extend(more);
    }
    row
}
