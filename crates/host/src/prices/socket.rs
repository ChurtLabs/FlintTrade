//! One broker's price socket, kept open: what every broker FlintTrade talks
//! to without an SDK needs, whatever it says on the wire.
//!
//! A broker's own file says where the socket is, what to send and how to read
//! an answer ([`Talk`]). Here it is opened, told what to stream as that
//! changes, kept alive, and opened again when it is lost: [`Pace::retries`]
//! times, [`Pace::interval`] apart, before the hub is told it stopped.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use flinttrade_feed::model::{Detail, Frame, FrameKind, InstrumentId, Quote};
use futures_util::{SinkExt as _, StreamExt as _};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::time::{Instant, interval_at, timeout, timeout_at};
use tokio_tungstenite::tungstenite::handshake::client::Request;
use tokio_tungstenite::tungstenite::{Error, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use super::hub::Clock;
use super::keys::FeedNames;
use super::source::{EventSink, FeedConnection, SourceEvent, Wants};

/// The longest a socket may take to open.
const CONNECT_LIMIT: Duration = Duration::from_secs(15);
/// How often the broker is asked whether it is still there.
const PING: Duration = Duration::from_secs(20);
/// How long a socket may say nothing at all, not even that it is there.
const QUIET: Duration = Duration::from_secs(60);
/// How often an instrument with no name yet is looked up again.
const LOOK_AGAIN: Duration = Duration::from_secs(3);
/// A socket that worked this long starts its count of retries again.
const STEADY: Duration = Duration::from_secs(30);

/// How a lost socket is tried again.
#[derive(Debug, Clone, Copy)]
pub struct Pace {
    /// Time between attempts.
    pub interval: Duration,
    /// Attempts before giving up.
    pub retries: u32,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(2),
            retries: 5,
        }
    }
}

/// An instrument as the broker's feed names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    /// The instrument.
    pub instrument: InstrumentId,
    /// The broker's name for it.
    pub key: String,
    /// The detail it is wanted in.
    pub detail: Detail,
}

/// What one socket streams, by the broker's names.
#[derive(Debug, Default)]
pub struct Book(HashMap<String, Named>);

impl Book {
    /// The instrument the broker calls `key`, while it is streamed.
    #[must_use]
    pub fn of(&self, key: &str) -> Option<&Named> {
        self.0.get(key)
    }
}

/// What a broker's message comes to.
#[derive(Debug, Clone, PartialEq)]
pub enum Heard {
    /// The broker took the sign-in: instruments can be asked for.
    Ready,
    /// Prices.
    Quotes(Vec<Quote>),
    /// Something to answer with.
    Say(Message),
    /// The broker refused the sign-in.
    Rejected,
    /// The socket is to be opened again, as one that was lost.
    Again,
    /// The broker ended it for good, for a reason that is not the sign-in.
    Over,
}

/// What came of asking a broker for what its socket needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prepared {
    /// The socket can be opened.
    Yes,
    /// The broker refused the sign-in.
    Refused,
    /// It did not answer, or not with anything that can be used.
    NotNow,
}

/// What one broker says and hears on its socket.
pub trait Talk: Send + 'static {
    /// Asks the broker for what the socket needs, where that is more than
    /// the account's own sign-in.
    fn prepare(&mut self) -> impl Future<Output = Prepared> + Send {
        std::future::ready(Prepared::Yes)
    }
    /// Where to connect; `None` when the sign-in cannot make one.
    fn request(&self) -> Option<Request>;
    /// What is said first. A broker that says nothing back to it is ready
    /// at once ([`Talk::READY_AT_ONCE`]).
    fn hello(&mut self) -> Vec<Message> {
        Vec::new()
    }
    /// Whether instruments can be asked for as soon as the socket is open.
    const READY_AT_ONCE: bool;
    /// What to send to stop `stop` and then stream `start`. A change of
    /// detail is in both.
    fn asks(&mut self, stop: &[Named], start: &[Named]) -> Vec<Message>;
    /// Reads one message.
    fn hears(&mut self, said: &Message, book: &Book) -> Vec<Heard>;
    /// What to say to keep the socket open, and how often, where a plain
    /// ping is not enough.
    fn beat(&self) -> Option<(Duration, Message)> {
        None
    }
}

struct Connection {
    wants: watch::Sender<Wants>,
    stop: watch::Sender<bool>,
}

impl FeedConnection for Connection {
    fn hold(&self, wants: &Wants) -> Vec<InstrumentId> {
        let before = self.wants.send_replace(wants.clone());
        before
            .into_keys()
            .filter(|instrument| !wants.contains_key(instrument))
            .collect()
    }

    fn close(&self) {
        let _ = self.stop.send(true);
    }
}

/// Keeps a socket open for `talk` until the connection it gives is closed.
pub fn open<T: Talk>(
    talk: T,
    names: FeedNames,
    clock: Arc<dyn Clock>,
    pace: Pace,
    sink: EventSink,
) -> Box<dyn FeedConnection> {
    let (wants, wanted) = watch::channel(Wants::new());
    let (stop, mut stopped) = watch::channel(false);
    let line = Line {
        talk,
        names,
        clock,
        wanted,
        sink,
    };
    tokio::spawn(async move {
        tokio::select! {
            _ = stopped.wait_for(|stopped| *stopped) => {}
            () = line.keep(pace) => {}
        }
    });
    Box::new(Connection { wants, stop })
}

/// Why one socket ended.
enum End {
    /// Lost, after working for this long.
    Lost(Duration),
    /// The broker refused the sign-in.
    Rejected,
    /// The broker ended it for good.
    Over,
    /// Nobody wants it any more.
    Done,
}

struct Line<T> {
    talk: T,
    names: FeedNames,
    clock: Arc<dyn Clock>,
    wanted: watch::Receiver<Wants>,
    sink: EventSink,
}

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Which instruments have had their first message since they were asked for.
#[derive(Debug, Default)]
pub struct Fresh(BTreeSet<InstrumentId>);

impl Fresh {
    /// Forgets `instrument`, which is asked for again.
    pub fn forget(&mut self, instrument: &InstrumentId) {
        self.0.remove(instrument);
    }

    /// `quotes` as frames: the first of each instrument apart, as a snapshot.
    pub fn frames(&mut self, quotes: Vec<Quote>) -> Vec<Frame> {
        let (first, live): (Vec<Quote>, Vec<Quote>) = quotes
            .into_iter()
            .partition(|quote| self.0.insert(quote.instrument.clone()));
        [(FrameKind::Snapshot, first), (FrameKind::Live, live)]
            .into_iter()
            .filter(|(_, quotes)| !quotes.is_empty())
            .map(|(kind, quotes)| Frame {
                kind,
                sent_at: None,
                quotes,
                segments: Vec::new(),
                refused: Vec::new(),
            })
            .collect()
    }
}

/// What a socket streams now.
#[derive(Default)]
struct Streamed {
    held: BTreeMap<InstrumentId, Named>,
    book: Book,
    fresh: Fresh,
    unnamed: bool,
}

impl Streamed {
    /// What to stop and what to start for `wants`, by the names known now.
    fn change(
        &mut self,
        wants: &Wants,
        name: impl Fn(&InstrumentId) -> Option<String>,
    ) -> (Vec<Named>, Vec<Named>) {
        let mut stop = Vec::new();
        self.held.retain(|instrument, named| {
            let kept = wants.get(instrument) == Some(&named.detail);
            if !kept {
                stop.push(named.clone());
            }
            kept
        });
        let mut start = Vec::new();
        self.unnamed = false;
        for (instrument, detail) in wants {
            if self.held.contains_key(instrument) {
                continue;
            }
            let Some(key) = name(instrument) else {
                self.unnamed = true;
                continue;
            };
            start.push(Named {
                instrument: instrument.clone(),
                key,
                detail: *detail,
            });
        }
        for gone in &stop {
            self.book.0.remove(&gone.key);
            self.fresh.forget(&gone.instrument);
        }
        for named in &start {
            self.book.0.insert(named.key.clone(), named.clone());
            self.held.insert(named.instrument.clone(), named.clone());
        }
        (stop, start)
    }
}

impl<T: Talk> Line<T> {
    async fn keep(mut self, pace: Pace) {
        let mut attempt = 0;
        loop {
            match self.once().await {
                End::Done => return,
                End::Rejected => return self.sink.send(SourceEvent::Rejected),
                End::Over => return self.sink.send(SourceEvent::Stopped),
                End::Lost(worked) if worked >= STEADY => attempt = 0,
                End::Lost(_) => {}
            }
            attempt += 1;
            if attempt > pace.retries {
                return self.sink.send(SourceEvent::Stopped);
            }
            self.sink.send(SourceEvent::Reconnecting { attempt });
            tokio::time::sleep(pace.interval).await;
        }
    }

    async fn once(&mut self) -> End {
        let lost = End::Lost(Duration::ZERO);
        match self.talk.prepare().await {
            Prepared::Yes => {}
            Prepared::Refused => return End::Rejected,
            Prepared::NotNow => return lost,
        }
        let Some(request) = self.talk.request() else {
            return End::Rejected;
        };
        // Never the error's own words: they may quote what was sent.
        let opening = tokio_tungstenite::connect_async(request);
        let mut socket = match timeout(CONNECT_LIMIT, opening).await {
            Ok(Ok((socket, _))) => socket,
            Ok(Err(Error::Http(answer))) if matches!(answer.status().as_u16(), 401 | 403) => {
                return End::Rejected;
            }
            Ok(Err(_)) | Err(_) => return lost,
        };
        for message in self.talk.hello() {
            if socket.send(message).await.is_err() {
                return lost;
            }
        }
        let opened = Instant::now();
        match self.stream(&mut socket).await {
            End::Lost(_) => End::Lost(opened.elapsed()),
            end => end,
        }
    }

    async fn stream(&mut self, socket: &mut Socket) -> End {
        const LOST: End = End::Lost(Duration::ZERO);
        let mut streamed = Streamed::default();
        let mut ready = T::READY_AT_ONCE;
        if ready {
            self.sink.send(SourceEvent::Open);
            if !self.ask(socket, &mut streamed).await {
                return LOST;
            }
        }
        let mut look = interval_at(Instant::now() + LOOK_AGAIN, LOOK_AGAIN);
        let (every, beat) = self
            .talk
            .beat()
            .unwrap_or_else(|| (PING, Message::Ping(Vec::new().into())));
        let mut beats = interval_at(Instant::now() + every, every);
        let mut heard = Instant::now();
        loop {
            tokio::select! {
                changed = self.wanted.changed() => {
                    if changed.is_err() {
                        return End::Done;
                    }
                    if ready && !self.ask(socket, &mut streamed).await {
                        return LOST;
                    }
                }
                _ = look.tick(), if ready && streamed.unnamed => {
                    if !self.ask(socket, &mut streamed).await {
                        return LOST;
                    }
                }
                _ = beats.tick() => {
                    if socket.send(beat.clone()).await.is_err() {
                        return LOST;
                    }
                }
                said = timeout_at(heard + QUIET, socket.next()) => {
                    let Ok(Some(Ok(said))) = said else {
                        return LOST;
                    };
                    heard = Instant::now();
                    if said.is_close() {
                        return LOST;
                    }
                    for one in self.talk.hears(&said, &streamed.book) {
                        match one {
                            Heard::Rejected => return End::Rejected,
                            Heard::Over => return End::Over,
                            Heard::Again => return LOST,
                            Heard::Say(answer) => {
                                if socket.send(answer).await.is_err() {
                                    return LOST;
                                }
                            }
                            Heard::Ready if ready => {}
                            Heard::Ready => {
                                ready = true;
                                self.sink.send(SourceEvent::Open);
                                if !self.ask(socket, &mut streamed).await {
                                    return LOST;
                                }
                            }
                            Heard::Quotes(quotes) => {
                                for frame in streamed.fresh.frames(quotes) {
                                    self.sink.send(SourceEvent::Frame(Box::new(frame)));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// Asks for what has changed; false when the socket is lost.
    async fn ask(&mut self, socket: &mut Socket, streamed: &mut Streamed) -> bool {
        let wants = self.wanted.borrow_and_update().clone();
        let now = self.clock.now();
        let names = Arc::clone(&self.names);
        let (stop, start) = streamed.change(&wants, |instrument| names(instrument, now));
        if stop.is_empty() && start.is_empty() {
            return true;
        }
        for message in self.talk.asks(&stop, &start) {
            if socket.send(message).await.is_err() {
                return false;
            }
        }
        true
    }
}
