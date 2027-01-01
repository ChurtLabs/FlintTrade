//! The engine's Rust order routes, served by the host behind a switch.
//!
//! The switch ([`SWITCH_ENV`]) is on by default on Linux and macOS. With it
//! off the host does not build the engine at all and every order request goes
//! to Flask. With it on, the routes the Rust engine answers ([`Engine::routes`]) are
//! answered here and never reach Flask:
//!
//! - place, modify, cancel and cancel-all, the routed writes, a bracket,
//!   the smart-route start, the named option strategies and exit-all: a
//!   Practice order goes to the Rust Practice book; a Live one runs its
//!   whole admission and stops with 403 `live_path_locked`. The host's
//!   sender ([`LiveWriter`]) is not bound while [`LIVE_ORDERS_OPEN`] is
//!   false.
//! - the mode switch (`POST /v1/auth/mode`, `/v1/auth/live`): the Rust
//!   screen-only guard runs first, and a request from a screen then goes to
//!   Flask unchanged, which mints the new session.
//! - the kill switch: the Rust Layer 5 latches, then the Python engine's
//!   kill switch is pressed with the same request ([`emergency`]). The latch
//!   is kept in the emergency journal the Python engine uses too, so it
//!   outlives a restart, and each change is written to the hash-chained
//!   audit log ([`audit`]).
//!
//! - the Practice account's reads (`GET /v1/sandbox/` `config`, `capital`,
//!   `funds`, `status`, `positions`, `orders`, `trades`, `pnl` and
//!   `pnl/history`) for a signed-in session; a request with anything else
//!   (an API key, no sign-in) goes to Flask, which decides on it. With no
//!   Flask it is refused here.
//!
//! - the order limits (`GET` and `PUT /api/v1/safety/limits`), kept in the
//!   workspace's `order_limits.sqlite` and changed only with the PIN. The
//!   Practice account's day of loss is checked on every tick it holds and
//!   with the square-off.
//!
//! - AI's Live permission (`GET`, `PUT` and `DELETE
//!   /api/v1/safety/ai-permission`), kept in the same file, given only with
//!   the PIN and ended by the kill switch.
//!
//! - the stops for groups of Practice positions (`/api/v1/group-stops`),
//!   kept in the same file and watched with the day's loss.
//!
//! - what closes a Practice position by itself, a stop, a target or a time
//!   (`/api/v1/position-exits`), kept and watched the same way.
//!
//! - the user's strategies (`/api/v1/strategy-files`), kept in the
//!   workspace's `strategies.db`. Saving one never starts it.
//!
//! Every other route (GTT, forever and super orders, triggers, baskets, the
//! Live order and position reads, Practice's server-side exits, policy,
//! reset and restore) stays with Flask.
//!
//! The engine's services, bound here:
//!
//! - sessions: [`JwtVerifier`] with the workspace's `jwt_secret` and its
//!   account files ([`WorkspaceLedger`]);
//! - the clock: [`SystemClock`];
//! - the calendar: [`LoadedMarket`], kept loaded with the host's holiday list
//!   ([`calendar`]);
//! - each contract's lot size and freeze: [`LoadedListings`], kept loaded
//!   with Upstox's daily files ([`contracts`]);
//! - the margin a broker blocks for a contract Practice sells first:
//!   [`AnyMargins`], its own calculator ([`margins`]);
//! - the closing prices expired Practice contracts settle at:
//!   [`UpstoxCloses`], Upstox's public daily candles ([`closes`]), looked for every
//!   [`SETTLE_EVERY`] while something has expired;
//! - ticks: the host's own price hubs ([`ticks`]), with a square-off check
//!   every [`SQUARE_OFF_EVERY`];
//! - the decision model: [`NoteModel`] on the Unsloth Studio the desk
//!   connected ([`studio`]). Until the desk hands one over, and whenever it
//!   is not ready, a new AI entry is refused ("Decision model is down") while
//!   a Practice exit goes on;
//! - Live account reads: [`LiveReads`], over the accounts signed in here;
//! - the screen mode switch keeps its refusing default.
//!
//! The Practice book is the saved account Flask keeps
//! (`sandbox/state.sqlite`), so an order placed here is on every screen, a
//! restart keeps it, and what Flask still does to the account (an exit, a
//! reset) is seen here. Flask is told so ([`crate::child::SHARED_ENV`]) and
//! takes the account's lock around each of its changes, as the engine does.

pub mod audit;
pub mod calendar;
pub mod closes;
pub mod contracts;
pub mod day_limits;
pub mod emergency;
pub mod margins;
pub mod model_files;
pub mod studio;
pub mod ticks;
mod zip;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bytes::Bytes;
use flinttrade_brokers::delta::DeltaAccount;
use flinttrade_brokers::dhan::DhanAccount;
use flinttrade_brokers::groww::GrowwAccount;
use flinttrade_brokers::indmoney::IndMoneyAccount;
use flinttrade_brokers::kotakneo::KotakNeoAccount;
use flinttrade_brokers::tradesmart::TradeSmartAccount;
use flinttrade_brokers::upstox::live_configuration;
use flinttrade_brokers::zerodha::ZerodhaAccount;
use flinttrade_core::brokers::Broker;
use flinttrade_core::practice::PracticeConfig;
use flinttrade_engine::decision::NoteModel;
use flinttrade_engine::jwt::{JwtVerifier, WorkspaceSecret};
use flinttrade_engine::ledger::WorkspaceLedger;
use flinttrade_engine::live_orders::LiveOrders;
use flinttrade_engine::market::{Exchange, LoadedMarket, SystemClock};
use flinttrade_engine::mode_switch::{LIVE_PATH, MODE_PATH, screen_switch_refusal};
use flinttrade_engine::pin::WorkspacePin;
use flinttrade_engine::practice::read_of;
use flinttrade_engine::strategies;
use flinttrade_engine::{Engine, Services};
use flinttrade_store::live_attempts;
use flinttrade_store::order_limits;
use flinttrade_store::practice::{self, practice_path};
use flinttrade_store::strategies::DB_NAME as STRATEGIES_DB;
use flinttrade_store::{AuditChain, EmergencyJournal};
use http::{HeaderName, HeaderValue, Method, Request, Response, StatusCode};
use http_body_util::{BodyExt as _, LengthLimitError, Limited};
use hyper::body::Incoming;
use tokio::runtime::Handle;
use tokio::sync::Notify;

use self::audit::{AuditedOrders, ChainAudit, keep_one, loss_close};
use self::closes::UpstoxCloses;
use self::contracts::{ContractFiles, WholeFile};
use self::day_limits::HostDayLimits;
use self::emergency::{EveryAccount, FlaskEmergency};
use self::margins::{AnyMargins, UpstoxMargins};
use self::studio::StudioModel;
use self::ticks::HubTicks;
use crate::brokers::Accounts;
use crate::brokers::brackets::{self, Brackets};
use crate::brokers::kept::{self, KeptExits};
use crate::brokers::live::LiveReads;
use crate::brokers::loss_exit::LossExits;
use crate::brokers::loss_watch::{self, LiveDesk, LossWatch};
use crate::brokers::names::Names;
use crate::brokers::news::{self, OrderListener};
use crate::brokers::orders::{Doors, LIVE_ORDERS_OPEN, LiveWriter, WRITE_LIMIT};
use crate::brokers::seen::{self, Seen};
use crate::brokers::trades::{self, TradeKeeper};
use crate::clock_check::HostClockCheck;
use crate::crypto::{self, Perpetuals};
use crate::nse_days::DailyRoutes;
use crate::nse_lists::NseLists;
use crate::previous_close::PreviousCloses;
use crate::price_alerts::PriceAlerts;
use crate::prices::PriceService;
use crate::prices::hub::{Clock, SystemClock as HostClock};
use crate::proxy::{self, Body, Upstream};
use crate::strategy_tests::StrategyTests;
use crate::updates::NoticeHolds;
use flinttrade_update::notices::SafetyNotices;

/// The switch: `0`, `false`, `no` or `off` leaves the order routes to Flask;
/// `1`, `true`, `yes` or `on` serves them here.
pub const SWITCH_ENV: &str = "FLINTTRADE_RUST_ORDER_ROUTES";

/// The largest request body an order route reads.
pub const MOST_BODY_BYTES: usize = 1 << 20;

/// How often the Practice MIS square-off is checked.
pub const SQUARE_OFF_EVERY: Duration = Duration::from_secs(30);

/// How often Practice contracts past their expiry day are looked for.
pub const SETTLE_EVERY: Duration = Duration::from_secs(60);

/// The engine and what it hands on to Flask.
pub struct EngineRoutes {
    engine: Arc<Engine>,
    upstream: Upstream,
    studio: Arc<StudioModel>,
    verifier: Arc<JwtVerifier>,
}

impl std::fmt::Debug for EngineRoutes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineRoutes").finish_non_exhaustive()
    }
}

/// Whether the switch's text turns it on.
#[must_use]
pub fn switched_on(value: Option<&str>) -> bool {
    value.is_some_and(|text| {
        matches!(
            text.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

impl EngineRoutes {
    /// Routes `engine`, handing the mode switch on to `upstream`, and the
    /// decision model's connection in `studio` for sessions `verifier`
    /// vouches for.
    #[must_use]
    pub fn new(
        engine: Arc<Engine>,
        upstream: Upstream,
        studio: Arc<StudioModel>,
        verifier: JwtVerifier,
    ) -> Self {
        Self {
            engine,
            upstream,
            studio,
            verifier: Arc::new(verifier),
        }
    }

    /// The engine.
    #[must_use]
    pub fn engine(&self) -> &Arc<Engine> {
        &self.engine
    }

    /// The decision model's connection.
    #[must_use]
    pub fn decision_model(&self) -> Arc<StudioModel> {
        Arc::clone(&self.studio)
    }

    /// Whether `method` on `path` is the engine's.
    #[must_use]
    pub fn serves(method: &Method, path: &str) -> bool {
        Engine::routes(method, path) || studio::serves(method, path)
    }

    /// Answers one of the engine's routes for a client at `peer`.
    pub async fn handle(&self, request: Request<Incoming>, peer: SocketAddr) -> Response<Body> {
        let method = request.method().clone();
        let path = request.uri().path().to_owned();
        let peer = peer.ip().to_string();
        if method == Method::POST && (path == MODE_PATH || path == LIVE_PATH) {
            let probe = flinttrade_engine::Request::new(
                method,
                &path,
                request.headers().clone(),
                Vec::new(),
                &peer,
            );
            if let Some(refused) = screen_switch_refusal(&probe) {
                return answer(refused);
            }
            return self.upstream.forward(request).await;
        }
        if method == Method::GET
            && read_of(&path).is_some()
            && self.upstream.addr().is_some()
            && !self.signed_in(&request, &path, &peer).await
        {
            return self.upstream.forward(request).await;
        }
        let request = match read(request, &peer).await {
            Ok(request) => request,
            Err(refused) => return *refused,
        };
        let engine = Arc::clone(&self.engine);
        let studio = Arc::clone(&self.studio);
        let verifier = Arc::clone(&self.verifier);
        // The routes block (the kill switch waits on the Python engine, an
        // order on its decision), so they run off the runtime's own threads.
        let run = move || {
            if studio::serves(&request.method, &request.path) {
                studio.answer(verifier.as_ref(), &request)
            } else {
                engine.handle(&request)
            }
        };
        match tokio::task::spawn_blocking(run).await {
            Ok(response) => answer(response),
            Err(_) => proxy::json_error(StatusCode::INTERNAL_SERVER_ERROR, "Internal error"),
        }
    }
}

impl EngineRoutes {
    /// Whether `request` carries a signed-in session.
    async fn signed_in(&self, request: &Request<Incoming>, path: &str, peer: &str) -> bool {
        let probe = flinttrade_engine::Request::new(
            Method::GET,
            path,
            request.headers().clone(),
            Vec::new(),
            peer,
        );
        let verifier = Arc::clone(&self.verifier);
        tokio::task::spawn_blocking(move || {
            flinttrade_engine::session::session(verifier.as_ref(), &probe)
                .is_some_and(|session| session.is_full_session())
        })
        .await
        .unwrap_or_default()
    }
}

/// Reads a whole request for the engine, or the refusal of its body.
pub(crate) async fn read(
    request: Request<Incoming>,
    peer: &str,
) -> Result<flinttrade_engine::Request, Box<Response<Body>>> {
    let (parts, body) = request.into_parts();
    let refused = |status, message| Err(Box::new(proxy::json_error(status, message)));
    let path = parts.uri.path();
    let most = if strategies::is_ours(path) || StrategyTests::serves(path) {
        strategies::MOST_BODY_BYTES
    } else {
        MOST_BODY_BYTES
    };
    let body = match Limited::new(body, most).collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(error) if error.downcast_ref::<LengthLimitError>().is_some() => {
            return refused(StatusCode::PAYLOAD_TOO_LARGE, "Request body too large");
        }
        Err(_) => return refused(StatusCode::BAD_REQUEST, "Request body unreadable"),
    };
    Ok(flinttrade_engine::Request::new(
        parts.method,
        parts.uri.path(),
        parts.headers,
        body.to_vec(),
        peer,
    ))
}

/// The engine's answer as an HTTP response: JSON, never cached.
#[must_use]
pub fn answer(response: flinttrade_engine::Response) -> Response<Body> {
    let mut text = response.body.to_string();
    text.push('\n');
    let mut out = Response::new(proxy::full(Bytes::from(text)));
    *out.status_mut() = response.status;
    let headers = out.headers_mut();
    headers.insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers.insert(
        http::header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    for (name, value) in response.headers {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(&value),
        ) {
            headers.insert(name, value);
        }
    }
    out
}

/// What the engine is built on.
pub struct Wiring {
    /// How this computer's clock stands beside the true time.
    pub clock_check: Arc<HostClockCheck>,
    /// The safety notices, which may hold new Live orders at a broker.
    pub notices: SafetyNotices,
    /// The workspace the session secret, the account files, the emergency
    /// journal and the audit log are in.
    pub workspace: std::path::PathBuf,
    /// Flask's private loopback address; `None` when there is no Flask.
    pub flask: Option<SocketAddr>,
    /// The host's price service, for ticks.
    pub prices: Arc<PriceService>,
    /// The exchanges' holidays, which the host keeps loaded.
    pub holidays: Arc<crate::holidays::Holidays>,
    /// Where the broker's contract files are read from
    /// ([`contracts::UPSTOX_FILES`]).
    pub contract_files: String,
    /// Where Zerodha's contract file is read from
    /// ([`contracts::KITE_INSTRUMENTS`]).
    pub kite_instruments: String,
    /// Where TradeSmart's symbol files are read from
    /// ([`contracts::TRADESMART_FILES`]).
    pub tradesmart_files: String,
    /// Where Dhan's contract file is read from
    /// ([`contracts::DHAN_INSTRUMENTS`]).
    pub dhan_instruments: String,
    /// Where Groww's contract file is read from
    /// ([`contracts::GROWW_INSTRUMENTS`]).
    pub groww_instruments: String,
    /// Where INDmoney's contract files are asked for
    /// ([`contracts::INDMONEY_INSTRUMENTS`]).
    pub indmoney_instruments: String,
    /// Where the F&O ban list is read from ([`contracts::NSE_BAN_LIST`]).
    pub ban_list: String,
    /// The crypto exchange's perpetuals, for Practice.
    pub crypto: Perpetuals,
    /// The prices the user waits for, looked at beside Practice's.
    pub alerts: PriceAlerts,
    /// The broker's margin calculator ([`margins::UPSTOX_MARGIN`]).
    pub margins: String,
    /// The broker's full quote ([`day_limits::UPSTOX_QUOTES`]).
    pub quotes: String,
    /// NSE's daily lists on shares, kept loaded by whoever made them.
    pub nse_lists: Arc<NseLists>,
    /// The broker's daily candles ([`closes::UPSTOX_CANDLES`]).
    pub candles: String,
    /// The exchanges' daily files, whose final level comes before that close.
    pub daily: Option<DailyRoutes>,
    /// How often Practice contracts past their expiry day are looked for
    /// ([`SETTLE_EVERY`]).
    pub settle_every: Duration,
    /// The broker accounts signed in here, for the checks on a Live order;
    /// `None` where Flask keeps them, and then no Live order passes.
    pub accounts: Option<Arc<Accounts>>,
}

pub(crate) fn verifier(root: &Path) -> JwtVerifier {
    JwtVerifier::new(
        Box::new(WorkspaceSecret::new(root)),
        Box::new(WorkspaceLedger::new(root)),
    )
}

/// What [`services`] makes: the engine's services, and the tick feed, its
/// prices, the market and the contract listings of each broker
/// they share with the host's tasks.
pub type Wired = (
    Services,
    Arc<HubTicks>,
    tokio::sync::mpsc::UnboundedReceiver<flinttrade_feed::model::Quote>,
    Arc<LoadedMarket>,
    Names,
);

/// Holds every Live account to its daily loss limit, every
/// [`loss_watch::EVERY`], for as long as the app runs.
async fn watch_losses(desk: LiveDesk) {
    let desk = Arc::new(desk);
    let watch = Arc::new(Mutex::new(LossWatch::default()));
    let started = Instant::now();
    let mut every = tokio::time::interval(loss_watch::EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        let (desk, watch) = (Arc::clone(&desk), Arc::clone(&watch));
        let round = move || {
            let mut watch = watch.lock().unwrap_or_else(PoisonError::into_inner);
            watch.round(&*desk, started.elapsed())
        };
        // A round that panicked must not end the watch.
        let _ = tokio::task::spawn_blocking(round).await;
    }
}

/// Compares each account with what it last held, and keeps what it holds.
async fn watch_seen(seen: Seen) {
    let seen = Arc::new(seen);
    let mut every = tokio::time::interval(seen::EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        let seen = Arc::clone(&seen);
        // A round that panicked must not end the watch.
        let _ = tokio::task::spawn_blocking(move || seen.round()).await;
    }
}

/// Keeps what was traded at the brokers for the journal, for as long as the
/// app runs.
async fn keep_trades(keeper: TradeKeeper) {
    let keeper = Arc::new(Mutex::new(keeper));
    let started = Instant::now();
    let mut every = tokio::time::interval(trades::EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        every.tick().await;
        let keeper = Arc::clone(&keeper);
        let round = move || {
            let mut keeper = keeper.lock().unwrap_or_else(PoisonError::into_inner);
            keeper.round(started.elapsed())
        };
        // A round that panicked must not end the keeper.
        let _ = tokio::task::spawn_blocking(round).await;
    }
}

/// Waits for the next round: `every`'s, or an earlier one.
async fn due(every: &mut tokio::time::Interval, early: &Notify) {
    tokio::select! {
        _ = every.tick() => {}
        () = early.notified() => every.reset(),
    }
}

/// Sends the brackets' exits as their entries fill.
async fn watch_brackets<T: LiveOrders + 'static>(brackets: Arc<Brackets<T>>, early: Arc<Notify>) {
    let started = Instant::now();
    let mut every = tokio::time::interval(brackets::EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        due(&mut every, &early).await;
        let brackets = Arc::clone(&brackets);
        // A round that panicked must not end the watch.
        let _ = tokio::task::spawn_blocking(move || brackets.round(started.elapsed())).await;
    }
}

/// Holds what brokers keep to the positions that are open.
async fn watch_kept<T: LiveOrders + 'static>(exits: Arc<KeptExits<T>>, early: Arc<Notify>) {
    let started = Instant::now();
    let mut every = tokio::time::interval(kept::EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        due(&mut every, &early).await;
        let exits = Arc::clone(&exits);
        // A round that panicked must not end the watch.
        let _ = tokio::task::spawn_blocking(move || exits.round(started.elapsed())).await;
    }
}

/// The engine's services on `wiring`, with `studio` as the decision model,
/// and the tick feed, market and contract listings they share with the
/// host's tasks.
///
/// # Errors
///
/// When the margin calculator's secure connection cannot be set up.
pub fn services(
    wiring: &Wiring,
    runtime: Handle,
    studio: Arc<StudioModel>,
) -> anyhow::Result<Wired> {
    let root: &Path = &wiring.workspace;
    let market = Arc::new(LoadedMarket::new());
    let names = match &wiring.accounts {
        Some(accounts) => accounts.names().clone(),
        None => Names::default(),
    };
    let (ticks, quotes) = HubTicks::new(Arc::clone(&wiring.prices));
    let mut services = Services::new(Box::new(SystemClock::new()));
    services.verifier = Box::new(verifier(root));
    services.clock_check = Box::new(Arc::clone(&wiring.clock_check));
    services.makers_hold = Box::new(NoticeHolds(wiring.notices.clone()));
    services.decision = Box::new(NoteModel::new(studio));
    services.market = Box::new(Arc::clone(&market));
    services.feed = Box::new(Arc::clone(&ticks));
    services.contracts = Box::new(Arc::clone(&names.upstox));
    let flask = wiring
        .flask
        .map(|flask| FlaskEmergency::new(flask, runtime.clone()));
    if let Some(flask) = &flask {
        services.emergency = Box::new(flask.clone());
    }
    let mut signed_in = None;
    if let Some(accounts) = &wiring.accounts {
        let mut reads = LiveReads::new(
            Arc::clone(accounts),
            names.clone(),
            Arc::clone(&market),
            Arc::new(HostClock),
            runtime.clone(),
        );
        if let Some(daily) = wiring.daily.clone() {
            let closes = PreviousCloses::new(daily, Arc::clone(&market), Arc::new(HostClock));
            reads = reads.with_closes(Arc::new(closes));
        }
        let reads = Arc::new(reads);
        signed_in = Some(Arc::clone(&reads));
        if flask.is_none() {
            // Flask keeps a journal of its own.
            runtime.spawn(keep_trades(TradeKeeper::new(Arc::clone(&reads), root)));
            services.emergency = Box::new(EveryAccount::new(None, Arc::clone(&reads), None));
        }
        if LIVE_ORDERS_OPEN {
            let writer = LiveWriter::new(
                Arc::clone(&reads),
                Doors {
                    upstox: live_configuration(WRITE_LIMIT)?,
                    zerodha: ZerodhaAccount::default().within(WRITE_LIMIT),
                    tradesmart: TradeSmartAccount::default().within(WRITE_LIMIT),
                    delta: DeltaAccount::live()?.within(WRITE_LIMIT)?,
                    dhan: DhanAccount::live()?.within(WRITE_LIMIT)?,
                    groww: GrowwAccount::live()?.within(WRITE_LIMIT)?,
                    indmoney: IndMoneyAccount::live()?.within(WRITE_LIMIT)?,
                    kotakneo: KotakNeoAccount::live()?.within(WRITE_LIMIT)?,
                },
                EmergencyJournal::new(root),
                &root.join(live_attempts::DB_NAME),
            )?;
            let writer = Arc::new(writer);
            let chain = |workspace: PathBuf| move || AuditChain::for_workspace(&workspace);
            let orders = AuditedOrders::new(
                Arc::clone(&writer),
                chain(root.to_path_buf()),
                &root.join(live_attempts::DB_NAME),
            );
            let brackets = Arc::new(Brackets::new(
                orders,
                Arc::clone(&reads),
                EmergencyJournal::new(root),
                root.join(live_attempts::DB_NAME),
            ));
            let early = [Arc::new(Notify::new()), Arc::new(Notify::new())];
            let [to_brackets, to_kept] = early.clone();
            runtime.spawn(watch_brackets(Arc::clone(&brackets), to_brackets));
            let loss_exits = Arc::new(LossExits::new(
                Arc::clone(&reads),
                root.join(live_attempts::DB_NAME),
            ));
            let kept = Arc::new(KeptExits::new(
                brackets,
                Arc::clone(&reads),
                EmergencyJournal::new(root),
                root.join(live_attempts::DB_NAME),
                Arc::clone(&loss_exits),
            ));
            runtime.spawn(watch_kept(Arc::clone(&kept), to_kept));
            runtime.spawn(news::run(
                OrderListener::new(Arc::clone(&reads)),
                Arc::clone(&kept),
                move || early.iter().for_each(|round| round.notify_one()),
            ));
            services.live_orders = Box::new(kept);
            services.emergency = Box::new(EveryAccount::new(
                flask,
                Arc::clone(&reads),
                Some(Arc::clone(&writer)),
            ));
            let log = chain(root.to_path_buf());
            runtime.spawn(watch_losses(LiveDesk::new(
                Arc::clone(&reads),
                writer,
                root,
                loss_exits,
                Box::new(move |selector, pnl, limit, result| {
                    keep_one(&log, loss_close(selector, pnl, limit, result));
                }),
            )));
        }
        runtime.spawn(watch_seen(Seen::new(Arc::clone(&reads), root)));
        services.live = Box::new(reads);
    }
    let upstox = UpstoxMargins::new(Arc::clone(&wiring.prices), &wiring.margins, runtime.clone())?;
    services.margins = Box::new(AnyMargins::new(upstox, signed_in));
    services.crypto = Box::new(wiring.crypto.clone());
    services.day_limits = Box::new(HostDayLimits::new(
        Arc::clone(&wiring.prices),
        Arc::clone(&wiring.nse_lists),
        &wiring.quotes,
        runtime.clone(),
    )?);
    services.closes = Box::new(UpstoxCloses::new(
        wiring.daily.clone(),
        &wiring.candles,
        runtime.clone(),
    )?);
    services.audit = Box::new(ChainAudit::new(root));
    services.journal = Some(EmergencyJournal::new(root));
    let account = practice_path(root);
    if wiring.flask.is_none()
        && let Err(error) = practice::make(&account, HostClock.now())
    {
        // Its routes then say that it is not available.
        eprintln!("flinttrade-host: the Practice account could not be made: {error}");
    }
    services.practice = Some(account);
    services.limits = Some(root.join(order_limits::DB_NAME));
    services.strategies = Some(root.join(STRATEGIES_DB));
    services.pin = Box::new(WorkspacePin::new(root));
    Ok((services, ticks, quotes, market, names))
}

/// Builds the engine on `wiring` and starts what keeps it fed: the holiday
/// lists, the contract files, the tick delivery, the decision model's
/// warm-up, the Practice account's price subscriptions and the square-off
/// check. Call it on the runtime that serves the host.
///
/// # Errors
///
/// When the Practice book cannot be made on the default configuration, or
/// a secure connection (the decision model's, the contract files') cannot be set up.
pub fn start(wiring: &Wiring, upstream: Upstream) -> anyhow::Result<EngineRoutes> {
    let runtime = Handle::current();
    let studio = Arc::new(StudioModel::new(runtime.clone())?);
    let (services, ticks, quotes, market, names) = services(wiring, runtime, Arc::clone(&studio))?;
    tokio::spawn(Arc::clone(&studio).keep_ready());
    let engine = Arc::new(
        Engine::new(services, PracticeConfig::default())
            .map_err(|refusal| anyhow::anyhow!("the Practice book was refused: {refusal:?}"))?,
    );
    let clock: Arc<dyn Clock> = Arc::new(HostClock);
    tokio::spawn(calendar::keep_loaded(
        Arc::clone(&wiring.holidays),
        market,
        Arc::clone(&clock),
    ));
    let files = ContractFiles::new(&wiring.contract_files)?;
    for exchange in Exchange::FILES {
        tokio::spawn(contracts::keep_loaded(
            files.clone(),
            exchange,
            Arc::clone(&names.upstox),
            Arc::clone(&clock),
        ));
    }
    for exchange in Exchange::SHARES {
        tokio::spawn(contracts::keep_intraday_loaded(
            files.clone(),
            exchange,
            Arc::clone(&names.upstox),
            Arc::clone(&clock),
        ));
    }
    tokio::spawn(contracts::keep_funded_loaded(
        files.clone(),
        Arc::clone(&names.upstox),
        Arc::clone(&clock),
    ));
    if let Some(accounts) = &wiring.accounts {
        for exchange in Exchange::SHARES {
            let accounts = Arc::clone(accounts);
            tokio::spawn(contracts::keep_tradesmart_loaded(
                files.clone(),
                wiring.tradesmart_files.clone(),
                exchange,
                Arc::clone(&names.tradesmart),
                Arc::clone(&clock),
                move || {
                    let accounts = Arc::clone(&accounts);
                    async move { accounts.any_at(Broker::TradeSmart).await }
                },
            ));
        }
        let signed_in = Arc::clone(accounts);
        tokio::spawn(contracts::keep_indmoney_loaded(
            files.clone(),
            wiring.indmoney_instruments.clone(),
            names.indmoney,
            Arc::clone(&clock),
            move || {
                let accounts = Arc::clone(&signed_in);
                async move { accounts.session_at(Broker::IndMoney).await }
            },
        ));
        let signed_in = Arc::clone(accounts);
        tokio::spawn(contracts::keep_kotakneo_loaded(
            files.clone(),
            KotakNeoAccount::live()?,
            names.kotakneo,
            Arc::clone(&clock),
            move || {
                let accounts = Arc::clone(&signed_in);
                async move { accounts.session_at(Broker::KotakNeo).await }
            },
        ));
        for (broker, file, names) in [
            (
                Broker::Zerodha,
                WholeFile::zerodha(&wiring.kite_instruments),
                names.zerodha,
            ),
            (
                Broker::Dhan,
                WholeFile::dhan(&wiring.dhan_instruments),
                names.dhan,
            ),
            (
                Broker::Groww,
                WholeFile::groww(&wiring.groww_instruments),
                names.groww,
            ),
        ] {
            let accounts = Arc::clone(accounts);
            tokio::spawn(contracts::keep_whole_loaded(
                files.clone(),
                file,
                names,
                Arc::clone(&clock),
                move || {
                    let accounts = Arc::clone(&accounts);
                    async move { accounts.any_at(broker).await }
                },
            ));
        }
    }
    tokio::spawn(contracts::keep_ban_loaded(
        files,
        wiring.ban_list.clone(),
        Arc::clone(&names.upstox),
        Arc::clone(&clock),
    ));
    tokio::spawn(
        wiring
            .alerts
            .clone()
            .keep(Arc::clone(&ticks), wiring.crypto.clone()),
    );
    {
        let engine = Arc::clone(&engine);
        let alerts = wiring.alerts.clone();
        std::thread::Builder::new()
            .name("flinttrade-engine-ticks".to_owned())
            .spawn(move || ticks::deliver(&engine, &alerts, &ticks, clock.as_ref(), quotes))?;
    }
    tokio::spawn(crypto::keep(Arc::clone(&engine), wiring.crypto.clone()));
    {
        let prices = Arc::clone(&wiring.prices);
        let engine = Arc::clone(&engine);
        tokio::spawn(async move {
            let mut every = tokio::time::interval(SQUARE_OFF_EVERY);
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                every.tick().await;
                prices.open_kept().await;
                let engine = Arc::clone(&engine);
                let check = move || {
                    engine.watch_practice();
                    let _ = engine.practice_loss_check();
                    engine.practice_square_off()
                };
                let _ = tokio::task::spawn_blocking(check).await;
            }
        });
    }
    {
        let engine = Arc::clone(&engine);
        let prices = Arc::clone(&wiring.prices);
        let mut every = tokio::time::interval(wiring.settle_every);
        tokio::spawn(async move {
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                every.tick().await;
                prices.open_kept().await;
                let engine = Arc::clone(&engine);
                let settle = move || engine.settle_practice_expiry();
                let _ = tokio::task::spawn_blocking(settle).await;
            }
        });
    }
    Ok(EngineRoutes::new(
        engine,
        upstream,
        studio,
        verifier(&wiring.workspace),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_is_off_unless_plainly_on() {
        for on in ["1", "true", "TRUE", " yes ", "on"] {
            assert!(switched_on(Some(on)), "{on}");
        }
        for off in [
            None,
            Some(""),
            Some("0"),
            Some("false"),
            Some("off"),
            Some("2"),
            Some("enable"),
        ] {
            assert!(!switched_on(off), "{off:?}");
        }
    }
}
