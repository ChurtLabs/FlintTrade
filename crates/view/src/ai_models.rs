//! The Models page's data: which AI providers are connected, which AI has
//! each job, and what this computer can run. The host answers it on
//! [`crate::engine::route::AI_MODELS`]; a key is never in it.

use serde::{Deserialize, Serialize};

use crate::words::ai_models as w;

/// Everything the page shows.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AiModels {
    /// Every provider, in the order to show them.
    pub providers: Vec<AiProvider>,
    /// The AI that chooses the agent's trades; the one loaded in Unsloth
    /// Studio when there is none.
    pub chooser: Option<AiSeat>,
    /// The AI that reads the morning's news and events, likewise.
    pub reader: Option<AiSeat>,
    /// The AI that answers the person's own questions, likewise. Older
    /// engines have none.
    #[serde(default)]
    pub helper: Option<AiSeat>,
    /// This computer.
    pub computer: AiComputer,
}

/// One provider.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AiProvider {
    /// Its code.
    pub code: String,
    /// Whether FlintTrade can use it at all.
    pub open: bool,
    /// Whether the model runs at the user's own place.
    pub own: bool,
    /// Whether the user names its address.
    pub has_address: bool,
    /// Whether it needs a key.
    pub needs_key: bool,
    /// The address the user named.
    pub address: Option<String>,
    /// Whether it can be asked: its key or address is kept.
    pub connected: bool,
    /// Whether a key is kept.
    pub has_key: bool,
    /// What its own rules say about trading alone.
    pub warning: Option<AiWarning>,
}

/// What a cloud provider's rules say about an AI that trades.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiWarning {
    /// What they say, by code.
    pub code: String,
    /// Where they are; empty when they are not known.
    pub rules: String,
    /// The day they were read.
    pub read_on: String,
}

/// The AI that has one job.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AiSeat {
    /// The provider's code.
    pub provider: String,
    /// The model's exact name.
    pub model: String,
    /// Whether it may be asked now: `ready`, or why not, by code.
    pub state: String,
    /// The first characters of this choice's own name.
    pub version: String,
    /// The model the provider said answered the test.
    pub answers_as: String,
    /// How long that answer took, in milliseconds.
    pub millis: u64,
    /// The tokens it used, where the provider said so.
    pub tokens: Option<u64>,
    /// When it was tested.
    pub tested_at: String,
}

/// This computer.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AiComputer {
    /// The processor's name.
    pub processor: String,
    /// Its cores.
    pub cores: Option<u32>,
    /// Main memory, in bytes.
    pub memory: Option<u64>,
    /// Free space on the workspace's disk, in bytes.
    pub disk_free: Option<u64>,
    /// The graphics card's name.
    pub card: Option<String>,
    /// Its own memory, in bytes.
    pub card_memory: Option<u64>,
    /// Whether the graphics part shares the main memory.
    pub shared: bool,
    /// How models of some usual sizes would run.
    pub sizes: Vec<AiSize>,
    /// Whether a cloud provider or a small model suits it better.
    pub weak: bool,
}

/// How a model of one size would run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiSize {
    /// The size, as it stands in a model's name.
    pub size: String,
    /// The memory it needs, in bytes.
    pub needs: u64,
    /// `well`, `slowly` or `not`; `None` when that is not known.
    pub fit: Option<String>,
}

/// The models one provider offers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AiModelList {
    /// The models.
    pub models: Vec<AiModel>,
    /// What is left of the key's own spending limit, in US dollars, where
    /// the provider says so.
    pub remaining_usd: Option<f64>,
}

/// One model.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiModel {
    /// Its exact name.
    pub id: String,
    /// For one on this computer: `well`, `slowly` or `not`.
    pub fit: Option<String>,
}

/// An answer of the reader.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiAnswer {
    /// What it said.
    pub text: String,
    /// The model that said it.
    pub model: String,
}

/// A provider's name.
#[must_use]
pub fn provider_name(code: &str) -> &str {
    match code {
        "local" => "Unsloth Studio",
        "own_server" => w::OWN_SERVER,
        "open_ai" => "OpenAI",
        "claude" => "Claude",
        "gemini" => "Gemini",
        "grok" => "Grok",
        "open_router" => "OpenRouter",
        "other" => w::OTHER,
        "copilot" => "GitHub Copilot",
        other => other,
    }
}

/// Why an AI gave no answer, or may not be asked.
#[must_use]
pub fn reason(code: &str) -> &'static str {
    match code {
        "ready" => w::READY,
        "not_connected" => w::NOT_CONNECTED,
        "warn_first" => w::WARN_FIRST,
        "no_key" => w::NO_KEY,
        "moved" => w::MOVED,
        "another_model" => w::ANOTHER_MODEL,
        "changed" => w::CHANGED,
        "unreadable_settings" => w::UNREADABLE_SETTINGS,
        "not_loaded" => w::NOT_LOADED,
        "not_reached" => w::NOT_REACHED,
        "too_slow" => w::TOO_SLOW,
        "key_refused" => w::KEY_REFUSED,
        "no_credit" => w::NO_CREDIT,
        "no_such_model" => w::NO_SUCH_MODEL,
        "not_able" => w::NOT_ABLE,
        "busy" => w::BUSY,
        "refused" => w::REFUSED,
        "cut" => w::CUT,
        _ => w::UNREADABLE,
    }
}

/// What a provider's rules say, in words.
#[must_use]
pub fn warning(code: &str) -> &'static str {
    match code {
        "prohibits_high_stakes_decisions" => w::RULES_PROHIBIT,
        "passes_on_the_makers_rules" => w::RULES_OF_MAKER,
        "rules_not_known" => w::RULES_NOT_KNOWN,
        _ => w::RULES_REVIEW,
    }
}
