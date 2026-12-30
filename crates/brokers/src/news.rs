//! Word from a broker that an order changed.
//!
//! Some brokers hold a connection open and send a message on it when an
//! order of the account fills, is refused or is cancelled. FlintTrade takes
//! that only as a bell: it says when to look, never what happened. What
//! happened is still read from the account's own books, so a message that is
//! late, sent twice, lost or misread changes nothing but when they are read.
//! They are read on a clock as well, whether or not the bell ever rings.

use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use tokio::time::{Instant, interval_at, timeout, timeout_at};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error, Message};

use crate::account::{Call, ReadError};
use crate::signin::BrokerSession;

/// Rung when an order of the account may have changed. It is called on the
/// connection's own task, so it must not block.
#[derive(Clone)]
pub struct Bell(Arc<dyn Fn() + Send + Sync>);

impl Bell {
    /// One that calls `ring`.
    #[must_use]
    pub fn new(ring: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Arc::new(ring))
    }

    /// Rings it.
    pub fn ring(&self) {
        (self.0)();
    }
}

impl std::fmt::Debug for Bell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Bell")
    }
}

/// Listening for changes to an account's orders. A broker that sends none
/// keeps the answer here.
pub trait OrderNews: Send + Sync {
    /// Rings `bell` once connected, as something may have changed before,
    /// and then with every message about an order. It answers only when the
    /// connection is lost: [`ReadError::Unsupported`] where the broker has
    /// none, [`ReadError::SignInNeeded`] where it refused the session.
    /// Dropping it closes the connection.
    fn listen<'a>(&'a self, _session: &'a BrokerSession, _bell: Bell) -> Call<'a, (), ReadError> {
        Box::pin(async { Err(ReadError::Unsupported) })
    }
}

/// The longest a connection may take to open.
const CONNECT_LIMIT: Duration = Duration::from_secs(15);
/// How often the broker is asked whether it is still there.
const PING: Duration = Duration::from_secs(30);
/// How long a connection may say nothing at all, not even that it is there.
const QUIET: Duration = Duration::from_secs(75);

/// The WebSocket address of the site `base`.
pub(crate) fn socket_of(base: &str) -> String {
    // https becomes wss.
    base.replacen("http", "ws", 1)
}

/// Opens a connection with `request`, says `hello`, and rings `bell` then and
/// for every text `about_an_order` finds to be about one.
pub(crate) async fn hear(
    request: impl IntoClientRequest + Unpin + Send,
    hello: String,
    about_an_order: fn(&str) -> bool,
    bell: Bell,
) -> Result<(), ReadError> {
    // Never the error's own words: they may quote what was sent.
    let lost = |_: Error| ReadError::NoAnswer;
    let opening = tokio_tungstenite::connect_async(request);
    let (mut socket, _) = timeout(CONNECT_LIMIT, opening)
        .await
        .map_err(|_| ReadError::NoAnswer)?
        .map_err(|error| match error {
            Error::Http(answer) if matches!(answer.status().as_u16(), 401 | 403) => {
                ReadError::SignInNeeded
            }
            error => lost(error),
        })?;
    socket.send(Message::text(hello)).await.map_err(lost)?;
    bell.ring();
    let mut ping = interval_at(Instant::now() + PING, PING);
    let mut heard = Instant::now();
    loop {
        tokio::select! {
            _ = ping.tick() => {
                socket.send(Message::Ping(Vec::new().into())).await.map_err(lost)?;
            }
            said = timeout_at(heard + QUIET, socket.next()) => {
                let said = said.map_err(|_| ReadError::NoAnswer)?;
                heard = Instant::now();
                match said {
                    Some(Ok(Message::Text(text))) if about_an_order(&text) => bell.ring(),
                    Some(Ok(Message::Close(_)) | Err(_)) | None => return Err(ReadError::NoAnswer),
                    Some(Ok(_)) => {}
                }
            }
        }
    }
}
