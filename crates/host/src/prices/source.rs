//! Where prices come from: a broker's market data connection behind a
//! trait, so that a hub works the same whichever broker its account is at,
//! and is tested with a fake one.

use std::collections::BTreeMap;
use std::sync::Arc;

use flinttrade_feed::model::{Detail, Frame, InstrumentId};
use tokio::sync::mpsc;

use crate::link::FeedCredential;

/// Instruments and the detail each is wanted in.
pub type Wants = BTreeMap<InstrumentId, Detail>;

/// What a connection tells its hub. Never a credential or a broker's error
/// text.
#[derive(Debug, Clone, PartialEq)]
pub enum SourceEvent {
    /// The socket opened (or opened again after a reconnect).
    Open,
    /// One market data message, decoded.
    Frame(Box<Frame>),
    /// The socket was lost and the client is trying again.
    Reconnecting {
        /// Which attempt.
        attempt: u32,
    },
    /// The broker refused the sign-in. The client does not retry.
    Rejected,
    /// The client gave up: the first connect failed, or its retries ran out.
    Stopped,
}

/// Where a connection's events go, marked with the connection's generation
/// so a hub ignores a closed connection's late events.
#[derive(Clone, Debug)]
pub struct EventSink {
    generation: u64,
    prices_only: bool,
    tx: mpsc::UnboundedSender<(u64, SourceEvent)>,
}

impl EventSink {
    /// A sink for connection `generation`.
    #[must_use]
    pub fn new(generation: u64, tx: mpsc::UnboundedSender<(u64, SourceEvent)>) -> Self {
        Self {
            generation,
            prices_only: false,
            tx,
        }
    }

    /// The same for a broker's second socket, which adds to the first: its
    /// prices are passed on, and nothing of how it is doing.
    #[must_use]
    pub fn prices_only(&self) -> Self {
        Self {
            prices_only: true,
            ..self.clone()
        }
    }

    /// Passes an event on; nothing when the hub is gone.
    pub fn send(&self, event: SourceEvent) {
        if self.prices_only && !matches!(event, SourceEvent::Frame(_)) {
            return;
        }
        let _ = self.tx.send((self.generation, event));
    }
}

/// Why a broker cannot send what is wanted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unfit {
    /// The broker does not serve this instrument's exchange.
    Unsupported(InstrumentId),
    /// One connection cannot hold them all.
    OverLimit,
}

/// One open (or opening) broker connection.
pub trait FeedConnection: Send + Sync {
    /// Holds exactly `wants` from now on, each at its detail. A step that
    /// does not go through (the socket closed meanwhile) is asked again when
    /// it opens. Gives the instruments it stopped.
    fn hold(&self, wants: &Wants) -> Vec<InstrumentId>;
    /// Closes the connection for good, without reconnecting.
    fn close(&self);
}

/// Opens connections to one broker.
pub trait FeedConnector: Send + Sync + 'static {
    /// Whether one connection can hold `wants`.
    ///
    /// # Errors
    ///
    /// [`Unfit`], with the first reason found.
    fn fits(&self, wants: &Wants) -> Result<(), Unfit>;
    /// Whether the broker sends an option's IV and Greeks; where it does not,
    /// the hub works them out.
    fn gives_greeks(&self) -> bool {
        true
    }
    /// Opens a connection with `credential`; its events go to `sink`.
    fn open(&self, credential: &FeedCredential, sink: EventSink) -> Box<dyn FeedConnection>;
}

/// A connector shared between hubs.
pub type SharedConnector = Arc<dyn FeedConnector>;

/// The brokers prices can come from, each by its adapter code.
#[derive(Clone, Default)]
pub struct Feeds(BTreeMap<&'static str, SharedConnector>);

impl std::fmt::Debug for Feeds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

impl Feeds {
    /// These with `adapter`'s, in place of any it had.
    #[must_use]
    pub fn with(mut self, adapter: &'static str, connector: SharedConnector) -> Self {
        self.0.insert(adapter, connector);
        self
    }

    /// `adapter`'s connector; `None` for a broker that gives no prices here.
    #[must_use]
    pub fn of(&self, adapter: &str) -> Option<&SharedConnector> {
        self.0.get(adapter)
    }
}
