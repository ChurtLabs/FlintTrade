//! How the price service gets at a broker account: who asks, for which
//! account, and the sign-in it may use.
//!
//! What holds a secret here ([`AccessToken`], [`DeskSession`]) prints as `..`
//! in `Debug`, is kept in memory only and is never logged.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue};

/// The headers that carry the desk's FlintTrade session.
const SESSION_HEADERS: [&str; 3] = ["authorization", "x-flinttrade-token", "cookie"];
/// A broker account's access token, held in the host's memory only.
#[derive(Clone, PartialEq, Eq)]
pub struct AccessToken(Arc<str>);

impl AccessToken {
    /// Wraps a token.
    #[must_use]
    pub fn new(token: &str) -> Self {
        Self(token.into())
    }

    /// The token, for the broker's own client only.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken(..)")
    }
}

/// An account's sign-in: what its broker needs to open a price feed.
#[derive(Clone, PartialEq, Eq)]
pub struct FeedCredential {
    /// The account's access token.
    pub token: AccessToken,
    /// Who the broker says is signed in, where its feed asks for that too;
    /// empty when it is not known.
    pub user: String,
    /// When it expires, in seconds since the Unix epoch.
    pub expires_at: i64,
}

impl fmt::Debug for FeedCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FeedCredential")
            .field("token", &self.token)
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// The desk's FlintTrade session, as the headers it came in.
#[derive(Clone)]
pub struct DeskSession(Vec<(HeaderName, HeaderValue)>);

impl DeskSession {
    /// The session headers of a request; `None` when it carries none.
    #[must_use]
    pub fn from_headers(headers: &HeaderMap) -> Option<Self> {
        let carried: Vec<(HeaderName, HeaderValue)> = SESSION_HEADERS
            .iter()
            .flat_map(|name| {
                headers
                    .get_all(*name)
                    .iter()
                    .map(|value| (HeaderName::from_static(name), value.clone()))
            })
            .collect();
        (!carried.is_empty()).then_some(Self(carried))
    }

    /// The first value of one of its headers, such as `authorization`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&HeaderValue> {
        self.0
            .iter()
            .find(|(header, _)| header.as_str().eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
    }
}

impl fmt::Debug for DeskSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DeskSession(..)")
    }
}

/// A broker account by FlintTrade's adapter and account ids: `upstox/main`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AccountRef {
    /// The adapter: `upstox`.
    pub adapter: String,
    /// The account id within it.
    pub account: String,
}

impl AccountRef {
    /// Reads `adapter/account`: the adapter in lower-case letters, digits
    /// and `_`, up to 32; the account up to 128 characters with no `/` or
    /// control character.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (adapter, account) = text.split_once('/')?;
        let adapter_ok = (1..=32).contains(&adapter.len())
            && adapter
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        let account_ok = (1..=128).contains(&account.chars().count())
            && account.trim() == account
            && !account.chars().any(|c| c.is_control() || c == '/');
        (adapter_ok && account_ok).then(|| Self {
            adapter: adapter.to_owned(),
            account: account.to_owned(),
        })
    }

    /// The account a request removes, if it is one that does: `DELETE
    /// /api/v1/native/accounts/<adapter>/<account>`.
    #[must_use]
    pub fn removed_by(method: &http::Method, path: &str) -> Option<Self> {
        if method != http::Method::DELETE {
            return None;
        }
        let named = path.strip_prefix("/api/v1/native/accounts/")?;
        let (adapter, account) = named.split_once('/')?;
        Self::parse(&format!("{adapter}/{}", decode(account, false)?))
    }
}

impl fmt::Display for AccountRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.adapter, self.account)
    }
}

/// Why an account gave nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkRefusal {
    /// Refused, with an HTTP status and a stable code when there is one
    /// (`account_read_unavailable`).
    Refused {
        /// The HTTP status.
        status: u16,
        /// The code, when the answer carried one.
        code: Option<String>,
    },
    /// There is no such account here.
    Unreachable,
}

impl LinkRefusal {
    /// Whether the desk's own session or its rights were refused (401, 403).
    #[must_use]
    pub fn is_session(&self) -> bool {
        matches!(
            self,
            Self::Refused {
                status: 401 | 403,
                ..
            }
        )
    }
}

/// A boxed future, so the link can stand behind a trait object.
pub type LinkFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, LinkRefusal>> + Send + 'a>>;

/// What [`EngineLink::kept_sessions`] gives.
pub type KeptSessions<'a> =
    Pin<Box<dyn Future<Output = Option<Vec<(AccountRef, FeedCredential)>>> + Send + 'a>>;

/// What the price service asks of the broker accounts.
pub trait EngineLink: Send + Sync + 'static {
    /// Checks the desk's session for `account` (the operator session,
    /// `admin.accounts.read`, the account's ACL) and gives the account's
    /// feed credential.
    fn feed_session<'a>(
        &'a self,
        desk: &'a DeskSession,
        account: &'a AccountRef,
    ) -> LinkFuture<'a, FeedCredential>;

    /// The contracts of `underlying` that `account`'s broker streams, as JSON.
    fn feed_instruments<'a>(
        &'a self,
        desk: &'a DeskSession,
        account: &'a AccountRef,
        underlying: &'a str,
    ) -> LinkFuture<'a, Bytes>;

    /// The feed credentials of every account signed in to here, for the
    /// host's own work, which has no desk session to show. `None` when
    /// no accounts are kept.
    fn kept_sessions(&self) -> KeptSessions<'_> {
        Box::pin(async { None })
    }
}

/// No accounts at all.
#[derive(Debug, Clone, Copy)]
pub struct NoAccounts;

impl EngineLink for NoAccounts {
    fn feed_session<'a>(
        &'a self,
        _desk: &'a DeskSession,
        _account: &'a AccountRef,
    ) -> LinkFuture<'a, FeedCredential> {
        Box::pin(std::future::ready(Err(LinkRefusal::Unreachable)))
    }

    fn feed_instruments<'a>(
        &'a self,
        _desk: &'a DeskSession,
        _account: &'a AccountRef,
        _underlying: &'a str,
    ) -> LinkFuture<'a, Bytes> {
        Box::pin(std::future::ready(Err(LinkRefusal::Unreachable)))
    }
}

/// Text for a path segment or query value: unreserved characters as they
/// are, every other byte as `%XX`.
#[must_use]
pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Percent-decodes `text` (and `+` as a space when `plus` is set); `None`
/// for a broken escape or bytes that are not UTF-8.
#[must_use]
pub fn decode(text: &str, plus: bool) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'%' => {
                let hex = bytes.get(at + 1..at + 3)?;
                let hex = std::str::from_utf8(hex).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                at += 3;
            }
            b'+' if plus => {
                out.push(b' ');
                at += 1;
            }
            byte => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_never_print() {
        let token = AccessToken::new("synthetic-token");
        assert_eq!(format!("{token:?}"), "AccessToken(..)");
        let credential = FeedCredential {
            token,
            user: "AB1234".to_owned(),
            expires_at: 1,
        };
        assert!(!format!("{credential:?}").contains("synthetic-token"));
        let mut headers = HeaderMap::new();
        headers.insert("authorization", "Bearer jwt".parse().expect("h"));
        let desk = DeskSession::from_headers(&headers).expect("session");
        assert_eq!(format!("{desk:?}"), "DeskSession(..)");
        assert!(DeskSession::from_headers(&HeaderMap::new()).is_none());
    }

    #[test]
    fn reads_and_writes_accounts() {
        let account = AccountRef::parse("upstox/my account").expect("account");
        assert_eq!(account.to_string(), "upstox/my account");
        let path = "/api/v1/native/accounts/upstox/my%20account";
        let removed = AccountRef::removed_by(&http::Method::DELETE, path);
        assert_eq!(removed, Some(account));
        assert_eq!(AccountRef::removed_by(&http::Method::GET, path), None);
        for bad in [
            "upstox",
            "/main",
            "Upstox/main",
            "upstox/",
            "upstox/a/b",
            "upstox/ x",
        ] {
            assert!(AccountRef::parse(bad).is_none(), "{bad}");
        }
        assert_eq!(decode("Nifty%2050", false).as_deref(), Some("Nifty 50"));
        assert_eq!(decode("Nifty+50", true).as_deref(), Some("Nifty 50"));
        assert_eq!(decode("%4", false), None);
    }
}
