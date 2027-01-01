//! What FlintTrade does by itself at set times, where no Python runs it:
//! strategy schedules, scan alerts, the day's report and a few warnings.
//!
//! - `/api/v1/automation/schedules`: a saved strategy that starts and stops
//!   on the Practice account at set times ([`schedules`]).
//! - `/v1/scan-alerts`: scans that run while NSE trades and tell of new
//!   matches ([`scans`]), as Flask's routes.
//! - `/api/v1/automation/report?day=2026-12-18`: a day's results, from the
//!   journal ([`report`]).
//! - `/api/v1/automation/notices`: what the user was told, the newest first.
//! - `/api/v1/cron/jobs`: the jobs, each with `/pause` and `/resume`, as
//!   Flask's routes.
//!
//! All of it is kept in the workspace and looked at again every few seconds,
//! so that a computer that slept or was off is caught up with, or the missed
//! start is told. Of these only a schedule trades, on Practice, through the
//! same way in as a strategy the user starts.

mod kept;
mod members;
mod report;
mod scans;
mod schedules;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration as Wait;

use flinttrade_automation::scan_alert;
use flinttrade_core::codes::Product;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::{Engine, Market, Response as Answer};
use flinttrade_view::en_in;
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Value, json};
use time::format_description::well_known::Iso8601;
use time::macros::time;
use time::{Date, Duration, Time};

use self::kept::{About, Kept, State, Unkept};
use self::members::Members;
use self::scans::Scans;
use self::schedules::Schedules;
use crate::brokers::accounts::Accounts;
use crate::engine;
use crate::history::History;
use crate::listed::ListedBook;
use crate::local::{SignedIn, refuse};
use crate::prices::PriceService;
use crate::prices::hub::Clock;
use crate::proxy::Body;
use crate::strategy_runs::StrategyRuns;
use crate::upstox::Upstox;

/// Where the schedules are.
pub const SCHEDULES_PATH: &str = "/api/v1/automation/schedules";
/// Where the scan alerts are.
pub const SCANS_PATH: &str = "/v1/scan-alerts";
/// Where a day's report is read.
pub const REPORT_PATH: &str = "/api/v1/automation/report";
/// Where the notices are read.
pub const NOTICES_PATH: &str = "/api/v1/automation/notices";
/// Where the jobs are.
pub const JOBS_PATH: &str = "/api/v1/cron/jobs";

/// How often everything is looked at.
const LOOK_EVERY: Wait = Wait::from_secs(10);
/// When the day's report is told: after the shares' closing session.
const REPORT_AT: Time = time!(15:45);
/// When it is told again after trades in the evening: commodities can trade
/// until 23:55.
const REPORT_AGAIN: Time = time!(23:58);
/// How many days back a report that was not told is looked for.
const REPORT_BACK: i64 = 7;
/// When a missing sign-in is told, and until when.
const SIGN_IN: (Time, Time) = (time!(9:00), time!(9:15));
/// How long before intraday positions are closed they are warned of.
const WARN_BEFORE: Duration = Duration::minutes(10);
/// One exchange for each time intraday positions are closed at.
const CLOSING: [&str; 3] = ["NSE", "NFO", "MCX"];

const REPORT: &str = "post_market_analysis";
const SQUARE_OFF: &str = "square_off_warning_job";
const HEALTH: &str = "health_check_job";

/// The jobs: the name, what it does, and how it is timed.
const JOBS: [(&str, &str, &str); 4] = [
    (
        scan_alert::JOB_NAME,
        "Tells you of new matches while NSE trades. It places no order.",
        "interval",
    ),
    (
        REPORT,
        "Tells you how a trading day went at 15:45, and after evening trades at 23:58.",
        "cron",
    ),
    (
        SQUARE_OFF,
        "Warns you 10 minutes before Practice closes your intraday positions.",
        "cron",
    ),
    (
        HEALTH,
        "Tells you at 09:00 IST on trading days when no broker is signed in.",
        "cron",
    ),
];

/// What it is made of.
pub struct Parts {
    /// The Practice account and the kill switch.
    pub engine: Arc<Engine>,
    /// Starts and stops strategies.
    pub runs: StrategyRuns,
    /// Past candles.
    pub history: Arc<History>,
    /// The listed shares.
    pub book: Arc<ListedBook>,
    /// The signed-in broker's prices.
    pub prices: Arc<PriceService>,
    /// The exchanges' trading days and hours.
    pub market: Arc<dyn Market>,
    /// The broker accounts kept here, if any can be.
    pub accounts: Option<Arc<Accounts>>,
    /// The time.
    pub clock: Arc<dyn Clock>,
}

struct Shared {
    root: PathBuf,
    kept: Arc<Kept>,
    engine: Arc<Engine>,
    market: Arc<dyn Market>,
    accounts: Option<Arc<Accounts>>,
    clock: Arc<dyn Clock>,
    schedules: Schedules,
    scans: Scans,
    signed_in: SignedIn,
}

/// The automation of one workspace, and its routes.
#[derive(Clone)]
pub struct Automation(Arc<Shared>);

impl std::fmt::Debug for Automation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Automation").finish_non_exhaustive()
    }
}

/// The path under `base`: empty for `base` itself.
fn under<'a>(path: &'a str, base: &str) -> Option<&'a str> {
    let rest = path.strip_prefix(base)?;
    if rest.is_empty() {
        return Some(rest);
    }
    rest.strip_prefix('/').filter(|rest| !rest.is_empty())
}

fn success(data: &Value) -> Answer {
    Answer::new(StatusCode::OK, json!({"status": "success", "data": data}))
}

fn unkept() -> Answer {
    refuse(
        StatusCode::INTERNAL_SERVER_ERROR,
        "Automation can't be read or saved. Check the disk, then start FlintTrade again.",
    )
}

impl Automation {
    /// The automation kept in the workspace at `root`, with the quotes at
    /// `upstox` and NSE's lists at `nse`.
    ///
    /// # Errors
    ///
    /// When no HTTP client can be made.
    pub fn open(root: &Path, parts: Parts, (upstox, nse): (&str, &str)) -> anyhow::Result<Self> {
        let kept = Arc::new(Kept::open(root));
        Ok(Self(Arc::new(Shared {
            root: root.to_path_buf(),
            schedules: Schedules::new(
                Arc::clone(&kept),
                Arc::clone(&parts.engine),
                parts.runs,
                Arc::clone(&parts.market),
            ),
            scans: Scans::new(
                root,
                Arc::clone(&kept),
                (parts.history, parts.book),
                Upstox::new(upstox, parts.prices)?,
                Members::new(nse, root)?,
            ),
            kept,
            engine: parts.engine,
            market: parts.market,
            accounts: parts.accounts,
            clock: parts.clock,
            signed_in: SignedIn::new(root),
        })))
    }

    /// Does what is due, for as long as the host runs. The scans, which wait
    /// for prices, hold up nothing else.
    pub async fn keep(self) {
        let scans = self.clone();
        let scanning = async move {
            loop {
                tokio::time::sleep(LOOK_EVERY).await;
                scans.scan().await;
            }
        };
        let looking = async {
            loop {
                tokio::time::sleep(LOOK_EVERY).await;
                self.look().await;
            }
        };
        tokio::join!(scanning, looking);
    }

    /// Starts and stops the strategies that are due, and tells what is due.
    pub async fn look(&self) {
        let at = self.0.clock.now();
        let runtime = tokio::runtime::Handle::current();
        // The strategies are files, and a stop may wait for an order.
        let shared = Arc::clone(&self.0);
        let stepped = tokio::task::spawn_blocking(move || {
            shared.schedules.step(at, &runtime);
            shared.warn_of_square_off(at);
            shared.tell_report(at);
        });
        if let Err(error) = stepped.await {
            eprintln!("flinttrade-host: automation stopped short: {error}");
        }
        self.tell_sign_in(at).await;
    }

    /// Runs the scan alerts that are due.
    pub async fn scan(&self) {
        let shared = &self.0;
        let now = || {
            let at = shared.clock.now();
            let is_on = !shared.is_paused(scan_alert::JOB_NAME)
                && shared.market.session_open("NSE", "", at);
            is_on.then_some(at)
        };
        if now().is_none() {
            return;
        }
        if let Some(ran) = shared.scans.run_due(now).await {
            let ended = shared.clock.now();
            let _ = shared
                .kept
                .change(|state| state.job(scan_alert::JOB_NAME).ran(ended, ran.err()));
        }
    }

    /// Tells when broker accounts are kept and none is signed in.
    async fn tell_sign_in(&self, at: IstDateTime) {
        let shared = &self.0;
        let Some(accounts) = &shared.accounts else {
            return;
        };
        let moment = IstDateTime::new(at.date(), SIGN_IN.0);
        let is_due = (SIGN_IN.0..SIGN_IN.1).contains(&at.time())
            && shared.market.trading_day("NSE", at.date()) == Some(true);
        if !is_due || !shared.is_open(HEALTH, moment) {
            return;
        }
        let Ok(held) = accounts.read_held().await else {
            shared.failed(HEALTH, at, "The broker accounts can't be read.");
            return;
        };
        let signed_in = held
            .iter()
            .map(|one| accounts.session(&one.place).is_some());
        let words = sign_in_words(signed_in);
        shared.done(HEALTH, moment, at, |state| {
            if let Some(words) = words {
                state.tell(at, About::SignIn, true, words);
            }
        });
    }

    // ---- Routes ----

    /// Whether `path` is one of these.
    #[must_use]
    pub fn serves(path: &str) -> bool {
        [SCHEDULES_PATH, SCANS_PATH, JOBS_PATH]
            .iter()
            .any(|base| under(path, base).is_some())
            || path == REPORT_PATH
            || path == NOTICES_PATH
    }

    /// Answers one for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let query = request.uri().query().map(str::to_owned);
        let change = request.method().clone();
        let read = self.0.signed_in.read_change(request, peer, &change).await;
        let (request, _) = match read {
            Ok(read) => read,
            Err(refused) => return *refused,
        };
        let shared = Arc::clone(&self.0);
        let answer =
            tokio::task::spawn_blocking(move || shared.answer(&request, query.as_deref())).await;
        engine::answer(
            answer.unwrap_or_else(|_| {
                refuse(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
            }),
        )
    }
}

/// What to say when no broker is signed in; nothing when one is, or when
/// none is kept.
fn sign_in_words(signed_in: impl Iterator<Item = bool>) -> Option<(String, String)> {
    let all: Vec<bool> = signed_in.collect();
    (!all.is_empty() && !all.contains(&true)).then(|| {
        (
            "No broker is signed in".to_owned(),
            "The market opens at 09:15. Sign in to your broker for live prices.".to_owned(),
        )
    })
}

impl Shared {
    fn is_paused(&self, job: &str) -> bool {
        self.kept
            .read(|state| state.jobs.get(job).is_some_and(|job| job.paused))
            .unwrap_or(true)
    }

    /// Whether `job` has still to deal with `moment`.
    fn is_open(&self, job: &str, moment: IstDateTime) -> bool {
        self.kept
            .read(|state| {
                state
                    .jobs
                    .get(job)
                    .is_none_or(|job| !job.paused && !job.done.contains(&moment))
            })
            .unwrap_or(false)
    }

    /// Writes down that `job` dealt with `moment`, and what it told.
    fn done(&self, job: &str, moment: IstDateTime, at: IstDateTime, tell: impl FnOnce(&mut State)) {
        let _ = self.kept.change(|state| {
            let record = state.job(job);
            if record.take(moment) {
                record.ran(at, None);
                tell(state);
            }
        });
    }

    /// Writes down, once, that `job` could not do what is due. It is tried
    /// again at the next look.
    fn failed(&self, job: &str, at: IstDateTime, problem: &str) {
        let is_known = self.kept.read(|state| {
            let job = state.jobs.get(job);
            job.is_some_and(|job| job.problem.as_deref() == Some(problem))
        });
        if is_known == Ok(false) {
            let _ = self
                .kept
                .change(|state| state.job(job).ran(at, Some(problem.to_owned())));
        }
    }

    /// Warns of the intraday positions Practice is about to close.
    fn warn_of_square_off(&self, at: IstDateTime) {
        let day = at.date();
        let (times, positions) = self.engine.with_state(|state| {
            let config = &state.practice.book.config;
            let mut times: BTreeMap<Time, &str> = BTreeMap::new();
            for exchange in CLOSING {
                times
                    .entry(config.square_off_time(exchange))
                    .or_insert(exchange);
            }
            let open: Vec<(Time, String, String)> = state
                .practice
                .book
                .positions
                .iter()
                .filter(|one| one.product == Product::Mis && one.net_qty != 0)
                .map(|one| {
                    let time = config.square_off_time(&one.exchange);
                    (time, one.exchange.clone(), one.symbol.clone())
                })
                .collect();
            (times, open)
        });
        for (closes, exchange) in times {
            let closes_at = IstDateTime::new(day, closes);
            let moment = IstDateTime::from_offset(closes_at.as_offset() - WARN_BEFORE);
            if !(moment..closes_at).contains(&at)
                || self.market.trading_day(exchange, day) != Some(true)
                || !self.is_open(SQUARE_OFF, moment)
            {
                continue;
            }
            let names: Vec<&str> = positions
                .iter()
                .filter(|(time, exchange, _)| {
                    *time == closes && self.market.trading_day(exchange, day) == Some(true)
                })
                .map(|(_, _, symbol)| symbol.as_str())
                .collect();
            self.done(SQUARE_OFF, moment, at, |state| {
                if names.is_empty() {
                    return;
                }
                let when = en_in::time_hm(closes);
                let title = format!("Practice closes your intraday positions at {when}");
                state.tell(
                    at,
                    About::SquareOff,
                    true,
                    (title, format!("{}.", names.join(", "))),
                );
            });
        }
    }

    /// Tells of the newest trading day's results, when anything was traded:
    /// once the shares have closed, and again at night when there were trades
    /// after that.
    fn tell_report(&self, at: IstDateTime) {
        let trades = |day: Date| {
            let open = ["NSE", "MCX"].map(|exchange| self.market.trading_day(exchange, day));
            open.contains(&Some(true))
        };
        let moments = (0..=REPORT_BACK).flat_map(|back| {
            let day = at.date() - Duration::days(back);
            [REPORT_AGAIN, REPORT_AT].map(|time| IstDateTime::new(day, time))
        });
        let Some(moment) = moments
            .filter(|moment| *moment <= at)
            .find(|moment| trades(moment.date()))
        else {
            return;
        };
        if !self.is_open(REPORT, moment) {
            return;
        }
        let sides = match report::of(&self.root, moment.date()) {
            Ok(sides) => sides,
            Err(problem) => return self.failed(REPORT, at, problem),
        };
        let first = IstDateTime::new(moment.date(), REPORT_AT);
        self.done(REPORT, moment, at, |state| {
            // Nobody was told at the first time when nothing ran then.
            let is_news = state.job(REPORT).take(first)
                || moment == first
                || sides.iter().any(|side| side.in_the_evening);
            if is_news && !sides.is_empty() {
                let words = report::words(moment.date(), &sides);
                state.tell(at, About::Report, false, words);
            }
        });
    }

    fn answer(&self, request: &flinttrade_engine::Request, query: Option<&str>) -> Answer {
        let (path, method) = (request.path.as_str(), &request.method);
        let at = self.clock.now();
        let body: Value = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
        if let Some(rest) = under(path, SCHEDULES_PATH) {
            return self.schedules.answer(method, rest, &body, at);
        }
        if let Some(rest) = under(path, SCANS_PATH) {
            return self.scans.answer(method, rest, &body, at);
        }
        if let Some(rest) = under(path, JOBS_PATH) {
            return self.jobs(method, rest).unwrap_or_else(|Unkept| unkept());
        }
        if method != Method::GET {
            return refuse(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
        }
        if path == REPORT_PATH {
            return self.report(query, at);
        }
        self.kept
            .read(|state| {
                let notices: Vec<_> = state.notes.iter().rev().collect();
                success(&json!({"notices": notices}))
            })
            .unwrap_or_else(|Unkept| unkept())
    }

    fn report(&self, query: Option<&str>, at: IstDateTime) -> Answer {
        let day = match crate::prices::query(query).map(|mut asked| asked.remove("day")) {
            Some(None) => at.date(),
            Some(Some(day)) => match Date::parse(&day, &Iso8601::DATE) {
                Ok(day) => day,
                Err(_) => return refuse(StatusCode::BAD_REQUEST, "The day is not a date."),
            },
            None => return refuse(StatusCode::BAD_REQUEST, "Not understood."),
        };
        match report::of(&self.root, day) {
            Ok(sides) => {
                let sides: Vec<Value> = sides.iter().map(report::Side::shown).collect();
                success(&json!({"day": day.to_string(), "sides": sides}))
            }
            Err(problem) => refuse(StatusCode::INTERNAL_SERVER_ERROR, problem),
        }
    }

    fn jobs(&self, method: &Method, rest: &str) -> Result<Answer, Unkept> {
        if !rest.is_empty() {
            let (name, act) = rest.split_once('/').unwrap_or((rest, ""));
            if !JOBS.iter().any(|(job, ..)| *job == name) {
                let message = format!("Job '{name}' not found");
                return Ok(refuse(StatusCode::NOT_FOUND, &message));
            }
            let paused = match (method, act) {
                (&Method::POST, "pause") => true,
                (&Method::POST, "resume") => false,
                _ => return Ok(refuse(StatusCode::NOT_FOUND, "Not found")),
            };
            self.kept.change(|state| state.job(name).paused = paused)?;
        } else if method != Method::GET {
            return Ok(refuse(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"));
        }
        self.kept.read(|state| {
            let rows = JOBS.iter().map(|(name, description, trigger)| {
                let job = state.jobs.get(*name).cloned().unwrap_or_default();
                json!({
                    "name": name,
                    "description": description,
                    "trigger_type": trigger,
                    "status": if job.paused { "PAUSED" } else { "ACTIVE" },
                    "last_run": job.last_run.map_or_else(|| json!(""), |at| json!(at)),
                    "run_count": job.run_count,
                    "error_count": job.error_count,
                    "problem": job.problem,
                })
            });
            success(&json!({"jobs": rows.collect::<Vec<_>>()}))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_broker_signed_in_is_told_only_when_one_is_kept() {
        assert_eq!(sign_in_words([].into_iter()), None);
        assert_eq!(sign_in_words([false, true].into_iter()), None);
        let (title, _) = sign_in_words([false, false].into_iter()).expect("told");
        assert_eq!(title, "No broker is signed in");
    }

    #[test]
    fn only_its_own_paths_are_served() {
        for path in [
            "/api/v1/cron/jobs",
            "/api/v1/cron/jobs/health_check_job/pause",
            "/v1/scan-alerts/3",
            "/api/v1/automation/schedules/3/enable",
            "/api/v1/automation/notices",
        ] {
            assert!(Automation::serves(path), "{path}");
        }
        for path in [
            "/v1/scan-alertsx",
            "/v1/scan-alerts/",
            "/api/v1/automation/report/x",
            "/api/v1/cron",
        ] {
            assert!(!Automation::serves(path), "{path}");
        }
    }
}
