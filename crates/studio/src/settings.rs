//! Studio's own settings (`/api/settings`): how it loads and keeps models,
//! where it downloads them, its limits, the document search embedder, the
//! speech-to-text device, preview sharing, interface preferences, the
//! translation history, the tool sandbox and the image LoRA training
//! presets.
//!
//! These are the user's settings, shared with Studio's own window: the desk
//! reads them and changes one only when the user asks. Some changes can
//! unload, move or swap a model Studio holds, the decision model included
//! ([`needs_the_market_lock`]); the desk sends those only when the decision
//! model's market-hours lock allows, as it does a decision model switch.
//! Settings only Studio's window may change (keyless and remote access,
//! LAN, CORS, the Hugging Face token, the notes every chat reads, the
//! global system prompt) have no call here: Studio refuses them to a key.
//! Every route goes with the user's full key. Nothing here places, changes
//! or cancels an order.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::client::{BuildRefused, Client, Query, Request, Route, json_body};
use crate::hub::HfToken;
use crate::images::{Preset, Presets, preset_name};
use crate::key::ApiKey;

/// The smallest and largest share of graphics memory models may use.
pub const VRAM_FRACTION: (f64, f64) = (0.10, 1.00);

/// The smallest and largest upload limit, in MB.
pub const UPLOAD_LIMIT_MB: (u32, u32) = (1, 8192);

/// The smallest and largest part of one tool result a model reads, in
/// characters.
pub const TOOL_RESULT_CHARS: (u32, u32) = (2000, 200_000);

/// The longest wait for a provider's first token, in minutes (a week); 0
/// is no limit.
pub const FIRST_TOKEN_MINUTES: u32 = 10_080;

/// The most models pinned in one list.
pub const MAX_PINNED: usize = 512;

/// The most API model aliases Studio keeps.
pub const MAX_ALIASES: usize = 100;

/// The largest translation history Studio keeps.
pub const MAX_TRANSLATIONS: usize = 500;

/// Whether a settings change can unload, move or swap a model Studio holds,
/// the decision model included: the number of models kept, the share of
/// graphics memory, keeping models in RAM, unloading idle models, one
/// model's load settings, the embedder and its device, the speech-to-text
/// device, and moving the model cache. The desk sends these only when the
/// decision model's market-hours lock allows.
#[must_use]
pub const fn needs_the_market_lock(route: Route) -> bool {
    matches!(
        route,
        Route::MultiModelSet
            | Route::VramBudgetSet
            | Route::ModelMemorySet
            | Route::AutoSwitchSet
            | Route::LoadOverrideSet
            | Route::EmbeddingModelSet
            | Route::EmbeddingModelUnload
            | Route::EmbeddingDeviceSet
            | Route::EmbeddingModelReset
            | Route::SttDeviceSet
            | Route::HfCacheMove
    )
}

/// The image LoRA training form's settings, as Studio keeps them. Numbers
/// are not checked until a run starts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrainingPresetParams {
    /// The model family's name.
    pub family_name: String,
    /// The base model chosen from the list.
    pub base_choice: String,
    /// A base model typed in.
    pub custom_base: String,
    /// `steps` or `epochs`.
    pub duration_unit: String,
    /// Steps.
    pub steps: f64,
    /// Epochs.
    pub epochs: f64,
    /// Learning rate.
    pub learning_rate: f64,
    /// LoRA rank.
    pub rank: f64,
    /// Picture side.
    pub resolution: f64,
    /// Batch size.
    pub batch_size: f64,
    /// Gradient accumulation.
    pub grad_accum: f64,
    /// Seed.
    pub seed: f64,
    /// Save every so many steps; 0 is never.
    pub save_steps: f64,
    /// Sample every so many steps; 0 is never.
    pub sample_every: f64,
    /// Checkpoints kept.
    pub save_total_limit: f64,
    /// The learning rate's schedule.
    pub lr_scheduler: String,
    /// Warm-up steps.
    pub lr_warmup_steps: f64,
    /// Gradient checkpointing.
    pub grad_checkpoint: bool,
    /// Size buckets.
    pub bucketing: bool,
    /// Random flips.
    pub random_flip: bool,
    /// Caption dropout.
    pub cfg_dropout: f64,
    /// LoRA dropout.
    pub lora_dropout: f64,
    /// `default` or `custom`.
    pub flow_shift_mode: String,
    /// Flow shift.
    pub flow_shift: f64,
    /// `bf16`, `fp16` or `no`.
    pub precision: String,
    /// The base model's precision.
    pub base_precision: String,
    /// `off`, `on` or `auto`.
    pub compile_transformer: String,
}

impl Default for TrainingPresetParams {
    fn default() -> Self {
        Self {
            family_name: String::new(),
            base_choice: String::new(),
            custom_base: String::new(),
            duration_unit: "steps".to_owned(),
            steps: 500.0,
            epochs: 10.0,
            learning_rate: 0.0001,
            rank: 16.0,
            resolution: 768.0,
            batch_size: 1.0,
            grad_accum: 1.0,
            seed: 42.0,
            save_steps: 0.0,
            sample_every: 0.0,
            save_total_limit: 2.0,
            lr_scheduler: "constant".to_owned(),
            lr_warmup_steps: 0.0,
            grad_checkpoint: true,
            bucketing: true,
            random_flip: false,
            cfg_dropout: 0.0,
            lora_dropout: 0.0,
            flow_shift_mode: "default".to_owned(),
            flow_shift: 3.0,
            precision: "bf16".to_owned(),
            base_precision: "auto".to_owned(),
            compile_transformer: "auto".to_owned(),
        }
    }
}

/// Which presets a named preset delete is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetKind {
    /// Pictures.
    Image,
    /// Clips.
    Video,
    /// Image LoRA training.
    Training,
}

impl PresetKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::Training => "training",
        }
    }
}

/// `{"deleted": true}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Deleted {
    /// Deleted.
    pub deleted: bool,
}

/// Where Studio's settings come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// Studio's default.
    Default,
    /// Chosen in Studio.
    Studio,
    /// An environment variable.
    Environment,
    /// A value this client does not know.
    #[serde(other)]
    Unknown,
}

/// `GET /api/settings/hugging-face-cache`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct HfCache {
    /// The cache's home folder.
    pub cache_home: String,
    /// Where models go.
    pub hub_cache: String,
    /// Where Xet chunks go.
    pub xet_cache: String,
    /// Where the choice comes from.
    pub source: Source,
    /// A key may move it.
    pub editable: bool,
    /// Not the default.
    pub is_custom: bool,
    /// The folder exists.
    pub available: bool,
    /// Studio may write there.
    pub writable: bool,
    /// Free space.
    #[serde(default)]
    pub free_bytes: Option<u64>,
    /// The variable that sets it, when one does.
    #[serde(default)]
    pub environment_variable: Option<String>,
}

/// `GET /api/settings/projects-home`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ProjectsHome {
    /// The folder.
    pub projects_home: String,
    /// Where the choice comes from.
    pub source: Source,
    /// It may be changed in Studio's window.
    pub editable: bool,
    /// Not the default.
    pub is_custom: bool,
    /// The variable that sets it, when one does.
    #[serde(default)]
    pub environment_variable: Option<String>,
}

/// One cache in `GET /api/settings/caches`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CacheEntry {
    /// Its key.
    pub key: String,
    /// Its group.
    pub group: String,
    /// Kept only when the user asks.
    pub opt_in: bool,
    /// Its folders.
    pub paths: Vec<String>,
    /// Size.
    pub size_bytes: u64,
    /// Files.
    pub entry_count: u64,
    /// It exists.
    pub present: bool,
    /// Studio's window may empty it.
    pub purgeable: bool,
    /// Why it may not be emptied.
    #[serde(default)]
    pub blocked_reason: Option<String>,
}

/// `GET /api/settings/caches`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Caches {
    /// Each cache.
    pub caches: Vec<CacheEntry>,
    /// Their size.
    pub total_bytes: u64,
    /// What emptying them would free.
    pub reclaimable_bytes: u64,
    /// Free space.
    #[serde(default)]
    pub free_bytes: Option<u64>,
    /// The disk's size.
    #[serde(default)]
    pub total_disk_bytes: Option<u64>,
    /// Being measured again.
    #[serde(default)]
    pub refreshing: bool,
}

/// `GET /api/settings/llama-cpp-path`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LlamaCppPath {
    /// A chosen program, when one is.
    #[serde(default)]
    pub path: Option<String>,
    /// Where the choice comes from.
    pub source: Source,
    /// It may be changed in Studio's window.
    pub editable: bool,
    /// The program is there.
    pub available: bool,
    /// The program in use.
    #[serde(default)]
    pub resolved_binary: Option<String>,
    /// The variable that sets it, when one does.
    #[serde(default)]
    pub environment_variable: Option<String>,
    /// The running model started before the choice.
    #[serde(default)]
    pub reload_required: bool,
}

/// How many models may stay loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MultiModelMode {
    /// One model; turning this on unloads the idle others.
    Off,
    /// More when they fit.
    Fit,
    /// Always more.
    Always,
}

/// `GET /api/settings/multi-model`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct MultiModel {
    /// More than one may stay loaded.
    pub enabled: bool,
    /// Studio's default for that.
    #[serde(default)]
    pub default_enabled: bool,
    /// The mode.
    pub mode: MultiModelMode,
    /// Studio's default mode.
    pub default_mode: MultiModelMode,
}

/// `GET /api/settings/upload-limit`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UploadLimit {
    /// The limit.
    pub max_upload_size_mb: u32,
    /// In bytes.
    pub max_upload_size_bytes: u64,
    /// As Studio shows it.
    pub max_upload_size_label: String,
    /// Studio's default.
    pub default_upload_size_mb: u32,
    /// The smallest allowed.
    pub min_upload_size_mb: u32,
    /// The largest allowed.
    pub max_allowed_upload_size_mb: u32,
    /// The audio page's own cap; none is no cap.
    #[serde(default)]
    pub audio_input_max_bytes: Option<u64>,
}

/// `GET /api/settings/first-token-timeout`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct FirstTokenTimeout {
    /// The wait; 0 is no limit.
    pub minutes: u32,
    /// Studio's default.
    pub default_minutes: u32,
    /// The longest allowed.
    pub max_minutes: u32,
}

/// `GET /api/settings/tool-result-limit`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct ToolResultLimit {
    /// The limit before a small context window lowers it.
    pub max_chars: u32,
    /// Studio's default.
    pub default_chars: u32,
    /// The smallest allowed.
    pub min_chars: u32,
    /// The largest allowed.
    pub max_allowed_chars: u32,
    /// An environment variable sets it, so it cannot be changed.
    #[serde(default)]
    pub locked_by_environment: bool,
}

/// A feature warmed up when Studio starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WarmupFeature {
    /// The hardware check.
    Hardware,
    /// Text models.
    Text,
    /// Datasets.
    Datasets,
    /// Media.
    Media,
    /// Quantisation.
    Quantization,
}

/// `GET /api/settings/ml-warmup`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct MlWarmup {
    /// Chosen.
    pub features: Vec<WarmupFeature>,
    /// What the next start warms.
    pub effective_features: Vec<WarmupFeature>,
    /// An environment variable turns warming off.
    pub disabled_by_env: bool,
}

/// `GET /api/settings/helper-precache`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct HelperPrecache {
    /// The small helper model is downloaded ahead.
    pub enabled: bool,
    /// Studio's default.
    #[serde(default)]
    pub default_enabled: bool,
    /// An environment variable turns it off.
    pub disabled_by_env: bool,
}

/// `GET /api/settings/developer-mode`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DeveloperMode {
    /// Video runs on the processor now.
    pub video_cpu: bool,
    /// The saved choice.
    pub video_cpu_setting: bool,
    /// Studio's default.
    #[serde(default)]
    pub default_video_cpu: bool,
    /// What an environment variable forces.
    #[serde(default)]
    pub video_cpu_env_override: Option<bool>,
    /// The computer has the memory for it.
    pub video_cpu_applicable: bool,
    /// The computer's memory.
    #[serde(default)]
    pub host_ram_bytes: Option<u64>,
    /// The memory it needs.
    #[serde(default)]
    pub min_ram_bytes: u64,
    /// The Claude Agent connection is on.
    #[serde(default)]
    pub claude_agent: bool,
    /// The saved choice.
    #[serde(default)]
    pub claude_agent_setting: bool,
    /// Studio's default.
    #[serde(default)]
    pub default_claude_agent: bool,
    /// What an environment variable forces.
    #[serde(default)]
    pub claude_agent_env_override: Option<bool>,
}

/// How models download.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    /// Studio picks.
    Auto,
    /// Hugging Face's Xet.
    Xet,
    /// Plain HTTP.
    Http,
}

/// `GET /api/settings/download-transport`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DownloadTransport {
    /// The choice: `auto`, `xet` or `http`.
    pub mode: String,
    /// Xet works here.
    pub xet_available: bool,
    /// Why it does not.
    #[serde(default)]
    pub xet_unavailable_reason: Option<String>,
    /// What `auto` picks.
    pub auto_resolves_to: String,
    /// Why.
    #[serde(default)]
    pub auto_reason: Option<String>,
}

/// `GET /api/settings/download-speed-limit`; 503 when Studio cannot read
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct DownloadSpeedLimit {
    /// Megabits a second; none is no limit.
    #[serde(default)]
    pub mbps: Option<f64>,
}

/// `GET /api/settings/hub`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct HubSettings {
    /// The Hugging Face address.
    pub hf_endpoint: String,
    /// Dataset previews use the same address.
    pub datasets_server_follows_endpoint: bool,
    /// The chosen model source.
    pub source: String,
    /// The source in use.
    pub active_source: String,
    /// Where model pages open.
    #[serde(default)]
    pub page_base: Option<String>,
    /// The same through Studio.
    #[serde(default)]
    pub page_base_relay: Option<String>,
}

/// `POST /api/settings/xet-notice/reserve`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct XetNotice {
    /// The notice may be shown.
    pub granted: bool,
    /// Shown so far.
    pub shown: u32,
    /// The most it is shown.
    pub limit: u32,
}

/// The integrated graphics memory advice.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct IgpuNotice {
    /// Dismissed at this many GB.
    #[serde(default)]
    pub dismissed_at_gb: Option<f64>,
    /// The advice, as sent; the GET only.
    #[serde(default)]
    pub advice: Option<Value>,
}

/// `GET /api/settings/chat-preferences`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct ChatPreferences {
    /// Chats show the model disclaimer.
    pub show_model_disclaimer: bool,
}

/// `GET /api/settings/model-memory`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct ModelMemory {
    /// Models are locked in RAM.
    pub keep_resident: bool,
    /// No RAM is held back.
    pub no_ram_reserve: bool,
    /// Studio's default.
    #[serde(default)]
    pub default_keep_resident: bool,
    /// Studio's default.
    #[serde(default)]
    pub default_no_ram_reserve: bool,
    /// The lock works now.
    pub mlock_active: bool,
    /// The lock can work here.
    #[serde(default)]
    pub mlock_applicable: bool,
    /// The loaded model was loaded before the change.
    pub reload_required: bool,
    /// The system's lock limit; none on Windows.
    #[serde(default)]
    pub memlock_limit_bytes: Option<u64>,
}

/// Which kind of model the last local load was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LocalKind {
    /// A GGUF file.
    Gguf,
    /// Any other model.
    Model,
}

/// `GET /api/settings/last-local-model`. Times are milliseconds since
/// 1970 on Studio's clock.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LastLocalModel {
    /// The model.
    #[serde(default)]
    pub id: Option<String>,
    /// Its kind.
    #[serde(default)]
    pub kind: Option<LocalKind>,
    /// Its GGUF quant.
    #[serde(default)]
    pub gguf_variant: Option<String>,
    /// When it loaded.
    #[serde(default)]
    pub loaded_at: Option<i64>,
    /// Studio's clock now.
    #[serde(default)]
    pub server_now: Option<i64>,
}

/// `GET /api/settings/pinned-models`. A list never saved is none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedModels {
    /// Local models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<Vec<String>>,
    /// Models on saved connections.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connected: Option<Vec<String>>,
    /// Embedding models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub embedding: Option<Vec<String>>,
}

/// `GET /api/settings/vram-budget`.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct VramBudget {
    /// The share of graphics memory models may use.
    pub fraction: f64,
    /// Chosen, not the default.
    pub is_stored: bool,
    /// Studio's default.
    pub default_fraction: f64,
    /// The smallest allowed.
    pub min_fraction: f64,
    /// The largest allowed.
    pub max_fraction: f64,
    /// The loaded model was sized before the change.
    pub reload_required: bool,
}

/// `GET /api/settings/coding-agents`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CodingAgents {
    /// Every agent Studio's command line can start.
    pub agents: Vec<String>,
    /// Those installed on Studio's computer.
    pub detected: Vec<String>,
}

/// `GET /api/settings/openai-auto-switch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct AutoSwitch {
    /// Studio loads the model a request names.
    pub enabled: bool,
    /// Unload a chat model idle this long; 0 is never.
    pub auto_unload_idle_seconds: u64,
    /// Studio's default for switching.
    #[serde(default)]
    pub default_enabled: bool,
    /// Idle unloading is on.
    #[serde(default)]
    pub idle_unload_active: bool,
    /// Keep the context cache across an idle unload.
    #[serde(default)]
    pub auto_unload_keep_kv: bool,
    /// Download a model a request names.
    #[serde(default)]
    pub auto_download_model: bool,
    /// Unload idle models only when the API loaded them.
    #[serde(default)]
    pub auto_unload_api_only: bool,
    /// Unload a media model idle this long; 0 is never.
    #[serde(default)]
    pub media_auto_unload_idle_seconds: u64,
    /// Idle media unloading is on.
    #[serde(default)]
    pub media_idle_unload_active: bool,
    /// Load the media model a request names.
    #[serde(default)]
    pub media_auto_switch_model: bool,
}

/// A change to [`AutoSwitch`]; a field left `None` stays as it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct AutoSwitchChange {
    /// Load the model a request names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Unload a chat model idle this long; 0 is never.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_unload_idle_seconds: Option<u64>,
    /// Keep the context cache across an idle unload.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_unload_keep_kv: Option<bool>,
    /// Download a model a request names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_download_model: Option<bool>,
    /// Unload idle models only when the API loaded them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_unload_api_only: Option<bool>,
    /// Unload a media model idle this long; 0 is never.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_auto_unload_idle_seconds: Option<u64>,
    /// Load the media model a request names.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_auto_switch_model: Option<bool>,
}

/// An API model alias: a name requests may use for a model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelAlias {
    /// The alias: letters, digits, `.`, `_` and `-`, 64 at most.
    pub name: String,
    /// The model it names.
    pub model: String,
    /// Load settings, as Studio keeps them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub load_settings: Option<BTreeMap<String, Value>>,
}

/// `GET /api/settings/model-aliases`. Aliases apply to chat, completions,
/// embeddings and messages, never to the Decision API.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ModelAliases {
    /// The aliases.
    pub aliases: Vec<ModelAlias>,
    /// Send it back with a change; Studio answers 409 when it is stale.
    pub revision: String,
}

/// `GET /api/settings/openai-auto-switch/overrides`: each model's saved
/// load settings, and the ones a named model's load would use.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LoadOverrides {
    /// By model.
    pub overrides: BTreeMap<String, BTreeMap<String, Value>>,
    /// What the named model's load would use.
    #[serde(default)]
    pub resolved: Option<BTreeMap<String, Value>>,
    /// Under which key.
    #[serde(default)]
    pub resolved_key: Option<String>,
    /// Keys a save removed.
    #[serde(default)]
    pub removed_keys: Vec<String>,
}

/// `GET /api/settings/model-sampling-defaults`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SamplingDefaults {
    /// By model.
    pub defaults: BTreeMap<String, BTreeMap<String, Value>>,
    /// The named model's.
    #[serde(default)]
    pub resolved: Option<BTreeMap<String, Value>>,
}

/// Where a model runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Device {
    /// Studio picks.
    Auto,
    /// The processor.
    Cpu,
    /// The graphics card.
    Gpu,
}

/// `GET /api/settings/embedding-model`: the document search embedder.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct EmbeddingModel {
    /// The model.
    pub embedding_model: String,
    /// Its GGUF repo.
    pub embedding_gguf_repo: String,
    /// Studio's default.
    pub default_embedding_model: String,
    /// Studio's default repo.
    pub default_embedding_gguf_repo: String,
    /// Not the default.
    pub is_custom: bool,
    /// Loaded.
    #[serde(default)]
    pub loaded: bool,
    /// Its engine is up.
    #[serde(default)]
    pub backend_loaded: bool,
    /// Where it runs.
    pub embedding_device: Device,
    /// An environment variable sets the device.
    #[serde(default)]
    pub embedding_device_locked: bool,
}

/// `GET /api/settings/embedding-model/resolve`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct EmbeddingPlan {
    /// The model.
    pub embedding_model: String,
    /// `llama`, `sentence-transformers` or `connection`.
    pub backend: String,
    /// Where it downloads from.
    #[serde(default)]
    pub download_repo: Option<String>,
    /// The files.
    #[serde(default)]
    pub files: Option<Vec<String>>,
    /// Already here.
    #[serde(default)]
    pub cached: bool,
    /// Download size.
    #[serde(default)]
    pub size_bytes: Option<u64>,
    /// Why a save would be refused.
    #[serde(default)]
    pub error: Option<String>,
}

/// A document search embedder to save. Documents indexed with the old
/// one must be uploaded again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EmbeddingChoice {
    /// The model, 512 characters at most.
    pub embedding_model: String,
    /// Its GGUF repo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gguf_repo: Option<String>,
    /// `llama` or `sentence-transformers`; FlintTrade never sends
    /// `connection`, a saved outside connection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    /// Save one Studio could not check (409 without it). A model Hugging
    /// Face flags unsafe is refused all the same.
    pub force: bool,
}

/// `GET /api/settings/stt-device`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct SttDevice {
    /// Where a speech model loads.
    pub device: Device,
    /// An environment variable sets it.
    #[serde(default)]
    pub locked: bool,
    /// Chosen, not the default.
    #[serde(default)]
    pub saved: bool,
}

/// `POST /api/settings/preview-links/rotate`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Rotated {
    /// Every shared preview link stopped working.
    pub rotated: bool,
}

/// A switch with Studio's default: preview sharing, the date in chats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Switch {
    /// On.
    pub enabled: bool,
    /// Studio's default.
    #[serde(default)]
    pub default_enabled: bool,
}

/// `GET /api/settings/managed-provider-urls`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct ManagedProviderUrls {
    /// Managed accounts may use private provider addresses.
    pub allowed: bool,
    /// Studio's default.
    #[serde(default)]
    pub default_allowed: bool,
    /// An environment variable sets it.
    #[serde(default)]
    pub locked_by_environment: bool,
}

/// `GET /api/settings/chat-memory`: the notes every chat reads. FlintTrade
/// reads them only when the user asks; only Studio's window writes them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ChatMemory {
    /// Chats read them.
    pub enabled: bool,
    /// The notes.
    pub text: String,
    /// The file, as Studio names it.
    pub path: String,
    /// The most Studio keeps.
    pub max_bytes: u64,
    /// An environment variable turns them off.
    pub locked_by_environment: bool,
}

/// An interface preference record Studio's window keeps for the account
/// (personalisation, client preferences): `saved` and the fields as sent.
/// FlintTrade sends back only what it read, changed where the user asked.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Prefs {
    /// One was saved.
    #[serde(default)]
    pub saved: bool,
    /// Every field, as sent.
    #[serde(flatten)]
    pub fields: BTreeMap<String, Value>,
}

/// `GET /api/settings/onboarding`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Onboarding {
    /// One was saved.
    #[serde(default)]
    pub saved: bool,
    /// Welcome pages seen.
    #[serde(default)]
    pub pages: Vec<String>,
    /// Finished, milliseconds since 1970.
    #[serde(default)]
    pub completed_at: Option<i64>,
    /// The account has chats from before.
    #[serde(default)]
    pub has_history: bool,
}

/// `GET /api/settings/chat-background`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatBackgroundSettings {
    /// One is saved.
    #[serde(default)]
    pub saved: bool,
    /// Its adjustments, such as blur.
    #[serde(default)]
    pub adjustments: Option<BTreeMap<String, Value>>,
    /// Its picture.
    #[serde(default)]
    pub image: Option<BackgroundImage>,
    /// Changed, milliseconds since 1970.
    #[serde(default)]
    pub updated_at: Option<i64>,
}

/// The chat background's picture.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BackgroundImage {
    /// Its digest.
    pub sha256: String,
    /// Its type.
    #[serde(rename = "type")]
    pub kind: String,
    /// Its size.
    pub size: u64,
}

/// A translation in Studio's history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Translation {
    /// Its id, 64 characters at most.
    pub id: String,
    /// When, milliseconds since 1970.
    pub at: i64,
    /// The text.
    pub source: String,
    /// The translation.
    pub output: String,
    /// The language translated into.
    pub target: String,
    /// The language translated from.
    #[serde(rename = "from", default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// The model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The page's settings key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<String>,
    /// Cut to fit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clipped: Option<bool>,
}

/// The translation history.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Translations {
    /// Newest first.
    pub entries: Vec<Translation>,
}

/// `GET /api/settings/sandbox`: what Python and the terminal tools get
/// from the computer's sandbox. FlintTrade's chats never turn the tools on.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SandboxStatus {
    /// The computer's system.
    pub platform: String,
    /// Python's isolation.
    pub python: BTreeMap<String, Value>,
    /// The terminal's isolation.
    pub terminal: BTreeMap<String, Value>,
    /// When it was checked, seconds since 1970.
    pub checked_at: f64,
    /// The rest (shell, Windows, memory and file limits, setup), as sent.
    #[serde(flatten)]
    pub more: BTreeMap<String, Value>,
}

/// A sandbox preparation or setup job.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SandboxJob {
    /// `idle`, `running`, `succeeded`, `declined` or `failed`.
    pub state: String,
    /// Its id.
    #[serde(default)]
    pub id: Option<String>,
    /// What it does.
    #[serde(default)]
    pub operation: Option<String>,
    /// Started, seconds since 1970.
    #[serde(default)]
    pub started_at: Option<f64>,
    /// Finished.
    #[serde(default)]
    pub finished_at: Option<f64>,
    /// Exit code.
    #[serde(default)]
    pub exit_code: Option<i32>,
    /// The output's last lines.
    #[serde(default)]
    pub output_tail: Vec<String>,
    /// Its steps.
    #[serde(default)]
    pub steps: Vec<String>,
    /// The command to run by hand.
    #[serde(default)]
    pub manual_command: String,
    /// A note.
    #[serde(default)]
    pub note: String,
}

/// `GET /api/settings/learned-memory`: facts Studio learned from chats.
/// FlintTrade reads them only when the user asks; only Studio's window
/// changes them.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LearnedMemory {
    /// Learning is on.
    pub enabled: bool,
    /// The project's memory mode, `default` when none is named.
    #[serde(default)]
    pub project_mode: String,
    /// The named chat learns.
    #[serde(default)]
    pub thread_enabled: bool,
    /// The facts and their revision, as sent.
    #[serde(flatten)]
    pub memory: BTreeMap<String, Value>,
}

fn bad(why: &'static str) -> BuildRefused {
    BuildRefused::BadSetting(why)
}

fn short_id(id: &str, most: usize) -> Result<(), BuildRefused> {
    if id.is_empty() || id.chars().count() > most || id.chars().any(char::is_control) {
        Err(BuildRefused::BadPart)
    } else {
        Ok(())
    }
}

fn alias_ok(alias: &ModelAlias) -> bool {
    !alias.name.is_empty()
        && alias.name.len() <= 64
        && alias
            .name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !alias.model.trim().is_empty()
}

fn translation_ok(entry: &Translation) -> bool {
    !entry.id.is_empty() && entry.id.chars().count() <= 64 && entry.at >= 0
}

impl Client {
    fn bare(&self, route: Route, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(route, key, &[], Query::new())
    }

    /// `GET /api/settings/generation-presets/training`: the image LoRA
    /// training form's presets.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key, as for
    /// every call here.
    pub fn training_presets(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::TrainingPresets, key)
    }

    /// `PUT /api/settings/generation-presets/training`: the preset chosen
    /// and the form now.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadMedia`] for
    /// a name that is not 1 to 80 characters.
    pub fn training_presets_save(
        &self,
        key: &ApiKey,
        active: &str,
        current: &TrainingPresetParams,
    ) -> Result<Request, BuildRefused> {
        preset_name(active)?;
        let body = serde_json::json!({ "activePreset": active, "currentParams": current });
        self.send_json(Route::TrainingPresetsSave, key, &[], &body)
    }

    /// `PUT /api/settings/generation-presets/training/custom`: save a named
    /// preset. `Default` is Studio's own and cannot be saved over.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets_save`].
    pub fn training_preset_save(
        &self,
        key: &ApiKey,
        preset: &Preset<TrainingPresetParams>,
    ) -> Result<Request, BuildRefused> {
        preset_name(&preset.name)?;
        if preset.name.trim() == "Default" {
            return Err(bad("Default is Studio's own preset"));
        }
        self.send_json(Route::TrainingPresetSave, key, &[], preset)
    }

    /// `DELETE /api/settings/generation-presets/{kind}/custom?name=`: a
    /// named image, video or training preset.
    ///
    /// # Errors
    ///
    /// As [`Client::training_preset_save`].
    pub fn preset_delete(
        &self,
        key: &ApiKey,
        kind: PresetKind,
        name: &str,
    ) -> Result<Request, BuildRefused> {
        preset_name(name)?;
        if name.trim() == "Default" {
            return Err(bad("Default is Studio's own preset"));
        }
        self.read_at(
            Route::PresetDelete,
            key,
            &[("kind", kind.as_str())],
            Query::new().text("name", name.trim()),
        )
    }

    /// `GET /api/settings/hugging-face-cache`: the owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn hf_cache(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::HfCache, key)
    }

    /// `PUT /api/settings/hugging-face-cache`: move the model cache to
    /// another folder on Studio's computer, or back to the default with
    /// `None`. 409 while Studio is busy or a variable sets it. The decision
    /// model's files live there: market lock.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadSetting`]
    /// for an empty folder or one over 4096 characters.
    pub fn hf_cache_move(&self, key: &ApiKey, home: Option<&str>) -> Result<Request, BuildRefused> {
        if home.is_some_and(|h| h.trim().is_empty() || h.chars().count() > 4096) {
            return Err(bad("a folder of up to 4096 characters"));
        }
        let body = serde_json::json!({ "cache_home": home });
        self.send_json(Route::HfCacheMove, key, &[], &body)
    }

    /// `GET /api/settings/projects-home`: the owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn projects_home(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::ProjectsHome, key)
    }

    /// `GET /api/settings/caches`: each cache's size, measured within the
    /// last minute. Measuring again is for Studio's window only.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn caches(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::Caches, key)
    }

    /// `GET /api/settings/llama-cpp-path`: the owner only. Only Studio's
    /// window may choose another program.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn llama_cpp_path(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::LlamaCppPath, key)
    }

    /// `GET /api/settings/multi-model`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn multi_model(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::MultiModel, key)
    }

    /// `PUT /api/settings/multi-model`: `Off` unloads the idle kept models.
    /// Market lock.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn multi_model_set(
        &self,
        key: &ApiKey,
        mode: MultiModelMode,
    ) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "mode": mode });
        self.send_json(Route::MultiModelSet, key, &[], &body)
    }

    /// `GET /api/settings/upload-limit`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn upload_limit(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::UploadLimit, key)
    }

    /// `PUT /api/settings/upload-limit`: the owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadSetting`]
    /// outside 1 to 8192 MB.
    pub fn upload_limit_set(&self, key: &ApiKey, mb: u32) -> Result<Request, BuildRefused> {
        if !(UPLOAD_LIMIT_MB.0..=UPLOAD_LIMIT_MB.1).contains(&mb) {
            return Err(bad("an upload limit of 1 to 8192 MB"));
        }
        let body = serde_json::json!({ "max_upload_size_mb": mb });
        self.send_json(Route::UploadLimitSet, key, &[], &body)
    }

    /// `GET /api/settings/first-token-timeout`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn first_token_timeout(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::FirstTokenTimeout, key)
    }

    /// `PUT /api/settings/first-token-timeout`: for every account; 0 is no
    /// limit.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadSetting`]
    /// over a week.
    pub fn first_token_timeout_set(
        &self,
        key: &ApiKey,
        minutes: u32,
    ) -> Result<Request, BuildRefused> {
        if minutes > FIRST_TOKEN_MINUTES {
            return Err(bad("a wait of up to a week"));
        }
        let body = serde_json::json!({ "minutes": minutes });
        self.send_json(Route::FirstTokenTimeoutSet, key, &[], &body)
    }

    /// `GET /api/settings/tool-result-limit`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn tool_result_limit(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::ToolResultLimit, key)
    }

    /// `PUT /api/settings/tool-result-limit`; 409 when a variable sets it.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadSetting`]
    /// outside 2000 to 200,000 characters.
    pub fn tool_result_limit_set(&self, key: &ApiKey, chars: u32) -> Result<Request, BuildRefused> {
        if !(TOOL_RESULT_CHARS.0..=TOOL_RESULT_CHARS.1).contains(&chars) {
            return Err(bad("a limit of 2000 to 200,000 characters"));
        }
        let body = serde_json::json!({ "max_chars": chars });
        self.send_json(Route::ToolResultLimitSet, key, &[], &body)
    }

    /// `GET /api/settings/ml-warmup`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn ml_warmup(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::MlWarmup, key)
    }

    /// `PUT /api/settings/ml-warmup`: takes effect at Studio's next start.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn ml_warmup_set(
        &self,
        key: &ApiKey,
        features: &[WarmupFeature],
    ) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "features": features });
        self.send_json(Route::MlWarmupSet, key, &[], &body)
    }

    /// `GET /api/settings/helper-precache`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn helper_precache(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::HelperPrecache, key)
    }

    /// `PUT /api/settings/helper-precache`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn helper_precache_set(&self, key: &ApiKey, on: bool) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "enabled": on });
        self.send_json(Route::HelperPrecacheSet, key, &[], &body)
    }

    /// `GET /api/settings/developer-mode`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn developer_mode(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::DeveloperMode, key)
    }

    /// `PUT /api/settings/developer-mode`: video on the processor, the
    /// Claude Agent connection, or both.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadSetting`]
    /// for no change.
    pub fn developer_mode_set(
        &self,
        key: &ApiKey,
        video_cpu: Option<bool>,
        claude_agent: Option<bool>,
    ) -> Result<Request, BuildRefused> {
        if video_cpu.is_none() && claude_agent.is_none() {
            return Err(bad("a switch to change"));
        }
        let mut body = serde_json::Map::new();
        if let Some(on) = video_cpu {
            body.insert("video_cpu".to_owned(), on.into());
        }
        if let Some(on) = claude_agent {
            body.insert("claude_agent".to_owned(), on.into());
        }
        self.send_json(Route::DeveloperModeSet, key, &[], &body)
    }

    /// `GET /api/settings/download-transport`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn download_transport(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::DownloadTransport, key)
    }

    /// `PUT /api/settings/download-transport`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn download_transport_set(
        &self,
        key: &ApiKey,
        mode: Transport,
    ) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "mode": mode });
        self.send_json(Route::DownloadTransportSet, key, &[], &body)
    }

    /// `GET /api/settings/download-speed-limit`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn download_speed_limit(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::DownloadSpeedLimit, key)
    }

    /// `PUT /api/settings/download-speed-limit`: megabits a second, or no
    /// limit with `None`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadSetting`]
    /// for a negative or unreadable number.
    pub fn download_speed_limit_set(
        &self,
        key: &ApiKey,
        mbps: Option<f64>,
    ) -> Result<Request, BuildRefused> {
        if mbps.is_some_and(|m| !m.is_finite() || m < 0.0) {
            return Err(bad("a speed of zero or more"));
        }
        let body = serde_json::json!({ "mbps": mbps });
        self.send_json(Route::DownloadSpeedLimitSet, key, &[], &body)
    }

    /// `GET /api/settings/hub`: the owner only. Changing it is for Studio's
    /// window, since the address receives the saved Hugging Face token.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn hub_settings(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::HubSettings, key)
    }

    /// `POST /api/settings/xet-notice/reserve`: count one showing of the
    /// Xet notice.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn xet_notice_reserve(&self, key: &ApiKey, seen: u32) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "seen_hint": seen });
        self.send_json(Route::XetNoticeReserve, key, &[], &body)
    }

    /// `GET /api/settings/igpu-carveout-notice`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn igpu_notice(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::IgpuNotice, key)
    }

    /// `POST /api/settings/igpu-carveout-notice/dismiss`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn igpu_notice_dismiss(
        &self,
        key: &ApiKey,
        current_gb: Option<f64>,
    ) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "current_gb": current_gb });
        self.send_json(Route::IgpuNoticeDismiss, key, &[], &body)
    }

    /// `DELETE /api/settings/igpu-carveout-notice/dismiss`: show it again.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn igpu_notice_restore(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::IgpuNoticeRestore, key)
    }

    /// `GET /api/settings/chat-preferences`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn chat_preferences(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::ChatPreferences, key)
    }

    /// `PUT /api/settings/chat-preferences`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn chat_preferences_set(
        &self,
        key: &ApiKey,
        show_disclaimer: bool,
    ) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "show_model_disclaimer": show_disclaimer });
        self.send_json(Route::ChatPreferencesSet, key, &[], &body)
    }

    /// `POST /api/settings/chat-preferences/migrate`: copy a browser's old
    /// choice, unless one is saved already.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn chat_preferences_migrate(
        &self,
        key: &ApiKey,
        show_disclaimer: Option<bool>,
    ) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "show_model_disclaimer": show_disclaimer });
        self.send_json(Route::ChatPreferencesMigrate, key, &[], &body)
    }

    /// `GET /api/settings/model-memory`: the owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn model_memory(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::ModelMemory, key)
    }

    /// `PUT /api/settings/model-memory`: lock models in RAM, or hold no
    /// RAM back. Market lock.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadSetting`]
    /// for no change.
    pub fn model_memory_set(
        &self,
        key: &ApiKey,
        keep_resident: Option<bool>,
        no_ram_reserve: Option<bool>,
    ) -> Result<Request, BuildRefused> {
        if keep_resident.is_none() && no_ram_reserve.is_none() {
            return Err(bad("a switch to change"));
        }
        let body =
            serde_json::json!({ "keep_resident": keep_resident, "no_ram_reserve": no_ram_reserve });
        self.send_json(Route::ModelMemorySet, key, &[], &body)
    }

    /// `GET /api/settings/last-local-model`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn last_local_model(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::LastLocalModel, key)
    }

    /// `PUT /api/settings/last-local-model`: `loaded_at` and `client_now`
    /// are milliseconds on FlintTrade's clock; Studio moves them to its own
    /// and keeps the newer load.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadSetting`]
    /// for an empty model or a time before 1970.
    pub fn last_local_model_set(
        &self,
        key: &ApiKey,
        id: &str,
        kind: LocalKind,
        gguf_variant: Option<&str>,
        loaded_at: i64,
        client_now: i64,
    ) -> Result<Request, BuildRefused> {
        if id.trim().is_empty() || loaded_at < 0 || client_now < 0 {
            return Err(bad("a model and times since 1970"));
        }
        let body = serde_json::json!({
            "id": id,
            "kind": kind,
            "gguf_variant": gguf_variant,
            "loaded_at": loaded_at,
            "client_now": client_now,
        });
        self.send_json(Route::LastLocalModelSet, key, &[], &body)
    }

    /// `GET /api/settings/pinned-models`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn pinned_models(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::PinnedModels, key)
    }

    /// `PUT /api/settings/pinned-models`: only the lists given are
    /// replaced.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadSetting`]
    /// for a list over 512 or an empty name.
    pub fn pinned_models_set(
        &self,
        key: &ApiKey,
        pins: &PinnedModels,
    ) -> Result<Request, BuildRefused> {
        let lists = [&pins.pinned, &pins.connected, &pins.embedding];
        if lists.iter().all(|l| l.is_none()) {
            return Err(bad("a list to save"));
        }
        let too_many = lists.iter().flat_map(|l| l.iter()).any(|l| {
            l.len() > MAX_PINNED || l.iter().any(|m| m.is_empty() || m.chars().count() > 4096)
        });
        if too_many {
            return Err(bad("up to 512 models a list"));
        }
        self.send_json(Route::PinnedModelsSet, key, &[], pins)
    }

    /// `GET /api/settings/vram-budget`: the owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn vram_budget(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::VramBudget, key)
    }

    /// `PUT /api/settings/vram-budget`: the share of graphics memory models
    /// may use, or Studio's default with `None`. Market lock.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadSetting`]
    /// outside 0.10 to 1.00.
    pub fn vram_budget_set(
        &self,
        key: &ApiKey,
        fraction: Option<f64>,
    ) -> Result<Request, BuildRefused> {
        if fraction.is_some_and(|f| !(VRAM_FRACTION.0..=VRAM_FRACTION.1).contains(&f)) {
            return Err(bad("a share of 0.10 to 1.00"));
        }
        let body = serde_json::json!({ "fraction": fraction });
        self.send_json(Route::VramBudgetSet, key, &[], &body)
    }

    /// `GET /api/settings/coding-agents`: the owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn coding_agents(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::CodingAgents, key)
    }

    /// `GET /api/settings/openai-auto-switch`: the owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn auto_switch(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::AutoSwitch, key)
    }

    /// `PUT /api/settings/openai-auto-switch`: loading the model a request
    /// names, and unloading idle models, which can drop a model mid-session.
    /// Market lock.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadSetting`]
    /// for no change.
    pub fn auto_switch_set(
        &self,
        key: &ApiKey,
        change: &AutoSwitchChange,
    ) -> Result<Request, BuildRefused> {
        if *change == AutoSwitchChange::default() {
            return Err(bad("a switch to change"));
        }
        self.send_json(Route::AutoSwitchSet, key, &[], change)
    }

    /// `GET /api/settings/model-aliases`: the owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn model_aliases(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::ModelAliases, key)
    }

    /// `PUT /api/settings/model-aliases`: the whole list, with the revision
    /// last read; 409 when another change came first. The decision models'
    /// names are Studio's own and refused.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadSetting`]
    /// for more than 100 aliases or a name Studio refuses.
    pub fn model_aliases_set(
        &self,
        key: &ApiKey,
        aliases: &[ModelAlias],
        revision: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        if aliases.len() > MAX_ALIASES || !aliases.iter().all(alias_ok) {
            return Err(bad(
                "up to 100 aliases of letters, digits, '.', '_' and '-', each naming a model",
            ));
        }
        let body = serde_json::json!({ "aliases": aliases, "revision": revision });
        self.send_json(Route::ModelAliasesSet, key, &[], &body)
    }

    /// `GET /api/settings/openai-auto-switch/overrides`: every model's
    /// saved load settings, and the ones `model`'s load would use.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadPart`] for
    /// a name a query cannot hold.
    pub fn load_overrides(
        &self,
        key: &ApiKey,
        model: Option<&str>,
        gguf_variant: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new()
            .opt("model_id", model)
            .opt("gguf_variant", gguf_variant);
        self.read_at(Route::LoadOverrides, key, &[], query)
    }

    /// `PUT /api/settings/openai-auto-switch/overrides`: one model's load
    /// settings, replaced whole, or removed with `None`. Extra llama.cpp
    /// arguments are never sent. Market lock.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadSetting`]
    /// for an empty model or a setting FlintTrade never sends.
    pub fn load_override_set(
        &self,
        key: &ApiKey,
        model: &str,
        settings: Option<&BTreeMap<String, Value>>,
    ) -> Result<Request, BuildRefused> {
        if model.trim().is_empty() || model.chars().count() > 4096 {
            return Err(bad("a model name"));
        }
        let mut body = serde_json::Map::new();
        if let Some(settings) = settings {
            if settings.contains_key("model_id")
                || settings.contains_key("llama_extra_args")
                || settings.contains_key("remove")
                || settings.contains_key("fill_absent_fields")
            {
                return Err(BuildRefused::NotSent);
            }
            body.extend(settings.iter().map(|(k, v)| (k.clone(), v.clone())));
            body.insert("remove".to_owned(), Value::Bool(false));
        } else {
            body.insert("remove".to_owned(), Value::Bool(true));
        }
        body.insert("model_id".to_owned(), Value::String(model.to_owned()));
        self.send_json(Route::LoadOverrideSet, key, &[], &body)
    }

    /// `GET /api/settings/model-sampling-defaults`.
    ///
    /// # Errors
    ///
    /// As [`Client::load_overrides`].
    pub fn model_sampling_defaults(
        &self,
        key: &ApiKey,
        model: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().opt("model_id", model);
        self.read_at(Route::ModelSamplingDefaults, key, &[], query)
    }

    /// `PUT /api/settings/model-sampling-defaults`: the sampling a model
    /// uses when a request leaves it out, or none with `None`. FlintTrade's
    /// own requests always send theirs.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadSetting`]
    /// for an empty model or a number that is not finite.
    pub fn sampling_default_set(
        &self,
        key: &ApiKey,
        model: &str,
        sampling: Option<&BTreeMap<String, Option<f64>>>,
    ) -> Result<Request, BuildRefused> {
        if model.trim().is_empty()
            || sampling.is_some_and(|s| s.values().flatten().any(|v| !v.is_finite()))
        {
            return Err(bad("a model and finite numbers"));
        }
        let body = serde_json::json!({ "model_id": model, "sampling": sampling });
        self.send_json(Route::SamplingDefaultSet, key, &[], &body)
    }

    /// `GET /api/settings/embedding-model`: the owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn embedding_model(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::EmbeddingModel, key)
    }

    /// `GET /api/settings/embedding-model/resolve`: what saving `model`
    /// would download. A gated repo's token goes in its header.
    ///
    /// # Errors
    ///
    /// As [`Client::load_overrides`].
    pub fn embedding_model_resolve(
        &self,
        key: &ApiKey,
        model: &str,
        token: Option<&HfToken>,
    ) -> Result<Request, BuildRefused> {
        let request = self.read_at(
            Route::EmbeddingModelResolve,
            key,
            &[],
            Query::new().text("model", model),
        )?;
        Ok(match token {
            Some(token) => request.with_hf_token(token),
            None => request,
        })
    }

    /// `PUT /api/settings/embedding-model`: the document search embedder.
    /// The token goes in the body, the only place this route reads it.
    /// Documents indexed with the old embedder must be uploaded again.
    /// Market lock.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadSetting`]
    /// for an empty model, one over 512 characters, or a saved outside
    /// connection as the backend.
    pub fn embedding_model_set(
        &self,
        key: &ApiKey,
        choice: &EmbeddingChoice,
        token: Option<&HfToken>,
    ) -> Result<Request, BuildRefused> {
        if choice.embedding_model.trim().is_empty() || choice.embedding_model.chars().count() > 512
        {
            return Err(bad("an embedding model of up to 512 characters"));
        }
        if !matches!(
            choice.backend.as_deref(),
            None | Some("llama" | "sentence-transformers")
        ) {
            return Err(bad("the llama or sentence-transformers backend"));
        }
        let mut body = serde_json::to_value(choice).unwrap_or_default();
        if let (Some(fields), Some(token)) = (body.as_object_mut(), token) {
            fields.insert(
                "hf_token".to_owned(),
                Value::String(token.text().to_owned()),
            );
        }
        self.call(
            Route::EmbeddingModelSet,
            Some(key),
            &[],
            Query::new(),
            json_body(&body),
        )
    }

    /// `POST /api/settings/embedding-model/unload`: the next search loads
    /// it again. Market lock.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn embedding_model_unload(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::EmbeddingModelUnload, key)
    }

    /// `PUT /api/settings/embedding-model/device`: indexed documents stay
    /// searchable. Market lock.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn embedding_device_set(
        &self,
        key: &ApiKey,
        device: Device,
    ) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "device": device });
        self.send_json(Route::EmbeddingDeviceSet, key, &[], &body)
    }

    /// `DELETE /api/settings/embedding-model`: back to the default
    /// embedder. Market lock.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn embedding_model_reset(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::EmbeddingModelReset, key)
    }

    /// `GET /api/settings/stt-device`: the owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn stt_device(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::SttDevice, key)
    }

    /// `PUT /api/settings/stt-device`: where a speech model loads next;
    /// `only_if_unset` keeps a choice already made. Market lock.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn stt_device_set(
        &self,
        key: &ApiKey,
        device: Device,
        only_if_unset: bool,
    ) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "device": device, "only_if_unset": only_if_unset });
        self.send_json(Route::SttDeviceSet, key, &[], &body)
    }

    /// `POST /api/settings/preview-links/rotate`: every preview link shared
    /// so far stops working.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn preview_links_rotate(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::PreviewLinksRotate, key)
    }

    /// `GET /api/settings/preview-sharing`: the owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn preview_sharing(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::PreviewSharing, key)
    }

    /// `PUT /api/settings/preview-sharing`: off makes every preview link
    /// answer 404.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn preview_sharing_set(&self, key: &ApiKey, on: bool) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "enabled": on });
        self.send_json(Route::PreviewSharingSet, key, &[], &body)
    }

    /// `GET /api/settings/managed-provider-urls`. Changing it is for
    /// Studio's window.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn managed_provider_urls(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::ManagedProviderUrls, key)
    }

    /// `GET /api/settings/current-date-prompt`: when on, Studio puts
    /// today's date into chat prompts, which a back-test through chat must
    /// not see.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn current_date_prompt(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::CurrentDatePrompt, key)
    }

    /// `PUT /api/settings/current-date-prompt`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn current_date_prompt_set(&self, key: &ApiKey, on: bool) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "enabled": on });
        self.send_json(Route::CurrentDatePromptSet, key, &[], &body)
    }

    /// `GET /api/settings/chat-memory`: the notes every chat reads. Only
    /// when the user asks.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn chat_memory(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::ChatMemory, key)
    }

    /// `GET /api/settings/personalization`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn personalization(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::Personalization, key)
    }

    /// `PUT /api/settings/personalization`: `version`, `profile` and
    /// `appearance`, merged into what is saved.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadSetting`]
    /// for a field Studio does not keep there.
    pub fn personalization_set(
        &self,
        key: &ApiKey,
        fields: &BTreeMap<String, Value>,
    ) -> Result<Request, BuildRefused> {
        if fields.is_empty()
            || fields
                .keys()
                .any(|k| !matches!(k.as_str(), "version" | "profile" | "appearance"))
        {
            return Err(bad("version, profile or appearance"));
        }
        self.send_json(Route::PersonalizationSet, key, &[], fields)
    }

    /// `GET /api/settings/client-preferences`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn client_preferences(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::ClientPreferences, key)
    }

    /// `PUT /api/settings/client-preferences`: the groups given replace
    /// theirs. The global system prompt is never sent: chats and
    /// scheduled runs read it, and Studio takes it from its window only.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], [`BuildRefused::NotSent`] for the
    /// global system prompt, and [`BuildRefused::BadSetting`] for nothing
    /// to save.
    pub fn client_preferences_set(
        &self,
        key: &ApiKey,
        fields: &BTreeMap<String, Value>,
    ) -> Result<Request, BuildRefused> {
        if fields.contains_key("globalSystemPrompt") {
            return Err(BuildRefused::NotSent);
        }
        if fields.is_empty() || fields.contains_key("saved") || fields.contains_key("updatedAt") {
            return Err(bad("preferences to save"));
        }
        self.send_json(Route::ClientPreferencesSet, key, &[], fields)
    }

    /// `GET /api/settings/onboarding`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn onboarding(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::Onboarding, key)
    }

    /// `PUT /api/settings/onboarding`: welcome pages seen.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadSetting`]
    /// for more than 32 pages or a page id Studio refuses.
    pub fn onboarding_set(
        &self,
        key: &ApiKey,
        pages: &[&str],
        completed: bool,
    ) -> Result<Request, BuildRefused> {
        let ok = pages.len() <= 32
            && pages.iter().all(|p| {
                (1..=40).contains(&p.len())
                    && p.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            });
        if !ok {
            return Err(bad("up to 32 page ids of a-z, 0-9 and '-'"));
        }
        let body = serde_json::json!({ "pages": pages, "completed": completed });
        self.send_json(Route::OnboardingSet, key, &[], &body)
    }

    /// `GET /api/settings/chat-background`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn chat_background(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::ChatBackgroundSettings, key)
    }

    /// `PUT /api/settings/chat-background`: adjustments such as blur; 409
    /// with no picture saved.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadSetting`]
    /// for more than 32, or a value that is a list or an object.
    pub fn chat_background_adjust(
        &self,
        key: &ApiKey,
        adjustments: &BTreeMap<String, Value>,
    ) -> Result<Request, BuildRefused> {
        if adjustments.len() > 32 || adjustments.values().any(|v| v.is_array() || v.is_object()) {
            return Err(bad("up to 32 plain adjustments"));
        }
        let body = serde_json::json!({ "adjustments": adjustments });
        self.send_json(Route::ChatBackgroundAdjust, key, &[], &body)
    }

    /// `DELETE /api/settings/chat-background`: the picture and its
    /// settings.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn chat_background_clear(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::ChatBackgroundClear, key)
    }

    /// `GET /api/settings/translate-history`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn translate_history(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::TranslateHistory, key)
    }

    /// `POST /api/settings/translate-history`: one entry, and the ids it
    /// replaces.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadSetting`]
    /// for an entry Studio refuses.
    pub fn translate_history_add(
        &self,
        key: &ApiKey,
        entry: &Translation,
        removes: &[&str],
    ) -> Result<Request, BuildRefused> {
        if !translation_ok(entry) || removes.len() > MAX_TRANSLATIONS {
            return Err(bad("an id of up to 64 characters and a time since 1970"));
        }
        let body = serde_json::json!({ "entry": entry, "removes": removes });
        self.send_json(Route::TranslateHistoryAdd, key, &[], &body)
    }

    /// `POST /api/settings/translate-history/import`.
    ///
    /// # Errors
    ///
    /// As [`Client::translate_history_add`], and for more than 500 entries.
    pub fn translate_history_import(
        &self,
        key: &ApiKey,
        entries: &[Translation],
    ) -> Result<Request, BuildRefused> {
        if entries.len() > MAX_TRANSLATIONS || !entries.iter().all(translation_ok) {
            return Err(bad("up to 500 entries"));
        }
        let body = serde_json::json!({ "entries": entries });
        self.send_json(Route::TranslateHistoryImport, key, &[], &body)
    }

    /// `DELETE /api/settings/translate-history/{entry_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`], and [`BuildRefused::BadPart`] for
    /// an id that is not 1 to 64 characters.
    pub fn translate_history_delete(
        &self,
        key: &ApiKey,
        id: &str,
    ) -> Result<Request, BuildRefused> {
        short_id(id, 64)?;
        self.read_at(
            Route::TranslateHistoryDelete,
            key,
            &[("entry_id", id)],
            Query::new(),
        )
    }

    /// `DELETE /api/settings/translate-history`: all of it.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn translate_history_clear(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::TranslateHistoryClear, key)
    }

    /// `GET /api/settings/sandbox`: the owner only; `refresh` checks again.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn sandbox_status(&self, key: &ApiKey, refresh: bool) -> Result<Request, BuildRefused> {
        let query = Query::new().flag("refresh", refresh);
        self.read_at(Route::SandboxStatus, key, &[], query)
    }

    /// `GET /api/settings/sandbox/prepare`: Windows preparation's progress.
    /// Starting it is for Studio's window.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn sandbox_prepare(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::SandboxPrepare, key)
    }

    /// `GET /api/settings/sandbox/setup`: the sandbox install's progress.
    ///
    /// # Errors
    ///
    /// As [`Client::training_presets`].
    pub fn sandbox_setup(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.bare(Route::SandboxSetup, key)
    }

    /// `GET /api/settings/learned-memory`: only when the user asks. A chat
    /// names its own project.
    ///
    /// # Errors
    ///
    /// As [`Client::load_overrides`].
    pub fn learned_memory(
        &self,
        key: &ApiKey,
        project: Option<&str>,
        thread: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new()
            .opt("project_id", project)
            .opt("thread_id", thread);
        self.read_at(Route::LearnedMemory, key, &[], query)
    }
}

/// Presets for the training form, as [`Client::training_presets`] reads
/// them.
pub type TrainingPresets = Presets<TrainingPresetParams>;
