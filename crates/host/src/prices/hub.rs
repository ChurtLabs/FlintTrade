//! One broker account's shared feed: every desk stream on the account,
//! one broker connection for all of them.
//!
//! The connection subscribes the union of what the streams want, each
//! instrument at the most detail any stream asks for, and drops an
//! instrument when no stream wants it any more; with no stream left it
//! closes. It is held only while a venue of the wanted instruments is in
//! session ([`flinttrade_feed::market`]): outside the session it closes,
//! tells every stream `stopped: market_closed` with the next open, keeps
//! the last values, and opens again at the next open. When the broker
//! refuses the access token the streams are told `stopped: sign_in_needed`
//! and nothing retries until a new token arrives; when the broker cannot be
//! reached the streams are told `stopped: unavailable` and it tries again
//! after a pause.
//!
//! The engine can hold instruments too ([`Hub::hold`]): a resting Practice
//! order's contract stays subscribed for as long as the hub runs, beside
//! what the streams want, and its quotes are sent to the engine's tap.
//!
//! The price recorder ([`Hub::record`]) is given every quote, and keeps its
//! own instruments subscribed, with or without a stream. They take only the
//! room one connection has left: where they do not all fit beside what the
//! streams and the engine want, none is subscribed.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use bytes::Bytes;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::session::{SpecialSession, builtin_special_sessions};
use flinttrade_feed::decode::decode_response;
use flinttrade_feed::flow::{Flow, FlowBook};
use flinttrade_feed::market::{Window, window};
use flinttrade_feed::model::{Detail, FrameKind, InstrumentId, Quote};
use flinttrade_feed::subscribe::{
    Method, Mode, Subscriptions, check_limits, instrument_for, key_for,
};
use flinttrade_view::engine::{FeedState, FeedStatus, PriceEvent, StopReason};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::source::{EventSink, FeedConnection, SharedConnector, SourceEvent};
use super::wire;
use crate::link::{AccessToken, FeedCredential};
use crate::recorder::FeedTap;

/// Reads "now", so the hub can be tested at any moment.
pub trait Clock: Send + Sync + 'static {
    /// The moment now, IST.
    fn now(&self) -> IstDateTime;
}

/// The computer's clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> IstDateTime {
        IstDateTime::from_offset(time::OffsetDateTime::now_utc())
    }
}

/// How a hub behaves.
#[derive(Debug, Clone)]
pub struct HubConfig {
    /// How long after the broker could not be reached it tries again.
    pub retry_after: Duration,
    /// Messages held for one stream before it counts as too slow and is
    /// closed (its desk opens it again).
    pub listener_buffer: usize,
    /// The longest a hub waits before looking at the clock again.
    pub longest_wait: Duration,
}

impl Default for HubConfig {
    fn default() -> Self {
        Self {
            retry_after: Duration::from_secs(30),
            listener_buffer: 4096,
            longest_wait: Duration::from_secs(3600),
        }
    }
}

/// Why a stream could not join.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachError {
    /// The broker does not serve this instrument's exchange.
    Unsupported(InstrumentId),
    /// One connection could not hold the instruments with the others'.
    OverLimit,
}

/// A joined stream: its id and what it receives, as server-sent events.
#[derive(Debug)]
pub struct Attached {
    /// The stream's id, to leave with.
    pub id: u64,
    /// Its messages.
    pub messages: mpsc::Receiver<Bytes>,
}

struct Listener {
    wants: BTreeMap<InstrumentId, Detail>,
    tx: mpsc::Sender<Bytes>,
}

#[derive(Default)]
struct State {
    listeners: BTreeMap<u64, Listener>,
    next_id: u64,
    cache: BTreeMap<InstrumentId, Quote>,
    flows: FlowBook,
    status: Option<FeedStatus>,
    credential: Option<FeedCredential>,
    refused: Option<AccessToken>,
    conn: Option<Box<dyn FeedConnection>>,
    connected: bool,
    generation: u64,
    retry_at: Option<IstDateTime>,
    timer: Option<JoinHandle<()>>,
    held: BTreeMap<InstrumentId, Detail>,
    tap: Option<mpsc::UnboundedSender<Quote>>,
    recorder: Option<FeedTap>,
    specials: Vec<SpecialSession>,
}

/// The most last values kept for instruments no stream wants now.
const CACHE_MOST: usize = 5000;

/// One account's shared feed.
pub struct Hub {
    connector: SharedConnector,
    clock: Arc<dyn Clock>,
    config: HubConfig,
    events: mpsc::UnboundedSender<(u64, SourceEvent)>,
    state: Mutex<State>,
}

impl std::fmt::Debug for Hub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hub").finish_non_exhaustive()
    }
}

fn status(state: FeedState, reason: Option<StopReason>) -> FeedStatus {
    FeedStatus {
        state,
        reason,
        attempt: None,
        next_open: None,
    }
}

impl Hub {
    /// A hub with no stream; it reads its connection's events on a task of
    /// its own.
    #[must_use]
    pub fn new(connector: SharedConnector, clock: Arc<dyn Clock>, config: HubConfig) -> Arc<Self> {
        let (events, mut received) = mpsc::unbounded_channel();
        let hub = Arc::new(Self {
            connector,
            clock,
            config,
            events,
            state: Mutex::new(State {
                specials: builtin_special_sessions(),
                ..State::default()
            }),
        });
        let weak = Arc::downgrade(&hub);
        tokio::spawn(async move {
            while let Some((generation, event)) = received.recv().await {
                let Some(hub) = weak.upgrade() else {
                    return;
                };
                hub.on_event(generation, event);
            }
        });
        hub
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Opens and closes the feed by the sessions `announced`, before the ones
    /// FlintTrade ships with.
    pub fn set_announced(self: &Arc<Self>, announced: &[SpecialSession]) {
        {
            let mut state = self.lock();
            state.specials = announced.to_vec();
            state.specials.extend(builtin_special_sessions());
        }
        self.reconcile();
    }

    /// Joins a stream that wants `wants`, checked by the session behind
    /// `credential`. It first gets the feed's status and the last values
    /// held for its instruments.
    ///
    /// # Errors
    ///
    /// [`AttachError`] when the broker does not serve an instrument, or one
    /// connection could not hold it beside the others.
    pub fn attach(
        self: &Arc<Self>,
        wants: BTreeMap<InstrumentId, Detail>,
        credential: FeedCredential,
    ) -> Result<Attached, AttachError> {
        for instrument in wants.keys() {
            key_for(instrument).map_err(|_| AttachError::Unsupported(instrument.clone()))?;
        }
        let mut state = self.lock();
        let mut union = union(&state);
        for (instrument, detail) in &wants {
            let held = union.entry(instrument.clone()).or_insert(*detail);
            *held = (*held).max(*detail);
        }
        check_limits(&keys(&union)).map_err(|_| AttachError::OverLimit)?;

        let (tx, messages) = mpsc::channel(self.config.listener_buffer);
        if let Some(current) = &state.status {
            let _ = tx.try_send(wire::sse(&wire::status(current)));
        }
        for instrument in wants.keys() {
            if let Some(quote) = state.cache.get(instrument) {
                let _ = tx.try_send(wire::sse(&wire::quote(quote, true)));
            }
        }
        let id = state.next_id;
        state.next_id += 1;
        state.listeners.insert(id, Listener { wants, tx });
        Self::take_credential(&mut state, credential);
        self.reconcile_locked(&mut state);
        Ok(Attached { id, messages })
    }

    /// Leaves; the instruments no other stream wants are dropped.
    pub fn detach(self: &Arc<Self>, id: u64) {
        let mut state = self.lock();
        if state.listeners.remove(&id).is_some() {
            self.reconcile_locked(&mut state);
        }
    }

    /// A newer check of a stream's session gave `credential`: kept for the
    /// next connection, and a feed stopped for its sign-in opens again.
    pub fn refresh(self: &Arc<Self>, credential: FeedCredential) {
        let mut state = self.lock();
        Self::take_credential(&mut state, credential);
        if state.conn.is_none() {
            self.reconcile_locked(&mut state);
        }
    }

    /// The account is signed in no more: its credential is dropped, and a
    /// feed that was open closes.
    pub fn release(self: &Arc<Self>) {
        let mut state = self.lock();
        if state.credential.take().is_some() {
            self.reconcile_locked(&mut state);
        }
    }

    /// Looks at the clock and the streams again and acts on them.
    pub fn reconcile(self: &Arc<Self>) {
        let mut state = self.lock();
        self.reconcile_locked(&mut state);
    }

    /// The status the streams were last told; `None` while no stream is open.
    #[must_use]
    pub fn status(&self) -> Option<FeedStatus> {
        self.lock().status.clone()
    }

    /// The Upstox keys wanted now, each in its mode.
    #[must_use]
    pub fn wanted(&self) -> BTreeMap<String, Mode> {
        keys(&wanted(&self.lock()))
    }

    /// Whether the hub holds a broker credential it may still use: one that
    /// has not expired and the broker has not refused.
    #[must_use]
    pub fn has_credential(&self) -> bool {
        self.usable_token().is_some()
    }

    /// The access token of that credential, for a read-only question to the
    /// same broker.
    #[must_use]
    pub fn usable_token(&self) -> Option<AccessToken> {
        let state = self.lock();
        let now = self.clock.now().unix_millis() / 1000;
        state
            .credential
            .as_ref()
            .filter(|credential| {
                credential.expires_at > now && state.refused.as_ref() != Some(&credential.token)
            })
            .map(|credential| credential.token.clone())
    }

    /// Holds `instrument` for the engine: subscribed at the last price for
    /// as long as the hub runs, its quotes sent to `tap`, and its last held
    /// value sent at once.
    ///
    /// # Errors
    ///
    /// [`AttachError`] when the broker does not serve the instrument, or one
    /// connection could not hold it beside the rest.
    pub fn hold(
        self: &Arc<Self>,
        instrument: InstrumentId,
        tap: mpsc::UnboundedSender<Quote>,
    ) -> Result<(), AttachError> {
        key_for(&instrument).map_err(|_| AttachError::Unsupported(instrument.clone()))?;
        let mut state = self.lock();
        let mut wanted = union(&state);
        wanted.entry(instrument.clone()).or_insert(Detail::Last);
        check_limits(&keys(&wanted)).map_err(|_| AttachError::OverLimit)?;
        if let Some(quote) = state.cache.get(&instrument) {
            let _ = tap.send(quote.clone());
        }
        state.held.entry(instrument).or_insert(Detail::Last);
        state.tap = Some(tap);
        self.reconcile_locked(&mut state);
        Ok(())
    }

    /// Gives the price recorder everything this feed carries, and keeps
    /// what it wants itself subscribed.
    pub fn record(self: &Arc<Self>, recorder: FeedTap) {
        let mut state = self.lock();
        if state.connected {
            recorder.connected(self.clock.now());
        }
        state.recorder = Some(recorder);
        self.reconcile_locked(&mut state);
    }

    /// Closes the feed for good and forgets its credential: the account was
    /// removed. Its streams end.
    pub fn end(&self) {
        let mut state = self.lock();
        close(&mut state, self.clock.now());
        if let Some(timer) = state.timer.take() {
            timer.abort();
        }
        *state = State {
            generation: state.generation,
            next_id: state.next_id,
            ..State::default()
        };
    }

    /// The instruments the engine holds.
    #[must_use]
    pub fn held(&self) -> Vec<InstrumentId> {
        self.lock().held.keys().cloned().collect()
    }

    /// What `instrument` traded today, counted while its five levels stream.
    #[must_use]
    pub fn flow(&self, instrument: &InstrumentId) -> Option<Flow> {
        let day = self.clock.now().date();
        self.lock().flows.of(instrument, day).cloned()
    }

    /// How many streams are open.
    #[must_use]
    pub fn streams(&self) -> usize {
        self.lock().listeners.len()
    }

    fn take_credential(state: &mut State, credential: FeedCredential) {
        if state.refused.as_ref() == Some(&credential.token) {
            // The broker already refused this very token: nothing to retry.
            return;
        }
        state.credential = Some(credential);
    }

    fn reconcile_locked(self: &Arc<Self>, state: &mut State) {
        let union = wanted(state);
        if union.is_empty() {
            close(state, self.clock.now());
            state.status = None;
            state.retry_at = None;
            if let Some(timer) = state.timer.take() {
                timer.abort();
            }
            prune(&mut state.cache, &union);
            return;
        }
        prune(&mut state.cache, &union);
        let now = self.clock.now();
        let exchanges: Vec<_> = union.keys().map(InstrumentId::exchange).collect();
        let closes = match window(&state.specials, exchanges, now) {
            Window::Closed { opens } => {
                close(state, now);
                state.retry_at = None;
                let mut closed = status(FeedState::Stopped, Some(StopReason::MarketClosed));
                closed.next_open = opens;
                if set_status(state, closed) {
                    return self.reconcile_locked(state);
                }
                self.wake_at(state, opens);
                return;
            }
            Window::Open { closes } => closes,
        };

        let usable = state.credential.as_ref().filter(|credential| {
            credential.expires_at > now.unix_millis() / 1000
                && state.refused.as_ref() != Some(&credential.token)
        });
        let Some(token) = usable.map(|credential| credential.token.clone()) else {
            close(state, now);
            if set_status(
                state,
                status(FeedState::Stopped, Some(StopReason::SignInNeeded)),
            ) {
                return self.reconcile_locked(state);
            }
            self.wake_at(state, Some(closes));
            return;
        };

        if state.conn.is_none() {
            if let Some(retry_at) = state.retry_at.filter(|at| *at > now) {
                self.wake_at(state, Some(retry_at.min(closes)));
                return;
            }
            state.retry_at = None;
            state.generation += 1;
            let sink = EventSink::new(state.generation, self.events.clone());
            state.conn = Some(self.connector.open(&token, sink));
            state.connected = false;
            if set_status(state, status(FeedState::Connecting, None)) {
                return self.reconcile_locked(state);
            }
        } else if state.connected {
            subscribe(state, &union, now);
        }
        self.wake_at(state, Some(closes));
    }

    /// Handles one event of connection `generation`; a closed connection's
    /// late events are ignored.
    pub fn on_event(self: &Arc<Self>, generation: u64, event: SourceEvent) {
        let mut state = self.lock();
        if generation != state.generation || state.conn.is_none() {
            return;
        }
        let now = self.clock.now();
        match event {
            SourceEvent::Open => {
                state.connected = true;
                state.retry_at = None;
                if let Some(recorder) = &state.recorder {
                    recorder.connected(now);
                }
                if set_status(&mut state, status(FeedState::Connected, None)) {
                    self.reconcile_locked(&mut state);
                } else {
                    let union = wanted(&state);
                    subscribe(&mut state, &union, now);
                }
            }
            SourceEvent::Message(response) => {
                let Some(frame) = decode_response(&response) else {
                    return;
                };
                let snapshot = frame.kind == FrameKind::Snapshot;
                let mut slow = Vec::new();
                for quote in frame.quotes {
                    if let Some(recorder) = &state.recorder {
                        recorder.quote(now, &quote, snapshot);
                    }
                    state.flows.push(&quote, snapshot, now);
                    let message = wire::sse(&wire::quote(&quote, snapshot));
                    for (id, listener) in &state.listeners {
                        if listener.wants.contains_key(&quote.instrument)
                            && listener.tx.try_send(message.clone()).is_err()
                        {
                            slow.push(*id);
                        }
                    }
                    if state.held.contains_key(&quote.instrument)
                        && let Some(tap) = &state.tap
                    {
                        let _ = tap.send(quote.clone());
                    }
                    state.cache.insert(quote.instrument.clone(), quote);
                }
                for segment in &frame.segments {
                    if let Some(event) = wire::market(segment) {
                        slow.extend(broadcast(&state, &event));
                    }
                }
                if !slow.is_empty() {
                    for id in slow {
                        state.listeners.remove(&id);
                    }
                    self.reconcile_locked(&mut state);
                }
            }
            SourceEvent::Reconnecting { attempt } => {
                state.connected = false;
                if let Some(recorder) = &state.recorder {
                    recorder.closed(now);
                }
                let mut again = status(FeedState::Reconnecting, None);
                again.attempt = Some(attempt);
                if set_status(&mut state, again) {
                    self.reconcile_locked(&mut state);
                }
            }
            SourceEvent::Rejected => {
                close(&mut state, now);
                state.refused = state.credential.take().map(|credential| credential.token);
                if set_status(
                    &mut state,
                    status(FeedState::Stopped, Some(StopReason::SignInNeeded)),
                ) {
                    self.reconcile_locked(&mut state);
                }
            }
            SourceEvent::Stopped => {
                close(&mut state, now);
                let retry_at = IstDateTime::from_offset(now.as_offset() + self.config.retry_after);
                state.retry_at = Some(retry_at);
                if set_status(
                    &mut state,
                    status(FeedState::Stopped, Some(StopReason::Unavailable)),
                ) {
                    self.reconcile_locked(&mut state);
                } else {
                    self.wake_at(&mut state, Some(retry_at));
                }
            }
        }
    }

    /// Looks again at `at` (or after the longest wait), replacing any
    /// earlier wake-up.
    fn wake_at(self: &Arc<Self>, state: &mut State, at: Option<IstDateTime>) {
        if let Some(timer) = state.timer.take() {
            timer.abort();
        }
        let now = self.clock.now();
        let wait = at
            .map(|at| at.as_offset() - now.as_offset())
            .and_then(|gap| Duration::try_from(gap).ok())
            .unwrap_or(self.config.longest_wait)
            .clamp(Duration::from_secs(1), self.config.longest_wait);
        let weak: Weak<Self> = Arc::downgrade(self);
        state.timer = Some(tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            if let Some(hub) = weak.upgrade() {
                hub.reconcile();
            }
        }));
    }
}

/// Every stream's wants and the engine's holds together, each instrument
/// at the most detail asked.
fn union(state: &State) -> BTreeMap<InstrumentId, Detail> {
    let mut union = state.held.clone();
    for listener in state.listeners.values() {
        for (instrument, detail) in &listener.wants {
            let held = union.entry(instrument.clone()).or_insert(*detail);
            *held = (*held).max(*detail);
        }
    }
    union
}

/// [`union`] with the recorder's own instruments, where one connection
/// holds them all.
fn wanted(state: &State) -> BTreeMap<InstrumentId, Detail> {
    let asked = union(state);
    let Some(recorder) = &state.recorder else {
        return asked;
    };
    let mut all = asked.clone();
    for (instrument, detail) in recorder.wants() {
        let held = all.entry(instrument).or_insert(detail);
        *held = (*held).max(detail);
    }
    if check_limits(&keys(&all)).is_ok() {
        all
    } else {
        asked
    }
}

/// The Upstox keys and modes for `union`; an instrument with no key was
/// refused when its stream joined.
fn keys(union: &BTreeMap<InstrumentId, Detail>) -> BTreeMap<String, Mode> {
    union
        .iter()
        .filter_map(|(instrument, detail)| {
            key_for(instrument)
                .ok()
                .map(|key| (key, Mode::for_detail(*detail)))
        })
        .collect()
}

/// Asks the connection for the difference between what it holds and
/// `union`. A step that does not go through (the socket closed meanwhile)
/// is asked again when it opens.
fn subscribe(state: &mut State, union: &BTreeMap<InstrumentId, Detail>, now: IstDateTime) {
    let Some(conn) = state.conn.as_ref() else {
        return;
    };
    let Ok(plan) = Subscriptions::from_held(conn.held()).plan(&keys(union)) else {
        return;
    };
    for request in plan {
        let sent = match (request.method, request.mode) {
            (Method::Unsubscribe, _) => conn.unsubscribe(&request.keys),
            (Method::ChangeMode, Some(mode)) => conn.change_mode(&request.keys, mode),
            (Method::Subscribe, Some(mode)) => conn.subscribe(&request.keys, mode),
            (Method::ChangeMode | Method::Subscribe, None) => true,
        };
        if !sent {
            return;
        }
        if request.method == Method::Unsubscribe
            && let Some(recorder) = &state.recorder
        {
            for instrument in request
                .keys
                .iter()
                .filter_map(|key| instrument_for(key).ok())
            {
                recorder.unsubscribed(now, instrument);
            }
        }
    }
}

fn close(state: &mut State, now: IstDateTime) {
    if let Some(conn) = state.conn.take() {
        conn.close();
    }
    state.connected = false;
    if let Some(recorder) = &state.recorder {
        recorder.closed(now);
    }
    state.generation += 1;
}

/// Tells every stream `next`. A stream too slow to take it ends (its desk
/// opens it again); gives whether one did, so the caller looks again at what
/// the streams left still want.
#[must_use]
fn set_status(state: &mut State, next: FeedStatus) -> bool {
    if state.status.as_ref() == Some(&next) {
        return false;
    }
    let event = wire::status(&next);
    state.status = Some(next);
    let slow = broadcast(state, &event);
    for id in &slow {
        state.listeners.remove(id);
    }
    !slow.is_empty()
}

/// Sends `event` to every stream; gives the ids of those that could not take it.
fn broadcast(state: &State, event: &PriceEvent) -> Vec<u64> {
    let message = wire::sse(event);
    state
        .listeners
        .iter()
        .filter(|(_, listener)| listener.tx.try_send(message.clone()).is_err())
        .map(|(id, _)| *id)
        .collect()
}

/// Keeps the last values of what is wanted, and of others up to
/// [`CACHE_MOST`].
fn prune(cache: &mut BTreeMap<InstrumentId, Quote>, union: &BTreeMap<InstrumentId, Detail>) {
    if cache.len() <= CACHE_MOST {
        return;
    }
    cache.retain(|instrument, _| union.contains_key(instrument));
}
