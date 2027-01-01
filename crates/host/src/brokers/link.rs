//! The price service's way to an account's token: from the session held here
//! for a broker signed in to here, and from Flask for the others.

use std::sync::Arc;

use bytes::Bytes;
use flinttrade_brokers::{BrokerSession, ReadError};
use flinttrade_engine::session::TokenVerifier;
use serde_json::json;

use super::{Accounts, desk_allowed};
use crate::link::{
    AccessToken, AccountRef, DeskSession, EngineLink, FeedCredential, KeptSessions, LinkFuture,
    LinkRefusal,
};
use crate::prices::hub::Clock;

/// [`EngineLink`] over [`Accounts`], with Flask's link behind it.
pub struct BrokerLink {
    accounts: Arc<Accounts>,
    verifier: Arc<dyn TokenVerifier>,
    clock: Arc<dyn Clock>,
    flask: Arc<dyn EngineLink>,
}

impl std::fmt::Debug for BrokerLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrokerLink").finish_non_exhaustive()
    }
}

fn unavailable() -> LinkRefusal {
    LinkRefusal::Refused {
        status: 409,
        code: Some("account_read_unavailable".to_owned()),
    }
}

fn credential(session: &BrokerSession) -> FeedCredential {
    FeedCredential {
        token: AccessToken::new(session.token.expose_secret()),
        user: session.user_id.clone(),
        expires_at: session.expires_at.unix_timestamp(),
    }
}

impl BrokerLink {
    /// A link over `accounts`, asking `flask` about every other broker.
    #[must_use]
    pub fn new(
        accounts: Arc<Accounts>,
        verifier: Arc<dyn TokenVerifier>,
        clock: Arc<dyn Clock>,
        flask: Arc<dyn EngineLink>,
    ) -> Self {
        Self {
            accounts,
            verifier,
            clock,
            flask,
        }
    }

    fn check(&self, desk: &DeskSession) -> Result<(), LinkRefusal> {
        desk_allowed(self.verifier.as_ref(), desk).map_err(|(status, code)| LinkRefusal::Refused {
            status: status.as_u16(),
            code: Some(code.to_owned()),
        })
    }

    /// The session of `account`, brought back from the vault if need be.
    async fn session(&self, account: &AccountRef) -> Result<Arc<BrokerSession>, LinkRefusal> {
        self.accounts.wake().await;
        self.accounts.session(account).ok_or_else(unavailable)
    }
}

impl EngineLink for BrokerLink {
    fn feed_session<'a>(
        &'a self,
        desk: &'a DeskSession,
        account: &'a AccountRef,
    ) -> LinkFuture<'a, FeedCredential> {
        if self.accounts.broker(&account.adapter).is_none() {
            return self.flask.feed_session(desk, account);
        }
        Box::pin(async move {
            self.check(desk)?;
            let session = self.session(account).await?;
            Ok(credential(&session))
        })
    }

    fn feed_instruments<'a>(
        &'a self,
        desk: &'a DeskSession,
        account: &'a AccountRef,
        underlying: &'a str,
    ) -> LinkFuture<'a, Bytes> {
        let Some(broker) = self.accounts.broker(&account.adapter) else {
            return self.flask.feed_instruments(desk, account, underlying);
        };
        Box::pin(async move {
            self.check(desk)?;
            let session = self.session(account).await?;
            let today = self.clock.now().date();
            let name = underlying.trim().to_uppercase();
            let contracts = broker.index_contracts(&session, &name, today).await;
            match contracts {
                Ok(contracts) => Ok(Bytes::from(
                    json!({"status": "ok", "data": contracts}).to_string(),
                )),
                Err(ReadError::Unsupported) => Err(LinkRefusal::Refused {
                    status: 400,
                    code: Some("account_read_invalid".to_owned()),
                }),
                Err(why) => {
                    if why == ReadError::SignInNeeded {
                        self.accounts.ended(account, &session);
                    }
                    Err(unavailable())
                }
            }
        })
    }

    fn kept_sessions(&self) -> KeptSessions<'_> {
        Box::pin(async {
            self.accounts.wake().await;
            let sessions = self.accounts.signed_in().into_iter();
            Some(
                sessions
                    .map(|(account, session)| (account, credential(&session)))
                    .collect(),
            )
        })
    }
}
