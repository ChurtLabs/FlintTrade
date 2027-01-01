//! The live prices' own thread: which broker account to read, the engine's
//! price stream for it, and when to stop or open it again.
//!
//! The engine host runs the broker's feed (with the access token, which
//! never leaves the engine) and streams FlintTrade's common
//! price model to the desk as server-sent events. This thread only opens
//! that stream and follows it.
//!
//! [`run`] is written against two small traits, so the tests drive it with
//! fakes: [`EngineSide`] (the engine's reads and the stream) and [`Pilot`]
//! (the clock, the desk's orders and where the results go).
//!
//! What it does, in order, while the desk is in Practice or Live:
//!
//! 1. It reads the broker accounts: an account with a session, at a broker prices
//!    come from, is
//!    used (the primary first); one that is signed out stops the
//!    prices with a notice to sign in again; no such account says so
//!    and looks again every
//!    [`ACCOUNTS_STEP`].
//! 2. It reads NIFTY's instruments once a day
//!    ([`EngineSide::instruments`]): the index, the nearest future and the
//!    nearest expiry's options, by FlintTrade's ids.
//!    The shares the desk shows are read apart ([`EngineSide::shares`]), as
//!    it comes to show them. When that read fails, the shares have no price
//!    and it is tried again after [`NAMES_RETRY`]; the rest carry on.
//! 3. It opens one stream for the index, the future and what the
//!    watchlists, the link colours, the charts, the option chains and the
//!    depth widgets show, each at its detail ([`IdBook::wanted`]): the
//!    chains' strikes with their Greeks, the depth widgets' instruments
//!    with five levels, the rest at the last price. It passes on each
//!    quote, the market status and the feed's status. When the desk shows
//!    other instruments, or wants one at another detail, the stream is
//!    opened again for them.
//! 4. The engine's status events decide what follows. `sign_in_needed`
//!    closes the stream and says to sign in again; the thread
//!    then only reads the accounts every [`ACCOUNTS_STEP`] and opens the
//!    stream again once the account has a new session, or quietly every
//!    [`REFUSED_RETRY`] in case a new sign-in left the account's details
//!    as they were (the engine answers `sign_in_needed` again at once
//!    while its token is still the refused one). `market_closed`
//!    keeps the last prices, closes the stream and waits for the next open
//!    the engine gave (in steps of at most [`CLOSED_STEP`]).
//!    `session_ended` ends the thread: the desk's own session has ended.
//!    `unavailable` closes the stream and opens it again after a backoff.
//! 5. A stream that drops, or stays quiet past the engine's keep-alive, is
//!    opened again after a backoff that doubles from one second to
//!    [`MAX_BACKOFF`]. The backoff starts again from one second only once
//!    a stream has stayed open for [`STEADY`]: a stream that connects and
//!    drops at once keeps doubling it.
//! 6. [`Control::Stop`] (the mode ended, the desk signed out or locked)
//!    closes the stream and ends the thread.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::model::{Detail, InstrumentId};
use flinttrade_view::engine::{
    FeedState, FeedStatus, MarketState, PriceEvent, PriceInstruments, PriceQuote, PriceShares,
    StopReason, route::PRICE_SHARES_MOST,
};

use super::book::{IdBook, Shown};
use time::Date;

use crate::share::Share;
use crate::underlying::Underlying;

/// The longest wait between two attempts.
pub const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// The longest single wait while the market is closed.
pub const CLOSED_STEP: Duration = Duration::from_secs(30 * 60);
/// How long to wait when the engine says the market is closed but gives
/// no next open, or one that has already come.
pub const CLOSED_AGAIN: Duration = Duration::from_secs(60);
/// How often the accounts are read again while no account can be
/// used.
pub const ACCOUNTS_STEP: Duration = Duration::from_secs(60);
/// How long a stream must stay open before its end starts the backoff
/// again from one second.
pub const STEADY: Duration = Duration::from_secs(30);
/// How often the stream is opened again, without a word to the desk, after
/// the engine said the broker refused a session whose details have not changed
/// since.
pub const REFUSED_RETRY: Duration = Duration::from_secs(10 * 60);
/// How long to wait before the shares are asked for again after the engine
/// could not name them.
pub const NAMES_RETRY: Duration = Duration::from_secs(60);
/// How long one read of the stream waits before the thread looks at the
/// desk's orders.
pub const READ_STEP: Duration = Duration::from_secs(1);

/// Which broker account to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// The broker's code: `upstox`.
    pub adapter: String,
    /// The account's id there.
    pub account: String,
    /// When its session ends, as the engine wrote it: a new sign-in
    /// normally changes it, which is how the thread knows to try again at
    /// once after the engine said the old one was refused. The broker's
    /// token itself never reaches the desk.
    pub session: Option<String>,
}

/// Why the thread is holding off until an account changes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Halt {
    /// The engine reports the account signed out.
    SignedOut,
    /// The engine said the broker refused this account's session, at this
    /// time.
    Refused { account: Account, at: IstDateTime },
}

/// What the engine's account reads say about live prices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Accounts {
    /// This account has a session.
    Ready(Account),
    /// An account prices can come from is there, but signed out or in need
    /// of a fresh sign-in.
    SignedOut,
    /// Only a broker no Indian price comes from is connected.
    OtherBrokerOnly,
    /// No broker is connected.
    NoBroker,
}

/// Why an engine read failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineFailure {
    /// The engine stopped taking the desk's session, or stopped answering:
    /// the thread ends; the desk leaves Practice on its own.
    Gone,
    /// The engine refused for this account (signed out, the
    /// broker refused, or the engine has not opened its accounts). Read
    /// the accounts again.
    Unavailable,
    /// The session may not read it (403). The thread ends.
    NotAllowed,
    /// Anything else, worth another try later.
    Failed,
}

/// What one read of an open stream gave.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    /// One event.
    Event(Box<PriceEvent>),
    /// Nothing within the wait.
    Quiet,
    /// The engine ended the stream.
    Closed,
    /// The stream broke, or stayed quiet past its limit.
    Failed,
}

impl Incoming {
    /// One event.
    #[must_use]
    pub fn event(event: PriceEvent) -> Self {
        Self::Event(Box::new(event))
    }
}

/// One open price stream. Dropping it closes it.
pub trait PriceStream {
    /// Reads, waiting at most `wait`.
    fn next(&mut self, wait: Duration) -> Incoming;
}

/// The engine's reads the thread needs, and its stream.
pub trait EngineSide: Send {
    /// The stream it opens.
    type Stream: PriceStream;

    /// The broker accounts.
    ///
    /// # Errors
    ///
    /// [`EngineFailure`].
    fn accounts(&mut self) -> Result<Accounts, EngineFailure>;

    /// `underlying`'s spot, nearest future and nearest expiry's options, or
    /// those of the later `expiry` named.
    ///
    /// # Errors
    ///
    /// [`EngineFailure`].
    fn instruments(
        &mut self,
        account: &Account,
        underlying: Underlying,
        expiry: Option<Date>,
    ) -> Result<PriceInstruments, EngineFailure>;

    /// The listed `shares`, at most [`PRICE_SHARES_MOST`]: each one's id and
    /// company. One no exchange lists is left out.
    ///
    /// # Errors
    ///
    /// [`EngineFailure`].
    fn shares(&mut self, shares: &[Share]) -> Result<PriceShares, EngineFailure>;

    /// Opens the price stream for `instruments` through `account`, each at
    /// its detail.
    ///
    /// # Errors
    ///
    /// [`EngineFailure`].
    fn open(
        &mut self,
        account: &Account,
        instruments: &BTreeMap<InstrumentId, Detail>,
    ) -> Result<Self::Stream, EngineFailure>;
}

/// What the desk tells the thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    /// The instruments the desk shows now, besides the index and the
    /// future.
    Watch(Shown),
    /// Close and end.
    Stop,
}

/// Why the prices stopped by themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// The broker sign-in ran out. The thread keeps reading the accounts
    /// every [`ACCOUNTS_STEP`], opening nothing, and starts again once the
    /// account has a new session.
    SignInAgain,
    /// The engine session ended or the engine stopped.
    EngineGone,
    /// The engine session may not read broker accounts.
    NotAllowed,
}

/// Where the prices stand, as the desk shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Opening the stream, or the engine is opening the broker's feed.
    Connecting,
    /// The broker's feed is open and prices flow.
    Streaming,
    /// Waiting before trying again, or the engine is reconnecting to the
    /// broker.
    Retrying,
    /// The market is closed; waiting for the next session.
    Closed,
    /// Only a broker no Indian price comes from is connected.
    OtherBrokerOnly,
    /// No broker is connected.
    NoBroker,
}

/// What the thread tells the desk.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Where it stands.
    Stage(Stage),
    /// The instrument ids, read for the day.
    Book(IdBook),
    /// One instrument's prices, with when they arrived.
    Quote(PriceQuote, IstDateTime),
    /// An exchange's market status.
    Market(MarketState),
    /// It ended by itself.
    Ended(Ended),
}

/// The events that go to the screens together: `first`, then what `next`
/// already holds, until an instrument would be in it twice or the event is
/// no quote. So a burst over a hundred instruments redraws the widgets
/// once, and a price alert still sees every price. The second part is the
/// event that starts the next batch.
pub fn together(
    first: Event,
    mut next: impl FnMut() -> Option<Event>,
) -> (Vec<Event>, Option<Event>) {
    let mut quoted = BTreeSet::new();
    let mut alone = |event: &Event| match event {
        Event::Quote(quote, _) => !quoted.insert(quote.instrument.clone()),
        _ => true,
    };
    let ends = alone(&first);
    let mut batch = vec![first];
    if ends {
        return (batch, None);
    }
    loop {
        match next() {
            Some(event) if alone(&event) => return (batch, Some(event)),
            Some(event) => batch.push(event),
            None => return (batch, None),
        }
    }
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

/// How long to wait from `at` before looking again while the market is
/// closed until `opens`: until then, at least a second, at most
/// [`CLOSED_STEP`].
#[must_use]
pub fn closed_wait(at: IstDateTime, opens: IstDateTime) -> Duration {
    let seconds = (opens.as_offset() - at.as_offset()).whole_seconds();
    Duration::from_secs(u64::try_from(seconds).unwrap_or(0))
        .clamp(Duration::from_secs(1), CLOSED_STEP)
}

/// When to open the stream again after the engine said the market is
/// closed at `now`, opening next at `next_open`: then, or after
/// [`CLOSED_AGAIN`] when it gave none or one that has already come.
#[must_use]
pub fn reopen_at(now: IstDateTime, next_open: Option<IstDateTime>) -> IstDateTime {
    next_open.filter(|opens| *opens > now).unwrap_or_else(|| {
        IstDateTime::from_offset(
            now.as_offset() + time::Duration::seconds(CLOSED_AGAIN.as_secs().cast_signed()),
        )
    })
}

/// The next backoff after `previous`: one second, then doubling to
/// [`MAX_BACKOFF`].
#[must_use]
pub fn next_backoff(previous: Option<Duration>) -> Duration {
    previous.map_or(Duration::from_secs(1), |p| (p * 2).min(MAX_BACKOFF))
}

/// The thread's state across streams.
struct Feed<E> {
    engine: E,
    watch: Shown,
    book: Option<(IdBook, time::Date)>,
    /// The shares asked about today, whether or not one was listed.
    asked: BTreeSet<Share>,
    /// The other underlyings the engine has named the contracts of today.
    chained: BTreeSet<Underlying>,
    /// When shares may be asked for again, after a read that failed.
    shares_after: Option<IstDateTime>,
    /// When an underlying may be asked for again, after a read that failed:
    /// one with no futures or options, say.
    chain_after: BTreeMap<Underlying, IstDateTime>,
    /// The later expiries the engine has named the options of today.
    dated: BTreeSet<(Underlying, Date)>,
    /// When a later expiry may be asked for again, after a read that failed.
    dated_after: BTreeMap<(Underlying, Date), IstDateTime>,
    backoff: Option<Duration>,
    halt: Option<Halt>,
    /// Until when the market is closed, as the engine last said.
    closed_until: Option<IstDateTime>,
}

/// How a stream ended.
enum After {
    /// Stop the thread.
    Stop,
    /// Ended by itself.
    Ended(Ended),
    /// Try again after a backoff.
    Retry,
    /// The market is closed; wait for the open.
    Closed,
    /// Look again at once (a wait has already happened, or the desk shows
    /// other instruments).
    Again,
}

/// Runs until [`Control::Stop`], the desk going away, or an [`Ended`]
/// reason other than a sign-in to make again.
pub fn run<E: EngineSide, P: Pilot>(engine: E, watch: Shown, pilot: &mut P) {
    let mut feed = Feed {
        engine,
        watch,
        book: None,
        asked: BTreeSet::new(),
        chained: BTreeSet::new(),
        shares_after: None,
        chain_after: BTreeMap::new(),
        dated: BTreeSet::new(),
        dated_after: BTreeMap::new(),
        backoff: None,
        halt: None,
        closed_until: None,
    };
    loop {
        if feed.take_orders(pilot) == Some(true) {
            return;
        }
        if let Some(until) = feed.closed_until {
            let now = pilot.now();
            if now < until {
                if feed.wait(pilot, closed_wait(now, until)) {
                    return;
                }
                continue;
            }
            feed.closed_until = None;
        }
        let account = match feed.engine.accounts() {
            Ok(Accounts::Ready(account)) => match &feed.halt {
                Some(Halt::Refused {
                    account: refused,
                    at,
                }) if *refused == account => {
                    if pilot.now() < later(*at, REFUSED_RETRY) {
                        if feed.wait(pilot, ACCOUNTS_STEP) {
                            return;
                        }
                        continue;
                    }
                    // Look again, quietly: the halt stays until the feed
                    // connects.
                    account
                }
                _ => {
                    feed.halt = None;
                    account
                }
            },
            Ok(Accounts::SignedOut) => {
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
                Some(After::Stop) => return,
                Some(After::Ended(why)) => return pilot.emit(Event::Ended(why)),
                _ => continue,
            },
        };
        match feed.stream(&account, pilot) {
            After::Stop => return,
            After::Ended(Ended::SignInAgain) => {
                // Said once per refused session, not on every quiet look.
                if !feed.probing() {
                    pilot.emit(Event::Ended(Ended::SignInAgain));
                }
                feed.halt = Some(Halt::Refused {
                    account: account.clone(),
                    at: pilot.now(),
                });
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
            After::Closed => pilot.emit(Event::Stage(Stage::Closed)),
            After::Again => {}
        }
    }
}

/// `at` plus `wait`.
fn later(at: IstDateTime, wait: Duration) -> IstDateTime {
    IstDateTime::from_offset(at.as_offset() + time::Duration::seconds(wait.as_secs().cast_signed()))
}

impl<E: EngineSide> Feed<E> {
    /// Whether this stream is a quiet look after the broker refused
    /// the session: the desk already said to sign in again.
    const fn probing(&self) -> bool {
        matches!(self.halt, Some(Halt::Refused { .. }))
    }

    /// Takes every waiting order. `Some(true)` to stop, `Some(false)` when
    /// the desk shows other instruments.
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

    /// What an engine failure means. `None`: look again at once (a wait
    /// has already happened).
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

    /// The ids wanted now, each at its detail.
    fn wanted(&self) -> BTreeMap<InstrumentId, Detail> {
        self.book
            .as_ref()
            .map(|(book, _)| book.wanted(&self.watch))
            .unwrap_or_default()
    }

    /// Names what the desk shows that the engine has not named today.
    fn name_new<P: Pilot>(&mut self, account: &Account, pilot: &mut P) -> Option<Ended> {
        self.name_chains(account, pilot)
            .or_else(|| self.name_later(account, pilot))
            .or_else(|| self.name_shares(pilot))
    }

    /// Asks the engine for the contracts of each underlying the desk shows
    /// besides NIFTY, once a day, and tells the desk. One whose read failed
    /// (a share with no futures or options, say) goes without prices until
    /// [`NAMES_RETRY`]; only an engine that is gone ends the thread.
    fn name_chains<P: Pilot>(&mut self, account: &Account, pilot: &mut P) -> Option<Ended> {
        let now = pilot.now();
        let (book, _) = self.book.as_mut()?;
        let mut named = false;
        for underlying in self.watch.underlyings() {
            if underlying == Underlying::NIFTY
                || self.chained.contains(&underlying)
                || self
                    .chain_after
                    .get(&underlying)
                    .is_some_and(|after| now < *after)
            {
                continue;
            }
            match self.engine.instruments(account, underlying, None) {
                Ok(read) => {
                    book.take_contracts(&read);
                    self.chained.insert(underlying);
                    named = true;
                }
                Err(EngineFailure::Gone) => return Some(Ended::EngineGone),
                Err(_) => {
                    self.chain_after.insert(underlying, later(now, NAMES_RETRY));
                }
            }
        }
        if named {
            pilot.emit(Event::Book(book.clone()));
        }
        None
    }

    /// Asks the engine for the options of each later expiry the desk shows,
    /// once a day, and tells the desk. One whose read failed goes without
    /// prices until [`NAMES_RETRY`]. An expiry the engine does not list is
    /// not asked for.
    fn name_later<P: Pilot>(&mut self, account: &Account, pilot: &mut P) -> Option<Ended> {
        let now = pilot.now();
        let (book, _) = self.book.as_mut()?;
        let shown: BTreeSet<(Underlying, Date)> = self
            .watch
            .all
            .iter()
            .filter_map(|&instrument| {
                // The first answer named every future already.
                instrument.as_option()?;
                let day = book.named(instrument).expiry()?;
                let on = instrument.written_on()?;
                let listed = book.chain(on)?.expiries().contains(&day);
                listed.then_some((on, day))
            })
            .collect();
        let mut named = false;
        for asked in shown {
            if self.dated.contains(&asked)
                || self
                    .dated_after
                    .get(&asked)
                    .is_some_and(|after| now < *after)
            {
                continue;
            }
            let (underlying, expiry) = asked;
            match self.engine.instruments(account, underlying, Some(expiry)) {
                Ok(read) if book.take_later(&read, expiry) => {
                    self.dated.insert(asked);
                    named = true;
                }
                Err(EngineFailure::Gone) => return Some(Ended::EngineGone),
                Ok(_) | Err(_) => {
                    self.dated_after.insert(asked, later(now, NAMES_RETRY));
                }
            }
        }
        if named {
            pilot.emit(Event::Book(book.clone()));
        }
        None
    }

    /// Asks the engine for the shares the desk shows that it has not asked
    /// about today, and tells the desk. A failed read leaves them without a
    /// price until [`NAMES_RETRY`]; only an engine that is gone ends the
    /// thread.
    fn name_shares<P: Pilot>(&mut self, pilot: &mut P) -> Option<Ended> {
        let now = pilot.now();
        if self.shares_after.is_some_and(|after| now < after) {
            return None;
        }
        let new: Vec<Share> = self
            .watch
            .all
            .iter()
            .filter_map(|instrument| instrument.as_share())
            .filter(|share| !self.asked.contains(share))
            .collect();
        if new.is_empty() {
            return None;
        }
        let (book, _) = self.book.as_mut()?;
        let mut named = false;
        self.shares_after = None;
        for some in new.chunks(PRICE_SHARES_MOST) {
            match self.engine.shares(some) {
                Ok(read) => {
                    book.take_shares(&read);
                    self.asked.extend(some);
                    named = true;
                }
                Err(EngineFailure::Gone) => return Some(Ended::EngineGone),
                Err(_) => {
                    self.shares_after = Some(later(now, NAMES_RETRY));
                    break;
                }
            }
        }
        if named {
            pilot.emit(Event::Book(book.clone()));
        }
        None
    }

    /// One stream, from opening it to its end.
    fn stream<P: Pilot>(&mut self, account: &Account, pilot: &mut P) -> After {
        let today = pilot.now().date();
        if self.book.as_ref().is_none_or(|(_, day)| *day != today) {
            match self.engine.instruments(account, Underlying::NIFTY, None) {
                Ok(read) => {
                    let book = IdBook::from_engine(&read);
                    pilot.emit(Event::Book(book.clone()));
                    self.book = Some((book, today));
                    self.asked.clear();
                    self.chained.clear();
                    self.chain_after.clear();
                    self.dated.clear();
                    self.dated_after.clear();
                }
                Err(failure) => return self.failed(failure, pilot).unwrap_or(After::Again),
            }
        }
        if let Some(ended) = self.name_new(account, pilot) {
            return After::Ended(ended);
        }
        let wanted = self.wanted();
        if wanted.is_empty() {
            // Nothing the engine named could be read: try the day's read
            // again later.
            self.book = None;
            return After::Retry;
        }
        if !self.probing() {
            pilot.emit(Event::Stage(Stage::Connecting));
        }
        let mut stream = match self.engine.open(account, &wanted) {
            Ok(stream) => stream,
            Err(failure) => return self.failed(failure, pilot).unwrap_or(After::Again),
        };
        let steady_at = later(pilot.now(), STEADY);
        loop {
            if self.take_orders(pilot) == Some(true) {
                return After::Stop;
            }
            if let Some(ended) = self.name_new(account, pilot) {
                return After::Ended(ended);
            }
            if self.wanted() != wanted {
                return After::Again;
            }
            if self.backoff.is_some() && pilot.now() >= steady_at {
                self.backoff = None;
            }
            match stream.next(READ_STEP) {
                Incoming::Event(event) => match *event {
                    PriceEvent::Quote(quote) => {
                        self.halt = None;
                        pilot.emit(Event::Quote(quote, pilot.now()));
                    }
                    PriceEvent::Market(market) => pilot.emit(Event::Market(market)),
                    PriceEvent::Status(status) => {
                        if let Some(after) = self.status(&status, pilot) {
                            return after;
                        }
                    }
                    PriceEvent::Unknown => {}
                },
                Incoming::Quiet => {}
                Incoming::Closed | Incoming::Failed => return After::Retry,
            }
        }
    }

    /// Follows the engine's status of the broker's feed. `Some` ends the
    /// stream.
    fn status<P: Pilot>(&mut self, status: &FeedStatus, pilot: &mut P) -> Option<After> {
        match status.state {
            FeedState::Connecting => pilot.emit(Event::Stage(Stage::Connecting)),
            FeedState::Connected => {
                self.halt = None;
                pilot.emit(Event::Stage(Stage::Streaming));
            }
            FeedState::Reconnecting => pilot.emit(Event::Stage(Stage::Retrying)),
            FeedState::Stopped => {
                return Some(match status.reason {
                    Some(StopReason::SignInNeeded) => After::Ended(Ended::SignInAgain),
                    Some(StopReason::MarketClosed) => {
                        self.closed_until = Some(reopen_at(pilot.now(), status.next_open));
                        After::Closed
                    }
                    Some(StopReason::SessionEnded) => After::Ended(Ended::EngineGone),
                    Some(StopReason::Unavailable | StopReason::Unknown) | None => After::Retry,
                });
            }
            FeedState::Unknown => {}
        }
        None
    }
}
