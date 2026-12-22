//! A typed client for the pinned Studio routes, without a transport.
//!
//! [`Client`] builds each request as data ([`Request`]: method, URL, headers,
//! body) and [`read`] turns each answer's status and body into the route's
//! type. Sending is the caller's: the desk brings its own HTTP. Keeping the
//! client free of input and output lets the contract tests check every
//! request and answer exactly.
//!
//! [`Route::ALL`] is the whole surface FlintTrade uses. Each route names the
//! key role it needs, and the client refuses to build a request with the
//! Assistant's key for a route that needs the engine's, so the Assistant's
//! code path can never load a model or train. That is FlintTrade's guard on
//! the user's one key. The Decision API is reached only with a
//! [`DecisionKey`]: a separate key Studio itself made inference-only, which
//! FlintTrade makes once from the user's full key ([`Client::create_key`]).
//! FlintTrade does not sign in to Studio or manage its accounts.
//!
//! Three answers are not what their HTTP code says, and the client reads
//! them as Studio means them: a training start refused with HTTP 200
//! ([`crate::api::TrainingJobResponse::refusal`]), a load or unload whose
//! failure came after Studio had already sent 200 ([`read_settled`]), and a
//! chat answered by another model than the one asked for
//! ([`check_model`]). Every chat request carries `"enable_tools": false`,
//! so Studio never runs its web, Python or terminal tools for FlintTrade.

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::address::StudioAddress;
use crate::api::{
    ApiKeyCreate, ChatRequest, KeyAccess, LoadRequest, StopRequest, TrainingStartRequest,
    UnloadRequest,
};
use crate::decision::{DecisionRequest, DecisionSettingsUpdate, RequestRefused};
use crate::key::{Access, ApiKey, DecisionKey};

/// An HTTP method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Method {
    /// GET.
    Get,
    /// POST.
    Post,
    /// PUT.
    Put,
    /// PATCH.
    Patch,
    /// DELETE.
    Delete,
}

impl Method {
    /// The method's name on the wire.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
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
    /// `GET /api/auth/account`: whose key this is. A key Studio made
    /// inference-only gets 403 here.
    Account,
    /// `POST /api/auth/api-keys`: make a key, here the inference-only key
    /// for the order path.
    KeyCreate,
    /// `GET /api/settings/systemone`: the Decision API's settings, its
    /// models and what is loaded.
    DecisionSettings,
    /// `PUT /api/settings/systemone`: turn the Decision API on or off and
    /// choose the decision model, its device and runtime. Any write unloads
    /// the model.
    DecisionSettingsUpdate,
    /// `POST /api/settings/systemone/validate`: check settings without
    /// saving or unloading anything.
    DecisionValidate,
    /// `GET /api/settings/systemone/resolve`: what a model would download.
    DecisionResolve,
    /// `GET /api/settings/systemone/connections`: decision models on saved
    /// remote connections.
    DecisionConnections,
    /// `POST /api/settings/systemone/unload`: unload the decision model.
    DecisionUnload,
    /// `POST /v1/systemone`: the Decision API itself.
    Decide,
    /// `GET /api/auth/status`: whether Studio is set up and how it signs
    /// in. Needs no key.
    AuthStatus,
    /// `GET /api/auth/api-keys`: the account's keys, never their text.
    KeyList,
    /// `PATCH /api/auth/api-keys/{id}`: rename a key or narrow it.
    KeyUpdate,
    /// `DELETE /api/auth/api-keys/{id}`: revoke a key at once.
    KeyRevoke,
    /// `POST /api/auth/model-access`: which models this account may use.
    ModelAccess,
    /// `GET /version`: Studio's release. The order key reaches it, so it is
    /// that key's check.
    Version,
    /// `GET /v1/unsloth/capabilities`: the handshake's version, Studio's
    /// release and whether its server tools are on.
    Capabilities,
    /// `GET /api/system`: the computer, and the full key's check.
    System,
    /// `GET /api/system/disk`: free space where downloads land.
    SystemDisk,
    /// `GET /api/system/gpu-visibility`: the cards Studio can use.
    GpuVisibility,
    /// `GET /api/system/hardware`: the main card and software versions.
    SystemHardware,
    /// `GET /api/system/live`: processor rates since the last reading.
    SystemLive,
    /// `GET /api/studio/update-status`: whether a newer Studio exists.
    UpdateStatus,
    /// `GET /api/studio/install-source`: how Studio was installed.
    InstallSource,
    /// `GET /api/studio/release-notes`: the newest release's notes.
    ReleaseNotes,
    /// `GET /api/studio/download-transport-capabilities`: which download
    /// methods work.
    TransportCapabilities,
}

impl Route {
    /// Every route, in the order the docs list them.
    pub const ALL: [Self; 42] = [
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
        Self::Account,
        Self::KeyCreate,
        Self::DecisionSettings,
        Self::DecisionSettingsUpdate,
        Self::DecisionValidate,
        Self::DecisionResolve,
        Self::DecisionConnections,
        Self::DecisionUnload,
        Self::Decide,
        Self::AuthStatus,
        Self::KeyList,
        Self::KeyUpdate,
        Self::KeyRevoke,
        Self::ModelAccess,
        Self::Version,
        Self::Capabilities,
        Self::System,
        Self::SystemDisk,
        Self::GpuVisibility,
        Self::SystemHardware,
        Self::SystemLive,
        Self::UpdateStatus,
        Self::InstallSource,
        Self::ReleaseNotes,
        Self::TransportCapabilities,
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
            | Self::Account
            | Self::DecisionSettings
            | Self::DecisionResolve
            | Self::DecisionConnections
            | Self::AuthStatus
            | Self::KeyList
            | Self::Version
            | Self::Capabilities
            | Self::System
            | Self::SystemDisk
            | Self::GpuVisibility
            | Self::SystemHardware
            | Self::SystemLive
            | Self::UpdateStatus
            | Self::InstallSource
            | Self::ReleaseNotes
            | Self::TransportCapabilities => Method::Get,
            Self::ChatCompletions
            | Self::Load
            | Self::Unload
            | Self::TrainStart
            | Self::TrainStop
            | Self::TrainStartAcknowledge
            | Self::TrainProgress
            | Self::DatasetUpload
            | Self::KeyCreate
            | Self::DecisionValidate
            | Self::DecisionUnload
            | Self::Decide
            | Self::ModelAccess => Method::Post,
            Self::DecisionSettingsUpdate => Method::Put,
            Self::KeyUpdate => Method::Patch,
            Self::KeyRevoke => Method::Delete,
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
            Self::Account => "/api/auth/account",
            Self::KeyCreate => "/api/auth/api-keys",
            Self::DecisionSettings | Self::DecisionSettingsUpdate => "/api/settings/systemone",
            Self::DecisionValidate => "/api/settings/systemone/validate",
            Self::DecisionResolve => "/api/settings/systemone/resolve",
            Self::DecisionConnections => "/api/settings/systemone/connections",
            Self::DecisionUnload => "/api/settings/systemone/unload",
            Self::Decide => "/v1/systemone",
            Self::AuthStatus => "/api/auth/status",
            Self::KeyList => "/api/auth/api-keys",
            // `{id}` is the key's id, put in by the client.
            Self::KeyUpdate | Self::KeyRevoke => "/api/auth/api-keys/{id}",
            Self::ModelAccess => "/api/auth/model-access",
            Self::Version => "/version",
            Self::Capabilities => "/v1/unsloth/capabilities",
            Self::System => "/api/system",
            Self::SystemDisk => "/api/system/disk",
            Self::GpuVisibility => "/api/system/gpu-visibility",
            Self::SystemHardware => "/api/system/hardware",
            Self::SystemLive => "/api/system/live",
            Self::UpdateStatus => "/api/studio/update-status",
            Self::InstallSource => "/api/studio/install-source",
            Self::ReleaseNotes => "/api/studio/release-notes",
            Self::TransportCapabilities => "/api/studio/download-transport-capabilities",
        }
    }

    /// The key role FlintTrade uses for the route; `None` when it takes no
    /// key (liveness and the sign-in status).
    #[must_use]
    pub const fn needs(self) -> Option<Access> {
        match self {
            Self::Liveness | Self::AuthStatus => None,
            Self::Health
            | Self::Models
            | Self::ChatCompletions
            | Self::InferenceStatus
            | Self::Account
            | Self::Decide
            | Self::Version => Some(Access::Inference),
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
            | Self::DatasetUpload
            | Self::KeyCreate
            | Self::DecisionSettings
            | Self::DecisionSettingsUpdate
            | Self::DecisionValidate
            | Self::DecisionResolve
            | Self::DecisionConnections
            | Self::DecisionUnload
            | Self::KeyList
            | Self::KeyUpdate
            | Self::KeyRevoke
            | Self::ModelAccess
            | Self::Capabilities
            | Self::System
            | Self::SystemDisk
            | Self::GpuVisibility
            | Self::SystemHardware
            | Self::SystemLive
            | Self::UpdateStatus
            | Self::InstallSource
            | Self::ReleaseNotes
            | Self::TransportCapabilities => Some(Access::Full),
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
    /// The whole URL, under the Studio address the client was made for.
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
    /// A decision request or settings change Studio would refuse, or one
    /// FlintTrade never sends (an alias such as `default` for the model).
    BadDecision(RequestRefused),
    /// The key to make would not be inference-only, or its name or expiry
    /// is one Studio refuses: FlintTrade makes only inference-only keys.
    BadKey,
    /// A key id that is not a whole number, or a change to a key that is
    /// empty, renames it to a name Studio refuses or widens it to full
    /// access: FlintTrade only ever narrows a key.
    BadKeyChange,
    /// A version Studio would refuse in a release-notes query.
    BadVersion,
}

/// Builds requests to the Studio at one address.
#[derive(Debug, Clone, PartialEq, Eq)]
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
    pub const fn address(&self) -> &StudioAddress {
        &self.address
    }

    fn build(
        &self,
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
        &self,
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
        &self,
        route: Route,
        key: &ApiKey,
        body: &T,
    ) -> Result<Request, BuildRefused> {
        let json = serde_json::to_vec(body).unwrap_or_default();
        self.build(route, Some(key), Some(json))
    }

    /// A chat body: the request with `"enable_tools": false` added, so
    /// Studio never turns its own tools on for FlintTrade, whatever the
    /// server's default.
    fn post_chat(&self, key: &ApiKey, chat: &ChatRequest) -> Result<Request, BuildRefused> {
        let mut json = serde_json::to_value(chat).unwrap_or_default();
        if let Some(fields) = json.as_object_mut() {
            fields.insert("enable_tools".to_owned(), serde_json::Value::Bool(false));
        }
        self.post(Route::ChatCompletions, key, &json)
    }

    /// `GET /api/liveness`, which needs no key.
    #[must_use]
    pub fn liveness(&self) -> Request {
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
    pub fn health(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::Health, Some(key), None)
    }

    /// `GET /v1/models`.
    ///
    /// # Errors
    ///
    /// As [`Client::health`].
    pub fn models(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::Models, Some(key), None)
    }

    /// `POST /v1/chat/completions` for a whole answer.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::StreamFlagMismatch`] when `chat.stream` is set.
    pub fn chat(&self, key: &ApiKey, chat: &ChatRequest) -> Result<Request, BuildRefused> {
        if chat.stream {
            return Err(BuildRefused::StreamFlagMismatch);
        }
        self.post_chat(key, chat)
    }

    /// `POST /v1/chat/completions` for a streamed answer, read with
    /// [`crate::sse::StreamReader`].
    ///
    /// # Errors
    ///
    /// [`BuildRefused::StreamFlagMismatch`] when `chat.stream` is not set.
    pub fn chat_stream(&self, key: &ApiKey, chat: &ChatRequest) -> Result<Request, BuildRefused> {
        if !chat.stream {
            return Err(BuildRefused::StreamFlagMismatch);
        }
        let mut request = self.post_chat(key, chat)?;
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
    pub fn inference_status(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::InferenceStatus, Some(key), None)
    }

    /// `POST /api/inference/load`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn load(&self, key: &ApiKey, load: &LoadRequest) -> Result<Request, BuildRefused> {
        self.post(Route::Load, key, load)
    }

    /// `POST /api/inference/unload`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn unload(&self, key: &ApiKey, unload: &UnloadRequest) -> Result<Request, BuildRefused> {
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
        &self,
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
    pub fn train_status(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::TrainStatus, Some(key), None)
    }

    /// `POST /api/train/stop`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key, and
    /// [`BuildRefused::BadRequestId`] for a job id Studio would refuse.
    pub fn train_stop(&self, key: &ApiKey, stop: &StopRequest) -> Result<Request, BuildRefused> {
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
    pub fn train_start_request(&self, key: &ApiKey, id: &str) -> Result<Request, BuildRefused> {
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
    pub fn train_acknowledge(&self, key: &ApiKey, id: &str) -> Result<Request, BuildRefused> {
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
        &self,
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
        &self,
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
    pub fn train_hardware(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::TrainHardware, Some(key), None)
    }

    /// `GET /api/train/runs`, newest first: `limit` is kept within Studio's
    /// 1 to 200.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn train_runs(
        &self,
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
        &self,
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
    /// `GET /api/auth/account`: 200 with the role for a full key, 403 for a
    /// key Studio made inference-only, 401 for a bad key.
    ///
    /// # Errors
    ///
    /// As [`Client::health`].
    pub fn account(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::Account, Some(key), None)
    }

    /// `POST /api/auth/api-keys` with the user's full key, to make the
    /// separate inference-only key the order path uses. Only an
    /// inference-only key is ever made; read the answer with
    /// [`read_created_key`].
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key, and
    /// [`BuildRefused::BadKey`] for a full key, a name Studio reserves or
    /// an expiry outside 1 to 36,500 days.
    pub fn create_key(&self, key: &ApiKey, create: &ApiKeyCreate) -> Result<Request, BuildRefused> {
        if create.access != KeyAccess::Inference
            || create.name.trim().is_empty()
            || create.name == crate::api::RESERVED_KEY_NAME
            || create
                .expires_in_days
                .is_some_and(|days| !(1..=36_500).contains(&days))
        {
            return Err(BuildRefused::BadKey);
        }
        self.post(Route::KeyCreate, key, create)
    }

    /// `GET /api/settings/systemone`, with the full key: Studio refuses a
    /// key it made inference-only here.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn decision_settings(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::DecisionSettings, Some(key), None)
    }

    /// `PUT /api/settings/systemone`. Any write unloads the decision model,
    /// so send one only when a value differs, and never in market hours
    /// (the caller checks the core's switch rule first). The change carries
    /// `expected_enabled` and `expected_model`, so a change made meanwhile
    /// in Studio is refused with 409 instead of overwritten.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key, and
    /// [`BuildRefused::BadDecision`] for a change Studio would refuse.
    pub fn decision_settings_update(
        &self,
        key: &ApiKey,
        update: &DecisionSettingsUpdate,
    ) -> Result<Request, BuildRefused> {
        update.check().map_err(BuildRefused::BadDecision)?;
        let json = serde_json::to_vec(update).unwrap_or_default();
        self.build(Route::DecisionSettingsUpdate, Some(key), Some(json))
    }

    /// `POST /api/settings/systemone/validate`: 204 when Studio would take
    /// the change. Saves and unloads nothing.
    ///
    /// # Errors
    ///
    /// As [`Client::decision_settings_update`].
    pub fn decision_validate(
        &self,
        key: &ApiKey,
        update: &DecisionSettingsUpdate,
    ) -> Result<Request, BuildRefused> {
        update.check().map_err(BuildRefused::BadDecision)?;
        self.post(Route::DecisionValidate, key, update)
    }

    /// `GET /api/settings/systemone/resolve?model=`: what `model` would
    /// download, before switching to it.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key, and
    /// [`BuildRefused::BadDecision`] for a name that is not one model.
    pub fn decision_resolve(&self, key: &ApiKey, model: &str) -> Result<Request, BuildRefused> {
        crate::decision::check_model_name(model).map_err(BuildRefused::BadDecision)?;
        let path = format!(
            "{}?model={}",
            Route::DecisionResolve.path(),
            crate::decision::query_escape(model)
        );
        self.build_at(Route::DecisionResolve, Some(key), path, None)
    }

    /// `GET /api/settings/systemone/connections`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn decision_connections(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::DecisionConnections, Some(key), None)
    }

    /// `POST /api/settings/systemone/unload`: 409 when it cannot unload.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn decision_unload(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::DecisionUnload, Some(key), Some(b"{}".to_vec()))
    }

    /// `GET /api/auth/status`, which needs no key.
    #[must_use]
    pub fn auth_status(&self) -> Request {
        match self.build(Route::AuthStatus, None, None) {
            Ok(request) => request,
            Err(_) => unreachable!("the sign-in status needs no key"),
        }
    }

    /// `GET /api/auth/api-keys`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn keys(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::KeyList, Some(key), None)
    }

    /// `PATCH /api/auth/api-keys/{id}`: rename a key or narrow it to
    /// inference only. Never widens one.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key, and
    /// [`BuildRefused::BadKeyChange`] for an id that is not a key id or a
    /// change FlintTrade does not send.
    pub fn update_key(
        &self,
        key: &ApiKey,
        id: &str,
        change: &crate::keys::ApiKeyUpdate,
    ) -> Result<Request, BuildRefused> {
        if !crate::keys::is_key_id(id) || !change.is_sendable() {
            return Err(BuildRefused::BadKeyChange);
        }
        let mut change = change.clone();
        change.name = change.name.map(|name| name.trim().to_owned());
        let json = serde_json::to_vec(&change).unwrap_or_default();
        let path = Route::KeyUpdate.path().replace("{id}", id);
        self.build_at(
            Route::KeyUpdate,
            Some(key),
            path,
            Some((json, "application/json".to_owned())),
        )
    }

    /// `DELETE /api/auth/api-keys/{id}`: revokes the key at once. Studio
    /// answers 404 for a key it does not know.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key, and
    /// [`BuildRefused::BadKeyChange`] for an id that is not a key id.
    pub fn revoke_key(&self, key: &ApiKey, id: &str) -> Result<Request, BuildRefused> {
        if !crate::keys::is_key_id(id) {
            return Err(BuildRefused::BadKeyChange);
        }
        let path = Route::KeyRevoke.path().replace("{id}", id);
        self.build_at(Route::KeyRevoke, Some(key), path, None)
    }

    /// `POST /api/auth/model-access` with the model names as a bare JSON
    /// list.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn model_access(&self, key: &ApiKey, models: &[String]) -> Result<Request, BuildRefused> {
        self.post(Route::ModelAccess, key, &models)
    }

    /// `GET /version`, which the order key reaches: read the answer with
    /// [`crate::keys::check_order_key`] to check that key.
    ///
    /// # Errors
    ///
    /// As [`Client::health`].
    pub fn version(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::Version, Some(key), None)
    }

    /// `GET /version` with the order path's key, to check it still works.
    ///
    /// # Errors
    ///
    /// Never in practice: the order key reaches the route.
    pub fn order_key_check(&self, key: &DecisionKey) -> Result<Request, BuildRefused> {
        self.build(Route::Version, Some(key.api_key()), None)
    }

    /// `GET /v1/unsloth/capabilities`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn capabilities(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::Capabilities, Some(key), None)
    }

    /// `GET /api/system`: the computer, and the user's key's check, read
    /// with [`crate::keys::check_full_key`]. `refresh_memory` asks Studio
    /// to read the cards' memory now rather than from its few seconds'
    /// cache.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn system(&self, key: &ApiKey, refresh_memory: bool) -> Result<Request, BuildRefused> {
        let path = if refresh_memory {
            format!("{}?refresh_memory=true", Route::System.path())
        } else {
            Route::System.path().to_owned()
        };
        self.build_at(Route::System, Some(key), path, None)
    }

    /// `GET /api/system/disk`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn system_disk(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::SystemDisk, Some(key), None)
    }

    /// `GET /api/system/gpu-visibility`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn gpu_visibility(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::GpuVisibility, Some(key), None)
    }

    /// `GET /api/system/hardware`; `details` adds every card, the
    /// llama.cpp build and the card's health, and makes Studio run its
    /// card tools, so it is for a screen the user opened.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn system_hardware(&self, key: &ApiKey, details: bool) -> Result<Request, BuildRefused> {
        let path = if details {
            format!("{}?include_details=true", Route::SystemHardware.path())
        } else {
            Route::SystemHardware.path().to_owned()
        };
        self.build_at(Route::SystemHardware, Some(key), path, None)
    }

    /// `GET /api/system/live`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn system_live(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::SystemLive, Some(key), None)
    }

    /// `GET /api/studio/update-status`: Studio asks PyPI, at most every 12
    /// hours. Nothing installs an update.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn update_status(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::UpdateStatus, Some(key), None)
    }

    /// `GET /api/studio/install-source`, without any online check.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn install_source(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.build(Route::InstallSource, Some(key), None)
    }

    /// `GET /api/studio/release-notes?version=`: the newest release's
    /// notes; `version` is echoed back, not used to pick a release.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key, and
    /// [`BuildRefused::BadVersion`] for a version Studio would refuse.
    pub fn release_notes(&self, key: &ApiKey, version: &str) -> Result<Request, BuildRefused> {
        if !crate::system::is_version_query(version) {
            return Err(BuildRefused::BadVersion);
        }
        let path = format!(
            "{}?version={}",
            Route::ReleaseNotes.path(),
            crate::decision::query_escape(version)
        );
        self.build_at(Route::ReleaseNotes, Some(key), path, None)
    }

    /// `GET /api/studio/download-transport-capabilities`; `probe` makes
    /// Studio try the network now.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with an inference key.
    pub fn transport_capabilities(
        &self,
        key: &ApiKey,
        probe: bool,
    ) -> Result<Request, BuildRefused> {
        let path = if probe {
            format!("{}?probe=true", Route::TransportCapabilities.path())
        } else {
            Route::TransportCapabilities.path().to_owned()
        };
        self.build_at(Route::TransportCapabilities, Some(key), path, None)
    }

    /// `POST /v1/systemone` with the order path's inference-only key. The
    /// request names the exact model, never `default`; read the answer with
    /// [`crate::decision::read_decision`], which checks the answer's model
    /// against the one asked for.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::BadDecision`] for a request Studio would refuse.
    pub fn decide(
        &self,
        key: &DecisionKey,
        decision: &DecisionRequest,
    ) -> Result<Request, BuildRefused> {
        decision.check().map_err(BuildRefused::BadDecision)?;
        self.post(Route::Decide, key.api_key(), decision)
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
    /// A chat was answered by another model than the one asked for: Studio
    /// answers an unknown model name with whatever is loaded.
    WrongModel {
        /// The model asked for.
        asked: String,
        /// The model that answered.
        answered: String,
    },
}

pub(crate) fn detail(body: &[u8]) -> String {
    crate::error::message(0, body)
}

/// Reads an answer's status and body as `T`.
///
/// # Errors
///
/// [`AnswerError`] for a status other than 2xx, or a body that is not `T`.
pub fn read<T: DeserializeOwned>(status: u16, body: &[u8]) -> Result<T, AnswerError> {
    error_of(status, body).map_or_else(
        || serde_json::from_slice(body).map_err(|e| AnswerError::Unreadable(e.to_string())),
        Err,
    )
}

/// Reads a load or unload answer. After 15 seconds Studio has already sent
/// HTTP 200 and keeps the connection open with spaces; a failure after that
/// arrives as a 200 body `{"_deferred_error": {"status_code", "detail"}}`,
/// read here as the error its status code means.
///
/// # Errors
///
/// As [`read`], and the deferred error.
pub fn read_settled<T: DeserializeOwned>(status: u16, body: &[u8]) -> Result<T, AnswerError> {
    if (200..300).contains(&status)
        && let Ok(serde_json::Value::Object(fields)) = serde_json::from_slice(body)
        && let Some(deferred) = fields.get("_deferred_error")
    {
        let late = deferred
            .get("status_code")
            .and_then(serde_json::Value::as_u64)
            .and_then(|code| u16::try_from(code).ok())
            .filter(|code| !(200..300).contains(code))
            .unwrap_or(500);
        let detail = deferred.get("detail").cloned().unwrap_or_default();
        let body = serde_json::to_vec(&serde_json::json!({ "detail": detail })).unwrap_or_default();
        return Err(error_of(late, &body).unwrap_or(AnswerError::Failed {
            status: late,
            detail: String::new(),
        }));
    }
    read(status, body)
}

/// Checks that a chat answer came from the model asked for. A GGUF answer
/// may name its quantisation after a colon (`repo:Q4_K_M`); anything else
/// is another model.
///
/// # Errors
///
/// [`AnswerError::WrongModel`] when another model answered.
pub fn check_model(asked: &str, answered: &str) -> Result<(), AnswerError> {
    let quant_of = |long: &str, short: &str| {
        long.strip_prefix(short)
            .and_then(|rest| rest.strip_prefix(':'))
            .is_some_and(|quant| !quant.is_empty() && !quant.contains(['/', ':']))
    };
    if asked == answered || quant_of(asked, answered) || quant_of(answered, asked) {
        Ok(())
    } else {
        Err(AnswerError::WrongModel {
            asked: asked.to_owned(),
            answered: answered.to_owned(),
        })
    }
}

/// Reads the answer to [`Client::create_key`] as the order path's key. The
/// key is taken only when Studio says it made it inference-only and
/// active; its text never prints.
///
/// # Errors
///
/// As [`read`], and [`AnswerError::Unreadable`] when the key Studio made
/// is not an active inference-only Studio key.
pub fn read_created_key(status: u16, body: &[u8]) -> Result<DecisionKey, AnswerError> {
    let created: crate::api::CreatedKey = read(status, body)?;
    created
        .into_decision_key()
        .ok_or_else(|| AnswerError::Unreadable("not an active inference-only key".to_owned()))
}

/// The error a status other than 2xx means; `None` for a success.
fn error_of(status: u16, body: &[u8]) -> Option<AnswerError> {
    Some(match status {
        200..=299 => return None,
        401 => AnswerError::Unauthorized,
        403 => AnswerError::Forbidden,
        404 => AnswerError::NotFound(detail(body)),
        400..=499 => AnswerError::Refused {
            status,
            detail: detail(body),
        },
        _ => AnswerError::Failed {
            status,
            detail: detail(body),
        },
    })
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
