//! Requests to Dhan's two sites and what their refusals mean.

use std::time::Duration;

use flinttrade_core::brokers::BrokerErrorKind;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderValue};
use reqwest::redirect::Policy;
use reqwest::{Method, RequestBuilder};
use serde_json::Value;

use crate::account::ReadError;
use crate::secret::AccessToken;

const HOLDINGS_PATH: &str = "/v2/holdings";

/// How long one call may take.
pub(super) const CALL_LIMIT: Duration = Duration::from_secs(20);

/// Why a request gave nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Failed {
    /// The request never left: no connection opened.
    NotSent,
    /// No answer came.
    NoAnswer,
    /// An answer came that is not one of Dhan's.
    Unreadable,
    /// Dhan said no.
    Refused {
        /// The HTTP status.
        status: u16,
        /// Dhan's code, or empty when it gave none.
        code: String,
        /// Its words, or empty.
        message: String,
    },
}

impl Failed {
    /// What a person is told Dhan answered.
    pub(super) fn code(self) -> String {
        match self {
            Self::NotSent | Self::NoAnswer => "no_answer".to_owned(),
            Self::Unreadable => "unreadable".to_owned(),
            Self::Refused { status, code, .. } if code.is_empty() => status.to_string(),
            Self::Refused { code, .. } => code,
        }
    }

    /// What it means for a read. The `DH-` codes are the trading calls', the
    /// plain ones the market data calls'.
    pub(super) fn read_error(&self) -> ReadError {
        let (status, code) = match self {
            Self::NotSent | Self::NoAnswer => return ReadError::NoAnswer,
            Self::Unreadable => return ReadError::Unreadable,
            Self::Refused { status, code, .. } => (*status, code.as_str()),
        };
        let kind = match (status, code) {
            (_, "DH-901" | "807" | "808" | "809" | "810") | (401, "") => {
                return ReadError::SignInNeeded;
            }
            (429, _) | (_, "DH-904" | "805") => return ReadError::TooFast,
            // No access to these calls, or no data plan.
            (_, "DH-902" | "DH-903" | "806") | (401 | 403, _) => BrokerErrorKind::AuthFailed,
            (_, "DH-905" | "DH-907" | "804" | "811" | "812" | "813" | "814") => {
                BrokerErrorKind::DataError
            }
            (_, "DH-908" | "800") => BrokerErrorKind::BrokerInternal,
            (_, "DH-909") => BrokerErrorKind::Network,
            (500.., _) => BrokerErrorKind::BrokerInternal,
            _ => BrokerErrorKind::Unclassified,
        };
        ReadError::Broker(kind)
    }
}

/// Dhan's refusal in `body`, when it is one: `{"errorCode":…}`, or
/// `{"data":{"806":"…"},"status":"failed"}` from the market data calls.
fn refusal(status: u16, body: &Value) -> Option<Failed> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let (code, message) = match body.get("errorCode") {
        Some(Value::String(code)) if !code.is_empty() => {
            (code.clone(), text(&body["errorMessage"]))
        }
        _ if body["status"] == "failed" => body["data"]
            .as_object()
            .and_then(|data| data.iter().next())
            .map(|(code, message)| (code.clone(), text(message)))
            .unwrap_or_default(),
        _ => return None,
    };
    Some(Failed::Refused {
        status,
        code,
        message,
    })
}

/// The HTTP client. It follows no redirect, which would take the token or
/// the app's secret somewhere else, and sends nothing twice.
#[derive(Debug, Clone)]
pub(super) struct Client(reqwest::Client);

/// `text` as a header that is never logged; `None` when it cannot be one.
fn hidden(text: &str) -> Option<HeaderValue> {
    let mut value = HeaderValue::from_str(text).ok()?;
    value.set_sensitive(true);
    Some(value)
}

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

    /// Dhan's answer; null for one that is empty.
    async fn send(request: RequestBuilder) -> Result<Value, Failed> {
        let answer = request
            .header(ACCEPT, "application/json")
            .send()
            .await
            .map_err(|error| {
                if error.is_connect() || error.is_builder() {
                    Failed::NotSent
                } else {
                    Failed::NoAnswer
                }
            })?;
        let status = answer.status();
        let text = answer.text().await.map_err(|_| Failed::NoAnswer)?;
        let body: Option<Value> = serde_json::from_str(&text).ok();
        let refused = body
            .as_ref()
            .and_then(|body| refusal(status.as_u16(), body));
        match (refused, status.is_success()) {
            (Some(refused), _) => Err(refused),
            (None, false) => Err(Failed::Refused {
                status: status.as_u16(),
                code: String::new(),
                message: String::new(),
            }),
            (None, true) if text.trim().is_empty() => Ok(Value::Null),
            (None, true) => body.ok_or(Failed::Unreadable),
        }
    }

    /// Calls `url` with a session, once.
    pub(super) async fn call(
        &self,
        method: Method,
        url: &str,
        client_id: Option<&str>,
        token: &AccessToken,
        body: Option<&Value>,
    ) -> Result<Value, Failed> {
        let bad = || Failed::Refused {
            status: 401,
            code: String::new(),
            message: String::new(),
        };
        let token = hidden(token.expose_secret()).ok_or_else(bad)?;
        let mut request = self.0.request(method, url).header("access-token", token);
        if let Some(body) = body {
            request = request
                .header(CONTENT_TYPE, "application/json")
                .body(body.to_string());
        }
        if let Some(id) = client_id {
            request = request.header("client-id", hidden(id).ok_or_else(bad)?);
        }
        Self::send(request).await
    }

    /// Asks the sign-in site for the app with `key` and `secret`.
    pub(super) async fn as_app(
        &self,
        request: AppAsk<'_>,
        key: &str,
        secret: &str,
    ) -> Result<Value, Failed> {
        let (Some(key), Some(secret)) = (hidden(key), hidden(secret)) else {
            return Err(Failed::Refused {
                status: 400,
                code: "bad_key".to_owned(),
                message: String::new(),
            });
        };
        let request = match request {
            AppAsk::Consent(url) => self.0.post(url),
            AppAsk::Token(url) => self.0.get(url),
        };
        Self::send(request.header("app_id", key).header("app_secret", secret)).await
    }
}

/// One signed-in account's calls.
pub struct DhanWire {
    pub(super) client: Client,
    /// The trading site's address.
    pub(super) api: String,
    pub(super) user_id: String,
    pub(super) token: AccessToken,
}

impl std::fmt::Debug for DhanWire {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DhanWire").finish_non_exhaustive()
    }
}

impl DhanWire {
    pub(super) async fn call(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, Failed> {
        let url = format!("{}{path}", self.api);
        self.client
            .call(method, &url, Some(&self.user_id), &self.token, body)
            .await
    }

    /// The rows of the list at `path`.
    pub(super) async fn list(&self, path: &str) -> Result<Vec<Value>, Failed> {
        match self.call(Method::GET, path, None).await? {
            Value::Array(rows) => Ok(rows),
            _ => Err(Failed::Unreadable),
        }
    }

    /// The holdings' rows. Dhan refuses an account that holds nothing, with a
    /// code and words of its own.
    pub(super) async fn holdings(&self) -> Result<Vec<Value>, Failed> {
        match self.list(HOLDINGS_PATH).await {
            Err(Failed::Refused { code, message, .. })
                if code == "DH-1111" && message.to_ascii_lowercase().contains("no holdings") =>
            {
                Ok(Vec::new())
            }
            answer => answer,
        }
    }
}

/// The two things an app asks for, by address.
pub(super) enum AppAsk<'a> {
    /// A consent for a person to give.
    Consent(&'a str),
    /// The token for a consent given. It works once.
    Token(&'a str),
}
