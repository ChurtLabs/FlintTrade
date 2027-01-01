//! How large each company on NSE is and which sector it is in, for a map of
//! the market.
//!
//! `GET /api/v1/prices/companies` gives both, from NSE's public files: the
//! sizes from its file of the last day it traded, and the sectors from its
//! list of the NIFTY Total Market's shares, or the NIFTY 500's where that is
//! not to be had. They are kept in the workspace's `candles` folder, so the
//! last ones stand while NSE can't be reached. What is not in the files is
//! `null`, never guessed.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use flinttrade_core::Decimal;
use flinttrade_core::data::nse_companies;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::Response as Answer;
use flinttrade_engine::jwt::JwtVerifier;
use flinttrade_engine::session::{Session, session};
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::{Date, Duration, Weekday};

use crate::engine;
use crate::listed::{refuse, success};
use crate::nse_days::{MADE_FROM, PACKED, pr_file, unpack, unread};
use crate::nse_lists::NseArchive;
use crate::prices::hub::Clock;
use crate::proxy::Body;

/// The companies' path.
pub const COMPANIES_PATH: &str = "/api/v1/prices/companies";
/// The file they are kept in, in the workspace.
const FILE: &str = "candles/companies.json";
/// The lists of shares with their sectors, the longest first.
const LISTS: [&str; 2] = [
    "content/indices/ind_niftytotalmarket_list.csv",
    "content/indices/ind_nifty500list.csv",
];
/// How often the files are looked for again.
const REFRESH: Duration = Duration::hours(6);
/// How soon after they could not be read.
const RETRY: Duration = Duration::minutes(5);
/// How long a list of sectors stands.
const SECTORS_STAND: Duration = Duration::days(7);
/// The most days back a day with trading is looked for.
const LOOK_BACK: usize = 10;

/// What is known, each part with the day it is of.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Known {
    sizes_of: Option<Date>,
    sizes: BTreeMap<String, Decimal>,
    sectors_read: Option<Date>,
    sectors: BTreeMap<String, String>,
}

#[derive(Debug, Default)]
struct Held {
    /// `None` until the kept file was looked at.
    known: Option<Arc<Known>>,
    /// When NSE was last asked, and whether it gave everything.
    asked: Option<(IstDateTime, bool)>,
}

/// The route.
#[derive(Clone)]
pub struct CompanyRoutes {
    archive: Arc<NseArchive>,
    file: PathBuf,
    held: Arc<tokio::sync::Mutex<Held>>,
    clock: Arc<dyn Clock>,
    verifier: Arc<JwtVerifier>,
}

impl std::fmt::Debug for CompanyRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompanyRoutes").finish_non_exhaustive()
    }
}

impl CompanyRoutes {
    /// The route over NSE's files at `base`, for the operator of the
    /// workspace at `root`.
    ///
    /// # Errors
    ///
    /// When the secure connection cannot be set up on this computer.
    pub fn new(base: &str, clock: Arc<dyn Clock>, root: &Path) -> anyhow::Result<Self> {
        Ok(Self {
            archive: Arc::new(NseArchive::new(base)?),
            file: root.join(FILE),
            held: Arc::default(),
            clock,
            verifier: Arc::new(engine::verifier(root)),
        })
    }

    /// Whether `method` on `path` is answered here.
    #[must_use]
    pub fn serves(method: &Method, path: &str) -> bool {
        method == Method::GET && path == COMPANIES_PATH
    }

    /// Answers the route for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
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
            told(self.known().await.as_ref())
        } else {
            refuse(StatusCode::UNAUTHORIZED, "Unauthorized")
        })
    }

    /// What is known now, NSE asked first where it is time to. One ask at a
    /// time: another that comes meanwhile gets its answer.
    async fn known(&self) -> Arc<Known> {
        let mut held = self.held.lock().await;
        let kept = match &held.known {
            Some(known) => Arc::clone(known),
            None => Arc::new(self.load().await),
        };
        let now = self.clock.now();
        let stands = held.asked.is_some_and(|(at, whole)| {
            let passed = now.as_offset() - at.as_offset();
            !passed.is_negative() && passed < if whole { REFRESH } else { RETRY }
        });
        if stands {
            return kept;
        }
        let mut known = Known::clone(&kept);
        let sizes = self.read_sizes(&mut known, now).await;
        let sectors = self.read_sectors(&mut known, now.date()).await;
        for why in [&sizes, &sectors]
            .into_iter()
            .filter_map(|read| read.as_ref().err())
        {
            eprintln!("flinttrade-host: NSE's {why}");
        }
        let known = Arc::new(known);
        if known != kept {
            self.save(Arc::clone(&known)).await;
        }
        held.known = Some(Arc::clone(&known));
        held.asked = Some((now, sizes.is_ok() && sectors.is_ok()));
        known
    }

    /// Looks for the newest day's sizes, back to those already known.
    async fn read_sizes(&self, known: &mut Known, now: IstDateTime) -> Result<(), String> {
        let mut day = now.date();
        for _ in 0..LOOK_BACK {
            if known.sizes_of.is_some_and(|of| of >= day) {
                return Ok(());
            }
            let weekend = matches!(day.weekday(), Weekday::Saturday | Weekday::Sunday);
            let early = day == now.date() && now.time() < MADE_FROM;
            if !weekend && !early {
                let path = pr_file(day);
                let failed = |why: String| format!("{path} could not be read, {why}");
                if let Some(file) = self.archive.download(&path).await.map_err(failed)? {
                    let read = tokio::task::spawn_blocking(move || sizes_in(file)).await;
                    let (of, sizes) = read
                        .unwrap_or_else(|error| Err(error.to_string()))
                        .map_err(failed)?;
                    // NSE can send the last session's file for a day it did
                    // not trade: its sizes stand all the same.
                    (known.sizes_of, known.sizes) = (Some(of), sizes);
                    return Ok(());
                }
            }
            let Some(before) = day.previous_day() else {
                break;
            };
            day = before;
        }
        Err("sizes of companies were not found for any late day".to_owned())
    }

    async fn read_sectors(&self, known: &mut Known, today: Date) -> Result<(), String> {
        let stands = |read: Date| read <= today && today - read < SECTORS_STAND;
        if known.sectors_read.is_some_and(stands) {
            return Ok(());
        }
        let mut why = String::new();
        for path in LISTS {
            let read = match self.archive.download(path).await {
                Ok(Some(file)) => {
                    nse_companies::sectors(&String::from_utf8_lossy(&file)).map_err(unread)
                }
                Ok(None) => Err("there is none".to_owned()),
                Err(why) => Err(why),
            };
            match read {
                Ok(sectors) => {
                    (known.sectors_read, known.sectors) = (Some(today), sectors);
                    return Ok(());
                }
                Err(fault) => why = format!("{path} could not be read, {fault}"),
            }
        }
        Err(why)
    }

    /// What was kept; nothing where there is no file or it does not read.
    async fn load(&self) -> Known {
        let file = self.file.clone();
        let read =
            tokio::task::spawn_blocking(move || serde_json::from_slice(&fs::read(file).ok()?).ok());
        read.await.ok().flatten().unwrap_or_default()
    }

    /// Keeps them, replacing the file in one step.
    async fn save(&self, known: Arc<Known>) {
        let file = self.file.clone();
        let written = tokio::task::spawn_blocking(move || -> io::Result<()> {
            if let Some(folder) = file.parent() {
                fs::create_dir_all(folder)?;
            }
            let new = file.with_extension("json.partial");
            fs::write(&new, serde_json::to_vec(known.as_ref())?)?;
            fs::rename(&new, &file)
        });
        if let Ok(Err(error)) = written.await {
            eprintln!("flinttrade-host: the companies could not be kept: {error}");
        }
    }
}

/// The sizes in NSE's file of a day.
fn sizes_in(file: Vec<u8>) -> Result<(Date, BTreeMap<String, Decimal>), String> {
    let is_sizes = |name: &str| {
        let name = name.to_ascii_lowercase();
        name.starts_with("mcap") && name.ends_with(".csv")
    };
    let files = unpack(file, is_sizes).ok_or(PACKED)?;
    let [(_, text)] = files.as_slice() else {
        return Err("the companies' sizes are not in it".to_owned());
    };
    nse_companies::sizes(text).map_err(unread)
}

fn told(known: &Known) -> Answer {
    if known.sizes.is_empty() && known.sectors.is_empty() {
        return refuse(StatusCode::BAD_GATEWAY, "companies_unavailable");
    }
    let mut symbols: Vec<&String> = known.sizes.keys().chain(known.sectors.keys()).collect();
    symbols.sort_unstable();
    symbols.dedup();
    let companies: Vec<_> = symbols
        .into_iter()
        .map(|symbol| {
            json!({
                "symbol": symbol,
                "sector": known.sectors.get(symbol),
                "size": known.sizes.get(symbol).map(ToString::to_string),
            })
        })
        .collect();
    success(&json!({
        "as_of": known.sizes_of.map(|day| day.to_string()),
        "companies": companies,
    }))
}
