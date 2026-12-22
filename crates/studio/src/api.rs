//! The wire types of the Studio routes FlintTrade uses, at the pinned commit.
//!
//! Each type carries only the fields FlintTrade reads or sends. Studio adds
//! fields over time, so answers are read without refusing unknown fields;
//! a field FlintTrade relies on is required, so an answer that lost it fails
//! to read instead of being taken as empty. Every enum read from Studio has
//! an `Unknown` catch-all: a newer Studio that sends a value FlintTrade does
//! not know yet (a training phase, a status) must not make the whole answer
//! unreadable. The shapes come from
//! `studio/backend/models/inference.py`, `models/training.py`,
//! `models/responses.py`, `hub/schemas/datasets.py`,
//! `utils/hardware/hardware.py` and `main.py` at
//! [`crate::pin::UNSLOTH_COMMIT`].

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

/// `GET /api/health`. Studio answers it with or without a key, and a bad
/// key is not refused here: it only gets the shorter answer, without the
/// versions. So a key is checked elsewhere ([`crate::keys::check_full_key`]).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Health {
    /// `healthy` while the backend is ready.
    pub status: String,
    /// [`SERVICE_NAME`] for Studio.
    pub service: String,
    /// Whether this install has no PyTorch, so it can chat but not train.
    /// Reads true until the hardware is detected
    /// ([`Health::hardware_detecting`]).
    #[serde(default = "yes")]
    pub chat_only: bool,
    /// Set while Studio is still detecting the hardware: `chat_only` is
    /// then a default, not a measurement.
    #[serde(default)]
    pub hardware_detecting: bool,
    /// The Unsloth package version (`2026.12.14`); with a key only.
    #[serde(default)]
    pub version: Option<String>,
    /// Studio's release (`v0.1.940-beta`, `dev`, or `GitHub <branch>` for
    /// a source checkout); with a key only.
    #[serde(default)]
    pub studio_version: Option<String>,
    /// Why it is chat only (`no_gpu`, `no_torch`, ...); with a key only.
    #[serde(default)]
    pub chat_only_reason: Option<String>,
    /// `windows`, `mac` or `linux`; with a key only.
    #[serde(default)]
    pub device_type: Option<String>,
    /// Whether Studio's server tools are paused; with a key only.
    #[serde(default)]
    pub tool_calls_paused: Option<bool>,
    /// Whether Studio itself serves https; with a key only.
    #[serde(default)]
    pub secure: Option<bool>,
}

impl Health {
    /// Whether the answer carried the parts only a key gets: a key that
    /// Studio took, or none.
    #[must_use]
    pub const fn with_key(&self) -> bool {
        self.version.is_some() || self.studio_version.is_some()
    }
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
    /// A role a newer Studio sends that FlintTrade does not know. Never
    /// sent.
    #[serde(other, skip_serializing)]
    Unknown,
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
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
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
    /// Top-k sampling; Studio's default when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_k: Option<i32>,
    /// Min-p sampling; Studio's default when absent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_p: Option<f64>,
    /// A fixed seed, so the same question gets the same answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<i64>,
    /// Text that ends the answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop: Option<Vec<String>>,
    /// Ask for JSON, or JSON that follows a schema.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_format: Option<ResponseFormat>,
    /// Whether a thinking model thinks first. A schema answer wants
    /// `false`: the grammar applies from the first token.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enable_thinking: Option<bool>,
    /// An id to stop this answer with `POST /api/inference/cancel`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancel_id: Option<String>,
}

impl ChatRequest {
    /// A whole answer that must be JSON following `schema`, repeatable:
    /// temperature 0, a fixed seed and no thinking. Check
    /// [`ChatCompletion`]'s finish reason is `stop` and parse the JSON:
    /// `max_tokens` can still cut it.
    #[must_use]
    pub fn strict_json(
        model: String,
        messages: Vec<ChatMessage>,
        name: &str,
        schema: serde_json::Value,
        seed: i64,
    ) -> Self {
        Self {
            model,
            messages,
            temperature: Some(0.0),
            top_p: Some(1.0),
            top_k: Some(1),
            seed: Some(seed),
            enable_thinking: Some(false),
            response_format: Some(ResponseFormat::JsonSchema {
                json_schema: JsonSchema {
                    name: name.to_owned(),
                    schema,
                    strict: true,
                },
            }),
            ..Self::default()
        }
    }
}

/// A chat answer's shape.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ResponseFormat {
    /// Any JSON object.
    JsonObject,
    /// JSON that follows a schema.
    JsonSchema {
        /// The schema.
        json_schema: JsonSchema,
    },
}

/// A JSON schema for [`ResponseFormat::JsonSchema`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JsonSchema {
    /// Its name.
    pub name: String,
    /// The schema.
    pub schema: serde_json::Value,
    /// Follow it exactly.
    pub strict: bool,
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
    /// A reason a newer Studio sends that FlintTrade does not know.
    #[serde(other)]
    Unknown,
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
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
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
    /// `auto`, or `manual` with [`Self::gpu_layers`]: `manual` with 0
    /// layers runs on the processor only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_memory_mode: Option<String>,
    /// How many layers go on the graphics card, with `manual`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_layers: Option<i32>,
    /// Parallel reply slots, 1 to 64; Studio's default is 4.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub n_parallel: Option<u32>,
    /// A smaller KV cache, such as `q8_0`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_type_kv: Option<String>,
    /// An id for this attempt, so an unload can cancel only it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_request_id: Option<String>,
    /// Stop running chats first; Studio answers 409 without it while any
    /// run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub force_cancel_active: Option<bool>,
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
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct UnloadRequest {
    /// The model to unload.
    pub model_path: String,
    /// Cancel only this load attempt, never a loaded model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancel_load_request_id: Option<String>,
    /// Stop running chats first.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub force_cancel_active: Option<bool>,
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

/// `POST /api/train/start`: the fields FlintTrade sets.
///
/// Every hyper-parameter is optional and left out when `None`, because
/// Studio tells a field the caller sent from one it left out: for a decision
/// model it fills the ones left out from the checkpoint's own recipe (and
/// 2.5e-5 as the learning rate of a full fine-tune), and it refuses QLoRA
/// only when `load_in_4bit` was sent. Left out, a field takes Studio's model
/// default: 1 epoch, `2e-4`, batch 1, 2048 tokens, 4-bit, rank 16, alpha 16.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TrainingStartRequest {
    /// The base model: a Hugging Face id or a folder Studio can read.
    pub model_name: String,
    /// How it is trained.
    pub training_type: TrainingType,
    /// The dataset's format, as Studio names it: `auto`, `alpaca`,
    /// `sharegpt`, `chatml` or `raw`.
    pub format_type: String,
    /// Dataset files Studio holds: the `stored_path` of an upload.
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
    /// Whether this trains a decision model (Laya or Clef).
    pub is_decision: bool,
    /// The checkpoint folder of a decision model repo that holds several.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_subfolder: Option<String>,
    /// Epochs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub num_epochs: Option<u32>,
    /// The learning rate, as text (`2e-4`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub learning_rate: Option<String>,
    /// Batch size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_size: Option<u32>,
    /// Gradient accumulation steps.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gradient_accumulation_steps: Option<u32>,
    /// Sequence length.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_seq_length: Option<u32>,
    /// A step limit in place of the epochs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_steps: Option<u32>,
    /// Whether to load in 4-bit: QLoRA under [`TrainingType::Lora`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_in_4bit: Option<bool>,
    /// LoRA rank.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lora_r: Option<u32>,
    /// LoRA alpha.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lora_alpha: Option<u32>,
    /// A preference or reward method on top of LoRA: DPO, ORPO, KTO or
    /// GRPO. Studio trains these as LoRA only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rl_method: Option<RlMethod>,
    /// GRPO's settings, with [`RlMethod::Grpo`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grpo: Option<GrpoSettings>,
    /// The preference columns and loss, with DPO, ORPO or KTO.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preference: Option<PreferenceSettings>,
    /// Whether this trains an embedding model (sentence-transformers).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub is_embedding: bool,
    /// The run folder to go on from: the `output_dir` of a past run whose
    /// [`TrainingRunSummary::can_resume`] is true. Studio refuses it for a
    /// decision model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resume_from_checkpoint: Option<String>,
}

impl TrainingStartRequest {
    /// A LoRA start with Studio's defaults for everything left out.
    #[must_use]
    pub fn new(model_name: String, start_request_id: String) -> Self {
        Self {
            model_name,
            training_type: TrainingType::Lora,
            format_type: defaults::FORMAT_TYPE.to_owned(),
            local_datasets: Vec::new(),
            hf_dataset: None,
            project_name: None,
            start_request_id,
            is_decision: false,
            model_subfolder: None,
            num_epochs: None,
            learning_rate: None,
            batch_size: None,
            gradient_accumulation_steps: None,
            max_seq_length: None,
            max_steps: None,
            load_in_4bit: None,
            lora_r: None,
            lora_alpha: None,
            rl_method: None,
            grpo: None,
            preference: None,
            is_embedding: false,
            resume_from_checkpoint: None,
        }
    }

    /// Why Studio would refuse the start, checked before it is sent: GRPO
    /// needs `batch_size x gradient_accumulation_steps` to divide by its
    /// number of generations, KTO a batch of at least 2, the preference and
    /// reward methods LoRA, and a decision model cannot be resumed or
    /// trained as embeddings.
    #[must_use]
    pub fn refusal(&self) -> Option<&'static str> {
        let batch = self.batch_size.unwrap_or(defaults::BATCH_SIZE);
        let steps = self
            .gradient_accumulation_steps
            .unwrap_or(defaults::GRADIENT_ACCUMULATION_STEPS);
        if self.rl_method.is_some() && self.training_type != TrainingType::Lora {
            return Some("preference and reward methods train LoRA only");
        }
        if self.grpo.is_some() != (self.rl_method == Some(RlMethod::Grpo)) {
            return Some("GRPO settings go with the GRPO method only");
        }
        if let Some(grpo) = &self.grpo {
            if grpo.rewards.is_empty() || grpo.rewards.len() > 8 {
                return Some("GRPO takes one to eight rewards");
            }
            let generations = grpo.num_generations.unwrap_or(defaults::GRPO_GENERATIONS);
            if generations < 2 || !(batch * steps).is_multiple_of(generations) {
                return Some("batch size times accumulation must divide by the generations");
            }
        }
        if self.rl_method == Some(RlMethod::Kto) && batch < 2 {
            return Some("KTO needs a batch of at least 2");
        }
        if self.is_decision && (self.resume_from_checkpoint.is_some() || self.is_embedding) {
            return Some("a decision model is never resumed or trained as embeddings");
        }
        None
    }
}

/// A preference or reward method, sent as `rl_method`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RlMethod {
    /// Group relative policy optimisation, with built-in rewards.
    Grpo,
    /// Direct preference optimisation: chosen against rejected answers.
    Dpo,
    /// Odds ratio preference optimisation.
    Orpo,
    /// Kahneman-Tversky optimisation: answers labelled good or bad.
    Kto,
}

/// One of GRPO's built-in rewards: Studio runs no reward code of the
/// caller's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GrpoReward {
    /// `exact_match`, `numeric_match`, `regex_match`, `length_penalty` or
    /// `xml_format`.
    #[serde(rename = "type")]
    pub kind: String,
    /// Its weight, as text (`1.0`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weight: Option<String>,
    /// For `regex_match`: the pattern.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
}

/// `grpo` in a start.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct GrpoSettings {
    /// The rewards, one to eight.
    pub rewards: Vec<GrpoReward>,
    /// Answers drawn per prompt (2 to 64; Studio's default is 4).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub num_generations: Option<u32>,
    /// The longest answer drawn, in tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_completion_length: Option<u32>,
    /// The prompt's column.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_column: Option<String>,
    /// The right answer's column.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer_column: Option<String>,
    /// A system prompt for every row.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
}

/// `preference` in a start, for DPO, ORPO and KTO.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PreferenceSettings {
    /// The prompt's column.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_column: Option<String>,
    /// The chosen answer's column (DPO, ORPO).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chosen_column: Option<String>,
    /// The rejected answer's column (DPO, ORPO).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rejected_column: Option<String>,
    /// The answer's column (KTO).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completion_column: Option<String>,
    /// The good-or-bad label's column (KTO).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label_column: Option<String>,
}

/// Studio's model defaults for the fields of [`TrainingStartRequest`] that
/// FlintTrade shows, at the pinned commit.
pub mod defaults {
    /// `num_epochs`.
    pub const NUM_EPOCHS: u32 = 1;
    /// `learning_rate`.
    pub const LEARNING_RATE: &str = "2e-4";
    /// `learning_rate` of a decision model's full fine-tune.
    pub const DECISION_FULL_LEARNING_RATE: &str = "2.5e-5";
    /// `batch_size`.
    pub const BATCH_SIZE: u32 = 1;
    /// `gradient_accumulation_steps`.
    pub const GRADIENT_ACCUMULATION_STEPS: u32 = 1;
    /// `max_seq_length`.
    pub const MAX_SEQ_LENGTH: u32 = 2048;
    /// `load_in_4bit`.
    pub const LOAD_IN_4BIT: bool = true;
    /// `lora_r`.
    pub const LORA_R: u32 = 16;
    /// `lora_alpha`.
    pub const LORA_ALPHA: u32 = 16;
    /// `format_type`, which Studio requires: it works the format out.
    pub const FORMAT_TYPE: &str = "auto";
    /// The dataset formats Studio names.
    pub const FORMAT_TYPES: [&str; 5] = ["auto", "alpaca", "sharegpt", "chatml", "raw"];
    /// GRPO's answers per prompt.
    pub const GRPO_GENERATIONS: u32 = 4;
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
    /// A status a newer Studio sends that FlintTrade does not know. The
    /// start may have been taken, so it is followed by its job, never sent
    /// again.
    #[serde(other)]
    Unknown,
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

impl TrainingJobResponse {
    /// Why Studio refused the start, when it did. Studio refuses a start
    /// (a busy GPU, for one) with HTTP 200 and `status: "error"`, so the
    /// status is read, never the HTTP code. An answer with no job id is a
    /// refusal too.
    #[must_use]
    pub fn refusal(&self) -> Option<&str> {
        if self.status == StartStatus::Error || self.job_id.is_empty() {
            Some(self.error.as_deref().unwrap_or(&self.message))
        } else {
            None
        }
    }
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
    /// Training the drafter for speculative decoding, after the fine-tune
    /// (newer Studio).
    TrainingDrafter,
    /// Saving.
    Finalizing,
    /// Done.
    Completed,
    /// Failed.
    Error,
    /// Stopped by the user.
    Stopped,
    /// A phase a newer Studio sends that FlintTrade does not know. Taken as
    /// a run still going, so nothing starts over it.
    #[serde(other)]
    Unknown,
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
    /// Where that start request is.
    #[serde(default)]
    pub start_request_state: Option<StartRequestState>,
    /// Where the run is.
    pub phase: TrainingPhase,
    /// Whether the training loop is running.
    pub is_training_running: bool,
    /// Whether the run has an evaluation dataset.
    #[serde(default)]
    pub eval_enabled: bool,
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

/// The answer to [`StopRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct StopResponse {
    /// `stopped` when a stop was asked for, `idle` when no run was going.
    pub status: String,
    /// What to show.
    pub message: String,
}

/// Where a start request is, by its id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StartRequestState {
    /// Studio is still starting it.
    Pending,
    /// It became the run [`TrainingStartRequestStatus::job_id`].
    Accepted,
    /// Studio refused it.
    Rejected,
    /// A state a newer Studio sends that FlintTrade does not know. Taken as
    /// still pending, so the start is asked about again, never sent again.
    #[serde(other)]
    Unknown,
}

/// `GET /api/train/start-requests/{id}`: what became of a start request,
/// so a start whose answer was lost is never sent twice.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TrainingStartRequestStatus {
    /// The request's id.
    pub start_request_id: String,
    /// The job it started.
    pub job_id: String,
    /// Where it is.
    pub state: StartRequestState,
    /// What to show.
    pub message: String,
    /// Why, when rejected.
    #[serde(default)]
    pub error: Option<String>,
    /// A stable code, when rejected.
    #[serde(default)]
    pub error_code: Option<String>,
}

/// The answer to `POST /api/train/start-requests/{id}/acknowledge`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Acknowledged {
    /// `ok`.
    pub status: String,
}

/// `GET /api/train/metrics`: the run's history, for drawing the loss again
/// after the progress stream was lost.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TrainingMetrics {
    /// The job; empty when the run belongs to another account.
    pub job_id: String,
    /// Loss by step.
    #[serde(default)]
    pub loss_history: Vec<f64>,
    /// Learning rate by step.
    #[serde(default)]
    pub lr_history: Vec<f64>,
    /// The steps the two lists above are for.
    #[serde(default)]
    pub step_history: Vec<u64>,
    /// Gradient norm.
    #[serde(default)]
    pub grad_norm_history: Vec<f64>,
    /// The steps the gradient norms are for.
    #[serde(default)]
    pub grad_norm_step_history: Vec<u64>,
    /// The latest loss.
    #[serde(default)]
    pub current_loss: Option<f64>,
    /// The latest learning rate.
    #[serde(default)]
    pub current_lr: Option<f64>,
    /// The latest step.
    #[serde(default)]
    pub current_step: Option<u64>,
}

/// One frame of `POST /api/train/progress`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TrainingProgress {
    /// The job.
    pub job_id: String,
    /// The step: 0 while preparing, -1 in a `complete` frame of a run that
    /// never stepped.
    pub step: i64,
    /// The steps in all; 0 until Studio knows.
    pub total_steps: i64,
    /// The loss at this step.
    #[serde(default)]
    pub loss: Option<f64>,
    /// The learning rate at this step.
    #[serde(default)]
    pub learning_rate: Option<f64>,
    /// 0 to 100.
    pub progress_percent: f64,
    /// The epoch, with a fraction.
    #[serde(default)]
    pub epoch: Option<f64>,
    /// Seconds since the run started.
    #[serde(default)]
    pub elapsed_seconds: Option<f64>,
    /// Seconds Studio expects it still needs.
    #[serde(default)]
    pub eta_seconds: Option<f64>,
    /// The gradient norm.
    #[serde(default)]
    pub grad_norm: Option<f64>,
    /// Tokens seen so far.
    #[serde(default)]
    pub num_tokens: Option<u64>,
    /// The evaluation loss, when the run has an evaluation dataset.
    #[serde(default)]
    pub eval_loss: Option<f64>,
}

/// One GPU in `GET /api/train/hardware`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct GpuDevice {
    /// Its index on this computer.
    #[serde(default)]
    pub index: Option<u32>,
    /// Its name, such as `NVIDIA GeForce RTX 4090`.
    #[serde(default)]
    pub name: Option<String>,
    /// How busy it is, 0 to 100.
    #[serde(default)]
    pub gpu_utilization_pct: Option<f64>,
    /// Its temperature in °C.
    #[serde(default)]
    pub temperature_c: Option<f64>,
    /// Memory in use, GB.
    #[serde(default)]
    pub vram_used_gb: Option<f64>,
    /// Memory in all, GB.
    #[serde(default)]
    pub vram_total_gb: Option<f64>,
    /// Power drawn, W.
    #[serde(default)]
    pub power_draw_w: Option<f64>,
    /// Its power limit, W.
    #[serde(default)]
    pub power_limit_w: Option<f64>,
}

/// `GET /api/train/hardware`: a live reading of the GPUs Studio trains on.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Hardware {
    /// Whether there is a GPU to read.
    pub available: bool,
    /// `cuda`, `rocm`, `xpu`, `mlx` or `cpu`.
    pub backend: String,
    /// Every GPU, the one training first.
    #[serde(default)]
    pub devices: Vec<GpuDevice>,
}

/// How a past run ended, in `GET /api/train/runs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunStatus {
    /// Still going.
    Running,
    /// Finished.
    Completed,
    /// Stopped by the user.
    Stopped,
    /// Failed.
    Error,
    /// A status a newer Studio sends that FlintTrade does not know.
    #[serde(other)]
    Unknown,
}

/// One past run.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TrainingRunSummary {
    /// The run's id.
    pub id: String,
    /// How it ended.
    pub status: RunStatus,
    /// The base model.
    pub model_name: String,
    /// The dataset's name.
    pub dataset_name: String,
    /// The name the user gave it.
    #[serde(default)]
    pub display_name: Option<String>,
    /// When it started, as Studio writes it (ISO 8601).
    pub started_at: String,
    /// When it ended.
    #[serde(default)]
    pub ended_at: Option<String>,
    /// Its steps in all.
    #[serde(default)]
    pub total_steps: Option<i64>,
    /// The last step it reached.
    #[serde(default)]
    pub final_step: Option<i64>,
    /// The last loss.
    #[serde(default)]
    pub final_loss: Option<f64>,
    /// How long it ran.
    #[serde(default)]
    pub duration_seconds: Option<f64>,
    /// Why it failed.
    #[serde(default)]
    pub error_message: Option<String>,
    /// The project it was filed under.
    #[serde(default)]
    pub project_name: Option<String>,
    /// Its folder: a `ref:` handle to a key, which dies when Studio
    /// restarts. Send it back as
    /// [`TrainingStartRequest::resume_from_checkpoint`] at once; keep the
    /// run id, never the handle.
    #[serde(default)]
    pub output_dir: Option<String>,
    /// Whether it can be resumed: stopped with steps left, or failed, and
    /// not a decision model.
    #[serde(default)]
    pub can_resume: bool,
    /// Why not, when the reason is where its data came from.
    #[serde(default)]
    pub resume_blocked_reason: Option<String>,
    /// A later run went on from it.
    #[serde(default)]
    pub resumed_later: bool,
    /// Its files are still on disk.
    #[serde(default)]
    pub artifacts_available: bool,
    /// It has a model the preview link can chat with.
    #[serde(default)]
    pub has_preview_model: bool,
    /// The run's name in its preview link, `/p/{preview_ref}`.
    #[serde(default)]
    pub preview_ref: Option<String>,
    /// The preview link's key: a secret that opens the run's preview to
    /// anyone who holds it. It never prints.
    #[serde(default)]
    pub preview_sig: Option<crate::training::PreviewKey>,
}

/// `GET /api/train/runs`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TrainingRunList {
    /// The runs, newest first.
    pub runs: Vec<TrainingRunSummary>,
    /// Runs in all.
    pub total: u64,
}

/// `POST /api/hub/datasets/upload`: where Studio keeps the file now.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UploadedDataset {
    /// The file's name as sent, cleaned.
    pub filename: String,
    /// Its path in Studio's dataset folder, for
    /// [`TrainingStartRequest::local_datasets`].
    pub stored_path: String,
}

/// The key name Studio keeps for its desktop sessions' keys; a request to
/// make a key under it is refused with 403.
pub const RESERVED_KEY_NAME: &str = "Coding agents (unsloth start)";

/// The two kinds of key newer Studio makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyAccess {
    /// Everything the account can do.
    Full,
    /// The `/v1` inference routes only: the Decision API, chat and the
    /// model lists. It never loads a model and has tools forced off.
    Inference,
    /// A kind a newer Studio sends that FlintTrade does not know. Studio
    /// itself treats an unknown kind as inference-only; FlintTrade does not
    /// take such a key for the order path.
    #[serde(other, skip_serializing)]
    Unknown,
}

/// `POST /api/auth/api-keys`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApiKeyCreate {
    /// The name shown in Studio's key list.
    pub name: String,
    /// Days until it stops working, 1 to 36,500; `None` never expires.
    /// Studio caps it at the expiry of the key that makes it.
    pub expires_in_days: Option<u32>,
    /// Its kind; FlintTrade makes only [`KeyAccess::Inference`] keys.
    pub access: KeyAccess,
}

impl ApiKeyCreate {
    /// The order path's key, named so the user can find and revoke it in
    /// Studio.
    #[must_use]
    pub fn for_orders() -> Self {
        Self {
            name: crate::keys::ORDER_KEY_NAME.to_owned(),
            expires_in_days: None,
            access: KeyAccess::Inference,
        }
    }
}

/// One key, as Studio lists it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ApiKeyInfo {
    /// Studio's id for it, a whole number Studio sends as a JSON number;
    /// held as its digits, which is how it goes in a path.
    #[serde(deserialize_with = "key_id")]
    pub id: String,
    /// Its name.
    pub name: String,
    /// The first 8 hex characters after `sk-unsloth-`.
    #[serde(default)]
    pub key_prefix: Option<String>,
    /// When it was made (ISO 8601, UTC).
    #[serde(default)]
    pub created_at: Option<String>,
    /// When it was last used, if ever.
    #[serde(default)]
    pub last_used_at: Option<String>,
    /// `unsloth_start` for the key a desktop session makes for itself;
    /// `None` for every other key.
    #[serde(default)]
    pub purpose: Option<String>,
    /// When it stops working (ISO 8601, UTC).
    #[serde(default)]
    pub expires_at: Option<String>,
    /// Whether it still works.
    pub is_active: bool,
    /// Its kind.
    pub access: KeyAccess,
}

/// Reads a key id: Studio sends a number (`"id": 41`); a text of digits is
/// taken too. Anything else is refused, so an id never carries a `/` or a
/// query into a path.
fn key_id<'de, D: serde::Deserializer<'de>>(de: D) -> Result<String, D::Error> {
    use serde::de::Error as _;
    match serde_json::Value::deserialize(de)? {
        serde_json::Value::Number(n) if n.is_u64() => Ok(n.to_string()),
        serde_json::Value::String(s) if crate::keys::is_key_id(&s) => Ok(s),
        other => Err(D::Error::custom(format!("not a key id: {other}"))),
    }
}

/// The answer to [`ApiKeyCreate`]: the key's text, shown this once, and its
/// record. `Debug` never shows the text.
#[derive(Deserialize)]
pub struct CreatedKey {
    key: String,
    api_key: ApiKeyInfo,
}

impl CreatedKey {
    /// The record Studio keeps.
    #[must_use]
    pub const fn info(&self) -> &ApiKeyInfo {
        &self.api_key
    }

    /// The order path's key, when Studio says it made an active
    /// inference-only key; `None` otherwise. The text is wiped either way.
    #[must_use]
    pub fn into_decision_key(mut self) -> Option<crate::key::DecisionKey> {
        let text = std::mem::take(&mut self.key);
        let wanted = self.api_key.is_active && self.api_key.access == KeyAccess::Inference;
        // Held as a key from here, so it is wiped on drop whatever happens.
        let key = crate::key::DecisionKey::from_studio(
            text,
            self.api_key.id.clone(),
            self.api_key.expires_at.clone(),
        )?;
        wanted.then_some(key)
    }
}

impl std::fmt::Debug for CreatedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CreatedKey")
            .field("api_key", &self.api_key)
            .finish_non_exhaustive()
    }
}

impl Drop for CreatedKey {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.key).into_bytes();
        bytes.fill(0);
        std::hint::black_box(&bytes);
    }
}

/// `GET /api/auth/account`: whose key this is.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Account {
    /// The account's id.
    pub account_id: String,
    /// Its user name.
    pub username: String,
    /// `owner` for the installation's owner. A managed account's key cannot
    /// change the Decision API's settings.
    pub role: String,
    /// Whether the request came with an API key.
    #[serde(default)]
    pub via_api_key: bool,
}

impl Account {
    /// Whether the key belongs to the installation's owner.
    #[must_use]
    pub fn is_owner(&self) -> bool {
        self.role == "owner"
    }
}

/// The `detail` of an error answer, as FastAPI sends it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ErrorBody {
    /// A text, or a list or object that is shown as JSON.
    pub detail: serde_json::Value,
}
