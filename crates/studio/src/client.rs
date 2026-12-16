//! A typed client for the pinned Studio routes, without a transport.
//!
//! [`Client`] builds each request as data ([`Request`]: method, URL, headers,
//! body) and [`read`] turns each answer's status and body into the route's
//! type. Sending is the caller's: the desk and the host have their own
//! loopback HTTP. Keeping the client free of input and output lets the
//! contract tests check every request and answer exactly.
//!
//! [`Route::ALL`] is the whole surface FlintTrade uses. Each route names the
//! key role it needs, and the client refuses to build a request with the
//! Assistant's key for a route that needs the engine's, so the Assistant's
//! code path can never load a model or train. Studio itself does not scope
//! keys at the pinned commit; this is FlintTrade's guard.

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::api::{
    ChatRequest, ErrorBody, LoadRequest, StopRequest, TrainingStartRequest, UnloadRequest,
};
use crate::key::{Access, ApiKey};
use crate::launch::StudioAddress;

/// An HTTP method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Method {
    /// GET.
    Get,
    /// POST.
    Post,
    /// DELETE: revoking FlintTrade's own keys only.
    Delete,
}

impl Method {
    /// The method's name on the wire.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Delete => "DELETE",
        }
    }
}

/// A Studio route FlintTrade uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Route {
    /// `GET /api/liveness`: is Studio up. Needs no key.
    Liveness,
    /// `GET /api/health`: is it ready, and can it train.
    Health,
    /// `GET /v1/models`: the models on this computer.
    Models,
    /// `POST /v1/chat/completions`: chat, whole or streamed.
    ChatCompletions,
    /// `GET /api/inference/status`: which models are loaded.
    InferenceStatus,
    /// `POST /api/inference/load`: load a model.
    Load,
    /// `POST /api/inference/unload`: unload a model.
    Unload,
    /// `POST /api/train/start`: start a training run.
    TrainStart,
    /// `GET /api/train/status`: the current run.
    TrainStatus,
    /// `POST /api/train/stop`: stop the current run.
    TrainStop,
    /// `POST /api/auth/desktop-login`: trade the desktop secret for a
    /// session. Needs no key; see [`crate::owner`].
    DesktopLogin,
    /// `GET /api/auth/api-keys`: the keys Studio holds. Needs the session.
    ApiKeys,
    /// `POST /api/auth/api-keys`: mint a key. Needs the session.
    CreateApiKey,
    /// `DELETE /api/auth/api-keys/{id}`: revoke a key. Needs the session.
    RevokeApiKey,
}

impl Route {
    /// Whether the route manages Studio's sign-in and keys, which only the
    /// desk's runner builds, through [`crate::owner`].
    #[must_use]
    pub const fn is_owner(self) -> bool {
        matches!(
            self,
            Self::DesktopLogin | Self::ApiKeys | Self::CreateApiKey | Self::RevokeApiKey
        )
    }

    /// Every route, in the order the docs list them.
    pub const ALL: [Self; 14] = [
        Self::Liveness,
        Self::Health,
        Self::Models,
        Self::ChatCompletions,
        Self::InferenceStatus,
        Self::Load,
        Self::Unload,
        Self::TrainStart,
        Self::TrainStatus,
        Self::TrainStop,
        Self::DesktopLogin,
        Self::ApiKeys,
        Self::CreateApiKey,
        Self::RevokeApiKey,
    ];

    /// The route's method.
    #[must_use]
    pub const fn method(self) -> Method {
        match self {
            Self::Liveness
            | Self::Health
            | Self::Models
            | Self::InferenceStatus
            | Self::TrainStatus
            | Self::ApiKeys => Method::Get,
            Self::ChatCompletions
            | Self::Load
            | Self::Unload
            | Self::TrainStart
            | Self::TrainStop
            | Self::DesktopLogin
            | Self::CreateApiKey => Method::Post,
            Self::RevokeApiKey => Method::Delete,
        }
    }

    /// The route's path.
    #[must_use]
    pub const fn path(self) -> &'static str {
        match self {
            Self::Liveness => "/api/liveness",
            Self::Health => "/api/health",
            Self::Models => "/v1/models",
            Self::ChatCompletions => "/v1/chat/completions",
            Self::InferenceStatus => "/api/inference/status",
            Self::Load => "/api/inference/load",
            Self::Unload => "/api/inference/unload",
            Self::TrainStart => "/api/train/start",
            Self::TrainStatus => "/api/train/status",
            Self::TrainStop => "/api/train/stop",
            Self::DesktopLogin => "/api/auth/desktop-login",
            // The revoke path adds `/{id}`; see `crate::owner`.
            Self::ApiKeys | Self::CreateApiKey | Self::RevokeApiKey => "/api/auth/api-keys",
        }
    }

    /// The key role FlintTrade uses for the route; `None` when it takes no
    /// key (liveness, and the owner routes, which take the desktop secret or
    /// the session instead).
    #[must_use]
    pub const fn needs(self) -> Option<Access> {
        match self {
            Self::Liveness
            | Self::DesktopLogin
            | Self::ApiKeys
            | Self::CreateApiKey
            | Self::RevokeApiKey => None,
            Self::Health | Self::Models | Self::ChatCompletions | Self::InferenceStatus => {
                Some(Access::Inference)
            }
            Self::Load | Self::Unload | Self::TrainStart | Self::TrainStatus | Self::TrainStop => {
                Some(Access::Full)
            }
        }
    }
}

/// A request ready to send. Its `Debug` hides the `Authorization` value.
#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    /// Which route it is, for reading the answer.
    pub route: Route,
    /// The method.
    pub method: Method,
    /// The whole URL, on a loopback address.
    pub url: String,
    /// The headers. The `Authorization` value is a secret: send it, never
    /// log it.
    pub headers: Vec<(&'static str, String)>,
    /// The JSON body, for a POST.
    pub body: Option<Vec<u8>>,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let headers: Vec<(&str, &str)> = self
            .headers
            .iter()
            .map(|(name, value)| {
                if name.eq_ignore_ascii_case("Authorization") {
                    (*name, "(hidden)")
                } else {
                    (*name, value.as_str())
                }
            })
            .collect();
        f.debug_struct("Request")
            .field("route", &self.route)
            .field("method", &self.method)
            .field("url", &self.url)
            .field("headers", &headers)
            .field("body_bytes", &self.body.as_ref().map(Vec::len))
            .finish()
    }
}

/// Why a request was not built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildRefused {
    /// The key's role does not reach the route.
    KeyTooNarrow {
        /// The route.
        route: Route,
    },
    /// A start request id Studio would refuse: it must start with a letter
    /// or digit, hold only letters, digits, `.`, `_`, `:` and `-`, and be at
    /// most 128 characters.
    BadRequestId,
    /// Use [`Client::chat`] for a whole answer and [`Client::chat_stream`]
    /// for a streamed one.
    StreamFlagMismatch,
}

/// Builds requests to the Studio at one address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Client {
    address: StudioAddress,
}

impl Client {
    /// A client for the Studio at `address`.
    #[must_use]
    pub const fn new(address: StudioAddress) -> Self {
        Self { address }
    }

    /// The Studio's address.
    #[must_use]
    pub const fn address(self) -> StudioAddress {
        self.address
    }

    fn build(
        self,
        route: Route,
        key: Option<&ApiKey>,
        body: Option<Vec<u8>>,
    ) -> Result<Request, BuildRefused> {
        let mut headers = vec![("Accept", "application/json".to_owned())];
        if let Some(needed) = route.needs() {
            let key = key.ok_or(BuildRefused::KeyTooNarrow { route })?;
            if !key.access().allows(needed) {
                return Err(BuildRefused::KeyTooNarrow { route });
            }
            headers.push(("Authorization", key.bearer()));
        }
        if body.is_some() {
            headers.push(("Content-Type", "application/json".to_owned()));
        }
        Ok(Request {
            route,
            method: route.method(),
            url: format!("{}{}", self.address.base_url(), route.path()),
            headers,
            body,
        })
    }

    fn post<T: Serialize>(
        self,
        route: Route,
        key: &ApiKey,
        body: &T,
    ) -> Result<Request, BuildRefused> {
        let json = serde_json::to_vec(body).unwrap_or_default();
        self.build(route, Some(key), Some(json))
    }

    /// `GET /api/liveness`, which needs no key.
    #[must_use]
    pub fn liveness(self) -> Request {
        match self.build(Route::Liveness, None, None) {
            Ok(request) => request,
            Err(_) => unreachable!("liveness needs no key"),
        }
    }

    /// `GET /api/health`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] never in practice: any key reaches it.
    pub fn health(self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::Health, Some(key), None)
    }

    /// `GET /v1/models`.
    ///
    /// # Errors
    ///
    /// As [`Client::health`].
    pub fn models(self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::Models, Some(key), None)
    }

    /// `POST /v1/chat/completions` for a whole answer.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::StreamFlagMismatch`] when `chat.stream` is set.
    pub fn chat(self, key: &ApiKey, chat: &ChatRequest) -> Result<Request, BuildRefused> {
        if chat.stream {
            return Err(BuildRefused::StreamFlagMismatch);
        }
        self.post(Route::ChatCompletions, key, chat)
    }

    /// `POST /v1/chat/completions` for a streamed answer, read with
    /// [`crate::sse::StreamReader`].
    ///
    /// # Errors
    ///
    /// [`BuildRefused::StreamFlagMismatch`] when `chat.stream` is not set.
    pub fn chat_stream(self, key: &ApiKey, chat: &ChatRequest) -> Result<Request, BuildRefused> {
        if !chat.stream {
            return Err(BuildRefused::StreamFlagMismatch);
        }
        let mut request = self.post(Route::ChatCompletions, key, chat)?;
        if let Some(accept) = request
            .headers
            .iter_mut()
            .find(|(name, _)| *name == "Accept")
        {
            accept.1 = "text/event-stream".to_owned();
        }
        Ok(request)
    }

    /// `GET /api/inference/status`.
    ///
    /// # Errors
    ///
    /// As [`Client::health`].
    pub fn inference_status(self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::InferenceStatus, Some(key), None)
    }

    /// `POST /api/inference/load`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn load(self, key: &ApiKey, load: &LoadRequest) -> Result<Request, BuildRefused> {
        self.post(Route::Load, key, load)
    }

    /// `POST /api/inference/unload`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn unload(self, key: &ApiKey, unload: &UnloadRequest) -> Result<Request, BuildRefused> {
        self.post(Route::Unload, key, unload)
    }

    /// `POST /api/train/start`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key, and
    /// [`BuildRefused::BadRequestId`] for a start request id Studio would
    /// refuse.
    pub fn train_start(
        self,
        key: &ApiKey,
        start: &TrainingStartRequest,
    ) -> Result<Request, BuildRefused> {
        if !is_request_id(&start.start_request_id) {
            return Err(BuildRefused::BadRequestId);
        }
        self.post(Route::TrainStart, key, start)
    }

    /// `GET /api/train/status`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn train_status(self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::TrainStatus, Some(key), None)
    }

    /// `POST /api/train/stop`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key, and
    /// [`BuildRefused::BadRequestId`] for a job id Studio would refuse.
    pub fn train_stop(self, key: &ApiKey, stop: &StopRequest) -> Result<Request, BuildRefused> {
        if !is_request_id(&stop.expected_job_id) {
            return Err(BuildRefused::BadRequestId);
        }
        self.post(Route::TrainStop, key, stop)
    }
}

/// Whether Studio takes `id` as a training request or job id
/// (`^[A-Za-z0-9][A-Za-z0-9._:-]*$`, at most 128 characters).
#[must_use]
pub fn is_request_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    let first_ok = bytes.first().is_some_and(u8::is_ascii_alphanumeric);
    let rest_ok = bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'));
    first_ok && rest_ok && bytes.len() <= 128
}

/// Why an answer was not read as the route's type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnswerError {
    /// 401: the key is wrong or has been revoked.
    Unauthorized,
    /// 403: Studio refused the credential for this route.
    Forbidden,
    /// 404: this Studio has no such route, or no such model or job.
    NotFound(String),
    /// Another 4xx: Studio refused the request, with its reason.
    Refused {
        /// The status.
        status: u16,
        /// Studio's `detail`, as text.
        detail: String,
    },
    /// 5xx: Studio failed.
    Failed {
        /// The status.
        status: u16,
        /// Studio's `detail`, as text.
        detail: String,
    },
    /// A success whose body is not the route's type.
    Unreadable(String),
}

pub(crate) fn detail(body: &[u8]) -> String {
    match serde_json::from_slice::<ErrorBody>(body) {
        Ok(ErrorBody {
            detail: serde_json::Value::String(text),
        }) => text,
        Ok(ErrorBody { detail }) => detail.to_string(),
        Err(_) => String::from_utf8_lossy(body).chars().take(200).collect(),
    }
}

/// Reads an answer's status and body as `T`.
///
/// # Errors
///
/// [`AnswerError`] for a status other than 2xx, or a body that is not `T`.
pub fn read<T: DeserializeOwned>(status: u16, body: &[u8]) -> Result<T, AnswerError> {
    match status {
        200..=299 => {
            serde_json::from_slice(body).map_err(|error| AnswerError::Unreadable(error.to_string()))
        }
        401 => Err(AnswerError::Unauthorized),
        403 => Err(AnswerError::Forbidden),
        404 => Err(AnswerError::NotFound(detail(body))),
        400..=499 => Err(AnswerError::Refused {
            status,
            detail: detail(body),
        }),
        _ => Err(AnswerError::Failed {
            status,
            detail: detail(body),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_ids_follow_studios_pattern() {
        assert!(is_request_id("ft-2026-12-16T10:00:00.laya_1"));
        assert!(!is_request_id(""));
        assert!(!is_request_id("-leading-dash"));
        assert!(!is_request_id("has space"));
        assert!(!is_request_id(&"a".repeat(129)));
        assert!(is_request_id(&"a".repeat(128)));
    }

    #[test]
    fn every_route_has_one_method_and_path() {
        let mut seen = std::collections::HashSet::new();
        for route in Route::ALL {
            assert!(seen.insert((route.method(), route.path())), "{route:?}");
        }
    }
}
