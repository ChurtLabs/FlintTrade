//! Signing in to a broker, the same way for every broker.
//!
//! A broker lists its [`Way`]s in. [`begin`](BrokerSignIn::begin) either
//! gives a page of the broker's to open, or signs in at once.
//! [`finish`](BrokerSignIn::finish) takes what the broker sent back to
//! FlintTrade's own address. Both end in a [`BrokerSession`].
//!
//! A sign-in that failed says whether the broker refused it or whether it
//! may have gone through ([`SignInError::is_refusal`]): most brokers' codes
//! work once, so an answer that got lost is never tried again.

use std::collections::BTreeMap;

use flinttrade_core::brokers::Broker;
use flinttrade_core::ist::IstDateTime;
use time::{OffsetDateTime, Time};

use crate::account::Call;
use crate::secret::AccessToken;

/// A key, password or token a person gave, never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Wraps `text`.
    #[must_use]
    pub const fn new(text: String) -> Self {
        Self(text)
    }

    /// The text, for the broker or the vault and nothing else.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// What a person gave for a sign-in, by [`Field::name`].
pub type Given = BTreeMap<String, Secret>;

/// One thing a way in asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Field {
    /// Its name.
    pub name: &'static str,
    /// Whether to hide it on screen.
    pub hidden: bool,
    /// Whether it is good for one sign-in only, so not kept in the vault.
    pub once: bool,
}

/// One way to sign in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Way {
    /// Its code, such as `browser`.
    pub code: &'static str,
    /// What it asks for.
    pub fields: &'static [Field],
}

/// A signed-in account, held in memory; the vault keeps what makes it.
#[derive(Debug)]
pub struct BrokerSession {
    /// The broker's own id for the user.
    pub user_id: String,
    /// The access token.
    pub token: AccessToken,
    /// Whether the broker lets it read but not trade.
    pub read_only: bool,
    /// When it ends.
    pub expires_at: OffsetDateTime,
}

/// What a sign-in needs next.
#[derive(Debug)]
pub enum Step {
    /// A page of the broker's for the person to open. The broker then sends
    /// them back to FlintTrade.
    Open {
        /// Its address. It holds no secret.
        url: String,
    },
    /// Nothing: signed in.
    Done(BrokerSession),
}

/// Why a sign-in did not give a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInError {
    /// The broker has no such way in.
    UnknownWay,
    /// A field was left out or blank.
    Missing(&'static str),
    /// The person came back without the broker's code: they closed the page
    /// or said no.
    Cancelled,
    /// The pasted token is not one of this broker's.
    BadToken,
    /// The pasted token has already ended.
    Expired,
    /// The broker refused.
    Refused {
        /// The broker's code, or the HTTP status when it gave none.
        broker_code: String,
    },
    /// No answer that could be read: the broker may have signed the person
    /// in all the same.
    Unknown,
}

impl SignInError {
    /// The stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::UnknownWay => "unknown_way",
            Self::Missing(_) => "field_missing",
            Self::Cancelled => "cancelled",
            Self::BadToken => "bad_token",
            Self::Expired => "token_expired",
            Self::Refused { .. } => "refused",
            Self::Unknown => "outcome_unknown",
        }
    }

    /// Whether it is certain that no session was made.
    #[must_use]
    pub const fn is_refusal(&self) -> bool {
        !matches!(self, Self::Unknown)
    }
}

impl std::fmt::Display for SignInError {
    // A diagnostic for logs, not UI text.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing(field) => write!(f, "field_missing ({field})"),
            Self::Refused { broker_code } => write!(f, "refused (broker code {broker_code})"),
            other => f.write_str(other.code()),
        }
    }
}

impl std::error::Error for SignInError {}

/// How a broker signs people in.
pub trait BrokerSignIn: Send + Sync {
    /// The broker.
    fn broker(&self) -> Broker;

    /// The ways in, best first.
    fn ways(&self) -> &'static [Way];

    /// Whether the broker brings back the `state` a page was opened with. For
    /// one that does not, the caller takes the way back as the answer to the
    /// last page it opened there.
    fn returns_state(&self) -> bool {
        true
    }

    /// Starts signing in by `way` with what was `given`. The broker sends
    /// the person back to `redirect` with `state`.
    fn begin<'a>(
        &'a self,
        way: &'a str,
        given: &'a Given,
        redirect: &'a str,
        state: &'a str,
        now: OffsetDateTime,
    ) -> Call<'a, Step, SignInError>;

    /// Finishes with the query the broker sent the person back with. The
    /// caller has checked its `state`.
    fn finish<'a>(
        &'a self,
        way: &'a str,
        given: &'a Given,
        redirect: &'a str,
        returned: &'a [(String, String)],
        now: OffsetDateTime,
    ) -> Call<'a, BrokerSession, SignInError>;
}

/// The field `name` of `given`, trimmed.
///
/// # Errors
///
/// [`SignInError::Missing`] when it is absent or blank.
pub fn required<'a>(given: &'a Given, name: &'static str) -> Result<&'a str, SignInError> {
    given
        .get(name)
        .map(|value| value.expose().trim())
        .filter(|value| !value.is_empty())
        .ok_or(SignInError::Missing(name))
}

/// The next time after `now` that the clock in India shows `at`: when a
/// broker that ends every session at one time of day ends this one.
pub(crate) fn next(at: Time, now: OffsetDateTime) -> OffsetDateTime {
    let now = IstDateTime::from_offset(now);
    let today = IstDateTime::new(now.date(), at).as_offset();
    if now.as_offset() < today {
        today
    } else {
        today + time::Duration::DAY
    }
}
