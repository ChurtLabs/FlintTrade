//! How much of each NSE share's trading was delivered.
//!
//! `GET /api/v1/prices/delivery?symbol=ITC&from=2026-12-01&to=2026-12-28`
//! answers from the figures kept in the workspace
//! ([`flinttrade_store::delivery`]) and downloads NSE's file for each day
//! never downloaded, one file for every share. A day whose file could not
//! be had is named in the answer as missing, never given as zero.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use flinttrade_core::data::nse_delivery;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::Response as Answer;
use flinttrade_engine::jwt::JwtVerifier;
use flinttrade_engine::session::{Session, session};
use flinttrade_store::candles::CandlesError;
use flinttrade_store::delivery::{Delivered, Deliveries};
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

/// The figures' path.
pub const DELIVERY_PATH: &str = "/api/v1/prices/delivery";
/// The most days in one answer.
const DAYS: i64 = 31;
/// From when a day's own file is looked for.
const MADE_FROM: Time = time!(18:00);
/// How old a day with no file is before it counts as one NSE did not trade.
const LATE: i64 = 2;
/// The wait after each file.
const PACE: Duration = Duration::from_millis(250);

/// The figures of one workspace.
struct Figures {
    archive: NseArchive,
    clock: Arc<dyn Clock>,
    workspace: PathBuf,
    /// Opened on the first ask.
    store: Arc<std::sync::Mutex<Option<Deliveries>>>,
    /// One download at a time, so two asks never fetch the same day.
    downloading: tokio::sync::Mutex<()>,
}

impl Figures {
    /// Runs `work` on the store, off the runtime. `None` when it refuses,
    /// which is said in the log.
    async fn with_store<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Deliveries) -> Result<T, CandlesError> + Send + 'static,
    ) -> Option<T> {
        let store = Arc::clone(&self.store);
        let workspace = self.workspace.clone();
        tokio::task::spawn_blocking(move || {
            let mut store = store.lock().unwrap_or_else(PoisonError::into_inner);
            let open = match store.take() {
                Some(open) => open,
                None => Deliveries::open(&workspace)?,
            };
            work(store.insert(open))
        })
        .await
        .ok()?
        .inspect_err(|error: &CandlesError| eprintln!("flinttrade-host: delivery: {error}"))
        .ok()
    }

    /// Downloads and keeps `day`'s file. `Ok(None)` when the store refuses.
    async fn download(&self, day: Date) -> Result<Option<()>, String> {
        let asked_at = self.clock.now();
        let (year, month, date) = day.to_calendar_date();
        let path = format!(
            "products/content/sec_bhavdata_full_{date:02}{:02}{year:04}.csv",
            u8::from(month)
        );
        let failed = |why: String| format!("{path} could not be read, {why}");
        let file = self.archive.download(&path).await.map_err(failed)?;
        let read = tokio::task::spawn_blocking(move || {
            file.map(|file| nse_delivery::from_nse(&String::from_utf8_lossy(&file)))
                .transpose()
        });
        let read = read
            .await
            .map_err(|error| failed(error.to_string()))?
            .map_err(|error| {
                let (fault, line) = (error.fault.code(), error.line);
                failed(format!("it does not read ({fault} on line {line})"))
            })?;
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

    /// The figures of `symbol`, and the days with no file.
    async fn read(
        &self,
        symbol: String,
        days: (Date, Date),
    ) -> Option<(Vec<Delivered>, Vec<Date>)> {
        self.fill(days).await?;
        let as_of: IstDateTime = self.clock.now();
        self.with_store(move |store| Ok((store.read(&symbol, days, as_of)?, store.missing(days)?)))
            .await
    }
}

/// The share and days an ask names; `None` when it does not read.
fn parse(text: Option<&str>, today: Date) -> Option<(String, (Date, Date))> {
    let values = query(text)?;
    let value = |name| decode(values.get(name)?, true);
    let day = |name| Date::parse(&value(name)?, &Iso8601::DATE).ok();
    let symbol = value("symbol")?.trim().to_uppercase();
    let (from, to) = (day("from")?, day("to")?);
    let fits = !symbol.is_empty() && from <= to && to <= today && (to - from).whole_days() < DAYS;
    fits.then_some((symbol, (from, to)))
}

/// The figures' route.
#[derive(Clone)]
pub struct DeliveryRoutes {
    figures: Arc<Figures>,
    verifier: Arc<JwtVerifier>,
}

impl std::fmt::Debug for DeliveryRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeliveryRoutes").finish_non_exhaustive()
    }
}

impl DeliveryRoutes {
    /// The route over the figures of the workspace at `root`, downloaded
    /// from `base`, for its operator.
    ///
    /// # Errors
    ///
    /// When the secure connection cannot be set up on this computer.
    pub fn new(base: &str, clock: Arc<dyn Clock>, root: &Path) -> anyhow::Result<Self> {
        Ok(Self {
            figures: Arc::new(Figures {
                archive: NseArchive::new(base)?,
                clock,
                workspace: root.to_path_buf(),
                store: Arc::default(),
                downloading: tokio::sync::Mutex::default(),
            }),
            verifier: Arc::new(engine::verifier(root)),
        })
    }

    /// Whether `method` on `path` is answered here.
    #[must_use]
    pub fn serves(method: &Method, path: &str) -> bool {
        method == Method::GET && path == DELIVERY_PATH
    }

    /// Answers the route for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let query = request.uri().query().map(str::to_owned);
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
            self.answer(query.as_deref()).await
        } else {
            refuse(StatusCode::UNAUTHORIZED, "Unauthorized")
        })
    }

    async fn answer(&self, query: Option<&str>) -> Answer {
        let today = self.figures.clock.now().date();
        let Some((symbol, days)) = parse(query, today) else {
            return refuse(StatusCode::BAD_REQUEST, "delivery_invalid");
        };
        let Some((found, missing)) = self.figures.read(symbol.clone(), days).await else {
            return refuse(StatusCode::INTERNAL_SERVER_ERROR, "delivery_not_kept");
        };
        success(&json!({
            "symbol": symbol,
            "days": found.iter().map(row).collect::<Vec<_>>(),
            "missing": missing.iter().map(ToString::to_string).collect::<Vec<_>>(),
        }))
    }
}

fn row(found: &Delivered) -> Value {
    json!({
        "day": found.day.to_string(),
        "series": found.series,
        "traded": found.traded,
        "delivered": found.delivered,
    })
}
