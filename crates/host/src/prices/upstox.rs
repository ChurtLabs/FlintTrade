//! Upstox's prices, through its official SDK.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use flinttrade_feed::decode::decode_response;
use flinttrade_feed::model::InstrumentId;
use flinttrade_feed::subscribe::{
    Method, Mode, Subscriptions, check_limits, instrument_for, key_for,
};
use upstox_client::apis::configuration::Configuration;
use upstox_client::feeder::proto::FeedResponse;
use upstox_client::feeder::{FeederError, MarketDataStreamerV3, Mode as SdkMode};

use super::source::{EventSink, FeedConnection, FeedConnector, Feeds, SourceEvent, Unfit, Wants};
use crate::link::{AccessToken, FeedCredential};

/// Upstox's adapter code.
pub const ADAPTER: &str = "upstox";

/// One open (or opening) Upstox socket, in Upstox's own keys and modes.
pub trait KeySocket: Send + Sync {
    /// The keys the socket holds, each in its mode, as its client tracks
    /// them (and replays after a reconnect).
    fn held(&self) -> BTreeMap<String, Mode>;
    /// Subscribes `keys` in `mode`; false when the socket is not open.
    fn subscribe(&self, keys: &[String], mode: Mode) -> bool;
    /// Moves held `keys` to `mode`; false when the socket is not open.
    fn change_mode(&self, keys: &[String], mode: Mode) -> bool;
    /// Stops `keys`; false when the socket is not open.
    fn unsubscribe(&self, keys: &[String]) -> bool;
    /// Closes the socket for good, without reconnecting.
    fn close(&self);
}

/// Opens Upstox sockets.
pub trait KeyConnector: Send + Sync + 'static {
    /// Opens a socket with `token`; its events go to `sink`.
    fn open(&self, token: &AccessToken, sink: EventSink) -> Box<dyn KeySocket>;
}

/// The event one of Upstox's messages is; `None` for one that carries
/// nothing FlintTrade reads.
#[must_use]
pub fn heard(response: &FeedResponse) -> Option<SourceEvent> {
    decode_response(response).map(|frame| SourceEvent::Frame(Box::new(frame)))
}

/// Upstox's feed over `sockets`: FlintTrade's instruments and details in its
/// keys and modes, within its limits.
pub struct UpstoxFeed<C: ?Sized>(Arc<C>);

impl<C: KeyConnector + ?Sized> UpstoxFeed<C> {
    /// The feed over `sockets`.
    #[must_use]
    pub const fn new(sockets: Arc<C>) -> Self {
        Self(sockets)
    }
}

impl<C: KeyConnector> UpstoxFeed<C> {
    /// Upstox's prices and no other broker's.
    #[must_use]
    pub fn only(sockets: Arc<C>) -> Feeds {
        Feeds::default().with(ADAPTER, Arc::new(Self::new(sockets)))
    }
}

struct Held(Box<dyn KeySocket>);

fn keys(wants: &Wants) -> Result<BTreeMap<String, Mode>, Unfit> {
    wants
        .iter()
        .map(|(instrument, detail)| {
            key_for(instrument)
                .map(|key| (key, Mode::for_detail(*detail)))
                .map_err(|_| Unfit::Unsupported(instrument.clone()))
        })
        .collect()
}

impl<C: KeyConnector + ?Sized> FeedConnector for UpstoxFeed<C> {
    fn fits(&self, wants: &Wants) -> Result<(), Unfit> {
        check_limits(&keys(wants)?).map_err(|_| Unfit::OverLimit)
    }

    fn open(&self, credential: &FeedCredential, sink: EventSink) -> Box<dyn FeedConnection> {
        Box::new(Held(self.0.open(&credential.token, sink)))
    }
}

impl FeedConnection for Held {
    fn hold(&self, wants: &Wants) -> Vec<InstrumentId> {
        let mut stopped = Vec::new();
        let plan = keys(wants)
            .ok()
            .and_then(|keys| Subscriptions::from_held(self.0.held()).plan(&keys).ok());
        for request in plan.unwrap_or_default() {
            let sent = match (request.method, request.mode) {
                (Method::Unsubscribe, _) => self.0.unsubscribe(&request.keys),
                (Method::ChangeMode, Some(mode)) => self.0.change_mode(&request.keys, mode),
                (Method::Subscribe, Some(mode)) => self.0.subscribe(&request.keys, mode),
                (Method::ChangeMode | Method::Subscribe, None) => true,
            };
            if !sent {
                break;
            }
            if request.method == Method::Unsubscribe {
                let keys = request.keys.iter();
                stopped.extend(keys.filter_map(|key| instrument_for(key).ok()));
            }
        }
        stopped
    }

    fn close(&self) {
        self.0.close();
    }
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

impl KeyConnector for UpstoxConnector {
    fn open(&self, token: &AccessToken, sink: EventSink) -> Box<dyn KeySocket> {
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
            if let Some(event) = heard(response) {
                message.send(event);
            }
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

impl KeySocket for UpstoxConnection {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_attempt_number() {
        assert_eq!(attempt("Auto reconnect attempt 2/5"), 2);
        assert_eq!(attempt("something else"), 0);
    }
}
