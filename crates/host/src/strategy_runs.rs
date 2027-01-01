//! Saved strategies at work on the Practice account:
//! `/api/v1/strategy-runs`.
//!
//! One is started by the user for a contract or share, and works from the
//! next candle that finishes until it is stopped. Its candles come from
//! [`crate::history`], the same as in a test, and between them it follows
//! the live price for its stops, targets and waiting entries. Each order is
//! sent at the moment its price comes, as one Practice order through the
//! engine's own route, with every check of other automation; nothing of it
//! rests there. That way in reaches no Live account
//! ([`flinttrade_engine::InProcess::PracticeStrategy`]).
//!
//! It ends when the user stops it, when the kill switch is pressed, or with
//! the host: none is started again by itself. A schedule
//! ([`crate::automation`]) starts and stops one the same way as the user.
//! What it holds then stays in the Practice account, unless the user has it
//! closed.

pub(crate) mod desk;
mod record;
mod work;

use std::collections::{BTreeMap, VecDeque};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration as Wait;

use flinttrade_automation::strategy_schedule::Spec;
use flinttrade_core::Decimal;
use flinttrade_core::codes::Product;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::jwt::JwtVerifier;
use flinttrade_engine::session::{Session, session};
use flinttrade_engine::{Engine, Response as Answer};
use flinttrade_feed::history::Length;
use flinttrade_feed::model::InstrumentId;
use flinttrade_store::strategy_record::{Ran, RecordError};
use flinttrade_strategy::file::{CandleSize, FillTime, Holding};
use flinttrade_strategy::orders::Candle;
use flinttrade_strategy::plain::{PlainFiller, PlainRules};
use flinttrade_strategy::{Runner, StrategyFile, candles_of};
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde::Deserialize;
use serde_json::{Value, json};
use time::{Date, Duration};

use self::desk::{Contract, Fills, PracticeAccount};
use self::record::Recorder;
use self::work::{End, Shown, Work, text};
use crate::engine;
use crate::history::History;
use crate::listed::{refuse, success};
use crate::prices::hub::Clock;
use crate::proxy::Body;
use crate::strategy_tests::ask::{
    Refused, latest, mistakes, name_for_rules, saved, with_settings, wrong,
};
use crate::strategy_tests::{candle, first_day};

/// Where the routes are.
pub const RUNS_PATH: &str = "/api/v1/strategy-runs";
/// The most strategies at work at once.
const MOST_RUNNING: usize = 10;
/// Those that can still be read, the ones at work among them.
const KEPT_RUNS: usize = 30;
/// How often each looks at the live price.
const LOOK_EVERY: Wait = Wait::from_millis(250);
/// How long after a minute its candle is asked for, and how long to wait
/// each time it is not there yet.
const CANDLE_AFTER: Duration = Duration::seconds(2);
const ASK_AGAIN: [Duration; 3] = [
    Duration::seconds(5),
    Duration::seconds(8),
    Duration::seconds(15),
];
/// Without a live price for this long, the market counts as closed, and
/// candles are only asked for now and then.
const QUIET: Duration = Duration::minutes(5);
const ASK_WHEN_QUIET: Duration = Duration::minutes(15);

/// No decision model answers, so each entry is refused.
const NO_MODEL: &str = "decision_model_down";

/// Where a strategy is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    /// The candles before its start are being read.
    Preparing,
    Running,
    Over(End),
}

/// One strategy, from its start on.
struct Run {
    id: u64,
    /// What does not change: the strategy, the contract and its start.
    about: Value,
    contract: Contract,
    engine: Arc<Engine>,
    size: CandleSize,
    instrument: InstrumentId,
    /// Nothing is sent once this is set.
    stop: Arc<AtomicBool>,
    state: Mutex<State>,
    shown: Mutex<Shown>,
    /// Why its last candles or prices could not be had.
    problem: Mutex<Option<&'static str>>,
    /// Held while it works, so that a stop has the last word.
    work: Mutex<Work>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Run {
    fn is_over(&self) -> bool {
        matches!(*lock(&self.state), State::Over(_))
    }

    /// Ends it, unless it has ended already.
    fn end(&self, end: End) {
        self.stop.store(true, Ordering::SeqCst);
        let mut state = lock(&self.state);
        if !matches!(*state, State::Over(_)) {
            *state = State::Over(end);
        }
    }

    /// Runs `step` on its work, unless it was stopped, and ends it when that
    /// fails.
    fn work(&self, step: impl FnOnce(&mut Work) -> Result<(), End>) {
        let mut work = lock(&self.work);
        if self.stop.load(Ordering::SeqCst) {
            return;
        }
        if let Err(end) = step(&mut work) {
            self.end(end);
        }
        work.show();
        lock(&self.shown).clone_from(&work.shown);
    }

    /// Stops it. An order on its way has ended when this returns, and none
    /// follows it but those that close what it holds, when `close`.
    fn stop(&self, close: bool, now: IstDateTime) {
        self.stop.store(true, Ordering::SeqCst);
        let mut work = lock(&self.work);
        self.end(End::Stopped("user"));
        if close {
            work.close(now);
        }
        work.show();
        lock(&self.shown).clone_from(&work.shown);
    }

    /// What a reader is told; what it did only when `whole`.
    fn shown(&self, whole: bool, now: IstDateTime) -> Value {
        if self.is_over()
            && let Ok(mut work) = self.work.try_lock()
        {
            work.let_go(now);
            work.show();
            lock(&self.shown).clone_from(&work.shown);
        }
        let mut shown = self.about.clone();
        shown["id"] = json!(self.id);
        let (state, reason, message) = match &*lock(&self.state) {
            State::Preparing => ("preparing", None, None),
            State::Running => ("running", None, None),
            State::Over(End::Stopped(why)) => ("stopped", Some(*why), None),
            State::Over(End::Failed(code, why)) => ("failed", Some(*code), Some(why.clone())),
        };
        shown["state"] = json!(state);
        shown["reason"] = json!(reason);
        shown["message"] = json!(message);
        let mut problem = *lock(&self.problem);
        if problem.is_none() && state == "running" && self.engine.decision_model_is_down() {
            problem = Some(NO_MODEL);
        }
        shown["problem"] = json!(problem);
        let work = lock(&self.shown);
        shown["position"] = work.position.clone();
        shown["waiting_entries"] = json!(work.waiting);
        shown["last_candle"] = json!(work.last_candle);
        shown["price"] = json!(work.price);
        shown["profit"] = json!(work.profit);
        shown["last_order"] = json!(work.lines.front());
        if whole {
            shown["orders"] = json!(work.lines);
        }
        shown
    }
}

/// What starting one asks for.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    /// The saved strategy, and its version; the latest when not given.
    id: i64,
    version: Option<i64>,
    exchange: String,
    symbol: String,
    /// By the strategy's holding when not given.
    product: Option<String>,
    #[serde(default)]
    settings: BTreeMap<String, Value>,
    /// The money its sizes are a part of; the Practice account's when not
    /// given.
    money: Option<Decimal>,
    /// The codes of the warnings the user has read and starts it with.
    #[serde(default)]
    understood: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Stop {
    close: bool,
}

/// Why a strategy did not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NotStarted {
    /// The code, such as `kill_switch_active`.
    pub code: String,
    /// What is wrong, in words, where the route says so.
    pub message: Option<String>,
    /// The codes of the warnings nobody accepted.
    pub warnings: Vec<String>,
}

impl NotStarted {
    fn of(body: &Value) -> Self {
        let text = |name: &str| body[name].as_str().map(str::to_owned);
        let code = text("error").unwrap_or_default();
        let warnings = body["warnings"].as_array();
        let codes = warnings.into_iter().flatten().filter_map(|warning| {
            let code = warning["code"].as_str()?;
            Some(code.to_owned())
        });
        Self {
            warnings: codes.collect(),
            message: text("message").filter(|words| *words != code),
            code,
        }
    }
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ended {
    /// The user stopped it, or a schedule did.
    ByUser,
    /// By the kill switch or a fault: the code or the words.
    Itself(String),
}

/// The newest last.
#[derive(Default)]
struct Runs {
    last_id: u64,
    kept: VecDeque<Arc<Run>>,
}

struct Shared {
    engine: Arc<Engine>,
    history: Arc<History>,
    workspace: PathBuf,
    clock: Arc<dyn Clock>,
    runs: Mutex<Runs>,
    verifier: JwtVerifier,
}

impl Drop for Shared {
    fn drop(&mut self) {
        for run in &lock(&self.runs).kept {
            run.stop.store(true, Ordering::SeqCst);
        }
    }
}

/// The routes.
#[derive(Clone)]
pub struct StrategyRuns(Arc<Shared>);

impl std::fmt::Debug for StrategyRuns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StrategyRuns").finish_non_exhaustive()
    }
}

impl StrategyRuns {
    /// Strategies saved in `workspace`, on the Practice account of `engine`
    /// with the candles of `history`. None is at work yet.
    #[must_use]
    pub fn new(
        engine: Arc<Engine>,
        history: Arc<History>,
        workspace: &Path,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self(Arc::new(Shared {
            engine,
            history,
            workspace: workspace.to_path_buf(),
            clock,
            runs: Mutex::default(),
            verifier: engine::verifier(workspace),
        }))
    }

    /// Whether `path` is one of these.
    #[must_use]
    pub fn serves(path: &str) -> bool {
        path.strip_prefix(RUNS_PATH)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }

    /// Answers the routes for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let request = match engine::read(request, &peer.ip().to_string()).await {
            Ok(request) => request,
            Err(refused) => return *refused,
        };
        let routes = self.clone();
        let runtime = tokio::runtime::Handle::current();
        // The session and the strategy are files, and a stop may wait for an
        // order.
        let answer = tokio::task::spawn_blocking(move || routes.answer(&request, &runtime)).await;
        engine::answer(
            answer.unwrap_or_else(|_| refuse(StatusCode::INTERNAL_SERVER_ERROR, "Internal error")),
        )
    }

    fn answer(
        &self,
        request: &flinttrade_engine::Request,
        runtime: &tokio::runtime::Handle,
    ) -> Answer {
        let signed_in = session(&self.0.verifier, request)
            .is_some_and(|session| Session::is_full_session(&session));
        if !signed_in {
            return refuse(StatusCode::UNAUTHORIZED, "Unauthorized");
        }
        let now = self.0.clock.now();
        let rest = request.path.strip_prefix(RUNS_PATH).unwrap_or_default();
        let method = &request.method;
        let Some(rest) = rest.strip_prefix('/') else {
            return match *method {
                Method::GET => self.list(now),
                Method::POST => self
                    .start(&request.body, now, runtime)
                    .unwrap_or_else(|refused| *refused),
                _ => refuse(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"),
            };
        };
        let (id, action) = rest.split_once('/').unwrap_or((rest, ""));
        if id == "record" {
            return match action.parse() {
                _ if *method != Method::GET => {
                    refuse(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed")
                }
                Ok(strategy) => match record::shown(&self.0.workspace, strategy) {
                    Ok(shown) => success(&shown),
                    Err(error) => record_unreadable(&error),
                },
                Err(_) => refuse(StatusCode::NOT_FOUND, "Not found"),
            };
        }
        let Some(run) = id.parse().ok().and_then(|id| self.find(id)) else {
            return refuse(StatusCode::NOT_FOUND, "run_not_found");
        };
        match action {
            "" if *method == Method::GET => success(&run.shown(true, now)),
            "stop" if *method == Method::POST => {
                let asked = if request.body.is_empty() {
                    Ok(Stop::default())
                } else {
                    serde_json::from_slice(&request.body)
                };
                match asked {
                    Ok(Stop { close }) => {
                        run.stop(close, now);
                        success(&run.shown(true, now))
                    }
                    Err(error) => *wrong("run_invalid", error.to_string()),
                }
            }
            "" | "stop" => refuse(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"),
            _ => refuse(StatusCode::NOT_FOUND, "Not found"),
        }
    }

    /// Starts the strategy of a schedule, as a request with the same body
    /// does. Answers its number here.
    pub(crate) fn start_for(
        &self,
        spec: &Spec,
        runtime: &tokio::runtime::Handle,
    ) -> Result<u64, NotStarted> {
        let body = json!({
            "id": spec.strategy, "exchange": spec.exchange, "symbol": spec.symbol,
            "product": spec.product, "settings": spec.settings, "money": spec.money,
            "understood": spec.understood,
        });
        let answer = self
            .start(body.to_string().as_bytes(), self.0.clock.now(), runtime)
            .map_err(|refused| NotStarted::of(&refused.body))?;
        answer.body["data"]["id"]
            .as_u64()
            .ok_or_else(|| NotStarted::of(&answer.body))
    }

    /// Stops the run `id` as the user does, and says what it then is.
    pub(crate) fn stop_for(&self, id: u64, close: bool) -> Option<Value> {
        let run = self.find(id)?;
        let now = self.0.clock.now();
        if !run.is_over() {
            run.stop(close, now);
        }
        Some(run.shown(false, now))
    }

    /// How the run `id` ended: `None` while it is at work.
    pub(crate) fn ended(&self, id: u64) -> Option<Ended> {
        let Some(run) = self.find(id) else {
            return Some(Ended::ByUser);
        };
        match &*lock(&run.state) {
            State::Preparing | State::Running => None,
            State::Over(End::Stopped("user")) => Some(Ended::ByUser),
            State::Over(End::Stopped(code)) => Some(Ended::Itself((*code).to_owned())),
            State::Over(End::Failed(_, why)) => Some(Ended::Itself(why.clone())),
        }
    }

    /// Whether the strategy of `spec` was started on its contract on `day` and
    /// then ended by itself: by the kill switch, or because it could not go on.
    pub(crate) fn ended_itself(&self, spec: &Spec, day: Date) -> bool {
        let day = day.to_string();
        let runs = lock(&self.0.runs);
        let of_day = runs.kept.iter().filter(|run| {
            run.about["strategy"] == spec.strategy
                && run.about["exchange"] == spec.exchange
                && run.about["symbol"] == spec.symbol
                && run.about["started"]
                    .as_str()
                    .is_some_and(|at| at.starts_with(&day))
        });
        of_day.into_iter().any(|run| {
            let state = lock(&run.state);
            matches!(&*state, State::Over(end) if *end != End::Stopped("user"))
        })
    }

    /// The name of the saved strategy `id`, if it is there and reads.
    pub(crate) fn name_of(&self, id: i64) -> Option<String> {
        saved(&self.0.workspace, id, None)
            .ok()
            .map(|file| file.name.clone())
    }

    fn find(&self, id: u64) -> Option<Arc<Run>> {
        let runs = lock(&self.0.runs);
        runs.kept.iter().find(|run| run.id == id).cloned()
    }

    fn list(&self, now: IstDateTime) -> Answer {
        let runs: Vec<_> = lock(&self.0.runs).kept.iter().cloned().collect();
        let shown: Vec<_> = runs.iter().rev().map(|run| run.shown(false, now)).collect();
        success(&json!({ "runs": shown }))
    }

    fn start(
        &self,
        body: &[u8],
        now: IstDateTime,
        runtime: &tokio::runtime::Handle,
    ) -> Result<Answer, Refused> {
        let shared = &self.0;
        let asked: Asked = serde_json::from_slice(body)
            .map_err(|error| wrong("run_invalid", error.to_string()))?;
        if asked.money.is_some_and(|money| money <= Decimal::ZERO) {
            return Err(wrong("run_invalid", "The money must be above zero."));
        }
        // Settled first, so that the record names the version that runs.
        let version = match asked.version {
            Some(version) => version,
            None => latest(&shared.workspace, asked.id)?,
        };
        let file = with_settings(
            *saved(&shared.workspace, asked.id, Some(version))?,
            &asked.settings,
        )?;
        let contract = |instrument: String, product| Contract {
            exchange: asked.exchange.trim().to_uppercase(),
            symbol: asked.symbol.trim().to_uppercase(),
            instrument,
            product,
        };
        let mut contract = contract(String::new(), Product::Mis);
        contract.product = match &asked.product {
            Some(code) => Product::from_code(&code.trim().to_uppercase())
                .map_err(|_| wrong("run_invalid", "The product is not known."))?,
            None => match file.prices.holding {
                Holding::Intraday => Product::Mis,
                Holding::Overnight if matches!(&*contract.exchange, "NSE" | "BSE") => Product::Cnc,
                Holding::Overnight => Product::Nrml,
            },
        };
        let conflict = |code: &str| Box::new(refuse(StatusCode::CONFLICT, code));
        let engine = &shared.engine;
        if engine.with_state(|state| state.kill.switch.is_active()) {
            return Err(conflict("kill_switch_active"));
        }
        let unknown = || Box::new(refuse(StatusCode::NOT_FOUND, "contract_unknown"));
        let (instrument, lot) = engine
            .watch_contract(&contract.exchange, &contract.symbol)
            .map_err(|_| conflict("prices_unavailable"))?
            .ok_or_else(unknown)?;
        let id: InstrumentId = instrument.parse().map_err(|_| unknown())?;
        contract.instrument = instrument;

        let mut runs = lock(&shared.runs);
        let at_work = || runs.kept.iter().filter(|run| !run.is_over());
        if at_work().any(|run| run.contract == contract) {
            return Err(conflict("already_running"));
        }
        if at_work().count() >= MOST_RUNNING {
            return Err(conflict("too_many_running"));
        }
        let mut warnings = warnings(engine, &file, &contract);
        warnings.retain(|warning| {
            let code = warning["code"].as_str().unwrap_or_default();
            !asked.understood.iter().any(|read| read == code)
        });
        if !warnings.is_empty() {
            let mut answer = conflict("start_warnings");
            answer.body["warnings"] = json!(warnings);
            return Err(answer);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let ran = Ran {
            strategy: asked.id,
            version,
            name: file.name.clone(),
            settings: json!(asked.settings),
            exchange: contract.exchange.clone(),
            symbol: contract.symbol.clone(),
            product: contract.product.code().to_owned(),
        };
        let record = Recorder::new(&shared.workspace, ran, now)
            .map_err(|error| Box::new(record_unreadable(&error)))?;
        let work = self.work(&file, &id, &contract, (lot, asked.money), (&stop, record))?;
        runs.last_id += 1;
        let run = Arc::new(Run {
            id: runs.last_id,
            about: json!({
                "strategy": asked.id,
                "version": asked.version,
                "name": file.name,
                "exchange": contract.exchange,
                "symbol": contract.symbol,
                "product": contract.product.code(),
                "candle": file.prices.candle.to_string(),
                "started": text(now),
            }),
            contract,
            engine: Arc::clone(engine),
            size: file.prices.candle,
            instrument: id,
            stop,
            state: Mutex::new(State::Preparing),
            shown: Mutex::default(),
            problem: Mutex::default(),
            work: Mutex::new(work),
        });
        if runs.kept.len() >= KEPT_RUNS
            && let Some(oldest) = runs.kept.iter().position(|run| run.is_over())
        {
            runs.kept.remove(oldest);
        }
        runs.kept.push_back(Arc::clone(&run));
        drop(runs);
        let answer = Answer {
            status: StatusCode::ACCEPTED,
            ..success(&run.shown(false, now))
        };
        let parts = Parts {
            engine: Arc::clone(engine),
            history: Arc::clone(&shared.history),
            clock: Arc::clone(&shared.clock),
        };
        runtime.spawn(async move {
            let working = tokio::spawn(work_on(parts, Arc::clone(&run)));
            // One that broke must not look as if it still ran.
            if working.await.is_err() {
                run.end(End::Failed("run_failed", "It broke off.".to_owned()));
            }
        });
        Ok(answer)
    }

    fn work(
        &self,
        file: &StrategyFile,
        instrument: &InstrumentId,
        contract: &Contract,
        (lot, money): (u64, Option<Decimal>),
        (stop, record): (&Arc<AtomicBool>, Recorder),
    ) -> Result<Work, Refused> {
        let engine = &self.0.engine;
        let runner = Runner::new(file, name_for_rules(instrument)?)
            .map_err(|problems| mistakes(&problems))?;
        let money = money
            .or_else(|| Some(engine.with_state(|state| state.practice.book.capital.current)))
            .filter(|money| *money > Decimal::ZERO);
        let mut rules = PlainRules::of(file, Decimal::from(lot), money);
        rules.fill = FillTime::NextOpen;
        rules.tick = engine
            .price_step(&contract.exchange, &contract.symbol)
            .or(rules.tick);
        let account = PracticeAccount {
            engine: Arc::clone(engine),
            contract: contract.clone(),
            name: file.name.clone(),
            note: None,
            stopped: Arc::clone(stop),
            closing: false,
            refusal: None,
            unclear: false,
            fills: Fills::default(),
        };
        let filler = PlainFiller::through(rules, account);
        Ok(Work::new(runner, filler, file.prices.candle, money, record))
    }
}

/// The strategy's record can't be opened, read or written.
fn record_unreadable(error: &RecordError) -> Answer {
    let mut answer = refuse(StatusCode::INTERNAL_SERVER_ERROR, "record_unreadable");
    answer.body["message"] = json!(error.to_string());
    answer
}

/// What the user should know before `file` starts on `contract`: it would
/// work, but not as they may expect.
fn warnings(engine: &Engine, file: &StrategyFile, contract: &Contract) -> Vec<Value> {
    let mut found = Vec::new();
    if engine.decision_model_is_down() {
        found.push(json!({ "code": NO_MODEL }));
    }
    if contract.product == Product::Cnc && file.can_sell_first() {
        found.push(json!({ "code": "no_short_in_delivery" }));
    }
    let held = desk::net(engine, contract);
    if held != 0 {
        found.push(json!({
            "code": "position_held",
            "side": if held > 0 { "buy" } else { "sell" },
            "units": held.unsigned_abs().to_string(),
        }));
    }
    found
}

/// What a strategy at work uses of the host.
#[derive(Clone)]
struct Parts {
    engine: Arc<Engine>,
    history: Arc<History>,
    clock: Arc<dyn Clock>,
}

/// The days of candles read before a start, enough for the calculations of
/// a few hundred candles.
fn days_before(size: CandleSize) -> i64 {
    match size {
        CandleSize::Minutes(minutes) => 30 + 2 * i64::from(minutes),
        CandleSize::Day => 1_100,
        CandleSize::Week => 3_600,
    }
}

const fn length(size: CandleSize) -> Length {
    match size {
        CandleSize::Minutes(_) => Length::Minute,
        CandleSize::Day | CandleSize::Week => Length::Day,
    }
}

/// The finished candles of `run`'s size from the day `from` to today, and
/// when the last of those they are made of ended.
async fn candles(
    parts: &Parts,
    run: &Run,
    from: Date,
) -> Result<(Vec<Candle>, Option<IstDateTime>), &'static str> {
    let length = length(run.size);
    let today = parts.history.today();
    for days in History::parts(length, (from, today)) {
        if run.stop.load(Ordering::SeqCst) {
            return Ok((Vec::new(), None));
        }
        parts.history.fetch(&run.instrument, length, days).await?;
    }
    let days = (from.max(first_day(length)), today);
    let (seen, _) = parts
        .history
        .as_seen(&run.instrument, length.interval(), days)
        .await?;
    let read: Vec<Candle> = seen.candles.iter().map(|c| candle(c, length)).collect();
    let newest = read.last().map(|candle| candle.close_time);
    let read = match run.size {
        CandleSize::Day => read,
        size => candles_of(size, run.instrument.exchange(), &read),
    };
    Ok((read, newest))
}

fn later(at: IstDateTime, by: Duration) -> IstDateTime {
    IstDateTime::from_offset(at.as_offset() + by)
}

/// When candles are asked for.
struct Looks {
    next: IstDateTime,
    /// How often this minute's was not there.
    missed: usize,
    last_price: IstDateTime,
}

impl Looks {
    /// After an ask made at `asked`, whose newest candle ended at `newest`.
    fn plan(&mut self, size: CandleSize, asked: IstDateTime, newest: Option<IstDateTime>) {
        let into = Duration::seconds(i64::from(asked.time().second()));
        let minute = later(asked, -into);
        let is_there = newest.is_some_and(|newest| later(newest, Duration::minutes(1)) > minute);
        let is_quiet = later(self.last_price, QUIET) < asked;
        self.next = if matches!(size, CandleSize::Day | CandleSize::Week) || is_quiet {
            later(asked, ASK_WHEN_QUIET)
        } else if let Some(wait) = ASK_AGAIN.get(self.missed).filter(|_| !is_there) {
            self.missed += 1;
            later(asked, *wait)
        } else {
            self.missed = 0;
            later(minute, Duration::minutes(1) + CANDLE_AFTER)
        };
    }
}

/// Works `run` until it is over.
async fn work_on(parts: Parts, run: Arc<Run>) {
    let started = parts.clock.now();
    let from = started.date() - Duration::days(days_before(run.size));
    let newest = match candles(&parts, &run, from).await {
        Ok((before, newest)) => {
            let work = Arc::clone(&run);
            let warm_up = move || work.work(|work| work.warm_up(&before));
            if tokio::task::spawn_blocking(warm_up).await.is_err() {
                run.end(End::Failed("run_failed", "It broke off.".to_owned()));
            }
            newest
        }
        Err(code) => {
            return run.end(End::Failed(
                code,
                "The candles before its start could not be read.".to_owned(),
            ));
        }
    };
    {
        let mut state = lock(&run.state);
        if *state == State::Preparing {
            *state = State::Running;
        }
    }
    let mut looks = Looks {
        next: started,
        missed: 0,
        last_price: started,
    };
    looks.plan(run.size, started, newest);
    let mut asking: Option<tokio::task::JoinHandle<_>> = None;
    let mut every = tokio::time::interval(LOOK_EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    while !run.stop.load(Ordering::SeqCst) {
        every.tick().await;
        let now = parts.clock.now();
        let mut new = Vec::new();
        if asking
            .as_ref()
            .is_some_and(tokio::task::JoinHandle::is_finished)
            && let Some(asked) = asking.take()
        {
            let (at, answer, watching) =
                asked
                    .await
                    .unwrap_or((now, Err("history_unavailable"), None));
            let newest = answer.as_ref().ok().and_then(|(_, newest)| *newest);
            looks.plan(run.size, at, newest);
            match answer {
                Ok((candles, _)) => {
                    new = candles;
                    *lock(&run.problem) = watching;
                }
                Err(code) => *lock(&run.problem) = Some(code),
            }
        }
        if asking.is_none() && looks.next <= now {
            asking = Some(tokio::spawn(ask(parts.clone(), Arc::clone(&run), now)));
        }
        let (engine, working) = (Arc::clone(&parts.engine), Arc::clone(&run));
        let step = move || {
            working.work(|work| {
                if !new.is_empty() {
                    work.on_candles(&new, now)?;
                }
                work.step(&engine, now)
            });
        };
        if tokio::task::spawn_blocking(step).await.is_err() {
            run.end(End::Failed("run_failed", "It broke off.".to_owned()));
        }
        if lock(&run.shown).price.is_some() {
            if later(looks.last_price, QUIET) < now {
                looks.next = now;
            }
            looks.last_price = now;
        }
    }
    if let Some(asked) = asking {
        asked.abort();
    }
}

type Told = Result<(Vec<Candle>, Option<IstDateTime>), &'static str>;

/// Asks for the candles since the last one, and for the live price again:
/// the broker's sign-in may have ended meanwhile.
/// Answers when it asked, what it was told and why there is no live price.
async fn ask(
    parts: Parts,
    run: Arc<Run>,
    now: IstDateTime,
) -> (IstDateTime, Told, Option<&'static str>) {
    let (engine, watched) = (Arc::clone(&parts.engine), Arc::clone(&run));
    let watch = tokio::task::spawn_blocking(move || {
        let last = lock(&watched.work).last_candle();
        let Contract {
            exchange, symbol, ..
        } = &watched.contract;
        (last, engine.watch_contract(exchange, symbol))
    });
    let Ok((last, watching)) = watch.await else {
        return (now, Err("history_unavailable"), None);
    };
    let back = match run.size {
        CandleSize::Minutes(_) => 0,
        CandleSize::Day => 1,
        CandleSize::Week => 7,
    };
    let from = last.map_or(now.date(), IstDateTime::date) - Duration::days(back);
    let told = candles(&parts, &run, from).await;
    let problem = match watching {
        Ok(Some(_)) => None,
        // Such as one past its expiry.
        Ok(None) => Some("contract_unknown"),
        Err(_) => Some("prices_unavailable"),
    };
    (now, told, problem)
}
