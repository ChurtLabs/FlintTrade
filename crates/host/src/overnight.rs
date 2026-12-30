//! The overnight run: `/api/v1/overnight`.
//!
//! While the markets are closed it tests versions of the user's own saved
//! strategies, and new forecasters, on the days before the sealed dates, and
//! keeps a report for the morning ([`flinttrade_agent::night`]). It is off
//! until the user turns it on.
//!
//! It never puts a version to use. It changes no saved strategy, opens no
//! sealed date and reaches no order: a version that passed waits in the
//! report for the user.

mod kept;
mod plan;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use flinttrade_agent::night::{self, NEW_A_WEEK, Night, Window};
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::Response as Answer;
use flinttrade_engine::jwt::JwtVerifier;
use flinttrade_engine::session::{Session, session};
use flinttrade_store::tries::{DB_NAME, TriesDb};
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Value, json};
use time::Time;
use time::macros::time;

use self::kept::{Kept, KeptReport};
use self::plan::{Plan, Prices, Settings};
use crate::engine;
use crate::history::History;
use crate::listed::{refuse, success};
use crate::prices::hub::Clock;
use crate::proxy::Body;

/// Where the routes are.
pub const OVERNIGHT_PATH: &str = "/api/v1/overnight";
/// How often it looks whether the night has begun.
const EVERY: Duration = Duration::from_secs(60);
/// The earliest a market opens the next day. The run ends before it, at
/// [`night::REPORT_DUE`].
const FIRST_OPEN: Time = time!(09:00);

/// What the run is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Waiting,
    /// Prices are read or downloaded.
    Prices,
    Testing,
}

struct Shared {
    history: Arc<History>,
    clock: Arc<dyn Clock>,
    workspace: PathBuf,
    kept: Kept,
    state: Mutex<State>,
    stop: AtomicBool,
    /// A night that could not be run, so that it is not tried every minute.
    failed: Mutex<Option<Window>>,
    verifier: JwtVerifier,
}

/// The run and its routes.
#[derive(Clone)]
pub struct Overnight(Arc<Shared>);

impl std::fmt::Debug for Overnight {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Overnight").finish_non_exhaustive()
    }
}

impl Overnight {
    /// The run of `workspace`, on the prices of `history`.
    #[must_use]
    pub fn new(history: Arc<History>, clock: Arc<dyn Clock>, workspace: &Path) -> Self {
        Self(Arc::new(Shared {
            history,
            clock,
            workspace: workspace.to_path_buf(),
            kept: Kept::of(workspace),
            state: Mutex::new(State::Waiting),
            stop: AtomicBool::new(false),
            failed: Mutex::default(),
            verifier: engine::verifier(workspace),
        }))
    }

    /// Looks every minute, for as long as the task is kept.
    pub async fn keep(self) {
        loop {
            tokio::time::sleep(EVERY).await;
            self.look().await;
        }
    }

    /// Runs the night's tests when they are due. Call it from one task.
    pub async fn look(&self) {
        // Before the settings are read, so that turning it off meanwhile holds.
        self.0.stop.store(false, Ordering::Relaxed);
        let shared = Arc::clone(&self.0);
        let due = tokio::task::spawn_blocking(move || shared.due()).await;
        let Ok(Some((settings, window))) = due else {
            return;
        };
        self.0.set(State::Prices);
        if let Err(error) = Arc::clone(&self.0).run(settings, window).await {
            eprintln!("flinttrade-host: the overnight run stopped: {error:#}");
            *self.0.failed() = Some(window);
        }
        self.0.set(State::Waiting);
    }

    /// Whether `path` is one of these.
    #[must_use]
    pub fn serves(path: &str) -> bool {
        path.strip_prefix(OVERNIGHT_PATH)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }

    /// Answers the routes for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let request = match engine::read(request, &peer.ip().to_string()).await {
            Ok(request) => request,
            Err(refused) => return *refused,
        };
        let shared = Arc::clone(&self.0);
        // The session, the settings and the reports are files.
        let answer = tokio::task::spawn_blocking(move || shared.answer(&request)).await;
        engine::answer(
            answer.unwrap_or_else(|_| refuse(StatusCode::INTERNAL_SERVER_ERROR, "Internal error")),
        )
    }
}

/// The night `now` is in, for a run that starts at `start` each day.
fn window(now: IstDateTime, start: Time) -> Option<Window> {
    let first = if now.time() >= start {
        now.date()
    } else {
        now.date().previous_day()?
    };
    let window = Window::between(
        IstDateTime::new(first, start),
        IstDateTime::new(first.next_day()?, FIRST_OPEN),
    )?;
    window.holds(now).then_some(window)
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, state: State) {
        *self.state() = state;
    }

    fn failed(&self) -> MutexGuard<'_, Option<Window>> {
        self.failed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// The settings and the night, when a run should start now. One that was
    /// cut short, as when the computer was turned off, starts again.
    fn due(&self) -> Option<(Settings, Window)> {
        let settings = self.kept.settings().inspect_err(told).ok()?;
        if !settings.on {
            return None;
        }
        let window = window(self.clock.now(), settings.start)?;
        if *self.failed() == Some(window) {
            return None;
        }
        let last = self.kept.latest().inspect_err(told).ok()?;
        let done = last.is_some_and(|last| last.report.finished && window.holds(last.report.began));
        (!done).then_some((settings, window))
    }

    async fn run(self: Arc<Self>, settings: Settings, window: Window) -> anyhow::Result<()> {
        let began = self.clock.now();
        let workspace = self.workspace.clone();
        let plan = tokio::task::spawn_blocking(move || Plan::of(settings, &workspace, began));
        let plan = plan.await?;
        let mut prices = Prices::default();
        for (instrument, interval) in plan.prices() {
            // What was not read is told by the tests that need it.
            let read = if self.is_stopped() || !window.holds(self.clock.now()) {
                Err("not_read")
            } else {
                self.read(&instrument, interval, plan.days(interval)).await
            };
            prices.insert((instrument, interval), read);
        }
        self.set(State::Testing);
        // A thread of its own, not one of the runtime's: a test can't be cut
        // short, and FlintTrade must still be able to close.
        let (done, wait) = tokio::sync::oneshot::channel();
        let shared = Arc::clone(&self);
        std::thread::Builder::new()
            .name("overnight".into())
            .spawn(move || {
                let _ = done.send(shared.test(&plan, &prices, window));
            })?;
        wait.await?
    }

    async fn read(
        &self,
        instrument: &flinttrade_feed::model::InstrumentId,
        interval: flinttrade_core::data::time::BarInterval,
        days: (time::Date, time::Date),
    ) -> Result<Arc<[flinttrade_backtest::replay::Candle]>, &'static str> {
        let length = plan::length(interval);
        for part in History::parts(length, days) {
            if self.is_stopped() {
                return Err("not_read");
            }
            self.history.fetch(instrument, length, part).await?;
        }
        let (seen, _) = self.history.as_seen(instrument, interval, days).await?;
        Ok(seen.candles.into())
    }

    /// The tests, on half of the processor so that the computer stays usable.
    fn test(&self, plan: &Plan, prices: &Prices, window: Window) -> anyhow::Result<()> {
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        rayon::ThreadPoolBuilder::new()
            .num_threads((cores / 2).max(1))
            .build()?
            .install(|| self.test_all(plan, prices, window))
    }

    fn test_all(&self, plan: &Plan, prices: &Prices, window: Window) -> anyhow::Result<()> {
        let now = || self.clock.now();
        let began = now();
        let mut tries = TriesDb::open(&self.workspace.join(DB_NAME))?;
        let mut record = tries.at(began.unix_millis());
        let challengers = plan.challengers(prices, &record, began)?;
        let earlier = self.kept.all()?;
        let basis = plan.basis();
        // The sealed dates stay where they are for three months, so the same
        // versions on the same days would only give the same answer.
        let last_tested = |idea: &str| {
            earlier
                .iter()
                .any(|kept| kept.basis == basis && kept.has_tested(idea))
                .then_some(began)
        };
        let mut save = |report: &night::Report| {
            let kept = KeptReport {
                basis: basis.clone(),
                sealed_from: plan.sealed_from(),
                names: plan.names(),
                report: report.clone(),
            };
            if let Err(error) = self.kept.save(&kept) {
                told(&error);
            }
        };
        night::run(
            &challengers,
            &mut record,
            Night {
                window,
                new_a_week: NEW_A_WEEK,
                last_tested: &last_tested,
                now: &now,
                stopped: &|| self.is_stopped(),
                save: &mut save,
            },
        )?;
        Ok(())
    }

    fn answer(&self, request: &flinttrade_engine::Request) -> Answer {
        let signed_in = session(&self.verifier, request)
            .is_some_and(|session| Session::is_full_session(&session));
        if !signed_in {
            return refuse(StatusCode::UNAUTHORIZED, "Unauthorized");
        }
        let rest = request
            .path
            .strip_prefix(OVERNIGHT_PATH)
            .unwrap_or_default();
        let answer = match (rest, &request.method) {
            ("", &Method::GET) => self.shown(),
            ("", &Method::PUT) => return self.change(&request.body),
            ("/stop", &Method::POST) => {
                if *self.state() == State::Waiting {
                    return refuse(StatusCode::CONFLICT, "not_running");
                }
                self.stop.store(true, Ordering::Relaxed);
                self.shown()
            }
            ("/reports", &Method::GET) => {
                self.kept.all().map(|reports| json!({ "reports": reports }))
            }
            ("" | "/stop" | "/reports", _) => {
                return refuse(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed");
            }
            _ => return refuse(StatusCode::NOT_FOUND, "not_found"),
        };
        answer.map_or_else(|error| unavailable(&error), |shown| success(&shown))
    }

    fn shown(&self) -> std::io::Result<Value> {
        let state = match *self.state() {
            State::Waiting => "waiting",
            State::Prices => "prices",
            State::Testing => "testing",
        };
        Ok(json!({
            "settings": self.kept.settings()?,
            "state": state,
            "stopping": state != "waiting" && self.is_stopped(),
            "latest": self.kept.latest()?,
        }))
    }

    fn change(&self, body: &[u8]) -> Answer {
        let settings = match Settings::read(body, &self.workspace) {
            Ok(settings) => settings,
            Err(message) => {
                let mut answer = refuse(StatusCode::BAD_REQUEST, "overnight_invalid");
                answer.body["message"] = Value::String(message);
                return answer;
            }
        };
        if let Err(error) = self.kept.set(&settings) {
            return unavailable(&error);
        }
        if !settings.on {
            self.stop.store(true, Ordering::Relaxed);
        }
        self.shown()
            .map_or_else(|error| unavailable(&error), |shown| success(&shown))
    }
}

fn told(error: &std::io::Error) {
    eprintln!("flinttrade-host: overnight run: {error}");
}

fn unavailable(error: &std::io::Error) -> Answer {
    told(error);
    refuse(StatusCode::SERVICE_UNAVAILABLE, "overnight_unavailable")
}

#[cfg(test)]
mod tests {
    use time::macros::date;

    use super::*;

    #[test]
    fn a_night_runs_from_the_start_to_seven() {
        let start = time!(18:00);
        let at = |day, clock| window(IstDateTime::new(day, clock), start);
        let (one, two) = (date!(2026 - 12 - 17), date!(2026 - 12 - 18));
        assert_eq!(at(one, time!(17:59)), None);
        let night = at(one, time!(18:00));
        assert!(night.is_some());
        assert_eq!(at(two, time!(06:59)), night);
        assert_eq!(at(two, time!(07:00)), None);
        assert_ne!(at(two, time!(18:00)), night);
    }
}
