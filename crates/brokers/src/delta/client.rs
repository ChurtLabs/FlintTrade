//! Signed calls to Delta Exchange.

use std::collections::BTreeSet;
use std::time::Duration;

use hmac::{Hmac, KeyInit as _, Mac as _};
use reqwest::redirect::Policy;
use reqwest::{Method, header};
use serde_json::Value;
use sha2::Sha256;
use time::OffsetDateTime;

use crate::secret::AccessToken;
use crate::transport::{encode, encode_query};

/// How long one call may take.
pub(super) const CALL_LIMIT: Duration = Duration::from_secs(20);
/// Delta refuses a request that does not name its client.
const USER_AGENT: &str = "FlintTrade";
/// The most rows Delta gives at once.
const PAGE: &str = "50";
/// The most pages read of one list.
const MOST_PAGES: usize = 100;

/// Why a call gave nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Failed {
    /// The call never left: no connection opened.
    NotSent,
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

/// The signature of a call: its method, time, path with query, and body.
fn sign(secret: &str, parts: [&str; 4]) -> String {
    use std::fmt::Write as _;
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC takes any key length");
    for part in parts {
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
/// headers somewhere else, and sends nothing twice.
pub(super) fn http(limit: Duration) -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .timeout(limit)
        .redirect(Policy::none())
        .retry(reqwest::retry::never())
        .user_agent(USER_AGENT)
        .build()
}

/// One signed-in account's calls: a key at one of Delta's sites, and what
/// signs with it.
pub struct DeltaWire {
    pub(super) client: reqwest::Client,
    /// The site's address.
    pub(super) base: String,
    /// The key's public half.
    pub(super) id: String,
    pub(super) secret: AccessToken,
    pub(super) now: fn() -> OffsetDateTime,
}

impl std::fmt::Debug for DeltaWire {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeltaWire").finish_non_exhaustive()
    }
}

/// What an answer gives.
pub(super) fn result(answer: &Value) -> Result<&Value, Failed> {
    answer.get("result").ok_or(Failed::Unreadable)
}

/// The rows an answer gives.
pub(super) fn rows(answer: &Value) -> Result<&Vec<Value>, Failed> {
    result(answer)?.as_array().ok_or(Failed::Unreadable)
}

impl DeltaWire {
    /// The time now, as Delta filters by: microseconds, `ago` earlier.
    pub(super) fn micros(&self, ago: time::Duration) -> String {
        ((self.now)() - ago)
            .unix_timestamp_nanos()
            .checked_div(1_000)
            .unwrap_or_default()
            .to_string()
    }

    /// The whole answer to a read of `path`, once Delta calls it a success.
    pub(super) async fn read(&self, path: &str, query: &[(&str, String)]) -> Result<Value, Failed> {
        if query.is_empty() {
            return self.call(Method::GET, path, String::new()).await;
        }
        let target = format!("{path}?{}", encode_query(query));
        self.call(Method::GET, &target, String::new()).await
    }

    /// The whole answer to a write, sent once.
    pub(super) async fn write(
        &self,
        method: Method,
        path: &str,
        body: &Value,
    ) -> Result<Value, Failed> {
        self.call(method, path, body.to_string()).await
    }

    async fn call(&self, method: Method, target: &str, body: String) -> Result<Value, Failed> {
        let timestamp = (self.now)().unix_timestamp().to_string();
        let signature = sign(
            self.secret.expose_secret(),
            [method.as_str(), &timestamp, target, &body],
        );
        let mut request = self
            .client
            .request(method, format!("{}{target}", self.base))
            .header("api-key", &self.id)
            .header("signature", signature)
            .header("timestamp", timestamp)
            .header(header::ACCEPT, "application/json");
        if !body.is_empty() {
            request = request
                .header(header::CONTENT_TYPE, "application/json")
                .body(body);
        }
        let answer = request.send().await.map_err(|error| {
            if error.is_connect() || error.is_builder() {
                Failed::NotSent
            } else {
                Failed::NoAnswer
            }
        })?;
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

    /// Every row of a list Delta gives page by page. One whose end is not
    /// reached is refused, never cut short.
    pub(super) async fn pages(
        &self,
        path: &str,
        filters: &[(&'static str, String)],
    ) -> Result<Vec<Value>, Failed> {
        let mut query = filters.to_vec();
        query.push(("page_size", PAGE.to_owned()));
        let first = query.len();
        let mut seen = BTreeSet::new();
        let mut all = Vec::new();
        for _ in 0..MOST_PAGES {
            let answer = self.read(path, &query).await?;
            all.extend(rows(&answer)?.iter().cloned());
            let after = answer.get("meta").and_then(|meta| meta.get("after"));
            match after.ok_or(Failed::Unreadable)? {
                Value::Null => return Ok(all),
                Value::String(after) if seen.insert(after.clone()) => {
                    query.truncate(first);
                    query.push(("after", after.clone()));
                }
                _ => break,
            }
        }
        Err(Failed::Unreadable)
    }

    /// What Delta answers about one thing under `path`.
    pub(super) async fn one(&self, path: &str, name: &str) -> Result<Value, Failed> {
        let answer = self.read(&format!("{path}/{}", encode(name)), &[]).await?;
        result(&answer).cloned()
    }
}
