//! Tests of a strategy on past candles: `/api/v1/strategy-tests`.
//!
//! Two kinds, and both give the trades with no charges and no slippage, so
//! they can be laid beside another platform's list:
//!
//! - a strategy file, saved or not, with other values for its settings if
//!   the user wants to try some. It fills as its own test rules say
//!   ([`flinttrade_strategy::plain`]);
//! - an OpenAlgo Python script that can't be converted, unchanged, in the
//!   sealed box ([`flinttrade_script`]). That needs an optional download,
//!   which `/api/v1/strategy-tests/python` fetches and removes.
//!
//! The candles come from [`crate::history`], each as it was first known, as
//! `flinttrade_lab` reads them; longer ones are made here from those of a
//! minute. A test runs in the background, one at a time, and
//! nothing here reaches an order.

pub(crate) mod ask;
mod falls;
mod legs;
mod options;
mod python;
mod result;

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use flinttrade_backtest::library::{READY, TESTED_ON};
use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::Response as Answer;
use flinttrade_engine::jwt::JwtVerifier;
use flinttrade_engine::session::{Session, session};
use flinttrade_feed::history::Length;
use flinttrade_feed::model::InstrumentId;
use flinttrade_script::{ApartError, Other, Setup, Times, test_apart};
pub use flinttrade_script::{Download, Python};
use flinttrade_strategy::StrategyFile;
use flinttrade_strategy::candles_of;
use flinttrade_strategy::file::{CandleSize, Holding};
use flinttrade_strategy::orders::{Candle, OrderUpdate};
use flinttrade_strategy::plain::{PlainFiller, PlainRules};
use flinttrade_strategy::runner::replay_while;
use http::{Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use serde_json::{Value, json};
use time::{Date, Time};

use self::ask::{Ask, What};
use self::legs::Options;
use self::options::OptionsAsk;
use self::python::PythonBox;
use crate::engine;
use crate::history::{Chains, History};
use crate::listed::{ListedBook, refuse, success};
use crate::nse_days::DailyRoutes;
use crate::proxy::Body;

/// Where the routes are.
pub const TESTS_PATH: &str = "/api/v1/strategy-tests";
/// The program that runs a script, beside this one.
const SCRIPT_PROGRAM: &str = "flinttrade-script";
/// Finished tests that can still be read.
const KEPT_TESTS: usize = 10;
/// The most symbols a script's test can have prices of.
const MOST_SYMBOLS: usize = 60;
/// The days before a script's first that it can ask prices of.
const SCRIPT_PAST_DAYS: i64 = 60;

/// Where the program that runs a script is, whether or not it is there.
///
/// # Errors
///
/// When the system does not say where this program is.
pub fn script_program() -> std::io::Result<PathBuf> {
    let name = format!("{SCRIPT_PROGRAM}{}", std::env::consts::EXE_SUFFIX);
    Ok(std::env::current_exe()?.with_file_name(name))
}

/// Where a test is.
#[derive(Debug, Clone)]
enum State {
    /// Its candles are being read or downloaded.
    Prices,
    /// It runs.
    Running,
    Done(Value),
    Stopped,
    /// With a code, and what went wrong where the code does not say it.
    Failed(&'static str, Option<String>),
}

impl State {
    const fn is_over(&self) -> bool {
        !matches!(self, Self::Prices | Self::Running)
    }
}

/// One test.
#[derive(Debug)]
struct Test {
    id: u64,
    stop: AtomicBool,
    /// How much of the present stage is done, of how much; 0 when that is
    /// not known.
    done: AtomicUsize,
    of: AtomicUsize,
    state: Mutex<State>,
}

impl Test {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stage(&self, state: State, of: usize) {
        self.done.store(0, Ordering::Relaxed);
        self.of.store(of, Ordering::Relaxed);
        *self.state() = state;
    }

    fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// What a reader is told; the result itself only when `whole`.
    fn shown(&self, whole: bool) -> Value {
        let mut shown = json!({"id": self.id});
        let state = match &*self.state() {
            State::Prices => "prices",
            State::Running => "running",
            State::Done(result) => {
                if whole {
                    shown["result"] = result.clone();
                }
                "done"
            }
            State::Stopped => "stopped",
            State::Failed(code, why) => {
                shown["error"] = json!(code);
                if let Some(why) = why {
                    shown["message"] = json!(why);
                }
                "failed"
            }
        };
        shown["state"] = json!(state);
        let of = self.of.load(Ordering::Relaxed);
        if matches!(state, "prices" | "running") && of > 0 {
            shown["done"] = json!(self.done.load(Ordering::Relaxed));
            shown["of"] = json!(of);
        }
        shown
    }
}

/// The newest last.
#[derive(Default)]
struct Tests {
    last_id: u64,
    kept: VecDeque<Arc<Test>>,
}

struct Shared {
    history: Arc<History>,
    book: Arc<ListedBook>,
    files: DailyRoutes,
    workspace: PathBuf,
    program: PathBuf,
    python: PythonBox,
    tests: Mutex<Tests>,
    verifier: JwtVerifier,
}

/// The ready strategies: their text to copy, and what came of testing each.
fn ready() -> Value {
    let strategies: Vec<Value> = READY
        .iter()
        .map(|ready| {
            let (file, tested) = (ready.file(), ready.tested());
            let failed: Vec<_> = tested.failed.iter().map(|check| check.code()).collect();
            json!({
                "code": ready.code,
                "name": file.name,
                "works": ready.works(),
                "loses": ready.loses(),
                "candle": file.prices.candle.to_string(),
                "closes_each_day": file.prices.holding == Holding::Intraday,
                "text": ready.text(),
                "result": {
                    "passed": failed.is_empty(),
                    "failed": failed,
                    "trades": tested.trades,
                    "net": tested.net,
                    "simple": tested.simple,
                    "beats_simple": tested.beats_simple,
                    "random_did_better": tested.random_did_better,
                },
            })
        })
        .collect();
    json!({
        "tested_on": {
            "from": TESTED_ON.from,
            "to": TESTED_ON.to,
            "shares": TESTED_ON.shares,
            "money_each": TESTED_ON.money_each,
        },
        "strategies": strategies,
    })
}

/// The routes.
#[derive(Clone)]
pub struct StrategyTests(Arc<Shared>);

impl std::fmt::Debug for StrategyTests {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StrategyTests").finish_non_exhaustive()
    }
}

impl StrategyTests {
    /// Tests on `history` for the operator of `workspace`. The exchanges'
    /// `files` and `book` say why a share's price fell or jumped. A script is run
    /// by `program` ([`script_program`]) with the Python of `downloads`.
    ///
    /// # Errors
    ///
    /// When the secure connection for the download cannot be set up.
    pub fn new(
        history: Arc<History>,
        (book, files): (Arc<ListedBook>, DailyRoutes),
        workspace: &Path,
        program: PathBuf,
        downloads: [Download; 2],
    ) -> anyhow::Result<Self> {
        Ok(Self(Arc::new(Shared {
            history,
            book,
            files,
            workspace: workspace.to_path_buf(),
            program,
            python: PythonBox::new(workspace, downloads)?,
            tests: Mutex::default(),
            verifier: engine::verifier(workspace),
        })))
    }

    /// Whether `path` is one of these.
    #[must_use]
    pub fn serves(path: &str) -> bool {
        path.strip_prefix(TESTS_PATH)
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
        // The session, the saved strategy and the download are files.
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
        let rest = request.path.strip_prefix(TESTS_PATH).unwrap_or_default();
        let method = &request.method;
        match rest.strip_prefix('/') {
            None if *method == Method::GET => self.list(),
            None if *method == Method::POST => self.start(&request.body, runtime),
            Some(kind @ ("options" | "wheel")) if *method == Method::POST => {
                let today = self.0.history.today();
                let ask = if kind == "wheel" {
                    OptionsAsk::wheel(&request.body, today)
                } else {
                    OptionsAsk::read(&request.body, today)
                };
                match ask {
                    Ok(ask) => self.begin(
                        runtime,
                        || Ok(()),
                        |shared, test| options::run(shared, test, ask),
                    ),
                    Err(refused) => *refused,
                }
            }
            Some("ready") if *method == Method::GET => success(&ready()),
            Some("python") if *method == Method::GET => success(&self.0.python.shown()),
            Some("python") if *method == Method::POST => {
                self.0.python.fetch(runtime);
                accepted(&self.0.python.shown())
            }
            Some("python") if *method == Method::DELETE => self.remove_python(),
            Some(id) if matches!(*method, Method::GET | Method::DELETE) => {
                let Some(test) = id.parse().ok().and_then(|id| self.find(id)) else {
                    return refuse(StatusCode::NOT_FOUND, "test_not_found");
                };
                if *method == Method::DELETE {
                    test.stop.store(true, Ordering::Relaxed);
                }
                success(&test.shown(true))
            }
            _ => refuse(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed"),
        }
    }

    fn tests(&self) -> MutexGuard<'_, Tests> {
        self.0.tests.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn find(&self, id: u64) -> Option<Arc<Test>> {
        self.tests().kept.iter().find(|test| test.id == id).cloned()
    }

    fn list(&self) -> Answer {
        let tests = self.tests();
        let shown: Vec<_> = tests.kept.iter().rev().map(|t| t.shown(false)).collect();
        success(&json!({ "tests": shown }))
    }

    fn remove_python(&self) -> Answer {
        // Held until it is gone, so that no test begins meanwhile.
        let tests = self.tests();
        if tests.kept.iter().any(|test| !test.state().is_over()) {
            return refuse(StatusCode::CONFLICT, "test_running");
        }
        match self.0.python.remove() {
            Ok(()) => success(&self.0.python.shown()),
            Err(error) => {
                eprintln!("flinttrade-host: Python for scripts not removed: {error}");
                refuse(StatusCode::INTERNAL_SERVER_ERROR, "python_not_removed")
            }
        }
    }

    fn start(&self, body: &[u8], runtime: &tokio::runtime::Handle) -> Answer {
        let ask = match Ask::read(body, self.0.history.today(), &self.0.workspace) {
            Ok(ask) => ask,
            Err(refused) => return *refused,
        };
        let is_script = matches!(ask.what, What::Script(_));
        let ready = || {
            if is_script && !self.0.python.is_installed() {
                return Err("python_not_installed");
            }
            if is_script && !self.0.program.is_file() {
                return Err("script_program_missing");
            }
            Ok(())
        };
        self.begin(runtime, ready, |shared, test| run(shared, test, ask))
    }

    /// Runs what `work` makes in the background, unless a test is running or
    /// it is not `ready`, with why.
    fn begin<F>(
        &self,
        runtime: &tokio::runtime::Handle,
        ready: impl FnOnce() -> Result<(), &'static str>,
        work: impl FnOnce(Arc<Shared>, Arc<Test>) -> F,
    ) -> Answer
    where
        F: Future<Output = State> + Send + 'static,
    {
        // Held meanwhile, so that Python is not removed in between.
        let mut tests = self.tests();
        if let Err(why) = ready() {
            return refuse(StatusCode::CONFLICT, why);
        }
        if tests.kept.iter().any(|test| !test.state().is_over()) {
            return refuse(StatusCode::CONFLICT, "test_running");
        }
        tests.last_id += 1;
        let test = Arc::new(Test {
            id: tests.last_id,
            stop: AtomicBool::new(false),
            done: AtomicUsize::new(0),
            of: AtomicUsize::new(0),
            state: Mutex::new(State::Prices),
        });
        if tests.kept.len() == KEPT_TESTS {
            tests.kept.pop_front();
        }
        tests.kept.push_back(Arc::clone(&test));
        drop(tests);
        let answer = accepted(&test.shown(false));
        let work = work(Arc::clone(&self.0), Arc::clone(&test));
        runtime.spawn(async move {
            let run = tokio::spawn(work);
            // A test that broke must not look as if it still ran.
            let state = run.await.unwrap_or(State::Failed("test_failed", None));
            test.stage(
                if test.is_stopped() {
                    State::Stopped
                } else {
                    state
                },
                0,
            );
        });
        answer
    }
}

fn accepted(data: &Value) -> Answer {
    Answer {
        status: StatusCode::ACCEPTED,
        ..success(data)
    }
}

/// What became of a test's orders in one instrument.
struct Traded {
    instrument: InstrumentId,
    updates: Vec<OrderUpdate>,
    /// From its [`Prices`].
    far: Vec<Date>,
}

/// Runs one test to its end.
async fn run(shared: Arc<Shared>, test: Arc<Test>, ask: Ask) -> State {
    // Asked first: a day that can't be tested downloads nothing.
    let chains = match &ask.what {
        What::Strategy(file) if file.picks_options() => match chains_of(&shared, &ask).await {
            Ok(chains) => Some(chains),
            Err(state) => return state,
        },
        _ => None,
    };
    let prices = match candles_for(&shared.history, &test, &ask, &ask.instrument).await {
        Ok(prices) => prices,
        Err(code) => return State::Failed(code, None),
    };
    let first = prices
        .candles
        .partition_point(|candle| candle.open_time.date() < ask.from);
    if first == prices.candles.len() {
        return State::Failed("no_history", None);
    }
    let told = prices.told.clone();
    let (book, files) = (Arc::clone(&shared.book), shared.files.clone());
    let tested = match &ask.what {
        What::Strategy(file) => {
            let others = match others_of(&shared, &test, &ask, file).await {
                Ok(others) => others,
                Err(state) => return state,
            };
            let runtime = tokio::runtime::Handle::current();
            let work = move || {
                let What::Strategy(file) = &ask.what else {
                    return Err(State::Failed("test_failed", None));
                };
                let options = chains.map(|chains| Options::new(&shared, &ask, chains, runtime));
                let step = shared.book.price_step(&ask.instrument);
                let (result, updates) =
                    strategy(&test, &ask, file, step, (&prices, &others), options)?;
                let traded = Traded {
                    instrument: ask.instrument.clone(),
                    updates,
                    far: prices.far,
                };
                Ok((result, vec![traded]))
            };
            let work = tokio::task::spawn_blocking(work).await;
            work.unwrap_or(Err(State::Failed("test_failed", None)))
        }
        What::Script(_) => script(shared, test, ask, prices, first).await,
    };
    let (mut result, traded) = match tested {
        Ok(tested) => tested,
        Err(failed) => return failed,
    };
    result["prices"] = told;
    let unsure = result::count_without_trading(&result);
    if unsure > 0 {
        result["prices"]["without_trading"] = json!(unsure);
    }
    let mut breaks = json!({"found": [], "not_checked": []});
    for traded in traded {
        let held = falls::held_into(&traded.far, &traded.updates);
        let found = falls::causes(&held, traded.instrument.token(), &book, &files).await;
        for part in ["found", "not_checked"] {
            if let (Some(all), Some(more)) = (breaks[part].as_array_mut(), found[part].as_array()) {
                all.extend(
                    more.iter()
                        .filter(|one| !all.contains(one))
                        .cloned()
                        .collect::<Vec<_>>(),
                );
            }
        }
    }
    result["prices"]["breaks"] = breaks;
    State::Done(result)
}

/// The candles of the other instruments `file` reads, in the runner's order.
async fn others_of(
    shared: &Shared,
    test: &Test,
    ask: &Ask,
    file: &StrategyFile,
) -> Result<Vec<Vec<Candle>>, State> {
    let mut others = Vec::new();
    for of in file.others() {
        let failed = |code| State::Failed(code, Some(format!("It reads the prices of {of}.")));
        let instrument = shared.book.named(of.exchange.code(), &of.symbol);
        let instrument = instrument.ok_or_else(|| failed("no_other_prices"))?;
        let prices = candles_for(&shared.history, test, ask, &instrument).await;
        let candles = match prices {
            Ok(prices) => prices.candles,
            Err("no_history") => Vec::new(),
            Err(code) => return Err(failed(code)),
        };
        if test.is_stopped() {
            return Err(State::Stopped);
        }
        if candles.is_empty() {
            return Err(failed("no_other_prices"));
        }
        others.push(candles);
    }
    Ok(others)
}

/// The options on what is tested.
async fn chains_of(shared: &Shared, ask: &Ask) -> Result<Chains, State> {
    let chains = shared.history.chains(&ask.instrument, ask.from).await;
    chains.map_err(|(code, first)| {
        State::Failed(
            code,
            first.map(|first| format!("The first day is {first}.")),
        )
    })
}

fn strategy(
    test: &Test,
    ask: &Ask,
    file: &StrategyFile,
    step: Option<Decimal>,
    (prices, others): (&Prices, &[Vec<Candle>]),
    options: Option<Options<'_>>,
) -> Result<(Value, Vec<OrderUpdate>), State> {
    let (candles, quiet) = (&prices.candles, &prices.quiet);
    test.stage(State::Running, candles.len());
    let failed = |why: String| State::Failed("strategy_stopped", Some(why));
    let mut runner = ask
        .runner(file)
        .map_err(|problems| failed(problems.iter().map(ToString::to_string).collect()))?;
    for (other, candles) in others.iter().enumerate() {
        for candle in candles {
            runner.give(other, candle);
        }
    }
    if let Some(options) = options {
        return legs::test(test, file, runner, prices, options);
    }
    let mut rules = PlainRules::of(file, ask.lot_size, ask.money);
    // Most platforms' scripts don't say it.
    rules.tick = rules.tick.or(step);
    let mut filler = PlainFiller::new(rules);
    let mut updates = Vec::new();
    let mut skipped = Vec::new();
    let last = replay_while(
        &mut runner,
        &mut filler,
        candles,
        &mut |_, news, decision| {
            updates.extend_from_slice(news);
            skipped.extend(decision.skipped.iter().map(|skipped| skipped.reason));
            test.done.fetch_add(1, Ordering::Relaxed);
            if test.is_stopped() {
                std::ops::ControlFlow::Break(())
            } else {
                std::ops::ControlFlow::Continue(())
            }
        },
    );
    updates.extend(last.map_err(|error| failed(error.to_string()))?);
    let mut result = result::of(&updates, candles, file.test.fill, ask);
    result::mark_without_trading(&mut result, quiet);
    result["kind"] = json!("strategy");
    result["skipped"] = result::counted(&skipped);
    Ok((result, updates))
}

/// Tests a script. It is not known beforehand which symbols it uses, so the
/// test ends at the first it has no prices of, and begins again with them.
async fn script(
    shared: Arc<Shared>,
    test: Arc<Test>,
    ask: Ask,
    prices: Prices,
    first: usize,
) -> Result<(Value, Vec<Traded>), State> {
    let ask = Arc::new(ask);
    let prices = Arc::new(prices);
    let mut others: Arc<Vec<Other>> = Arc::default();
    let mut more: Vec<(InstrumentId, Prices)> = Vec::new();
    loop {
        test.stage(State::Running, 100);
        let (shared_, test_, ask_, prices_, others_) = (
            Arc::clone(&shared),
            Arc::clone(&test),
            Arc::clone(&ask),
            Arc::clone(&prices),
            Arc::clone(&others),
        );
        let work = move || scripted(&shared_, &test_, &ask_, (&prices_.candles, first), &others_);
        let tested = tokio::task::spawn_blocking(work)
            .await
            .unwrap_or(Err(State::Failed("test_failed", None)))?;
        let wanted = tested
            .needed
            .as_ref()
            .filter(|_| others.len() < MOST_SYMBOLS);
        let found = wanted.and_then(|(symbol, exchange)| shared.book.named(exchange, symbol));
        if let (Some((symbol, exchange)), Some(instrument)) = (wanted, found) {
            let mut wanted = candles_for(&shared.history, &test, &ask, &instrument).await;
            if let Ok(found) = &mut wanted
                && !found.candles.is_empty()
            {
                Arc::make_mut(&mut others).push(Other {
                    symbol: symbol.clone(),
                    exchange: exchange.clone(),
                    candles: std::mem::take(&mut found.candles),
                });
                more.extend(wanted.ok().map(|found| (instrument, found)));
                continue;
            }
            if test.is_stopped() {
                return Err(State::Stopped);
            }
        }
        let of = |symbol: &str, exchange: &str| {
            let numbers: Vec<u64> = tested
                .orders
                .iter()
                .filter(|order| (&*order.symbol, &*order.exchange) == (symbol, exchange))
                .map(|order| order.number)
                .collect();
            let updates = tested.updates.iter();
            let updates = updates.filter(|update| numbers.contains(&update.number));
            updates.cloned().collect::<Vec<_>>()
        };
        let What::Script(script) = &ask.what else {
            return Err(State::Failed("test_failed", None));
        };
        let fill = flinttrade_strategy::file::FillTime::NextOpen;
        let updates = of(&script.symbol, &script.exchange);
        let mut result = result::of(&updates, &prices.candles[first..], fill, &ask);
        result::mark_without_trading(&mut result, &prices.quiet);
        if !others.is_empty() {
            result::name(&mut result, &script.symbol);
        }
        let mut traded = vec![Traded {
            instrument: ask.instrument.clone(),
            updates,
            far: prices.far.clone(),
        }];
        for (other, (instrument, prices)) in others.iter().zip(more) {
            let updates = of(&other.symbol, &other.exchange);
            let mut its = result::of(&updates, &other.candles, fill, &ask);
            result::mark_without_trading(&mut its, &prices.quiet);
            result::name(&mut its, &other.symbol);
            result::add(&mut result, &its);
            traded.push(Traded {
                instrument,
                updates,
                far: prices.far,
            });
        }
        result["kind"] = json!("script");
        result["ended"] = json!(tested.how);
        result["orders"] = json!(tested.orders.len());
        result["notes"] = json!(tested.notes);
        result["printed"] = json!(tested.said);
        result["errors"] = json!(tested.errors);
        return Ok((result, traded));
    }
}

fn scripted(
    shared: &Shared,
    test: &Test,
    ask: &Ask,
    (candles, first): (&[Candle], usize),
    others: &[Other],
) -> Result<flinttrade_script::Tested, State> {
    let What::Script(script) = &ask.what else {
        return Err(State::Failed("test_failed", None));
    };
    let setup = Setup {
        symbol: &script.symbol,
        exchange: &script.exchange,
        minutes: match ask.candle {
            CandleSize::Minutes(minutes) => minutes,
            CandleSize::Day | CandleSize::Week | CandleSize::Months(_) => 1_440,
        },
        candles,
        from: first,
        others,
    };
    test_apart(
        Command::new(&shared.program),
        shared.python.python(),
        &script.text,
        &setup,
        Times::default(),
        &test.stop,
        &test.done,
    )
    .map_err(|error| match error {
        ApartError::Stopped => State::Stopped,
        ApartError::NotInstalled => State::Failed("python_not_installed", None),
        ApartError::TooSlow => State::Failed("test_too_slow", None),
        ApartError::Process(_) | ApartError::NoResult(_) => {
            State::Failed("test_failed", Some(error.to_string()))
        }
    })
}

/// What a test runs on.
#[derive(Default)]
struct Prices {
    /// The candles of the size asked for, oldest first. A script also gets
    /// those of the days before its first.
    candles: Vec<Candle>,
    /// The days a share opened far from its last close.
    far: Vec<Date>,
    /// When the candles opened in which nothing was traded.
    quiet: Vec<IstDateTime>,
    /// What was done to the kept candles, as it is shown.
    told: Value,
}

/// The prices of `instrument` for this test.
async fn candles_for(
    history: &History,
    test: &Test,
    ask: &Ask,
    instrument: &InstrumentId,
) -> Result<Prices, &'static str> {
    let length = ask.length();
    let from = match ask.what {
        What::Strategy(_) => ask.from,
        What::Script(_) => ask.from - time::Duration::days(SCRIPT_PAST_DAYS),
    };
    let parts = History::parts(length, (from, ask.to));
    test.stage(State::Prices, parts.len());
    for days in parts {
        if test.is_stopped() {
            return Ok(Prices::default());
        }
        history.fetch(instrument, length, days).await?;
        test.done.fetch_add(1, Ordering::Relaxed);
    }
    let days = (from.max(first_day(length)), ask.to);
    let (seen, as_of) = history.as_seen(instrument, length.interval(), days).await?;
    let told = json!({
        "as_of": as_of,
        "rescaled": seen.rescaled,
        "corrected": seen.corrected,
        "stretched": seen.stretched,
    });
    let candles: Vec<Candle> = seen.candles.iter().map(|c| candle(c, length)).collect();
    let is_share = matches!(instrument.exchange(), Exchange::Nse | Exchange::Bse);
    let far = if is_share {
        falls::far_openings(&seen.candles)
    } else {
        Vec::new()
    };
    let candles = match ask.candle {
        CandleSize::Day => candles,
        size => candles_of(size, instrument.exchange(), &candles),
    };
    let is_index = matches!(
        instrument.exchange(),
        Exchange::NseIndex | Exchange::BseIndex
    );
    // A day of an old share may have no volume at all, which says nothing.
    let has_volume = seen.candles.iter().all(|c| c.bar.volume.is_some());
    let quiet = if is_index || !has_volume {
        Vec::new()
    } else {
        let empty = candles.iter().filter(|c| c.volume.is_zero());
        empty.map(|c| c.open_time).collect()
    };
    Ok(Prices {
        candles,
        far,
        quiet,
        told,
    })
}

pub(crate) fn candle(kept: &flinttrade_backtest::replay::Candle, length: Length) -> Candle {
    let close_time = match length {
        Length::Minute => kept.end_at,
        // It ends at the next midnight, which a strategy would take for the
        // next day.
        Length::Day => IstDateTime::new(kept.open_at.date(), LAST_SECOND),
    };
    Candle {
        open_time: kept.open_at,
        close_time,
        open: kept.bar.open,
        high: kept.bar.high,
        low: kept.bar.low,
        close: kept.bar.close,
        volume: kept.bar.volume.unwrap_or(Decimal::ZERO),
    }
}

const LAST_SECOND: Time = time::macros::time!(23:59:59);

/// The first day there are candles of `length`.
pub(crate) const fn first_day(length: Length) -> Date {
    match length {
        Length::Minute => flinttrade_feed::history::FIRST_INTRADAY,
        Length::Day => flinttrade_feed::history::FIRST_DAILY,
    }
}
