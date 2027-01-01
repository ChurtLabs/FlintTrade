//! What a remote device may ask for.
//!
//! Every request that reaches the gateway comes from a remote device, and
//! is judged here before anything is passed on. The rules, strictest first:
//!
//! - **Local only.** The families the engine opens only to callers on the
//!   computer itself (model control, execution sessions, protection grants,
//!   the Practice exit feed, the local AI runtime, LLM and Telegram
//!   configuration, service connections, knowledge and learning, admin and
//!   security, broker sign-in callbacks, first-run setup with the vault,
//!   and the host's private link) are refused for every method. Behind the
//!   gateway every request reaches the engine from loopback, so these must
//!   never be passed on.
//! - **Sign in first.** Pairing alone opens nothing: without a FlintTrade
//!   session (a bearer token, `X-FlintTrade-Token` or the session cookie)
//!   only sign-in, the sign-in state, the ping and the web client's own
//!   files (its page, built assets and icons) are passed on. The engine still checks the session itself. An
//!   API key is refused from a remote device: API keys are for this
//!   computer.
//! - **Reads work.** `GET` and `HEAD` are passed on.
//! - **Live is refused.** Live orders, modifies and cancels, every
//!   Live-only order route, position exits, the switch to Live, the kill
//!   switch reset, safety settings and every other Live write are refused
//!   with `remote_live_refused`, whatever the request says. This holds until
//!   an outside security review.
//! - **The kill switch works.** `POST /api/v1/safety/kill-switch` (stop
//!   everything) is passed on: it only lowers risk.
//! - **Practice works.** The shared place, modify, cancel and cancel-all
//!   routes, the Practice sandbox and Quick Unlock are passed on only with proof that the
//!   request is Practice: every session token it carries says `mode:
//!   practice` (and not `live_mode_unlocked`), and any mode in its
//!   `X-FlintTrade-Mode` header, its query or its JSON body says Practice
//!   too. Anything else, an unreadable mode included, is refused as Live.
//!   The gateway reads the token's claims without the key, only to refuse:
//!   a forged Practice claim still fails the engine's own signature check.
//! - **Everything else is refused.** Any other write (`remote_write_refused`),
//!   any other method, and connection upgrades.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use http::{HeaderMap, Method, StatusCode};
use serde_json::Value;

/// A refusal: the status, a stable code and what to tell the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refusal {
    /// The HTTP status.
    pub status: StatusCode,
    /// The stable code.
    pub code: &'static str,
    /// What to tell the user, in en-IN wording.
    pub message: &'static str,
}

macro_rules! refusals {
    ($($name:ident = $status:ident, $code:literal, $message:literal;)*) => {
        $(
            #[doc = concat!("`", $code, "`: ", $message)]
            pub const $name: Refusal = Refusal {
                status: StatusCode::$status,
                code: $code,
                message: $message,
            };
        )*
    };
}

refusals! {
    LIVE = FORBIDDEN, "remote_live_refused",
        "Live trading is off on remote devices. Use FlintTrade on the computer it runs on for Live orders and Live settings.";
    WRITE = FORBIDDEN, "remote_write_refused",
        "This can't be changed from a remote device yet. Use FlintTrade on the computer it runs on.";
    LOCAL_ONLY = FORBIDDEN, "remote_local_only",
        "This works only on the computer FlintTrade runs on.";
    SIGN_IN = UNAUTHORIZED, "remote_sign_in_required",
        "Sign in to FlintTrade first.";
    SESSION_CONFLICT = UNAUTHORIZED, "remote_session_conflict",
        "This request carries two different sign-ins. Sign in again.";
    API_KEY = UNAUTHORIZED, "remote_api_key_refused",
        "API keys work only on the computer FlintTrade runs on. Sign in instead.";
    PATH = BAD_REQUEST, "remote_path_refused",
        "That address isn't allowed.";
    METHOD = METHOD_NOT_ALLOWED, "remote_method_refused",
        "That kind of request isn't allowed from a remote device.";
    UPGRADE = FORBIDDEN, "remote_upgrade_refused",
        "This kind of live connection isn't open to remote devices yet.";
    BODY_UNREADABLE = BAD_REQUEST, "remote_body_unreadable",
        "The request couldn't be read.";
    DEVICE_UNKNOWN = UNAUTHORIZED, "remote_device_unknown",
        "This device isn't paired, or its pairing was removed. Pair it again from the computer FlintTrade runs on.";
    RATE_LIMITED = TOO_MANY_REQUESTS, "remote_rate_limited",
        "Too many requests. Wait a moment and try again.";
    BODY_TOO_LARGE = PAYLOAD_TOO_LARGE, "remote_body_too_large",
        "That request is too large.";
    HOST = MISDIRECTED_REQUEST, "remote_host_refused",
        "This address isn't one FlintTrade listens on.";
    ORIGIN = FORBIDDEN, "remote_origin_refused",
        "Requests from other websites are refused.";
    NOT_FOUND = NOT_FOUND, "remote_not_found",
        "Not found.";
    PAIRING_CODE = UNAUTHORIZED, "pairing_code_refused",
        "That pairing code didn't work. Make a new code on the computer FlintTrade runs on and try again.";
    PAIRING_NAME = BAD_REQUEST, "pairing_name_refused",
        "Give this device a name of 1 to 40 characters.";
    PAIRING_FULL = CONFLICT, "pairing_full",
        "20 devices are paired already. Remove one on the computer FlintTrade runs on first.";
    INTERNAL = INTERNAL_SERVER_ERROR, "remote_unavailable",
        "Remote access couldn't check this device. Try again.";
}

/// Families open only on the computer itself, for every method.
const LOCAL_FAMILIES: &[&str] = &[
    "/api/v1/backtest",
    "/v1/model-runs",
    "/api/v1/protection",
    "/api/v1/execution-sessions",
    "/api/v1/practice/exit-feed",
    "/api/v1/decision-model",
    "/v1/ai/local-runtime",
    "/v1/ai/models",
    "/v1/ai/memory",
    "/v1/ai/documents",
    "/v1/config",
    "/v1/backups",
    "/v1/reports",
    "/v1/address",
    "/v1/charges",
    "/v1/services",
    "/v1/updates",
    "/v1/erase",
    "/v1/knowledge",
    "/v1/learning",
    "/admin",
    "/v1/admin",
    "/api/v1/security",
    "/api/v1/native/oauth",
    "/api/v1/native/postbacks",
    "/v1/auth/setup",
    "/api/v1/remote",
    "/remote",
];

/// The host's private link to the engine: never from a client.
const PRIVATE_SEGMENT: &str = "host-feed-session";

/// What may be asked without a FlintTrade session.
const WITHOUT_SESSION: &[(&str, &str)] = &[
    ("POST", "/v1/auth/login"),
    ("GET", "/v1/auth/status"),
    ("GET", "/api/v1/ping"),
];

/// The file types of the web client's own top-level files.
const SHELL_FILES: &[&str] = &[
    ".ico",
    ".png",
    ".svg",
    ".webmanifest",
    ".json",
    ".txt",
    ".css",
    ".js",
    ".woff2",
];

/// Whether `path` (lower case) is one of the web client's own files, which
/// hold no data: its page, its built assets and its top-level files such as
/// the icon. Every other path, the engine's health routes included, needs
/// a session.
fn is_shell(path: &str) -> bool {
    if path == "/" || path == "/index.html" || path.starts_with("/assets/") {
        return true;
    }
    let name = &path[1..];
    !name.contains('/') && SHELL_FILES.iter().any(|ext| name.ends_with(ext))
}

/// The kill switch: stop everything. Allowed from remote.
const KILL_SWITCH: &str = "/api/v1/safety/kill-switch";

/// Session writes a remote device may make whatever its mode.
const SESSION_WRITES: &[&str] = &["/v1/auth/login", "/v1/auth/logout"];

/// Quick Unlock reopens the mode already on the session: Practice only
/// from remote, so a Live session is never reopened there.
const QUICK_UNLOCK: &str = "/v1/auth/pin";

/// The downgrade to Practice: allowed only when the body asks for Practice.
const MODE_DOWNGRADE: &str = "/v1/auth/mode";

/// The shared order routes: Practice only from remote.
const PRACTICE_ORDER_WRITES: &[&str] = &[
    "/api/v1/orders/place",
    "/api/v1/orders/modify",
    "/api/v1/orders/cancel",
    "/api/v1/orders/cancel-all",
];

/// The Practice book: Practice only from remote.
const PRACTICE_SANDBOX: &str = "/v1/sandbox";

/// Families whose writes can trade, change Live or loosen a safety layer.
const LIVE_FAMILIES: &[&str] = &[
    "/api/v1/orders",
    "/api/v1/positions",
    "/api/v1/position",
    "/api/v1/safety",
    "/api/v1/strategies",
    "/api/v1/ditto",
    "/api/v1/reconciliation",
    "/api/v1/native",
    "/v1/auth/live",
    "/v1/auth/mode",
    "/v1/auth/pin",
];

/// The session cookie's name.
const SESSION_COOKIE: &str = "flinttrade_session";

/// One request as the gateway sees it.
#[derive(Debug, Clone, Copy)]
pub struct Asked<'a> {
    /// The method.
    pub method: &'a Method,
    /// The path as sent, still percent-encoded.
    pub path: &'a str,
    /// The query, if any.
    pub query: Option<&'a str>,
    /// The headers.
    pub headers: &'a HeaderMap,
    /// The whole body (the gateway reads it first, within its limit).
    pub body: &'a [u8],
    /// Whether it asks to upgrade the connection.
    pub upgrade: bool,
}

/// Reads a request path into the form the engine routes on: percent-escapes
/// decoded, the dev proxy's `/ft-api` prefix dropped and any trailing `/`
/// removed. A path that could route differently once decoded (an escaped
/// `/`, `\` or `.`, a `.` or `..` segment, an empty segment, a control
/// character or bytes that are not UTF-8) is refused.
///
/// # Errors
///
/// [`PATH`] for such a path.
pub fn canonical_path(raw: &str) -> Result<String, Refusal> {
    if !raw.starts_with('/') {
        return Err(PATH);
    }
    let lower = raw.to_ascii_lowercase();
    if ["%2f", "%5c", "%2e", "%00", "%25"]
        .iter()
        .any(|bad| lower.contains(bad))
    {
        return Err(PATH);
    }
    let mut bytes = Vec::with_capacity(raw.len());
    let mut input = raw.bytes();
    while let Some(byte) = input.next() {
        if byte == b'%' {
            let high = input.next().and_then(hex_value).ok_or(PATH)?;
            let low = input.next().and_then(hex_value).ok_or(PATH)?;
            bytes.push(high << 4 | low);
        } else {
            bytes.push(byte);
        }
    }
    let path = String::from_utf8(bytes).map_err(|_| PATH)?;
    if path.chars().any(|c| c.is_control() || c == '\\') {
        return Err(PATH);
    }
    let path = match path.strip_prefix("/ft-api") {
        Some("") => "/".to_owned(),
        Some(rest) if rest.starts_with('/') => rest.to_owned(),
        _ => path,
    };
    let trimmed = if path.len() > 1 {
        path.trim_end_matches('/')
    } else {
        &path
    };
    if trimmed.is_empty() {
        return Err(PATH);
    }
    if trimmed != "/"
        && trimmed[1..]
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return Err(PATH);
    }
    Ok(trimmed.to_owned())
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn under(path: &str, family: &str) -> bool {
    path == family
        || path
            .strip_prefix(family)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn in_any(path: &str, families: &[&str]) -> bool {
    families.iter().any(|family| under(path, family))
}

/// The session tokens a request carries, as Flask finds them: a bearer
/// `Authorization`, `X-FlintTrade-Token` and the session cookie.
fn session_tokens(headers: &HeaderMap) -> Result<Vec<String>, Refusal> {
    let mut tokens = Vec::new();
    for value in headers.get_all(http::header::AUTHORIZATION) {
        let text = value.to_str().map_err(|_| SIGN_IN)?;
        if let Some(token) = text.strip_prefix("Bearer ") {
            tokens.push(token.trim().to_owned());
        }
    }
    for value in headers.get_all("x-flinttrade-token") {
        tokens.push(value.to_str().map_err(|_| SIGN_IN)?.trim().to_owned());
    }
    for value in headers.get_all(http::header::COOKIE) {
        let text = value.to_str().map_err(|_| SIGN_IN)?;
        for pair in text.split(';') {
            if let Some((name, token)) = pair.trim().split_once('=')
                && name.trim() == SESSION_COOKIE
            {
                tokens.push(token.trim().to_owned());
            }
        }
    }
    tokens.retain(|token| !token.is_empty());
    tokens.sort();
    tokens.dedup();
    if tokens.len() > 1 {
        return Err(SESSION_CONFLICT);
    }
    Ok(tokens)
}

/// A token's claims, read without the key; `None` when unreadable.
fn claims(token: &str) -> Option<serde_json::Map<String, Value>> {
    let mut parts = token.split('.');
    let (_header, payload, _signature) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    match serde_json::from_slice(&bytes).ok()? {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

fn says_practice(value: &str) -> bool {
    value.trim().eq_ignore_ascii_case("practice")
}

/// Whether the request shows it is Practice, and nothing in it says
/// otherwise.
fn practice_proof(asked: &Asked<'_>, tokens: &[String]) -> bool {
    if tokens.is_empty() {
        return false;
    }
    let tokens_practice = tokens.iter().all(|token| {
        claims(token).is_some_and(|map| {
            map.get("mode") == Some(&Value::String("practice".to_owned()))
                && map
                    .get("live_mode_unlocked")
                    .is_none_or(|v| v == &Value::Bool(false))
        })
    });
    if !tokens_practice {
        return false;
    }
    let header_practice = asked
        .headers
        .get_all("x-flinttrade-mode")
        .iter()
        .all(|value| value.to_str().is_ok_and(says_practice));
    if !header_practice {
        return false;
    }
    let query_practice = asked.query.is_none_or(|query| {
        query.split('&').all(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            !name.eq_ignore_ascii_case("mode") || says_practice(value)
        })
    });
    if !query_practice {
        return false;
    }
    body_practice(asked.body)
}

/// An empty body says nothing; any other body must be JSON, and a `mode`
/// at its top must say Practice.
fn body_practice(body: &[u8]) -> bool {
    if body.iter().all(u8::is_ascii_whitespace) {
        return true;
    }
    match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(map)) => map
            .get("mode")
            .is_none_or(|mode| mode.as_str().is_some_and(says_practice)),
        Ok(_) => true,
        Err(_) => false,
    }
}

/// Whether the body is exactly a request to downgrade to Practice.
fn asks_downgrade(body: &[u8]) -> bool {
    matches!(
        serde_json::from_slice::<Value>(body),
        Ok(Value::Object(map)) if map.get("mode") == Some(&Value::String("practice".to_owned()))
    )
}

/// Judges one request from a remote device; `Ok` means pass it on.
///
/// # Errors
///
/// The refusal to answer with instead.
pub fn judge(asked: &Asked<'_>) -> Result<(), Refusal> {
    let path = canonical_path(asked.path)?;
    let lower = path.to_ascii_lowercase();
    if lower.split('/').any(|segment| segment == PRIVATE_SEGMENT) || in_any(&lower, LOCAL_FAMILIES)
    {
        return Err(LOCAL_ONLY);
    }
    if asked.headers.contains_key("x-api-key") {
        return Err(API_KEY);
    }
    let method = asked.method.as_str();
    let read = matches!(*asked.method, Method::GET | Method::HEAD);
    let write = matches!(
        *asked.method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    );
    if !read && !write {
        return Err(METHOD);
    }
    if asked.upgrade {
        return Err(UPGRADE);
    }

    let tokens = session_tokens(asked.headers)?;
    let shell = read && is_shell(&lower);
    let open = WITHOUT_SESSION
        .iter()
        .any(|(m, p)| path == *p && (method == *m || (*m == "GET" && method == "HEAD")));
    if tokens.is_empty() && !shell && !open {
        return Err(SIGN_IN);
    }
    if read {
        return Ok(());
    }

    if path == KILL_SWITCH {
        // Stop everything lowers risk; the reset (DELETE) is a Live write.
        return if *asked.method == Method::POST {
            Ok(())
        } else {
            Err(LIVE)
        };
    }
    if *asked.method == Method::POST && SESSION_WRITES.contains(&path.as_str()) {
        return Ok(());
    }
    if path == MODE_DOWNGRADE {
        return if *asked.method == Method::POST && asks_downgrade(asked.body) {
            Ok(())
        } else {
            Err(LIVE)
        };
    }
    let practice_route = (*asked.method == Method::POST
        && (PRACTICE_ORDER_WRITES.contains(&path.as_str()) || path == QUICK_UNLOCK))
        || under(&path, PRACTICE_SANDBOX);
    if practice_route {
        return if practice_proof(asked, &tokens) {
            Ok(())
        } else {
            Err(LIVE)
        };
    }
    if in_any(&lower, LIVE_FAMILIES) {
        return Err(LIVE);
    }
    Err(WRITE)
}

#[cfg(test)]
mod tests;
