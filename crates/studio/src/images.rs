//! Images (`/api/inference/images`, `/api/train/diffusion` and their
//! settings): loading an image model, making and editing pictures, the
//! queue, the gallery, masks and the prompt enhancer, web picture search,
//! the image LoRAs, ControlNets and embeddings Studio holds, presets, and
//! image and video LoRA training with its datasets.
//!
//! Nothing here is a trading tool; FlintTrade covers it so every route of
//! Studio has a typed call. Loading an image or video model, making a
//! picture and starting LoRA training take the graphics card from the
//! decision model ([`takes_the_graphics_card`]); the desk sends none of
//! them. Every route goes with the user's full key, except the signed link
//! to one picture, which takes none. A Hugging Face token travels in its
//! header, or in the body for the two calls that read it only there, and
//! is never printed. FlintTrade never generates on a saved outside
//! connection, so a request carrying `provider_id` is refused before
//! sending. Studio's `/v1/images/generations` is the same handler as
//! [`Client::image_generations`] and is not built twice.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::audio::Flags;
use crate::client::{BuildRefused, Client, Query, Request, Route, json_body};
use crate::hub::HfToken;
use crate::key::ApiKey;
use crate::wire::{Form, SignedLink};

/// The widest or tallest picture Studio makes.
pub const MAX_SIDE: u32 = 6272;

/// The largest chat background picture Studio keeps: 20 MB.
pub const BACKGROUND_LIMIT: usize = 20 * 1024 * 1024;

/// Fields FlintTrade never sends in a media request: a saved outside
/// connection, or a credential in the body.
const NEVER_SENT: [&str; 4] = [
    "provider_id",
    "provider_base_url",
    "encrypted_api_key",
    "hf_token",
];

/// Whether a call makes Studio load or swap a model on the graphics card
/// (an image, video or audio model, a mask model, the prompt enhancer, a
/// LoRA training run), which can push the decision model off it.
#[must_use]
pub const fn takes_the_graphics_card(route: Route) -> bool {
    matches!(
        route,
        Route::ImageLoad
            | Route::ImageGenerate
            | Route::ImageGenerations
            | Route::ImageEnqueue
            | Route::ImageBatchRace
            | Route::ImageSegment
            | Route::PromptEnhancerPreview
            | Route::PromptEnhancerWarm
            | Route::DiffusionTrainStart
            | Route::VideoLoad
            | Route::VideoGenerate
            | Route::VideoJobCreate
            | Route::VideoGuidanceRace
            | Route::Restyle
            | Route::AudioRun
            | Route::AudioSpeech
            | Route::AudioGenerate
    )
}

/// Refuses a request whose extra fields hold what FlintTrade never sends.
pub(crate) fn never_sent(more: &BTreeMap<String, Value>) -> Result<(), BuildRefused> {
    if NEVER_SENT.iter().any(|name| more.contains_key(*name)) {
        Err(BuildRefused::NotSent)
    } else {
        Ok(())
    }
}

/// An image or video LoRA to apply.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lora {
    /// Its id, from [`Client::diffusion_loras`].
    pub id: String,
    /// Its weight, 0 to 2.
    pub weight: f64,
}

/// One repo of a [`DownloadPlan`].
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PlanEntry {
    /// The repo.
    pub repo_id: String,
    /// Its files.
    #[serde(default)]
    pub files: Vec<String>,
    /// Bytes.
    #[serde(default)]
    pub bytes: u64,
    /// A GGUF file chosen.
    #[serde(default)]
    pub gguf_filename: Option<String>,
}

/// `POST /api/inference/{images,video,audio}/download-plan`: what a media
/// model needs before downloading.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DownloadPlan {
    /// Each repo.
    #[serde(default)]
    pub entries: Vec<PlanEntry>,
    /// Studio could not plan it.
    #[serde(default)]
    pub plan_failed: bool,
    /// Bytes in all.
    #[serde(default)]
    pub total_bytes: u64,
    /// Bytes still to download.
    #[serde(default)]
    pub required_bytes: u64,
    /// Why it cannot run here.
    #[serde(default)]
    pub incompatible_reason: Option<String>,
}

/// `POST /api/inference/images/load` and its download plan. Settings not
/// named here go in [`ImageLoad::more`].
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ImageLoad {
    /// The model's repo, file or folder.
    pub model_path: String,
    /// The repo to show.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_repo_id: Option<String>,
    /// A GGUF file in the repo.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gguf_filename: Option<String>,
    /// `gguf`, `single_file` or `pipeline`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_kind: Option<String>,
    /// The base pipeline for a single file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_repo: Option<String>,
    /// `auto`, `fast`, `balanced` or `low_vram`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_mode: Option<String>,
    /// LoRAs to bake in, up to eight.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub loras: Vec<Lora>,
    /// An id for this load, so an unload cancels only it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_token: Option<String>,
    /// Studio's other load settings, as it names them.
    #[serde(flatten)]
    pub more: BTreeMap<String, Value>,
}

/// A media model's state, as `status` and `load` answer it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct MediaStatus {
    /// A model is loaded.
    #[serde(default)]
    pub loaded: bool,
    /// Its repo.
    #[serde(default)]
    pub repo_id: Option<String>,
    /// Its family.
    #[serde(default)]
    pub family: Option<String>,
    /// Where it runs.
    #[serde(default)]
    pub device: Option<String>,
    /// `diffusers`, `sd_cpp` and the like.
    #[serde(default)]
    pub engine: Option<String>,
    /// The memory mode.
    #[serde(default)]
    pub memory_mode: Option<String>,
    /// MiB it holds on the graphics card.
    #[serde(default)]
    pub resident_mib: Option<u64>,
    /// The load's id.
    #[serde(default)]
    pub load_id: Option<String>,
    /// What it can do (`edit`, `reference`, `outpaint`).
    #[serde(default)]
    pub workflows: Vec<String>,
    /// Models it pushed out.
    #[serde(default)]
    pub evicted: Vec<String>,
    /// Defaults for a request.
    #[serde(default)]
    pub generation_defaults: Option<BTreeMap<String, Value>>,
}

/// A model's download and load, while it loads.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct LoadProgress {
    /// `downloading`, `finalizing`, `ready` or `error`.
    #[serde(default)]
    pub phase: Option<String>,
    /// Bytes so far (images).
    #[serde(default)]
    pub bytes_downloaded: Option<u64>,
    /// Bytes in all (images).
    #[serde(default)]
    pub bytes_total: Option<u64>,
    /// Bytes so far (video).
    #[serde(default)]
    pub downloaded_bytes: Option<u64>,
    /// Bytes in all (video).
    #[serde(default)]
    pub expected_bytes: Option<u64>,
    /// The failure.
    #[serde(default)]
    pub error: Option<String>,
}

/// An unload: the model went, or a named load was cancelled or
/// superseded.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Unloaded {
    /// A model was unloaded.
    #[serde(default)]
    pub unloaded: bool,
    /// `unloaded`, `cancelled` or `superseded`.
    #[serde(default)]
    pub outcome: Option<String>,
}

/// `POST /api/inference/images/generate` and the queue. Settings not named
/// here (edits, references, LoRAs, samplers, hires) go in
/// [`ImageRequest::more`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ImageRequest {
    /// The prompt.
    pub prompt: String,
    /// What to avoid.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub negative_prompt: Option<String>,
    /// Pixels, a multiple of 16 from 256.
    pub width: u32,
    /// Pixels, a multiple of 16 from 256.
    pub height: u32,
    /// Steps, 1 to 100.
    pub steps: u32,
    /// Guidance, 0 to 20.
    pub guidance: f64,
    /// A seed; random when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    /// Pictures, 1 to 32.
    pub batch_size: u32,
    /// Studio's other settings, as it names them.
    #[serde(flatten)]
    pub more: BTreeMap<String, Value>,
}

impl ImageRequest {
    /// `prompt` at Studio's defaults: 1024 square, 9 steps.
    #[must_use]
    pub fn new(prompt: &str) -> Self {
        Self {
            prompt: prompt.to_owned(),
            negative_prompt: None,
            width: 1024,
            height: 1024,
            steps: 9,
            guidance: 0.0,
            seed: None,
            batch_size: 1,
            more: BTreeMap::new(),
        }
    }

    /// Why Studio would refuse it, or `None`.
    #[must_use]
    pub fn refusal(&self) -> Option<&'static str> {
        if self.prompt.is_empty() {
            Some("a prompt")
        } else if !side_ok(self.width) || !side_ok(self.height) {
            Some("a width and height that are multiples of 16 from 256 to 6272")
        } else if !(1..=100).contains(&self.steps) {
            Some("steps from 1 to 100")
        } else if !(0.0..=20.0).contains(&self.guidance) {
            Some("guidance from 0 to 20")
        } else if !(1..=32).contains(&self.batch_size) {
            Some("a batch of 1 to 32")
        } else if self.seed.is_some_and(|s| s > (1 << 53) - 1) {
            Some("a seed that JSON keeps exactly")
        } else {
            None
        }
    }
}

fn side_ok(side: u32) -> bool {
    (256..=MAX_SIDE).contains(&side) && side.is_multiple_of(16)
}

/// A picture in Studio's gallery.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct GalleryImage {
    /// Its id.
    pub id: String,
    /// Its file, with a key.
    pub url: String,
    /// The prompt.
    pub prompt: String,
    /// Pixels.
    pub width: u32,
    /// Pixels.
    pub height: u32,
    /// Steps.
    pub steps: u32,
    /// Guidance.
    pub guidance: f64,
    /// The seed.
    pub seed: i64,
    /// The model.
    #[serde(default)]
    pub model: Option<String>,
    /// Made, seconds since 1970.
    pub created_at: f64,
    /// Pinned.
    #[serde(default)]
    pub pinned: bool,
    /// Archived.
    #[serde(default)]
    pub archived: bool,
}

/// `POST /api/inference/images/generate`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Generated {
    /// The pictures, kept in the gallery.
    pub images: Vec<GalleryImage>,
    /// A grid of them, for an XY grid.
    #[serde(default)]
    pub grid: Option<GalleryImage>,
}

/// `GET /api/inference/images/gallery`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ImagePage {
    /// Pinned first, then newest.
    #[serde(default)]
    pub images: Vec<GalleryImage>,
    /// More follow.
    #[serde(default)]
    pub has_more: bool,
}

/// The running picture or video's progress.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct GenerateProgress {
    /// One is running.
    #[serde(default)]
    pub active: bool,
    /// The step.
    #[serde(default)]
    pub step: u32,
    /// Steps in all.
    #[serde(default)]
    pub total_steps: u32,
    /// Done, 0 to 1.
    #[serde(default)]
    pub fraction: f64,
    /// Seconds left.
    #[serde(default)]
    pub eta_seconds: Option<f64>,
    /// The phase.
    #[serde(default)]
    pub phase: Option<String>,
    /// A preview picture, base64, when asked for.
    #[serde(default)]
    pub preview: Option<String>,
    /// A video's failure.
    #[serde(default)]
    pub error: Option<String>,
    /// The video, when one finished.
    #[serde(default)]
    pub video_id: Option<String>,
}

/// `{"cancelled": ...}`: a count or a yes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Cancelled {
    /// What was stopped, as sent.
    pub cancelled: Value,
}

impl Cancelled {
    /// Something was stopped.
    #[must_use]
    pub fn any(&self) -> bool {
        match &self.cancelled {
            Value::Bool(b) => *b,
            Value::Number(n) => n.as_u64().is_some_and(|n| n > 0),
            _ => false,
        }
    }
}

/// `POST /api/inference/images/generations`: OpenAI's form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpenAiImageRequest {
    /// The prompt.
    pub prompt: String,
    /// The image model, where Studio switches models.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Pictures, 1 to 10.
    pub n: u32,
    /// `auto` or `WIDTHxHEIGHT`.
    pub size: String,
    /// `b64_json` or `url`.
    pub response_format: String,
    /// Steps, 1 to 100.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steps: Option<u32>,
    /// A seed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<u64>,
    /// What to avoid.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub negative_prompt: Option<String>,
}

impl OpenAiImageRequest {
    /// One picture of `prompt`, as base64.
    #[must_use]
    pub fn base64(prompt: &str) -> Self {
        Self {
            prompt: prompt.to_owned(),
            model: None,
            n: 1,
            size: "auto".to_owned(),
            response_format: "b64_json".to_owned(),
            steps: None,
            seed: None,
            negative_prompt: None,
        }
    }
}

/// One picture of [`OpenAiImages`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OpenAiImage {
    /// Base64 bytes.
    #[serde(default)]
    pub b64_json: Option<String>,
    /// A signed link.
    #[serde(default)]
    pub url: Option<String>,
}

/// OpenAI's answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OpenAiImages {
    /// Made, seconds since 1970.
    pub created: i64,
    /// The pictures.
    pub data: Vec<OpenAiImage>,
}

/// One model family's memory needs.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct FamilyInfo {
    /// The family.
    pub family: String,
    /// GB of the transformer in bf16.
    pub transformer_bf16_gb: f64,
    /// GB of the text encoders.
    pub text_encoders_bf16_gb: f64,
    /// GB of the VAE.
    pub vae_bf16_gb: f64,
    /// GB held on the graphics card, by memory mode.
    pub estimated_resident_gb: BTreeMap<String, f64>,
}

/// `GET /api/inference/images/info`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ImageInfo {
    /// Each family.
    #[serde(default)]
    pub families: Vec<FamilyInfo>,
}

/// A queued picture job.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct QueueJob {
    /// Its id.
    pub id: String,
    /// `queued`, `running`, `done`, `failed` or `cancelled`.
    pub status: String,
    /// Its place.
    #[serde(default)]
    pub position: Option<u32>,
    /// The prompt.
    pub prompt: String,
    /// Pictures it made.
    #[serde(default)]
    pub image_ids: Vec<String>,
    /// The failure.
    #[serde(default)]
    pub error: Option<String>,
}

/// `GET /api/inference/images/queue`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Queue {
    /// The caller's jobs.
    #[serde(default)]
    pub jobs: Vec<QueueJob>,
}

/// A helper model's state (the prompt enhancer, the mask model).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct HelperStatus {
    /// It can run here.
    #[serde(default)]
    pub available: Option<bool>,
    /// On Studio's computer.
    #[serde(default)]
    pub downloaded: Option<bool>,
    /// A download's id, to cancel it.
    #[serde(default)]
    pub download_id: Option<String>,
    /// A cancel stopped one.
    #[serde(default)]
    pub cancelled: Option<bool>,
    /// The rest, as sent.
    #[serde(flatten)]
    pub rest: BTreeMap<String, Value>,
}

/// `POST /api/inference/images/prompt-upsampler/preview`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct EnhancedPrompt {
    /// The longer prompt.
    pub enhanced_prompt: String,
}

/// `{"released": ...}` from a helper's release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Released {
    /// It was stopped.
    pub released: bool,
}

/// `POST /api/inference/images/prompt-upsampler/warm`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Warm {
    /// `started`, `running`, `shared`, `not_loaded` and the like.
    pub warm: Value,
}

/// `POST /api/inference/search-images/lookup`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct FoundImages {
    /// A note for the chat.
    #[serde(default)]
    pub text: String,
    /// One picture a subject, as sent.
    #[serde(default)]
    pub images: Vec<Value>,
}

/// An image LoRA Studio holds.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DiffusionLora {
    /// Its id.
    pub id: String,
    /// Its name.
    #[serde(default)]
    pub display_name: Option<String>,
    /// Where it comes from.
    #[serde(default)]
    pub source: Option<String>,
    /// The families it fits.
    #[serde(default)]
    pub families: Vec<String>,
    /// Bytes.
    #[serde(default)]
    pub size_bytes: Option<u64>,
}

/// `GET /api/models/diffusion-loras`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DiffusionLoras {
    /// Each LoRA.
    pub loras: Vec<DiffusionLora>,
}

/// A ControlNet Studio holds.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Controlnet {
    /// Its id.
    pub id: String,
    /// Its name.
    #[serde(default)]
    pub display_name: Option<String>,
    /// The families it fits.
    #[serde(default)]
    pub families: Vec<String>,
    /// Edges, depth, pose and the like.
    #[serde(default)]
    pub control_types: Vec<String>,
}

/// `GET /api/models/diffusion-controlnets`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Controlnets {
    /// Each ControlNet.
    pub controlnets: Vec<Controlnet>,
}

/// A textual-inversion file.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Embedding {
    /// Its id, which is its trigger word.
    pub id: String,
    /// Its kind.
    #[serde(default)]
    pub kind: Option<String>,
    /// Bytes.
    #[serde(default)]
    pub size_bytes: Option<u64>,
}

/// `GET /api/models/diffusion-embeddings`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Embeddings {
    /// Each file.
    pub embeddings: Vec<Embedding>,
}

/// The chat background's settings.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatBackground {
    /// One is saved.
    #[serde(default)]
    pub saved: bool,
    /// Its picture's details, as sent.
    #[serde(default)]
    pub image: Option<Value>,
    /// Changed, milliseconds since 1970.
    #[serde(default)]
    pub updated_at: Option<i64>,
}

/// `GET /api/settings/chat-image-swap`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct ChatImageSwap {
    /// Chats may swap in an image model.
    pub enabled: bool,
    /// An environment variable sets it.
    #[serde(default)]
    pub managed_by_env: bool,
}

/// `GET /api/settings/diffusion-accelerator-fallback`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct AcceleratorFallback {
    /// Accelerators recorded as failing, as sent.
    #[serde(default)]
    pub records: Vec<Value>,
    /// The fallback is on.
    #[serde(default)]
    pub enabled: bool,
    /// Work is being moved off a failing one now.
    #[serde(default)]
    pub diverting: bool,
}

/// An image preset's settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImagePresetParams {
    /// What to avoid.
    pub negative_prompt: String,
    /// Pixels, a multiple of 16.
    pub width: u32,
    /// Pixels, a multiple of 16.
    pub height: u32,
    /// Steps.
    pub steps: u32,
    /// Guidance.
    pub guidance: f64,
    /// Pictures a run.
    pub batch_size: u32,
    /// Runs.
    pub runs: u32,
}

impl Default for ImagePresetParams {
    fn default() -> Self {
        Self {
            negative_prompt: String::new(),
            width: 1024,
            height: 1024,
            steps: 9,
            guidance: 0.0,
            batch_size: 1,
            runs: 1,
        }
    }
}

/// A named preset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Preset<P> {
    /// Its name, 1 to 80 characters.
    pub name: String,
    /// Its settings.
    pub params: P,
}

/// Presets with the current settings.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Presets<P> {
    /// The preset chosen.
    pub active_preset: String,
    /// The settings now.
    pub current_params: P,
    /// Saved presets.
    #[serde(default = "Vec::new")]
    pub custom_presets: Vec<Preset<P>>,
    /// The settings were saved at least once.
    #[serde(default)]
    pub saved: bool,
}

/// One image or video model Studio can offer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct MediaCatalogModel {
    /// Its repo, Unsloth's mirror where there is one.
    pub id: String,
    /// `image` or `video`.
    pub kind: String,
    /// Its family.
    pub family: String,
    /// Its name.
    pub display_name: String,
    /// The 16-bit weights held at once, in bytes; none when unknown.
    #[serde(default)]
    pub size_bytes: Option<u64>,
    /// A smaller GGUF build rather than the full one.
    #[serde(default)]
    pub low_vram: bool,
}

/// `GET /api/inference/media/catalog` ([`Client::media_catalog`]): the
/// image and video models Studio can offer this account, the families the
/// device cannot run left out; 503 when Studio cannot list them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct MediaCatalog {
    /// The models.
    #[serde(default)]
    pub models: Vec<MediaCatalogModel>,
}

/// `{"saved": true}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Saved {
    /// Saved.
    pub saved: bool,
}

/// `POST /api/train/diffusion/start`. Settings not named here go in
/// [`DiffusionTraining::more`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DiffusionTraining {
    /// The base model.
    pub base_model: String,
    /// The dataset folder's name.
    pub data_dir: String,
    /// The run's folder under Studio's outputs.
    pub output_dir: String,
    /// The family, when Studio cannot tell.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_family: Option<String>,
    /// The trigger prompt.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance_prompt: Option<String>,
    /// Pixels, 64 to 2048.
    pub resolution: u32,
    /// Steps, 1 to 100000.
    pub train_steps: u32,
    /// The LoRA's rank, 1 to 320.
    pub lora_rank: u32,
    /// Studio's other settings, as it names them.
    #[serde(flatten)]
    pub more: BTreeMap<String, Value>,
}

impl DiffusionTraining {
    /// Why Studio would refuse it, or `None`.
    #[must_use]
    pub fn refusal(&self) -> Option<&'static str> {
        if self.base_model.is_empty() || self.data_dir.is_empty() || self.output_dir.is_empty() {
            Some("a base model, a dataset and an output folder")
        } else if !(64..=2048).contains(&self.resolution) {
            Some("a resolution from 64 to 2048")
        } else if !(1..=100_000).contains(&self.train_steps) {
            Some("steps from 1 to 100000")
        } else if !(1..=320).contains(&self.lora_rank) {
            Some("a rank from 1 to 320")
        } else {
            None
        }
    }
}

/// `POST /api/train/diffusion/start`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DiffusionStarted {
    /// The run's id.
    pub job_id: String,
    /// `running`.
    pub status: String,
}

/// `GET /api/train/diffusion/status`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DiffusionStatus {
    /// A run is under way.
    pub active: bool,
    /// Its id.
    #[serde(default)]
    pub job_id: Option<String>,
    /// `idle`, `running`, `completed` and the like.
    pub status: String,
    /// Studio's message.
    #[serde(default)]
    pub message: String,
    /// The step.
    #[serde(default)]
    pub step: u32,
    /// Steps in all.
    #[serde(default)]
    pub total_steps: u32,
    /// The loss.
    #[serde(default)]
    pub loss: Option<f64>,
    /// The LoRA file, once saved.
    #[serde(default)]
    pub lora_path: Option<String>,
}

/// A finished image or video LoRA run.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DiffusionRunSummary {
    /// Its id.
    pub job_id: String,
    /// How it ended.
    pub status: String,
    /// Studio's message.
    #[serde(default)]
    pub message: String,
    /// The LoRA made.
    #[serde(default)]
    pub adapter: Option<String>,
    /// The family.
    #[serde(default)]
    pub family: Option<String>,
    /// The base model.
    #[serde(default)]
    pub base_model: Option<String>,
    /// Steps run.
    #[serde(default)]
    pub step: u32,
    /// Steps planned.
    #[serde(default)]
    pub total_steps: u32,
    /// The mean loss.
    #[serde(default)]
    pub avg_loss: Option<f64>,
    /// The LoRA was saved.
    #[serde(default)]
    pub saved: bool,
    /// It can be resumed.
    #[serde(default)]
    pub can_resume: bool,
}

/// `GET /api/train/diffusion/runs`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DiffusionRuns {
    /// Newest first.
    #[serde(default)]
    pub runs: Vec<DiffusionRunSummary>,
}

/// `GET /api/train/diffusion/runs/{job_id}`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DiffusionRun {
    /// The summary.
    #[serde(flatten)]
    pub summary: DiffusionRunSummary,
    /// The LoRA's file.
    #[serde(default)]
    pub lora_path: Option<String>,
    /// The start's settings, as Studio kept them.
    #[serde(default)]
    pub config: Option<Value>,
    /// Loss and the like by step, as sent.
    #[serde(default)]
    pub metric_history: Option<Value>,
    /// Preview pictures, as sent.
    #[serde(default)]
    pub samples: Vec<Value>,
}

/// A dataset folder after an upload or import.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DiffusionDataset {
    /// Its name.
    pub name: String,
    /// Its folder on Studio's computer.
    pub path: String,
    /// Pictures.
    pub image_count: u32,
    /// Clips.
    #[serde(default)]
    pub clip_count: u32,
    /// Captions.
    pub caption_count: u32,
    /// Files this upload added.
    #[serde(default)]
    pub uploaded: Option<u32>,
    /// Files this import added.
    #[serde(default)]
    pub imported: Option<u32>,
    /// An example's licence.
    #[serde(default)]
    pub license: Option<String>,
}

/// A ready-made example dataset.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DatasetExample {
    /// Its id.
    pub id: String,
    /// Its name.
    pub label: String,
    /// Its repo.
    pub repo: String,
    /// What it is.
    pub description: String,
    /// Its licence.
    pub license: String,
    /// Pictures it brings.
    pub image_cap: u32,
    /// A trigger word for it.
    #[serde(default)]
    pub suggested_trigger: Option<String>,
}

/// `GET /api/train/diffusion/dataset-examples`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DatasetExamples {
    /// Each example.
    pub examples: Vec<DatasetExample>,
}

/// One item of a dataset folder.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DatasetImage {
    /// Its file.
    pub filename: String,
    /// Its caption.
    #[serde(default)]
    pub caption: Option<String>,
    /// `image` or `clip`.
    #[serde(default)]
    pub kind: Option<String>,
    /// Pixels.
    pub width: u32,
    /// Pixels.
    pub height: u32,
    /// Bytes.
    pub size_bytes: u64,
}

/// `GET /api/train/diffusion/dataset/{name}/images`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DatasetImages {
    /// The folder's name.
    pub name: String,
    /// Its path.
    pub path: String,
    /// Its items.
    pub images: Vec<DatasetImage>,
}

/// `GET /api/train/diffusion/info`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DiffusionInfo {
    /// Where datasets live.
    pub datasets_root: String,
    /// Where runs are saved.
    pub outputs_root: String,
    /// Dataset folders.
    #[serde(default)]
    pub dataset_names: Vec<String>,
    /// Trainable families and their memory needs, as sent.
    #[serde(default)]
    pub families: Vec<Value>,
}

/// `POST /api/export/export/diffusion-lora`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Exported {
    /// It worked.
    pub success: bool,
    /// Studio's message.
    pub message: String,
    /// Where it went, as sent.
    #[serde(default)]
    pub details: Option<Value>,
}

/// A name that is one path step: no `/` or `\`, not `.` or `..`.
pub(crate) fn one_step(name: &str) -> Result<(), BuildRefused> {
    if name.is_empty()
        || name.len() > 255
        || name.contains(['/', '\\'])
        || matches!(name, "." | "..")
        || name.chars().any(char::is_control)
    {
        Err(BuildRefused::BadPart)
    } else {
        Ok(())
    }
}

/// A preset name Studio takes: 1 to 80 characters once trimmed.
pub(crate) fn preset_name(name: &str) -> Result<(), BuildRefused> {
    let count = name.trim().chars().count();
    if (1..=80).contains(&count) {
        Ok(())
    } else {
        Err(BuildRefused::BadMedia(
            "a preset name of 1 to 80 characters",
        ))
    }
}

/// The request with a Hugging Face token in its header, when given.
pub(crate) fn with_token(request: Request, token: Option<&HfToken>) -> Request {
    match token {
        Some(token) => request.with_hf_token(token),
        None => request,
    }
}

fn image_params(params: &ImagePresetParams) -> Result<(), BuildRefused> {
    if side_ok(params.width)
        && side_ok(params.height)
        && (1..=100).contains(&params.steps)
        && (0.0..=20.0).contains(&params.guidance)
        && (1..=32).contains(&params.batch_size)
        && params.runs >= 1
    {
        Ok(())
    } else {
        Err(BuildRefused::BadMedia(
            "settings Studio takes for a picture",
        ))
    }
}

impl Client {
    /// `POST /api/inference/images/batching/race`: time serial against
    /// batched pictures and keep the faster. The installation's owner
    /// only.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key.
    pub fn image_batch_race(&self, key: &ApiKey, repeats: u32) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "repeats": repeats });
        self.send_json(Route::ImageBatchRace, key, &[], &body)
    }

    /// `POST /api/inference/images/download-plan`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`], and [`BuildRefused::NotSent`] for
    /// a token or outside connection in [`ImageLoad::more`].
    pub fn image_download_plan(
        &self,
        key: &ApiKey,
        load: &ImageLoad,
    ) -> Result<Request, BuildRefused> {
        never_sent(&load.more)?;
        self.send_json(Route::ImageDownloadPlan, key, &[], load)
    }

    /// `POST /api/inference/images/load`. The load reads a Hugging Face
    /// token only from its body, so `token` goes there.
    ///
    /// # Errors
    ///
    /// As [`Client::image_download_plan`], and [`BuildRefused::BadMedia`]
    /// for more than eight LoRAs.
    pub fn image_load(
        &self,
        key: &ApiKey,
        load: &ImageLoad,
        token: Option<&HfToken>,
    ) -> Result<Request, BuildRefused> {
        never_sent(&load.more)?;
        if load.loras.len() > 8 {
            return Err(BuildRefused::BadMedia("up to eight LoRAs"));
        }
        let mut body = serde_json::to_value(load).unwrap_or_default();
        if let Some(token) = token {
            body["hf_token"] = Value::String(token.text().to_owned());
        }
        self.send_json(Route::ImageLoad, key, &[], &body)
    }

    /// `GET /api/inference/images/load-progress`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn image_load_progress(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ImageLoadProgress, key, &[], Query::new())
    }

    /// `GET /api/inference/images/status`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn image_status(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ImageStatus, key, &[], Query::new())
    }

    /// `POST /api/inference/images/unload`: the model, or with
    /// `expected_load_id` only that load.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn image_unload(
        &self,
        key: &ApiKey,
        expected_load_id: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "expected_load_id": expected_load_id });
        self.send_json(Route::ImageUnload, key, &[], &body)
    }

    /// `GET /api/inference/images/info`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn image_info(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ImageInfo, key, &[], Query::new())
    }

    /// `POST /api/inference/images/generate`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`], [`BuildRefused::BadMedia`] with
    /// why Studio would refuse it, and [`BuildRefused::NotSent`] for an
    /// outside connection or a token in [`ImageRequest::more`].
    pub fn image_generate(
        &self,
        key: &ApiKey,
        image: &ImageRequest,
    ) -> Result<Request, BuildRefused> {
        never_sent(&image.more)?;
        if let Some(why) = image.refusal() {
            return Err(BuildRefused::BadMedia(why));
        }
        self.send_json(Route::ImageGenerate, key, &[], image)
    }

    /// `GET /api/inference/images/generate-progress`, with a live preview
    /// when asked.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn image_generate_progress(
        &self,
        key: &ApiKey,
        preview: bool,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ImageGenerateProgress,
            key,
            &[],
            Query::new().flag("preview", preview),
        )
    }

    /// `POST /api/inference/images/generate/cancel`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn image_generate_cancel(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.call(
            Route::ImageGenerateCancel,
            Some(key),
            &[],
            Query::new(),
            None,
        )
    }

    /// `POST /api/inference/images/generations`, with a Hugging Face token
    /// in its header when given.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`], and [`BuildRefused::BadMedia`] for
    /// 0 or more than ten pictures or a form Studio does not take.
    pub fn image_generations(
        &self,
        key: &ApiKey,
        request: &OpenAiImageRequest,
        token: Option<&HfToken>,
    ) -> Result<Request, BuildRefused> {
        if request.prompt.is_empty() || !(1..=10).contains(&request.n) {
            return Err(BuildRefused::BadMedia("a prompt and 1 to 10 pictures"));
        }
        if !matches!(request.response_format.as_str(), "url" | "b64_json") {
            return Err(BuildRefused::BadMedia("url or b64_json"));
        }
        Ok(with_token(
            self.send_json(Route::ImageGenerations, key, &[], request)?,
            token,
        ))
    }

    /// `GET /api/inference/images/gallery`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn image_gallery(
        &self,
        key: &ApiKey,
        limit: u32,
        offset: u32,
        archived: bool,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new()
            .num("limit", Some(limit))
            .num("offset", Some(offset))
            .flag("archived", archived);
        self.read_at(Route::ImageGallery, key, &[], query)
    }

    /// `DELETE /api/inference/images/gallery`: every picture not archived.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn image_gallery_clear(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ImageGalleryClear, key, &[], Query::new())
    }

    /// `DELETE /api/inference/images/gallery/{image_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`], and [`BuildRefused::BadPart`] for
    /// an id that cannot be a path part.
    pub fn image_delete(&self, key: &ApiKey, image: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ImageDelete,
            key,
            &[("image_id", image)],
            Query::new(),
        )
    }

    /// `PATCH /api/inference/images/gallery/{image_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_delete`].
    pub fn image_update(
        &self,
        key: &ApiKey,
        image: &str,
        flags: Flags,
    ) -> Result<Request, BuildRefused> {
        self.send_json(Route::ImageUpdate, key, &[("image_id", image)], &flags)
    }

    /// `GET /api/inference/images/gallery/{image_id}/file`: PNG, or a WebP
    /// thumbnail `thumb` pixels wide.
    ///
    /// # Errors
    ///
    /// As [`Client::image_delete`].
    pub fn image_file(
        &self,
        key: &ApiKey,
        image: &str,
        thumb: Option<u32>,
    ) -> Result<Request, BuildRefused> {
        Ok(self
            .read_at(
                Route::ImageFile,
                key,
                &[("image_id", image)],
                Query::new().num("thumb", thumb),
            )?
            .accepting("image/*"))
    }

    /// `GET /api/inference/images/gallery/{image_id}/signed-url`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_delete`].
    pub fn image_signed_url(&self, key: &ApiKey, image: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ImageSignedUrl,
            key,
            &[("image_id", image)],
            Query::new(),
        )
    }

    /// `GET /api/inference/images/gallery/{image_id}/file-signed`: the
    /// picture through its link; no key goes with it. Take the link with
    /// [`crate::audio::SignedUrl::link`] and the prefix
    /// `/api/inference/images/gallery/`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::BadMedia`] for a link to another route.
    pub fn image_file_signed(&self, link: &SignedLink) -> Result<Request, BuildRefused> {
        self.signed(
            Route::ImageFileSigned,
            "/api/inference/images/gallery/",
            link,
        )
        .map(|r| r.accepting("image/png"))
    }

    /// `POST /api/inference/images/gallery/{image_id}/move`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_delete`].
    pub fn image_move(
        &self,
        key: &ApiKey,
        image: &str,
        after: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "after_id": after });
        self.send_json(Route::ImageMove, key, &[("image_id", image)], &body)
    }

    /// `POST /api/inference/images/gallery/{image_id}/project`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_delete`].
    pub fn image_to_project(
        &self,
        key: &ApiKey,
        image: &str,
        project: &str,
    ) -> Result<Request, BuildRefused> {
        if project.is_empty() {
            return Err(BuildRefused::BadPart);
        }
        let body = serde_json::json!({ "project_id": project });
        self.send_json(Route::ImageToProject, key, &[("image_id", image)], &body)
    }

    /// `GET /api/inference/images/prompt-upsampler/status`, for a family
    /// when given.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn prompt_enhancer_status(
        &self,
        key: &ApiKey,
        family: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::PromptEnhancerStatus,
            key,
            &[],
            Query::new().opt("family", family),
        )
    }

    /// `POST /api/inference/images/prompt-upsampler/download`: the owner
    /// only; a token goes in its header.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn prompt_enhancer_download(
        &self,
        key: &ApiKey,
        family: Option<&str>,
        token: Option<&HfToken>,
    ) -> Result<Request, BuildRefused> {
        let request = self.call(
            Route::PromptEnhancerDownload,
            Some(key),
            &[],
            Query::new().opt("family", family),
            json_body(&serde_json::json!({})),
        )?;
        Ok(with_token(request, token))
    }

    /// `POST /api/inference/images/prompt-upsampler/cancel`: the owner
    /// only.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn prompt_enhancer_cancel(
        &self,
        key: &ApiKey,
        family: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        self.call(
            Route::PromptEnhancerCancel,
            Some(key),
            &[],
            Query::new().opt("family", family),
            None,
        )
    }

    /// `POST /api/inference/images/prompt-upsampler/preview`: the longer
    /// prompt the enhancer would write.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`], and [`BuildRefused::BadMedia`] for
    /// an empty prompt.
    pub fn prompt_enhancer_preview(
        &self,
        key: &ApiKey,
        prompt: &str,
        family: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        if prompt.is_empty() {
            return Err(BuildRefused::BadMedia("a prompt"));
        }
        let body = serde_json::json!({ "prompt": prompt, "family": family });
        self.send_json(Route::PromptEnhancerPreview, key, &[], &body)
    }

    /// `POST /api/inference/images/prompt-upsampler/release`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn prompt_enhancer_release(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.call(
            Route::PromptEnhancerRelease,
            Some(key),
            &[],
            Query::new(),
            None,
        )
    }

    /// `POST /api/inference/images/prompt-upsampler/warm`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn prompt_enhancer_warm(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.call(
            Route::PromptEnhancerWarm,
            Some(key),
            &[],
            Query::new(),
            None,
        )
    }

    /// `GET /api/inference/images/queue`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn image_queue(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ImageQueue, key, &[], Query::new())
    }

    /// `POST /api/inference/images/queue`: runs on the loaded model, one
    /// job at a time.
    ///
    /// # Errors
    ///
    /// As [`Client::image_generate`].
    pub fn image_enqueue(
        &self,
        key: &ApiKey,
        image: &ImageRequest,
    ) -> Result<Request, BuildRefused> {
        never_sent(&image.more)?;
        if let Some(why) = image.refusal() {
            return Err(BuildRefused::BadMedia(why));
        }
        self.send_json(Route::ImageEnqueue, key, &[], image)
    }

    /// `DELETE /api/inference/images/queue`: the caller's waiting and
    /// finished jobs; a running one finishes.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn image_queue_clear(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ImageQueueClear, key, &[], Query::new())
    }

    /// `POST /api/inference/images/queue/{job_id}/cancel`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_delete`].
    pub fn image_queue_cancel(&self, key: &ApiKey, job: &str) -> Result<Request, BuildRefused> {
        self.call(
            Route::ImageQueueCancel,
            Some(key),
            &[("job_id", job)],
            Query::new(),
            None,
        )
    }

    /// `POST /api/inference/images/queue/{job_id}/move`: to place `index`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_delete`].
    pub fn image_queue_move(
        &self,
        key: &ApiKey,
        job: &str,
        index: u32,
    ) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "index": index });
        self.send_json(Route::ImageQueueMove, key, &[("job_id", job)], &body)
    }

    /// `POST /api/inference/images/segment`: a mask of what `prompt` names
    /// in `image` (a base64 data URL).
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`], and [`BuildRefused::BadMedia`] for
    /// an empty picture or prompt, or a threshold outside 0 to 1.
    pub fn image_segment(
        &self,
        key: &ApiKey,
        image: &str,
        prompt: &str,
        threshold: f64,
    ) -> Result<Request, BuildRefused> {
        if image.is_empty()
            || image.len() > 32 * 1024 * 1024
            || prompt.is_empty()
            || prompt.chars().count() > 2000
            || !(0.0..=1.0).contains(&threshold)
        {
            return Err(BuildRefused::BadMedia(
                "a picture, a prompt and a threshold from 0 to 1",
            ));
        }
        let body = serde_json::json!({ "image": image, "prompt": prompt, "threshold": threshold });
        self.send_json(Route::ImageSegment, key, &[], &body)
    }

    /// `GET /api/inference/images/segment/status`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn segmenter_status(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::SegmenterStatus, key, &[], Query::new())
    }

    /// `POST /api/inference/images/segment/download`: the owner only; a
    /// token goes in its header.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn segmenter_download(
        &self,
        key: &ApiKey,
        token: Option<&HfToken>,
    ) -> Result<Request, BuildRefused> {
        let request = self.send_json(Route::SegmenterDownload, key, &[], &serde_json::json!({}))?;
        Ok(with_token(request, token))
    }

    /// `POST /api/inference/images/segment/cancel`: the owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn segmenter_cancel(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.call(Route::SegmenterCancel, Some(key), &[], Query::new(), None)
    }

    /// `POST /api/inference/images/segment/release`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn segmenter_release(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.call(Route::SegmenterRelease, Some(key), &[], Query::new(), None)
    }

    /// `POST /api/inference/search-images/lookup`: one web picture for
    /// each of one to five subjects, fetched by Studio.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`], and [`BuildRefused::BadMedia`] for
    /// no subjects or more than five.
    pub fn search_images(&self, key: &ApiKey, subjects: &[&str]) -> Result<Request, BuildRefused> {
        if !(1..=5).contains(&subjects.len()) {
            return Err(BuildRefused::BadMedia("one to five subjects"));
        }
        let body = serde_json::json!({ "subjects": subjects });
        self.send_json(Route::SearchImages, key, &[], &body)
    }

    /// `GET /api/inference/search-images/{image_id}`: a found picture's
    /// thumbnail.
    ///
    /// # Errors
    ///
    /// As [`Client::image_delete`].
    pub fn search_image(&self, key: &ApiKey, image: &str) -> Result<Request, BuildRefused> {
        Ok(self
            .read_at(
                Route::SearchImage,
                key,
                &[("image_id", image)],
                Query::new(),
            )?
            .accepting("image/jpeg"))
    }

    /// `GET /api/models/diffusion-loras`, for a family when given.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn diffusion_loras(
        &self,
        key: &ApiKey,
        family: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::DiffusionLoras,
            key,
            &[],
            Query::new().opt("family", family),
        )
    }

    /// `GET /api/models/diffusion-controlnets`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn diffusion_controlnets(
        &self,
        key: &ApiKey,
        family: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::DiffusionControlnets,
            key,
            &[],
            Query::new().opt("family", family),
        )
    }

    /// `GET /api/models/diffusion-embeddings`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn diffusion_embeddings(
        &self,
        key: &ApiKey,
        family: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::DiffusionEmbeddings,
            key,
            &[],
            Query::new().opt("family", family),
        )
    }

    /// `GET /api/settings/chat-background/image`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn chat_background_image(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        Ok(self
            .read_at(Route::ChatBackgroundImage, key, &[], Query::new())?
            .accepting("image/*"))
    }

    /// `PUT /api/settings/chat-background/image`: the picture's own bytes.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`], and [`BuildRefused::BadMedia`] for
    /// an empty picture or one over 20 MB.
    pub fn chat_background_image_save(
        &self,
        key: &ApiKey,
        picture: &[u8],
    ) -> Result<Request, BuildRefused> {
        if picture.is_empty() || picture.len() > BACKGROUND_LIMIT {
            return Err(BuildRefused::BadMedia("a picture of up to 20 MB"));
        }
        self.call(
            Route::ChatBackgroundImageSave,
            Some(key),
            &[],
            Query::new(),
            Some((picture.to_vec(), "application/octet-stream".to_owned())),
        )
    }

    /// `GET /api/settings/chat-image-swap`: the owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn chat_image_swap(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ChatImageSwap, key, &[], Query::new())
    }

    /// `PUT /api/settings/chat-image-swap`: the owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn chat_image_swap_save(
        &self,
        key: &ApiKey,
        enabled: bool,
    ) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "enabled": enabled });
        self.send_json(Route::ChatImageSwapSave, key, &[], &body)
    }

    /// `GET /api/settings/diffusion-accelerator-fallback`: the owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn accelerator_fallback(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::AcceleratorFallback, key, &[], Query::new())
    }

    /// `DELETE /api/settings/diffusion-accelerator-fallback`: forget the
    /// failures, so the faster engine is tried again. The owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn accelerator_fallback_clear(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::AcceleratorFallbackClear, key, &[], Query::new())
    }

    /// `GET /api/settings/generation-presets/image`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn image_presets(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ImagePresets, key, &[], Query::new())
    }

    /// `PUT /api/settings/generation-presets/image`: the preset chosen and
    /// the settings now.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`], and [`BuildRefused::BadMedia`] for
    /// a name or settings Studio refuses.
    pub fn image_presets_save(
        &self,
        key: &ApiKey,
        active: &str,
        current: &ImagePresetParams,
    ) -> Result<Request, BuildRefused> {
        preset_name(active)?;
        image_params(current)?;
        let body = serde_json::json!({ "activePreset": active, "currentParams": current });
        self.send_json(Route::ImagePresetsSave, key, &[], &body)
    }

    /// `PUT /api/settings/generation-presets/image/custom`: save a named
    /// preset.
    ///
    /// # Errors
    ///
    /// As [`Client::image_presets_save`].
    pub fn image_preset_save(
        &self,
        key: &ApiKey,
        preset: &Preset<ImagePresetParams>,
    ) -> Result<Request, BuildRefused> {
        preset_name(&preset.name)?;
        image_params(&preset.params)?;
        self.send_json(Route::ImagePresetSave, key, &[], preset)
    }

    /// `POST /api/train/diffusion/dataset`: pictures, clips and caption
    /// files into the dataset folder `name`, made when new.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`], [`BuildRefused::BadPart`] for a
    /// name that is not one path step, and [`BuildRefused::BadMedia`] for
    /// no files or an empty one.
    pub fn diffusion_dataset_upload(
        &self,
        key: &ApiKey,
        name: &str,
        files: &[(&str, &[u8])],
        create_only: bool,
    ) -> Result<Request, BuildRefused> {
        one_step(name)?;
        if files.is_empty() || files.iter().any(|(_, bytes)| bytes.is_empty()) {
            return Err(BuildRefused::BadMedia("files that are not empty"));
        }
        let form = files
            .iter()
            .fold(Form::new().text("name", name), |form, (file, bytes)| {
                form.file("files", file, bytes)
            })
            .text("create_only", if create_only { "true" } else { "false" })
            .finish();
        self.call(
            Route::DiffusionDatasetUpload,
            Some(key),
            &[],
            Query::new(),
            Some(form),
        )
    }

    /// `GET /api/train/diffusion/dataset-examples`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn diffusion_dataset_examples(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::DiffusionDatasetExamples, key, &[], Query::new())
    }

    /// `POST /api/train/diffusion/dataset/import-example`: into a folder
    /// named `name`, or the example's own name.
    ///
    /// # Errors
    ///
    /// As [`Client::diffusion_dataset_upload`].
    pub fn diffusion_dataset_import(
        &self,
        key: &ApiKey,
        example: &str,
        name: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        if example.is_empty() {
            return Err(BuildRefused::BadPart);
        }
        if let Some(name) = name {
            one_step(name)?;
        }
        let body = serde_json::json!({ "id": example, "name": name });
        self.send_json(Route::DiffusionDatasetImport, key, &[], &body)
    }

    /// `GET /api/train/diffusion/dataset/{name}/images`.
    ///
    /// # Errors
    ///
    /// As [`Client::diffusion_dataset_upload`].
    pub fn diffusion_images(&self, key: &ApiKey, name: &str) -> Result<Request, BuildRefused> {
        one_step(name)?;
        self.read_at(Route::DiffusionImages, key, &[("name", name)], Query::new())
    }

    /// `GET /api/train/diffusion/dataset/{name}/image/{filename}`, or a
    /// small JPEG `thumb` pixels wide.
    ///
    /// # Errors
    ///
    /// As [`Client::diffusion_dataset_upload`], for the file name too.
    pub fn diffusion_image(
        &self,
        key: &ApiKey,
        name: &str,
        file: &str,
        thumb: Option<u32>,
    ) -> Result<Request, BuildRefused> {
        one_step(name)?;
        one_step(file)?;
        Ok(self
            .read_at(
                Route::DiffusionImage,
                key,
                &[("name", name), ("filename", file)],
                Query::new().num("thumb", thumb),
            )?
            .accepting("image/*"))
    }

    /// `DELETE /api/train/diffusion/dataset/{name}/image/{filename}`: the
    /// picture and its caption.
    ///
    /// # Errors
    ///
    /// As [`Client::diffusion_image`].
    pub fn diffusion_image_delete(
        &self,
        key: &ApiKey,
        name: &str,
        file: &str,
    ) -> Result<Request, BuildRefused> {
        one_step(name)?;
        one_step(file)?;
        self.read_at(
            Route::DiffusionImageDelete,
            key,
            &[("name", name), ("filename", file)],
            Query::new(),
        )
    }

    /// `PUT /api/train/diffusion/dataset/{name}/caption/{filename}`: set
    /// the caption, or clear it with `""`.
    ///
    /// # Errors
    ///
    /// As [`Client::diffusion_image`].
    pub fn diffusion_caption(
        &self,
        key: &ApiKey,
        name: &str,
        file: &str,
        caption: &str,
    ) -> Result<Request, BuildRefused> {
        one_step(name)?;
        one_step(file)?;
        let body = serde_json::json!({ "caption": caption });
        self.send_json(
            Route::DiffusionCaption,
            key,
            &[("name", name), ("filename", file)],
            &body,
        )
    }

    /// `GET /api/train/diffusion/info`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn diffusion_train_info(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::DiffusionTrainInfo, key, &[], Query::new())
    }

    /// `POST /api/train/diffusion/start`, with a Hugging Face token in
    /// the body when given (the start reads it only there).
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`], [`BuildRefused::BadTraining`] with
    /// why Studio would refuse it, and [`BuildRefused::NotSent`] for a
    /// token in [`DiffusionTraining::more`].
    pub fn diffusion_train_start(
        &self,
        key: &ApiKey,
        training: &DiffusionTraining,
        token: Option<&HfToken>,
    ) -> Result<Request, BuildRefused> {
        never_sent(&training.more)?;
        if let Some(why) = training.refusal() {
            return Err(BuildRefused::BadTraining(why));
        }
        let mut body = serde_json::to_value(training).unwrap_or_default();
        if let Some(token) = token {
            body["hf_token"] = Value::String(token.text().to_owned());
        }
        self.send_json(Route::DiffusionTrainStart, key, &[], &body)
    }

    /// `GET /api/train/diffusion/status`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn diffusion_train_status(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::DiffusionTrainStatus, key, &[], Query::new())
    }

    /// `POST /api/train/diffusion/stop`, keeping the LoRA when `save`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn diffusion_train_stop(&self, key: &ApiKey, save: bool) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "save": save });
        self.send_json(Route::DiffusionTrainStop, key, &[], &body)
    }

    /// `GET /api/train/diffusion/runs`, up to `limit`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`].
    pub fn diffusion_runs(&self, key: &ApiKey, limit: u32) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::DiffusionRuns,
            key,
            &[],
            Query::new().num("limit", Some(limit)),
        )
    }

    /// `GET /api/train/diffusion/runs/{job_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::image_delete`].
    pub fn diffusion_run(&self, key: &ApiKey, job: &str) -> Result<Request, BuildRefused> {
        self.read_at(Route::DiffusionRun, key, &[("job_id", job)], Query::new())
    }

    /// `GET /api/train/diffusion/runs/{job_id}/sample?path=`: a preview
    /// picture the run listed.
    ///
    /// # Errors
    ///
    /// As [`Client::image_delete`].
    pub fn diffusion_run_sample(
        &self,
        key: &ApiKey,
        job: &str,
        path: &str,
    ) -> Result<Request, BuildRefused> {
        Ok(self
            .read_at(
                Route::DiffusionRunSample,
                key,
                &[("job_id", job)],
                Query::new().text("path", path),
            )?
            .accepting("image/png"))
    }

    /// `POST /api/export/export/diffusion-lora`: copy a trained image LoRA
    /// into a folder on Studio's computer.
    ///
    /// # Errors
    ///
    /// As [`Client::image_batch_race`], and [`BuildRefused::BadMedia`] for
    /// an empty id or folder.
    pub fn export_diffusion_lora(
        &self,
        key: &ApiKey,
        lora: &str,
        save_directory: &str,
    ) -> Result<Request, BuildRefused> {
        if lora.is_empty() || save_directory.trim().is_empty() {
            return Err(BuildRefused::BadMedia("a LoRA and a folder"));
        }
        let body = serde_json::json!({ "lora_id": lora, "save_directory": save_directory });
        self.send_json(Route::ExportDiffusionLora, key, &[], &body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studios_picture_rules_are_checked_first() {
        assert_eq!(ImageRequest::new("a chart").refusal(), None);
        let mut odd = ImageRequest::new("a chart");
        odd.width = 1000;
        assert!(odd.refusal().is_some());
        let mut big = ImageRequest::new("a chart");
        big.batch_size = 33;
        assert!(big.refusal().is_some());
        let mut seed = ImageRequest::new("a chart");
        seed.seed = Some(1 << 53);
        assert!(seed.refusal().is_some());
    }

    #[test]
    fn a_dataset_name_is_one_path_step() {
        assert!(one_step("charts").is_ok());
        for bad in ["", ".", "..", "a/b", "a\\b"] {
            assert!(one_step(bad).is_err(), "{bad}");
        }
    }
}
