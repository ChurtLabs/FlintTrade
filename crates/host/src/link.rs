//! The host's private link to Flask.
//!
//! The host starts Flask with a random secret of its own in
//! [`LINK_ENV`] and sends it back in [`LINK_HEADER`] on the calls only it
//! makes. Flask compares it in constant time and answers its private route
//! ([`PRIVATE_ROUTE`], the access token for the engine's market feed) with a
//! plain 404 without it. The public proxy refuses that route from any
//! client ([`is_private_path`]) and drops the header from every request it
//! passes on, so the secret and the token never cross port 5100.
//!
//! Everything that holds a secret here ([`LinkSecret`], [`AccessToken`],
//! [`DeskSession`]) prints as `..` in `Debug`, is kept in memory only and is
//! never logged or written anywhere.

use std::fmt;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use bytes::Bytes;
use http::{HeaderMap, HeaderName, HeaderValue, Request, StatusCode};
use http_body_util::{BodyExt as _, Empty, Limited};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use serde::Deserialize;

use crate::proxy::flask_client;

/// The environment variable the secret reaches Flask in.
pub const LINK_ENV: &str = "FLINTTRADE_HOST_LINK_SECRET";
/// The header the host sends the secret back in.
pub const LINK_HEADER: &str = "x-flinttrade-host-link";
/// The last part of Flask's private route, which no client may reach.
pub const PRIVATE_ROUTE: &str = "host-feed-session";

/// The headers that carry the desk's FlintTrade session.
const SESSION_HEADERS: [&str; 3] = ["authorization", "x-flinttrade-token", "cookie"];
/// How long one private call may take.
const CALL_LIMIT: Duration = Duration::from_secs(20);
/// The most bytes read of a private answer.
const ANSWER_LIMIT: usize = 1 << 20;

/// The secret the host shares with the Flask it started.
#[derive(Clone)]
pub struct LinkSecret(Arc<str>);

impl LinkSecret {
    /// A new secret: 32 random bytes from the operating system, as 64 hex
    /// digits.
    ///
    /// # Errors
    ///
    /// When the operating system gives no randomness.
    pub fn generate() -> Result<Self> {
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).map_err(|error| anyhow::anyhow!("no randomness: {error}"))?;
        let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        Ok(Self(hex.into()))
    }

    /// The secret itself, to hand to Flask's environment or a private call.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for LinkSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LinkSecret(..)")
    }
}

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

/// The desk's FlintTrade session, as the headers it came in, to forward on
/// the private link so Flask checks it exactly as it checks any request.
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

    fn apply(&self, headers: &mut HeaderMap) {
        for (name, value) in &self.0 {
            headers.append(name.clone(), value.clone());
        }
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
    /// control character. Flask checks both again.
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
        let path = path.strip_prefix("/ft-api").unwrap_or(path);
        let named = path.strip_prefix("/api/v1/native/accounts/")?;
        let (adapter, account) = named.split_once('/')?;
        Self::parse(&format!("{adapter}/{}", decode(account, false)?))
    }

    /// The account's path on Flask: `/api/v1/native/accounts/<adapter>/<account>/<last>`.
    #[must_use]
    pub fn path(&self, last: &str) -> String {
        format!(
            "/api/v1/native/accounts/{}/{}/{last}",
            encode(&self.adapter),
            encode(&self.account)
        )
    }
}

impl fmt::Display for AccountRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.adapter, self.account)
    }
}

/// Why a private call gave nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkRefusal {
    /// Flask refused, with its status and its stable code when it gave one
    /// (`account_read_unavailable`).
    Refused {
        /// The HTTP status.
        status: u16,
        /// The code, when the answer carried one.
        code: Option<String>,
    },
    /// Flask could not be reached, or answered out of shape.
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

/// The private calls the price service makes.
pub trait EngineLink: Send + Sync + 'static {
    /// Checks the desk's session for `account` (the operator session,
    /// `admin.accounts.read`, the account's ACL) and gives the account's
    /// feed credential.
    fn feed_session<'a>(
        &'a self,
        desk: &'a DeskSession,
        account: &'a AccountRef,
    ) -> LinkFuture<'a, FeedCredential>;

    /// Flask's `feed-instruments` answer for `account` and `underlying`, as
    /// the JSON body it sent.
    fn feed_instruments<'a>(
        &'a self,
        desk: &'a DeskSession,
        account: &'a AccountRef,
        underlying: &'a str,
    ) -> LinkFuture<'a, Bytes>;

    /// The feed credentials of every account signed in to here, for the
    /// host's own work, which has no desk session to show. `None` when the
    /// accounts are kept elsewhere.
    fn kept_sessions(&self) -> KeptSessions<'_> {
        Box::pin(async { None })
    }
}

/// The link when no Flask runs: an account Rust does not keep cannot be
/// reached.
#[derive(Debug, Clone, Copy)]
pub struct NoFlask;

impl EngineLink for NoFlask {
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

/// The link to the Flask child on its private loopback port.
#[derive(Clone)]
pub struct FlaskLink {
    addr: SocketAddr,
    secret: LinkSecret,
    client: Client<HttpConnector, Empty<Bytes>>,
}

impl fmt::Debug for FlaskLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FlaskLink")
            .field("addr", &self.addr)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct SessionAnswer {
    data: SessionData,
}

#[derive(Deserialize)]
struct SessionData {
    access_token: String,
    expires_at: i64,
}

#[derive(Deserialize)]
struct CodeAnswer {
    error: Option<String>,
}

impl FlaskLink {
    /// A link to Flask at `addr` with `secret`.
    #[must_use]
    pub fn new(addr: SocketAddr, secret: LinkSecret) -> Self {
        Self {
            addr,
            secret,
            client: flask_client(),
        }
    }

    async fn get(
        &self,
        path: &str,
        desk: &DeskSession,
        private: bool,
    ) -> Result<(StatusCode, Bytes), LinkRefusal> {
        let request = self
            .request(path, desk, private)
            .map_err(|_| LinkRefusal::Unreachable)?;
        let call = async {
            let response = self.client.request(request).await.ok()?;
            let status = response.status();
            let body = Limited::new(response.into_body(), ANSWER_LIMIT)
                .collect()
                .await
                .ok()?
                .to_bytes();
            Some((status, body))
        };
        tokio::time::timeout(CALL_LIMIT, call)
            .await
            .ok()
            .flatten()
            .ok_or(LinkRefusal::Unreachable)
    }

    fn request(
        &self,
        path: &str,
        desk: &DeskSession,
        private: bool,
    ) -> Result<Request<Empty<Bytes>>> {
        let uri: http::Uri = format!("http://{}{path}", self.addr)
            .parse()
            .context("private link address")?;
        let mut request = Request::get(uri)
            .header(http::header::HOST, self.addr.to_string())
            .body(Empty::new())?;
        desk.apply(request.headers_mut());
        if private {
            let mut value = HeaderValue::from_str(self.secret.expose())?;
            value.set_sensitive(true);
            request.headers_mut().insert(LINK_HEADER, value);
        }
        Ok(request)
    }
}

fn refusal(status: StatusCode, body: &[u8]) -> LinkRefusal {
    let code = serde_json::from_slice::<CodeAnswer>(body)
        .ok()
        .and_then(|answer| answer.error)
        .filter(|code| {
            code.len() <= 64 && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        });
    LinkRefusal::Refused {
        status: status.as_u16(),
        code,
    }
}

impl EngineLink for FlaskLink {
    fn feed_session<'a>(
        &'a self,
        desk: &'a DeskSession,
        account: &'a AccountRef,
    ) -> LinkFuture<'a, FeedCredential> {
        Box::pin(async move {
            let (status, body) = self.get(&account.path(PRIVATE_ROUTE), desk, true).await?;
            if status != StatusCode::OK {
                return Err(refusal(status, &body));
            }
            let answer: SessionAnswer =
                serde_json::from_slice(&body).map_err(|_| LinkRefusal::Unreachable)?;
            if answer.data.access_token.is_empty() {
                return Err(LinkRefusal::Unreachable);
            }
            Ok(FeedCredential {
                token: AccessToken::new(&answer.data.access_token),
                user: String::new(),
                expires_at: answer.data.expires_at,
            })
        })
    }

    fn feed_instruments<'a>(
        &'a self,
        desk: &'a DeskSession,
        account: &'a AccountRef,
        underlying: &'a str,
    ) -> LinkFuture<'a, Bytes> {
        Box::pin(async move {
            let path = format!(
                "{}?underlying={}",
                account.path("feed-instruments"),
                encode(underlying)
            );
            let (status, body) = self.get(&path, desk, false).await?;
            if status == StatusCode::OK {
                Ok(body)
            } else {
                Err(refusal(status, &body))
            }
        })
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

/// Whether a public request's path names Flask's private route, however it
/// is spelt: percent-escapes are undone (twice over), case is ignored, and a
/// path that cannot be read counts as private. Flask's own secret check
/// stands behind this either way.
#[must_use]
pub fn is_private_path(path: &str) -> bool {
    let mut text = path.to_owned();
    for _ in 0..3 {
        match decode(&text, false) {
            Some(next) if next == text => break,
            Some(next) => text = next,
            None => return true,
        }
    }
    text.to_ascii_lowercase().contains(PRIVATE_ROUTE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_never_print() {
        let secret = LinkSecret::generate().expect("secret");
        assert_eq!(secret.expose().len(), 64);
        assert_ne!(
            secret.expose(),
            LinkSecret::generate().expect("another").expose()
        );
        assert_eq!(format!("{secret:?}"), "LinkSecret(..)");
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
    fn spots_the_private_route_however_spelt() {
        for path in [
            "/api/v1/native/accounts/upstox/main/host-feed-session",
            "/api/v1/native/accounts/upstox/main/HOST-FEED-SESSION",
            "/api/v1/native/accounts/upstox/main/host%2Dfeed%2Dsession",
            "/api/v1/native/accounts/upstox/main/host%252Dfeed-session",
            "/api/v1/native/accounts/upstox/main/host-feed-session/",
            "//api/v1/native/accounts/upstox/main/host-feed-session",
            "/api/v1/native/accounts/upstox/main/%zz",
        ] {
            assert!(is_private_path(path), "{path}");
        }
        for path in [
            "/api/v1/native/accounts/upstox/main/feed-instruments",
            "/api/v1/prices/stream",
            "/",
        ] {
            assert!(!is_private_path(path), "{path}");
        }
    }

    #[test]
    fn reads_and_writes_accounts() {
        let account = AccountRef::parse("upstox/my account").expect("account");
        assert_eq!(
            account.path(PRIVATE_ROUTE),
            "/api/v1/native/accounts/upstox/my%20account/host-feed-session"
        );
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
