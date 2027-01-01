//! `flinttrade-engine`: the engine's order, mode, kill-switch and Practice
//! routes in Rust.
//!
//! The Rust host serves these routes from here on Linux and macOS, with the
//! services in [`jwt`] and [`market`] and its own tick feed, emergency
//! hand-off and audit bound. `FLINTTRADE_RUST_ORDER_ROUTES=false` leaves them
//! to the Python engine, as does Windows, where Python still holds the
//! workspace.
//! Each route answers one [`Request`] with one [`Response`] and no socket,
//! so the rules can be tested route by route.
//!
//! What each route does, in order, is the Python route's order, and where a
//! step differs it is stricter (see `docs/ORDER_SAFETY_RUST.md`):
//!
//! - [`mode_switch`]: `POST /v1/auth/mode` and `/v1/auth/live` refuse the
//!   API key and in-process automation before reading anything (row 6).
//! - [`session`]: the mode guard every order route runs first: a header
//!   that disagrees with the signed claim, a missing claim, an unreadable or
//!   unknown claim and the retired Example claim (rows 7 and 9).
//! - [`gtt`]: a GTT body is refused on every submit route (row 26).
//! - [`orders`]: place, routed place, modify, cancel, cancel-all, exit-all,
//!   the smart-route start and the named option strategies. Every submit
//!   route goes through admission (row 8); a risk-increasing Live modify
//!   runs the five layers (row 30); the per-exchange order cap answers
//!   HTTP 429 `order_rule_blocked` with the engine's words (row 99), and
//!   Practice spends its own budget (row 100).
//! - [`bracket`]: one stop-loss or one target, each leg admitted; GTT,
//!   broker-held varieties, both legs and a trailing stop are refused
//!   (row 28). In Practice the engine holds them itself.
//! - [`position_exits`]: the stop, target and time at which one Practice
//!   position, or a part of it, closes by itself.
//! - `roll`: a Practice future or option closed and opened again at a later
//!   expiry, both orders or neither.
//! - [`group_stops`]: one stop for a group of Practice positions.
//! - [`kept`]: a stop, a target or both, left at the broker for days, for a
//!   position that is open; what is kept, and cancelling one.
//! - [`loss_exit`]: the broker's own daily loss exit, asked for or ended.
//! - [`kill`]: latch and reset Layer 5, and close everything (row 74).
//! - [`decision`]: the decision model: what is asked about an order's note
//!   and what each answer means (row 36). It is asked with the state let go
//!   ([`Held::unlocked`]), so a slow model never holds up the kill switch.
//! - [`order_limits`]: FlintTrade's own limits, saved, changed only with the
//!   PIN ([`pin`]), checked on new entries in Practice and Live alike, and
//!   the two steps of the day's loss.
//! - [`limits`]: the per-user and per-process request budgets, smart orders
//!   at 2 and 20 a second (row 101).
//! - [`risk_notice`]: whether the user accepted it, before the first Live.
//! - [`signin`]: sign-in, first-run setup, the PIN, the authenticator, the
//!   mode change behind the screen-only guard and signing out, on the account
//!   files the Python engine keeps. The host serves it behind a switch of its
//!   own.
//! - [`strategies`]: the user's saved strategies, every version of each.
//!   Saving one never starts it.
//! - [`practice`]: the Practice book behind the routes. LIMIT and stop
//!   orders rest and fill from live ticks ([`Engine::on_tick`]); the MIS
//!   square-off prices every open MIS position from its latest tick, no
//!   older than 120 seconds ([`Engine::practice_square_off`]).
//! - [`settlement`]: Practice's options and futures after their expiry day
//!   ([`Engine::settle_practice_expiry`]).
//!
//! # Live stays locked
//!
//! A Live request runs its whole admission here: the mode guard, the PIN
//! unlock, the order rules, the quantity admission, the decision model, the
//! five safety layers and the overtrading guard. Then it goes to the sender
//! ([`live_orders`]), and the one the app has answers HTTP 403
//! `live_path_locked` and sends nothing: this crate has no broker write at
//! all. Opening the Live path is a later change, behind the unlock criteria
//! in `docs/ORDER_SAFETY.md`.
//!
//! # Money
//!
//! Prices, P&L and margins are exact [`Decimal`](flinttrade_core::Decimal)s,
//! read from the JSON number's own text; a float never carries money.

pub mod account_pauses;
pub mod ai_permission;
pub mod bracket;
pub mod contracts;
pub mod crypto;
pub mod day_limits;
pub mod decision;
pub mod group_stops;
pub mod gtt;
pub mod http;
pub mod jwt;
pub mod kept;
pub mod kill;
pub mod ledger;
pub mod limits;
pub mod live;
pub mod live_orders;
pub mod loss_exit;
pub mod margins;
pub mod market;
pub mod mode_switch;
pub mod order_limits;
pub mod orders;
pub mod parts;
pub mod pin;
pub mod position_exits;
pub mod practice;
pub mod practice_account;
pub mod risk_notice;
mod roll;
pub mod session;
pub mod settlement;
pub mod signin;
pub mod strategies;
pub mod words;

use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ::http::{Method, StatusCode};
use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::lots::LotLimits;
use flinttrade_core::practice::{IntradaySquareOff, PracticeBook, PracticeConfig, Refusal};
use flinttrade_core::safety::SafetyConfig;
use flinttrade_core::safety::kill::KillSwitch;
use flinttrade_core::safety::overtrading::{OvertradingConfig, OvertradingGuards};
use flinttrade_core::safety::rate::OrderRateLimiter;
use flinttrade_store::{EmergencyJournal, PracticeStore};
use time::Date;

use crate::contracts::{ContractListings, NoListings, priced_by};
pub use crate::http::{InProcess, Request, Response};
use crate::kill::{EmergencyRunner, KillAudit, KillState, NoAudit, NoEmergency};
use crate::limits::{BRACKETS, ORDER_ROUTES, RouteLimiter, SMART_ORDERS};
use crate::live::{DecisionModel, DecisionModelDown, LiveAccounts, NoLiveAccounts};
use crate::live_orders::{LiveLocked, LiveOrders, Turns};
use crate::margins::{BrokerMargins, NoMargins};
use crate::mode_switch::{NoModeSwitch, ScreenModeSwitch};
use crate::order_limits::Remembered;
use crate::parts::InParts;
use crate::pin::{NoPin, PinCheck};
use crate::practice::{PracticeDesk, Ticks};
use crate::session::{NoSessions, TokenVerifier};

/// The engine's clock: IST wall time and monotonic seconds.
pub trait Clock: Send + Sync {
    /// Now, in IST.
    fn now(&self) -> IstDateTime;
    /// Seconds from a fixed origin that never go back, for rate budgets.
    fn monotonic(&self) -> Decimal;
}

/// How this computer's clock stands beside the true time.
pub trait ClockCheck: Send + Sync {
    /// How many seconds the clock is ahead of the true time, below zero when
    /// it is behind; `None` when that is not known.
    fn ahead(&self) -> Option<f64>;
}

impl<T: ClockCheck + ?Sized> ClockCheck for Arc<T> {
    fn ahead(&self) -> Option<f64> {
        (**self).ahead()
    }
}

/// Nothing compares the clock, so how it stands is not known.
#[derive(Debug, Clone, Copy, Default)]
pub struct NotCompared;

impl ClockCheck for NotCompared {
    fn ahead(&self) -> Option<f64> {
        None
    }
}

/// Holds that FlintTrade's makers put on new Live orders, for a version that
/// reads one broker wrongly.
pub trait MakersHold: Send + Sync {
    /// Why new Live orders at `broker` (its code) are on hold, in words for
    /// the user; `None` when they are not.
    fn why(&self, broker: &str) -> Option<String>;
}

/// Nothing is on hold.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoHold;

impl MakersHold for NoHold {
    fn why(&self, _: &str) -> Option<String> {
        None
    }
}

/// The market calendar the Practice routes read.
pub trait Market: Send + Sync {
    /// Whether the session (with its exit window) is open for `symbol` on
    /// `exchange` at `at`.
    fn session_open(&self, exchange: &str, symbol: &str, at: IstDateTime) -> bool;
    /// Whether `exchange` trades on `on`; `None` when the calendar cannot
    /// be read.
    fn trading_day(&self, exchange: &str, on: Date) -> Option<bool>;
}

/// No calendar bound: every session is closed and no day reads as a
/// trading day, so options are refused and the square-off waits.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoMarket;

impl Market for NoMarket {
    fn session_open(&self, _exchange: &str, _symbol: &str, _at: IstDateTime) -> bool {
        false
    }

    fn trading_day(&self, _exchange: &str, _on: Date) -> Option<bool> {
        None
    }
}

/// The broker's live price stream, for resting Practice orders.
pub trait TickFeed: Send + Sync {
    /// Asks for live prices of one contract, named by its exchange and
    /// symbol and, when the desk sent it, FlintTrade's id for its prices
    /// (`NFO:50110`); `false` when that cannot be done, and the resting
    /// order is then cancelled.
    fn subscribe(&self, exchange: &str, symbol: &str, instrument: Option<&str>) -> bool;
}

impl<T: Market + ?Sized> Market for std::sync::Arc<T> {
    fn session_open(&self, exchange: &str, symbol: &str, at: IstDateTime) -> bool {
        (**self).session_open(exchange, symbol, at)
    }

    fn trading_day(&self, exchange: &str, on: Date) -> Option<bool> {
        (**self).trading_day(exchange, on)
    }
}

impl<T: TickFeed + ?Sized> TickFeed for std::sync::Arc<T> {
    fn subscribe(&self, exchange: &str, symbol: &str, instrument: Option<&str>) -> bool {
        (**self).subscribe(exchange, symbol, instrument)
    }
}

/// No feed bound: no resting order can fill, so none is left resting.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoTickFeed;

impl TickFeed for NoTickFeed {
    fn subscribe(&self, _exchange: &str, _symbol: &str, _instrument: Option<&str>) -> bool {
        false
    }
}

/// What the routes ask of the rest of the engine. Each has a default that
/// refuses or reads as unavailable.
pub struct Services {
    /// Verifies session tokens.
    pub verifier: Box<dyn TokenVerifier>,
    /// The clock.
    pub clock: Box<dyn Clock>,
    /// Whether that clock is right.
    pub clock_check: Box<dyn ClockCheck>,
    /// The makers' holds on new Live orders.
    pub makers_hold: Box<dyn MakersHold>,
    /// The mode change behind the screen-only guard.
    pub mode_switch: Box<dyn ScreenModeSwitch>,
    /// The kill switch's emergency writes.
    pub emergency: Box<dyn EmergencyRunner>,
    /// The kill switch's durable audit.
    pub audit: Box<dyn KillAudit>,
    /// The kill switch's durable latch, when the engine has a workspace.
    pub journal: Option<EmergencyJournal>,
    /// The decision model.
    pub decision: Box<dyn DecisionModel>,
    /// Live account reads.
    pub live: Box<dyn LiveAccounts>,
    /// Sends Live orders that passed their checks.
    pub live_orders: Box<dyn LiveOrders>,
    /// Whose turn it is to write to each Live account.
    pub turns: Turns,
    /// The market calendar.
    pub market: Box<dyn Market>,
    /// The live price stream.
    pub feed: Box<dyn TickFeed>,
    /// Each contract's lot size and freeze.
    pub contracts: Box<dyn ContractListings>,
    /// Today's price ranges and surveillance measures.
    pub day_limits: Box<dyn day_limits::DayLimits>,
    /// The broker's margin for a contract sold first, or a future.
    pub margins: Box<dyn BrokerMargins>,
    /// The crypto exchange's perpetual contracts.
    pub crypto: Box<dyn crypto::CryptoPrices>,
    /// The closing prices expired contracts settle at.
    pub closes: Box<dyn settlement::ClosingPrices>,
    /// The saved Practice account. `None` keeps the book in memory.
    pub practice: Option<PathBuf>,
    /// The saved order limits. `None` keeps them in memory.
    pub limits: Option<PathBuf>,
    /// The user's saved strategies. `None` keeps none.
    pub strategies: Option<PathBuf>,
    /// The PIN the order limits change behind.
    pub pin: Box<dyn PinCheck>,
}

impl Services {
    /// Every service at its refusing default, on `clock`.
    #[must_use]
    pub fn new(clock: Box<dyn Clock>) -> Self {
        Self {
            verifier: Box::new(NoSessions),
            clock,
            clock_check: Box::new(NotCompared),
            makers_hold: Box::new(NoHold),
            mode_switch: Box::new(NoModeSwitch),
            emergency: Box::new(NoEmergency),
            audit: Box::new(NoAudit),
            journal: None,
            decision: Box::new(DecisionModelDown),
            live: Box::new(NoLiveAccounts),
            live_orders: Box::new(LiveLocked),
            turns: Turns::default(),
            market: Box::new(NoMarket),
            feed: Box::new(NoTickFeed),
            contracts: Box::new(NoListings),
            day_limits: Box::new(day_limits::NoDayLimits),
            margins: Box::new(NoMargins),
            crypto: Box::new(crypto::NoCryptoPrices),
            closes: Box::new(settlement::NoCloses),
            practice: None,
            limits: None,
            strategies: None,
            pin: Box::new(NoPin),
        }
    }
}

/// Everything the routes change.
#[derive(Debug)]
pub struct State {
    /// Layer 5 and its last emergency report.
    pub kill: KillState,
    /// The order limits, each account's day of loss and its overtrading
    /// guard, as they are saved.
    pub remembered: Remembered,
    /// The safety layers' limits.
    pub safety: SafetyConfig,
    /// The same for AI's orders, which keep a limit the user switched off.
    pub ai_safety: SafetyConfig,
    /// FlintTrade's own limit on an order's size, in lots.
    pub lots: LotLimits,
    /// One overtrading guard per Live account.
    pub live_guards: OvertradingGuards,
    /// The Practice book, its order budget and its ticks.
    pub practice: PracticeDesk,
    /// Request budgets per route family.
    pub order_limiter: RouteLimiter,
    /// The smart-order budget.
    pub smart_limiter: RouteLimiter,
    /// The bracket budget.
    pub bracket_limiter: RouteLimiter,
}

/// The state while a route works on it. A route that waits on something
/// outside the engine lets the state go for that time.
pub struct Held<'a> {
    mutex: &'a Mutex<State>,
    guard: Option<MutexGuard<'a, State>>,
}

impl<'a> Held<'a> {
    /// Takes the state. A poisoned lock is taken as it stands: every change
    /// is made whole before the lock is released.
    fn take(mutex: &'a Mutex<State>) -> Self {
        Self {
            mutex,
            guard: Some(mutex.lock().unwrap_or_else(PoisonError::into_inner)),
        }
    }

    /// Runs `f` with the state let go, so the kill switch, exits and ticks
    /// go on meanwhile. Another route may have changed the state by the time
    /// it is taken again: check again what was read before.
    pub fn unlocked<T>(&mut self, f: impl FnOnce() -> T) -> T {
        self.sending(|_| f())
    }

    /// The same for a Live write: `f` gets the kill switch as it is each time
    /// it asks, the emergency journal of `services` read again.
    fn sending_on<T>(
        &mut self,
        services: &Services,
        selector: &str,
        reduces: bool,
        f: impl FnOnce(&dyn Fn() -> KillSwitch) -> T,
    ) -> T {
        self.sending(|mutex| {
            f(&|| {
                Held::take(mutex)
                    .kill
                    .for_a_write(services.journal.as_ref(), selector, reduces)
            })
        })
    }

    fn sending<T>(&mut self, f: impl FnOnce(&Mutex<State>) -> T) -> T {
        self.guard = None;
        let out = f(self.mutex);
        *self = Self::take(self.mutex);
        out
    }
}

impl Deref for Held<'_> {
    type Target = State;

    fn deref(&self) -> &State {
        self.guard.as_ref().expect("held outside `unlocked`")
    }
}

impl DerefMut for Held<'_> {
    fn deref_mut(&mut self) -> &mut State {
        self.guard.as_mut().expect("held outside `unlocked`")
    }
}

/// The engine's routes and their state.
pub struct Engine {
    services: Services,
    state: Mutex<State>,
}

impl Engine {
    /// An engine with `services` and a new Practice book on `config`.
    ///
    /// # Errors
    ///
    /// The book's [`Refusal`] when `config` is refused.
    pub fn new(services: Services, config: PracticeConfig) -> Result<Self, Refusal> {
        let mut book = PracticeBook::new(config)?;
        book.slippage = practice::MARKET_SLIPPAGE;
        let store = services.practice.as_ref().map(PracticeStore::at);
        let remembered = Remembered::new(services.limits.clone(), safety_limits());
        let engine = Self {
            services,
            state: Mutex::new(State {
                kill: KillState::default(),
                remembered,
                safety: safety_limits(),
                ai_safety: safety_limits(),
                lots: LotLimits::START,
                live_guards: OvertradingGuards::new(OvertradingConfig::default()),
                practice: PracticeDesk {
                    book,
                    store,
                    rate: OrderRateLimiter::new(Vec::<(String, Option<Decimal>)>::new()),
                    ticks: Ticks::new(),
                    crypto_seen: None,
                    in_parts: InParts::default(),
                },
                order_limiter: RouteLimiter::new(ORDER_ROUTES),
                smart_limiter: RouteLimiter::new(SMART_ORDERS),
                bracket_limiter: RouteLimiter::new(BRACKETS),
            }),
        };
        // What can't be read now is tried again before each new entry.
        engine.with_state(|state| {
            let _ = state.open_limits();
            state.follow_kill_switch(engine.services.journal.as_ref());
        });
        Ok(engine)
    }

    /// Runs `f` on the state.
    pub fn with_state<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        f(&mut Held::take(&self.state))
    }

    /// Whether this engine has a route for `path`.
    #[must_use]
    pub fn serves(path: &str) -> bool {
        matches!(
            path,
            mode_switch::MODE_PATH
                | mode_switch::LIVE_PATH
                | kill::KILL_SWITCH_PATH
                | order_limits::LIMITS_PATH
                | account_pauses::PAUSES_PATH
                | ai_permission::PERMISSION_PATH
        ) || path == orders::EXIT_ALL_PATH
            || strategies::route_of(path).is_some()
            || group_stops::route_of(path).is_some()
            || position_exits::route_of(path).is_some()
            || path.starts_with(orders::ORDERS_PREFIX)
    }

    /// Whether this engine answers `method` on `path` itself, rather than
    /// with 404 or 405: the routes a host hands it. Every other order path
    /// (GTT, the forever and super orders, triggers, baskets, the reads)
    /// is not ported and stays with the Python engine.
    #[must_use]
    pub fn routes(method: &Method, path: &str) -> bool {
        if path == kill::KILL_SWITCH_PATH {
            return matches!(*method, Method::GET | Method::POST | Method::DELETE);
        }
        if path == order_limits::LIMITS_PATH {
            return *method == Method::GET || *method == Method::PUT;
        }
        if path == account_pauses::PAUSES_PATH {
            return *method == Method::PUT;
        }
        if path == ai_permission::PERMISSION_PATH {
            return matches!(*method, Method::GET | Method::PUT | Method::DELETE);
        }
        if let Some(route) = strategies::route_of(path) {
            return route.takes(method);
        }
        if let Some(route) = group_stops::route_of(path) {
            return route.takes(method);
        }
        if let Some(route) = position_exits::route_of(path) {
            return route.takes(method);
        }
        if *method == Method::GET {
            return practice::read_of(path).is_some();
        }
        if *method != Method::POST {
            return false;
        }
        if practice_account::serves(method, path) {
            return true;
        }
        if matches!(
            path,
            mode_switch::MODE_PATH | mode_switch::LIVE_PATH | orders::EXIT_ALL_PATH
        ) {
            return true;
        }
        let Some(rest) = path.strip_prefix(orders::ORDERS_PREFIX) else {
            return false;
        };
        match rest {
            "place" | "pair" | "modify" | "cancel" | "cancel-all" | "unclear" | "settle"
            | "bracket" | "brackets" | "kept-exit" | "kept-exits" | "kept-exit-cancel"
            | "loss-exit" | "roll" | "roll-expiries" | "smart-route" | "options-strategy" => true,
            _ => rest.split_once('/').is_some_and(|(broker, action)| {
                !broker.is_empty()
                    && broker
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                    && matches!(action, "place" | "modify" | "cancel")
            }),
        }
    }

    /// Answers one request.
    #[must_use]
    pub fn handle(&self, request: &Request) -> Response {
        let services = &self.services;
        let path = request.path.as_str();
        let method = &request.method;
        if *method == Method::POST
            && matches!(path, mode_switch::MODE_PATH | mode_switch::LIVE_PATH)
        {
            return mode_switch::handle(services.mode_switch.as_ref(), request);
        }
        if path == kill::KILL_SWITCH_PATH {
            let mut state = Held::take(&self.state);
            return match *method {
                Method::GET => kill::read(&mut state, services, request),
                Method::POST => kill::activate(&mut state, services, request),
                Method::DELETE => kill::reset(&mut state, services, request),
                _ => not_allowed(),
            };
        }
        if path == order_limits::LIMITS_PATH {
            return match *method {
                Method::GET => {
                    self.with_state(|state| order_limits::read(state, services, request))
                }
                // The PIN check takes a moment on purpose, so the state is
                // not held for it.
                Method::PUT => order_limits::change(services, request, || {
                    self.with_state(|state| order_limits::save(state, services, request))
                }),
                _ => not_allowed(),
            };
        }
        if path == account_pauses::PAUSES_PATH {
            if *method != Method::PUT {
                return not_allowed();
            }
            return account_pauses::change(services, request, || {
                self.with_state(|state| account_pauses::save(state, services, request))
            });
        }
        if path == ai_permission::PERMISSION_PATH {
            let with = |route: fn(&mut State, &Services, &Request) -> Response| {
                self.with_state(|state| route(state, services, request))
            };
            return match *method {
                Method::GET => with(ai_permission::read),
                // Nor for this one's PIN.
                Method::PUT => ai_permission::give(services, request, |permission, by| {
                    self.with_state(|state| ai_permission::save(state, services, permission, by))
                }),
                Method::DELETE => with(ai_permission::stop),
                _ => not_allowed(),
            };
        }
        if let Some(route) = group_stops::route_of(path) {
            return self.with_state(|state| group_stops::handle(state, services, request, route));
        }
        if let Some(route) = position_exits::route_of(path) {
            return self
                .with_state(|state| position_exits::handle(state, services, request, route));
        }
        if practice_account::serves(method, path) {
            return self.with_state(|state| practice_account::handle(state, services, request));
        }
        if strategies::is_ours(path) {
            // Nothing of an order's: the state is not held for it.
            return strategies::handle(services, request);
        }
        if *method == Method::GET
            && let Some(what) = practice::read_of(path)
        {
            // The account is read from its file, so a read never waits for an
            // order or the kill switch.
            let signed_in = session::session(services.verifier.as_ref(), request)
                .is_some_and(|session| session.is_full_session());
            return if signed_in {
                practice::read(services.practice.as_deref(), what, services.clock.now())
            } else {
                Response::error(StatusCode::UNAUTHORIZED, "Unauthorized")
            };
        }
        if *method != Method::POST {
            return if Self::serves(path) {
                not_allowed()
            } else {
                not_found()
            };
        }
        orders::route(&mut Held::take(&self.state), services, request)
    }

    /// Applies one live tick: keeps it as the contract's latest price and
    /// fills the resting Practice orders it meets. Answers the numbers of the
    /// orders filled. A tick of a contract the account holds also checks its
    /// day of loss.
    pub fn on_tick(&self, exchange: &str, symbol: &str, ltp: Decimal, at: IstDateTime) -> Vec<u64> {
        let market = self.services.market.as_ref();
        self.with_state(|state| {
            let filled = state.practice.on_tick(exchange, symbol, ltp, at);
            if !filled.is_empty() || state.practice.holds(exchange, symbol) {
                let _ = state.watch_practice_loss(market, at);
                let _ = state.watch_kill_switch(market, at);
                state.watch_groups(market, at);
                state.watch_exits(market, at);
                let _ = state.keep_practice_guard(at);
            }
            filled
        })
    }

    /// Keeps an option's `delta`, for the warning about a 1% move.
    pub fn on_delta(&self, exchange: &str, symbol: &str, delta: f64) {
        self.with_state(|state| state.practice.ticks.record_delta(exchange, symbol, delta));
    }

    /// Checks the Practice account's day of loss and the kill switch without
    /// a tick: what either left open for want of a price is tried again.
    #[must_use]
    pub fn practice_loss_check(&self) -> Option<IntradaySquareOff> {
        let now = self.services.clock.now();
        let market = self.services.market.as_ref();
        self.with_state(|state| {
            let _ = state.open_limits();
            state.follow_kill_switch(self.services.journal.as_ref());
            state.practice.sync(now).ok()?;
            let closed = state
                .watch_practice_loss(market, now)
                .or_else(|| state.watch_kill_switch(market, now));
            state.watch_groups(market, now);
            state.watch_exits(market, now);
            let _ = state.keep_practice_guard(now);
            closed
        })
    }

    /// Asks the feed for the live prices of the contract or share `symbol` on
    /// `exchange`, which then arrive as ticks. Answers its id for prices and
    /// the units in one lot; `None` when the day's file does not name it, or
    /// it is not one that can be traded.
    ///
    /// # Errors
    ///
    /// The id, when the feed can't give its prices now.
    pub fn watch_contract(
        &self,
        exchange: &str,
        symbol: &str,
    ) -> Result<Option<(String, u64)>, String> {
        let now = self.services.clock.now();
        let listings = self.services.contracts.as_ref();
        let lot = match listings.terms(exchange, symbol, now) {
            Some(terms) => terms.lot_size,
            None if matches!(exchange, "NSE" | "BSE") => 1,
            None => return Ok(None),
        };
        let Some(instrument) = priced_by(listings, exchange, symbol, None, now) else {
            return Ok(None);
        };
        if self
            .services
            .feed
            .subscribe(exchange, symbol, Some(&instrument))
        {
            Ok(Some((instrument, lot)))
        } else {
            Err(instrument)
        }
    }

    /// The step in rupees that prices of `symbol` on `exchange` move in now;
    /// `None` when the day's file does not say.
    pub fn price_step(&self, exchange: &str, symbol: &str) -> Option<Decimal> {
        let now = self.services.clock.now();
        self.services.contracts.price_step(exchange, symbol, now)
    }

    /// Whether `exchange` trades `symbol` at `at`; `false` while its holidays
    /// are not known.
    pub fn session_open(&self, exchange: &str, symbol: &str, at: IstDateTime) -> bool {
        self.services.market.session_open(exchange, symbol, at)
    }

    /// Whether the decision model would refuse every AI order now: none is
    /// connected, or the one that is can't answer.
    pub fn decision_model_is_down(&self) -> bool {
        self.services.decision.is_down()
    }

    /// Asks the feed again for the prices of every open Practice position and
    /// resting order whose instrument is in the day's file or was kept. A restart ends every
    /// subscription, and a broker sign-in may come later, so the host calls
    /// this from time to time.
    pub fn watch_practice(&self) {
        let now = self.services.clock.now();
        let contracts = self.with_state(|state| state.practice.to_watch(now));
        let listings = self.services.contracts.as_ref();
        for (exchange, symbol, kept) in contracts {
            if let Some(instrument) = priced_by(listings, &exchange, &symbol, kept, now) {
                let _ = self
                    .services
                    .feed
                    .subscribe(&exchange, &symbol, Some(&instrument));
            }
        }
    }

    /// The daily MIS square-off check: every open MIS position on a due
    /// exchange closes at its latest tick when that tick is no older than
    /// 120 seconds; the rest stay open and are tried on the next check.
    #[must_use]
    pub fn practice_square_off(&self) -> IntradaySquareOff {
        let now = self.services.clock.now();
        let market = self.services.market.as_ref();
        self.with_state(|state| {
            let done = state.practice.square_off(market, now);
            let _ = state.keep_practice_guard(now);
            done
        })
    }
}

/// The safety layers' starting limits. A derivative order's size is held by
/// the exchange's freeze and [`LotLimits`], so the per-exchange caps in units
/// are lifted for every exchange but the two share markets. The limits on
/// net delta and vega are lifted too: a warning about what a 1% move could
/// lose takes their place.
fn safety_limits() -> SafetyConfig {
    let mut config = SafetyConfig::default();
    for (exchange, limit) in &mut config.qty_limits {
        if !matches!(exchange.as_str(), "NSE" | "BSE") {
            *limit = i64::MAX;
        }
    }
    config.max_net_delta = f64::INFINITY;
    config.max_net_vega = f64::INFINITY;
    config
}

fn not_found() -> Response {
    Response::error(StatusCode::NOT_FOUND, "Not found")
}

fn not_allowed() -> Response {
    Response::error(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed")
}

/// Rows a route reads by key; a small helper for the order routes.
pub(crate) type Body = serde_json::Map<String, serde_json::Value>;

/// A map from `EXCHANGE:SYMBOL` to the latest tick and when it came.
pub type Marks = BTreeMap<String, (Decimal, IstDateTime)>;
