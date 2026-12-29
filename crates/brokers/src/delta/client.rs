//! Signed reads from Delta Exchange.

use std::time::Duration;

use hmac::{Hmac, KeyInit as _, Mac as _};
use reqwest::redirect::Policy;
use serde_json::Value;
use sha2::Sha256;
use time::OffsetDateTime;

use crate::transport::encode_query;

/// How long one call may take.
const CALL_LIMIT: Duration = Duration::from_secs(20);
/// Delta refuses a request that does not name its client.
const USER_AGENT: &str = "FlintTrade";

/// One app's key at one of Delta's sites.
#[derive(Clone, Copy)]
pub(super) struct Key<'a> {
    pub(super) base: &'a str,
    pub(super) id: &'a str,
    pub(super) secret: &'a str,
}

/// Why a read gave nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Failed {
    /// No answer came.
    NoAnswer,
    /// An answer came that is not one of Delta's.
    Unreadable,
    /// Delta said no.
    Refused {
        /// The HTTP status.
        status: u16,
        /// Delta's code, or empty when it gave none.
        code: String,
        /// Its words, or empty.
        message: String,
    },
}

/// The signature of a read of `target`, its path and query, at `timestamp`.
fn sign(secret: &str, timestamp: &str, target: &str) -> String {
    use std::fmt::Write as _;
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC takes any key length");
    for part in ["GET", timestamp, target] {
        mac.update(part.as_bytes());
    }
    let mut hex = String::new();
    for byte in mac.finalize().into_bytes() {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Delta writes its error as `{"error":{"code":…}}` or
/// `{"error":"…","message":"…"}`.
fn refusal(status: u16, body: &Value) -> Failed {
    let error = body.get("error").unwrap_or(&Value::Null);
    let text = |value: Option<&Value>| value.and_then(Value::as_str).unwrap_or_default().to_owned();
    Failed::Refused {
        status,
        code: text(error.get("code").or(Some(error))),
        message: text(error.get("message").or_else(|| body.get("message"))),
    }
}

/// The HTTP client. It follows no redirect, which would take the signed
/// headers somewhere else.
#[derive(Debug, Clone)]
pub(super) struct Client(reqwest::Client);

impl Client {
    pub(super) fn new() -> Result<Self, reqwest::Error> {
        reqwest::Client::builder()
            .timeout(CALL_LIMIT)
            .redirect(Policy::none())
            .user_agent(USER_AGENT)
            .build()
            .map(Self)
    }

    /// The whole answer to a read of `path`, once Delta calls it a success.
    pub(super) async fn read(
        &self,
        key: Key<'_>,
        path: &str,
        query: &[(&str, String)],
        now: OffsetDateTime,
    ) -> Result<Value, Failed> {
        let target = if query.is_empty() {
            path.to_owned()
        } else {
            format!("{path}?{}", encode_query(query))
        };
        let timestamp = now.unix_timestamp().to_string();
        let answer = self
            .0
            .get(format!("{}{target}", key.base))
            .header("api-key", key.id)
            .header("signature", sign(key.secret, &timestamp, &target))
            .header("timestamp", timestamp)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|_| Failed::NoAnswer)?;
        let status = answer.status();
        let text = answer.text().await.map_err(|_| Failed::NoAnswer)?;
        let body: Option<Value> = serde_json::from_str(&text).ok();
        if !status.is_success() {
            return Err(refusal(status.as_u16(), &body.unwrap_or_default()));
        }
        let body = body.ok_or(Failed::Unreadable)?;
        match body.get("success").and_then(Value::as_bool) {
            Some(true) => Ok(body),
            Some(false) => Err(refusal(status.as_u16(), &body)),
            None => Err(Failed::Unreadable),
        }
    }
}
