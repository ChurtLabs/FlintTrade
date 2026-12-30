//! Upstox's word that an order changed: its portfolio feed, through the SDK.

use std::sync::Arc;
use std::time::Duration;

use tokio::runtime::Handle;
use tokio::sync::Notify;
use upstox_client::feeder::PortfolioDataStreamer;

use super::UpstoxAccount;
use crate::account::{Call, ReadError};
use crate::news::{Bell, OrderNews};
use crate::signin::BrokerSession;

impl OrderNews for UpstoxAccount {
    fn listen<'a>(&'a self, session: &'a BrokerSession, bell: Bell) -> Call<'a, (), ReadError> {
        Box::pin(async move {
            let mut configuration = self.configuration.clone();
            configuration.oauth_access_token = Some(session.token.expose_secret().to_owned());
            let feed = Feed(PortfolioDataStreamer::new(
                configuration,
                true,
                false,
                false,
                true,
            ));
            // Whoever listens decides when to try again.
            feed.0.auto_reconnect(false, Duration::ZERO, 0);
            let connected = bell.clone();
            feed.0.on_open(move || connected.ring());
            feed.0.on_message(move |_| bell.ring());
            let lost = Arc::new(Notify::new());
            let closed = Arc::clone(&lost);
            feed.0.on_close(move |_, _| closed.notify_one());
            feed.0.connect().await.map_err(|error| {
                if error.is_unauthorized() {
                    ReadError::SignInNeeded
                } else {
                    ReadError::NoAnswer
                }
            })?;
            lost.notified().await;
            Err(ReadError::NoAnswer)
        })
    }
}

/// The SDK's connection runs on a task of its own, which this ends.
struct Feed(PortfolioDataStreamer);

impl Drop for Feed {
    fn drop(&mut self) {
        let feed = self.0.clone();
        if let Ok(runtime) = Handle::try_current() {
            runtime.spawn(async move { feed.disconnect().await });
        }
    }
}
