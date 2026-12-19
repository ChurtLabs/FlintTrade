//! Where prices come from: a broker's market data connection behind a
//! trait, so the hub is tested with a fake one and run with the Upstox SDK.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use flinttrade_feed::subscribe::Mode;
use tokio::sync::mpsc;
use upstox_client::apis::configuration::Configuration;
use upstox_client::feeder::proto::FeedResponse;
use upstox_client::feeder::{FeederError, MarketDataStreamerV3, Mode as SdkMode};

use crate::link::AccessToken;

/// What a connection tells its hub. Never a credential or a broker's error
/// text.
#[derive(Debug, Clone, PartialEq)]
pub enum SourceEvent {
    /// The socket opened (or opened again after a reconnect).
    Open,
    /// One market data message.
    Message(Box<FeedResponse>),
    /// The socket was lost and the client is trying again.
    Reconnecting {
        /// Which attempt.
        attempt: u32,
    },
    /// The broker refused the access token (HTTP 401). The client does not
    /// retry.
    Rejected,
    /// The client gave up: the first connect failed, or its retries ran out.
    Stopped,
}

/// Where a connection's events go, marked with the connection's generation
/// so a hub ignores a closed connection's late events.
#[derive(Clone, Debug)]
pub struct EventSink {
    generation: u64,
    tx: mpsc::UnboundedSender<(u64, SourceEvent)>,
}

impl EventSink {
    /// A sink for connection `generation`.
    #[must_use]
    pub fn new(generation: u64, tx: mpsc::UnboundedSender<(u64, SourceEvent)>) -> Self {
        Self { generation, tx }
    }

    /// Passes an event on; nothing when the hub is gone.
    pub fn send(&self, event: SourceEvent) {
        let _ = self.tx.send((self.generation, event));
    }
}

/// One open (or opening) broker connection.
pub trait FeedConnection: Send + Sync {
    /// The keys the connection holds, each in its mode, as its client tracks
    /// them (and replays after a reconnect).
    fn held(&self) -> BTreeMap<String, Mode>;
    /// Subscribes `keys` in `mode`; false when the socket is not open.
    fn subscribe(&self, keys: &[String], mode: Mode) -> bool;
    /// Moves held `keys` to `mode`; false when the socket is not open.
    fn change_mode(&self, keys: &[String], mode: Mode) -> bool;
    /// Stops `keys`; false when the socket is not open.
    fn unsubscribe(&self, keys: &[String]) -> bool;
    /// Closes the connection for good, without reconnecting.
    fn close(&self);
}

/// Opens broker connections.
pub trait FeedConnector: Send + Sync + 'static {
    /// Opens a connection with `token`; its events go to `sink`.
    fn open(&self, token: &AccessToken, sink: EventSink) -> Box<dyn FeedConnection>;
}

/// Upstox's V3 market data feed through its official SDK
/// (`upstox_client::feeder::MarketDataStreamerV3`): the SDK authorizes with
/// the token, opens the socket, replays the held keys after a reconnect and
/// retries an abnormal close `retries` times, `interval` apart.
#[derive(Debug, Clone)]
pub struct UpstoxConnector {
    /// Time between reconnect attempts.
    pub interval: Duration,
    /// Reconnect attempts before the SDK gives up.
    pub retries: u32,
}

impl Default for UpstoxConnector {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(2),
            retries: 5,
        }
    }
}

struct UpstoxConnection {
    streamer: MarketDataStreamerV3,
    closed: Arc<AtomicBool>,
}

/// The attempt number in the SDK's "Auto reconnect attempt 2/5".
fn attempt(text: &str) -> u32 {
    text.rsplit(' ')
        .next()
        .and_then(|part| part.split('/').next())
        .and_then(|number| number.parse().ok())
        .unwrap_or(0)
}

impl FeedConnector for UpstoxConnector {
    fn open(&self, token: &AccessToken, sink: EventSink) -> Box<dyn FeedConnection> {
        let mut configuration = Configuration::new();
        configuration.oauth_access_token = Some(token.expose().to_owned());
        let streamer =
            MarketDataStreamerV3::new(configuration, Vec::<String>::new(), SdkMode::Ltpc);
        streamer.auto_reconnect(true, self.interval, self.retries);
        // Each callback passes only what happened; never the error's text,
        // which may quote what the broker answered.
        let open = sink.clone();
        streamer.on_open(move || open.send(SourceEvent::Open));
        let message = sink.clone();
        streamer.on_message(move |response| {
            message.send(SourceEvent::Message(Box::new(response.clone())));
        });
        let reconnecting = sink.clone();
        streamer.on_reconnecting(move |text| {
            reconnecting.send(SourceEvent::Reconnecting {
                attempt: attempt(text),
            });
        });
        let error = sink.clone();
        streamer.on_error(move |failure: &FeederError| {
            if failure.is_unauthorized() {
                error.send(SourceEvent::Rejected);
            }
        });
        let stopped = sink.clone();
        streamer.on_auto_reconnect_stopped(move |_| stopped.send(SourceEvent::Stopped));
        let connecting = streamer.clone();
        let closed = Arc::new(AtomicBool::new(false));
        let closed_early = Arc::clone(&closed);
        tokio::spawn(async move {
            match connecting.connect().await {
                // Closed while it was still connecting: close what opened.
                Ok(()) if closed_early.load(Ordering::SeqCst) => connecting.disconnect().await,
                Ok(()) => {}
                Err(failure) => sink.send(if failure.is_unauthorized() {
                    SourceEvent::Rejected
                } else {
                    SourceEvent::Stopped
                }),
            }
        });
        Box::new(UpstoxConnection { streamer, closed })
    }
}

impl FeedConnection for UpstoxConnection {
    fn held(&self) -> BTreeMap<String, Mode> {
        self.streamer
            .subscriptions()
            .into_iter()
            .filter_map(|(mode, keys)| Mode::from_sdk(mode).map(|mode| (mode, keys)))
            .flat_map(|(mode, keys)| keys.into_iter().map(move |key| (key, mode)))
            .collect()
    }

    fn subscribe(&self, keys: &[String], mode: Mode) -> bool {
        self.streamer
            .subscribe(keys.iter().cloned(), mode.sdk())
            .is_ok()
    }

    fn change_mode(&self, keys: &[String], mode: Mode) -> bool {
        self.streamer
            .change_mode(keys.iter().cloned(), mode.sdk())
            .is_ok()
    }

    fn unsubscribe(&self, keys: &[String]) -> bool {
        self.streamer.unsubscribe(keys.iter().cloned()).is_ok()
    }

    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let streamer = self.streamer.clone();
        // Forget the keys too, so nothing replays if anything reopens it.
        streamer.clear_subscriptions();
        tokio::spawn(async move { streamer.disconnect().await });
    }
}

/// A connector shared between hubs.
pub type SharedConnector = Arc<dyn FeedConnector>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_attempt_number() {
        assert_eq!(attempt("Auto reconnect attempt 2/5"), 2);
        assert_eq!(attempt("something else"), 0);
    }
}
