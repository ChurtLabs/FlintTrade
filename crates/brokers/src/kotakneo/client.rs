//! Requests to Kotak Neo and what its refusals mean.

use std::time::Duration;

use flinttrade_core::brokers::BrokerErrorKind;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderName, HeaderValue};
use reqwest::redirect::Policy;
use serde_json::Value;

use crate::account::ReadError;
use crate::secret::AccessToken;
use crate::transport::encode;

/// Kotak's code for a list with nothing in it, which it words as a refusal.
const NO_DATA: i64 = 5203;

/// Why a request gave nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Failed {
    /// Nothing reached Kotak.
    NotSent,
    /// No answer came.
    NoAnswer,
    /// An answer came that is not one of Kotak's.
    Unreadable,
    /// Kotak has nothing of what was asked for.
    NoData,
    /// Kotak said no.
    Refused {
        /// The HTTP status, or Kotak's own when it says no with a 200.
        status: i64,
        /// Its code, or empty when it gave none.
        code: String,
        /// Its words, for the person only.
        message: String,
    },
}

impl Failed {
    /// A session or key that is not one of Kotak's.
    pub(super) const fn signed_out() -> Self {
        Self::Refused {
            status: 401,
            code: String::new(),
            message: String::new(),
        }
    }

    /// What it means for a read.
    pub(super) fn read_error(&self) -> ReadError {
        let status = match self {
            Self::NotSent | Self::NoAnswer => return ReadError::NoAnswer,
            Self::Unreadable => return ReadError::Unreadable,
            Self::NoData => return ReadError::Broker(BrokerErrorKind::DataError),
            Self::Refused { status, .. } => *status,
        };
        ReadError::Broker(match status {
            // Kotak documents 403 as a session that has ended.
            401 | 403 => return ReadError::SignInNeeded,
            429 => return ReadError::TooFast,
            400 => BrokerErrorKind::DataError,
            500..600 => BrokerErrorKind::BrokerInternal,
            _ => BrokerErrorKind::Unclassified,
        })
    }
}

/// What a request carries.
pub(super) enum Carried<'a> {
    Nothing,
    Json(&'a Value),
    /// JSON in the form field `jData`.
    Form(&'a Value),
}

/// The HTTP client. It follows no redirect, which would take the token
/// somewhere else, and sends nothing twice.
#[derive(Debug, Clone)]
pub(super) struct Client(reqwest::Client);

impl Client {
    /// One that gives each answer up after `limit`.
    pub(super) fn new(limit: Duration) -> Result<Self, reqwest::Error> {
        reqwest::Client::builder()
            .timeout(limit)
            .redirect(Policy::none())
            .retry(reqwest::retry::never())
            .build()
            .map(Self)
    }

    /// The whole answer, unless it is a refusal.
    pub(super) async fn ask(
        &self,
        url: &str,
        headers: &[(&'static str, &str)],
        carried: Carried<'_>,
    ) -> Result<Value, Failed> {
        let mut request = match carried {
            Carried::Nothing => self.0.get(url),
            Carried::Json(body) => self
                .0
                .post(url)
                .header(CONTENT_TYPE, "application/json")
                .body(body.to_string()),
            Carried::Form(body) => self
                .0
                .post(url)
                .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(format!("jData={}", encode(&body.to_string()))),
        }
        .header(ACCEPT, "application/json");
        for (name, value) in headers {
            // What no header can carry is not one of Kotak's.
            let mut value = HeaderValue::from_str(value).map_err(|_| Failed::signed_out())?;
            value.set_sensitive(true);
            request = request.header(HeaderName::from_static(name), value);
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
        match body {
            Some(body) if body["stCode"] == NO_DATA => Err(Failed::NoData),
            Some(body) if status.is_success() && !is_refusal(&body) => Ok(body),
            None if status.is_success() => Err(Failed::Unreadable),
            body => {
                let own = body.as_ref().and_then(|body| body["stCode"].as_i64());
                let code = body
                    .as_ref()
                    .and_then(|body| body["error"][0]["code"].as_str())
                    .map(ToOwned::to_owned);
                let message = body.as_ref().and_then(|body| {
                    let words = [
                        &body["errMsg"],
                        &body["emsg"],
                        &body["message"],
                        &body["error"][0]["message"],
                    ];
                    words.into_iter().find_map(Value::as_str)
                });
                Err(Failed::Refused {
                    message: message.unwrap_or_default().to_owned(),
                    status: own
                        .filter(|_| status.is_success())
                        .unwrap_or_else(|| i64::from(status.as_u16())),
                    code: code
                        .or_else(|| own.map(|own| own.to_string()))
                        .unwrap_or_default(),
                })
            }
        }
    }
}

/// Whether an answer that came with a success's status is a refusal. Kotak
/// has several shapes for one.
fn is_refusal(body: &Value) -> bool {
    let not = |name: &str, good: &str| {
        body[name]
            .as_str()
            .is_some_and(|said| !said.eq_ignore_ascii_case(good))
    };
    !body["error"].is_null()
        || !body["Error"].is_null()
        || not("stat", "Ok")
        || not("status", "success")
}

/// One signed-in account's calls.
pub struct KotakNeoWire {
    pub(super) client: Client,
    pub(super) base: String,
    pub(super) sid: AccessToken,
    pub(super) key: AccessToken,
    pub(super) token: AccessToken,
}

impl std::fmt::Debug for KotakNeoWire {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KotakNeoWire").finish_non_exhaustive()
    }
}

impl KotakNeoWire {
    /// The rows of a list, none when Kotak has no data.
    pub(super) async fn list(&self, path: &str) -> Result<Vec<Value>, Failed> {
        let headers = [
            ("sid", self.sid.expose_secret()),
            ("auth", self.token.expose_secret()),
        ];
        let url = format!("{}{path}", self.base);
        match self.client.ask(&url, &headers, Carried::Nothing).await {
            Ok(answer) => rows(answer).ok_or(Failed::Unreadable),
            Err(Failed::NoData) => Ok(Vec::new()),
            Err(failed) => Err(failed),
        }
    }

    /// Sends a write, once.
    pub(super) async fn write(&self, path: &str, body: &Value) -> Result<Value, Failed> {
        let headers = [
            ("authorization", self.key.expose_secret()),
            ("sid", self.sid.expose_secret()),
            ("auth", self.token.expose_secret()),
        ];
        let url = format!("{}{path}", self.base);
        self.client.ask(&url, &headers, Carried::Form(body)).await
    }
}

/// The rows in a list's answer.
pub(super) fn rows(mut answer: Value) -> Option<Vec<Value>> {
    match answer.get_mut("data").map(Value::take) {
        Some(Value::Array(rows)) => Some(rows),
        _ => None,
    }
}
