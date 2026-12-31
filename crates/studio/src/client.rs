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
    /// HEAD: the headers of a GET, without its body.
    Head,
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
            Self::Head => "HEAD",
        }
    }
}

/// The key role each route needs, as written in the route table.
macro_rules! needs {
    (none) => {
        None
    };
    (chat) => {
        Some(Access::Inference)
    };
    (engine) => {
        Some(Access::Full)
    };
}

/// The route table: each route's name, method, path and the key role
/// FlintTrade uses for it. `{name}` in a path is put in by the client.
macro_rules! routes {
    ($($(#[$doc:meta])* $name:ident = $method:ident $path:literal => $needs:ident;)*) => {
        /// A Studio route FlintTrade uses.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Route {
            $($(#[$doc])* $name,)*
        }

        impl Route {
            /// Every route, in the table's order: the docs' routes first,
            /// then each coverage PR's.
            pub const ALL: &'static [Self] = &[$(Self::$name,)*];

            /// The route's method.
            #[must_use]
            pub const fn method(self) -> Method {
                match self {
                    $(Self::$name => Method::$method,)*
                }
            }

            /// The route's path, with `{name}` where the client puts a value.
            #[must_use]
            pub const fn path(self) -> &'static str {
                match self {
                    $(Self::$name => $path,)*
                }
            }

            /// The key role FlintTrade uses for the route; `None` when it
            /// takes no key (liveness, the sign-in status, and the few
            /// routes Studio serves to anyone).
            #[must_use]
            pub const fn needs(self) -> Option<Access> {
                match self {
                    $(Self::$name => needs!($needs),)*
                }
            }
        }
    };
}

routes! {
    /// `GET /api/liveness`: is Studio up. Needs no key.
    Liveness = Get "/api/liveness" => none;
    /// `GET /api/health`: is it ready, and can it train.
    Health = Get "/api/health" => chat;
    /// `GET /v1/models`: the models on this computer.
    Models = Get "/v1/models" => chat;
    /// `POST /v1/chat/completions`: chat, whole or streamed.
    ChatCompletions = Post "/v1/chat/completions" => chat;
    /// `GET /api/inference/status`: which models are loaded.
    InferenceStatus = Get "/api/inference/status" => chat;
    /// `POST /api/inference/load`: load a model.
    Load = Post "/api/inference/load" => engine;
    /// `POST /api/inference/unload`: unload a model.
    Unload = Post "/api/inference/unload" => engine;
    /// `POST /api/train/start`: start a training run.
    TrainStart = Post "/api/train/start" => engine;
    /// `GET /api/train/status`: the current run.
    TrainStatus = Get "/api/train/status" => engine;
    /// `POST /api/train/stop`: stop the current run.
    TrainStop = Post "/api/train/stop" => engine;
    /// `GET /api/train/start-requests/{id}`: what became of a start.
    TrainStartRequest = Get "/api/train/start-requests/{id}" => engine;
    /// `POST /api/train/start-requests/{id}/acknowledge`: tell Studio the
    /// outcome was seen, so it may forget it.
    TrainStartAcknowledge = Post "/api/train/start-requests/{id}/acknowledge" => engine;
    /// `GET /api/train/metrics`: the run's loss history.
    TrainMetrics = Get "/api/train/metrics" => engine;
    /// `POST /api/train/progress`: the run's progress, streamed.
    TrainProgress = Post "/api/train/progress" => engine;
    /// `GET /api/train/hardware`: a live reading of the GPUs.
    TrainHardware = Get "/api/train/hardware" => engine;
    /// `GET /api/train/runs`: past runs.
    TrainRuns = Get "/api/train/runs" => engine;
    /// `POST /api/hub/datasets/upload`: hand Studio a dataset file.
    DatasetUpload = Post "/api/hub/datasets/upload" => engine;
    /// `GET /api/auth/account`: whose key this is. A key Studio made
    /// inference-only gets 403 here.
    Account = Get "/api/auth/account" => chat;
    /// `POST /api/auth/api-keys`: make a key, here the inference-only key
    /// for the order path.
    KeyCreate = Post "/api/auth/api-keys" => engine;
    /// `GET /api/settings/systemone`: the Decision API's settings, its
    /// models and what is loaded.
    DecisionSettings = Get "/api/settings/systemone" => engine;
    /// `PUT /api/settings/systemone`: turn the Decision API on or off and
    /// choose the decision model, its device and runtime. Any write unloads
    /// the model.
    DecisionSettingsUpdate = Put "/api/settings/systemone" => engine;
    /// `POST /api/settings/systemone/validate`: check settings without
    /// saving or unloading anything.
    DecisionValidate = Post "/api/settings/systemone/validate" => engine;
    /// `GET /api/settings/systemone/resolve`: what a model would download.
    DecisionResolve = Get "/api/settings/systemone/resolve" => engine;
    /// `GET /api/settings/systemone/connections`: decision models on saved
    /// remote connections.
    DecisionConnections = Get "/api/settings/systemone/connections" => engine;
    /// `POST /api/settings/systemone/unload`: unload the decision model.
    DecisionUnload = Post "/api/settings/systemone/unload" => engine;
    /// `POST /v1/systemone`: the Decision API itself.
    Decide = Post "/v1/systemone" => chat;
    /// `GET /api/auth/status`: whether Studio is set up and how it signs
    /// in. Needs no key.
    AuthStatus = Get "/api/auth/status" => none;
    /// `GET /api/auth/api-keys`: the account's keys, never their text.
    KeyList = Get "/api/auth/api-keys" => engine;
    /// `PATCH /api/auth/api-keys/{id}`: rename a key or narrow it.
    KeyUpdate = Patch "/api/auth/api-keys/{id}" => engine;
    /// `DELETE /api/auth/api-keys/{id}`: revoke a key at once.
    KeyRevoke = Delete "/api/auth/api-keys/{id}" => engine;
    /// `POST /api/auth/model-access`: which models this account may use.
    ModelAccess = Post "/api/auth/model-access" => engine;
    /// `GET /version`: Studio's release. The order key reaches it, so it is
    /// that key's check.
    Version = Get "/version" => chat;
    /// `GET /v1/unsloth/capabilities`: the handshake's version, Studio's
    /// release and whether its server tools are on.
    Capabilities = Get "/v1/unsloth/capabilities" => engine;
    /// `GET /api/system`: the computer, and the full key's check.
    System = Get "/api/system" => engine;
    /// `GET /api/system/disk`: free space where downloads land.
    SystemDisk = Get "/api/system/disk" => engine;
    /// `GET /api/system/gpu-visibility`: the cards Studio can use.
    GpuVisibility = Get "/api/system/gpu-visibility" => engine;
    /// `GET /api/system/hardware`: the main card and software versions.
    SystemHardware = Get "/api/system/hardware" => engine;
    /// `GET /api/system/live`: processor rates since the last reading.
    SystemLive = Get "/api/system/live" => engine;
    /// `GET /api/studio/update-status`: whether a newer Studio exists.
    UpdateStatus = Get "/api/studio/update-status" => engine;
    /// `GET /api/studio/install-source`: how Studio was installed.
    InstallSource = Get "/api/studio/install-source" => engine;
    /// `GET /api/studio/release-notes`: the newest release's notes.
    ReleaseNotes = Get "/api/studio/release-notes" => engine;
    /// `GET /api/studio/download-transport-capabilities`: which download
    /// methods work.
    TransportCapabilities = Get "/api/studio/download-transport-capabilities" => engine;
    // Models and chat (the third coverage PR): engines.
    /// `GET /api/engines`: the optional serving engines, installed or not.
    Engines = Get "/api/engines" => engine;
    /// `POST /api/engines/{engine}/install`: install, repair or update one.
    EngineInstall = Post "/api/engines/{engine}/install" => engine;
    /// `POST /api/engines/{engine}/cancel`: stop an install.
    EngineCancel = Post "/api/engines/{engine}/cancel" => engine;
    /// `DELETE /api/engines/{engine}`: uninstall one.
    EngineRemove = Delete "/api/engines/{engine}" => engine;
    /// `POST /api/engines/{engine}/rollback`: go back to the previous install.
    EngineRollback = Post "/api/engines/{engine}/rollback" => engine;
    /// `DELETE /api/engines/wsl/environment`: Windows only, delete Unsloth's
    /// own Linux system and every engine in it.
    WslRemove = Delete "/api/engines/wsl/environment" => engine;
    /// `GET /api/llama/update-status`: whether a newer llama.cpp exists.
    LlamaUpdateStatus = Get "/api/llama/update-status" => engine;
    /// `POST /api/llama/update`: update llama.cpp; unloads the chat model.
    LlamaUpdate = Post "/api/llama/update" => engine;
    /// `GET /api/llama/update-changelog`: what changed between the two.
    LlamaChangelog = Get "/api/llama/update-changelog" => engine;
    /// `GET /api/llama/backend`: llama.cpp's GPU backend and the others.
    LlamaBackend = Get "/api/llama/backend" => engine;
    /// `POST /api/llama/backend`: switch it; unloads the chat model.
    LlamaBackendSwitch = Post "/api/llama/backend" => engine;
    // The model hub: downloads and the models on Studio's computer.
    /// `GET /api/hub/active-downloads`: downloads running now.
    HubActiveDownloads = Get "/api/hub/active-downloads" => engine;
    /// `GET /api/hub/cached-gguf`: downloaded GGUF models.
    HubCachedGguf = Get "/api/hub/cached-gguf" => engine;
    /// `GET /api/hub/cached-models`: downloaded models that are not GGUF.
    HubCachedModels = Get "/api/hub/cached-models" => engine;
    /// `GET /api/hub/checkpoint-update`: newer weights online.
    HubCheckpointUpdate = Get "/api/hub/checkpoint-update" => engine;
    /// `DELETE /api/hub/delete-cached`: delete a download or one quant.
    HubDeleteCached = Delete "/api/hub/delete-cached" => engine;
    /// `POST /api/hub/delete-impact`: what a delete would free or break.
    HubDeleteImpact = Post "/api/hub/delete-impact" => engine;
    /// `POST /api/hub/download`: start or join a download.
    HubDownload = Post "/api/hub/download" => engine;
    /// `GET /api/hub/download-progress`: a whole model's bytes so far.
    HubDownloadProgress = Get "/api/hub/download-progress" => engine;
    /// `GET /api/hub/download-status`: a download's state.
    HubDownloadStatus = Get "/api/hub/download-status" => engine;
    /// `POST /api/hub/download/cancel`: stop a download.
    HubDownloadCancel = Post "/api/hub/download/cancel" => engine;
    /// `DELETE /api/hub/engram-table`: delete one Engram lookup table.
    HubEngramDelete = Delete "/api/hub/engram-table" => engine;
    /// `GET /api/hub/gguf-download-progress`: one quant's bytes so far.
    HubGgufProgress = Get "/api/hub/gguf-download-progress" => engine;
    /// `GET /api/hub/gguf-variants`: a GGUF repo's quants.
    HubGgufVariants = Get "/api/hub/gguf-variants" => engine;
    /// `GET /api/hub/hidden-models`: what Studio hides from its lists.
    HubHiddenModels = Get "/api/hub/hidden-models" => engine;
    /// `GET /api/hub/local`: every model on Studio's computer.
    HubLocal = Get "/api/hub/local" => engine;
    /// `DELETE /api/hub/local/delete`: delete a model outside the cache.
    HubLocalDelete = Delete "/api/hub/local/delete" => engine;
    /// `POST /api/hub/local/reveal`: show a model in the file manager of
    /// Studio's computer.
    HubLocalReveal = Post "/api/hub/local/reveal" => engine;
    /// `GET /api/hub/models-folder`: where downloads go.
    HubModelsFolder = Get "/api/hub/models-folder" => engine;
    /// `GET /api/hub/orphan-companions`: shared parts no model needs.
    HubOrphans = Get "/api/hub/orphan-companions" => engine;
    /// `GET /api/hub/proxy/{path}`: a read through Studio's own Hugging
    /// Face mirror.
    HubProxy = Get "/api/hub/proxy/{path}" => engine;
    /// `HEAD /api/hub/proxy/{path}`: the same, headers only.
    HubProxyHead = Head "/api/hub/proxy/{path}" => engine;
    /// `GET /api/hub/scan-folders`: extra folders Studio looks in.
    HubScanFolders = Get "/api/hub/scan-folders" => engine;
    /// `POST /api/hub/scan-folders`: add one.
    HubScanFolderAdd = Post "/api/hub/scan-folders" => engine;
    /// `DELETE /api/hub/scan-folders/{folder_id}`: stop looking in one.
    HubScanFolderRemove = Delete "/api/hub/scan-folders/{folder_id}" => engine;
    /// `GET /api/hub/sdxl-checkpoint`: whether a file is an SDXL model.
    HubSdxlCheckpoint = Get "/api/hub/sdxl-checkpoint" => engine;
    /// `POST /api/hub/token/validate`: check a Hugging Face token.
    HubTokenValidate = Post "/api/hub/token/validate" => engine;
    /// `GET /api/hub/transport-status`: whether a half download can resume.
    HubTransportStatus = Get "/api/hub/transport-status" => engine;
    /// `GET /api/hub/unsloth-models`: models trained or exported in Studio.
    HubUnslothModels = Get "/api/hub/unsloth-models" => engine;
    // ModelScope, through Studio.
    /// `GET /api/hub/modelscope/`: can Studio reach ModelScope. No key.
    ModelScopePing = Get "/api/hub/modelscope/" => none;
    /// `HEAD /api/hub/modelscope/`: the same, headers only. No key.
    ModelScopePingHead = Head "/api/hub/modelscope/" => none;
    /// `GET /api/hub/modelscope/api/{kinds}`: search models or datasets.
    ModelScopeSearch = Get "/api/hub/modelscope/api/{kinds}" => engine;
    /// `GET /api/hub/modelscope/api/{kinds}/{owner}/{name}`: one repo.
    ModelScopeRepo = Get "/api/hub/modelscope/api/{kinds}/{owner}/{name}" => engine;
    /// `GET .../auth-check`: whether the repo exists.
    ModelScopeAuthCheck = Get "/api/hub/modelscope/api/{kinds}/{owner}/{name}/auth-check" => engine;
    /// `POST .../paths-info/{revision}`: size and hash of named files.
    ModelScopePathsInfo = Post "/api/hub/modelscope/api/{kinds}/{owner}/{name}/paths-info/{revision}" => engine;
    /// `GET .../revision/{revision}`: the repo at one revision.
    ModelScopeRevision = Get "/api/hub/modelscope/api/{kinds}/{owner}/{name}/revision/{revision}" => engine;
    /// `GET .../tree/{revision}`: the files at the top.
    ModelScopeTree = Get "/api/hub/modelscope/api/{kinds}/{owner}/{name}/tree/{revision}" => engine;
    /// `GET .../tree/{revision}/{path}`: the files in one folder.
    ModelScopeTreePath = Get "/api/hub/modelscope/api/{kinds}/{owner}/{name}/tree/{revision}/{path}" => engine;
    /// `GET /api/hub/modelscope/datasets/{owner}/{name}`: a redirect to the
    /// dataset's page. No key.
    ModelScopeDatasetPage = Get "/api/hub/modelscope/datasets/{owner}/{name}" => none;
    /// `GET .../datasets/{owner}/{name}/resolve/{revision}/{path}`: a
    /// dataset file, or a redirect to it. No key.
    ModelScopeDatasetFile = Get "/api/hub/modelscope/datasets/{owner}/{name}/resolve/{revision}/{path}" => none;
    /// `HEAD` of the same. No key.
    ModelScopeDatasetFileHead = Head "/api/hub/modelscope/datasets/{owner}/{name}/resolve/{revision}/{path}" => none;
    /// `GET /api/hub/modelscope/{owner}/{name}`: a redirect to the model's
    /// page. No key.
    ModelScopeModelPage = Get "/api/hub/modelscope/{owner}/{name}" => none;
    /// `GET .../{owner}/{name}/resolve/{revision}/{path}`: a model file, or
    /// a redirect to it. No key.
    ModelScopeModelFile = Get "/api/hub/modelscope/{owner}/{name}/resolve/{revision}/{path}" => none;
    /// `HEAD` of the same. No key.
    ModelScopeModelFileHead = Head "/api/hub/modelscope/{owner}/{name}/resolve/{revision}/{path}" => none;
    // The older model routes, and chat templates.
    /// `GET /api/models/browse-folders`: sub-folders, for a folder picker.
    ModelsBrowseFolders = Get "/api/models/browse-folders" => engine;
    /// `GET /api/models/cached-gguf`: downloaded GGUF models, older form.
    ModelsCachedGguf = Get "/api/models/cached-gguf" => engine;
    /// `GET /api/models/cached-model-path`: a download's real folder.
    ModelsCachedPath = Get "/api/models/cached-model-path" => engine;
    /// `GET /api/models/cached-models`: other downloads, older form.
    ModelsCachedModels = Get "/api/models/cached-models" => engine;
    /// `GET /api/models/check-embedding/{model}`: is it an embedder.
    ModelsCheckEmbedding = Get "/api/models/check-embedding/{model}" => engine;
    /// `GET /api/models/check-vision/{model}`: can it read images.
    ModelsCheckVision = Get "/api/models/check-vision/{model}" => engine;
    /// `GET /api/models/checkpoints`: training runs and their checkpoints.
    ModelsCheckpoints = Get "/api/models/checkpoints" => engine;
    /// `GET /api/models/config/{model}`: a model's type and context.
    ModelsConfig = Get "/api/models/config/{model}" => engine;
    /// `DELETE /api/models/delete-cached`: delete a download, older form.
    ModelsDeleteCached = Delete "/api/models/delete-cached" => engine;
    /// `DELETE /api/models/delete-finetuned`: delete a trained model.
    ModelsDeleteFinetuned = Delete "/api/models/delete-finetuned" => engine;
    /// `POST /api/models/discard-remote-code`: drop a repo fetched only to
    /// scan its code.
    ModelsDiscardRemoteCode = Post "/api/models/discard-remote-code" => engine;
    /// `GET /api/models/download-progress`: older form.
    ModelsDownloadProgress = Get "/api/models/download-progress" => engine;
    /// `GET /api/models/export-size`: a model's 16-bit size.
    ModelsExportSize = Get "/api/models/export-size" => engine;
    /// `GET /api/models/gguf-download-progress`: older form.
    ModelsGgufProgress = Get "/api/models/gguf-download-progress" => engine;
    /// `GET /api/models/gguf-variants`: older form, with the context length.
    ModelsGgufVariants = Get "/api/models/gguf-variants" => engine;
    /// `GET /api/models/kv-cache-estimate`: the memory a GGUF needs at a
    /// context length: the fit check.
    ModelsKvCacheEstimate = Get "/api/models/kv-cache-estimate" => engine;
    /// `GET /api/models/list`: suggested and loaded models.
    ModelsList = Get "/api/models/list" => engine;
    /// `GET /api/models/local`: models on the computer, older form.
    ModelsLocal = Get "/api/models/local" => engine;
    /// `GET /api/models/loras`: trained adapters and exports.
    ModelsLoras = Get "/api/models/loras" => engine;
    /// `GET /api/models/loras/{lora}/base-model`: an adapter's base model.
    ModelsLoraBase = Get "/api/models/loras/{lora}/base-model" => engine;
    /// `GET /api/models/recommended-folders`: folders that hold models.
    ModelsRecommendedFolders = Get "/api/models/recommended-folders" => engine;
    /// `POST /api/models/remote-code-scan`: scan a model's own code.
    ModelsRemoteCodeScan = Post "/api/models/remote-code-scan" => engine;
    /// `POST /api/models/reveal-cached-model`: show a download in the file
    /// manager of Studio's computer.
    ModelsRevealCached = Post "/api/models/reveal-cached-model" => engine;
    /// `GET /api/models/scan-folders`: older form.
    ModelsScanFolders = Get "/api/models/scan-folders" => engine;
    /// `POST /api/models/scan-folders`: older form.
    ModelsScanFolderAdd = Post "/api/models/scan-folders" => engine;
    /// `DELETE /api/models/scan-folders/{folder_id}`: older form.
    ModelsScanFolderRemove = Delete "/api/models/scan-folders/{folder_id}" => engine;
    /// `GET /api/picker/chat-template/{model}`: a model's chat template.
    ChatTemplate = Get "/api/picker/chat-template/{model}" => engine;
    /// `POST /api/picker/validate-chat-template`: check a template.
    ChatTemplateValidate = Post "/api/picker/validate-chat-template" => engine;
    // Inference: the text routes, the model in memory and Studio's tools.
    /// `GET /api/inference/active-generations`: chats still writing.
    ActiveGenerations = Get "/api/inference/active-generations" => chat;
    /// `POST /api/inference/ane-prefill-availability`: Macs only.
    AnePrefill = Post "/api/inference/ane-prefill-availability" => engine;
    /// `GET /api/inference/artifact-preview-frame`: the empty page Studio's
    /// window draws chat HTML in. No key.
    ArtifactFrame = Get "/api/inference/artifact-preview-frame" => none;
    /// `POST /api/inference/artifact-preview-page`: store chat HTML for a
    /// short while.
    ArtifactPageCreate = Post "/api/inference/artifact-preview-page" => engine;
    /// `GET /api/inference/artifact-preview-page/{token}`: open it by its
    /// one-off token, with no key.
    ArtifactPage = Get "/api/inference/artifact-preview-page/{token}" => none;
    /// `POST /api/inference/artifact-react-compile`: turn a chat's React
    /// component into plain script; nothing is run.
    ArtifactReactCompile = Post "/api/inference/artifact-react-compile" => engine;
    /// `POST /api/inference/browser-action-result`: hand back what Studio's
    /// chat tab asked a browser to do.
    BrowserActionResult = Post "/api/inference/browser-action-result" => engine;
    /// `POST /api/inference/cancel`: stop running generations.
    Cancel = Post "/api/inference/cancel" => chat;
    /// `GET /api/inference/cancel/{cancel_id}`: what became of a cancel.
    CancelStatus = Get "/api/inference/cancel/{cancel_id}" => chat;
    /// `POST /api/inference/chat-runs`: a saved reply that keeps running.
    ChatRunCreate = Post "/api/inference/chat-runs" => engine;
    /// `GET /api/inference/chat-runs/active`: a thread's unfinished runs.
    ChatRunsActive = Get "/api/inference/chat-runs/active" => engine;
    /// `GET /api/inference/chat-runs/{run_id}`: one run.
    ChatRun = Get "/api/inference/chat-runs/{run_id}" => engine;
    /// `POST /api/inference/chat-runs/{run_id}/cancel`: cancel it.
    ChatRunCancel = Post "/api/inference/chat-runs/{run_id}/cancel" => engine;
    /// `POST /api/inference/chat-runs/{run_id}/events`: its events, from a
    /// sequence number on.
    ChatRunEvents = Post "/api/inference/chat-runs/{run_id}/events" => engine;
    /// `POST /api/inference/chat/compact`: a chat cut to fit a context.
    ChatCompact = Post "/api/inference/chat/compact" => chat;
    /// `GET /api/inference/chat/completions/resume/{stream_id}`: pick up a
    /// dropped stream of Studio's own window; a key's chats never have one.
    ChatResume = Get "/api/inference/chat/completions/resume/{stream_id}" => chat;
    /// `DELETE /api/inference/chat/completions/resume/{stream_id}`: stop it.
    ChatResumeStop = Delete "/api/inference/chat/completions/resume/{stream_id}" => chat;
    /// `POST /v1/chat/count_tokens`: a chat's prompt tokens.
    ChatCountTokens = Post "/v1/chat/count_tokens" => chat;
    /// `POST /v1/completions`: plain text completion, with log-probabilities.
    Completions = Post "/v1/completions" => chat;
    /// `POST /v1/embeddings`: text embeddings.
    Embeddings = Post "/v1/embeddings" => chat;
    /// `POST /api/inference/estimate-memory`: a model's memory before it
    /// loads.
    EstimateMemory = Post "/api/inference/estimate-memory" => engine;
    /// `POST /api/inference/external/openai/containers/create`.
    OpenAiContainerCreate = Post "/api/inference/external/openai/containers/create" => engine;
    /// `POST /api/inference/external/openai/containers/delete`.
    OpenAiContainerDelete = Post "/api/inference/external/openai/containers/delete" => engine;
    /// `POST /api/inference/external/openai/containers/list`.
    OpenAiContainerList = Post "/api/inference/external/openai/containers/list" => engine;
    /// `POST /api/inference/fast-verify-availability`: Macs only.
    FastVerify = Post "/api/inference/fast-verify-availability" => engine;
    /// `POST /api/inference/generate/stream`: the old chat for models that
    /// are not GGUF.
    GenerateStream = Post "/api/inference/generate/stream" => chat;
    /// `POST /api/inference/install-latest-transformers`.
    InstallTransformers = Post "/api/inference/install-latest-transformers" => engine;
    /// `POST /api/inference/int8-prefill-availability`: Macs only.
    Int8Prefill = Post "/api/inference/int8-prefill-availability" => engine;
    /// `GET /api/inference/llama-flags`: llama-server's flags.
    LlamaFlags = Get "/api/inference/llama-flags" => engine;
    /// `GET /api/inference/load-progress`: how far a load has got.
    LoadProgress = Get "/api/inference/load-progress" => chat;
    /// `GET /api/inference/loaded-models`: only the models in memory.
    LoadedModels = Get "/api/inference/loaded-models" => chat;
    /// `GET /api/inference/mcp-app-frame`: the empty page Studio's window
    /// draws tool views in. No key.
    McpAppFrame = Get "/api/inference/mcp-app-frame" => none;
    /// `GET /api/inference/media/catalog`: image and video models.
    MediaCatalog = Get "/api/inference/media/catalog" => chat;
    /// `POST /v1/messages`: chat in Anthropic's form.
    Messages = Post "/v1/messages" => chat;
    /// `POST /v1/messages/count_tokens`: its input tokens.
    MessagesCountTokens = Post "/v1/messages/count_tokens" => chat;
    /// `POST /api/inference/mlx-drafters`: Macs only.
    MlxDrafters = Post "/api/inference/mlx-drafters" => engine;
    /// `GET /v1/models/{model}`: one model's entry.
    ModelEntry = Get "/v1/models/{model}" => chat;
    /// `DELETE /api/inference/monitor`: clear this key's request history.
    MonitorClear = Delete "/api/inference/monitor" => engine;
    /// `GET /api/inference/monitor`: recent requests and the queue.
    Monitor = Get "/api/inference/monitor" => engine;
    /// `DELETE /api/inference/monitor/{entry_id}`: forget one request.
    MonitorDelete = Delete "/api/inference/monitor/{entry_id}" => engine;
    /// `GET /api/inference/monitor/{entry_id}`: one request in full.
    MonitorEntry = Get "/api/inference/monitor/{entry_id}" => engine;
    /// `POST /v1/responses`: chat in OpenAI's Responses form.
    Responses = Post "/v1/responses" => chat;
    /// `GET /api/inference/sampling-defaults`: what left-out sampling
    /// fields become.
    SamplingDefaults = Get "/api/inference/sampling-defaults" => chat;
    /// `GET /api/inference/sandbox/{session_id}`: files a chat's tools made.
    SandboxList = Get "/api/inference/sandbox/{session_id}" => engine;
    /// `POST /api/inference/sandbox/{session_id}/open`: open one on
    /// Studio's computer.
    SandboxOpen = Post "/api/inference/sandbox/{session_id}/open" => engine;
    /// `POST /api/inference/sandbox/{session_id}/reveal`: show the folder on
    /// Studio's computer.
    SandboxReveal = Post "/api/inference/sandbox/{session_id}/reveal" => engine;
    /// `POST /api/inference/sandbox/{session_id}/upload`: add a file.
    SandboxUpload = Post "/api/inference/sandbox/{session_id}/upload" => engine;
    /// `GET /api/inference/sandbox/{session_id}/{filename}`: one file.
    SandboxFile = Get "/api/inference/sandbox/{session_id}/{filename}" => engine;
    /// `HEAD` of the same: its type and size.
    SandboxFileHead = Head "/api/inference/sandbox/{session_id}/{filename}" => engine;
    /// `POST /api/inference/tool-approval-status`: is a tool call waiting.
    ToolApprovalStatus = Post "/api/inference/tool-approval-status" => engine;
    /// `POST /api/inference/tool-confirm`: allow or deny a tool call.
    ToolConfirm = Post "/api/inference/tool-confirm" => engine;
    /// `GET /api/inference/tool-tasks/by-label`: a background command.
    ToolTaskByLabel = Get "/api/inference/tool-tasks/by-label" => engine;
    /// `POST /api/inference/tool-tasks/{task_id}/stop`: stop it.
    ToolTaskStop = Post "/api/inference/tool-tasks/{task_id}/stop" => engine;
    /// `POST /api/inference/transformers-upgrade-check`.
    TransformersUpgradeCheck = Post "/api/inference/transformers-upgrade-check" => engine;
    /// `POST /api/inference/validate`: check a model without loading it.
    Validate = Post "/api/inference/validate" => engine;
    // llama.cpp's own routes, passed through by Studio.
    /// `POST /detokenize`: token ids back to text.
    Detokenize = Post "/detokenize" => chat;
    /// `GET /metrics`: llama.cpp's metrics.
    Metrics = Get "/metrics" => engine;
    /// `GET /models`: the chat models, llama.cpp's form.
    LlamaModels = Get "/models" => chat;
    /// `POST /models/load`: load a listed model with its saved settings.
    LlamaLoad = Post "/models/load" => engine;
    /// `POST /models/unload`: unload a listed model.
    LlamaUnload = Post "/models/unload" => engine;
    /// `GET /props`: the loaded model's context, slots and template.
    Props = Get "/props" => chat;
    /// `GET /slots`: llama.cpp's slots.
    Slots = Get "/slots" => engine;
    /// `POST /tokenize`: text to token ids.
    Tokenize = Post "/tokenize" => chat;
    // Training and export (the fourth coverage PR): training runs.
    /// `GET /api/train/offload`: the layers kept in system memory now.
    TrainOffload = Get "/api/train/offload" => engine;
    /// `GET /api/train/drafter-capability`: which drafter a model can train.
    TrainDrafterCapability = Get "/api/train/drafter-capability" => engine;
    /// `GET /api/train/parallel/capabilities`: the cards and the modes.
    TrainParallelCapabilities = Get "/api/train/parallel/capabilities" => engine;
    /// `POST /api/train/parallel/plan`: the layout and memory of a setup,
    /// without starting it.
    TrainParallelPlan = Post "/api/train/parallel/plan" => engine;
    /// `GET /api/train/hardware/visible`: every card Studio can see.
    TrainHardwareVisible = Get "/api/train/hardware/visible" => engine;
    /// `POST /api/train/token-preview`: the tokens of a few rows, and which
    /// are trained.
    TrainTokenPreview = Post "/api/train/token-preview" => engine;
    /// `POST /api/train/start-requests/{id}/cancel`: stop a start.
    TrainStartCancel = Post "/api/train/start-requests/{id}/cancel" => engine;
    /// `POST /api/train/reset`: forget a finished run's state in memory.
    TrainReset = Post "/api/train/reset" => engine;
    /// `GET /api/train/runs/{run_id}`: one run, its settings and metrics.
    TrainRun = Get "/api/train/runs/{run_id}" => engine;
    /// `PATCH /api/train/runs/{run_id}`: rename it.
    TrainRunRename = Patch "/api/train/runs/{run_id}" => engine;
    /// `DELETE /api/train/runs/{run_id}`: delete it, and its files if asked.
    TrainRunDelete = Delete "/api/train/runs/{run_id}" => engine;
    // A run's preview link: opened with the run's own preview key, never
    // the API key.
    /// `GET /p/_assets/{path}`: the preview page's logo and fonts.
    PreviewAsset = Get "/p/_assets/{path}" => none;
    /// `GET /p/{run}`: the preview page of a run's newest checkpoint.
    PreviewPage = Get "/p/{run}" => none;
    /// `POST /p/{run}/v1/chat/completions`: chat with it.
    PreviewChat = Post "/p/{run}/v1/chat/completions" => none;
    /// `GET /p/{run}/v1/models`: the one model it serves.
    PreviewModels = Get "/p/{run}/v1/models" => none;
    /// `GET /p/{run}/{checkpoint}`: the preview page of one checkpoint.
    PreviewCheckpointPage = Get "/p/{run}/{checkpoint}" => none;
    /// `POST /p/{run}/{checkpoint}/v1/chat/completions`: chat with it.
    PreviewCheckpointChat = Post "/p/{run}/{checkpoint}/v1/chat/completions" => none;
    /// `GET /p/{run}/{checkpoint}/v1/models`: the one model it serves.
    PreviewCheckpointModels = Get "/p/{run}/{checkpoint}/v1/models" => none;
    // Datasets for training.
    /// `GET /api/hub/datasets/active-downloads`.
    DatasetActiveDownloads = Get "/api/hub/datasets/active-downloads" => engine;
    /// `POST /api/hub/datasets/ai-assist-mapping`: a small helper model
    /// suggests the columns' roles. It loads that model.
    DatasetAiAssist = Post "/api/hub/datasets/ai-assist-mapping" => engine;
    /// `DELETE /api/hub/datasets/cached`: delete a downloaded dataset.
    DatasetCachedDelete = Delete "/api/hub/datasets/cached" => engine;
    /// `GET /api/hub/datasets/cached`: downloaded Hugging Face datasets.
    DatasetCached = Get "/api/hub/datasets/cached" => engine;
    /// `POST /api/hub/datasets/check-format`: its format, columns and ten
    /// rows.
    DatasetCheckFormat = Post "/api/hub/datasets/check-format" => engine;
    /// `POST /api/hub/datasets/download`: start downloading one.
    DatasetDownload = Post "/api/hub/datasets/download" => engine;
    /// `GET /api/hub/datasets/download-progress`: its bytes so far.
    DatasetDownloadProgress = Get "/api/hub/datasets/download-progress" => engine;
    /// `GET /api/hub/datasets/download-status`: its state.
    DatasetDownloadStatus = Get "/api/hub/datasets/download-status" => engine;
    /// `POST /api/hub/datasets/download/cancel`: stop it.
    DatasetDownloadCancel = Post "/api/hub/datasets/download/cancel" => engine;
    /// `POST /api/hub/datasets/hub-options`: a Hub dataset's configs and
    /// splits.
    DatasetHubOptions = Post "/api/hub/datasets/hub-options" => engine;
    /// `GET /api/hub/datasets/local`: uploaded and recipe-made datasets.
    DatasetLocal = Get "/api/hub/datasets/local" => engine;
    /// `POST /api/hub/datasets/local-options`: a downloaded dataset's
    /// configs and splits.
    DatasetLocalOptions = Post "/api/hub/datasets/local-options" => engine;
    /// `DELETE /api/hub/datasets/local/upload`: delete an uploaded file.
    DatasetUploadDelete = Delete "/api/hub/datasets/local/upload" => engine;
    /// `GET /api/hub/datasets/transport-status`: can a half download go on.
    DatasetTransportStatus = Get "/api/hub/datasets/transport-status" => engine;
    /// `POST /api/datasets/ai-assist-mapping`: older form.
    DatasetsAiAssistOld = Post "/api/datasets/ai-assist-mapping" => engine;
    /// `POST /api/datasets/check-format`: older form.
    DatasetsCheckFormatOld = Post "/api/datasets/check-format" => engine;
    /// `GET /api/datasets/download-progress`: older form.
    DatasetsDownloadProgressOld = Get "/api/datasets/download-progress" => engine;
    /// `GET /api/datasets/local`: older form, recipe-made datasets only.
    DatasetsLocalOld = Get "/api/datasets/local" => engine;
    /// `POST /api/datasets/upload`: older form.
    DatasetsUploadOld = Post "/api/datasets/upload" => engine;
    // Export.
    /// `POST /api/export/cancel`: stop the export, or only the one named.
    ExportCancel = Post "/api/export/cancel" => engine;
    /// `POST /api/export/cleanup`: free the export worker's memory.
    ExportCleanup = Post "/api/export/cleanup" => engine;
    /// `GET /api/export/decision-info`: a decision model's GGUF options.
    ExportDecisionInfo = Get "/api/export/decision-info" => engine;
    /// `POST /api/export/export/base`: save a loaded model that is not
    /// LoRA.
    ExportBase = Post "/api/export/export/base" => engine;
    /// `POST /api/export/export/gguf`: the loaded checkpoint as GGUF.
    ExportGguf = Post "/api/export/export/gguf" => engine;
    /// `POST /api/export/export/lora`: only the adapter.
    ExportLora = Post "/api/export/export/lora" => engine;
    /// `POST /api/export/export/merged`: a merged whole model.
    ExportMerged = Post "/api/export/export/merged" => engine;
    /// `GET /api/export/llm-compressor-probe`: are compressed exports
    /// ready.
    ExportCompressorProbe = Get "/api/export/llm-compressor-probe" => engine;
    /// `POST /api/export/load-checkpoint`: load a checkpoint to export.
    ExportLoad = Post "/api/export/load-checkpoint" => engine;
    /// `GET /api/export/logs`: the export log after a cursor.
    ExportLogs = Get "/api/export/logs" => engine;
    /// `POST /api/export/logs/stream`: the export log, streamed.
    ExportLogsStream = Post "/api/export/logs/stream" => engine;
    /// `GET /api/export/moe-info`: a mixture-of-experts model's experts.
    ExportMoeInfo = Get "/api/export/moe-info" => engine;
    /// `POST /api/export/run`: load, make every export asked for, free.
    ExportRun = Post "/api/export/run" => engine;
    /// `GET /api/export/status`: the worker and the latest run.
    ExportStatus = Get "/api/export/status" => engine;
    // OpenAI's file and fine-tuning forms.
    /// `GET /v1/files`: uploaded dataset files.
    Files = Get "/v1/files" => engine;
    /// `POST /v1/files`: upload one for fine-tuning.
    FileUpload = Post "/v1/files" => engine;
    /// `GET /v1/files/{file_id}`: one file's record.
    File = Get "/v1/files/{file_id}" => engine;
    /// `GET /v1/fine_tuning/jobs`: jobs, queued ones and every run.
    FineTuningJobs = Get "/v1/fine_tuning/jobs" => engine;
    /// `POST /v1/fine_tuning/jobs`: start or queue a job.
    FineTuningCreate = Post "/v1/fine_tuning/jobs" => engine;
    /// `GET /v1/fine_tuning/jobs/{job_id}`: one job.
    FineTuningJob = Get "/v1/fine_tuning/jobs/{job_id}" => engine;
    /// `POST /v1/fine_tuning/jobs/{job_id}/cancel`: stop it, keeping what
    /// it learnt.
    FineTuningCancel = Post "/v1/fine_tuning/jobs/{job_id}/cancel" => engine;
    /// `GET /v1/fine_tuning/jobs/{job_id}/checkpoints`: its checkpoints.
    FineTuningCheckpoints = Get "/v1/fine_tuning/jobs/{job_id}/checkpoints" => engine;
    /// `GET /v1/fine_tuning/jobs/{job_id}/events`: its steps as JSON.
    FineTuningEvents = Get "/v1/fine_tuning/jobs/{job_id}/events" => engine;
    // Data recipes (the fifth coverage PR): one job at a time, and only the
    // latest is remembered until Studio restarts.
    /// `POST /api/data-recipe/jobs`: start a preview or full run.
    RecipeJobCreate = Post "/api/data-recipe/jobs" => engine;
    /// `GET /api/data-recipe/jobs/current`: the latest job.
    RecipeJobCurrent = Get "/api/data-recipe/jobs/current" => engine;
    /// `GET /api/data-recipe/jobs/{job_id}/analysis`: its column profile.
    RecipeJobAnalysis = Get "/api/data-recipe/jobs/{job_id}/analysis" => engine;
    /// `POST /api/data-recipe/jobs/{job_id}/cancel`: stop it.
    RecipeJobCancel = Post "/api/data-recipe/jobs/{job_id}/cancel" => engine;
    /// `GET /api/data-recipe/jobs/{job_id}/dataset`: a page of its rows.
    RecipeJobDataset = Get "/api/data-recipe/jobs/{job_id}/dataset" => engine;
    /// `GET /api/data-recipe/jobs/{job_id}/download`: its rows as JSONL or
    /// zipped Parquet, with the key in the header.
    RecipeJobDownload = Get "/api/data-recipe/jobs/{job_id}/download" => engine;
    /// `GET /api/data-recipe/jobs/{job_id}/download-url`: a signed link for
    /// a browser; FlintTrade downloads with its key instead.
    RecipeJobDownloadUrl = Get "/api/data-recipe/jobs/{job_id}/download-url" => engine;
    /// `POST /api/data-recipe/jobs/{job_id}/events`: its events, streamed.
    RecipeJobEvents = Post "/api/data-recipe/jobs/{job_id}/events" => engine;
    /// `POST /api/data-recipe/jobs/{job_id}/publish`: push a full run to a
    /// Hugging Face dataset repo, with the user's own token.
    RecipeJobPublish = Post "/api/data-recipe/jobs/{job_id}/publish" => engine;
    /// `GET /api/data-recipe/jobs/{job_id}/status`: its progress.
    RecipeJobStatus = Get "/api/data-recipe/jobs/{job_id}/status" => engine;
    /// `POST /api/data-recipe/mcp/tools`: the tools of MCP servers a recipe
    /// names (network servers only with a key).
    RecipeMcpTools = Post "/api/data-recipe/mcp/tools" => engine;
    /// `GET /api/data-recipe/recipes`: saved recipes.
    Recipes = Get "/api/data-recipe/recipes" => engine;
    /// `POST /api/data-recipe/recipes/import`: save many recipes and run
    /// records at once.
    RecipesImport = Post "/api/data-recipe/recipes/import" => engine;
    /// `DELETE /api/data-recipe/recipes/{recipe_id}`.
    RecipeDelete = Delete "/api/data-recipe/recipes/{recipe_id}" => engine;
    /// `GET /api/data-recipe/recipes/{recipe_id}`.
    Recipe = Get "/api/data-recipe/recipes/{recipe_id}" => engine;
    /// `PUT /api/data-recipe/recipes/{recipe_id}`: save, refused if it was
    /// changed meanwhile.
    RecipeSave = Put "/api/data-recipe/recipes/{recipe_id}" => engine;
    /// `GET /api/data-recipe/recipes/{recipe_id}/executions`: its run
    /// records.
    RecipeExecutions = Get "/api/data-recipe/recipes/{recipe_id}/executions" => engine;
    /// `PUT /api/data-recipe/recipes/{recipe_id}/executions/{execution_id}`:
    /// save a run record; runs nothing.
    RecipeExecutionSave =
        Put "/api/data-recipe/recipes/{recipe_id}/executions/{execution_id}" => engine;
    /// `GET /api/data-recipe/seed/github/env-token`: has the server a
    /// GitHub token.
    RecipeGithubToken = Get "/api/data-recipe/seed/github/env-token" => engine;
    /// `POST /api/data-recipe/seed/inspect`: a Hugging Face dataset as a
    /// seed.
    RecipeSeedInspect = Post "/api/data-recipe/seed/inspect" => engine;
    /// `POST /api/data-recipe/seed/inspect-upload`: an uploaded file, or
    /// uploaded documents, as a seed.
    RecipeSeedInspectUpload = Post "/api/data-recipe/seed/inspect-upload" => engine;
    /// `DELETE /api/data-recipe/seed/unstructured-block/{block_id}`.
    RecipeSeedBlockDelete = Delete "/api/data-recipe/seed/unstructured-block/{block_id}" => engine;
    /// `DELETE /api/data-recipe/seed/unstructured-file/{block_id}/{file_id}`.
    RecipeSeedFileDelete =
        Delete "/api/data-recipe/seed/unstructured-file/{block_id}/{file_id}" => engine;
    /// `POST /api/data-recipe/seed/upload-unstructured-file`: a document
    /// for a recipe, its text extracted.
    RecipeSeedUpload = Post "/api/data-recipe/seed/upload-unstructured-file" => engine;
    /// `POST /api/data-recipe/validate`: check a recipe without running it.
    RecipeValidate = Post "/api/data-recipe/validate" => engine;
    // Document search (RAG). Studio embeds on the processor.
    /// `GET /api/rag/documents`: every indexed document.
    RagDocuments = Get "/api/rag/documents" => engine;
    /// `DELETE /api/rag/documents/{document_id}`: one and its file.
    RagDocumentDelete = Delete "/api/rag/documents/{document_id}" => engine;
    /// `GET /api/rag/documents/{document_id}/file-signed`: the source file,
    /// through the link `file-url` signed; no key.
    RagDocumentFileSigned = Get "/api/rag/documents/{document_id}/file-signed" => none;
    /// `GET /api/rag/documents/{document_id}/file-url`: a ten-minute link.
    RagDocumentFileUrl = Get "/api/rag/documents/{document_id}/file-url" => engine;
    /// `POST /api/rag/extract-text`: a document's or picture's text, not
    /// indexed.
    RagExtractText = Post "/api/rag/extract-text" => engine;
    /// `GET /api/rag/jobs/{job_id}`: an indexing job.
    RagJob = Get "/api/rag/jobs/{job_id}" => engine;
    /// `POST /api/rag/jobs/{job_id}/events`: its progress, streamed.
    RagJobEvents = Post "/api/rag/jobs/{job_id}/events" => engine;
    /// `GET /api/rag/knowledge-bases`.
    RagKnowledgeBases = Get "/api/rag/knowledge-bases" => engine;
    /// `POST /api/rag/knowledge-bases`.
    RagKnowledgeBaseCreate = Post "/api/rag/knowledge-bases" => engine;
    /// `DELETE /api/rag/knowledge-bases/{kb_id}`: it and its documents.
    RagKnowledgeBaseDelete = Delete "/api/rag/knowledge-bases/{kb_id}" => engine;
    /// `PATCH /api/rag/knowledge-bases/{kb_id}`: rename or describe it.
    RagKnowledgeBaseUpdate = Patch "/api/rag/knowledge-bases/{kb_id}" => engine;
    /// `GET /api/rag/knowledge-bases/{kb_id}/documents`.
    RagKnowledgeBaseDocuments = Get "/api/rag/knowledge-bases/{kb_id}/documents" => engine;
    /// `POST /api/rag/knowledge-bases/{kb_id}/documents`: upload and index.
    RagKnowledgeBaseUpload = Post "/api/rag/knowledge-bases/{kb_id}/documents" => engine;
    /// `GET /api/rag/linked-folder-jobs/{job_id}`: a folder sync job.
    RagFolderJob = Get "/api/rag/linked-folder-jobs/{job_id}" => engine;
    /// `POST /api/rag/linked-folder-jobs/{job_id}/events`: its progress.
    RagFolderJobEvents = Post "/api/rag/linked-folder-jobs/{job_id}/events" => engine;
    /// `GET /api/rag/linked-folders`: folders linked in Unsloth's desktop
    /// app.
    RagLinkedFolders = Get "/api/rag/linked-folders" => engine;
    /// `DELETE /api/rag/linked-folders/{folder_id}`: unlink; the folder
    /// stays.
    RagLinkedFolderDelete = Delete "/api/rag/linked-folders/{folder_id}" => engine;
    /// `PATCH /api/rag/linked-folders/{folder_id}`: rename, or switch
    /// auto-sync.
    RagLinkedFolderUpdate = Patch "/api/rag/linked-folders/{folder_id}" => engine;
    /// `POST /api/rag/linked-folders/{folder_id}/rebuild`: index again from
    /// scratch.
    RagLinkedFolderRebuild = Post "/api/rag/linked-folders/{folder_id}/rebuild" => engine;
    /// `POST /api/rag/linked-folders/{folder_id}/sync`: sync now.
    RagLinkedFolderSync = Post "/api/rag/linked-folders/{folder_id}/sync" => engine;
    /// `GET /api/rag/projects/{project_id}/documents`.
    RagProjectDocuments = Get "/api/rag/projects/{project_id}/documents" => engine;
    /// `POST /api/rag/projects/{project_id}/documents`: upload and index.
    RagProjectUpload = Post "/api/rag/projects/{project_id}/documents" => engine;
    /// `GET /api/rag/reembed`: documents under an old embedder.
    RagReembedStatus = Get "/api/rag/reembed" => engine;
    /// `POST /api/rag/reembed`: index them again.
    RagReembedStart = Post "/api/rag/reembed" => engine;
    /// `POST /api/rag/reembed/cancel`.
    RagReembedCancel = Post "/api/rag/reembed/cancel" => engine;
    /// `POST /api/rag/search`: search a knowledge base, project or chat.
    RagSearch = Post "/api/rag/search" => engine;
    /// `GET /api/rag/threads/{thread_id}/documents`.
    RagThreadDocuments = Get "/api/rag/threads/{thread_id}/documents" => engine;
    /// `POST /api/rag/threads/{thread_id}/documents`: upload and index.
    RagThreadUpload = Post "/api/rag/threads/{thread_id}/documents" => engine;
    // Deep research on a saved chat message.
    /// `POST /api/chat/research-runs`: start one; it waits for its plan to
    /// be approved.
    ResearchCreate = Post "/api/chat/research-runs" => engine;
    /// `GET /api/chat/research-runs/active`: a chat's active runs.
    ResearchActive = Get "/api/chat/research-runs/active" => engine;
    /// `GET /api/chat/research-runs/{run_id}`: plan, steps, sources, report.
    ResearchRun = Get "/api/chat/research-runs/{run_id}" => engine;
    /// `POST /api/chat/research-runs/{run_id}/approve`.
    ResearchApprove = Post "/api/chat/research-runs/{run_id}/approve" => engine;
    /// `POST /api/chat/research-runs/{run_id}/cancel`.
    ResearchCancel = Post "/api/chat/research-runs/{run_id}/cancel" => engine;
    /// `POST /api/chat/research-runs/{run_id}/events`: progress, streamed.
    ResearchEvents = Post "/api/chat/research-runs/{run_id}/events" => engine;
    /// `PUT /api/chat/research-runs/{run_id}/plan`: edit the plan before
    /// approval.
    ResearchPlan = Put "/api/chat/research-runs/{run_id}/plan" => engine;
    /// `POST /api/chat/research-runs/{run_id}/retry`.
    ResearchRetry = Post "/api/chat/research-runs/{run_id}/retry" => engine;
    // Saved chats and projects. `DELETE /api/chat` is never built: it
    // deletes every saved chat whatever ids are sent.
    /// `POST /api/chat-export/pdf`: chat HTML as a PDF.
    ChatPdf = Post "/api/chat-export/pdf" => engine;
    /// `GET /api/chat/agents-md`: the AGENTS.md text that applies.
    ChatAgentsMd = Get "/api/chat/agents-md" => engine;
    /// `POST /api/chat/attachment-originals`: store a file, get its hash.
    ChatAttachmentOriginal = Post "/api/chat/attachment-originals" => engine;
    /// `GET /api/chat/attachments`: a page of attached files.
    ChatAttachments = Get "/api/chat/attachments" => engine;
    /// `DELETE /api/chat/attachments/{message_id}/{attachment_id}`.
    ChatAttachmentDelete = Delete "/api/chat/attachments/{message_id}/{attachment_id}" => engine;
    /// `GET /api/chat/attachments/{message_id}/{attachment_id}/file`.
    ChatAttachmentFile = Get "/api/chat/attachments/{message_id}/{attachment_id}/file" => engine;
    /// `GET /api/chat/count`.
    ChatCount = Get "/api/chat/count" => engine;
    /// `GET /api/chat/export`: projects, chats and messages as one backup.
    ChatExport = Get "/api/chat/export" => engine;
    /// `GET /api/chat/import-ledger`.
    ChatImportLedger = Get "/api/chat/import-ledger" => engine;
    /// `POST /api/chat/import-ledger`.
    ChatImportLedgerRecord = Post "/api/chat/import-ledger" => engine;
    /// `GET /api/chat/memory-context`: the memory facts a chat would send.
    ChatMemoryContext = Get "/api/chat/memory-context" => engine;
    /// `POST /api/chat/messages:batch`: messages of many chats.
    ChatMessagesBatch = Post "/api/chat/messages:batch" => engine;
    /// `POST /api/chat/messages:counts`: their counts.
    ChatMessageCounts = Post "/api/chat/messages:counts" => engine;
    /// `GET /api/chat/pins`.
    ChatPins = Get "/api/chat/pins" => engine;
    /// `POST /api/chat/pins/migrate`.
    ChatPinsMigrate = Post "/api/chat/pins/migrate" => engine;
    /// `GET /api/chat/project-folder-access`: always false for a key.
    ChatProjectFolderAccess = Get "/api/chat/project-folder-access" => engine;
    /// `GET /api/chat/projects`.
    ChatProjects = Get "/api/chat/projects" => engine;
    /// `POST /api/chat/projects`: create or update one.
    ChatProjectSave = Post "/api/chat/projects" => engine;
    /// `DELETE /api/chat/projects/{project_id}`: it and its chats.
    ChatProjectDelete = Delete "/api/chat/projects/{project_id}" => engine;
    /// `GET /api/chat/projects/{project_id}`.
    ChatProject = Get "/api/chat/projects/{project_id}" => engine;
    /// `PATCH /api/chat/projects/{project_id}`.
    ChatProjectUpdate = Patch "/api/chat/projects/{project_id}" => engine;
    /// `GET /api/chat/projects/{project_id}/changes`: changed git files.
    ChatProjectChanges = Get "/api/chat/projects/{project_id}/changes" => engine;
    /// `GET /api/chat/projects/{project_id}/files`: one folder level.
    ChatProjectFiles = Get "/api/chat/projects/{project_id}/files" => engine;
    /// `GET /api/chat/projects/{project_id}/files/search`.
    ChatProjectFileSearch = Get "/api/chat/projects/{project_id}/files/search" => engine;
    /// `DELETE /api/chat/projects/{project_id}/working-folder`: unlink it;
    /// the folder stays.
    ChatProjectFolderUnlink = Delete "/api/chat/projects/{project_id}/working-folder" => engine;
    /// `GET /api/chat/revision`: change counters, for cheap polling.
    ChatRevision = Get "/api/chat/revision" => engine;
    /// `GET /api/chat/settings`.
    ChatSettings = Get "/api/chat/settings" => engine;
    /// `PUT /api/chat/settings`: merge changes.
    ChatSettingsSave = Put "/api/chat/settings" => engine;
    /// `POST /api/chat/settings/compare-and-set`: merge only if unchanged.
    ChatSettingsCompareAndSet = Post "/api/chat/settings/compare-and-set" => engine;
    /// `GET /api/chat/sidebar-sections`.
    ChatSidebarSections = Get "/api/chat/sidebar-sections" => engine;
    /// `POST /api/chat/sidebar-sections`: merge an edit.
    ChatSidebarSectionsSave = Post "/api/chat/sidebar-sections" => engine;
    /// `POST /api/chat/sidebar/rows`: a page of the chat list.
    ChatSidebarRows = Post "/api/chat/sidebar/rows" => engine;
    /// `GET /api/chat/sidebar/thread-rows`.
    ChatSidebarThreadRows = Get "/api/chat/sidebar/thread-rows" => engine;
    /// `DELETE /api/chat/threads`: the chats listed, and only those.
    ChatThreadsDelete = Delete "/api/chat/threads" => engine;
    /// `GET /api/chat/threads`: saved chats.
    ChatThreads = Get "/api/chat/threads" => engine;
    /// `POST /api/chat/threads`: create or replace a chat's record.
    ChatThreadSave = Post "/api/chat/threads" => engine;
    /// `GET /api/chat/threads/{thread_id}`.
    ChatThread = Get "/api/chat/threads/{thread_id}" => engine;
    /// `PATCH /api/chat/threads/{thread_id}`.
    ChatThreadUpdate = Patch "/api/chat/threads/{thread_id}" => engine;
    /// `POST /api/chat/threads/{thread_id}/fork`.
    ChatThreadFork = Post "/api/chat/threads/{thread_id}/fork" => engine;
    /// `GET /api/chat/threads/{thread_id}/forks`.
    ChatThreadForks = Get "/api/chat/threads/{thread_id}/forks" => engine;
    /// `GET /api/chat/threads/{thread_id}/messages`.
    ChatMessages = Get "/api/chat/threads/{thread_id}/messages" => engine;
    /// `PUT /api/chat/threads/{thread_id}/messages`: save many.
    ChatMessagesSave = Put "/api/chat/threads/{thread_id}/messages" => engine;
    /// `GET /api/chat/threads/{thread_id}/messages/{message_id}`.
    ChatMessage = Get "/api/chat/threads/{thread_id}/messages/{message_id}" => engine;
    /// `PUT /api/chat/threads/{thread_id}/messages/{message_id}`.
    ChatMessageSave = Put "/api/chat/threads/{thread_id}/messages/{message_id}" => engine;
    /// `GET /api/chat/threads/{thread_id}/messages/{message_id}/forks`.
    ChatMessageForks = Get "/api/chat/threads/{thread_id}/messages/{message_id}/forks" => engine;
    /// `POST /api/chat/threads/{thread_id}/rewind`: undo a chat's tool file
    /// changes.
    ChatThreadRewind = Post "/api/chat/threads/{thread_id}/rewind" => engine;
    // The Library: every file Studio holds.
    /// `GET /api/library`.
    Library = Get "/api/library" => engine;
    /// `GET /api/library/favorites`.
    LibraryFavorites = Get "/api/library/favorites" => engine;
    /// `POST /api/library/folders`.
    LibraryFolderCreate = Post "/api/library/folders" => engine;
    /// `DELETE /api/library/folders/{folder_id}`.
    LibraryFolderDelete = Delete "/api/library/folders/{folder_id}" => engine;
    /// `PATCH /api/library/folders/{folder_id}`.
    LibraryFolderUpdate = Patch "/api/library/folders/{folder_id}" => engine;
    /// `PATCH /api/library/items`: rename, favourite or move an item.
    LibraryItemUpdate = Patch "/api/library/items" => engine;
    /// `POST /api/library/items/delete`: delete an item's file.
    LibraryItemDelete = Post "/api/library/items/delete" => engine;
    /// `GET /api/library/items/download`.
    LibraryItemDownload = Get "/api/library/items/download" => engine;
    /// `HEAD /api/library/items/download`: its size and name.
    LibraryItemDownloadHead = Head "/api/library/items/download" => engine;
    /// `POST /api/library/items/opened`.
    LibraryItemOpened = Post "/api/library/items/opened" => engine;
    /// `POST /api/library/items/project`: copy into a project's folder.
    LibraryItemToProject = Post "/api/library/items/project" => engine;
    /// `POST /api/library/items/reveal`: open the file manager on Studio's
    /// own computer.
    LibraryItemReveal = Post "/api/library/items/reveal" => engine;
    /// `GET /api/library/items/stream`: play audio or video through the
    /// link `stream-url` signed; no key.
    LibraryItemStream = Get "/api/library/items/stream" => none;
    /// `HEAD /api/library/items/stream`.
    LibraryItemStreamHead = Head "/api/library/items/stream" => none;
    /// `GET /api/library/items/stream-url`: a six-hour link.
    LibraryItemStreamUrl = Get "/api/library/items/stream-url" => engine;
    /// `GET /api/library/items/thumbnail`: a WebP picture.
    LibraryItemThumbnail = Get "/api/library/items/thumbnail" => engine;
    /// `GET /api/library/locations`.
    LibraryLocations = Get "/api/library/locations" => engine;
    /// `POST /api/library/locations/move`: move one kind of file, files
    /// and all.
    LibraryLocationMove = Post "/api/library/locations/move" => engine;
    /// `POST /api/library/locations/reveal`: open a storage folder on
    /// Studio's own computer.
    LibraryLocationReveal = Post "/api/library/locations/reveal" => engine;
    /// `POST /api/library/uploads`.
    LibraryUpload = Post "/api/library/uploads" => engine;
    /// `GET /api/library/uploads/{upload_id}/file`.
    LibraryUploadFile = Get "/api/library/uploads/{upload_id}/file" => engine;
    /// `PUT /api/library/uploads/{upload_id}/text`: save a note's text.
    LibraryUploadText = Put "/api/library/uploads/{upload_id}/text" => engine;
    // Saved prompts and agent skills.
    /// `GET /api/prompts/entries`.
    PromptEntries = Get "/api/prompts/entries" => engine;
    /// `POST /api/prompts/entries/bulk`.
    PromptEntriesBulk = Post "/api/prompts/entries/bulk" => engine;
    /// `DELETE /api/prompts/entries/{entry_id}`.
    PromptEntryDelete = Delete "/api/prompts/entries/{entry_id}" => engine;
    /// `PUT /api/prompts/entries/{entry_id}`.
    PromptEntrySave = Put "/api/prompts/entries/{entry_id}" => engine;
    /// `GET /api/prompts/lists`.
    PromptLists = Get "/api/prompts/lists" => engine;
    /// `POST /api/prompts/lists/bulk`.
    PromptListsBulk = Post "/api/prompts/lists/bulk" => engine;
    /// `DELETE /api/prompts/lists/{list_id}`.
    PromptListDelete = Delete "/api/prompts/lists/{list_id}" => engine;
    /// `PUT /api/prompts/lists/{list_id}`.
    PromptListSave = Put "/api/prompts/lists/{list_id}" => engine;
    /// `GET /api/skills`.
    Skills = Get "/api/skills" => engine;
    /// `POST /api/skills`: create one.
    SkillCreate = Post "/api/skills" => engine;
    /// `PUT /api/skills`: turn every skill on or off.
    SkillsEnableAll = Put "/api/skills" => engine;
    /// `POST /api/skills/import`: from a zip.
    SkillImport = Post "/api/skills/import" => engine;
    /// `DELETE /api/skills/{name}`.
    SkillDelete = Delete "/api/skills/{name}" => engine;
    /// `GET /api/skills/{name}`: with its instructions.
    Skill = Get "/api/skills/{name}" => engine;
    /// `PUT /api/skills/{name}`.
    SkillUpdate = Put "/api/skills/{name}" => engine;
    /// `PUT /api/skills/{name}/enabled`.
    SkillEnabled = Put "/api/skills/{name}/enabled" => engine;
    /// `GET /api/skills/{name}/export`: as a zip.
    SkillExport = Get "/api/skills/{name}/export" => engine;
    // Media (the sixth coverage PR). Every media route goes with the user's
    // full key; only the links Studio signs for one clip, picture or video
    // take none. Speech to text first: the one trading use, dictated
    // journal notes.
    /// `GET /api/inference/audio/stt/status`: each speech-to-text engine,
    /// its loaded model, downloads and progress.
    SttStatus = Get "/api/inference/audio/stt/status" => engine;
    /// `GET /api/inference/audio/stt/capabilities`: timestamps, speakers
    /// and where a model runs.
    SttCapabilities = Get "/api/inference/audio/stt/capabilities" => engine;
    /// `POST /api/inference/audio/stt/download`: in the background.
    SttDownload = Post "/api/inference/audio/stt/download" => engine;
    /// `POST /api/inference/audio/stt/download/cancel`.
    SttDownloadCancel = Post "/api/inference/audio/stt/download/cancel" => engine;
    /// `POST /api/inference/audio/stt/load`.
    SttLoad = Post "/api/inference/audio/stt/load" => engine;
    /// `POST /api/inference/audio/stt/unload`.
    SttUnload = Post "/api/inference/audio/stt/unload" => engine;
    /// `POST /api/inference/audio/stt/validate`: is a Hub repo Whisper.
    SttValidate = Post "/api/inference/audio/stt/validate" => engine;
    /// `POST /api/inference/audio/transcribe`: base64 audio as JSON.
    Transcribe = Post "/api/inference/audio/transcribe" => engine;
    /// `POST /api/inference/audio/transcribe/raw`: the audio's own bytes,
    /// whole or as JSON lines.
    TranscribeRaw = Post "/api/inference/audio/transcribe/raw" => engine;
    /// `POST /api/inference/audio/transcribe/source`: stored audio by id,
    /// as JSON lines, saved as a transcript.
    TranscribeSource = Post "/api/inference/audio/transcribe/source" => engine;
    /// `POST /api/inference/audio/transcriptions`: OpenAI's form.
    Transcriptions = Post "/api/inference/audio/transcriptions" => engine;
    /// `POST /api/inference/audio/translations`: speech to English text.
    Translations = Post "/api/inference/audio/translations" => engine;
    /// `GET /api/inference/audio/transcripts`.
    Transcripts = Get "/api/inference/audio/transcripts" => engine;
    /// `DELETE /api/inference/audio/transcripts`: every one not archived.
    TranscriptsClear = Delete "/api/inference/audio/transcripts" => engine;
    /// `GET /api/inference/audio/transcripts/{transcript_id}`.
    Transcript = Get "/api/inference/audio/transcripts/{transcript_id}" => engine;
    /// `PATCH /api/inference/audio/transcripts/{transcript_id}`.
    TranscriptUpdate = Patch "/api/inference/audio/transcripts/{transcript_id}" => engine;
    /// `DELETE /api/inference/audio/transcripts/{transcript_id}`.
    TranscriptDelete = Delete "/api/inference/audio/transcripts/{transcript_id}" => engine;
    // Audio clips, uploads, voices and runs.
    /// `GET /api/inference/audio/gallery`.
    AudioGallery = Get "/api/inference/audio/gallery" => engine;
    /// `DELETE /api/inference/audio/gallery`: every clip not archived.
    AudioGalleryClear = Delete "/api/inference/audio/gallery" => engine;
    /// `DELETE /api/inference/audio/gallery/group/{group_id}`.
    AudioGroupDelete = Delete "/api/inference/audio/gallery/group/{group_id}" => engine;
    /// `DELETE /api/inference/audio/gallery/{audio_id}`.
    AudioClipDelete = Delete "/api/inference/audio/gallery/{audio_id}" => engine;
    /// `PATCH /api/inference/audio/gallery/{audio_id}`: pin or archive.
    AudioClipUpdate = Patch "/api/inference/audio/gallery/{audio_id}" => engine;
    /// `GET /api/inference/audio/gallery/{audio_id}/file`: WAV.
    AudioClipFile = Get "/api/inference/audio/gallery/{audio_id}/file" => engine;
    /// `GET /api/inference/audio/gallery/{audio_id}/file-signed`: through
    /// the link `signed-url` made; no key.
    AudioClipFileSigned = Get "/api/inference/audio/gallery/{audio_id}/file-signed" => none;
    /// `POST /api/inference/audio/gallery/{audio_id}/move`.
    AudioClipMove = Post "/api/inference/audio/gallery/{audio_id}/move" => engine;
    /// `POST /api/inference/audio/gallery/{audio_id}/project`.
    AudioClipToProject = Post "/api/inference/audio/gallery/{audio_id}/project" => engine;
    /// `GET /api/inference/audio/gallery/{audio_id}/signed-url`.
    AudioClipSignedUrl = Get "/api/inference/audio/gallery/{audio_id}/signed-url" => engine;
    /// `GET /api/inference/audio/gallery/{audio_id}/source/file`.
    AudioClipSourceFile = Get "/api/inference/audio/gallery/{audio_id}/source/file" => engine;
    /// `POST /api/inference/audio/generate`: speak a chat's last message.
    AudioGenerate = Post "/api/inference/audio/generate" => engine;
    /// `POST /api/inference/audio/inputs`: raw audio, kept as WAV.
    AudioInputUpload = Post "/api/inference/audio/inputs" => engine;
    /// `DELETE /api/inference/audio/inputs/{input_id}`.
    AudioInputDelete = Delete "/api/inference/audio/inputs/{input_id}" => engine;
    /// `GET /api/inference/audio/inputs/{input_id}/file`.
    AudioInputFile = Get "/api/inference/audio/inputs/{input_id}/file" => engine;
    /// `POST /api/inference/audio/inputs/{input_id}/transcribe`: nothing
    /// saved.
    AudioInputTranscribe = Post "/api/inference/audio/inputs/{input_id}/transcribe" => engine;
    /// `POST /api/inference/audio/run`: speak, clone, edit, convert, music
    /// or separate.
    AudioRun = Post "/api/inference/audio/run" => engine;
    /// `POST /api/inference/audio/speech`: OpenAI's text to speech.
    AudioSpeech = Post "/api/inference/audio/speech" => engine;
    /// `POST /api/inference/audio/analyze`: loudness, peaks, clipping.
    AudioAnalyze = Post "/api/inference/audio/analyze" => engine;
    /// `POST /api/inference/audio/cancel`: a run by its `cancel_id`.
    AudioCancel = Post "/api/inference/audio/cancel" => engine;
    /// `GET /api/inference/audio/catalog`: audio.cpp models.
    AudioCatalog = Get "/api/inference/audio/catalog" => engine;
    /// `POST /api/inference/audio/download-plan`.
    AudioDownloadPlan = Post "/api/inference/audio/download-plan" => engine;
    /// `GET /api/inference/audio/voices`.
    AudioVoices = Get "/api/inference/audio/voices" => engine;
    /// `POST /api/inference/audio/voices`.
    AudioVoiceCreate = Post "/api/inference/audio/voices" => engine;
    /// `DELETE /api/inference/audio/voices/{voice_id}`.
    AudioVoiceDelete = Delete "/api/inference/audio/voices/{voice_id}" => engine;
    /// `PATCH /api/inference/audio/voices/{voice_id}`.
    AudioVoiceUpdate = Patch "/api/inference/audio/voices/{voice_id}" => engine;
    /// `GET /api/inference/audio/voices/{voice_id}/file`.
    AudioVoiceFile = Get "/api/inference/audio/voices/{voice_id}/file" => engine;
    /// `GET /api/whisper/update-status`.
    WhisperUpdateStatus = Get "/api/whisper/update-status" => engine;
    /// `POST /api/youtube/transcript`: a video's captions, fetched by
    /// Studio.
    YoutubeTranscript = Post "/api/youtube/transcript" => engine;
    // Images.
    /// `POST /api/inference/images/batching/race`: the owner only.
    ImageBatchRace = Post "/api/inference/images/batching/race" => engine;
    /// `POST /api/inference/images/download-plan`.
    ImageDownloadPlan = Post "/api/inference/images/download-plan" => engine;
    /// `GET /api/inference/images/gallery`.
    ImageGallery = Get "/api/inference/images/gallery" => engine;
    /// `DELETE /api/inference/images/gallery`: every image not archived.
    ImageGalleryClear = Delete "/api/inference/images/gallery" => engine;
    /// `DELETE /api/inference/images/gallery/{image_id}`.
    ImageDelete = Delete "/api/inference/images/gallery/{image_id}" => engine;
    /// `PATCH /api/inference/images/gallery/{image_id}`: pin or archive.
    ImageUpdate = Patch "/api/inference/images/gallery/{image_id}" => engine;
    /// `GET /api/inference/images/gallery/{image_id}/file`: PNG, or a WebP
    /// thumbnail.
    ImageFile = Get "/api/inference/images/gallery/{image_id}/file" => engine;
    /// `GET /api/inference/images/gallery/{image_id}/file-signed`: no key.
    ImageFileSigned = Get "/api/inference/images/gallery/{image_id}/file-signed" => none;
    /// `POST /api/inference/images/gallery/{image_id}/move`.
    ImageMove = Post "/api/inference/images/gallery/{image_id}/move" => engine;
    /// `POST /api/inference/images/gallery/{image_id}/project`.
    ImageToProject = Post "/api/inference/images/gallery/{image_id}/project" => engine;
    /// `GET /api/inference/images/gallery/{image_id}/signed-url`.
    ImageSignedUrl = Get "/api/inference/images/gallery/{image_id}/signed-url" => engine;
    /// `POST /api/inference/images/generate`.
    ImageGenerate = Post "/api/inference/images/generate" => engine;
    /// `GET /api/inference/images/generate-progress`.
    ImageGenerateProgress = Get "/api/inference/images/generate-progress" => engine;
    /// `POST /api/inference/images/generate/cancel`.
    ImageGenerateCancel = Post "/api/inference/images/generate/cancel" => engine;
    /// `POST /api/inference/images/generations`: OpenAI's form.
    ImageGenerations = Post "/api/inference/images/generations" => engine;
    /// `GET /api/inference/images/info`: memory per model family.
    ImageInfo = Get "/api/inference/images/info" => engine;
    /// `POST /api/inference/images/load`.
    ImageLoad = Post "/api/inference/images/load" => engine;
    /// `GET /api/inference/images/load-progress`.
    ImageLoadProgress = Get "/api/inference/images/load-progress" => engine;
    /// `POST /api/inference/images/prompt-upsampler/cancel`: the owner only.
    PromptEnhancerCancel = Post "/api/inference/images/prompt-upsampler/cancel" => engine;
    /// `POST /api/inference/images/prompt-upsampler/download`: the owner
    /// only.
    PromptEnhancerDownload = Post "/api/inference/images/prompt-upsampler/download" => engine;
    /// `POST /api/inference/images/prompt-upsampler/preview`.
    PromptEnhancerPreview = Post "/api/inference/images/prompt-upsampler/preview" => engine;
    /// `POST /api/inference/images/prompt-upsampler/release`.
    PromptEnhancerRelease = Post "/api/inference/images/prompt-upsampler/release" => engine;
    /// `GET /api/inference/images/prompt-upsampler/status`.
    PromptEnhancerStatus = Get "/api/inference/images/prompt-upsampler/status" => engine;
    /// `POST /api/inference/images/prompt-upsampler/warm`.
    PromptEnhancerWarm = Post "/api/inference/images/prompt-upsampler/warm" => engine;
    /// `DELETE /api/inference/images/queue`.
    ImageQueueClear = Delete "/api/inference/images/queue" => engine;
    /// `GET /api/inference/images/queue`.
    ImageQueue = Get "/api/inference/images/queue" => engine;
    /// `POST /api/inference/images/queue`.
    ImageEnqueue = Post "/api/inference/images/queue" => engine;
    /// `POST /api/inference/images/queue/{job_id}/cancel`.
    ImageQueueCancel = Post "/api/inference/images/queue/{job_id}/cancel" => engine;
    /// `POST /api/inference/images/queue/{job_id}/move`.
    ImageQueueMove = Post "/api/inference/images/queue/{job_id}/move" => engine;
    /// `POST /api/inference/images/segment`: a mask of what a prompt names.
    ImageSegment = Post "/api/inference/images/segment" => engine;
    /// `POST /api/inference/images/segment/cancel`: the owner only.
    SegmenterCancel = Post "/api/inference/images/segment/cancel" => engine;
    /// `POST /api/inference/images/segment/download`: the owner only.
    SegmenterDownload = Post "/api/inference/images/segment/download" => engine;
    /// `POST /api/inference/images/segment/release`.
    SegmenterRelease = Post "/api/inference/images/segment/release" => engine;
    /// `GET /api/inference/images/segment/status`.
    SegmenterStatus = Get "/api/inference/images/segment/status" => engine;
    /// `GET /api/inference/images/status`.
    ImageStatus = Get "/api/inference/images/status" => engine;
    /// `POST /api/inference/images/unload`.
    ImageUnload = Post "/api/inference/images/unload" => engine;
    /// `POST /api/inference/search-images/lookup`: pictures from the web.
    SearchImages = Post "/api/inference/search-images/lookup" => engine;
    /// `GET /api/inference/search-images/{image_id}`: a thumbnail.
    SearchImage = Get "/api/inference/search-images/{image_id}" => engine;
    /// `GET /api/models/diffusion-controlnets`.
    DiffusionControlnets = Get "/api/models/diffusion-controlnets" => engine;
    /// `GET /api/models/diffusion-embeddings`.
    DiffusionEmbeddings = Get "/api/models/diffusion-embeddings" => engine;
    /// `GET /api/models/diffusion-loras`.
    DiffusionLoras = Get "/api/models/diffusion-loras" => engine;
    /// `GET /api/settings/chat-background/image`.
    ChatBackgroundImage = Get "/api/settings/chat-background/image" => engine;
    /// `PUT /api/settings/chat-background/image`: raw bytes.
    ChatBackgroundImageSave = Put "/api/settings/chat-background/image" => engine;
    /// `GET /api/settings/chat-image-swap`: the owner only.
    ChatImageSwap = Get "/api/settings/chat-image-swap" => engine;
    /// `PUT /api/settings/chat-image-swap`: the owner only.
    ChatImageSwapSave = Put "/api/settings/chat-image-swap" => engine;
    /// `DELETE /api/settings/diffusion-accelerator-fallback`: the owner
    /// only.
    AcceleratorFallbackClear = Delete "/api/settings/diffusion-accelerator-fallback" => engine;
    /// `GET /api/settings/diffusion-accelerator-fallback`: the owner only.
    AcceleratorFallback = Get "/api/settings/diffusion-accelerator-fallback" => engine;
    /// `GET /api/settings/generation-presets/image`.
    ImagePresets = Get "/api/settings/generation-presets/image" => engine;
    /// `PUT /api/settings/generation-presets/image`.
    ImagePresetsSave = Put "/api/settings/generation-presets/image" => engine;
    /// `PUT /api/settings/generation-presets/image/custom`.
    ImagePresetSave = Put "/api/settings/generation-presets/image/custom" => engine;
    // Image and video LoRA training.
    /// `POST /api/train/diffusion/dataset`: images, clips and captions.
    DiffusionDatasetUpload = Post "/api/train/diffusion/dataset" => engine;
    /// `GET /api/train/diffusion/dataset-examples`.
    DiffusionDatasetExamples = Get "/api/train/diffusion/dataset-examples" => engine;
    /// `POST /api/train/diffusion/dataset/import-example`.
    DiffusionDatasetImport = Post "/api/train/diffusion/dataset/import-example" => engine;
    /// `PUT /api/train/diffusion/dataset/{name}/caption/{filename}`.
    DiffusionCaption = Put "/api/train/diffusion/dataset/{name}/caption/{filename}" => engine;
    /// `DELETE /api/train/diffusion/dataset/{name}/image/{filename}`.
    DiffusionImageDelete = Delete "/api/train/diffusion/dataset/{name}/image/{filename}" => engine;
    /// `GET /api/train/diffusion/dataset/{name}/image/{filename}`.
    DiffusionImage = Get "/api/train/diffusion/dataset/{name}/image/{filename}" => engine;
    /// `GET /api/train/diffusion/dataset/{name}/images`.
    DiffusionImages = Get "/api/train/diffusion/dataset/{name}/images" => engine;
    /// `GET /api/train/diffusion/info`.
    DiffusionTrainInfo = Get "/api/train/diffusion/info" => engine;
    /// `GET /api/train/diffusion/runs`.
    DiffusionRuns = Get "/api/train/diffusion/runs" => engine;
    /// `GET /api/train/diffusion/runs/{job_id}`.
    DiffusionRun = Get "/api/train/diffusion/runs/{job_id}" => engine;
    /// `GET /api/train/diffusion/runs/{job_id}/sample`.
    DiffusionRunSample = Get "/api/train/diffusion/runs/{job_id}/sample" => engine;
    /// `POST /api/train/diffusion/start`.
    DiffusionTrainStart = Post "/api/train/diffusion/start" => engine;
    /// `GET /api/train/diffusion/status`.
    DiffusionTrainStatus = Get "/api/train/diffusion/status" => engine;
    /// `POST /api/train/diffusion/stop`.
    DiffusionTrainStop = Post "/api/train/diffusion/stop" => engine;
    /// `POST /api/export/export/diffusion-lora`.
    ExportDiffusionLora = Post "/api/export/export/diffusion-lora" => engine;
    // Video.
    /// `POST /api/inference/video/download-plan`.
    VideoDownloadPlan = Post "/api/inference/video/download-plan" => engine;
    /// `POST /api/inference/video/fused-guidance/race`: the owner only.
    VideoGuidanceRace = Post "/api/inference/video/fused-guidance/race" => engine;
    /// `GET /api/inference/video/gallery`.
    VideoGallery = Get "/api/inference/video/gallery" => engine;
    /// `DELETE /api/inference/video/gallery`: every video not archived.
    VideoGalleryClear = Delete "/api/inference/video/gallery" => engine;
    /// `DELETE /api/inference/video/gallery/{video_id}`.
    VideoDelete = Delete "/api/inference/video/gallery/{video_id}" => engine;
    /// `PATCH /api/inference/video/gallery/{video_id}`: pin or archive.
    VideoUpdate = Patch "/api/inference/video/gallery/{video_id}" => engine;
    /// `POST /api/inference/video/gallery/{video_id}/audio-input`.
    VideoAudioInput = Post "/api/inference/video/gallery/{video_id}/audio-input" => engine;
    /// `GET /api/inference/video/gallery/{video_id}/export`: WebM or GIF.
    VideoExport = Get "/api/inference/video/gallery/{video_id}/export" => engine;
    /// `GET /api/inference/video/gallery/{video_id}/file`: MP4.
    VideoFile = Get "/api/inference/video/gallery/{video_id}/file" => engine;
    /// `GET /api/inference/video/gallery/{video_id}/file-signed`: no key.
    VideoFileSigned = Get "/api/inference/video/gallery/{video_id}/file-signed" => none;
    /// `GET /api/inference/video/gallery/{video_id}/frame`: PNG.
    VideoFrame = Get "/api/inference/video/gallery/{video_id}/frame" => engine;
    /// `POST /api/inference/video/gallery/{video_id}/move`.
    VideoMove = Post "/api/inference/video/gallery/{video_id}/move" => engine;
    /// `POST /api/inference/video/gallery/{video_id}/project`.
    VideoToProject = Post "/api/inference/video/gallery/{video_id}/project" => engine;
    /// `GET /api/inference/video/gallery/{video_id}/signed-url`.
    VideoSignedUrl = Get "/api/inference/video/gallery/{video_id}/signed-url" => engine;
    /// `POST /api/inference/video/generate`: returns at once.
    VideoGenerate = Post "/api/inference/video/generate" => engine;
    /// `GET /api/inference/video/generate-progress`.
    VideoGenerateProgress = Get "/api/inference/video/generate-progress" => engine;
    /// `POST /api/inference/video/generate/cancel`.
    VideoGenerateCancel = Post "/api/inference/video/generate/cancel" => engine;
    /// `POST /api/inference/video/load`.
    VideoLoad = Post "/api/inference/video/load" => engine;
    /// `GET /api/inference/video/load-progress`.
    VideoLoadProgress = Get "/api/inference/video/load-progress" => engine;
    /// `GET /api/inference/video/queue`.
    VideoQueue = Get "/api/inference/video/queue" => engine;
    /// `POST /api/inference/video/restyle`: a clip or frames, as a form.
    Restyle = Post "/api/inference/video/restyle" => engine;
    /// `POST /api/inference/video/restyle/cancel`.
    RestyleCancel = Post "/api/inference/video/restyle/cancel" => engine;
    /// `POST /api/inference/video/restyle/preview`.
    RestylePreview = Post "/api/inference/video/restyle/preview" => engine;
    /// `GET /api/inference/video/restyle/progress`.
    RestyleProgress = Get "/api/inference/video/restyle/progress" => engine;
    /// `GET /api/inference/video/restyle/status`.
    RestyleStatus = Get "/api/inference/video/restyle/status" => engine;
    /// `POST /api/inference/video/restyle/unload`.
    RestyleUnload = Post "/api/inference/video/restyle/unload" => engine;
    /// `GET /api/inference/video/restyle/{job_id}/{kind}.mp4`.
    RestyleMedia = Get "/api/inference/video/restyle/{job_id}/{kind}.mp4" => engine;
    /// `GET /api/inference/video/status`.
    VideoStatus = Get "/api/inference/video/status" => engine;
    /// `POST /api/inference/video/unload`.
    VideoUnload = Post "/api/inference/video/unload" => engine;
    /// `GET /api/inference/videos`: OpenAI's video jobs.
    VideoJobs = Get "/api/inference/videos" => engine;
    /// `POST /api/inference/videos`.
    VideoJobCreate = Post "/api/inference/videos" => engine;
    /// `DELETE /api/inference/videos/{video_id}`.
    VideoJobDelete = Delete "/api/inference/videos/{video_id}" => engine;
    /// `GET /api/inference/videos/{video_id}`.
    VideoJob = Get "/api/inference/videos/{video_id}" => engine;
    /// `GET /api/inference/videos/{video_id}/content`.
    VideoJobContent = Get "/api/inference/videos/{video_id}/content" => engine;
    /// `GET /api/settings/generation-presets/video`.
    VideoPresets = Get "/api/settings/generation-presets/video" => engine;
    /// `PUT /api/settings/generation-presets/video`.
    VideoPresetsSave = Put "/api/settings/generation-presets/video" => engine;
    /// `PUT /api/settings/generation-presets/video/custom`.
    VideoPresetSave = Put "/api/settings/generation-presets/video/custom" => engine;
    // Everything else (the seventh coverage PR). Settings first: every one
    // goes with the user's full key.
    /// `GET /api/settings/generation-presets/training`: the image LoRA training form's presets.
    TrainingPresets = Get "/api/settings/generation-presets/training" => engine;
    /// `PUT /api/settings/generation-presets/training`.
    TrainingPresetsSave = Put "/api/settings/generation-presets/training" => engine;
    /// `PUT /api/settings/generation-presets/training/custom`.
    TrainingPresetSave = Put "/api/settings/generation-presets/training/custom" => engine;
    /// `DELETE /api/settings/generation-presets/{kind}/custom`: a named image, video or training preset.
    PresetDelete = Delete "/api/settings/generation-presets/{kind}/custom" => engine;
    /// `GET /api/settings/hugging-face-cache`.
    HfCache = Get "/api/settings/hugging-face-cache" => engine;
    /// `PUT /api/settings/hugging-face-cache`: moves the model cache.
    HfCacheMove = Put "/api/settings/hugging-face-cache" => engine;
    /// `GET /api/settings/projects-home`.
    ProjectsHome = Get "/api/settings/projects-home" => engine;
    /// `GET /api/settings/caches`.
    Caches = Get "/api/settings/caches" => engine;
    /// `GET /api/settings/llama-cpp-path`.
    LlamaCppPath = Get "/api/settings/llama-cpp-path" => engine;
    /// `GET /api/settings/multi-model`.
    MultiModel = Get "/api/settings/multi-model" => engine;
    /// `PUT /api/settings/multi-model`.
    MultiModelSet = Put "/api/settings/multi-model" => engine;
    /// `GET /api/settings/upload-limit`.
    UploadLimit = Get "/api/settings/upload-limit" => engine;
    /// `PUT /api/settings/upload-limit`.
    UploadLimitSet = Put "/api/settings/upload-limit" => engine;
    /// `GET /api/settings/first-token-timeout`.
    FirstTokenTimeout = Get "/api/settings/first-token-timeout" => engine;
    /// `PUT /api/settings/first-token-timeout`.
    FirstTokenTimeoutSet = Put "/api/settings/first-token-timeout" => engine;
    /// `GET /api/settings/tool-result-limit`.
    ToolResultLimit = Get "/api/settings/tool-result-limit" => engine;
    /// `PUT /api/settings/tool-result-limit`.
    ToolResultLimitSet = Put "/api/settings/tool-result-limit" => engine;
    /// `GET /api/settings/ml-warmup`.
    MlWarmup = Get "/api/settings/ml-warmup" => engine;
    /// `PUT /api/settings/ml-warmup`.
    MlWarmupSet = Put "/api/settings/ml-warmup" => engine;
    /// `GET /api/settings/helper-precache`.
    HelperPrecache = Get "/api/settings/helper-precache" => engine;
    /// `PUT /api/settings/helper-precache`.
    HelperPrecacheSet = Put "/api/settings/helper-precache" => engine;
    /// `GET /api/settings/developer-mode`.
    DeveloperMode = Get "/api/settings/developer-mode" => engine;
    /// `PUT /api/settings/developer-mode`.
    DeveloperModeSet = Put "/api/settings/developer-mode" => engine;
    /// `GET /api/settings/download-transport`.
    DownloadTransport = Get "/api/settings/download-transport" => engine;
    /// `PUT /api/settings/download-transport`.
    DownloadTransportSet = Put "/api/settings/download-transport" => engine;
    /// `GET /api/settings/download-speed-limit`.
    DownloadSpeedLimit = Get "/api/settings/download-speed-limit" => engine;
    /// `PUT /api/settings/download-speed-limit`.
    DownloadSpeedLimitSet = Put "/api/settings/download-speed-limit" => engine;
    /// `GET /api/settings/hub`.
    HubSettings = Get "/api/settings/hub" => engine;
    /// `POST /api/settings/xet-notice/reserve`.
    XetNoticeReserve = Post "/api/settings/xet-notice/reserve" => engine;
    /// `GET /api/settings/igpu-carveout-notice`.
    IgpuNotice = Get "/api/settings/igpu-carveout-notice" => engine;
    /// `POST /api/settings/igpu-carveout-notice/dismiss`.
    IgpuNoticeDismiss = Post "/api/settings/igpu-carveout-notice/dismiss" => engine;
    /// `DELETE /api/settings/igpu-carveout-notice/dismiss`.
    IgpuNoticeRestore = Delete "/api/settings/igpu-carveout-notice/dismiss" => engine;
    /// `GET /api/settings/chat-preferences`.
    ChatPreferences = Get "/api/settings/chat-preferences" => engine;
    /// `PUT /api/settings/chat-preferences`.
    ChatPreferencesSet = Put "/api/settings/chat-preferences" => engine;
    /// `POST /api/settings/chat-preferences/migrate`.
    ChatPreferencesMigrate = Post "/api/settings/chat-preferences/migrate" => engine;
    /// `GET /api/settings/model-memory`.
    ModelMemory = Get "/api/settings/model-memory" => engine;
    /// `PUT /api/settings/model-memory`.
    ModelMemorySet = Put "/api/settings/model-memory" => engine;
    /// `GET /api/settings/last-local-model`.
    LastLocalModel = Get "/api/settings/last-local-model" => engine;
    /// `PUT /api/settings/last-local-model`.
    LastLocalModelSet = Put "/api/settings/last-local-model" => engine;
    /// `GET /api/settings/pinned-models`.
    PinnedModels = Get "/api/settings/pinned-models" => engine;
    /// `PUT /api/settings/pinned-models`.
    PinnedModelsSet = Put "/api/settings/pinned-models" => engine;
    /// `GET /api/settings/vram-budget`.
    VramBudget = Get "/api/settings/vram-budget" => engine;
    /// `PUT /api/settings/vram-budget`.
    VramBudgetSet = Put "/api/settings/vram-budget" => engine;
    /// `GET /api/settings/coding-agents`.
    CodingAgents = Get "/api/settings/coding-agents" => engine;
    /// `GET /api/settings/openai-auto-switch`.
    AutoSwitch = Get "/api/settings/openai-auto-switch" => engine;
    /// `PUT /api/settings/openai-auto-switch`.
    AutoSwitchSet = Put "/api/settings/openai-auto-switch" => engine;
    /// `GET /api/settings/model-aliases`.
    ModelAliases = Get "/api/settings/model-aliases" => engine;
    /// `PUT /api/settings/model-aliases`.
    ModelAliasesSet = Put "/api/settings/model-aliases" => engine;
    /// `GET /api/settings/openai-auto-switch/overrides`.
    LoadOverrides = Get "/api/settings/openai-auto-switch/overrides" => engine;
    /// `PUT /api/settings/openai-auto-switch/overrides`.
    LoadOverrideSet = Put "/api/settings/openai-auto-switch/overrides" => engine;
    /// `GET /api/settings/model-sampling-defaults`.
    ModelSamplingDefaults = Get "/api/settings/model-sampling-defaults" => engine;
    /// `PUT /api/settings/model-sampling-defaults`.
    SamplingDefaultSet = Put "/api/settings/model-sampling-defaults" => engine;
    /// `GET /api/settings/embedding-model`.
    EmbeddingModel = Get "/api/settings/embedding-model" => engine;
    /// `GET /api/settings/embedding-model/resolve`.
    EmbeddingModelResolve = Get "/api/settings/embedding-model/resolve" => engine;
    /// `PUT /api/settings/embedding-model`.
    EmbeddingModelSet = Put "/api/settings/embedding-model" => engine;
    /// `POST /api/settings/embedding-model/unload`.
    EmbeddingModelUnload = Post "/api/settings/embedding-model/unload" => engine;
    /// `PUT /api/settings/embedding-model/device`.
    EmbeddingDeviceSet = Put "/api/settings/embedding-model/device" => engine;
    /// `DELETE /api/settings/embedding-model`.
    EmbeddingModelReset = Delete "/api/settings/embedding-model" => engine;
    /// `GET /api/settings/stt-device`.
    SttDevice = Get "/api/settings/stt-device" => engine;
    /// `PUT /api/settings/stt-device`.
    SttDeviceSet = Put "/api/settings/stt-device" => engine;
    /// `POST /api/settings/preview-links/rotate`.
    PreviewLinksRotate = Post "/api/settings/preview-links/rotate" => engine;
    /// `GET /api/settings/preview-sharing`.
    PreviewSharing = Get "/api/settings/preview-sharing" => engine;
    /// `PUT /api/settings/preview-sharing`.
    PreviewSharingSet = Put "/api/settings/preview-sharing" => engine;
    /// `GET /api/settings/managed-provider-urls`.
    ManagedProviderUrls = Get "/api/settings/managed-provider-urls" => engine;
    /// `GET /api/settings/current-date-prompt`.
    CurrentDatePrompt = Get "/api/settings/current-date-prompt" => engine;
    /// `PUT /api/settings/current-date-prompt`.
    CurrentDatePromptSet = Put "/api/settings/current-date-prompt" => engine;
    /// `GET /api/settings/chat-memory`.
    ChatMemory = Get "/api/settings/chat-memory" => engine;
    /// `GET /api/settings/personalization`.
    Personalization = Get "/api/settings/personalization" => engine;
    /// `PUT /api/settings/personalization`.
    PersonalizationSet = Put "/api/settings/personalization" => engine;
    /// `GET /api/settings/client-preferences`.
    ClientPreferences = Get "/api/settings/client-preferences" => engine;
    /// `PUT /api/settings/client-preferences`.
    ClientPreferencesSet = Put "/api/settings/client-preferences" => engine;
    /// `GET /api/settings/onboarding`.
    Onboarding = Get "/api/settings/onboarding" => engine;
    /// `PUT /api/settings/onboarding`.
    OnboardingSet = Put "/api/settings/onboarding" => engine;
    /// `GET /api/settings/chat-background`.
    ChatBackgroundSettings = Get "/api/settings/chat-background" => engine;
    /// `PUT /api/settings/chat-background`.
    ChatBackgroundAdjust = Put "/api/settings/chat-background" => engine;
    /// `DELETE /api/settings/chat-background`.
    ChatBackgroundClear = Delete "/api/settings/chat-background" => engine;
    /// `GET /api/settings/translate-history`.
    TranslateHistory = Get "/api/settings/translate-history" => engine;
    /// `POST /api/settings/translate-history`.
    TranslateHistoryAdd = Post "/api/settings/translate-history" => engine;
    /// `POST /api/settings/translate-history/import`.
    TranslateHistoryImport = Post "/api/settings/translate-history/import" => engine;
    /// `DELETE /api/settings/translate-history/{entry_id}`.
    TranslateHistoryDelete = Delete "/api/settings/translate-history/{entry_id}" => engine;
    /// `DELETE /api/settings/translate-history`.
    TranslateHistoryClear = Delete "/api/settings/translate-history" => engine;
    /// `GET /api/settings/sandbox`.
    SandboxStatus = Get "/api/settings/sandbox" => engine;
    /// `GET /api/settings/sandbox/prepare`.
    SandboxPrepare = Get "/api/settings/sandbox/prepare" => engine;
    /// `GET /api/settings/sandbox/setup`.
    SandboxSetup = Get "/api/settings/sandbox/setup" => engine;
    /// `GET /api/settings/learned-memory`.
    LearnedMemory = Get "/api/settings/learned-memory" => engine;
    // The MCP servers Studio's chats call: their headers are secrets.
    /// `GET /api/mcp/servers/`: the saved servers, bearer tokens in their headers.
    McpServers = Get "/api/mcp/servers/" => engine;
    /// `POST /api/mcp/servers/`.
    McpServerCreate = Post "/api/mcp/servers/" => engine;
    /// `GET /api/mcp/servers/auth-state`.
    McpAuthState = Get "/api/mcp/servers/auth-state" => engine;
    /// `GET /api/mcp/servers/builtins`.
    McpBuiltins = Get "/api/mcp/servers/builtins" => engine;
    /// `GET /api/mcp/servers/connectors`.
    McpConnectors = Get "/api/mcp/servers/connectors" => engine;
    /// `POST /api/mcp/servers/import`.
    McpImport = Post "/api/mcp/servers/import" => engine;
    /// `GET /api/mcp/servers/import/local`.
    McpLocal = Get "/api/mcp/servers/import/local" => engine;
    /// `GET /api/mcp/servers/import/local/scan`.
    McpLocalScan = Get "/api/mcp/servers/import/local/scan" => engine;
    /// `POST /api/mcp/servers/oauth/complete`.
    McpOauthComplete = Post "/api/mcp/servers/oauth/complete" => engine;
    /// `GET /api/mcp/servers/oauth/flows/{flow_id}`.
    McpOauthFlow = Get "/api/mcp/servers/oauth/flows/{flow_id}" => engine;
    /// `DELETE /api/mcp/servers/oauth/flows/{flow_id}`.
    McpOauthFlowCancel = Delete "/api/mcp/servers/oauth/flows/{flow_id}" => engine;
    /// `GET /api/mcp/servers/oauth/pending`.
    McpOauthPending = Get "/api/mcp/servers/oauth/pending" => engine;
    /// `GET /api/mcp/servers/probes/{probe_id}`.
    McpProbe = Get "/api/mcp/servers/probes/{probe_id}" => engine;
    /// `GET /api/mcp/servers/research-tools`.
    McpResearchTools = Get "/api/mcp/servers/research-tools" => engine;
    /// `POST /api/mcp/servers/test`.
    McpTest = Post "/api/mcp/servers/test" => engine;
    /// `DELETE /api/mcp/servers/{server_id}`.
    McpServerDelete = Delete "/api/mcp/servers/{server_id}" => engine;
    /// `PUT /api/mcp/servers/{server_id}`.
    McpServerUpdate = Put "/api/mcp/servers/{server_id}" => engine;
    /// `POST /api/mcp/servers/{server_id}/oauth/sign-out`.
    McpSignOut = Post "/api/mcp/servers/{server_id}/oauth/sign-out" => engine;
    /// `POST /api/mcp/servers/{server_id}/refresh`.
    McpRefresh = Post "/api/mcp/servers/{server_id}/refresh" => engine;
    /// `GET /api/mcp/servers/{server_id}/tools`.
    McpTools = Get "/api/mcp/servers/{server_id}/tools" => engine;
    /// `GET /api/mcp/servers/{server_id}/ui-resource`.
    McpUiResource = Get "/api/mcp/servers/{server_id}/ui-resource" => engine;
    /// `POST /api/mcp/servers/{server_id}/ui-tool-call`: never approved ahead.
    McpUiToolCall = Post "/api/mcp/servers/{server_id}/ui-tool-call" => engine;
    // Importing from other AI apps on Studio's computer.
    /// `GET /api/import/overview`.
    ImportOverview = Get "/api/import/overview" => engine;
    /// `PUT /api/import/settings`.
    ImportSettings = Put "/api/import/settings" => engine;
    /// `POST /api/import/unsloth`.
    ImportUnsloth = Post "/api/import/unsloth" => engine;
    /// `GET /api/import/unsloth/candidates`.
    ImportUnslothCandidates = Get "/api/import/unsloth/candidates" => engine;
    /// `POST /api/import/{source}`.
    ImportSource = Post "/api/import/{source}" => engine;
    /// `GET /api/import/{source}/projects`.
    ImportProjects = Get "/api/import/{source}/projects" => engine;
    /// `PUT /api/import/{source}/selection`.
    ImportSelection = Put "/api/import/{source}/selection" => engine;
    /// `GET /api/import/{source}/setup`.
    ImportSetup = Get "/api/import/{source}/setup" => engine;
    /// `GET /api/import/{source}/status`.
    ImportStatus = Get "/api/import/{source}/status" => engine;
    // Outside providers: read, and keyless checks only.
    /// `GET /api/providers/`.
    Providers = Get "/api/providers/" => engine;
    /// `POST /api/providers/model-capabilities`.
    ProviderCapabilities = Post "/api/providers/model-capabilities" => engine;
    /// `GET /api/providers/model-catalog`.
    ProviderCatalog = Get "/api/providers/model-catalog" => engine;
    /// `POST /api/providers/models`.
    ProviderModels = Post "/api/providers/models" => engine;
    /// `GET /api/providers/pricing`.
    ProviderPricing = Get "/api/providers/pricing" => engine;
    /// `GET /api/providers/public-key`.
    ProviderPublicKey = Get "/api/providers/public-key" => engine;
    /// `GET /api/providers/registry`.
    ProviderRegistry = Get "/api/providers/registry" => engine;
    /// `POST /api/providers/test`.
    ProviderTest = Post "/api/providers/test" => engine;
    /// `POST /api/providers/{provider_id}/served-window`.
    ProviderServedWindow = Post "/api/providers/{provider_id}/served-window" => engine;
    // Scheduled tasks (read only), usage, the sandbox check, previews.
    /// `GET /api/scheduled-tasks`.
    ScheduledTasks = Get "/api/scheduled-tasks" => engine;
    /// `GET /api/scheduled-tasks/runs`.
    ScheduledRuns = Get "/api/scheduled-tasks/runs" => engine;
    /// `GET /api/scheduled-tasks/{task_id}`.
    ScheduledTask = Get "/api/scheduled-tasks/{task_id}" => engine;
    /// `GET /api/profile/stats`.
    ProfileStats = Get "/api/profile/stats" => engine;
    /// `GET /api/profile/stats/export`.
    ProfileUsageCsv = Get "/api/profile/stats/export" => engine;
    /// `GET /api/sandbox/capability`.
    SandboxCapability = Get "/api/sandbox/capability" => engine;
    /// `GET /p`: fine-tuned runs with their preview links.
    Previews = Get "/p" => engine;
    // Characters and personas.
    /// `GET /api/characters`.
    Characters = Get "/api/characters" => engine;
    /// `POST /api/characters`.
    CharacterCreate = Post "/api/characters" => engine;
    /// `GET /api/characters/assistant-templates`.
    AssistantTemplates = Get "/api/characters/assistant-templates" => engine;
    /// `POST /api/characters/assistant-templates/{template_id}`.
    AssistantFromTemplate = Post "/api/characters/assistant-templates/{template_id}" => engine;
    /// `GET /api/characters/chat-index`.
    CharacterChatIndex = Get "/api/characters/chat-index" => engine;
    /// `POST /api/characters/chats`.
    CharacterChatCreate = Post "/api/characters/chats" => engine;
    /// `GET /api/characters/chats/{thread_id}`.
    CharacterScene = Get "/api/characters/chats/{thread_id}" => engine;
    /// `PUT /api/characters/chats/{thread_id}`.
    CharacterSceneUpdate = Put "/api/characters/chats/{thread_id}" => engine;
    /// `POST /api/characters/import`.
    CharacterImport = Post "/api/characters/import" => engine;
    /// `GET /api/characters/personas`.
    Personas = Get "/api/characters/personas" => engine;
    /// `POST /api/characters/personas`.
    PersonaCreate = Post "/api/characters/personas" => engine;
    /// `DELETE /api/characters/personas/{persona_id}`.
    PersonaDelete = Delete "/api/characters/personas/{persona_id}" => engine;
    /// `PATCH /api/characters/personas/{persona_id}`.
    PersonaUpdate = Patch "/api/characters/personas/{persona_id}" => engine;
    /// `DELETE /api/characters/personas/{persona_id}/avatar`.
    PersonaAvatarRemove = Delete "/api/characters/personas/{persona_id}/avatar" => engine;
    /// `GET /api/characters/personas/{persona_id}/avatar`.
    PersonaAvatar = Get "/api/characters/personas/{persona_id}/avatar" => engine;
    /// `PUT /api/characters/personas/{persona_id}/avatar`.
    PersonaAvatarSet = Put "/api/characters/personas/{persona_id}/avatar" => engine;
    /// `DELETE /api/characters/{character_id}`.
    CharacterDelete = Delete "/api/characters/{character_id}" => engine;
    /// `GET /api/characters/{character_id}`.
    Character = Get "/api/characters/{character_id}" => engine;
    /// `PATCH /api/characters/{character_id}`.
    CharacterUpdate = Patch "/api/characters/{character_id}" => engine;
    /// `DELETE /api/characters/{character_id}/avatar`.
    CharacterAvatarRemove = Delete "/api/characters/{character_id}/avatar" => engine;
    /// `GET /api/characters/{character_id}/avatar`.
    CharacterAvatar = Get "/api/characters/{character_id}/avatar" => engine;
    /// `PUT /api/characters/{character_id}/avatar`.
    CharacterAvatarSet = Put "/api/characters/{character_id}/avatar" => engine;
    /// `GET /api/characters/{character_id}/chats`.
    CharacterChats = Get "/api/characters/{character_id}/chats" => engine;
    /// `POST /api/characters/{character_id}/duplicate`.
    CharacterDuplicate = Post "/api/characters/{character_id}/duplicate" => engine;
    /// `GET /api/characters/{character_id}/export`.
    CharacterExport = Get "/api/characters/{character_id}/export" => engine;
    /// `POST /api/characters/{character_id}/replace`.
    CharacterReplace = Post "/api/characters/{character_id}/replace" => engine;
    // Computer use: only ever narrowed here.
    /// `DELETE /api/computer-use/allowed-apps`.
    ComputerUseDisallow = Delete "/api/computer-use/allowed-apps" => engine;
    /// `POST /api/computer-use/blocked-apps`.
    ComputerUseBlock = Post "/api/computer-use/blocked-apps" => engine;
    /// `POST /api/computer-use/revoke`.
    ComputerUseRevoke = Post "/api/computer-use/revoke" => engine;
    /// `PUT /api/computer-use/settings`: off only.
    ComputerUseSettings = Put "/api/computer-use/settings" => engine;
    /// `GET /api/computer-use/status`.
    ComputerUseStatus = Get "/api/computer-use/status" => engine;
    // The browser panel: public addresses only.
    /// `POST /api/browser/clear-cookies`.
    BrowserClearCookies = Post "/api/browser/clear-cookies" => engine;
    /// `POST /api/browser/cookie`.
    BrowserCookie = Post "/api/browser/cookie" => engine;
    /// `POST /api/browser/fetch`.
    BrowserFetch = Post "/api/browser/fetch" => engine;
    /// `POST /api/browser/request`.
    BrowserRequest = Post "/api/browser/request" => engine;
    // Studio's web app and API pages, which take no key.
    /// `GET /`: the web app, for "Open in Unsloth".
    WebApp = Get "/" => none;
    /// `GET /docs`.
    ApiDocs = Get "/docs" => none;
    /// `GET /redoc`.
    ApiReference = Get "/redoc" => none;
    /// `GET /openapi.json`: Studio's API description.
    OpenApi = Get "/openapi.json" => none;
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
                if is_secret_header(name) {
                    (*name, "(hidden)")
                } else {
                    (*name, value.as_str())
                }
            })
            .collect();
        f.debug_struct("Request")
            .field("route", &self.route)
            .field("method", &self.method)
            .field("url", &shown_url(&self.url))
            .field("headers", &headers)
            .field("body_bytes", &self.body.as_ref().map(Vec::len))
            .finish()
    }
}

/// The URL with every `token=` value in its query hidden: a link Studio
/// signed for a file opens it for anyone holding it.
fn shown_url(url: &str) -> String {
    let Some((path, query)) = url.split_once('?') else {
        return url.to_owned();
    };
    let pairs: Vec<String> = query
        .split('&')
        .map(|pair| match pair.split_once('=') {
            Some(("token", _)) => "token=(hidden)".to_owned(),
            _ => pair.to_owned(),
        })
        .collect();
    format!("{path}?{}", pairs.join("&"))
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
    /// A value for a path part or a query Studio would refuse or that would
    /// change the route: empty, longer than 4096 bytes, holding control
    /// characters, or a `.` or `..` path step.
    BadPart,
    /// A request FlintTrade never sends: Studio's own tools turned on, or a
    /// field the client keeps to itself set by the caller.
    NotSent,
    /// A training start or export Studio would refuse, with why
    /// ([`crate::api::TrainingStartRequest::refusal`]).
    BadTraining(&'static str),
    /// A data, document, chat or library request Studio would refuse, or
    /// one FlintTrade never sends, with why: a recipe without columns or
    /// asking Studio to run a local command, a file type Studio does not
    /// take, a signed link for another file.
    BadData(&'static str),
    /// A speech, image or video request Studio would refuse, or one
    /// FlintTrade never sends, with why: audio that is empty or over
    /// Studio's limit, a size Studio refuses, a saved outside connection
    /// or a credential in the body, a signed link for another file.
    BadMedia(&'static str),
    /// A settings, connection, MCP server, character, import or other
    /// request Studio would refuse, or one FlintTrade never sends, with
    /// why: a value out of Studio's range, a credential in the body, a
    /// change only Studio's window may make.
    BadSetting(&'static str),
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
    pub(crate) fn build_at(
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
        if let Some(why) = start.refusal() {
            return Err(BuildRefused::BadTraining(why));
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

    /// `GET /v1/models` with the order path's key, for the agent: which
    /// models it may ask.
    ///
    /// # Errors
    ///
    /// Never in practice: an inference-only key reaches the route.
    pub fn agent_models(&self, key: &DecisionKey) -> Result<Request, BuildRefused> {
        self.models(key.api_key())
    }

    /// `POST /v1/chat/completions` with the order path's key, for the
    /// agent's own question. The key is inference-only, so Studio loads no
    /// model for it and gives the model no tools.
    ///
    /// # Errors
    ///
    /// As [`Client::chat`].
    pub fn agent_chat(
        &self,
        key: &DecisionKey,
        chat: &ChatRequest,
    ) -> Result<Request, BuildRefused> {
        self.chat(key.api_key(), chat)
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

/// The header that carries a Hugging Face token to Studio's hub routes.
pub const HF_TOKEN_HEADER: &str = "X-Unsloth-HF-Token";

/// Headers whose values are secrets: sent, never printed.
#[must_use]
pub fn is_secret_header(name: &str) -> bool {
    [
        "Authorization",
        HF_TOKEN_HEADER,
        "X-HF-Token",
        "X-HF-Authorization",
    ]
    .iter()
    .any(|secret| name.eq_ignore_ascii_case(secret))
}

/// Path parameters that may hold `/`: a model's id or folder, a file's
/// path, a revision.
const SLASHED: [&str; 5] = ["model", "path", "lora", "filename", "revision"];

/// The longest value the client puts in a path or a query.
const PART_LIMIT: usize = 4096;

fn usable(value: &str) -> bool {
    !value.is_empty() && value.len() <= PART_LIMIT && !value.chars().any(char::is_control)
}

/// Percent-encodes `value` for one path parameter: letters, digits and
/// `-._~` stay, and `/` too where the parameter may hold one.
///
/// # Errors
///
/// [`BuildRefused::BadPart`] for an empty value, one over 4096 bytes, one
/// with control characters, or a `.` or `..` step, which would change the
/// route.
pub fn path_part(value: &str, slashes: bool) -> Result<String, BuildRefused> {
    if !usable(value) {
        return Err(BuildRefused::BadPart);
    }
    let steps: Vec<&str> = if slashes {
        value.split(['/', '\\']).collect()
    } else {
        vec![value]
    };
    if steps.iter().any(|step| matches!(*step, "." | "..")) {
        return Err(BuildRefused::BadPart);
    }
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'.' | b'_' | b'~')
            || (slashes && byte == b'/')
        {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    Ok(out)
}

/// A query string, built a pair at a time; a value Studio would refuse
/// makes the whole request [`BuildRefused::BadPart`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Query {
    pairs: Vec<String>,
    bad: bool,
}

impl Query {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// `name=value`, the value escaped; an empty value is refused.
    pub(crate) fn text(mut self, name: &str, value: &str) -> Self {
        if usable(value) {
            self.pairs
                .push(format!("{name}={}", crate::decision::query_escape(value)));
        } else {
            self.bad = true;
        }
        self
    }

    /// `name=value` when there is a value.
    pub(crate) fn opt(self, name: &str, value: Option<&str>) -> Self {
        match value {
            Some(value) => self.text(name, value),
            None => self,
        }
    }

    /// `name=true` when `on`; Studio's default (false) otherwise.
    pub(crate) fn flag(mut self, name: &str, on: bool) -> Self {
        if on {
            self.pairs.push(format!("{name}=true"));
        }
        self
    }

    /// `name=true` or `name=false` when given.
    pub(crate) fn boolean(mut self, name: &str, value: Option<bool>) -> Self {
        if let Some(value) = value {
            self.pairs.push(format!("{name}={value}"));
        }
        self
    }

    /// `name=number` when given.
    pub(crate) fn num<T: std::fmt::Display>(mut self, name: &str, value: Option<T>) -> Self {
        if let Some(value) = value {
            self.pairs.push(format!("{name}={value}"));
        }
        self
    }

    fn finish(self, path: String) -> Result<String, BuildRefused> {
        if self.bad {
            return Err(BuildRefused::BadPart);
        }
        if self.pairs.is_empty() {
            Ok(path)
        } else {
            Ok(format!("{path}?{}", self.pairs.join("&")))
        }
    }
}

/// A JSON body.
pub(crate) fn json_body<T: Serialize>(body: &T) -> Option<(Vec<u8>, String)> {
    Some((
        serde_json::to_vec(body).unwrap_or_default(),
        "application/json".to_owned(),
    ))
}

/// A chat body as JSON with `"enable_tools": false` put in, whatever the
/// caller set: Studio never runs its own web, Python or terminal tools for
/// FlintTrade.
pub(crate) fn without_tools<T: Serialize>(body: &T) -> serde_json::Value {
    let mut json = serde_json::to_value(body).unwrap_or_default();
    if let Some(fields) = json.as_object_mut() {
        fields.insert("enable_tools".to_owned(), serde_json::Value::Bool(false));
        fields.remove("enabled_tools");
        fields.remove("mcp_enabled");
        fields.remove("mcp_server_ids");
    }
    json
}

/// A one-file multipart form: the file's bytes as the field `field`, under
/// `file_name` with only letters, digits, `.`, `_` and `-` kept.
pub(crate) fn file_form(field: &str, file_name: &str, bytes: &[u8]) -> (Vec<u8>, String) {
    let last = file_name.rsplit(['/', '\\']).next().unwrap_or_default();
    let name: String = last
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let boundary = (0_u32..)
        .map(|n| format!("flinttrade-file-{n:08x}"))
        .find(|boundary| {
            !bytes
                .windows(boundary.len())
                .any(|window| window == boundary.as_bytes())
        })
        .unwrap_or_default();
    let mut body = Vec::with_capacity(bytes.len() + 256);
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!("Content-Disposition: form-data; name=\"{field}\"; filename=\"{name}\"\r\n")
            .as_bytes(),
    );
    body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (body, format!("multipart/form-data; boundary={boundary}"))
}

impl Client {
    /// Builds a request to `route` with its path parameters put in, a query
    /// and a body.
    pub(crate) fn call(
        &self,
        route: Route,
        key: Option<&ApiKey>,
        params: &[(&str, &str)],
        query: Query,
        body: Option<(Vec<u8>, String)>,
    ) -> Result<Request, BuildRefused> {
        let mut path = route.path().to_owned();
        for (name, value) in params {
            let slot = format!("{{{name}}}");
            if !path.contains(&slot) {
                return Err(BuildRefused::BadPart);
            }
            path = path.replacen(&slot, &path_part(value, SLASHED.contains(name))?, 1);
        }
        if path.contains('{') {
            return Err(BuildRefused::BadPart);
        }
        self.build_at(route, key, query.finish(path)?, body)
    }

    /// A GET, DELETE or HEAD with a query and no body.
    pub(crate) fn read_at(
        &self,
        route: Route,
        key: &ApiKey,
        params: &[(&str, &str)],
        query: Query,
    ) -> Result<Request, BuildRefused> {
        self.call(route, Some(key), params, query, None)
    }

    /// A request with a JSON body.
    pub(crate) fn send_json<T: Serialize>(
        &self,
        route: Route,
        key: &ApiKey,
        params: &[(&str, &str)],
        body: &T,
    ) -> Result<Request, BuildRefused> {
        self.call(route, Some(key), params, Query::new(), json_body(body))
    }
}

impl Request {
    /// The same request asking for `accept` instead of JSON: a file, a
    /// page or an event stream.
    #[must_use]
    pub fn accepting(mut self, accept: &str) -> Self {
        if let Some(header) = self.headers.iter_mut().find(|(name, _)| *name == "Accept") {
            header.1 = accept.to_owned();
        }
        self
    }

    /// The same request with a Hugging Face token for a gated or private
    /// repo, in the header the route reads. Studio never lends its own
    /// saved token to an API key.
    #[must_use]
    pub fn with_hf_token(mut self, token: &crate::hub::HfToken) -> Self {
        let header = match self.route {
            Route::ModelsExportSize | Route::ExportMoeInfo => "X-HF-Token",
            Route::HubProxy | Route::HubProxyHead => "X-HF-Authorization",
            _ => HF_TOKEN_HEADER,
        };
        let value = if header == "X-HF-Authorization" {
            format!("Bearer {}", token.text())
        } else {
            token.text().to_owned()
        };
        self.headers.push((header, value));
        self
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
