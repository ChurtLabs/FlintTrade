//! The feed's own thread: which Upstox account to read, a one-time address
//! from the engine for every connection, the WebSocket, the subscriptions,
//! the frames, and when to stop or try again.
//!
//! [`run`] is written against three small traits, so the tests drive it
//! with fakes and no socket: [`EngineSide`] (the engine's reads),
//! [`Transport`] (opening a connection) and [`Pilot`] (the clock, the
//! desk's orders and where the results go).
//!
//! What it does, in order, while the desk is in Practice:
//!
//! 1. Outside the NSE F&O session it keeps what it has and waits for the
//!    next open (in steps of at most [`CLOSED_STEP`]), once reading the
//!    snapshot when it has no prices at all. No reconnect spins overnight.
//! 2. It reads the broker accounts: an Upstox account with a session is
//!    used (the primary first); a signed-out Upstox account stops the feed
//!    with a notice to sign in again; no Upstox account says that prices
//!    come from Upstox for now and looks again every [`ACCOUNTS_STEP`].
//! 3. It reads the instrument keys once a day ([`EngineSide::instruments`]).
//! 4. For every connection it asks the engine for a fresh one-time address
//!    (single use), opens it, subscribes in `ltpc` mode and reads frames.
//! 5. A connection that drops is opened again after a backoff that doubles
//!    from one second to [`MAX_BACKOFF`]. A 401 or 403 from Upstox, or an
//!    account the engine reports signed out, stops reconnecting: Upstox
//!    tokens end early every morning, so retrying would only fail again.
//!    The thread then only reads the accounts every [`ACCOUNTS_STEP`] and
//!    starts again once the account has a new session.
//! 6. [`Control::Stop`] (Practice ended, the desk signed out or locked)
//!    closes the socket and ends the thread.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::time::Duration;

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::session::{Calendar, Instrument as Segment, Venue, is_market_open};
use flinttrade_feed::decode::{Frame, FrameKind, decode_frame};
use flinttrade_feed::price::Ticks;
use flinttrade_feed::subscribe::{Mode, Subscriptions};
use flinttrade_view::engine::FeedInstruments;
use zeroize::Zeroizing;

use super::book::KeyBook;
use crate::instrument::Instrument;

/// The longest wait between two connection attempts.
pub const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// The longest single wait while the market is closed.
pub const CLOSED_STEP: Duration = Duration::from_secs(30 * 60);
/// How often the accounts are read again while no Upstox account is
/// connected.
pub const ACCOUNTS_STEP: Duration = Duration::from_secs(60);
/// How long one read of the socket waits before the thread looks at the
/// desk's orders and the clock.
pub const READ_STEP: Duration = Duration::from_secs(1);
/// How long a closed-market visit waits for the snapshot.
pub const SNAPSHOT_WAIT: Duration = Duration::from_secs(10);

/// Which Upstox account to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// `upstox`.
    pub adapter: String,
    /// The account's id at Upstox.
    pub account: String,
    /// When its session ends, as the engine wrote it: a new sign-in
    /// changes it, which is how the feed knows to try again after Upstox
    /// refused the old one.
    pub session: Option<String>,
}

/// Why the feed is holding off until the Upstox account changes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Halt {
    /// The engine reports the Upstox account signed out.
    SignedOut,
    /// Upstox refused this session.
    Refused(Option<String>),
}

/// What the engine's account reads say about live prices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Accounts {
    /// This Upstox account has a session.
    Upstox(Account),
    /// An Upstox account is there, but signed out or in need of a fresh
    /// sign-in.
    UpstoxSignedOut,
    /// No Upstox account; another broker is connected.
    OtherBrokerOnly,
    /// No broker is connected.
    NoBroker,
}

/// Why an engine read failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineFailure {
    /// The engine stopped taking the desk's session, or stopped answering:
    /// the feed ends; the desk leaves Practice on its own.
    Gone,
    /// The engine refused for this account (signed out at Upstox, the
    /// broker refused, or the router is down). Read the accounts again.
    Unavailable,
    /// The session may not read it (403). The feed ends.
    NotAllowed,
    /// Anything else, worth another try later.
    Failed,
}

/// The engine's reads the feed needs.
pub trait EngineSide: Send {
    /// The broker accounts.
    ///
    /// # Errors
    ///
    /// [`EngineFailure`].
    fn accounts(&mut self) -> Result<Accounts, EngineFailure>;

    /// The instrument keys for NIFTY, its future and its options.
    ///
    /// # Errors
    ///
    /// [`EngineFailure`].
    fn instruments(&mut self, account: &Account) -> Result<FeedInstruments, EngineFailure>;

    /// A one-time `wss://` address. Used once, at once, never logged.
    ///
    /// # Errors
    ///
    /// [`EngineFailure`].
    fn address(&mut self, account: &Account) -> Result<Zeroizing<String>, EngineFailure>;
}

/// Why a connection could not be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenError {
    /// Upstox refused the sign-in (401 or 403).
    Unauthorised,
    /// Nothing answered, the name did not resolve or the handshake failed.
    NoAnswer,
    /// The secure connection failed.
    Secure,
    /// The address is not one the desk opens.
    Refused,
}

/// What one read of a connection gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Incoming {
    /// A binary frame.
    Frame(Vec<u8>),
    /// Nothing within the wait.
    Quiet,
    /// The other end closed.
    Closed,
    /// The connection broke.
    Failed,
}

/// One open connection.
pub trait Connection {
    /// Sends one binary frame.
    ///
    /// # Errors
    ///
    /// The connection broke.
    fn send(&mut self, frame: Vec<u8>) -> io::Result<()>;
    /// Reads, waiting at most `wait`.
    fn next(&mut self, wait: Duration) -> Incoming;
    /// Closes it.
    fn close(&mut self);
}

/// Opens connections.
pub trait Transport: Send {
    /// The connection it opens.
    type Conn: Connection;
    /// Opens `address`.
    ///
    /// # Errors
    ///
    /// [`OpenError`].
    fn open(&mut self, address: &str) -> Result<Self::Conn, OpenError>;
}

/// What the desk tells the feed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    /// The instruments the desk shows now, besides the index and the
    /// future.
    Watch(BTreeSet<Instrument>),
    /// Close and end.
    Stop,
}

/// Why the feed stopped by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The Upstox sign-in ran out. The thread keeps reading the accounts
    /// every [`ACCOUNTS_STEP`], opening nothing, and starts again once the
    /// account has a new session.
    SignInAgain,
    /// The engine session ended or the engine stopped.
    EngineGone,
    /// The engine session may not read broker accounts.
    NotAllowed,
}

/// Where the feed stands, as the desk shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Opening a connection.
    Connecting,
    /// Connected and subscribed.
    Streaming,
    /// Waiting before trying again.
    Retrying,
    /// The market is closed; waiting for the next session.
    Closed,
    /// No Upstox account is connected; another broker is.
    OtherBrokerOnly,
    /// No broker is connected.
    NoBroker,
}

/// What the feed tells the desk.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Where it stands.
    Stage(Stage),
    /// The instrument keys, read for the day.
    Book(KeyBook),
    /// A decoded frame, with when it arrived.
    Frame(Frame, IstDateTime),
    /// It ended by itself.
    Ended(Ended),
}

/// What a wait was cut short by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wake {
    /// The wait ran out.
    Timeout,
    /// An order from the desk.
    Control(Control),
    /// The desk is gone.
    Gone,
}

/// The clock, the desk's orders and where results go.
pub trait Pilot {
    /// Now, IST.
    fn now(&self) -> IstDateTime;
    /// Waits up to `wait` for an order from the desk.
    fn wait(&mut self, wait: Duration) -> Wake;
    /// An order from the desk, if one is waiting.
    fn poll(&mut self) -> Option<Control>;
    /// Tells the desk.
    fn emit(&mut self, event: Event);
}

/// Whether the NSE F&O session is open at `at`.
#[must_use]
pub fn session_open(at: IstDateTime) -> bool {
    is_market_open(&Calendar::default(), Venue::Nfo, at, &Segment::SEGMENT)
}

/// How long to wait from `at` before looking again while the market is
/// closed: until the next open, at most [`CLOSED_STEP`], at least a minute.
#[must_use]
pub fn closed_wait(at: IstDateTime) -> Duration {
    let next = Calendar::default().next_open(Venue::Nfo, at, &Segment::SEGMENT);
    let wait = next.map_or(CLOSED_STEP, |opens| {
        let seconds = (opens.as_offset() - at.as_offset()).whole_seconds();
        Duration::from_secs(u64::try_from(seconds).unwrap_or(0))
    });
    wait.clamp(Duration::from_secs(60), CLOSED_STEP)
}

/// The next backoff after `previous`: one second, then doubling to
/// [`MAX_BACKOFF`].
#[must_use]
pub fn next_backoff(previous: Option<Duration>) -> Duration {
    previous.map_or(Duration::from_secs(1), |p| (p * 2).min(MAX_BACKOFF))
}

/// The feed's state across connections.
struct Feed<E, T> {
    engine: E,
    transport: T,
    watch: BTreeSet<Instrument>,
    book: Option<(KeyBook, time::Date)>,
    ticks: Ticks,
    backoff: Option<Duration>,
    have_prices: bool,
    halt: Option<Halt>,
    /// Whether this closed spell has had its one visit for the snapshot.
    closed_visit: bool,
    guid: u64,
}

/// How a connection ended.
enum After {
    /// Stop the thread.
    Stop,
    /// Ended by itself; the thread ends.
    Ended(Ended),
    /// Try again after a backoff.
    Retry,
    /// The market closed, or the snapshot was read while closed.
    Closed,
    /// Look again at once (a wait has already happened).
    Again,
}

/// Runs the feed until [`Control::Stop`], the desk going away, or an
/// [`Ended`] reason.
pub fn run<E: EngineSide, T: Transport, P: Pilot>(
    engine: E,
    transport: T,
    watch: BTreeSet<Instrument>,
    pilot: &mut P,
) {
    let mut feed = Feed {
        engine,
        transport,
        watch,
        book: None,
        ticks: Ticks::nse_fno(),
        backoff: None,
        have_prices: false,
        halt: None,
        closed_visit: false,
        guid: 0,
    };
    loop {
        if feed.take_orders(pilot) == Some(true) {
            return;
        }
        let open = session_open(pilot.now());
        if open {
            feed.closed_visit = false;
        }
        if !open && (feed.have_prices || feed.closed_visit) {
            pilot.emit(Event::Stage(Stage::Closed));
            if feed.wait(pilot, closed_wait(pilot.now())) {
                return;
            }
            continue;
        }
        let account = match feed.engine.accounts() {
            Ok(Accounts::Upstox(account))
                if feed.halt != Some(Halt::Refused(account.session.clone())) =>
            {
                feed.halt = None;
                account
            }
            Ok(Accounts::Upstox(_)) => {
                if feed.wait(pilot, ACCOUNTS_STEP) {
                    return;
                }
                continue;
            }
            Ok(Accounts::UpstoxSignedOut) => {
                if feed.halt.is_none() {
                    pilot.emit(Event::Ended(Ended::SignInAgain));
                }
                feed.halt = Some(Halt::SignedOut);
                if feed.wait(pilot, ACCOUNTS_STEP) {
                    return;
                }
                continue;
            }
            Ok(other) => {
                feed.halt = None;
                pilot.emit(Event::Stage(if other == Accounts::OtherBrokerOnly {
                    Stage::OtherBrokerOnly
                } else {
                    Stage::NoBroker
                }));
                if feed.wait(pilot, ACCOUNTS_STEP) {
                    return;
                }
                continue;
            }
            Err(failure) => match feed.failed(failure, pilot) {
                Some(after) => match after {
                    After::Stop => return,
                    After::Ended(why) => return pilot.emit(Event::Ended(why)),
                    After::Retry | After::Closed | After::Again => continue,
                },
                None => continue,
            },
        };
        if !open {
            // One visit for the snapshot per closed spell, whatever it gives.
            feed.closed_visit = true;
        }
        match feed.connect(&account, open, pilot) {
            After::Stop => return,
            After::Ended(Ended::SignInAgain) => {
                pilot.emit(Event::Ended(Ended::SignInAgain));
                feed.halt = Some(Halt::Refused(account.session.clone()));
                if feed.wait(pilot, ACCOUNTS_STEP) {
                    return;
                }
            }
            After::Ended(why) => return pilot.emit(Event::Ended(why)),
            After::Retry => {
                pilot.emit(Event::Stage(Stage::Retrying));
                let wait = next_backoff(feed.backoff);
                feed.backoff = Some(wait);
                if feed.wait(pilot, wait) {
                    return;
                }
            }
            After::Closed | After::Again => {}
        }
    }
}

impl<E: EngineSide, T: Transport> Feed<E, T> {
    /// Takes every waiting order. `Some(true)` to stop.
    fn take_orders<P: Pilot>(&mut self, pilot: &mut P) -> Option<bool> {
        let mut changed = None;
        while let Some(order) = pilot.poll() {
            match order {
                Control::Stop => return Some(true),
                Control::Watch(watch) => {
                    self.watch = watch;
                    changed = Some(false);
                }
            }
        }
        changed
    }

    /// Waits `wait`, following orders. `true` to stop.
    fn wait<P: Pilot>(&mut self, pilot: &mut P, wait: Duration) -> bool {
        match pilot.wait(wait) {
            Wake::Timeout => false,
            Wake::Gone | Wake::Control(Control::Stop) => true,
            Wake::Control(Control::Watch(watch)) => {
                self.watch = watch;
                false
            }
        }
    }

    /// What an engine failure means. `None`: look again at once (only
    /// after a wait has already happened).
    fn failed<P: Pilot>(&mut self, failure: EngineFailure, pilot: &mut P) -> Option<After> {
        match failure {
            EngineFailure::Gone => Some(After::Ended(Ended::EngineGone)),
            EngineFailure::NotAllowed => Some(After::Ended(Ended::NotAllowed)),
            EngineFailure::Unavailable | EngineFailure::Failed => {
                pilot.emit(Event::Stage(Stage::Retrying));
                let wait = next_backoff(self.backoff);
                self.backoff = Some(wait);
                if self.wait(pilot, wait) {
                    Some(After::Stop)
                } else {
                    None
                }
            }
        }
    }

    /// The keys wanted now, all in `ltpc` mode.
    fn wanted(&self) -> BTreeMap<String, Mode> {
        self.book
            .as_ref()
            .map(|(book, _)| book.wanted(&self.watch))
            .unwrap_or_default()
    }

    fn next_guid(&mut self) -> String {
        self.guid += 1;
        format!("flinttrade-desk-{}", self.guid)
    }

    /// Sends what takes `held` to the wanted keys.
    fn resubscribe<C: Connection>(&mut self, conn: &mut C, held: &mut Subscriptions) -> bool {
        let Ok(requests) = held.plan(&self.wanted()) else {
            return true;
        };
        for request in &requests {
            let guid = self.next_guid();
            if conn.send(request.frame(&guid)).is_err() {
                return false;
            }
        }
        held.apply(&requests);
        true
    }

    /// One connection, from the address to its end.
    fn connect<P: Pilot>(&mut self, account: &Account, open: bool, pilot: &mut P) -> After {
        let today = pilot.now().date();
        if self.book.as_ref().is_none_or(|(_, day)| *day != today) {
            match self.engine.instruments(account) {
                Ok(read) => {
                    let book = KeyBook::from_engine(&read);
                    pilot.emit(Event::Book(book.clone()));
                    for key in book.index_keys() {
                        let _ = self.ticks.set(&key, flinttrade_feed::price::INDEX_TICK);
                    }
                    self.book = Some((book, today));
                }
                Err(failure) => {
                    return self.failed(failure, pilot).unwrap_or(After::Again);
                }
            }
        }
        pilot.emit(Event::Stage(Stage::Connecting));
        let address = match self.engine.address(account) {
            Ok(address) => address,
            Err(failure) => return self.failed(failure, pilot).unwrap_or(After::Again),
        };
        let opened = self.transport.open(address.as_str());
        drop(address);
        let mut conn = match opened {
            Ok(conn) => conn,
            Err(OpenError::Unauthorised) => return After::Ended(Ended::SignInAgain),
            Err(_) => return After::Retry,
        };
        let mut held = Subscriptions::new();
        if !self.resubscribe(&mut conn, &mut held) {
            conn.close();
            return After::Retry;
        }
        pilot.emit(Event::Stage(Stage::Streaming));
        let started = pilot.now();
        loop {
            match self.take_orders(pilot) {
                Some(true) => {
                    conn.close();
                    return After::Stop;
                }
                Some(false) if !self.resubscribe(&mut conn, &mut held) => {
                    conn.close();
                    return After::Retry;
                }
                _ => {}
            }
            let now = pilot.now();
            if open && !session_open(now) {
                conn.close();
                return After::Closed;
            }
            if !open {
                let waited = (now.as_offset() - started.as_offset()).whole_seconds();
                if self.have_prices || waited >= SNAPSHOT_WAIT.as_secs().cast_signed() {
                    conn.close();
                    return After::Closed;
                }
            }
            match conn.next(READ_STEP) {
                Incoming::Frame(bytes) => match decode_frame(&bytes, &self.ticks) {
                    Ok(Some(frame)) => {
                        if !frame.quotes.is_empty() {
                            self.have_prices = true;
                            self.backoff = None;
                        }
                        if frame.kind != FrameKind::MarketInfo || !frame.segments.is_empty() {
                            pilot.emit(Event::Frame(frame, pilot.now()));
                        }
                    }
                    Ok(None) => {}
                    Err(_) => {
                        // A frame that is not a feed message: the stream can
                        // no longer be trusted, so it is opened again.
                        conn.close();
                        return After::Retry;
                    }
                },
                Incoming::Quiet => {}
                Incoming::Closed | Incoming::Failed => {
                    conn.close();
                    return After::Retry;
                }
            }
        }
    }
}
