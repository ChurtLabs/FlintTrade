//! One request in and one answer out, with no socket: the routes take a
//! [`Request`] and give back a [`Response`] whose body is JSON, so they can
//! be tested without a server and later served by the host's own hyper loop
//! the way its price service is.

use flinttrade_core::ai_orders::AiSource;
use http::{HeaderMap, Method, StatusCode};
use serde_json::{Map, Value, json};

/// Code that marks automation built inside the engine (a Practice agent's
/// order, an independent run's binding, a protection principal). It is set
/// only by in-process code and never read from HTTP, so no header or body
/// can claim it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InProcess {
    /// An independent run's execution binding.
    ExecutionBinding,
    /// A protection principal.
    ProtectionPrincipal,
    /// A Practice agent's order context.
    PracticeAgent,
    /// An AI on its own, with no session of the person's: it names its mode
    /// in `X-FlintTrade-Mode`, and Live needs the permission given to it.
    Ai(AiSource),
    /// One of the user's strategies at work on the Practice account. Nothing
    /// it sends reaches Live.
    PracticeStrategy,
}

/// One HTTP request, as the routes read it.
#[derive(Debug, Clone)]
pub struct Request {
    /// The method.
    pub method: Method,
    /// The path, without the query.
    pub path: String,
    /// The headers.
    pub headers: HeaderMap,
    /// The raw body.
    pub body: Vec<u8>,
    /// The peer address, used only to key an unauthenticated rate budget.
    pub peer: String,
    /// Set only by in-process automation; never from HTTP.
    pub in_process: Option<InProcess>,
}

impl Request {
    /// A request from a client at `peer`, with no in-process marker.
    #[must_use]
    pub fn new(method: Method, path: &str, headers: HeaderMap, body: Vec<u8>, peer: &str) -> Self {
        Self {
            method,
            path: path.to_owned(),
            headers,
            body,
            peer: peer.to_owned(),
            in_process: None,
        }
    }

    /// A header's value as trimmed text, or empty when it is missing or not
    /// text.
    #[must_use]
    pub fn header(&self, name: &str) -> String {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(|text| text.trim().to_owned())
            .unwrap_or_default()
    }

    /// The session token: the `Authorization` bearer, else
    /// `X-FlintTrade-Token`, as the engine reads it.
    #[must_use]
    pub fn token(&self) -> Option<String> {
        let auth = self.header("Authorization");
        let bearer = auth.strip_prefix("Bearer ").unwrap_or(&auth).trim();
        if !bearer.is_empty() {
            return Some(bearer.to_owned());
        }
        let fallback = self.header("X-FlintTrade-Token");
        (!fallback.is_empty()).then_some(fallback)
    }

    /// The body as a JSON object. A body that is empty, not JSON or not an
    /// object reads as an empty object, as the engine's `json_object_body`
    /// does; the routes then refuse what is missing.
    #[must_use]
    pub fn json_object(&self) -> Map<String, Value> {
        match serde_json::from_slice::<Value>(&self.body) {
            Ok(Value::Object(map)) => map,
            _ => Map::new(),
        }
    }
}

/// One answer: a status, a JSON body and any extra headers.
#[derive(Debug, Clone, PartialEq)]
pub struct Response {
    /// The status.
    pub status: StatusCode,
    /// The JSON body.
    pub body: Value,
    /// Extra headers (`Retry-After`).
    pub headers: Vec<(&'static str, String)>,
}

impl Response {
    /// An answer with `body`.
    #[must_use]
    pub fn new(status: StatusCode, body: Value) -> Self {
        Self {
            status,
            body,
            headers: Vec::new(),
        }
    }

    /// `{"status": "error", "message": …}`.
    #[must_use]
    pub fn error(status: StatusCode, message: &str) -> Self {
        Self::new(status, json!({"status": "error", "message": message}))
    }

    /// `{"status": "error", "code": …, "message": …}`.
    #[must_use]
    pub fn coded(status: StatusCode, code: &str, message: &str) -> Self {
        Self::new(
            status,
            json!({"status": "error", "code": code, "message": message}),
        )
    }

    /// The body's `code`, or empty.
    #[must_use]
    pub fn code(&self) -> &str {
        self.body
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    /// The body's `message`, or empty.
    #[must_use]
    pub fn message(&self) -> &str {
        self.body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    /// Adds a header.
    #[must_use]
    pub fn with_header(mut self, name: &'static str, value: String) -> Self {
        self.headers.push((name, value));
        self
    }
}
