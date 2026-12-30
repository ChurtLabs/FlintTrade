//! Requests to Groww and what its refusals mean.

use std::collections::BTreeSet;
use std::time::Duration;

use flinttrade_core::brokers::BrokerErrorKind;
use flinttrade_core::brokers::groww::groww_error_kind;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use reqwest::redirect::Policy;
use serde_json::{Value, json};

use crate::account::ReadError;
use crate::secret::AccessToken;
use crate::transport::encode_query;

/// How long one call may take.
pub(super) const CALL_LIMIT: Duration = Duration::from_secs(20);
const POSITIONS_PATH: &str = "/v1/positions/user";
const ORDERS_PATH: &str = "/v1/order/list";
/// The most orders Groww gives at once.
const ORDERS_A_PAGE: usize = 100;
/// The segments Groww's API trades. Commodities are only in its app.
pub(super) const SEGMENTS: [&str; 2] = ["CASH", "FNO"];
/// The version of Groww's API every request must name.
const VERSION: &str = "1.0";

/// Why a request gave nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Failed {
    /// The request never left: no connection opened.
    NotSent,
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
            Self::NotSent | Self::NoAnswer => "no_answer".to_owned(),
            Self::Unreadable => "unreadable".to_owned(),
            Self::Refused { status, code, .. } if code.is_empty() => status.to_string(),
            Self::Refused { code, .. } => code,
        }
    }

    /// What it means for a read.
    pub(super) fn read_error(&self) -> ReadError {
        let (status, code, message, path) = match self {
            Self::NotSent | Self::NoAnswer => return ReadError::NoAnswer,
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

    /// The whole answer about `path` to the holder of `bearer`, unless it is
    /// a refusal. It is asked once. With `body` it is a POST, and
    /// with a null one a POST that carries nothing.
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
            Some(Value::Null) => self.0.post(url),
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

/// More pages than a day's orders can fill.
const MOST_PAGES: usize = 100;

/// One signed-in account's calls.
pub struct GrowwWire {
    pub(super) client: Client,
    pub(super) base: String,
    pub(super) token: AccessToken,
}

impl std::fmt::Debug for GrowwWire {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GrowwWire").finish_non_exhaustive()
    }
}

impl GrowwWire {
    /// The `payload` of the answer about `path`. With `body` it is a POST, and
    /// with a null one a POST that carries nothing.
    pub(super) async fn call(
        &self,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<Value, Failed> {
        let token = self.token.expose_secret();
        self.client
            .payload(&self.base, path, query, token, body)
            .await
    }

    /// The rows under `name`, each carrying the segment it was asked for. A
    /// row of another segment would come again with that one.
    pub(super) async fn rows(
        &self,
        path: &str,
        name: &str,
        query: &[(&str, String)],
        segment: &str,
    ) -> Result<Vec<Value>, Failed> {
        let mut answer = self.call(path, query, None).await?;
        let Some(Value::Array(mut rows)) = answer.get_mut(name).map(Value::take) else {
            return Err(Failed::Unreadable);
        };
        for row in rows.iter_mut().filter_map(Value::as_object_mut) {
            let own = row.entry("segment").or_insert_with(|| json!(segment));
            if !own
                .as_str()
                .is_some_and(|own| own.eq_ignore_ascii_case(segment))
            {
                return Err(Failed::Unreadable);
            }
        }
        Ok(rows)
    }

    /// Every page of a list, asked for with `more`. A page that is not full
    /// is the last. A row that a new one pushed on to the next page, known by
    /// `id`, counts once.
    pub(super) async fn pages(
        &self,
        path: &str,
        (name, id): (&str, &str),
        segment: &str,
        size: usize,
        more: &[(&str, String)],
    ) -> Result<Vec<Value>, Failed> {
        let (mut all, mut seen) = (Vec::new(), BTreeSet::new());
        for page in 0..MOST_PAGES {
            let mut query = vec![
                ("segment", segment.to_owned()),
                ("page", page.to_string()),
                ("page_size", size.to_string()),
            ];
            query.extend_from_slice(more);
            let rows = self.rows(path, name, &query, segment).await?;
            let (full, before) = (rows.len() >= size, all.len());
            all.extend(rows.into_iter().filter(|row| {
                row.get(id)
                    .is_none_or(|id| id.is_null() || seen.insert(id.to_string()))
            }));
            if !full {
                return Ok(all);
            }
            if all.len() == before {
                return Err(Failed::Unreadable);
            }
        }
        Err(Failed::Unreadable)
    }

    /// The day's orders in `segment`.
    pub(super) async fn orders(&self, segment: &str) -> Result<Vec<Value>, Failed> {
        let names = ("order_list", "groww_order_id");
        self.pages(ORDERS_PATH, names, segment, ORDERS_A_PAGE, &[])
            .await
    }

    /// The positions in `segment`. One is asked for at a time, as Groww does
    /// not say what an answer without one covers.
    pub(super) async fn positions(&self, segment: &str) -> Result<Vec<Value>, Failed> {
        let query = [("segment", segment.to_owned())];
        self.rows(POSITIONS_PATH, "positions", &query, segment)
            .await
    }
}
