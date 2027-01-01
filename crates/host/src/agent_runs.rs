//! The Practice agent: `/api/v1/ai/agent/…`.
//!
//! The person starts it with the shares it may trade, or the indices whose
//! options it may buy ([`options`]), and its limits. From
//! then on it looks at the market every minute, asks the AI the
//! user chose ([`crate::ai_models`]), else a chat model in the Unsloth Studio
//! connected for AI orders, to buy, sell or hold
//! ([`question`]), and does what the limits let it ([`work`]). Its orders go
//! through the engine's own route by the way in that reaches the Practice
//! account and nothing else
//! ([`flinttrade_engine::InProcess::PracticeStrategy`]), with every check of
//! other automation, the decision model among them. Nothing here leads to a
//! Live account.
//!
//! Between two looks it follows the live price for its stops and targets,
//! closes all before the session ends and waits for the next one. It ends
//! when the person stops it, when the kill switch is pressed, when its
//! record can't be saved, or with the host, and closes what it holds first
//! where it can. It is never started again by itself.
//!
//! What it did is kept in `practice_agent_runs.sqlite`
//! ([`flinttrade_store::agent_runs`]), written before and after each order.
//! The question and the model's keys are not.

mod options;
mod plan;
mod question;
mod work;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration as Wait;

use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::jwt::JwtVerifier;
use flinttrade_engine::session::{Session, session};
use flinttrade_engine::{Engine, Response as Answer};
use flinttrade_feed::history::Length;
use flinttrade_feed::model::InstrumentId;
use flinttrade_store::agent_runs::{AgentRunRow, AgentRunsDb, AgentRunsError, DB_NAME};
use flinttrade_studio::api::ChatRequest;
use flinttrade_view::ai_models::reason;
use flinttrade_view::engine::route;
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Value, json};
use time::Duration;

use self::options::Options;
use self::plan::{Plan, Trades};
use self::question::{Choice, Seen};
use self::work::{End, Ledger, Look, Why, Work, later};
use crate::engine;
use crate::history::History;
use crate::prices::hub::Clock;
use crate::proxy::Body;
use crate::strategy_runs::desk::{Contract, net};
use crate::strategy_tests::{candle, first_day};

/// Where the routes begin.
const PREFIX: &str = "/api/v1/ai/agent/";
/// How often it looks at the live prices.
const LOOK_EVERY: Wait = Wait::from_millis(250);
/// The longest the model may think: an older answer is about prices that
/// have gone.
const ANSWER_LIMIT: Wait = Wait::from_secs(90);
/// How long a look waits for the prices of all its shares.
const PRICES_COME: Duration = Duration::seconds(10);
/// The days of candles behind the figures the model reads.
const DAYS_BEFORE: i64 = 5;
/// The runs a list holds when none is asked for.
const RUNS_LISTED: usize = 20;

const CUT_OFF: &str = "FlintTrade was closed while the agent was at work. What it held then is \
    still in your Practice account, without the agent's stop-loss. Look at Positions.";

const NO_PRICES: &str = "There are no live prices now. Connect a broker that gives them first.";
/// How old the last finished minute of an index may be. Its candles are all
/// the agent reads of it.
const INDEX_AGE: Duration = Duration::minutes(3);

/// Why the AI model gave no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unanswered {
    /// No Unsloth Studio is connected for AI orders.
    NotConnected,
    /// It did not answer, or not with a whole answer.
    NoAnswer,
    /// The AI the user chose may not be asked now, or its provider gave no
    /// answer: a code of [`flinttrade_view::ai_models::reason`].
    Because(&'static str),
}

/// The AI of one run, which stays the same to its end.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Picked {
    /// The model's name.
    pub model: String,
    /// Its provider's code; empty for the model loaded in Unsloth Studio.
    pub provider: String,
    /// The name of this exact choice; empty likewise.
    pub version: String,
}

/// The chat models the agent may ask. Its calls block.
pub trait ChatHost: Send + Sync {
    /// What the person asked their AIs to remember.
    fn remembered(&self) -> Vec<String> {
        Vec::new()
    }

    /// The AI for a new run, where the person may have named the model they
    /// `wanted`.
    ///
    /// # Errors
    ///
    /// Why there is none, in words.
    fn pick(&self, wanted: &str) -> Result<Picked, String> {
        let loaded = self.models().map_err(|why| {
            match why {
                Unanswered::NotConnected => reason("not_connected"),
                Unanswered::NoAnswer => "Unsloth Studio did not answer. Check that it is running.",
                Unanswered::Because(code) => reason(code),
            }
            .to_owned()
        })?;
        let model = if wanted.is_empty() {
            let first = loaded.into_iter().next();
            first.ok_or("Load a chat model in Unsloth Studio first.")?
        } else if loaded.iter().any(|model| model == wanted) {
            wanted.to_owned()
        } else {
            return Err(format!("{wanted} is not loaded in Unsloth Studio."));
        };
        Ok(Picked {
            model,
            ..Picked::default()
        })
    }

    /// The whole answer to `asked` from the AI of a run, and from no other.
    ///
    /// # Errors
    ///
    /// Why there is none.
    fn chat_as(
        &self,
        _picked: &Picked,
        asked: &ChatRequest,
        limit: Wait,
    ) -> Result<String, Unanswered> {
        self.chat(asked, limit)
    }

    /// The chat models loaded now.
    ///
    /// # Errors
    ///
    /// Why they can't be told.
    fn models(&self) -> Result<Vec<String>, Unanswered>;

    /// The model's whole answer to `asked`, waited for up to `limit`.
    ///
    /// # Errors
    ///
    /// Why there is none.
    fn chat(&self, asked: &ChatRequest, limit: Wait) -> Result<String, Unanswered>;
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The run at work, or the last one since the host started.
struct Run {
    id: String,
    /// Nothing new is opened once this is set.
    stop: Arc<AtomicBool>,
    ledger: Ledger,
    /// Held while it works, so that a stop has the last word.
    work: Mutex<Work>,
    /// What a reader is told, kept apart so reading never waits for an order.
    shown: Mutex<Value>,
}

const AT_WORK: [&str; 3] = ["starting", "waiting", "running"];

impl Run {
    fn status(&self) -> String {
        text(&lock(&self.shown), "status").to_owned()
    }

    fn at_work(&self) -> bool {
        AT_WORK.contains(&&*self.status())
    }

    /// Shows and saves how it stands.
    fn show(&self, work: &Work, (status, error): (&str, &str), left: &str, now: IstDateTime) {
        let mut shown = work.shown();
        shown["mode"] = json!("practice");
        shown["enabled"] = json!(true);
        shown["run_id"] = json!(self.id);
        shown["status"] = json!(status);
        shown["running"] = json!(AT_WORK.contains(&status));
        shown["error"] = json!(error);
        shown["stop_failure"] = json!(left);
        let mut before = lock(&self.shown);
        if *before != shown {
            // One that can't be saved is said in the next record.
            let _ = lock(&self.ledger.db).save(&self.id, (status, error), &shown, now);
            *before = shown;
        }
    }

    /// Runs `step` on its work, unless it was stopped, and ends it when that
    /// fails.
    fn work<T>(
        &self,
        now: IstDateTime,
        step: impl FnOnce(&mut Work) -> Result<T, End>,
    ) -> Option<T> {
        let mut work = lock(&self.work);
        if self.stop.load(Ordering::SeqCst) {
            return None;
        }
        match step(&mut work) {
            Ok(done) => {
                let status = if work.trades_now(now) {
                    "running"
                } else {
                    "waiting"
                };
                self.show(&work, (status, ""), "", now);
                Some(done)
            }
            Err(End::Killed) => {
                self.end(&mut work, Why::KillSwitch, "", now);
                None
            }
            Err(End::Failed(error)) => {
                self.end(&mut work, Why::Fault, &error, now);
                None
            }
        }
    }

    fn end(&self, work: &mut Work, why: Why, error: &str, now: IstDateTime) {
        self.stop.store(true, Ordering::SeqCst);
        let left = work.finish(why, now).unwrap_or_default();
        let status = if error.is_empty() && left.is_empty() {
            "stopped"
        } else {
            "failed"
        };
        self.show(work, (status, error), &left, now);
        let _ = lock(&self.ledger.db).record(
            &self.id,
            "status_changed",
            &json!({"status": status, "error": error}),
            now,
        );
    }

    /// Stops it and closes what it holds. An order on its way has ended when
    /// this returns.
    fn stop(&self, now: IstDateTime) {
        self.stop.store(true, Ordering::SeqCst);
        let mut work = lock(&self.work);
        if self.at_work() {
            self.end(&mut work, Why::Asked, "", now);
        }
    }
}

fn text<'a>(from: &'a Value, key: &str) -> &'a str {
    from.get(key).and_then(Value::as_str).unwrap_or_default()
}

struct Shared {
    engine: Arc<Engine>,
    history: Arc<History>,
    model: Arc<dyn ChatHost>,
    clock: Arc<dyn Clock>,
    ledger: Arc<Mutex<AgentRunsDb>>,
    run: Mutex<Option<Arc<Run>>>,
    verifier: JwtVerifier,
}

impl Drop for Shared {
    fn drop(&mut self) {
        if let Some(run) = &*lock(&self.run) {
            run.stop.store(true, Ordering::SeqCst);
        }
    }
}

/// The routes.
#[derive(Clone)]
pub struct AgentRuns(Arc<Shared>);

impl std::fmt::Debug for AgentRuns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentRuns").finish_non_exhaustive()
    }
}

fn said(status: StatusCode, message: impl Into<String>) -> Answer {
    let message: String = message.into();
    Answer::new(status, json!({"status": "error", "message": message}))
}

fn told(data: &Value) -> Answer {
    Answer::new(StatusCode::OK, json!({"status": "success", "data": data}))
}

fn unread(_: AgentRunsError) -> Answer {
    said(
        StatusCode::SERVICE_UNAVAILABLE,
        "The agent's record could not be read.",
    )
}

/// The number `key` in the query, `usual` when it is not there.
fn number(query: Option<&str>, key: &str, usual: usize, most: usize) -> Option<usize> {
    let mut pairs = query.unwrap_or_default().split('&');
    pairs
        .find_map(|pair| pair.strip_prefix(key)?.strip_prefix('='))
        .map_or(Some(usual), |value| value.parse().ok())
        .filter(|value| *value <= most)
}

impl AgentRuns {
    /// The agent on the Practice account of `engine`, with the candles of
    /// `history` and the models of `model`. It is not at work: a run cut off
    /// when the host last ended is marked as over.
    ///
    /// # Errors
    ///
    /// When its record in `workspace` can't be opened.
    pub fn open(
        engine: Arc<Engine>,
        history: Arc<History>,
        model: Arc<dyn ChatHost>,
        workspace: &Path,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, AgentRunsError> {
        let ledger = AgentRunsDb::open(&workspace.join(DB_NAME))?;
        ledger.end_interrupted(CUT_OFF, clock.now())?;
        Ok(Self(Arc::new(Shared {
            engine,
            history,
            model,
            clock,
            ledger: Arc::new(Mutex::new(ledger)),
            run: Mutex::default(),
            verifier: engine::verifier(workspace),
        })))
    }

    /// Whether `path` is one of these.
    #[must_use]
    pub fn serves(path: &str) -> bool {
        path.starts_with(PREFIX)
    }

    /// Answers the routes for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let query = request.uri().query().map(str::to_owned);
        let request = match engine::read(request, &peer.ip().to_string()).await {
            Ok(request) => request,
            Err(refused) => return *refused,
        };
        let routes = self.clone();
        let runtime = tokio::runtime::Handle::current();
        // The session and the record are files, and a stop may wait for an
        // order.
        let answer = tokio::task::spawn_blocking(move || {
            routes.answer(&request, query.as_deref(), &runtime)
        });
        engine::answer(
            answer
                .await
                .unwrap_or_else(|_| said(StatusCode::INTERNAL_SERVER_ERROR, "Internal error")),
        )
    }

    fn answer(
        &self,
        request: &flinttrade_engine::Request,
        query: Option<&str>,
        runtime: &tokio::runtime::Handle,
    ) -> Answer {
        let Some(session) = session(&self.0.verifier, request).filter(Session::is_full_session)
        else {
            return said(StatusCode::UNAUTHORIZED, "Unauthorized");
        };
        let path = request.path.as_str();
        match (&request.method, path) {
            (&Method::GET, route::AGENT_STATUS) => self.state().map_or_else(unread, |s| told(&s)),
            (&Method::GET, route::AGENT_RUNS) => {
                let Some(limit) = number(query, "limit", RUNS_LISTED, 100) else {
                    return said(StatusCode::BAD_REQUEST, "The limit is a number up to 100.");
                };
                let runs = lock(&self.0.ledger).runs(limit);
                runs.map_or_else(unread, |runs| told(&json!(runs)))
            }
            (&Method::POST, route::AGENT_START) => {
                if session.mode_text() != "practice" {
                    return said(StatusCode::FORBIDDEN, "The agent trades in Practice only.");
                }
                self.start(&request.body, runtime)
                    .unwrap_or_else(|refused| *refused)
            }
            (&Method::POST, route::AGENT_STOP) => self.stop(),
            (&Method::GET, _) => self.events(path, query),
            _ => said(StatusCode::NOT_FOUND, "Not found"),
        }
    }

    fn events(&self, path: &str, query: Option<&str>) -> Answer {
        let run = path
            .strip_prefix(route::AGENT_RUNS)
            .and_then(|rest| rest.strip_prefix('/')?.strip_suffix("/events"));
        let Some(run) = run else {
            return said(StatusCode::NOT_FOUND, "Not found");
        };
        let after = number(query, "after", 0, i32::MAX as usize);
        let limit = number(query, "limit", 100, route::AGENT_EVENTS_PAGE);
        let (Some(after), Some(limit)) = (after, limit) else {
            return said(
                StatusCode::BAD_REQUEST,
                "The page of the record is not one.",
            );
        };
        let ledger = lock(&self.0.ledger);
        match ledger.run(run) {
            Err(error) => unread(error),
            Ok(None) => said(StatusCode::NOT_FOUND, "No such run."),
            Ok(Some(_)) => ledger
                .events(run, i64::try_from(after).unwrap_or(i64::MAX), limit)
                .map_or_else(unread, |events| told(&json!(events))),
        }
    }

    /// How the agent stands: the run at work, else the last one.
    fn state(&self) -> Result<Value, AgentRunsError> {
        if let Some(run) = &*lock(&self.0.run) {
            return Ok(lock(&run.shown).clone());
        }
        let last = lock(&self.0.ledger).runs(1)?.pop();
        Ok(last.map_or_else(
            || json!({"mode": "practice", "enabled": true, "status": "idle", "running": false}),
            before,
        ))
    }

    fn stop(&self) -> Answer {
        let run = lock(&self.0.run).clone();
        let Some(run) = run.filter(|run| run.at_work()) else {
            return said(
                StatusCode::NOT_FOUND,
                "No Practice agent worker is running for this operator",
            );
        };
        run.stop(self.0.clock.now());
        let shown = lock(&run.shown).clone();
        told(&shown)
    }

    fn start(&self, body: &[u8], runtime: &tokio::runtime::Handle) -> Result<Answer, Box<Answer>> {
        let refuse = |status, message: String| Box::new(said(status, message));
        let conflict = |message: &str| refuse(StatusCode::CONFLICT, message.to_owned());
        let shared = &self.0;
        let body: Value = serde_json::from_slice(body).unwrap_or_default();
        let mut plan = Plan::read(&body).map_err(|why| refuse(StatusCode::BAD_REQUEST, why))?;
        let now = shared.clock.now();
        let engine = &shared.engine;
        // Held to the end, so that two starts can't both pass.
        let mut at_work = lock(&shared.run);
        if at_work.as_ref().is_some_and(|run| run.at_work()) {
            return Err(conflict(
                "A Practice run is active or requires reconciliation",
            ));
        }
        if engine.with_state(|state| state.kill.switch.is_active()) {
            return Err(conflict(
                "The kill switch is on. Turn it off before you start the agent.",
            ));
        }
        let mut contracts = Vec::new();
        for symbol in &plan.symbols {
            let contract = match plan.trades {
                Trades::Shares => self.contract(&plan, symbol),
                Trades::IndexOptions => self.option(symbol, now),
            };
            let contract = contract.map_err(|(status, why)| refuse(status, why))?;
            contracts.push((symbol.clone(), contract));
        }
        let held: Vec<_> = contracts
            .iter()
            .filter(|(_, contract)| plan.trades == Trades::Shares && net(engine, contract) != 0)
            .map(|(symbol, _)| symbol.as_str())
            .collect();
        if !held.is_empty() {
            return Err(conflict(&format!(
                "Your Practice account already holds {} within the day. Close it first, or leave it out.",
                held.join(", ")
            )));
        }
        let picked = shared.model.pick(&plan.model);
        let picked = picked.map_err(|why| conflict(&why))?;
        plan.model.clone_from(&picked.model);
        plan.provider.clone_from(&picked.provider);
        plan.ai_version.clone_from(&picked.version);
        if engine.decision_model_is_down() {
            return Err(conflict(
                "The decision model is not ready, and every AI order needs its answer. Look at it in Settings, under Unsloth Studio.",
            ));
        }

        let mut id = [0; 16];
        let unsaved = || {
            refuse(
                StatusCode::SERVICE_UNAVAILABLE,
                "Not started. The agent's record could not be saved.".to_owned(),
            )
        };
        getrandom::fill(&mut id).map_err(|_| unsaved())?;
        let ledger = Ledger {
            db: Arc::clone(&shared.ledger),
            run_id: id.iter().map(|byte| format!("{byte:02x}")).collect(),
        };
        let stop = Arc::new(AtomicBool::new(false));
        let work = Work::new(engine, plan, ledger.clone(), contracts, &stop, now);
        let config = json!(work.plan);
        let run = Run {
            id: ledger.run_id.clone(),
            stop,
            shown: Mutex::default(),
            work: Mutex::new(work),
            ledger,
        };
        {
            let ledger = lock(&shared.ledger);
            ledger
                .begin(&run.id, &config, &json!({}), now)
                .and_then(|()| ledger.record(&run.id, "run_started", &config, now))
                .map_err(|_| unsaved())?;
        }
        run.show(&lock(&run.work), ("starting", ""), "", now);
        let shown = lock(&run.shown).clone();
        let run = Arc::new(run);
        *at_work = Some(Arc::clone(&run));
        let parts = Parts {
            engine: Arc::clone(engine),
            history: Arc::clone(&shared.history),
            model: Arc::clone(&shared.model),
            picked,
            clock: Arc::clone(&shared.clock),
        };
        runtime.spawn(async move {
            let clock = Arc::clone(&parts.clock);
            let working = tokio::spawn(work_on(parts, Arc::clone(&run), now));
            // One that broke must not look as if it still ran.
            if working.await.is_err() {
                let ended = tokio::task::spawn_blocking(move || {
                    let mut work = lock(&run.work);
                    run.end(&mut work, Why::Fault, "The agent broke off.", clock.now());
                });
                let _ = ended.await;
            }
        });
        Ok(Answer {
            status: StatusCode::ACCEPTED,
            ..told(&shown)
        })
    }

    fn contract(&self, plan: &Plan, symbol: &str) -> Result<Contract, (StatusCode, String)> {
        let exchange = &plan.exchange;
        match self.0.engine.watch_contract(exchange, symbol) {
            Ok(Some((instrument, _))) => Ok(Contract {
                exchange: exchange.clone(),
                symbol: symbol.to_owned(),
                instrument,
                product: work::PRODUCT,
            }),
            Ok(None) => Err((
                StatusCode::BAD_REQUEST,
                format!("{symbol} is not in today's list of {exchange} shares."),
            )),
            Err(_) => Err((StatusCode::CONFLICT, NO_PRICES.to_owned())),
        }
    }

    /// An option on `index`, to begin with: each look takes the one nearest to
    /// the index then.
    fn option(&self, index: &str, now: IstDateTime) -> Result<Contract, (StatusCode, String)> {
        let conflict = |why: String| (StatusCode::CONFLICT, why);
        let missing = || {
            conflict(format!(
                "Today's list of {index} options has not come yet. Check your internet connection and try again in a minute."
            ))
        };
        let options = Options::on(self.0.history.listed(), index, now.date());
        let pair = options.and_then(|options| options.middle());
        let option = pair.ok_or_else(missing)?.call;
        let Contract {
            exchange, symbol, ..
        } = &option;
        match self.0.engine.watch_contract(exchange, symbol) {
            Ok(Some(_)) => Ok(option),
            Ok(None) => Err(missing()),
            Err(_) => Err(conflict(NO_PRICES.to_owned())),
        }
    }
}

/// A run from before the host started, as the state of the agent now.
fn before(run: AgentRunRow) -> Value {
    let mut shown = run.snapshot;
    if !shown.is_object() {
        shown = json!({});
    }
    for (key, value) in [
        ("mode", json!("practice")),
        ("enabled", json!(true)),
        ("running", json!(false)),
        ("run_id", json!(run.run_id)),
        ("status", json!(run.status)),
        ("started_at", json!(run.created_at)),
        ("params", run.config),
        ("error", json!(run.error)),
        // It watches them no more.
        ("position_details", json!({})),
    ] {
        shown[key] = value;
    }
    shown
}

/// What the agent uses of the host.
#[derive(Clone)]
struct Parts {
    engine: Arc<Engine>,
    history: Arc<History>,
    model: Arc<dyn ChatHost>,
    picked: Picked,
    clock: Arc<dyn Clock>,
}

/// What one look came to.
struct Looked {
    /// The shares with no price, or no candles of today, and which.
    missing: Vec<(String, &'static str)>,
    /// What the model chose, or why there is nothing.
    choices: Result<BTreeMap<String, Choice>, Unanswered>,
}

/// Works `run`, which began at `began`, until it is over.
async fn work_on(parts: Parts, run: Arc<Run>, began: IstDateTime) {
    let mut next = began;
    let mut looking: Option<tokio::task::JoinHandle<Option<Looked>>> = None;
    let mut every = tokio::time::interval(LOOK_EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    while !run.stop.load(Ordering::SeqCst) {
        every.tick().await;
        let now = parts.clock.now();
        let mut looked = None;
        if looking
            .as_ref()
            .is_some_and(tokio::task::JoinHandle::is_finished)
            && let Some(done) = looking.take()
        {
            looked = done.await.unwrap_or(None);
        }
        let is_due = looking.is_none() && looked.is_none() && next <= now;
        // A price just asked for takes a moment to come.
        let late = later(next, PRICES_COME) <= now;
        let working = Arc::clone(&run);
        let step = tokio::task::spawn_blocking(move || {
            working.work(now, |work| {
                work.step(now)?;
                if let Some(looked) = looked {
                    take(work, &looked, now)?;
                }
                let every = i64::try_from(work.plan.cycle_interval_sec).unwrap_or(60);
                let looks = is_due && work.trades_now(now) && (late || work.has_prices(now));
                Ok(looks.then(|| later(now, Duration::seconds(every))))
            })
        });
        match step.await {
            Ok(Some(Some(again))) => {
                next = again;
                looking = Some(tokio::spawn(look(parts.clone(), Arc::clone(&run), now)));
            }
            Ok(_) => {}
            Err(broken) => std::panic::resume_unwind(broken.into_panic()),
        }
    }
    if let Some(looking) = looking {
        looking.abort();
    }
}

/// Records and does what one look came to.
fn take(work: &mut Work, looked: &Looked, now: IstDateTime) -> Result<(), End> {
    for (symbol, lacks) in &looked.missing {
        let data = json!({"symbol": symbol, "lacks": lacks});
        work.lacked("data_unavailable", &data, now)?;
    }
    match &looked.choices {
        Ok(choices) => work.act(choices, now),
        Err(why) => {
            let mut data = json!({"operation": "analysis"});
            if let Unanswered::Because(code) = why {
                data["reason"] = json!(code);
            }
            work.lacked("model_unavailable", &data, now)
        }
    }
}

/// Reads the market and asks the model. `None` when there was nothing to
/// ask about.
async fn look(parts: Parts, run: Arc<Run>, now: IstDateTime) -> Option<Looked> {
    let (engine, working) = (Arc::clone(&parts.engine), Arc::clone(&run));
    let ready = tokio::task::spawn_blocking(move || {
        let (looks, trades) = {
            let work = lock(&working.work);
            (work.to_look_at(now), work.plan.trades)
        };
        // The broker's sign-in may have ended meanwhile.
        for Look { contract, .. } in &looks {
            let _ = engine.watch_contract(&contract.exchange, &contract.symbol);
        }
        (looks, trades)
    });
    let (looks, trades) = ready.await.ok()?;
    let mut missing = Vec::new();
    let mut seen = Vec::new();
    for look in looks {
        let found = match trades {
            Trades::Shares => share_seen(&parts, &look, now).await,
            Trades::IndexOptions => index_seen(&parts, &run, &look, now).await,
        };
        match found {
            Ok(one) => seen.push(one),
            Err(lacks) => missing.push((look.name, lacks)),
        }
    }
    if seen.is_empty() {
        return (!missing.is_empty()).then(|| Looked {
            missing,
            choices: Ok(BTreeMap::new()),
        });
    }
    let asked = tokio::task::spawn_blocking(move || {
        let notes = parts.model.remembered();
        let (question, symbols) = {
            let symbols: Vec<_> = seen.iter().map(|one| one.symbol.clone()).collect();
            let may = run.work(now, |work| {
                let may = work.may_ask(now)?;
                Ok(may.then(|| question::ask(&work.plan, work.closed_today(), &seen, &notes, now)))
            });
            (may??, symbols)
        };
        let answer = parts.model.chat_as(&parts.picked, &question, ANSWER_LIMIT);
        Some(answer.and_then(|answer| {
            question::read(&answer, trades, &symbols).ok_or(Unanswered::Because("unreadable"))
        }))
    });
    let choices = asked.await.ok()??;
    Some(Looked { missing, choices })
}

/// One share for the question, or what it lacks.
async fn share_seen(parts: &Parts, look: &Look, now: IstDateTime) -> Result<Seen, &'static str> {
    let last = look.price.ok_or("price")?;
    let instrument = look.contract.instrument.parse().ok();
    let figures = match instrument {
        Some(instrument) => figures(parts, &instrument, now).await,
        None => None,
    };
    Ok(Seen {
        symbol: look.name.clone(),
        last,
        figures: figures.ok_or("candles")?,
        held: look.held.clone(),
        option: None,
        entries_left: look.entries_left,
    })
}

/// One index for the question, or what it lacks. Where nothing is held, the
/// options nearest to it now become the ones to buy, and their live prices are
/// asked for, so that they are there when the model has answered.
async fn index_seen(
    parts: &Parts,
    run: &Arc<Run>,
    look: &Look,
    now: IstDateTime,
) -> Result<Seen, &'static str> {
    let options = Options::on(parts.history.listed(), &look.name, now.date()).ok_or("options")?;
    let figures = figures(parts, &options.spot, now).await;
    let figures = figures
        .filter(|figures| {
            let until = figures.until.map(|until| later(until, INDEX_AGE));
            until.is_some_and(|until| until >= now)
        })
        .ok_or("candles")?;
    if look.held.is_none() {
        let pair = options.nearest(figures.last).ok_or("options")?;
        let (engine, run, name) = (
            Arc::clone(&parts.engine),
            Arc::clone(run),
            look.name.clone(),
        );
        let offered = tokio::task::spawn_blocking(move || {
            let watched = [&pair.call, &pair.put].map(|option| {
                let watched = engine.watch_contract(&option.exchange, &option.symbol);
                matches!(watched, Ok(Some(_)))
            });
            lock(&run.work).offer(&name, pair);
            watched == [true; 2]
        });
        if !offered.await.unwrap_or(false) {
            return Err("price");
        }
    }
    let held = look.held.clone();
    Ok(Seen {
        symbol: look.name.clone(),
        last: figures.last,
        figures,
        option: held
            .is_some()
            .then(|| (look.contract.symbol.clone(), look.price)),
        held,
        entries_left: look.entries_left,
    })
}

/// The measures of `instrument`'s candles.
async fn figures(
    parts: &Parts,
    instrument: &InstrumentId,
    now: IstDateTime,
) -> Option<question::Figures> {
    let today = parts.history.today();
    let days = (
        (today - Duration::days(DAYS_BEFORE)).max(first_day(Length::Minute)),
        today,
    );
    for days in History::parts(Length::Minute, days) {
        parts
            .history
            .fetch(instrument, Length::Minute, days)
            .await
            .ok()?;
    }
    let read = parts
        .history
        .as_seen(instrument, Length::Minute.interval(), days)
        .await;
    let (kept, _) = read.ok()?;
    let candles: Vec<_> = kept
        .candles
        .iter()
        .map(|kept| candle(kept, Length::Minute))
        .collect();
    question::figures(&candles, instrument.exchange(), now)
}
