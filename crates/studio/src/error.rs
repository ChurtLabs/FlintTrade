//! Unsloth Studio's error formats, read as one shape.
//!
//! Studio answers an error in one of three bodies, by path
//! (`studio/backend/utils/api_errors.py` at [`crate::pin::UNSLOTH_COMMIT`]):
//!
//! - FastAPI's own `{"detail": ...}` on every path outside `/v1`, and on
//!   `/v1/systemone`, which keeps it on purpose. `detail` is a text, an
//!   object, or for a refused body (HTTP 422) a list of issues
//!   `{type, loc, msg, input?, ctx?}`, at most 20 of them, with long inputs
//!   cut short.
//! - OpenAI's `{"error": {"message", "type", "param", "code"}}` on the other
//!   `/v1` paths; a refused body there is HTTP 400, not 422, with the first
//!   issue as `"loc: msg"` and the field in `param`.
//! - Anthropic's `{"type": "error", "request_id": null, "error": {"type",
//!   "message"}}` on `/v1/messages`.
//!
//! Some refusals also carry the header `X-Unsloth-Problem: <code> k=v ...`
//! ([`Problem`]) and `Retry-After` in whole seconds ([`retry_after`]). A
//! load or unload that failed after Studio had already sent 200 arrives as
//! `{"_deferred_error": {...}}`, which [`crate::client::read_settled`] reads.
//!
//! [`StudioError::read`] turns any of these into one [`StudioError`], and
//! [`StudioError::cause`] sorts it by what the desk does about it: a key
//! Studio refused, a key too narrow for the route, a key that is not the
//! owner's, a busy Studio, and so on. Nothing here ever holds a key: the
//! credential checks Studio makes say only that a key was refused.

use serde_json::Value;

/// The header Studio puts a machine-readable failure code in.
pub const PROBLEM_HEADER: &str = "X-Unsloth-Problem";

/// The start of the 403 Studio gives an inference-only key on any route
/// outside its list (`INFERENCE_ONLY_KEY_DETAIL`).
pub const INFERENCE_ONLY_PREFIX: &str = "This API key is inference only";

/// The 403 for a managed account's key on an owner-only route.
pub const NOT_OWNER: &str = "Only the installation owner can do this";

/// The 403 while the seeded password must still be changed (password
/// sessions only; keys are not held back).
pub const PASSWORD_CHANGE_REQUIRED: &str = "Password change required";

/// The 401 for a bad, revoked or expired key.
pub const INVALID_KEY: &str = "Invalid or expired API key";

/// The start of the 401 for the example's placeholder key.
pub const PLACEHOLDER_PREFIX: &str = "This is the placeholder key from the example";

/// The longest message kept, in characters: Studio cuts echoed input at
/// 200, so a whole message is rarely longer.
pub const MAX_MESSAGE: usize = 600;

/// Which of Studio's three error bodies an answer came in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Envelope {
    /// FastAPI's `{"detail": ...}`.
    Detail,
    /// OpenAI's `{"error": {...}}`.
    OpenAi,
    /// Anthropic's `{"type": "error", "error": {...}}`.
    Anthropic,
    /// No JSON error body: an empty body, or text from something in
    /// front of Studio.
    Plain,
}

/// One refused field of a request body, from a 422 `detail` list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    /// Where: `["body", "training_type"]`, as text.
    pub loc: Vec<String>,
    /// What is wrong.
    pub msg: String,
    /// Pydantic's kind of error, such as `literal_error` or
    /// `missing`; `too_many_errors` for the line Studio adds past 20.
    pub kind: String,
}

impl Issue {
    /// `training_type: Input should be ...`, the way Studio words the first
    /// issue on `/v1` paths: `body` left out of the place.
    #[must_use]
    pub fn summary(&self) -> String {
        let place: Vec<&str> = self
            .loc
            .iter()
            .map(String::as_str)
            .filter(|part| *part != "body")
            .collect();
        if place.is_empty() {
            self.msg.clone()
        } else {
            format!("{}: {}", place.join("."), self.msg)
        }
    }
}

/// An error answer from Studio, whichever body it came in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StudioError {
    /// The HTTP status.
    pub status: u16,
    /// Which body it came in.
    pub envelope: Envelope,
    /// What Studio said, as one line of text, at most [`MAX_MESSAGE`]
    /// characters.
    pub message: String,
    /// The OpenAI or Anthropic error type (`invalid_request_error`,
    /// `authentication_error`, `overloaded_error`, ...), or the `type` of an
    /// object `detail` that has one.
    pub kind: Option<String>,
    /// A stable code, when Studio gave one (`model_loading`, `gpu_busy`).
    pub code: Option<String>,
    /// The refused field, on `/v1` paths.
    pub param: Option<String>,
    /// Every refused field of a 422.
    pub issues: Vec<Issue>,
}

/// What an error means for the caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// 401: the key is wrong, revoked or expired. Ask for a new key.
    BadKey,
    /// 401 for the example's placeholder key `sk-unsloth-YOUR_KEY`.
    PlaceholderKey,
    /// 403: an inference-only key on a route only a full key reaches.
    InferenceOnlyKey,
    /// 403: a managed account's key on a route only the installation's
    /// owner may use.
    NotOwner,
    /// 403 until the seeded password is changed in Studio's own window.
    PasswordChangeRequired,
    /// Another 403.
    Forbidden,
    /// 404: no such route on this Studio, or no such model, job or key.
    NotFound,
    /// 400 or 422: Studio refused the request's body or query.
    Invalid,
    /// 409: something else holds what the request needs, or it changed
    /// meanwhile.
    Conflict,
    /// 413: the body is larger than Studio takes.
    TooLarge,
    /// 429: too many requests; wait.
    RateLimited,
    /// 529: too many requests are waiting; this one only is refused.
    Overloaded,
    /// 503: Studio is starting, loading or busy; try again later.
    Unavailable,
    /// Another 5xx: Studio failed.
    Failed,
    /// Any other status.
    Other,
}

impl StudioError {
    /// Reads an error answer's status and body. Never fails: a body that is
    /// not one of Studio's is kept as text.
    #[must_use]
    pub fn read(status: u16, body: &[u8]) -> Self {
        let mut error = Self {
            status,
            envelope: Envelope::Plain,
            message: String::new(),
            kind: None,
            code: None,
            param: None,
            issues: Vec::new(),
        };
        match serde_json::from_slice::<Value>(body) {
            Ok(Value::Object(fields)) => error.fill(&fields),
            _ => error.message = clip(String::from_utf8_lossy(body).trim()),
        }
        error
    }

    fn fill(&mut self, fields: &serde_json::Map<String, Value>) {
        if let Some(Value::Object(inner)) = fields.get("error") {
            self.envelope = if fields.get("type").and_then(Value::as_str) == Some("error") {
                Envelope::Anthropic
            } else {
                Envelope::OpenAi
            };
            self.message = clip(&text(inner.get("message")));
            self.kind = word(inner.get("type"));
            self.code = word(inner.get("code"));
            self.param = word(inner.get("param"));
        } else if let Some(detail) = fields.get("detail") {
            self.envelope = Envelope::Detail;
            match detail {
                Value::String(said) => self.message = clip(said),
                Value::Array(list) => {
                    self.issues = list.iter().filter_map(issue).collect();
                    self.message = clip(
                        &self
                            .issues
                            .first()
                            .map_or_else(|| "Invalid request".to_owned(), Issue::summary),
                    );
                }
                // An object detail: Studio's own `{error: {...}}` under
                // `detail` (the Decision API), or `{message, code, type}`.
                Value::Object(inner) => {
                    let nested = match inner.get("error") {
                        Some(Value::Object(e)) => e,
                        _ => inner,
                    };
                    let said = nested
                        .get("message")
                        .or_else(|| nested.get("detail"))
                        .map_or_else(|| detail.to_string(), |m| text(Some(m)));
                    self.message = clip(&said);
                    self.kind = word(nested.get("type"));
                    self.code = word(nested.get("code"));
                    self.param = word(nested.get("param"));
                }
                other => self.message = clip(&other.to_string()),
            }
        } else {
            self.message = clip(&Value::Object(fields.clone()).to_string());
        }
    }

    /// What the error means for the caller, from the status and, for 401
    /// and 403, Studio's fixed texts.
    #[must_use]
    pub fn cause(&self) -> Cause {
        match self.status {
            401 if self.message.starts_with(PLACEHOLDER_PREFIX) => Cause::PlaceholderKey,
            401 => Cause::BadKey,
            403 if self.message.starts_with(INFERENCE_ONLY_PREFIX) => Cause::InferenceOnlyKey,
            403 if self.message.starts_with(NOT_OWNER) => Cause::NotOwner,
            403 if self.message == PASSWORD_CHANGE_REQUIRED => Cause::PasswordChangeRequired,
            403 => Cause::Forbidden,
            404 => Cause::NotFound,
            400 | 422 => Cause::Invalid,
            409 => Cause::Conflict,
            413 => Cause::TooLarge,
            429 => Cause::RateLimited,
            529 => Cause::Overloaded,
            503 => Cause::Unavailable,
            500..=599 => Cause::Failed,
            _ => Cause::Other,
        }
    }
}

/// The message of an error body, as [`StudioError::read`] words it.
#[must_use]
pub fn message(status: u16, body: &[u8]) -> String {
    StudioError::read(status, body).message
}

/// `X-Unsloth-Problem: <code> k=v ...`: a failure code and its fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The code, such as `gpu_busy`.
    pub code: String,
    /// Its fields, in the order sent.
    pub fields: Vec<(String, String)>,
}

impl Problem {
    /// Reads the header's value; `None` when it holds no code. Studio
    /// sends only tokens of letters, digits and `_.:/-`; anything else is
    /// dropped.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        let token = |t: &str| {
            !t.is_empty()
                && t.len() <= 200
                && t.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'/' | b'-')
                })
        };
        let mut parts = value.split_ascii_whitespace();
        let code = parts.next().filter(|c| token(c))?.to_owned();
        let fields = parts
            .filter_map(|pair| pair.split_once('='))
            .filter(|(k, v)| token(k) && token(v))
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        Some(Self { code, fields })
    }

    /// The field `key`, when sent.
    #[must_use]
    pub fn field(&self, key: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

/// `Retry-After` in whole seconds, as Studio sends it; `None` for a date or
/// anything else.
#[must_use]
pub fn retry_after(value: &str) -> Option<u32> {
    value.trim().parse().ok()
}

fn issue(value: &Value) -> Option<Issue> {
    let fields = value.as_object()?;
    let loc = match fields.get("loc") {
        Some(Value::Array(parts)) => parts
            .iter()
            .map(|p| p.as_str().map_or_else(|| p.to_string(), str::to_owned))
            .collect(),
        _ => Vec::new(),
    };
    Some(Issue {
        loc,
        msg: clip(&text(fields.get("msg"))),
        kind: word(fields.get("type")).unwrap_or_default(),
    })
}

fn text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn word(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

/// One line, at most [`MAX_MESSAGE`] characters, no control characters.
fn clip(text: &str) -> String {
    let line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(MAX_MESSAGE)
        .collect();
    line.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_problem_header_reads_its_code_and_fields() {
        let p = Problem::parse("gpu_busy job=ft-1 owner=training bad=a b").unwrap();
        assert_eq!(p.code, "gpu_busy");
        assert_eq!(p.field("job"), Some("ft-1"));
        assert_eq!(p.field("owner"), Some("training"));
        assert_eq!(p.field("bad"), Some("a"));
        assert!(Problem::parse("   ").is_none());
        assert!(Problem::parse("bad!code k=v").is_none());
    }

    #[test]
    fn retry_after_takes_seconds_only() {
        assert_eq!(retry_after("5"), Some(5));
        assert_eq!(retry_after(" 30 "), Some(30));
        assert_eq!(retry_after("Wed, 21 Oct 2026 07:28:00 GMT"), None);
    }

    #[test]
    fn a_text_body_is_kept_as_one_short_line() {
        let e = StudioError::read(502, b"<html>Bad gateway\n</html>");
        assert_eq!(e.envelope, Envelope::Plain);
        assert_eq!(e.message, "<html>Bad gateway </html>");
        assert_eq!(e.cause(), Cause::Failed);
        let long = "x".repeat(5000);
        assert_eq!(
            StudioError::read(500, long.as_bytes()).message.len(),
            MAX_MESSAGE
        );
    }

    #[test]
    fn every_status_has_a_cause() {
        for (status, cause) in [
            (400, Cause::Invalid),
            (404, Cause::NotFound),
            (409, Cause::Conflict),
            (413, Cause::TooLarge),
            (422, Cause::Invalid),
            (429, Cause::RateLimited),
            (500, Cause::Failed),
            (503, Cause::Unavailable),
            (529, Cause::Overloaded),
            (418, Cause::Other),
        ] {
            assert_eq!(StudioError::read(status, b"{}").cause(), cause, "{status}");
        }
    }
}
