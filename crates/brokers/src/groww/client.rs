//! Requests to Groww and what its refusals mean.

use std::time::Duration;

use flinttrade_core::brokers::BrokerErrorKind;
use flinttrade_core::brokers::groww::groww_error_kind;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use reqwest::redirect::Policy;
use serde_json::Value;

use crate::account::ReadError;
use crate::transport::encode_query;

/// How long one call may take.
const CALL_LIMIT: Duration = Duration::from_secs(20);
/// The version of Groww's API every request must name.
const VERSION: &str = "1.0";

/// Why a request gave nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Failed {
    /// No answer came.
    NoAnswer,
    /// An answer came that is not one of Groww's.
    Unreadable,
    /// Groww said no.
    Refused {
        /// The HTTP status, which can be 200.
        status: u16,
        /// Groww's code, or empty when it gave none.
        code: String,
        /// Its words, or empty.
        message: String,
        /// The path that was asked.
        path: String,
    },
}

impl Failed {
    /// What a person is told Groww answered.
    pub(super) fn code(self) -> String {
        match self {
            Self::NoAnswer => "no_answer".to_owned(),
            Self::Unreadable => "unreadable".to_owned(),
            Self::Refused { status, code, .. } if code.is_empty() => status.to_string(),
            Self::Refused { code, .. } => code,
        }
    }

    /// What it means for a read.
    pub(super) fn read_error(&self) -> ReadError {
        let (status, code, message, path) = match self {
            Self::NoAnswer => return ReadError::NoAnswer,
            Self::Unreadable => return ReadError::Unreadable,
            Self::Refused {
                status,
                code,
                message,
                path,
            } => (*status, code.as_str(), message, path),
        };
        ReadError::Broker(match groww_error_kind(status, message, path) {
            BrokerErrorKind::SessionExpired => return ReadError::SignInNeeded,
            BrokerErrorKind::RateLimited => return ReadError::TooFast,
            // Said by neither the status nor the words, so by the code.
            BrokerErrorKind::Unclassified | BrokerErrorKind::OrderRejected => match code {
                "GA000" | "GA003" => BrokerErrorKind::BrokerInternal,
                "GA001" | "GA004" | "GA006" => BrokerErrorKind::DataError,
                "GA005" => BrokerErrorKind::AuthFailed,
                _ if status == 403 => BrokerErrorKind::AuthFailed,
                _ => BrokerErrorKind::Unclassified,
            },
            kind => kind,
        })
    }
}

/// The HTTP client. It follows no redirect, which would take the token
/// somewhere else.
#[derive(Debug, Clone)]
pub(super) struct Client(reqwest::Client);

impl Client {
    pub(super) fn new() -> Result<Self, reqwest::Error> {
        reqwest::Client::builder()
            .timeout(CALL_LIMIT)
            .redirect(Policy::none())
            .build()
            .map(Self)
    }

    /// The whole answer about `path` to the holder of `bearer`, unless it is
    /// a refusal. With `body` it is a question, never an order.
    pub(super) async fn ask(
        &self,
        base: &str,
        path: &str,
        query: &[(&str, String)],
        bearer: &str,
        body: Option<&Value>,
    ) -> Result<Value, Failed> {
        let refused = |status, code: &str, message: &str| Failed::Refused {
            status,
            code: code.to_owned(),
            message: message.to_owned(),
            path: path.to_owned(),
        };
        // A token no header can carry is not one of Groww's.
        let mut bearer =
            HeaderValue::from_str(&format!("Bearer {bearer}")).map_err(|_| refused(401, "", ""))?;
        bearer.set_sensitive(true);
        let mut url = format!("{base}{path}");
        if !query.is_empty() {
            url = format!("{url}?{}", encode_query(query));
        }
        let request = match body {
            None => self.0.get(url),
            Some(body) => self
                .0
                .post(url)
                .header(CONTENT_TYPE, "application/json")
                .body(body.to_string()),
        };
        let answer = request
            .header(ACCEPT, "application/json")
            .header(AUTHORIZATION, bearer)
            .header("X-API-VERSION", VERSION)
            .send()
            .await
            .map_err(|_| Failed::NoAnswer)?;
        let status = answer.status();
        let text = answer.text().await.map_err(|_| Failed::NoAnswer)?;
        let body: Option<Value> = serde_json::from_str(&text).ok();
        let failure = body
            .as_ref()
            .is_some_and(|body| body["status"] == "FAILURE");
        if failure || !status.is_success() {
            let error = body.as_ref().and_then(|body| body.get("error"));
            let text = |name: &str| {
                error
                    .and_then(|error| error.get(name)?.as_str())
                    .unwrap_or_default()
            };
            return Err(refused(status.as_u16(), text("code"), text("message")));
        }
        body.ok_or(Failed::Unreadable)
    }

    /// The `payload` of an answer Groww calls a success.
    pub(super) async fn payload(
        &self,
        base: &str,
        path: &str,
        query: &[(&str, String)],
        bearer: &str,
        body: Option<&Value>,
    ) -> Result<Value, Failed> {
        let mut answer = self.ask(base, path, query, bearer, body).await?;
        match answer.get_mut("payload") {
            Some(payload) if !payload.is_null() => {
                let payload = payload.take();
                if answer["status"] == "SUCCESS" {
                    return Ok(payload);
                }
                Err(Failed::Unreadable)
            }
            _ => Err(Failed::Unreadable),
        }
    }
}
