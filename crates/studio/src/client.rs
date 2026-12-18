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
    /// `GET /api/train/start-requests/{id}`: what became of a start.
    TrainStartRequest,
    /// `POST /api/train/start-requests/{id}/acknowledge`: tell Studio the
    /// outcome was seen, so it may forget it.
    TrainStartAcknowledge,
    /// `GET /api/train/metrics`: the run's loss history.
    TrainMetrics,
    /// `POST /api/train/progress`: the run's progress, streamed.
    TrainProgress,
    /// `GET /api/train/hardware`: a live reading of the GPUs.
    TrainHardware,
    /// `GET /api/train/runs`: past runs.
    TrainRuns,
    /// `POST /api/hub/datasets/upload`: hand Studio a dataset file.
    DatasetUpload,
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
    pub const ALL: [Self; 21] = [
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
        Self::TrainStartRequest,
        Self::TrainStartAcknowledge,
        Self::TrainMetrics,
        Self::TrainProgress,
        Self::TrainHardware,
        Self::TrainRuns,
        Self::DatasetUpload,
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
            | Self::TrainStartRequest
            | Self::TrainMetrics
            | Self::TrainHardware
            | Self::TrainRuns
            | Self::ApiKeys => Method::Get,
            Self::ChatCompletions
            | Self::Load
            | Self::Unload
            | Self::TrainStart
            | Self::TrainStop
            | Self::TrainStartAcknowledge
            | Self::TrainProgress
            | Self::DatasetUpload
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
            // `{id}` is the start request id, put in by the client.
            Self::TrainStartRequest => "/api/train/start-requests/{id}",
            Self::TrainStartAcknowledge => "/api/train/start-requests/{id}/acknowledge",
            Self::TrainMetrics => "/api/train/metrics",
            Self::TrainProgress => "/api/train/progress",
            Self::TrainHardware => "/api/train/hardware",
            Self::TrainRuns => "/api/train/runs",
            Self::DatasetUpload => "/api/hub/datasets/upload",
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
            Self::Load
            | Self::Unload
            | Self::TrainStart
            | Self::TrainStatus
            | Self::TrainStop
            | Self::TrainStartRequest
            | Self::TrainStartAcknowledge
            | Self::TrainMetrics
            | Self::TrainProgress
            | Self::TrainHardware
            | Self::TrainRuns
            | Self::DatasetUpload => Some(Access::Full),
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
    /// The body, for a POST: JSON, or a multipart form for an upload.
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
    /// A dataset file Studio does not take: it takes `.csv`, `.json`,
    /// `.jsonl` and `.parquet` files that are not empty.
    BadDataset,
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
        let body = body.map(|json| (json, "application/json".to_owned()));
        self.build_at(route, key, route.path().to_owned(), body)
    }

    /// Builds a request to `path`, which is the route's path with its `{id}`
    /// put in or a query added, with a body of the given content type.
    fn build_at(
        self,
        route: Route,
        key: Option<&ApiKey>,
        path: String,
        body: Option<(Vec<u8>, String)>,
    ) -> Result<Request, BuildRefused> {
        let mut headers = vec![("Accept", "application/json".to_owned())];
        if let Some(needed) = route.needs() {
            let key = key.ok_or(BuildRefused::KeyTooNarrow { route })?;
            if !key.access().allows(needed) {
                return Err(BuildRefused::KeyTooNarrow { route });
            }
            headers.push(("Authorization", key.bearer()));
        }
        let body = body.map(|(bytes, content_type)| {
            headers.push(("Content-Type", content_type));
            bytes
        });
        Ok(Request {
            route,
            method: route.method(),
            url: format!("{}{}", self.address.base_url(), path),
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

    /// `GET /api/train/start-requests/{id}`: what became of the start with
    /// this id. Ask it when a start's answer was lost, before starting
    /// again; 404 means Studio never took it.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key, and
    /// [`BuildRefused::BadRequestId`] for an id Studio would refuse.
    pub fn train_start_request(self, key: &ApiKey, id: &str) -> Result<Request, BuildRefused> {
        if !is_request_id(id) {
            return Err(BuildRefused::BadRequestId);
        }
        let path = Route::TrainStartRequest.path().replace("{id}", id);
        self.build_at(Route::TrainStartRequest, Some(key), path, None)
    }

    /// `POST /api/train/start-requests/{id}/acknowledge`: the outcome was
    /// seen. Studio answers 409 while the request is still pending.
    ///
    /// # Errors
    ///
    /// As [`Client::train_start_request`].
    pub fn train_acknowledge(self, key: &ApiKey, id: &str) -> Result<Request, BuildRefused> {
        if !is_request_id(id) {
            return Err(BuildRefused::BadRequestId);
        }
        let path = Route::TrainStartAcknowledge.path().replace("{id}", id);
        self.build_at(Route::TrainStartAcknowledge, Some(key), path, None)
    }

    /// `GET /api/train/metrics`, for the run `job_id` when given: Studio
    /// answers 409 when a newer run has taken its place.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key, and
    /// [`BuildRefused::BadRequestId`] for a job id Studio would refuse.
    pub fn train_metrics(
        self,
        key: &ApiKey,
        job_id: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        let path = match job_id {
            Some(id) if !is_request_id(id) => return Err(BuildRefused::BadRequestId),
            Some(id) => format!("{}?expected_job_id={id}", Route::TrainMetrics.path()),
            None => Route::TrainMetrics.path().to_owned(),
        };
        self.build_at(Route::TrainMetrics, Some(key), path, None)
    }

    /// `POST /api/train/progress` for the run `job_id`, read with
    /// [`crate::progress::ProgressReader`]. After a lost stream, pass the
    /// reader's last event id as `last_event_id` and Studio sends the steps
    /// that were missed.
    ///
    /// # Errors
    ///
    /// As [`Client::train_metrics`].
    pub fn train_progress(
        self,
        key: &ApiKey,
        job_id: &str,
        last_event_id: Option<u64>,
    ) -> Result<Request, BuildRefused> {
        if !is_request_id(job_id) {
            return Err(BuildRefused::BadRequestId);
        }
        let path = format!("{}?expected_job_id={job_id}", Route::TrainProgress.path());
        let mut request = self.build_at(Route::TrainProgress, Some(key), path, None)?;
        if let Some(accept) = request
            .headers
            .iter_mut()
            .find(|(name, _)| *name == "Accept")
        {
            accept.1 = "text/event-stream".to_owned();
        }
        if let Some(id) = last_event_id {
            request.headers.push(("Last-Event-ID", id.to_string()));
        }
        Ok(request)
    }

    /// `GET /api/train/hardware`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn train_hardware(self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::TrainHardware, Some(key), None)
    }

    /// `GET /api/train/runs`, newest first: `limit` is kept within Studio's
    /// 1 to 200.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn train_runs(
        self,
        key: &ApiKey,
        limit: u32,
        offset: u32,
    ) -> Result<Request, BuildRefused> {
        let limit = limit.clamp(1, 200);
        let path = format!("{}?limit={limit}&offset={offset}", Route::TrainRuns.path());
        self.build_at(Route::TrainRuns, Some(key), path, None)
    }

    /// `POST /api/hub/datasets/upload` with the file's bytes as the form
    /// field `file`, as Studio's own page uploads a dataset. Studio keeps a
    /// copy in its dataset folder and answers with its path, which goes in
    /// [`crate::api::TrainingStartRequest::local_datasets`]. The name sent
    /// keeps only letters, digits, `.`, `_` and `-`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key, and
    /// [`BuildRefused::BadDataset`] for an empty file or a type Studio does
    /// not take.
    pub fn dataset_upload(
        self,
        key: &ApiKey,
        file_name: &str,
        bytes: &[u8],
    ) -> Result<Request, BuildRefused> {
        let name = dataset_file_name(file_name).ok_or(BuildRefused::BadDataset)?;
        if bytes.is_empty() {
            return Err(BuildRefused::BadDataset);
        }
        let boundary = boundary_for(bytes);
        let mut body = Vec::with_capacity(bytes.len() + 256);
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\n")
                .as_bytes(),
        );
        body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
        body.extend_from_slice(bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let content_type = format!("multipart/form-data; boundary={boundary}");
        self.build_at(
            Route::DatasetUpload,
            Some(key),
            Route::DatasetUpload.path().to_owned(),
            Some((body, content_type)),
        )
    }
}

/// The dataset file types Studio takes at the pinned commit.
pub const DATASET_EXTENSIONS: [&str; 4] = ["csv", "json", "jsonl", "parquet"];

/// Studio's upload limit when its owner has not changed it: 500 MB.
pub const DATASET_UPLOAD_LIMIT_BYTES: u64 = 500 * 1024 * 1024;

/// The name a dataset file is sent under: its last path part, with only
/// letters, digits, `.`, `_` and `-` kept; `None` when its type is not one
/// Studio takes.
#[must_use]
pub fn dataset_file_name(file_name: &str) -> Option<String> {
    let last = file_name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let (stem, extension) = clean.rsplit_once('.')?;
    let extension = extension.to_ascii_lowercase();
    if stem.trim_matches(['.', '_']).is_empty() || !DATASET_EXTENSIONS.contains(&extension.as_str())
    {
        return None;
    }
    Some(format!("{stem}.{extension}"))
}

/// A multipart boundary that does not occur in `bytes`.
fn boundary_for(bytes: &[u8]) -> String {
    (0_u32..)
        .map(|n| format!("flinttrade-dataset-{n:08x}"))
        .find(|boundary| {
            !bytes
                .windows(boundary.len())
                .any(|window| window == boundary.as_bytes())
        })
        .unwrap_or_default()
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
    fn dataset_names_keep_to_what_studio_takes() {
        assert_eq!(
            dataset_file_name("/home/me/data/Nifty fills.JSONL").as_deref(),
            Some("Nifty_fills.jsonl")
        );
        assert_eq!(
            dataset_file_name("C:\\data\\laya.parquet").as_deref(),
            Some("laya.parquet")
        );
        assert_eq!(dataset_file_name("notes.txt"), None);
        assert_eq!(dataset_file_name("parquet"), None);
        assert_eq!(dataset_file_name(".csv"), None);
    }

    #[test]
    fn a_boundary_never_occurs_in_the_file() {
        let first = boundary_for(b"plain");
        assert_eq!(first, "flinttrade-dataset-00000000");
        let clash = format!("a{first}b");
        assert_ne!(boundary_for(clash.as_bytes()), first);
    }

    #[test]
    fn every_route_has_one_method_and_path() {
        let mut seen = std::collections::HashSet::new();
        for route in Route::ALL {
            assert!(seen.insert((route.method(), route.path())), "{route:?}");
        }
    }
}
