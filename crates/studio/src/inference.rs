//! Studio's inference routes beyond plain chat: text completion with
//! log-probabilities, embeddings, token counts, the other chat forms
//! (Anthropic's and OpenAI's Responses), the model in memory, cancelling,
//! the request history, and the parts of Studio's own window (tools,
//! sandbox files, HTML previews) that a key can reach.
//!
//! Studio serves its inference routes under both `/api/inference` and
//! `/v1` with the same handlers; the client builds one of each pair and
//! `routes.json` lists the other as an alias. The OpenAI and Anthropic
//! forms are built under `/v1`, Studio's own under `/api/inference`.
//!
//! Every chat body the client builds carries `"enable_tools": false`, so
//! Studio never runs its web, Python or terminal tools for FlintTrade.
//! Chat with Studio's tools needs Studio's own window; the client still
//! builds the routes that answer a waiting tool call, for completeness, but
//! never lets one approve full access.
//!
//! Trading uses come first: [`crate::api::ChatRequest::strict_json`] for
//! repeatable JSON answers, [`CompletionRequest`] for log-probabilities
//! (chat always refuses them), and [`EmbeddingRequest`].

use serde::{Deserialize, Serialize};

use crate::api::{ChatMessage, Usage};
use crate::client::{BuildRefused, Client, Query, Request, Route, file_form, without_tools};
use crate::key::ApiKey;

/// `POST /v1/completions`: plain text, passed to llama-server; GGUF only.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct CompletionRequest {
    /// The model, as listed.
    pub model: String,
    /// The text to go on from.
    pub prompt: String,
    /// The longest answer: always set, or Studio runs to the context's end.
    pub max_tokens: u32,
    /// Sampling temperature.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    /// Top-k sampling.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_k: Option<i32>,
    /// A fixed seed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<i64>,
    /// Text that ends the answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop: Option<Vec<String>>,
    /// How many likeliest tokens to report at each step, with their
    /// log-probabilities.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logprobs: Option<u32>,
    /// A GBNF grammar the answer must follow.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grammar: Option<String>,
    /// A JSON schema the answer must follow; not with `grammar`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub json_schema: Option<serde_json::Value>,
    /// Stream the answer.
    pub stream: bool,
}

/// One likely token at a step.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TopToken {
    /// The token.
    #[serde(default)]
    pub token: String,
    /// Its log-probability.
    pub logprob: f64,
}

/// One answered token with its log-probability.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TokenLogprob {
    /// The token.
    #[serde(default)]
    pub token: String,
    /// Its log-probability.
    pub logprob: f64,
    /// The likeliest tokens at that step.
    #[serde(default)]
    pub top_logprobs: Vec<TopToken>,
}

/// The log-probabilities of one answer.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Logprobs {
    /// One entry for each answered token.
    #[serde(default)]
    pub content: Vec<TokenLogprob>,
}

/// One answer in [`Completion`].
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CompletionText {
    /// The text.
    pub text: String,
    /// `stop`, `length` and others.
    #[serde(default)]
    pub finish_reason: Option<String>,
    /// Its log-probabilities, when asked.
    #[serde(default)]
    pub logprobs: Option<Logprobs>,
}

/// The answer to [`CompletionRequest`].
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Completion {
    /// The model that answered.
    #[serde(default)]
    pub model: String,
    /// The answers.
    pub choices: Vec<CompletionText>,
    /// Token counts.
    #[serde(default)]
    pub usage: Option<Usage>,
}

/// `POST /v1/embeddings`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EmbeddingRequest {
    /// An embedding model loaded, or Studio's own embedder when the loaded
    /// model is not one.
    pub model: String,
    /// The texts.
    pub input: Vec<String>,
    /// `float`.
    pub encoding_format: &'static str,
}

impl EmbeddingRequest {
    /// Embeddings of `texts` as numbers.
    #[must_use]
    pub fn new(model: String, texts: Vec<String>) -> Self {
        Self {
            model,
            input: texts,
            encoding_format: "float",
        }
    }
}

/// One text's embedding.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Embedding {
    /// Its place in the input.
    #[serde(default)]
    pub index: usize,
    /// The vector.
    pub embedding: Vec<f32>,
}

/// The answer to [`EmbeddingRequest`].
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Embeddings {
    /// One for each text.
    pub data: Vec<Embedding>,
    /// The model.
    #[serde(default)]
    pub model: String,
}

/// `POST /v1/chat/count_tokens`. Studio answers 503 while anything is
/// generating.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct CountTokensRequest {
    /// The model.
    pub model: String,
    /// The chat.
    pub messages: Vec<ChatMessage>,
    /// With it, Studio also says whether an answer this long fits.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reserve_output_tokens: Option<u32>,
}

/// The answer to a token count.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TokenCount {
    /// The prompt's tokens.
    pub input_tokens: u64,
    /// The context.
    #[serde(default)]
    pub context_length: Option<u64>,
    /// What is left for the answer.
    #[serde(default)]
    pub available_output_tokens: Option<u64>,
    /// The reserved answer fits.
    #[serde(default)]
    pub fits_context: Option<bool>,
}

/// `POST /tokenize` (llama-server's form).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Tokens {
    /// The token ids.
    pub tokens: Vec<i64>,
}

/// `POST /detokenize`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Detokenized {
    /// The text.
    pub content: String,
}

/// One message in Anthropic's form: text only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AnthropicMessage {
    /// `user` or `assistant`.
    pub role: &'static str,
    /// The text.
    pub content: String,
}

/// `POST /v1/messages`: chat in Anthropic's form.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct MessagesRequest {
    /// The model.
    pub model: String,
    /// The longest answer: required.
    pub max_tokens: u32,
    /// The chat.
    pub messages: Vec<AnthropicMessage>,
    /// Instructions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    /// Sampling temperature.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    /// A fixed seed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<i64>,
    /// Whether a thinking model thinks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enable_thinking: Option<bool>,
    /// Stream the answer.
    pub stream: bool,
}

/// A block of an Anthropic answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ContentBlock {
    /// `text`, `thinking` and others.
    #[serde(rename = "type")]
    pub kind: String,
    /// Its text.
    #[serde(default)]
    pub text: Option<String>,
}

/// The answer to [`MessagesRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct MessagesAnswer {
    /// The model.
    #[serde(default)]
    pub model: String,
    /// The blocks.
    #[serde(default)]
    pub content: Vec<ContentBlock>,
    /// `end_turn`, `max_tokens` and others.
    #[serde(default)]
    pub stop_reason: Option<String>,
}

impl MessagesAnswer {
    /// The answer's text blocks, joined.
    #[must_use]
    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter(|block| block.kind == "text")
            .filter_map(|block| block.text.as_deref())
            .collect()
    }
}

/// `POST /v1/messages/count_tokens`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct InputTokens {
    /// The tokens.
    pub input_tokens: u64,
}

/// `POST /v1/responses`: chat in OpenAI's Responses form; Studio keeps no
/// history.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ResponsesRequest {
    /// The model.
    pub model: String,
    /// The question.
    pub input: String,
    /// Instructions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    /// The longest answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    /// Sampling temperature.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    /// A fixed seed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<i64>,
    /// Stream the answer.
    pub stream: bool,
}

/// One part of a Responses output item.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OutputPart {
    /// `output_text` and others.
    #[serde(rename = "type")]
    pub kind: String,
    /// Its text.
    #[serde(default)]
    pub text: Option<String>,
}

/// One output item.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OutputItem {
    /// `message` and others.
    #[serde(rename = "type")]
    pub kind: String,
    /// Its parts.
    #[serde(default)]
    pub content: Vec<OutputPart>,
}

/// The answer to [`ResponsesRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ResponsesAnswer {
    /// The model.
    #[serde(default)]
    pub model: String,
    /// `completed`, `incomplete` or `failed`.
    #[serde(default)]
    pub status: String,
    /// The output.
    #[serde(default)]
    pub output: Vec<OutputItem>,
}

impl ResponsesAnswer {
    /// The answer's text parts, joined.
    #[must_use]
    pub fn text(&self) -> String {
        self.output
            .iter()
            .flat_map(|item| &item.content)
            .filter(|part| part.kind == "output_text")
            .filter_map(|part| part.text.as_deref())
            .collect()
    }
}

/// `GET /api/inference/load-progress`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LoadProgress {
    /// `fit`, `mmap`, `downloading`, `ready`, or none.
    pub phase: Option<String>,
    /// Bytes read.
    pub bytes_loaded: u64,
    /// Bytes in all.
    pub bytes_total: u64,
    /// 0 to 1, rough on Windows.
    pub fraction: f64,
    /// A warning, such as Windows' memory commit.
    pub warning: Option<String>,
}

/// One model in memory.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LoadedModel {
    /// Its id.
    pub id: String,
    /// Its quant.
    #[serde(default)]
    pub quant: Option<String>,
    /// Its context now.
    #[serde(default)]
    pub context_length: Option<u64>,
    /// The longest context that fits the card.
    #[serde(default)]
    pub vram_fit_context_length: Option<u64>,
    /// The model chat goes to.
    #[serde(default)]
    pub primary: bool,
}

/// `GET /api/inference/loaded-models`: quick, without a disk scan.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LoadedModels {
    /// The models in memory.
    #[serde(default)]
    pub data: Vec<LoadedModel>,
}

/// `GET /api/inference/active-generations`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ActiveGenerations {
    /// How many are writing now.
    pub count: u64,
    /// Their saved chats.
    pub thread_ids: Vec<String>,
    /// Replies that can be written at once.
    pub parallel_slots: u64,
}

/// What to stop with [`Client::cancel`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CancelTarget {
    /// The request sent with this `cancel_id`; safe to send right after
    /// the request, as Studio keeps an unknown id for 30 seconds.
    CancelId(String),
    /// Every request of a session.
    SessionId(String),
    /// One completion.
    CompletionId(String),
}

/// The answer to a cancel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Cancelled {
    /// How many were stopped.
    pub cancelled: u64,
}

/// `GET /api/inference/cancel/{cancel_id}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CancelState {
    /// The id.
    pub cancel_id: String,
    /// `running`, `cancelling`, `cancel_pending` or `stopped`.
    pub state: String,
}

/// `GET /api/inference/sampling-defaults`: what left-out fields become.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct SamplingDefaults {
    /// Temperature.
    pub temperature: Option<f64>,
    /// Top-p.
    pub top_p: Option<f64>,
    /// Top-k.
    pub top_k: Option<i64>,
    /// Min-p.
    pub min_p: Option<f64>,
}

/// `POST /api/inference/validate`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ValidateRequest {
    /// The model's id or folder.
    pub model_path: String,
    /// Its quant.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gguf_variant: Option<String>,
    /// Also read its context length.
    pub include_context_length: bool,
}

/// The answer to [`ValidateRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Validated {
    /// Studio can load it.
    pub valid: bool,
    /// What Studio says.
    pub message: String,
    /// A GGUF model.
    #[serde(default)]
    pub is_gguf: bool,
    /// A LoRA adapter.
    #[serde(default)]
    pub is_lora: bool,
    /// Reads images.
    #[serde(default)]
    pub is_vision: bool,
    /// Needs its own code trusted.
    #[serde(default)]
    pub requires_trust_remote_code: bool,
    /// Needs a security review first.
    #[serde(default)]
    pub requires_security_review: bool,
    /// Its context length.
    #[serde(default)]
    pub context_length: Option<u64>,
    /// Needs a newer transformers library.
    #[serde(default)]
    pub requires_transformers_upgrade: bool,
}

/// `POST /api/inference/estimate-memory`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct EstimateRequest {
    /// The model's id or folder.
    pub model_path: String,
    /// Its quant.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gguf_variant: Option<String>,
    /// The context: always set it, as 0 means the model's whole context.
    pub n_ctx: u64,
    /// A smaller KV cache.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_type_kv: Option<String>,
    /// Parallel reply slots.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub n_parallel: Option<u32>,
}

/// The answer to [`EstimateRequest`]: always 200 and never a verdict;
/// compare `gpu_bytes` with free graphics memory.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct MemoryEstimate {
    /// Studio could size it.
    pub available: bool,
    /// Why not: `not_downloaded`, `not_gguf` and others.
    #[serde(default)]
    pub reason: Option<String>,
    /// All of it.
    #[serde(default)]
    pub total_bytes: u64,
    /// On the graphics card.
    #[serde(default)]
    pub gpu_bytes: u64,
    /// On the card at the least.
    #[serde(default)]
    pub gpu_floor_bytes: Option<u64>,
    /// The context priced.
    #[serde(default)]
    pub n_ctx: u64,
}

/// `GET /props` (llama-server's form).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Props {
    /// Reply slots.
    pub total_slots: Option<u64>,
    /// The chat template.
    pub chat_template: Option<String>,
    /// The model's alias.
    pub model_alias: Option<String>,
}

/// The answer to `POST /models/load` and `/models/unload`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Managed {
    /// It worked.
    pub success: bool,
    /// The model.
    pub model: String,
}

/// `POST /api/inference/chat/compact`: the answer comes back as
/// [`Compacted`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CompactRequest {
    /// The chat.
    pub messages: Vec<ChatMessage>,
    /// The window to fit.
    pub context_length: u64,
    /// Room for the answer, less than the window.
    pub max_tokens: u64,
    /// Messages to keep whatever happens, by their place.
    pub preserve_indices: Vec<usize>,
}

/// The answer to [`CompactRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Compacted {
    /// Which of the original messages were kept.
    #[serde(default)]
    pub source_indices: Vec<Option<usize>>,
    /// Which were left out.
    #[serde(default)]
    pub omitted_indices: Vec<usize>,
    /// The tokens after.
    #[serde(default)]
    pub estimated_tokens_after: u64,
}

/// `POST /api/inference/chat-runs`: a reply Studio keeps writing and saves
/// in a chat that already exists in Studio's history.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatRunRequest {
    /// The run's id: letters, digits, `_` and `-`.
    pub run_id: String,
    /// The saved chat.
    pub thread_id: String,
    /// The user's message in it.
    pub user_message_id: String,
    /// The answer's message id.
    pub assistant_message_id: String,
    /// The chat request: tools are always off.
    pub request_payload: crate::api::ChatRequest,
}

/// A decision on a tool call waiting for approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolDecision {
    /// Let it run.
    Allow,
    /// Refuse it.
    Deny,
}

/// The user's own OpenAI account for cloud containers: Studio does not
/// lend its saved key to an API key. Passed through as given.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct OpenAiAccount {
    /// A saved provider's id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    /// The key, encrypted as Studio's window encrypts it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encrypted_api_key: Option<String>,
    /// Another base address.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_base_url: Option<String>,
}

fn not_empty(value: &str) -> Result<(), BuildRefused> {
    if value.trim().is_empty() {
        Err(BuildRefused::BadPart)
    } else {
        Ok(())
    }
}

fn run_id(id: &str) -> Result<(), BuildRefused> {
    let ok = !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(BuildRefused::BadPart)
    }
}

impl Client {
    /// `POST /v1/completions`, whole or streamed: the way to get
    /// log-probabilities. GGUF only; Studio answers 503 otherwise.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::NotSent`] for no `max_tokens`, or a grammar and a
    /// schema together.
    pub fn completions(
        &self,
        key: &ApiKey,
        completion: &CompletionRequest,
    ) -> Result<Request, BuildRefused> {
        if completion.max_tokens == 0
            || (completion.grammar.is_some() && completion.json_schema.is_some())
        {
            return Err(BuildRefused::NotSent);
        }
        let request = self.send_json(Route::Completions, key, &[], completion)?;
        Ok(if completion.stream {
            request.accepting("text/event-stream")
        } else {
            request
        })
    }

    /// `POST /v1/embeddings`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::BadPart`] for no text.
    pub fn embeddings(
        &self,
        key: &ApiKey,
        embedding: &EmbeddingRequest,
    ) -> Result<Request, BuildRefused> {
        if embedding.input.is_empty() {
            return Err(BuildRefused::BadPart);
        }
        self.send_json(Route::Embeddings, key, &[], embedding)
    }

    /// `POST /v1/chat/count_tokens`, never with tools.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::BadPart`] for an empty chat.
    pub fn count_tokens(
        &self,
        key: &ApiKey,
        count: &CountTokensRequest,
    ) -> Result<Request, BuildRefused> {
        if count.messages.is_empty() {
            return Err(BuildRefused::BadPart);
        }
        self.send_json(Route::ChatCountTokens, key, &[], &without_tools(count))
    }

    /// `POST /tokenize` with the loaded GGUF.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] never in practice.
    pub fn tokenize(&self, key: &ApiKey, text: &str) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "content": text, "add_special": false });
        self.send_json(Route::Tokenize, key, &[], &body)
    }

    /// `POST /detokenize`.
    ///
    /// # Errors
    ///
    /// As [`Client::tokenize`].
    pub fn detokenize(&self, key: &ApiKey, tokens: &[i64]) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "tokens": tokens });
        self.send_json(Route::Detokenize, key, &[], &body)
    }

    /// `POST /v1/messages`, never with tools.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::NotSent`] for no `max_tokens`, which Studio needs.
    pub fn messages(
        &self,
        key: &ApiKey,
        messages: &MessagesRequest,
    ) -> Result<Request, BuildRefused> {
        if messages.max_tokens == 0 {
            return Err(BuildRefused::NotSent);
        }
        let request = self.send_json(Route::Messages, key, &[], &without_tools(messages))?;
        Ok(if messages.stream {
            request.accepting("text/event-stream")
        } else {
            request
        })
    }

    /// `POST /v1/messages/count_tokens`.
    ///
    /// # Errors
    ///
    /// As [`Client::messages`].
    pub fn messages_count_tokens(
        &self,
        key: &ApiKey,
        messages: &MessagesRequest,
    ) -> Result<Request, BuildRefused> {
        if messages.max_tokens == 0 {
            return Err(BuildRefused::NotSent);
        }
        self.send_json(
            Route::MessagesCountTokens,
            key,
            &[],
            &without_tools(messages),
        )
    }

    /// `POST /v1/responses`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::BadPart`] for an empty question.
    pub fn responses(
        &self,
        key: &ApiKey,
        responses: &ResponsesRequest,
    ) -> Result<Request, BuildRefused> {
        not_empty(&responses.input)?;
        let request = self.send_json(Route::Responses, key, &[], responses)?;
        Ok(if responses.stream {
            request.accepting("text/event-stream")
        } else {
            request
        })
    }

    /// `POST /api/inference/chat/compact`: a copy of the chat cut to fit.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::BadPart`] for an empty chat, or an answer as long
    /// as the window.
    pub fn chat_compact(
        &self,
        key: &ApiKey,
        compact: &CompactRequest,
    ) -> Result<Request, BuildRefused> {
        if compact.messages.is_empty()
            || compact.max_tokens == 0
            || compact.max_tokens >= compact.context_length
        {
            return Err(BuildRefused::BadPart);
        }
        self.send_json(Route::ChatCompact, key, &[], compact)
    }

    /// `POST /api/inference/generate/stream`: Studio's old chat for models
    /// that are not GGUF. Prefer [`Client::chat_stream`].
    ///
    /// # Errors
    ///
    /// [`BuildRefused::BadPart`] for an empty chat.
    pub fn generate_stream(
        &self,
        key: &ApiKey,
        messages: &[ChatMessage],
        max_new_tokens: u32,
    ) -> Result<Request, BuildRefused> {
        if messages.is_empty() {
            return Err(BuildRefused::BadPart);
        }
        let body = serde_json::json!({
            "messages": messages,
            "max_new_tokens": max_new_tokens.clamp(1, 4096),
        });
        Ok(self
            .send_json(Route::GenerateStream, key, &[], &body)?
            .accepting("text/event-stream"))
    }

    /// `GET /api/inference/chat/completions/resume/{stream_id}` from
    /// `offset`: Studio never makes a resumable stream for a key, so it
    /// answers 404; built for completeness.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::BadPart`] for an empty id.
    pub fn chat_resume(
        &self,
        key: &ApiKey,
        stream_id: &str,
        offset: u64,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().num("offset", Some(offset));
        Ok(self
            .read_at(Route::ChatResume, key, &[("stream_id", stream_id)], query)?
            .accepting("text/event-stream"))
    }

    /// `DELETE /api/inference/chat/completions/resume/{stream_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_resume`].
    pub fn chat_resume_stop(&self, key: &ApiKey, stream_id: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ChatResumeStop,
            key,
            &[("stream_id", stream_id)],
            Query::new(),
        )
    }

    /// `POST /api/inference/cancel`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::BadPart`] for an empty id.
    pub fn cancel(&self, key: &ApiKey, target: &CancelTarget) -> Result<Request, BuildRefused> {
        let (CancelTarget::CancelId(id)
        | CancelTarget::SessionId(id)
        | CancelTarget::CompletionId(id)) = target;
        not_empty(id)?;
        self.send_json(Route::Cancel, key, &[], target)
    }

    /// `GET /api/inference/cancel/{cancel_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::cancel`].
    pub fn cancel_status(&self, key: &ApiKey, cancel_id: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::CancelStatus,
            key,
            &[("cancel_id", cancel_id)],
            Query::new(),
        )
    }

    /// `GET /api/inference/active-generations`, of one model when given:
    /// check it before a load, unload or training start.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] never in practice.
    pub fn active_generations(
        &self,
        key: &ApiKey,
        model: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().opt("model", model);
        self.read_at(Route::ActiveGenerations, key, &[], query)
    }

    /// `GET /api/inference/load-progress`: poll beside a load.
    ///
    /// # Errors
    ///
    /// As [`Client::active_generations`].
    pub fn load_progress(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::LoadProgress, key, &[], Query::new())
    }

    /// `GET /api/inference/loaded-models`.
    ///
    /// # Errors
    ///
    /// As [`Client::active_generations`].
    pub fn loaded_models(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::LoadedModels, key, &[], Query::new())
    }

    /// `GET /v1/models/{model}`, read as [`crate::api::ModelEntry`].
    ///
    /// # Errors
    ///
    /// [`BuildRefused::BadPart`] for an empty id.
    pub fn model_entry(&self, key: &ApiKey, model: &str) -> Result<Request, BuildRefused> {
        self.read_at(Route::ModelEntry, key, &[("model", model)], Query::new())
    }

    /// `GET /api/inference/sampling-defaults` for a model and quant;
    /// `recommended` gives the model's own suggestion.
    ///
    /// # Errors
    ///
    /// As [`Client::model_entry`].
    pub fn sampling_defaults(
        &self,
        key: &ApiKey,
        model: &str,
        quant: Option<&str>,
        recommended: bool,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new()
            .text("model", model)
            .opt("variant", quant)
            .flag("recommended", recommended);
        self.read_at(Route::SamplingDefaults, key, &[], query)
    }

    /// `GET /api/inference/media/catalog`: image and video models, read
    /// as [`crate::images::MediaCatalog`].
    ///
    /// # Errors
    ///
    /// As [`Client::active_generations`].
    pub fn media_catalog(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::MediaCatalog, key, &[], Query::new())
    }

    /// `POST /api/inference/validate`: checks a model without loading it.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key, and
    /// [`BuildRefused::BadPart`] for an empty model.
    pub fn validate(
        &self,
        key: &ApiKey,
        validate: &ValidateRequest,
    ) -> Result<Request, BuildRefused> {
        not_empty(&validate.model_path)?;
        self.send_json(Route::Validate, key, &[], validate)
    }

    /// `POST /api/inference/estimate-memory`.
    ///
    /// # Errors
    ///
    /// As [`Client::validate`].
    pub fn estimate_memory(
        &self,
        key: &ApiKey,
        estimate: &EstimateRequest,
    ) -> Result<Request, BuildRefused> {
        not_empty(&estimate.model_path)?;
        self.send_json(Route::EstimateMemory, key, &[], estimate)
    }

    /// `GET /api/inference/llama-flags`; `managed_only` skips running
    /// llama-server.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key.
    pub fn llama_flags(&self, key: &ApiKey, managed_only: bool) -> Result<Request, BuildRefused> {
        let query = Query::new().flag("managed_only", managed_only);
        self.read_at(Route::LlamaFlags, key, &[], query)
    }

    /// `POST /api/inference/transformers-upgrade-check`.
    ///
    /// # Errors
    ///
    /// As [`Client::validate`].
    pub fn transformers_check(&self, key: &ApiKey, model: &str) -> Result<Request, BuildRefused> {
        not_empty(model)?;
        let body = serde_json::json!({ "model_name": model });
        self.send_json(Route::TransformersUpgradeCheck, key, &[], &body)
    }

    /// `POST /api/inference/install-latest-transformers`: installs a newer
    /// transformers beside Studio's own, owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::validate`], for an empty version.
    pub fn install_transformers(
        &self,
        key: &ApiKey,
        version: &str,
    ) -> Result<Request, BuildRefused> {
        not_empty(version)?;
        let body = serde_json::json!({ "version": version });
        self.send_json(Route::InstallTransformers, key, &[], &body)
    }

    /// `POST /api/inference/{int8-prefill,ane-prefill,fast-verify}-
    /// availability` or `/mlx-drafters`: Macs only; on other computers
    /// Studio says it does not apply.
    ///
    /// # Errors
    ///
    /// As [`Client::validate`].
    pub fn mac_check(
        &self,
        key: &ApiKey,
        check: MacCheck,
        model: &str,
    ) -> Result<Request, BuildRefused> {
        not_empty(model)?;
        let route = match check {
            MacCheck::Int8Prefill => Route::Int8Prefill,
            MacCheck::AnePrefill => Route::AnePrefill,
            MacCheck::FastVerify => Route::FastVerify,
            MacCheck::MlxDrafters => Route::MlxDrafters,
        };
        let body = serde_json::json!({ "model_path": model });
        self.send_json(route, key, &[], &body)
    }

    /// `GET /api/inference/monitor`: this key's recent requests, with whole
    /// prompts and answers kept on Studio's computer.
    ///
    /// # Errors
    ///
    /// As [`Client::llama_flags`].
    pub fn monitor(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::Monitor, key, &[], Query::new())
    }

    /// `GET /api/inference/monitor/{entry_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::validate`], for an empty id.
    pub fn monitor_entry(&self, key: &ApiKey, entry: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::MonitorEntry,
            key,
            &[("entry_id", entry)],
            Query::new(),
        )
    }

    /// `DELETE /api/inference/monitor/{entry_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::monitor_entry`].
    pub fn monitor_delete(&self, key: &ApiKey, entry: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::MonitorDelete,
            key,
            &[("entry_id", entry)],
            Query::new(),
        )
    }

    /// `DELETE /api/inference/monitor`: clears this key's history.
    ///
    /// # Errors
    ///
    /// As [`Client::llama_flags`].
    pub fn monitor_clear(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::MonitorClear, key, &[], Query::new())
    }

    /// `POST /api/inference/chat-runs`, tools off.
    ///
    /// # Errors
    ///
    /// As [`Client::llama_flags`], and [`BuildRefused::BadPart`] for a run
    /// id Studio refuses or empty ids.
    pub fn chat_run(&self, key: &ApiKey, run: &ChatRunRequest) -> Result<Request, BuildRefused> {
        run_id(&run.run_id)?;
        not_empty(&run.thread_id)?;
        not_empty(&run.user_message_id)?;
        not_empty(&run.assistant_message_id)?;
        let mut body = serde_json::to_value(run).unwrap_or_default();
        if let Some(fields) = body.as_object_mut() {
            fields.insert(
                "requestPayload".to_owned(),
                without_tools(&run.request_payload),
            );
        }
        self.send_json(Route::ChatRunCreate, key, &[], &body)
    }

    /// `GET /api/inference/chat-runs/active` of a saved chat.
    ///
    /// # Errors
    ///
    /// As [`Client::validate`], for an empty id.
    pub fn chat_runs_active(&self, key: &ApiKey, thread: &str) -> Result<Request, BuildRefused> {
        let query = Query::new().text("thread_id", thread);
        self.read_at(Route::ChatRunsActive, key, &[], query)
    }

    /// `GET /api/inference/chat-runs/{run_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_run`].
    pub fn chat_run_get(&self, key: &ApiKey, run: &str) -> Result<Request, BuildRefused> {
        run_id(run)?;
        self.read_at(Route::ChatRun, key, &[("run_id", run)], Query::new())
    }

    /// `POST /api/inference/chat-runs/{run_id}/cancel`.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_run`].
    pub fn chat_run_cancel(&self, key: &ApiKey, run: &str) -> Result<Request, BuildRefused> {
        run_id(run)?;
        self.read_at(Route::ChatRunCancel, key, &[("run_id", run)], Query::new())
    }

    /// `POST /api/inference/chat-runs/{run_id}/events` after the sequence
    /// number `after`: the one stream a key can pick up again.
    ///
    /// # Errors
    ///
    /// As [`Client::chat_run`].
    pub fn chat_run_events(
        &self,
        key: &ApiKey,
        run: &str,
        after: Option<u64>,
    ) -> Result<Request, BuildRefused> {
        run_id(run)?;
        let query = Query::new().num("after", after);
        Ok(self
            .read_at(Route::ChatRunEvents, key, &[("run_id", run)], query)?
            .accepting("text/event-stream"))
    }

    /// `POST /api/inference/tool-confirm`: never full access, which Studio
    /// refuses to a key anyway.
    ///
    /// # Errors
    ///
    /// As [`Client::validate`], for empty ids.
    pub fn tool_confirm(
        &self,
        key: &ApiKey,
        session: &str,
        approval: &str,
        decision: ToolDecision,
    ) -> Result<Request, BuildRefused> {
        not_empty(session)?;
        not_empty(approval)?;
        let body = serde_json::json!({
            "session_id": session,
            "approval_id": approval,
            "decision": decision,
        });
        self.send_json(Route::ToolConfirm, key, &[], &body)
    }

    /// `POST /api/inference/tool-approval-status`.
    ///
    /// # Errors
    ///
    /// As [`Client::tool_confirm`].
    pub fn tool_approval_status(
        &self,
        key: &ApiKey,
        session: &str,
        approval: &str,
    ) -> Result<Request, BuildRefused> {
        not_empty(session)?;
        not_empty(approval)?;
        let body = serde_json::json!({ "session_id": session, "approval_id": approval });
        self.send_json(Route::ToolApprovalStatus, key, &[], &body)
    }

    /// `POST /api/inference/browser-action-result`: the result of a browser
    /// step Studio's chat tab asked for.
    ///
    /// # Errors
    ///
    /// As [`Client::validate`], for an empty action id or one over 64.
    pub fn browser_action_result(
        &self,
        key: &ApiKey,
        session: Option<&str>,
        action: &str,
        result: &serde_json::Value,
    ) -> Result<Request, BuildRefused> {
        if action.is_empty() || action.len() > 64 {
            return Err(BuildRefused::BadPart);
        }
        let body = serde_json::json!({
            "session_id": session,
            "action_id": action,
            "result": result,
        });
        self.send_json(Route::BrowserActionResult, key, &[], &body)
    }

    /// `GET /api/inference/tool-tasks/by-label`: a background command of a
    /// chat's tools, with its last `lines` lines.
    ///
    /// # Errors
    ///
    /// As [`Client::validate`], for empty names.
    pub fn tool_task(
        &self,
        key: &ApiKey,
        thread: &str,
        label: &str,
        lines: u32,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new()
            .text("thread_id", thread)
            .text("label", label)
            .num("lines", Some(lines));
        self.read_at(Route::ToolTaskByLabel, key, &[], query)
    }

    /// `POST /api/inference/tool-tasks/{task_id}/stop`.
    ///
    /// # Errors
    ///
    /// As [`Client::validate`], for an empty id.
    pub fn tool_task_stop(&self, key: &ApiKey, task: &str) -> Result<Request, BuildRefused> {
        self.read_at(Route::ToolTaskStop, key, &[("task_id", task)], Query::new())
    }

    /// `GET /api/inference/sandbox/{session_id}`: the files a chat's tools
    /// made. Its answer names the real folder: never log it.
    ///
    /// # Errors
    ///
    /// As [`Client::validate`], for an empty id.
    pub fn sandbox_list(&self, key: &ApiKey, session: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::SandboxList,
            key,
            &[("session_id", session)],
            Query::new(),
        )
    }

    /// `GET` (or with `head`, `HEAD`) of one sandbox file.
    ///
    /// # Errors
    ///
    /// As [`Client::validate`], for empty names or a `..` step.
    pub fn sandbox_file(
        &self,
        key: &ApiKey,
        session: &str,
        file: &str,
        head: bool,
    ) -> Result<Request, BuildRefused> {
        let route = if head {
            Route::SandboxFileHead
        } else {
            Route::SandboxFile
        };
        Ok(self
            .read_at(
                route,
                key,
                &[("session_id", session), ("filename", file)],
                Query::new(),
            )?
            .accepting("*/*"))
    }

    /// `POST /api/inference/sandbox/{session_id}/open`: opens the file with
    /// its own app on the computer Studio runs on.
    ///
    /// # Errors
    ///
    /// As [`Client::sandbox_file`].
    pub fn sandbox_open(
        &self,
        key: &ApiKey,
        session: &str,
        file: &str,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().text("file", file);
        self.read_at(Route::SandboxOpen, key, &[("session_id", session)], query)
    }

    /// `POST /api/inference/sandbox/{session_id}/reveal`: shows the folder,
    /// or one file in it, on the computer Studio runs on.
    ///
    /// # Errors
    ///
    /// As [`Client::sandbox_file`].
    pub fn sandbox_reveal(
        &self,
        key: &ApiKey,
        session: &str,
        file: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().opt("file", file);
        self.read_at(Route::SandboxReveal, key, &[("session_id", session)], query)
    }

    /// `POST /api/inference/sandbox/{session_id}/upload`: one file as the
    /// form field `file`.
    ///
    /// # Errors
    ///
    /// As [`Client::sandbox_file`], and for an empty file.
    pub fn sandbox_upload(
        &self,
        key: &ApiKey,
        session: &str,
        file_name: &str,
        bytes: &[u8],
        overwrite: bool,
    ) -> Result<Request, BuildRefused> {
        not_empty(file_name)?;
        if bytes.is_empty() {
            return Err(BuildRefused::BadPart);
        }
        let query = Query::new().flag("overwrite", overwrite);
        self.call(
            Route::SandboxUpload,
            Some(key),
            &[("session_id", session)],
            query,
            Some(file_form("file", file_name, bytes)),
        )
    }

    /// `GET /api/inference/artifact-preview-frame`: the empty page Studio's
    /// window draws chat HTML in. No key.
    #[must_use]
    pub fn artifact_frame(&self) -> Request {
        self.no_key(Route::ArtifactFrame, &[])
            .accepting("text/html")
    }

    /// `GET /api/inference/mcp-app-frame`: the same for tool views. No key.
    #[must_use]
    pub fn mcp_app_frame(&self) -> Request {
        self.no_key(Route::McpAppFrame, &[]).accepting("text/html")
    }

    /// `POST /api/inference/artifact-preview-page`: stores chat HTML for a
    /// short while and answers with its one-off path. `allow_network`
    /// lets the page reach the internet.
    ///
    /// # Errors
    ///
    /// As [`Client::llama_flags`].
    pub fn artifact_page_create(
        &self,
        key: &ApiKey,
        html: &str,
        allow_network: bool,
    ) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "html": html, "allow_network": allow_network });
        self.send_json(Route::ArtifactPageCreate, key, &[], &body)
    }

    /// `GET /api/inference/artifact-preview-page/{token}`: no key; the
    /// token is the permission.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::BadPart`] for an empty token.
    pub fn artifact_page(&self, token: &str) -> Result<Request, BuildRefused> {
        Ok(self
            .call(
                Route::ArtifactPage,
                None,
                &[("token", token)],
                Query::new(),
                None,
            )?
            .accepting("text/html"))
    }

    /// `POST /api/inference/artifact-react-compile`: turns a chat's React
    /// component into plain script; Studio runs nothing.
    ///
    /// # Errors
    ///
    /// As [`Client::llama_flags`].
    pub fn artifact_react_compile(
        &self,
        key: &ApiKey,
        source: &str,
        tsx: bool,
    ) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({
            "source": source,
            "lang": if tsx { "tsx" } else { "jsx" },
        });
        self.send_json(Route::ArtifactReactCompile, key, &[], &body)
    }

    /// `POST /api/inference/external/openai/containers/list`.
    ///
    /// # Errors
    ///
    /// As [`Client::llama_flags`].
    pub fn openai_containers(
        &self,
        key: &ApiKey,
        account: &OpenAiAccount,
    ) -> Result<Request, BuildRefused> {
        self.send_json(Route::OpenAiContainerList, key, &[], account)
    }

    /// `POST /api/inference/external/openai/containers/create`, kept for
    /// `ttl_minutes` (1 to 20) of idleness.
    ///
    /// # Errors
    ///
    /// As [`Client::validate`], for an empty name.
    pub fn openai_container_create(
        &self,
        key: &ApiKey,
        account: &OpenAiAccount,
        name: &str,
        ttl_minutes: u32,
    ) -> Result<Request, BuildRefused> {
        not_empty(name)?;
        let mut body = serde_json::to_value(account).unwrap_or_default();
        if let Some(fields) = body.as_object_mut() {
            fields.insert("name".to_owned(), name.into());
            fields.insert("ttl_minutes".to_owned(), ttl_minutes.clamp(1, 20).into());
        }
        self.send_json(Route::OpenAiContainerCreate, key, &[], &body)
    }

    /// `POST /api/inference/external/openai/containers/delete`.
    ///
    /// # Errors
    ///
    /// As [`Client::validate`], for an empty id.
    pub fn openai_container_delete(
        &self,
        key: &ApiKey,
        account: &OpenAiAccount,
        container: &str,
    ) -> Result<Request, BuildRefused> {
        not_empty(container)?;
        let mut body = serde_json::to_value(account).unwrap_or_default();
        if let Some(fields) = body.as_object_mut() {
            fields.insert("container_id".to_owned(), container.into());
        }
        self.send_json(Route::OpenAiContainerDelete, key, &[], &body)
    }

    /// `GET /models`: the chat models, llama.cpp's form, read as
    /// [`crate::api::ModelList`].
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] never in practice.
    pub fn llama_models(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::LlamaModels, key, &[], Query::new())
    }

    /// `POST /models/load`: a listed model (`id` or `id:QUANT`) with its
    /// saved settings; read with [`crate::client::read_settled`].
    ///
    /// # Errors
    ///
    /// As [`Client::validate`], for an empty id.
    pub fn llama_load(&self, key: &ApiKey, model: &str) -> Result<Request, BuildRefused> {
        not_empty(model)?;
        let body = serde_json::json!({ "model": model });
        self.send_json(Route::LlamaLoad, key, &[], &body)
    }

    /// `POST /models/unload`; read with [`crate::client::read_settled`].
    ///
    /// # Errors
    ///
    /// As [`Client::llama_load`].
    pub fn llama_unload(&self, key: &ApiKey, model: &str) -> Result<Request, BuildRefused> {
        not_empty(model)?;
        let body = serde_json::json!({ "model": model });
        self.send_json(Route::LlamaUnload, key, &[], &body)
    }

    /// `GET /props`: 200 even with nothing loaded.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] never in practice.
    pub fn props(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::Props, key, &[], Query::new())
    }

    /// `GET /slots`: owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::llama_flags`].
    pub fn slots(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::Slots, key, &[], Query::new())
    }

    /// `GET /metrics`: llama.cpp's metrics as Prometheus text; owner only.
    ///
    /// # Errors
    ///
    /// As [`Client::llama_flags`].
    pub fn metrics(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        Ok(self
            .read_at(Route::Metrics, key, &[], Query::new())?
            .accepting("text/plain"))
    }
}

/// The Mac-only checks of [`Client::mac_check`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacCheck {
    /// MLX int8 prompt processing.
    Int8Prefill,
    /// Apple Neural Engine prompt processing.
    AnePrefill,
    /// MLX fast draft checking.
    FastVerify,
    /// MLX draft models on disk.
    MlxDrafters,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_ids_keep_to_studios_pattern() {
        assert!(run_id("run_1-a").is_ok());
        assert!(run_id("").is_err());
        assert!(run_id("has.dot").is_err());
        assert!(run_id(&"a".repeat(129)).is_err());
    }

    #[test]
    fn answers_join_their_text_parts() {
        let messages: MessagesAnswer = serde_json::from_str(
            r#"{"model":"m","content":[{"type":"thinking","text":"x"},{"type":"text","text":"a"},{"type":"text","text":"b"}],"stop_reason":"end_turn"}"#,
        )
        .unwrap();
        assert_eq!(messages.text(), "ab");
        let responses: ResponsesAnswer = serde_json::from_str(
            r#"{"model":"m","status":"completed","output":[{"type":"reasoning","content":[]},{"type":"message","content":[{"type":"output_text","text":"yes"}]}]}"#,
        )
        .unwrap();
        assert_eq!(responses.text(), "yes");
    }
}
