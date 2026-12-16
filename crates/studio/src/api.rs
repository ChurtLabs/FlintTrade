//! The wire types of the Studio routes FlintTrade uses, at the pinned commit.
//!
//! Each type carries only the fields FlintTrade reads or sends. Studio adds
//! fields over time, so answers are read without refusing unknown fields;
//! a field FlintTrade relies on is required, so an answer that lost it fails
//! to read instead of being taken as empty. The shapes come from
//! `studio/backend/models/inference.py`, `studio/backend/models/training.py`
//! and `studio/backend/main.py` at [`crate::pin::UNSLOTH_COMMIT`].

use serde::{Deserialize, Serialize};

/// What `service` says in a Studio liveness or health answer.
pub const SERVICE_NAME: &str = "Unsloth UI Backend";

/// `GET /api/liveness`, which needs no key.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Liveness {
    /// `alive` while the server answers.
    pub status: String,
    /// [`SERVICE_NAME`] for Studio.
    pub service: String,
    /// The desktop protocol version.
    #[serde(default)]
    pub desktop_protocol_version: Option<u32>,
    /// An id for the Studio home this server runs from.
    #[serde(default)]
    pub studio_root_id: Option<String>,
}

impl Liveness {
    /// Whether this is a live Studio, not another program on the port.
    #[must_use]
    pub fn is_live_studio(&self) -> bool {
        self.status == "alive" && self.service == SERVICE_NAME
    }
}

/// `GET /api/health`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Health {
    /// `healthy` while the backend is ready.
    pub status: String,
    /// [`SERVICE_NAME`] for Studio.
    pub service: String,
    /// Whether this install has no PyTorch, so it can chat but not train.
    #[serde(default = "yes")]
    pub chat_only: bool,
}

const fn yes() -> bool {
    true
}

/// `GET /v1/models`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ModelList {
    /// The models on this computer, loaded or not.
    pub data: Vec<ModelEntry>,
}

/// One model in [`ModelList`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ModelEntry {
    /// The id to chat with or load.
    pub id: String,
    /// `unsloth-studio`.
    #[serde(default)]
    pub owned_by: Option<String>,
    /// Whether it is in memory now.
    #[serde(default)]
    pub loaded: bool,
    /// The quantisation, for a GGUF model.
    #[serde(default)]
    pub quant: Option<String>,
}

/// Who wrote a chat message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Instructions to the model.
    System,
    /// The user.
    User,
    /// The model.
    Assistant,
    /// A tool's result.
    Tool,
    /// Developer instructions.
    Developer,
}

/// One message sent to the model: text only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChatMessage {
    /// Who wrote it.
    pub role: Role,
    /// What it says.
    pub content: String,
}

/// `POST /v1/chat/completions`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ChatRequest {
    /// The model's id from [`ModelList`].
    pub model: String,
    /// The conversation so far.
    pub messages: Vec<ChatMessage>,
    /// Whether the answer is streamed as server-sent events.
    pub stream: bool,
    /// Sampling temperature; Studio's default when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    /// Nucleus sampling; Studio's default when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f64>,
    /// The longest answer in tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
}

/// Why the model stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FinishReason {
    /// It finished.
    Stop,
    /// It reached `max_tokens` or its context.
    Length,
    /// It asked for a tool.
    ToolCalls,
    /// A filter stopped it.
    ContentFilter,
    /// It asked for a function (older form).
    FunctionCall,
}

/// Token counts, approximate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
pub struct Usage {
    /// Tokens in the prompt.
    #[serde(default)]
    pub prompt_tokens: u64,
    /// Tokens in the answer.
    #[serde(default)]
    pub completion_tokens: u64,
    /// Both.
    #[serde(default)]
    pub total_tokens: u64,
}

/// A whole chat answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ChatCompletion {
    /// The answer's id.
    pub id: String,
    /// The model that answered.
    pub model: String,
    /// The answers; Studio sends one.
    pub choices: Vec<CompletionChoice>,
    /// Token counts.
    #[serde(default)]
    pub usage: Usage,
}

impl ChatCompletion {
    /// The first answer's text, if it has any.
    #[must_use]
    pub fn text(&self) -> Option<&str> {
        self.choices.first()?.message.content.as_deref()
    }
}

/// One answer in a [`ChatCompletion`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CompletionChoice {
    /// Its position.
    #[serde(default)]
    pub index: u32,
    /// The message.
    pub message: CompletionMessage,
    /// Why it stopped.
    pub finish_reason: FinishReason,
}

/// The model's message in a whole answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CompletionMessage {
    /// Always the assistant.
    pub role: Role,
    /// The text; absent on a turn that only asks for tools.
    #[serde(default)]
    pub content: Option<String>,
    /// The model's reasoning, for models that show it.
    #[serde(default)]
    pub reasoning_content: Option<String>,
}

/// One streamed piece of a chat answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ChatChunk {
    /// The answer's id, the same in every piece.
    pub id: String,
    /// The model that answers.
    pub model: String,
    /// The pieces; Studio sends one.
    pub choices: Vec<ChunkChoice>,
    /// Token counts, on the last piece when asked for.
    #[serde(default)]
    pub usage: Option<Usage>,
}

/// One piece in a [`ChatChunk`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ChunkChoice {
    /// Its position.
    #[serde(default)]
    pub index: u32,
    /// What it adds.
    pub delta: Delta,
    /// Why it stopped, on the last piece.
    #[serde(default)]
    pub finish_reason: Option<FinishReason>,
}

/// What a piece adds to the answer.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct Delta {
    /// The role, on the first piece.
    #[serde(default)]
    pub role: Option<Role>,
    /// More text.
    #[serde(default)]
    pub content: Option<String>,
    /// More reasoning.
    #[serde(default)]
    pub reasoning_content: Option<String>,
}

/// `POST /api/inference/load`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LoadRequest {
    /// The model's id or folder.
    pub model_path: String,
    /// The context length; 0 lets llama.cpp choose.
    pub max_seq_length: u32,
    /// Whether to load in 4-bit.
    pub load_in_4bit: bool,
    /// The GGUF quantisation to load, such as `Q4_K_M`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gguf_variant: Option<String>,
}

/// The answer to [`LoadRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LoadResponse {
    /// The load's status.
    pub status: String,
    /// The loaded model's id.
    pub model: String,
    /// Its name to show.
    pub display_name: String,
    /// Whether it is a GGUF model.
    #[serde(default)]
    pub is_gguf: bool,
    /// Whether it is a LoRA adapter.
    #[serde(default)]
    pub is_lora: bool,
    /// A warning that the model loaded but will be slow, or a smaller
    /// quantisation was loaded.
    #[serde(default)]
    pub memory_warning: Option<String>,
}

/// `POST /api/inference/unload`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnloadRequest {
    /// The model to unload.
    pub model_path: String,
}

/// `GET /api/inference/status`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct InferenceStatus {
    /// The model chat goes to.
    #[serde(default)]
    pub active_model: Option<String>,
    /// Models loading now.
    #[serde(default)]
    pub loading: Vec<String>,
    /// Models in memory.
    #[serde(default)]
    pub loaded: Vec<String>,
}

/// How a model is trained.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrainingType {
    /// LoRA, or QLoRA when loaded in 4-bit.
    #[serde(rename = "LoRA/QLoRA")]
    Lora,
    /// Every weight.
    #[serde(rename = "Full Finetuning")]
    Full,
    /// Continued pretraining.
    #[serde(rename = "Continued Pretraining")]
    ContinuedPretraining,
}

/// `POST /api/train/start`: the fields FlintTrade sets. Studio's defaults
/// stand for the rest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TrainingStartRequest {
    /// The base model.
    pub model_name: String,
    /// How it is trained.
    pub training_type: TrainingType,
    /// The dataset's format, as Studio names it.
    pub format_type: String,
    /// Dataset files Studio holds, by its handles.
    pub local_datasets: Vec<String>,
    /// A Hugging Face dataset instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hf_dataset: Option<String>,
    /// The project the run is filed under.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    /// FlintTrade's id for this request, so a retried start is not a second
    /// run.
    pub start_request_id: String,
    /// Epochs.
    pub num_epochs: u32,
    /// The learning rate, as text (`2e-4`).
    pub learning_rate: String,
    /// Batch size.
    pub batch_size: u32,
    /// Sequence length.
    pub max_seq_length: u32,
    /// Whether to load in 4-bit.
    pub load_in_4bit: bool,
    /// LoRA rank.
    pub lora_r: u32,
    /// LoRA alpha.
    pub lora_alpha: u32,
    /// Whether this trains a decision model (Laya or Clef).
    pub is_decision: bool,
}

/// The first status of a training job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StartStatus {
    /// Starting.
    Pending,
    /// Waiting for another run.
    Queued,
    /// Refused.
    Error,
}

/// The answer to [`TrainingStartRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TrainingJobResponse {
    /// The job's id.
    pub job_id: String,
    /// Its first status.
    pub status: StartStatus,
    /// What to show.
    pub message: String,
    /// Why, when refused.
    #[serde(default)]
    pub error: Option<String>,
    /// A stable code, when refused.
    #[serde(default)]
    pub error_code: Option<String>,
}

/// Where a training run is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrainingPhase {
    /// No run.
    Idle,
    /// Loading the model.
    LoadingModel,
    /// Loading the dataset.
    LoadingDataset,
    /// Configuring.
    Configuring,
    /// Training.
    Training,
    /// Saving.
    Finalizing,
    /// Done.
    Completed,
    /// Failed.
    Error,
    /// Stopped by the user.
    Stopped,
}

impl TrainingPhase {
    /// Whether the run has ended, however it ended.
    #[must_use]
    pub const fn is_over(self) -> bool {
        matches!(
            self,
            Self::Idle | Self::Completed | Self::Error | Self::Stopped
        )
    }
}

/// `GET /api/train/status`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TrainingStatus {
    /// The job's id.
    pub job_id: String,
    /// The start request this run came from.
    #[serde(default)]
    pub start_request_id: Option<String>,
    /// Where the run is.
    pub phase: TrainingPhase,
    /// Whether the training loop is running.
    pub is_training_running: bool,
    /// What to show.
    pub message: String,
    /// Why, when the phase is `error`.
    #[serde(default)]
    pub error: Option<String>,
    /// Warnings that did not stop it.
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// `POST /api/train/stop`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StopRequest {
    /// The job FlintTrade means to stop, so a newer run is never stopped by
    /// mistake.
    pub expected_job_id: String,
    /// Whether to save the model so far.
    pub save: bool,
}

/// The `detail` of an error answer, as FastAPI sends it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ErrorBody {
    /// A text, or a list or object that is shown as JSON.
    pub detail: serde_json::Value,
}
