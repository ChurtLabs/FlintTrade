//! Unsloth's Decision API, `/v1/systemone`, and its settings.
//!
//! The decision model reads an order's free-text note and answers typed
//! questions (choice, yes or no, score) with probabilities. FlintTrade asks
//! it through Studio's Decision API: any model the API serves can be the
//! decision model, from Studio's own list (`GET /api/settings/systemone`,
//! `models[]`) or the user's own fine-tuned ones, which Studio lists there
//! too. Laya is only the starting choice.
//!
//! This module holds the wire types and the reading of every answer, with
//! no input or output:
//!
//! - [`DecisionRequest`] and [`DecisionAnswer`]: one decision. The request
//!   always names the exact model, never `default` or another alias that
//!   follows Studio's configured model, and [`read_decision`] checks that
//!   the answer's `model` is that name and that every question came back.
//! - [`DecisionFailure`]: every refusal Studio can give, sorted by what it
//!   means for the order path. A note too long for the model's window, or
//!   too many decisions waiting, refuses that one order only and never
//!   marks the model down; anything that says the model or Studio is not
//!   right is [`DecisionFailure::Down`].
//! - [`DecisionSettings`], [`DecisionSettingsUpdate`]: the settings route,
//!   with [`DecisionSettings::readiness`] for the ready check Studio does not
//!   have and [`DecisionSettingsUpdate::switch`] that writes only what
//!   differs (any write unloads the model).
//!
//! What Studio does not give, and FlintTrade does not pretend it does: no
//! answer and no route carries the model file's revision or digest, and the
//! model list carries no context window for a model on PyTorch. The rules
//! that follow from that (Live stays closed on a model whose files
//! FlintTrade has not hashed itself) are in `flinttrade_core`'s decision
//! model rules.
//!
//! The shapes were read from Unsloth's source at [`SOURCE_COMMIT`], which
//! is the pin ([`crate::pin::UNSLOTH_COMMIT`], release [`SOURCE_VERSION`]),
//! and the fixtures in `tests/fixtures/decision_*` were written by hand from
//! it. They have not been checked against a running Studio.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::api::ErrorBody;

/// The Unsloth commit the Decision API's shapes were read from: the pin.
/// They were first read at `bb96b826`, 25 commits later, which changes no
/// file these shapes come from.
pub const SOURCE_COMMIT: &str = crate::pin::UNSLOTH_COMMIT;

/// The Unsloth release at [`SOURCE_COMMIT`].
pub const SOURCE_VERSION: &str = crate::pin::UNSLOTH_VERSION;

/// The most questions one request may ask.
pub const MAX_QUESTIONS: usize = 64;
/// The most options one choice question may have.
pub const MAX_OPTIONS: usize = 255;
/// The most levels one score question may have.
pub const MAX_SCORE_LEVELS: usize = 10;
/// The smallest and largest llama.cpp context Studio takes.
pub const NATIVE_CTX: std::ops::RangeInclusive<u32> = 512..=65_536;

/// Model names that follow Studio's configured model instead of naming
/// one. FlintTrade never sends them: if the configured model went missing,
/// `default` would quietly become another model.
pub const ALIASES: [&str; 3] = ["default", "laya", "jev-latest"];

/// Why a request or settings change was not built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestRefused {
    /// No model named.
    NoModel,
    /// An alias in [`ALIASES`] in place of an exact model name.
    AliasModel,
    /// A model name with spaces or control characters.
    BadModelName,
    /// No questions.
    NoQuestions,
    /// More than [`MAX_QUESTIONS`].
    TooManyQuestions,
    /// A question with an empty name.
    UnnamedQuestion,
    /// A choice with fewer than two options or more than [`MAX_OPTIONS`].
    Options,
    /// A score with no levels or more than [`MAX_SCORE_LEVELS`].
    Levels,
    /// A settings change that changes nothing; Studio would still unload
    /// the model, so it is never sent.
    NothingToChange,
    /// A settings change without `expected_enabled`: every change is a
    /// compare-and-set, so one made meanwhile in Studio is not overwritten.
    NoExpectation,
    /// A device or runtime FlintTrade does not know.
    UnknownSetting,
    /// A llama.cpp context outside [`NATIVE_CTX`].
    NativeCtx,
}

/// Checks that `model` names one model exactly.
///
/// # Errors
///
/// [`RequestRefused`] for an empty name, an alias or a name with spaces or
/// control characters.
pub fn check_model_name(model: &str) -> Result<(), RequestRefused> {
    if model.is_empty() {
        return Err(RequestRefused::NoModel);
    }
    if ALIASES.contains(&model) {
        return Err(RequestRefused::AliasModel);
    }
    if model.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(RequestRefused::BadModelName);
    }
    Ok(())
}

/// Percent-encodes `text` for a query value: letters, digits and `-._~`
/// stay.
#[must_use]
pub fn query_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// One typed question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Question {
    /// Pick one option; the answer gives each option's probability.
    Choice {
        /// What to decide.
        instructions: String,
        /// Each option's key and what it means.
        criteria: BTreeMap<String, String>,
    },
    /// Yes or no; the answer is the probability of yes.
    Noul {
        /// What to decide.
        instructions: String,
    },
    /// A level on a scale, lowest first.
    Score {
        /// What to decide.
        instructions: String,
        /// The levels, lowest first.
        criteria: Vec<String>,
    },
}

/// `POST /v1/systemone`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DecisionRequest {
    /// The exact model, as Studio lists it; never an alias.
    pub model: String,
    /// What the model reads: for an order, its side and note. Studio
    /// refuses text longer than the model's window (422) rather than
    /// cutting it.
    pub state: String,
    /// The questions, by name.
    pub questions: BTreeMap<String, Question>,
}

impl DecisionRequest {
    /// Checks the request against Studio's limits.
    ///
    /// # Errors
    ///
    /// The first [`RequestRefused`] found.
    pub fn check(&self) -> Result<(), RequestRefused> {
        check_model_name(&self.model)?;
        if self.questions.is_empty() {
            return Err(RequestRefused::NoQuestions);
        }
        if self.questions.len() > MAX_QUESTIONS {
            return Err(RequestRefused::TooManyQuestions);
        }
        for (name, question) in &self.questions {
            if name.trim().is_empty() {
                return Err(RequestRefused::UnnamedQuestion);
            }
            match question {
                Question::Choice { criteria, .. }
                    if criteria.len() < 2 || criteria.len() > MAX_OPTIONS =>
                {
                    return Err(RequestRefused::Options);
                }
                Question::Score { criteria, .. }
                    if criteria.is_empty() || criteria.len() > MAX_SCORE_LEVELS =>
                {
                    return Err(RequestRefused::Levels);
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// One answer.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Answer {
    /// The option picked, and each option's probability (rounded to four
    /// places). FlintTrade acts on the probabilities, never on
    /// `confidence`.
    Choice {
        /// The option picked.
        choice: String,
        /// How even the spread is; not used by FlintTrade.
        #[serde(default)]
        confidence: Option<f64>,
        /// Each option's probability.
        probabilities: BTreeMap<String, f64>,
    },
    /// The probability of yes, 0 to 1.
    Noul {
        /// The probability of yes.
        noul: f64,
    },
    /// The level, counted from 0, with each level's probability.
    Score {
        /// The level, as a float counted from 0.
        score: f64,
        /// How even the spread is; not used by FlintTrade.
        #[serde(default)]
        confidence: Option<f64>,
        /// Each level's label, by its number.
        #[serde(default)]
        legend: BTreeMap<String, String>,
        /// Each level's probability, by its number.
        #[serde(default)]
        probabilities: BTreeMap<String, f64>,
    },
    /// A type a newer Studio sends that FlintTrade does not know. An answer
    /// holding one is unreadable for the question it answers.
    #[serde(other)]
    Unknown,
}

impl Answer {
    /// Whether this answers `question`: the same type, and for a choice,
    /// probabilities for exactly its options.
    #[must_use]
    pub fn answers(&self, question: &Question) -> bool {
        let probability = |p: &f64| p.is_finite() && (0.0..=1.0).contains(p);
        match (self, question) {
            (
                Self::Choice {
                    choice,
                    probabilities,
                    ..
                },
                Question::Choice { criteria, .. },
            ) => {
                criteria.contains_key(choice)
                    && probabilities.keys().eq(criteria.keys())
                    && probabilities.values().all(probability)
            }
            (Self::Noul { noul }, Question::Noul { .. }) => probability(noul),
            (Self::Score { score, .. }, Question::Score { criteria, .. }) => {
                score.is_finite()
                    && *score >= 0.0
                    && *score <= criteria.len().saturating_sub(1) as f64
            }
            _ => false,
        }
    }
}

/// Token counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
pub struct DecisionUsage {
    /// Tokens read, question included.
    #[serde(default)]
    pub input_tokens: u64,
    /// Always 0: a decision model writes nothing.
    #[serde(default)]
    pub output_tokens: u64,
}

/// The answer to [`DecisionRequest`].
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DecisionAnswer {
    /// The model that answered.
    pub model: String,
    /// The answers, by question name.
    pub answers: BTreeMap<String, Answer>,
    /// Token counts.
    #[serde(default)]
    pub usage: DecisionUsage,
}

/// Why the decision model is down: new orders stop, in Practice as in Live.
/// Exits, reduce-only orders, square-off and the kill switch never ask the
/// decision model, so none of these stops them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownReason {
    /// Nothing answered at Studio's address: connection refused.
    NotRunning,
    /// No answer in time.
    TimedOut,
    /// 404: the Decision API is turned off in Studio's settings.
    ApiOff,
    /// 401: the order path's key is wrong, revoked or expired.
    KeyRefused,
    /// 403: the key cannot reach the route, or the model is not the one
    /// configured (an inference-only key reaches only that one).
    Forbidden,
    /// 400: Studio does not know the model name.
    UnknownModel(String),
    /// 503 `model_unavailable`: the model failed to load, with Studio's
    /// reason.
    LoadFailed(String),
    /// 409 `gpu_busy`, or 503 while a training run holds the GPU: a model
    /// on the GPU is pushed out by training or chat.
    GpuBusy,
    /// The answer named another model than the one asked for.
    WrongModel {
        /// The model asked for.
        asked: String,
        /// The model that answered.
        answered: String,
    },
    /// The answer could not be read, or left a question unanswered.
    Unreadable,
    /// Any other status.
    Failed(u16),
}

impl DownReason {
    /// A stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::NotRunning => "studio_not_running",
            Self::TimedOut => "studio_timed_out",
            Self::ApiOff => "decision_api_off",
            Self::KeyRefused => "key_refused",
            Self::Forbidden => "key_forbidden",
            Self::UnknownModel(_) => "unknown_model",
            Self::LoadFailed(_) => "model_unavailable",
            Self::GpuBusy => "gpu_busy",
            Self::WrongModel { .. } => "wrong_model",
            Self::Unreadable => "unreadable",
            Self::Failed(_) => "studio_failed",
        }
    }
}

/// Why one order was refused, with the decision model still up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrderOnly {
    /// 422 for a state longer than the model's window: "The note is too
    /// long to admit". Never marks the model down.
    NoteTooLong,
    /// 529: more than eight decisions are waiting.
    Overloaded {
        /// Seconds Studio asks to wait.
        retry_after: u64,
    },
    /// Another 422: Studio refused this request's contents.
    Refused(String),
}

impl OrderOnly {
    /// A stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::NoteTooLong => "note_too_long",
            Self::Overloaded { .. } => "decision_overloaded",
            Self::Refused(_) => "decision_request_refused",
        }
    }
}

/// What a failed decision means for the order path. Every one of them
/// refuses the new order it was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecisionFailure {
    /// The decision model is down: new orders stop until it is ready.
    Down(DownReason),
    /// 503 `model_loading`: the model is loading, downloading or reloading.
    /// Retried in the background with its own limit, never inside an order.
    StillLoading {
        /// Seconds Studio asks to wait.
        retry_after: u64,
    },
    /// This order only.
    Order(OrderOnly),
}

/// How the request to Studio failed before any answer came.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// Connection refused, or the name did not resolve.
    NotRunning,
    /// No answer in time.
    TimedOut,
    /// The connection broke, or the answer was too large.
    Broken,
}

impl DecisionFailure {
    /// The failure a transport fault means: always down.
    #[must_use]
    pub const fn of_transport(fault: Transport) -> Self {
        Self::Down(match fault {
            Transport::NotRunning => DownReason::NotRunning,
            Transport::TimedOut => DownReason::TimedOut,
            Transport::Broken => DownReason::Unreadable,
        })
    }

    /// A stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Down(reason) => reason.code(),
            Self::StillLoading { .. } => "still_loading",
            Self::Order(order) => order.code(),
        }
    }

    /// Whether this refuses only the one order and leaves the model up.
    #[must_use]
    pub const fn is_order_only(&self) -> bool {
        matches!(self, Self::Order(_))
    }
}

/// The text of an error body, lower-cased, for finding Studio's codes in
/// it: the `detail`, whether a text, a list or an object holding `error`.
fn error_text(body: &[u8]) -> String {
    match serde_json::from_slice::<ErrorBody>(body) {
        Ok(ErrorBody {
            detail: serde_json::Value::String(text),
        }) => text,
        Ok(ErrorBody { detail }) => detail.to_string(),
        Err(_) => String::from_utf8_lossy(body).chars().take(400).collect(),
    }
}

/// Words Studio's refusal of a too-long state uses.
fn says_too_long(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    ["too long", "token", "context", "length", "exceed"]
        .iter()
        .any(|word| text.contains(word))
}

/// Reads the answer to `asked`: its status, its `Retry-After` in seconds
/// when it had one, and its body.
///
/// # Errors
///
/// [`DecisionFailure`] for every refusal, sorted as Studio's error table
/// says, and [`DownReason::WrongModel`] or [`DownReason::Unreadable`] for a
/// 200 that names another model or does not answer every question.
pub fn read_decision(
    asked: &DecisionRequest,
    status: u16,
    retry_after: Option<u64>,
    body: &[u8],
) -> Result<DecisionAnswer, DecisionFailure> {
    let down = |reason| Err(DecisionFailure::Down(reason));
    match status {
        200 => {
            let Ok(answer) = serde_json::from_slice::<DecisionAnswer>(body) else {
                return down(DownReason::Unreadable);
            };
            if answer.model != asked.model {
                return down(DownReason::WrongModel {
                    asked: asked.model.clone(),
                    answered: answer.model,
                });
            }
            let complete = asked.questions.iter().all(|(name, question)| {
                answer
                    .answers
                    .get(name)
                    .is_some_and(|given| given.answers(question))
            });
            if !complete {
                return down(DownReason::Unreadable);
            }
            Ok(answer)
        }
        400 => down(DownReason::UnknownModel(error_text(body))),
        401 => down(DownReason::KeyRefused),
        403 => down(DownReason::Forbidden),
        404 => down(DownReason::ApiOff),
        409 => down(if error_text(body).contains("gpu_busy") {
            DownReason::GpuBusy
        } else {
            DownReason::Failed(409)
        }),
        422 => {
            let text = error_text(body);
            Err(DecisionFailure::Order(if says_too_long(&text) {
                OrderOnly::NoteTooLong
            } else {
                OrderOnly::Refused(text)
            }))
        }
        503 => {
            let text = error_text(body);
            if text.contains("model_loading") {
                Err(DecisionFailure::StillLoading {
                    retry_after: retry_after.unwrap_or(5),
                })
            } else if text.contains("model_unavailable") {
                down(DownReason::LoadFailed(text))
            } else if text.contains("gpu") || text.contains("training") || retry_after == Some(30) {
                down(DownReason::GpuBusy)
            } else {
                down(DownReason::Failed(503))
            }
        }
        529 => Err(DecisionFailure::Order(OrderOnly::Overloaded {
            retry_after: retry_after.unwrap_or(1),
        })),
        other => down(DownReason::Failed(other)),
    }
}

/// Where a decision model runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Device {
    /// The processor: training and chat never push it out.
    Cpu,
    /// The graphics card: shared with training and chat.
    Gpu,
    /// A device a newer Studio names that FlintTrade does not know. Never
    /// sent.
    #[serde(other, skip_serializing)]
    Unknown,
}

/// The runtime a decision model runs on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Backend {
    /// Studio picks.
    #[serde(rename = "auto")]
    Auto,
    /// llama.cpp, for GGUF models.
    #[serde(rename = "llama.cpp")]
    LlamaCpp,
    /// MLX, on Apple Silicon.
    #[serde(rename = "mlx")]
    Mlx,
    /// PyTorch.
    #[serde(rename = "pytorch")]
    Pytorch,
    /// A runtime a newer Studio names that FlintTrade does not know. Never
    /// sent.
    #[serde(other, skip_serializing)]
    Unknown,
}

/// Where a decision model comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelKind {
    /// Studio's own list; Studio downloads it.
    Catalog,
    /// A model fine-tuned in Studio, from its outputs folder.
    FineTune,
    /// A kind a newer Studio names that FlintTrade does not know.
    #[serde(other)]
    Unknown,
}

/// One model in [`DecisionSettings::models`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DecisionModel {
    /// The exact name, for [`DecisionRequest::model`].
    pub name: String,
    /// What it is.
    #[serde(default)]
    pub description: Option<String>,
    /// The download, in bytes.
    #[serde(default)]
    pub download_bytes: Option<u64>,
    /// Where it comes from.
    pub kind: ModelKind,
    /// Its name to show.
    #[serde(default)]
    pub label: Option<String>,
    /// Whether it can run here; a model that cannot is never offered.
    #[serde(default)]
    pub available: bool,
    /// Why not, when it cannot.
    #[serde(default)]
    pub unavailable_reason: Option<String>,
    /// Whether it runs only on llama.cpp (a GGUF model).
    #[serde(default)]
    pub llama_cpp_only: bool,
}

/// `GET /api/settings/systemone`, and the answer to a change.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DecisionSettings {
    /// Whether the Decision API answers; off answers 404.
    pub enabled: bool,
    /// Whether Studio's environment forces it off.
    #[serde(default)]
    pub enabled_locked: bool,
    /// The configured model.
    #[serde(default)]
    pub model: Option<String>,
    /// Whether Studio's environment fixes the model.
    #[serde(default)]
    pub model_locked: bool,
    /// The device asked for.
    #[serde(default)]
    pub device: Option<Device>,
    /// Whether Studio's environment fixes the device.
    #[serde(default)]
    pub device_locked: bool,
    /// Whether this computer has a GPU Studio can use.
    #[serde(default)]
    pub gpu_available: bool,
    /// Every model the Decision API can serve here.
    #[serde(default)]
    pub models: Vec<DecisionModel>,
    /// The model in memory now.
    #[serde(default)]
    pub loaded_model: Option<String>,
    /// Where it runs.
    #[serde(default)]
    pub loaded_device: Option<Device>,
    /// The model being loaded.
    #[serde(default)]
    pub loading_model: Option<String>,
    /// Whether a runtime is being installed.
    #[serde(default)]
    pub installing: Option<serde_json::Value>,
    /// The last load's error.
    #[serde(default)]
    pub error: Option<String>,
    /// The runtime asked for.
    #[serde(default)]
    pub backend: Option<Backend>,
    /// The runtime that will be used.
    #[serde(default)]
    pub effective_backend: Option<Backend>,
    /// The runtime in use.
    #[serde(default)]
    pub loaded_backend: Option<Backend>,
    /// Why Auto fell back to another runtime.
    #[serde(default)]
    pub fallback_reason: Option<String>,
    /// llama.cpp's context, in tokens.
    #[serde(default)]
    pub native_ctx: Option<u32>,
}

/// Where the configured decision model stands, read from the settings.
/// Studio has no ready flag; this is the check it does not do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Readiness {
    /// Turned off.
    Off,
    /// Another model is configured.
    OtherModel(Option<String>),
    /// Configured for another device than the model's own.
    OtherDevice,
    /// A runtime is being installed.
    Installing,
    /// Loading.
    Loading,
    /// The last load failed, with Studio's reason.
    Failed(String),
    /// Configured but not in memory: it loads on the next decision, so a
    /// warm-up decision is due.
    NotLoaded,
    /// In memory on the right device. A warm-up decision that names it
    /// still has to come back before orders use it.
    Loaded,
}

impl DecisionSettings {
    /// Where `model`, meant to run on `device`, stands.
    #[must_use]
    pub fn readiness(&self, model: &str, device: Device) -> Readiness {
        if !self.enabled {
            return Readiness::Off;
        }
        if self.model.as_deref() != Some(model) {
            return Readiness::OtherModel(self.model.clone());
        }
        if self.device != Some(device) {
            return Readiness::OtherDevice;
        }
        if let Some(error) = &self.error {
            return Readiness::Failed(error.clone());
        }
        if self.is_installing() {
            return Readiness::Installing;
        }
        if self.loading_model.as_deref() == Some(model) {
            return Readiness::Loading;
        }
        if self.loaded_model.as_deref() == Some(model) && self.loaded_device == Some(device) {
            Readiness::Loaded
        } else {
            Readiness::NotLoaded
        }
    }

    /// Whether a runtime is being installed: `installing` is true, or any
    /// other value but false and null.
    #[must_use]
    pub fn is_installing(&self) -> bool {
        !matches!(
            self.installing,
            None | Some(serde_json::Value::Null | serde_json::Value::Bool(false))
        )
    }

    /// The model named `name`, when Studio lists it.
    #[must_use]
    pub fn find(&self, name: &str) -> Option<&DecisionModel> {
        self.models.iter().find(|model| model.name == name)
    }

    /// The context window Studio gives for `name`, in tokens: llama.cpp's
    /// `native_ctx`, for a model that runs on llama.cpp. `None` for a model
    /// on PyTorch, whose window the settings do not carry.
    #[must_use]
    pub fn context_tokens(&self, name: &str) -> Option<u32> {
        let on_llama = self.find(name).is_some_and(|m| m.llama_cpp_only)
            || (self.model.as_deref() == Some(name)
                && self.effective_backend == Some(Backend::LlamaCpp));
        on_llama.then_some(self.native_ctx).flatten()
    }
}

/// `PUT /api/settings/systemone` and `POST .../validate`. Every field is
/// left out when `None`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct DecisionSettingsUpdate {
    /// Turn the Decision API on or off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// The model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The device.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<Device>,
    /// The runtime.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend: Option<Backend>,
    /// llama.cpp's context, in tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_ctx: Option<u32>,
    /// What `enabled` must still be, or Studio answers 409.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_enabled: Option<bool>,
    /// What `model` must still be, or Studio answers 409.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_model: Option<String>,
}

impl DecisionSettingsUpdate {
    /// The change that turns the Decision API on with `model` on `device`,
    /// from the settings read just before: only the values that differ,
    /// guarded by what was read. `None` when nothing differs, since any
    /// write unloads the model.
    #[must_use]
    pub fn switch(current: &DecisionSettings, model: &str, device: Device) -> Option<Self> {
        let update = Self {
            enabled: (!current.enabled).then_some(true),
            model: (current.model.as_deref() != Some(model)).then(|| model.to_owned()),
            device: (current.device != Some(device)).then_some(device),
            backend: None,
            native_ctx: None,
            expected_enabled: Some(current.enabled),
            expected_model: current.model.clone(),
        };
        update.changes_something().then_some(update)
    }

    fn changes_something(&self) -> bool {
        self.enabled.is_some()
            || self.model.is_some()
            || self.device.is_some()
            || self.backend.is_some()
            || self.native_ctx.is_some()
    }

    /// Checks the change.
    ///
    /// # Errors
    ///
    /// [`RequestRefused`] for a change that changes nothing, carries no
    /// `expected_enabled`, names an alias or an unknown device or runtime,
    /// or a context outside [`NATIVE_CTX`].
    pub fn check(&self) -> Result<(), RequestRefused> {
        if !self.changes_something() {
            return Err(RequestRefused::NothingToChange);
        }
        if self.expected_enabled.is_none() {
            return Err(RequestRefused::NoExpectation);
        }
        if let Some(model) = &self.model {
            check_model_name(model)?;
        }
        if self.device == Some(Device::Unknown) || self.backend == Some(Backend::Unknown) {
            return Err(RequestRefused::UnknownSetting);
        }
        if self
            .native_ctx
            .is_some_and(|ctx| !NATIVE_CTX.contains(&ctx))
        {
            return Err(RequestRefused::NativeCtx);
        }
        Ok(())
    }
}

/// `GET /api/settings/systemone/resolve`: what a model would download.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Resolved {
    /// The repository it comes from.
    #[serde(default)]
    pub repo: Option<String>,
    /// The files.
    #[serde(default)]
    pub files: Vec<String>,
    /// Their size, in bytes.
    #[serde(default)]
    pub size_bytes: Option<u64>,
    /// Whether they are already on disk.
    #[serde(default)]
    pub cached: bool,
    /// Why it cannot be resolved.
    #[serde(default)]
    pub error: Option<String>,
}

/// One decision model on a saved remote connection, from
/// `GET /api/settings/systemone/connections`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RemoteDecisionModel {
    /// The name for [`DecisionRequest::model`].
    pub name: String,
    /// The connection's id.
    #[serde(default)]
    pub provider_id: Option<String>,
    /// The provider.
    #[serde(default)]
    pub provider: Option<String>,
    /// The provider's model.
    #[serde(default)]
    pub model: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tilt() -> Question {
        Question::Choice {
            instructions: "Does the note show tilt?".to_owned(),
            criteria: BTreeMap::from([
                ("A".to_owned(), "No".to_owned()),
                ("B".to_owned(), "Yes".to_owned()),
            ]),
        }
    }

    fn request(model: &str) -> DecisionRequest {
        DecisionRequest {
            model: model.to_owned(),
            state: "Order side: BUY\nNote:\nBreakout above the day's high.".to_owned(),
            questions: BTreeMap::from([("tilt".to_owned(), tilt())]),
        }
    }

    #[test]
    fn aliases_are_never_sent() {
        for alias in ALIASES {
            assert_eq!(request(alias).check(), Err(RequestRefused::AliasModel));
        }
        assert_eq!(request("").check(), Err(RequestRefused::NoModel));
        assert_eq!(
            request("laya english").check(),
            Err(RequestRefused::BadModelName)
        );
        assert_eq!(request("laya-english").check(), Ok(()));
    }

    #[test]
    fn limits_follow_studio() {
        let mut many = request("laya-english");
        many.questions = (0..=MAX_QUESTIONS)
            .map(|i| (format!("q{i}"), tilt()))
            .collect();
        assert_eq!(many.check(), Err(RequestRefused::TooManyQuestions));
        let mut one = request("laya-english");
        one.questions.insert(
            "lonely".to_owned(),
            Question::Choice {
                instructions: String::new(),
                criteria: BTreeMap::from([("A".to_owned(), "only".to_owned())]),
            },
        );
        assert_eq!(one.check(), Err(RequestRefused::Options));
        let mut levels = request("laya-english");
        levels.questions.insert(
            "s".to_owned(),
            Question::Score {
                instructions: String::new(),
                criteria: (0..=MAX_SCORE_LEVELS).map(|i| i.to_string()).collect(),
            },
        );
        assert_eq!(levels.check(), Err(RequestRefused::Levels));
    }

    #[test]
    fn an_escaped_name_keeps_only_safe_bytes() {
        assert_eq!(
            query_escape("laya-ft:flinttrade laya/1"),
            "laya-ft%3Aflinttrade%20laya%2F1"
        );
    }

    #[test]
    fn a_too_long_note_refuses_the_order_only() {
        let asked = request("laya-english");
        let failure = read_decision(
            &asked,
            422,
            None,
            br#"{"detail":{"error":{"type":"invalid_request_error","message":"state is 913 tokens; laya-english reads at most 512 tokens"}}}"#,
        )
        .unwrap_err();
        assert_eq!(failure, DecisionFailure::Order(OrderOnly::NoteTooLong));
        assert!(failure.is_order_only());
        assert_eq!(failure.code(), "note_too_long");
    }

    #[test]
    fn transport_faults_are_down() {
        assert_eq!(
            DecisionFailure::of_transport(Transport::NotRunning),
            DecisionFailure::Down(DownReason::NotRunning)
        );
        assert!(!DecisionFailure::of_transport(Transport::TimedOut).is_order_only());
    }
}
