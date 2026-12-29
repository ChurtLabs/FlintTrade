//! What NSE's daily files say of past days: how much of each share's trading
//! was delivered, and each future's and option's settlement price.
//!
//! - `GET /api/v1/prices/delivery?symbol=ITC&from=2026-12-01&to=2026-12-28`
//! - `GET /api/v1/prices/settlement?contract=NFO:NIFTY:2026-12-29:26000:CE&from=...&to=...`
//!
//! Both answer from the workspace ([`flinttrade_store::delivery`],
//! [`flinttrade_store::settlement`]) and download NSE's file for each day
//! never downloaded, one file for the whole market. A day whose file could
//! not be had is named in the answer as missing, never given as zero.

use std::io::Read as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use flinttrade_core::data::nse_delivery::{self, Delivery};
use flinttrade_core::data::nse_settlement::{self, Settlement};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::nse_daily::DailyFileError;
use flinttrade_engine::Response as Answer;
use flinttrade_engine::jwt::JwtVerifier;
use flinttrade_engine::session::{Session, session};
use flinttrade_store::candles::CandlesError;
use flinttrade_store::delivery::{Delivered, Deliveries};
use flinttrade_store::settlement::{Settled, Settlements};
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Value, json};
use time::format_description::well_known::Iso8601;
use time::macros::time;
use time::{Date, Time};

use crate::engine;
use crate::link::decode;
use crate::listed::{refuse, success};
use crate::nse_lists::NseArchive;
use crate::prices::hub::Clock;
use crate::prices::query;
use crate::proxy::Body;

/// The delivery figures' path.
pub const DELIVERY_PATH: &str = "/api/v1/prices/delivery";
/// The settlement prices' path.
pub const SETTLEMENT_PATH: &str = "/api/v1/prices/settlement";
/// The most bytes a file may unpack to.
const FILE_LIMIT: u64 = 64 << 20;
/// The most days in one answer.
const DAYS: i64 = 31;
/// From when a day's own file is looked for.
const MADE_FROM: Time = time!(18:00);
/// How old a day with no file is before it counts as one NSE did not trade.
const LATE: i64 = 2;
/// The wait after each file.
const PACE: Duration = Duration::from_millis(250);

type Kept<T> = Result<T, CandlesError>;
/// The day a file is of, and its rows.
type Read<T> = Result<(Date, Vec<T>), DailyFileError>;

/// One kind of daily file, and the store it fills.
trait Daily: Send + Sized + 'static {
    /// One row of the file.
    type Row: Send;
    /// What the store gives for one share or contract on one day.
    type Found: Send;

    /// Whether NSE's files can have `name` in them.
    fn covers(name: &str) -> bool;
    fn path(day: Date) -> String;
    /// The file's text; `None` when it does not unpack.
    fn text(file: Vec<u8>) -> Option<Vec<u8>>;
    fn parse(text: &str) -> Read<Self::Row>;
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

    fn text(file: Vec<u8>) -> Option<Vec<u8>> {
        Some(file)
    }

    fn parse(text: &str) -> Read<Delivery> {
        nse_delivery::from_nse(text)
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

impl Daily for Settlements {
    type Row = Settlement;
    type Found = Settled;

    fn covers(name: &str) -> bool {
        name.starts_with("NFO:")
    }

    fn path(day: Date) -> String {
        let (year, month, day) = day.to_calendar_date();
        let month = u8::from(month);
        format!("content/fo/BhavCopy_NSE_FO_0_0_0_{year:04}{month:02}{day:02}_F_0000.csv.zip")
    }

    fn text(file: Vec<u8>) -> Option<Vec<u8>> {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(file)).ok()?;
        if archive.len() != 1 {
            return None;
        }
        let mut text = Vec::new();
        let packed = archive.by_index(0).ok()?;
        packed.take(FILE_LIMIT + 1).read_to_end(&mut text).ok()?;
        (u64::try_from(text.len()).ok()? <= FILE_LIMIT).then_some(text)
    }

    fn parse(text: &str) -> Read<Settlement> {
        nse_settlement::from_nse(text)
    }

    fn open(workspace: &Path) -> Kept<Self> {
        Self::open(workspace)
    }

    fn save(&mut self, day: Date, at: IstDateTime, rows: &[Settlement]) -> Kept<()> {
        self.save(day, at, rows)
    }

    fn missing(&self, days: (Date, Date)) -> Kept<Vec<Date>> {
        self.missing(days)
    }

    fn read(&self, name: &str, days: (Date, Date), as_of: IstDateTime) -> Kept<Vec<Settled>> {
        self.read(name, days, as_of)
    }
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
            eprintln!("flinttrade-host: NSE's daily figures: {error}")
        })
        .ok()
    }

    /// Downloads and keeps `day`'s file. `Ok(None)` when the store refuses.
    async fn download(&self, day: Date) -> Result<Option<()>, String> {
        let asked_at = self.clock.now();
        let path = T::path(day);
        let failed = |why: String| format!("{path} could not be read, {why}");
        let file = self.archive.download(&path).await.map_err(failed)?;
        let read = tokio::task::spawn_blocking(move || {
            let Some(file) = file else { return Ok(None) };
            let text = T::text(file).ok_or("it does not unpack")?;
            T::parse(&String::from_utf8_lossy(&text))
                .map(Some)
                .map_err(|error| {
                    let (fault, line) = (error.fault.code(), error.line);
                    format!("it does not read ({fault} on line {line})")
                })
        });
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
                    eprintln!("flinttrade-host: NSE's {why}");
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

/// The routes.
#[derive(Clone)]
pub struct DailyRoutes {
    delivery: Arc<Figures<Deliveries>>,
    settlement: Arc<Figures<Settlements>>,
    verifier: Arc<JwtVerifier>,
}

impl std::fmt::Debug for DailyRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DailyRoutes").finish_non_exhaustive()
    }
}

impl DailyRoutes {
    /// The routes over the figures of the workspace at `root`, downloaded
    /// from `base`, for its operator.
    ///
    /// # Errors
    ///
    /// When the secure connection cannot be set up on this computer.
    pub fn new(base: &str, clock: Arc<dyn Clock>, root: &Path) -> anyhow::Result<Self> {
        Ok(Self {
            delivery: Arc::new(Figures::new(base, Arc::clone(&clock), root)?),
            settlement: Arc::new(Figures::new(base, clock, root)?),
            verifier: Arc::new(engine::verifier(root)),
        })
    }

    /// Whether `method` on `path` is answered here.
    #[must_use]
    pub fn serves(method: &Method, path: &str) -> bool {
        method == Method::GET && [DELIVERY_PATH, SETTLEMENT_PATH].contains(&path)
    }

    /// Answers one of the routes for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let query = request.uri().query().map(str::to_owned);
        let request = match engine::read(request, &peer.ip().to_string()).await {
            Ok(request) => request,
            Err(refused) => return *refused,
        };
        let settlement = request.path == SETTLEMENT_PATH;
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
        } else if settlement {
            answer(&self.settlement, query, "contract", "settlement", settled).await
        } else {
            answer(&self.delivery, query, "symbol", "delivery", delivered).await
        })
    }
}

async fn answer<T: Daily>(
    figures: &Figures<T>,
    query: Option<&str>,
    key: &str,
    route: &str,
    row: fn(&T::Found) -> Value,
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
    success(&json!({
        key: name,
        "days": found.iter().map(row).collect::<Vec<_>>(),
        "missing": missing.iter().map(ToString::to_string).collect::<Vec<_>>(),
    }))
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
        "final_level": found.final_level.map(|level| level.to_string()),
        "underlying": found.underlying.map(|price| price.to_string()),
    })
}
