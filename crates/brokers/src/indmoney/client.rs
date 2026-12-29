//! Requests to INDmoney and what its refusals mean.

use std::time::Duration;

use flinttrade_core::brokers::BrokerErrorKind;
use flinttrade_core::brokers::indmoney::indmoney_error_kind;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderName, HeaderValue};
use reqwest::redirect::Policy;
use reqwest::{Method, StatusCode};
use serde_json::Value;

use crate::account::ReadError;
use crate::transport::encode_query;

/// How long one call may take.
const CALL_LIMIT: Duration = Duration::from_secs(20);

/// Why a request gave nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Failed {
    /// No answer came.
    NoAnswer,
    /// An answer came that is not one of INDmoney's.
    Unreadable,
    /// INDmoney said no.
    Refused {
        /// The HTTP status, which can be 200.
        status: u16,
        /// INDmoney's kind of error, or empty when it gave none.
        kind: String,
        /// Its words, or empty.
        message: String,
    },
}

impl Failed {
    /// What a person is told INDmoney answered.
    pub(super) fn code(self) -> String {
        match self {
            Self::NoAnswer => "no_answer".to_owned(),
            Self::Unreadable => "unreadable".to_owned(),
            Self::Refused { status, kind, .. } if kind.is_empty() => status.to_string(),
            Self::Refused { kind, .. } => kind,
        }
    }

    /// What it means for a read.
    pub(super) fn read_error(&self) -> ReadError {
        let (status, kind, message) = match self {
            Self::NoAnswer => return ReadError::NoAnswer,
            Self::Unreadable => return ReadError::Unreadable,
            Self::Refused {
                status,
                kind,
                message,
            } => (*status, kind.as_str(), message),
        };
        ReadError::Broker(match (status, kind) {
            (401, "") => return ReadError::SignInNeeded,
            (_, "TooManyRequestsException") => return ReadError::TooFast,
            (403, "") => BrokerErrorKind::AuthFailed,
            // A read has no order to be wrong about.
            (_, "InvalidRequestException" | "RequestValidationException") => {
                BrokerErrorKind::DataError
            }
            _ => match indmoney_error_kind(status, kind, message) {
                BrokerErrorKind::SessionExpired => return ReadError::SignInNeeded,
                BrokerErrorKind::RateLimited => return ReadError::TooFast,
                kind => kind,
            },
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

    /// The whole answer, unless it is a refusal. `proof` says who asks.
    async fn send(
        &self,
        method: Method,
        url: &str,
        (header, proof): (HeaderName, &str),
        body: Option<&Value>,
    ) -> Result<Value, Failed> {
        let refused = |status: StatusCode, kind: &str, message: &str| Failed::Refused {
            status: status.as_u16(),
            kind: kind.to_owned(),
            message: message.to_owned(),
        };
        // What no header can carry is not one of INDmoney's.
        let mut proof =
            HeaderValue::from_str(proof).map_err(|_| refused(StatusCode::UNAUTHORIZED, "", ""))?;
        proof.set_sensitive(true);
        let mut request = self
            .0
            .request(method, url)
            .header(ACCEPT, "application/json")
            .header(header, proof);
        if let Some(body) = body {
            request = request
                .header(CONTENT_TYPE, "application/json")
                .body(body.to_string());
        }
        let answer = request.send().await.map_err(|_| Failed::NoAnswer)?;
        let status = answer.status();
        let text = answer.text().await.map_err(|_| Failed::NoAnswer)?;
        let body: Option<Value> = serde_json::from_str(&text).ok();
        // INDmoney refuses in more than one shape.
        let failure = body.as_ref().is_some_and(|body| {
            body["success"] == false
                || body["status"].as_str().is_some_and(|status| {
                    status.eq_ignore_ascii_case("error") || status.eq_ignore_ascii_case("failure")
                })
        });
        if failure || !status.is_success() {
            let text = |name: &str| {
                body.as_ref()
                    .and_then(|body| body.get(name)?.as_str())
                    .unwrap_or_default()
            };
            return Err(refused(status, text("error_type"), text("message")));
        }
        body.ok_or(Failed::Unreadable)
    }

    /// The `data` of an answer INDmoney calls a success, to the holder of
    /// `token`. With `body` it is a question too: INDmoney takes some of
    /// them as a GET with one.
    pub(super) async fn data(
        &self,
        base: &str,
        path: &str,
        query: &[(&str, String)],
        token: &str,
        body: Option<&Value>,
    ) -> Result<Value, Failed> {
        let mut url = format!("{base}{path}");
        if !query.is_empty() {
            url = format!("{url}?{}", encode_query(query));
        }
        // The token goes as it is, with no `Bearer` before it.
        let mut answer = self
            .send(Method::GET, &url, (AUTHORIZATION, token), body)
            .await?;
        if answer["status"] != "success" {
            return Err(Failed::Unreadable);
        }
        answer
            .get_mut("data")
            .map(Value::take)
            .ok_or(Failed::Unreadable)
    }

    /// Asks for a new token as the client `id`.
    pub(super) async fn mint(&self, url: &str, id: &str, codes: &Value) -> Result<Value, Failed> {
        let id = (HeaderName::from_static("x-api-key"), id);
        self.send(Method::POST, url, id, Some(codes)).await
    }
}
