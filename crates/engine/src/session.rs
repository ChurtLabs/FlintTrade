//! The signed session and the mode guard every order route runs first.
//!
//! A session's mode is the `mode` claim on its own signed token. The token
//! is verified by the sign-in service ([`TokenVerifier`]); these routes only
//! read the claims it vouches for:
//!
//! - no verified token, or no `mode` claim, is HTTP 401;
//! - a claim that is not text, or text that is not a mode, is HTTP 400;
//! - the retired `explore` claim is HTTP 403 `mode_blocked`;
//! - an `X-FlintTrade-Mode` header that disagrees with the signed claim is
//!   HTTP 403, checked before any of these, so a client header can only
//!   narrow what the token allows and never chooses the route.
//!
//! Nothing here falls back to Practice or Live.

use http::StatusCode;
use serde_json::{Map, Value};

use crate::http::{Request, Response};

/// Verifies a session token and answers its claims. Signature, expiry and
/// revocation are the verifier's; a token it cannot vouch for is `None`.
pub trait TokenVerifier: Send + Sync {
    /// The claims of a valid token, or `None`.
    fn verify(&self, token: &str) -> Option<Map<String, Value>>;
}

/// No verifier bound: no token is valid, so every order route answers 401.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoSessions;

impl TokenVerifier for NoSessions {
    fn verify(&self, _token: &str) -> Option<Map<String, Value>> {
        None
    }
}

/// The two modes an order may be placed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Simulated orders against live prices.
    Practice,
    /// Real orders; locked in this engine.
    Live,
}

impl Mode {
    /// The claim's text.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Practice => "practice",
            Self::Live => "live",
        }
    }
}

/// The refusal for an order from the retired Example mode.
pub const EXAMPLE_ORDERS_REFUSAL: &str =
    "Orders are not available for Example. Switch to Practice or Live to trade.";

/// A verified session.
#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    /// The verified claims.
    pub claims: Map<String, Value>,
}

impl Session {
    /// The `mode` claim's text, lower-cased and trimmed, or empty when it is
    /// missing or not text.
    #[must_use]
    pub fn mode_text(&self) -> String {
        self.claims
            .get("mode")
            .and_then(Value::as_str)
            .map(|text| text.trim().to_lowercase())
            .unwrap_or_default()
    }

    /// Whether Live was unlocked with the PIN on this session. Only a JSON
    /// `true` counts.
    #[must_use]
    pub fn live_unlocked(&self) -> bool {
        self.claims.get("live_mode_unlocked") == Some(&Value::Bool(true))
    }

    /// The signed-in subject (`sub`, else `actor_id`), trimmed, or empty.
    #[must_use]
    pub fn subject(&self) -> String {
        ["sub", "actor_id"]
            .iter()
            .find_map(|key| {
                self.claims
                    .get(*key)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
            })
            .unwrap_or_default()
            .to_owned()
    }

    /// The token's id (`jti`), trimmed, or empty.
    #[must_use]
    pub fn token_id(&self) -> String {
        self.claims
            .get("jti")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_owned()
    }

    /// Whether this is a full sign-in session (`type` is `session`), the
    /// only kind whose subject keys a rate budget.
    #[must_use]
    pub fn is_full_session(&self) -> bool {
        self.claims.get("type").and_then(Value::as_str) == Some("session")
    }
}

/// The verified session on `request`, or `None`.
#[must_use]
pub fn session(verifier: &dyn TokenVerifier, request: &Request) -> Option<Session> {
    let token = request.token()?;
    verifier.verify(&token).map(|claims| Session { claims })
}

/// How the `mode` claim reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModeClaim {
    /// No claim (missing, null or empty text).
    Missing,
    /// A claim that is not text.
    Unreadable,
    /// Text that names no mode.
    Unknown(String),
    /// The retired Example mode.
    Explore,
    /// A mode.
    Mode(Mode),
}

/// Reads the `mode` claim exactly as written: no trimming or case folding,
/// so only `practice` and `live` are modes.
#[must_use]
pub fn mode_claim(session: &Session) -> ModeClaim {
    match session.claims.get("mode") {
        None | Some(Value::Null) => ModeClaim::Missing,
        Some(Value::String(text)) if text.is_empty() => ModeClaim::Missing,
        Some(Value::String(text)) => match text.as_str() {
            "practice" => ModeClaim::Mode(Mode::Practice),
            "live" => ModeClaim::Mode(Mode::Live),
            "explore" => ModeClaim::Explore,
            other => ModeClaim::Unknown(other.to_owned()),
        },
        Some(_) => ModeClaim::Unreadable,
    }
}

/// HTTP 403 when an `X-FlintTrade-Mode` header disagrees with the signed
/// mode. An absent header, or no signed mode, is not a mismatch (the next
/// check refuses a missing mode).
#[must_use]
pub fn header_mismatch(request: &Request, signed_mode: &str) -> Option<Response> {
    let header = request.header("X-FlintTrade-Mode").to_lowercase();
    let signed = signed_mode.trim().to_lowercase();
    if header.is_empty() || signed.is_empty() || header == signed {
        return None;
    }
    Some(Response::error(
        StatusCode::FORBIDDEN,
        "X-FlintTrade-Mode does not match the authenticated mode",
    ))
}

/// The guard an order route runs first: the session, the header, then the
/// claim. Answers the mode and its session, or the refusal.
///
/// # Errors
///
/// The refusal: 403 for a disagreeing header, 401 for no session or no
/// claim, 400 for an unreadable or unknown claim, 403 `mode_blocked` for
/// Example.
pub fn order_mode(
    verifier: &dyn TokenVerifier,
    request: &Request,
) -> Result<(Mode, Session), Response> {
    let session = session(verifier, request);
    let signed = session.as_ref().map(Session::mode_text).unwrap_or_default();
    if let Some(refused) = header_mismatch(request, &signed) {
        return Err(refused);
    }
    let Some(session) = session else {
        return Err(Response::error(
            StatusCode::UNAUTHORIZED,
            "Authentication required. Provide a valid JWT with a mode claim",
        ));
    };
    match mode_claim(&session) {
        ModeClaim::Missing => Err(Response::error(
            StatusCode::UNAUTHORIZED,
            "Authentication required. Provide a valid JWT with a mode claim",
        )),
        ModeClaim::Unreadable => Err(Response::error(
            StatusCode::BAD_REQUEST,
            "Invalid mode in JWT claim. Expected one of: practice, live",
        )),
        ModeClaim::Unknown(text) => Err(Response::error(
            StatusCode::BAD_REQUEST,
            &format!(
                "Invalid mode '{}' in JWT claim. Expected one of: practice, live",
                text.chars().take(32).collect::<String>()
            ),
        )),
        ModeClaim::Explore => Err(Response::coded(
            StatusCode::FORBIDDEN,
            "mode_blocked",
            EXAMPLE_ORDERS_REFUSAL,
        )),
        ModeClaim::Mode(mode) => Ok((mode, session)),
    }
}

/// The Live guard for routes that serve Live only (routed writes, exit-all,
/// the kill switch): a session, a header that agrees, a Live claim, and the
/// PIN unlock when `require_unlock`.
///
/// # Errors
///
/// 401 without a session; 403 for a disagreeing header or a missing
/// unlock; `not_live` for any mode but Live.
pub fn live_session(
    verifier: &dyn TokenVerifier,
    request: &Request,
    require_unlock: bool,
    not_live: (StatusCode, &str),
) -> Result<Session, Response> {
    let Some(session) = session(verifier, request) else {
        return Err(Response::error(
            StatusCode::UNAUTHORIZED,
            "Authentication required. Provide a valid JWT",
        ));
    };
    if let Some(refused) = header_mismatch(request, &session.mode_text()) {
        return Err(refused);
    }
    if mode_claim(&session) != ModeClaim::Mode(Mode::Live) {
        return Err(Response::error(not_live.0, not_live.1));
    }
    if require_unlock && !session.live_unlocked() {
        return Err(Response::error(
            StatusCode::FORBIDDEN,
            "Live mode not unlocked. Verify PIN first",
        ));
    }
    Ok(session)
}
