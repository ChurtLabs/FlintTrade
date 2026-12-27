//! The session token check the order routes rely on, equal to the Python
//! engine's `decode_token` and stricter where it can be.
//!
//! The Python engine signs every session with HS256 and the secret it keeps
//! in `<workspace>/jwt_secret`, and checks a token with PyJWT's defaults and
//! three account checks of its own. [`JwtVerifier`] reads the same file and
//! makes the same checks, in the same order:
//!
//! 1. The token: three base64url parts, a JSON header with `alg` exactly
//!    `HS256`, and an HMAC-SHA256 signature over the first two parts that
//!    matches in constant time. No other algorithm is read, so `none` and
//!    every key-confusion trick are refused before anything else.
//! 2. The claims, as PyJWT checks them with no audience, issuer or leeway:
//!    `exp` must be later than now, `nbf` and `iat` no later than now, `sub`
//!    and `jti` text, and an `aud` refused.
//! 3. The account (a [`SessionLedger`]): a revoked `jti` is refused; a token
//!    issued more than two seconds before the last password change is
//!    refused; and once an account exists, the token's `oid` and `epoch`
//!    must name the current operator and account epoch.
//!
//! Stricter than the Python, on purpose:
//!
//! - `exp`, `iat` and a non-empty `jti` are required (every session the
//!   Python mints carries them), and the time claims must be JSON numbers,
//!   where PyJWT also reads digits in text.
//! - Padding, a `crit` or `b64` header, a non-text `kid`, and an `aud` claim
//!   of any value are refused.
//! - A password-reset token (`type` `reset`) is refused: it is never a
//!   session.
//! - A ledger that cannot be read refuses the token, where the Python reads
//!   an unreadable password-change time as none.
//! - No secret file means no session is valid; the Python would make one.
//!
//! Nothing here logs or keeps a token: a refused one is simply `None`.
//!
//! [`sign`] makes the tokens this check takes, for the sign-in routes
//! ([`crate::signin`]), and [`ensure_secret`] the secret they are signed with.

use std::fmt;
use std::path::PathBuf;
use std::sync::OnceLock;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, KeyInit as _, Mac as _};
use serde_json::{Map, Value};
use sha2::Sha256;

use crate::session::TokenVerifier;

/// The only algorithm a session is signed with.
pub const ALGORITHM: &str = "HS256";

/// The secret file's name in the workspace.
pub const SECRET_FILE: &str = "jwt_secret";

/// The longest token read.
pub const MOST_TOKEN_BYTES: usize = 8 * 1024;

/// How far a token's `iat` may fall before the last password change and
/// still count: the Python's two-second skew window.
pub const PASSWORD_CHANGE_SKEW_SECONDS: f64 = 2.0;

/// The account state a session is checked against. Each read gives `None`
/// when it cannot be made, and the token is then refused.
pub trait SessionLedger: Send + Sync {
    /// Whether `jti` was revoked (signed out or replaced).
    fn jti_revoked(&self, jti: &str) -> Option<bool>;
    /// When the password last changed, in seconds since the Unix epoch;
    /// zero when it never has.
    fn password_changed_at(&self) -> Option<f64>;
    /// The current operator id and account epoch; `Some(None)` before the
    /// first account exists.
    fn session_binding(&self) -> Option<Option<(String, i64)>>;
}

/// No ledger bound: nothing can be checked, so no token is valid.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoLedger;

impl SessionLedger for NoLedger {
    fn jti_revoked(&self, _jti: &str) -> Option<bool> {
        None
    }

    fn password_changed_at(&self) -> Option<f64> {
        None
    }

    fn session_binding(&self) -> Option<Option<(String, i64)>> {
        None
    }
}

/// Where the signing secret comes from.
pub trait SecretSource: Send + Sync {
    /// The secret as text, or `None` when there is none to read.
    fn secret(&self) -> Option<Secret>;
}

/// The signing secret; prints as `..`.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Wraps a secret, trimmed as the Python trims the file; `None` when
    /// nothing is left.
    #[must_use]
    pub fn new(text: &str) -> Option<Self> {
        let text = text.trim();
        (!text.is_empty()).then(|| Self(text.to_owned()))
    }

    fn bytes(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// `<workspace>/jwt_secret`, read once it exists and kept for the process,
/// as the Python keeps it.
#[derive(Debug)]
pub struct WorkspaceSecret {
    path: PathBuf,
    held: OnceLock<Secret>,
}

impl WorkspaceSecret {
    /// The secret in the workspace at `root`.
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            path: root.into().join(SECRET_FILE),
            held: OnceLock::new(),
        }
    }
}

impl SecretSource for WorkspaceSecret {
    fn secret(&self) -> Option<Secret> {
        if let Some(held) = self.held.get() {
            return Some(held.clone());
        }
        let text = std::fs::read_to_string(&self.path).ok()?;
        let secret = Secret::new(&text)?;
        Some(self.held.get_or_init(|| secret).clone())
    }
}

impl<T: SecretSource + ?Sized> SecretSource for std::sync::Arc<T> {
    fn secret(&self) -> Option<Secret> {
        (**self).secret()
    }
}

/// Makes `<workspace>/jwt_secret` where there is none: 64 random bytes as
/// base64url text, as the Python makes it, readable by the user alone (on
/// Windows the folder's own access list applies). One that is there is left
/// as it is, unless it is empty.
///
/// Call it before the Python engine starts, so both sign with one secret.
///
/// # Errors
///
/// When the folder or the file cannot be made.
pub fn ensure_secret(root: &std::path::Path) -> std::io::Result<()> {
    use std::io::Write as _;
    // The whole workspace is the user's alone, as the Python makes it.
    let mut folder = std::fs::DirBuilder::new();
    folder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        folder.mode(0o700);
    }
    folder.create(root)?;
    let path = root.join(SECRET_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) if !text.trim().is_empty() => return Ok(()),
        Ok(_) => std::fs::remove_file(&path)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut bytes = [0_u8; 64];
    getrandom::fill(&mut bytes).map_err(std::io::Error::other)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(&path)?;
    file.write_all(URL_SAFE_NO_PAD.encode(bytes).as_bytes())?;
    file.sync_all()
}

/// A token carrying `claims`, signed with `secret`.
#[must_use]
pub fn sign(claims: &Map<String, Value>, secret: &Secret) -> String {
    let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"HS256","typ":"JWT"}"#);
    let payload = URL_SAFE_NO_PAD.encode(Value::Object(claims.clone()).to_string());
    let mut token = format!("{header}.{payload}");
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.bytes()).expect("HMAC takes any key length");
    mac.update(token.as_bytes());
    let signature = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    token.push('.');
    token.push_str(&signature);
    token
}

/// Why a token was refused; for tests and counters only, never shown with
/// the token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JwtRefusal {
    /// Too long, not three parts, or a part that is not canonical base64url.
    Malformed,
    /// The header is not a JSON object, or carries a header this check
    /// does not take.
    Header,
    /// `alg` is not `HS256`.
    Algorithm,
    /// No secret to check with.
    NoSecret,
    /// The signature does not match.
    Signature,
    /// The claims are not a JSON object, or a claim has the wrong type.
    Claims,
    /// `exp` is missing or has passed.
    Expired,
    /// `nbf` or `iat` is in the future.
    NotYetValid,
    /// An `aud` claim.
    Audience,
    /// A password-reset token.
    NotSession,
    /// The ledger could not be read.
    LedgerUnavailable,
    /// The `jti` was revoked.
    Revoked,
    /// Issued before the last password change.
    PasswordChanged,
    /// Not bound to the current operator and account epoch.
    Unbound,
}

/// Verifies session tokens; see the module docs.
pub struct JwtVerifier {
    secret: Box<dyn SecretSource>,
    ledger: Box<dyn SessionLedger>,
    now: Box<dyn Fn() -> f64 + Send + Sync>,
}

impl fmt::Debug for JwtVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JwtVerifier").finish_non_exhaustive()
    }
}

/// Seconds since the Unix epoch, from the computer's clock.
#[must_use]
pub fn unix_now() -> f64 {
    let nanos = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
    #[allow(
        clippy::cast_precision_loss,
        reason = "a timestamp in seconds, as the Python's float"
    )]
    let seconds = nanos as f64 / 1e9;
    seconds
}

fn segment(text: &str) -> Result<Vec<u8>, JwtRefusal> {
    if text.is_empty() {
        return Err(JwtRefusal::Malformed);
    }
    URL_SAFE_NO_PAD
        .decode(text)
        .map_err(|_| JwtRefusal::Malformed)
}

/// A time claim: a JSON number, truncated toward zero as Python's `int`.
fn time_claim(claims: &Map<String, Value>, name: &str) -> Result<Option<f64>, JwtRefusal> {
    match claims.get(name) {
        None => Ok(None),
        Some(Value::Number(number)) => number
            .as_f64()
            .filter(|value| value.is_finite())
            .map(|value| Some(value.trunc()))
            .ok_or(JwtRefusal::Claims),
        Some(_) => Err(JwtRefusal::Claims),
    }
}

impl JwtVerifier {
    /// A verifier with `secret` and `ledger`, on the computer's clock.
    #[must_use]
    pub fn new(secret: Box<dyn SecretSource>, ledger: Box<dyn SessionLedger>) -> Self {
        Self::with_clock(secret, ledger, Box::new(unix_now))
    }

    /// A verifier reading "now" (seconds since the Unix epoch) from `now`.
    #[must_use]
    pub fn with_clock(
        secret: Box<dyn SecretSource>,
        ledger: Box<dyn SessionLedger>,
        now: Box<dyn Fn() -> f64 + Send + Sync>,
    ) -> Self {
        Self {
            secret,
            ledger,
            now,
        }
    }

    /// The token's claims, or why it was refused.
    ///
    /// # Errors
    ///
    /// The first check that refused it.
    pub fn check(&self, token: &str) -> Result<Map<String, Value>, JwtRefusal> {
        let claims = self.check_signed(token)?;
        self.check_account(&claims)?;
        Ok(claims)
    }

    /// The claims of a token this engine signed that has not run out, without
    /// asking whether its session was ended: only for ending it again.
    ///
    /// # Errors
    ///
    /// The first check that refused it.
    pub fn check_signed(&self, token: &str) -> Result<Map<String, Value>, JwtRefusal> {
        if token.len() > MOST_TOKEN_BYTES || !token.is_ascii() {
            return Err(JwtRefusal::Malformed);
        }
        let mut parts = token.split('.');
        let (Some(header), Some(payload), Some(signature), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(JwtRefusal::Malformed);
        };
        let header_bytes = segment(header)?;
        let payload_bytes = segment(payload)?;
        let signature_bytes = segment(signature)?;

        let Ok(Value::Object(header_json)) = serde_json::from_slice::<Value>(&header_bytes) else {
            return Err(JwtRefusal::Header);
        };
        if header_json.contains_key("crit") || header_json.contains_key("b64") {
            return Err(JwtRefusal::Header);
        }
        if header_json.get("kid").is_some_and(|kid| !kid.is_string()) {
            return Err(JwtRefusal::Header);
        }
        if header_json.get("alg").and_then(Value::as_str) != Some(ALGORITHM) {
            return Err(JwtRefusal::Algorithm);
        }

        let secret = self.secret.secret().ok_or(JwtRefusal::NoSecret)?;
        let mut mac =
            Hmac::<Sha256>::new_from_slice(secret.bytes()).map_err(|_| JwtRefusal::NoSecret)?;
        mac.update(header.as_bytes());
        mac.update(b".");
        mac.update(payload.as_bytes());
        mac.verify_slice(&signature_bytes)
            .map_err(|_| JwtRefusal::Signature)?;

        let Ok(Value::Object(claims)) = serde_json::from_slice::<Value>(&payload_bytes) else {
            return Err(JwtRefusal::Claims);
        };
        self.check_claims(&claims)?;
        Ok(claims)
    }

    fn check_claims(&self, claims: &Map<String, Value>) -> Result<(), JwtRefusal> {
        let now = (self.now)();
        let iat = time_claim(claims, "iat")?;
        let nbf = time_claim(claims, "nbf")?;
        let exp = time_claim(claims, "exp")?;
        let Some(iat) = iat else {
            return Err(JwtRefusal::Claims);
        };
        if iat > now || nbf.is_some_and(|nbf| nbf > now) {
            return Err(JwtRefusal::NotYetValid);
        }
        if exp.is_none_or(|exp| exp <= now) {
            return Err(JwtRefusal::Expired);
        }
        if claims.contains_key("aud") {
            return Err(JwtRefusal::Audience);
        }
        if claims.get("sub").is_some_and(|sub| !sub.is_string()) {
            return Err(JwtRefusal::Claims);
        }
        match claims.get("jti") {
            Some(Value::String(jti)) if !jti.is_empty() => {}
            _ => return Err(JwtRefusal::Claims),
        }
        if claims.get("type").and_then(Value::as_str) == Some("reset") {
            return Err(JwtRefusal::NotSession);
        }
        Ok(())
    }

    fn check_account(&self, claims: &Map<String, Value>) -> Result<(), JwtRefusal> {
        let jti = claims
            .get("jti")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match self.ledger.jti_revoked(jti) {
            None => return Err(JwtRefusal::LedgerUnavailable),
            Some(true) => return Err(JwtRefusal::Revoked),
            Some(false) => {}
        }
        let changed = self
            .ledger
            .password_changed_at()
            .ok_or(JwtRefusal::LedgerUnavailable)?;
        // `iat` was checked to be a number above.
        let iat = claims
            .get("iat")
            .and_then(Value::as_f64)
            .ok_or(JwtRefusal::Claims)?;
        if changed > 0.0 && iat + PASSWORD_CHANGE_SKEW_SECONDS < changed {
            return Err(JwtRefusal::PasswordChanged);
        }
        let binding = self
            .ledger
            .session_binding()
            .ok_or(JwtRefusal::LedgerUnavailable)?;
        if let Some((operator, epoch)) = binding {
            let token_operator = claims.get("oid").and_then(Value::as_str);
            let token_epoch = claims.get("epoch").and_then(|value| match value {
                Value::Number(number) => number.as_i64(),
                _ => None,
            });
            let same_operator = token_operator.is_some_and(|token_operator| {
                token_operator.len() == operator.len()
                    && constant_time_eq(token_operator.as_bytes(), operator.as_bytes())
            });
            if !same_operator || token_epoch != Some(epoch) {
                return Err(JwtRefusal::Unbound);
            }
        }
        Ok(())
    }
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .fold(0_u8, |diff, (a, b)| diff | (a ^ b))
            == 0
}

impl TokenVerifier for JwtVerifier {
    fn verify(&self, token: &str) -> Option<Map<String, Value>> {
        self.check(token).ok()
    }
}

#[cfg(test)]
mod tests;
