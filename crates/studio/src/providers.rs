//! Studio's connections to outside AI providers (`/api/providers`): the
//! saved connections, the provider types Studio knows, their models and
//! prices, and a connection check.
//!
//! FlintTrade's cloud AI goes only through the user's own ChatGPT sign-in
//! with Codex, so these only read what the user set up in Studio. Studio
//! never lends a saved provider key to an API key, and FlintTrade sends
//! none: its requests have no field for `encrypted_api_key`, a saved
//! connection's id or extra headers. A list or a check therefore reaches
//! only a provider that takes no key, such as a local server on the user's
//! own network. A check answers 200 even when it fails; read `success`. Every
//! route goes with the user's full key. Nothing here places, changes or
//! cancels an order.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::client::{BuildRefused, Client, Query, Request, Route};
use crate::key::ApiKey;

/// A saved connection, as a key sees it: its extra headers come back
/// empty.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Provider {
    /// Its id.
    pub id: String,
    /// The provider type.
    pub provider_type: String,
    /// The user's name for it.
    pub display_name: String,
    /// Its address.
    pub base_url: String,
    /// On.
    #[serde(default)]
    pub is_enabled: bool,
    /// A key is saved; Studio never sends it.
    #[serde(default)]
    pub has_api_key: bool,
    /// `api_key`, `chatgpt_oauth` or `github_oauth`.
    #[serde(default)]
    pub auth_kind: String,
    /// `disconnected`, `connected` or `reauthorization_required`.
    #[serde(default)]
    pub auth_status: String,
    /// Models turned on.
    #[serde(default)]
    pub models: Vec<String>,
    /// Shared with every account.
    #[serde(default)]
    pub shared: bool,
    /// Made.
    pub created_at: String,
    /// Changed.
    pub updated_at: String,
    /// The rest (limits, compaction, the models found), as sent.
    #[serde(flatten)]
    pub more: BTreeMap<String, Value>,
}

/// A provider type Studio knows.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ProviderType {
    /// Its id.
    pub provider_type: String,
    /// Its name.
    pub display_name: String,
    /// Its default address.
    pub base_url: String,
    /// Well-known models.
    #[serde(default)]
    pub default_models: Vec<String>,
    /// `api_key`, `chatgpt_oauth` or `github_oauth`.
    #[serde(default)]
    pub auth_kind: String,
    /// Shown in Studio only through a preset.
    #[serde(default)]
    pub hidden: bool,
    /// The rest (what it supports, how models are listed), as sent.
    #[serde(flatten)]
    pub more: BTreeMap<String, Value>,
}

/// A provider's model.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ProviderModel {
    /// Its id.
    pub id: String,
    /// Its name.
    #[serde(default)]
    pub display_name: String,
    /// Its context length.
    #[serde(default)]
    pub context_length: Option<u64>,
    /// Who made it.
    #[serde(default)]
    pub owned_by: Option<String>,
    /// What it can do.
    #[serde(default)]
    pub capabilities: Option<Vec<String>>,
}

/// What a provider's model can do.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ModelCapability {
    /// Its id.
    pub id: String,
    /// What it reads.
    #[serde(default)]
    pub input_modalities: Option<Vec<String>>,
    /// Its longest answer.
    #[serde(default)]
    pub max_output_tokens: Option<u64>,
    /// Parameters it takes.
    #[serde(default)]
    pub supported_parameters: Option<Vec<String>>,
    /// Its reasoning settings, as sent.
    #[serde(default)]
    pub reasoning: Option<Value>,
}

/// `GET /api/providers/model-catalog`: the daily models.dev catalogue.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ModelCatalog {
    /// When fetched, seconds since 1970.
    pub fetched_at: f64,
    /// By provider and model.
    pub providers: BTreeMap<String, BTreeMap<String, Value>>,
}

/// `GET /api/providers/public-key`: the key a provider key is encrypted to.
/// FlintTrade sends no provider key, so it only reads this.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PublicKey {
    /// PEM.
    pub public_key: String,
    /// Its fingerprint; it changes when Studio restarts.
    pub fingerprint: String,
}

/// `POST /api/providers/test`: 200 even when the check failed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ProviderCheck {
    /// It worked.
    pub success: bool,
    /// What happened.
    pub message: String,
    /// Models found.
    #[serde(default)]
    pub models_count: Option<u64>,
    /// `auth`, `billing`, `rate_limit`, `not_found`, `unreachable`,
    /// `timeout`, `invalid_url` or `other`.
    #[serde(default)]
    pub error_kind: Option<String>,
}

/// `POST /api/providers/{provider_id}/served-window`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct ServedWindow {
    /// The context the connection really serves.
    #[serde(default)]
    pub context_length: Option<u64>,
}

/// A provider to list models from or check, with no key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProviderTarget {
    /// The provider type, from the registry.
    pub provider_type: String,
    /// Its address, when not the registry's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// `chat_completions` unless the provider needs another.
    pub api_type: String,
}

fn target_ok(target: &ProviderTarget) -> Result<(), BuildRefused> {
    let address_ok = target.base_url.as_deref().is_none_or(|url| {
        let lower = url.to_ascii_lowercase();
        (lower.starts_with("http://") || lower.starts_with("https://"))
            && !url.chars().any(char::is_control)
    });
    if target.provider_type.trim().is_empty() || !address_ok {
        Err(BuildRefused::BadSetting(
            "a provider type and an http(s) address",
        ))
    } else {
        Ok(())
    }
}

impl Client {
    /// `GET /api/providers/`: the saved connections.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key, as for
    /// every call here.
    pub fn providers(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::Providers, key, &[], Query::new())
    }

    /// `GET /api/providers/registry`; `hidden` adds the presets Studio
    /// shows only through its own forms.
    ///
    /// # Errors
    ///
    /// As [`Client::providers`].
    pub fn provider_registry(&self, key: &ApiKey, hidden: bool) -> Result<Request, BuildRefused> {
        let query = Query::new().flag("include_hidden", hidden);
        self.read_at(Route::ProviderRegistry, key, &[], query)
    }

    /// `GET /api/providers/model-catalog`: 503 when Studio is offline and
    /// never fetched it.
    ///
    /// # Errors
    ///
    /// As [`Client::providers`].
    pub fn provider_catalog(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ProviderCatalog, key, &[], Query::new())
    }

    /// `GET /api/providers/pricing`: prices a million tokens.
    ///
    /// # Errors
    ///
    /// As [`Client::providers`].
    pub fn provider_pricing(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ProviderPricing, key, &[], Query::new())
    }

    /// `GET /api/providers/public-key`.
    ///
    /// # Errors
    ///
    /// As [`Client::providers`].
    pub fn provider_public_key(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ProviderPublicKey, key, &[], Query::new())
    }

    /// `POST /api/providers/models`: what a keyless provider offers.
    ///
    /// # Errors
    ///
    /// As [`Client::providers`], and [`BuildRefused::BadSetting`] for no
    /// provider type or an address that is not http(s).
    pub fn provider_models(
        &self,
        key: &ApiKey,
        target: &ProviderTarget,
    ) -> Result<Request, BuildRefused> {
        target_ok(target)?;
        self.send_json(Route::ProviderModels, key, &[], target)
    }

    /// `POST /api/providers/model-capabilities`.
    ///
    /// # Errors
    ///
    /// As [`Client::provider_models`].
    pub fn provider_capabilities(
        &self,
        key: &ApiKey,
        target: &ProviderTarget,
    ) -> Result<Request, BuildRefused> {
        target_ok(target)?;
        self.send_json(Route::ProviderCapabilities, key, &[], target)
    }

    /// `POST /api/providers/test`: a keyless provider, with a model for
    /// those that need a chat to check.
    ///
    /// # Errors
    ///
    /// As [`Client::provider_models`].
    pub fn provider_test(
        &self,
        key: &ApiKey,
        target: &ProviderTarget,
        model: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        target_ok(target)?;
        let mut body = serde_json::to_value(target).unwrap_or_default();
        if let (Some(fields), Some(model)) = (body.as_object_mut(), model) {
            fields.insert("model_id".to_owned(), model.into());
        }
        self.send_json(Route::ProviderTest, key, &[], &body)
    }

    /// `POST /api/providers/{provider_id}/served-window?model=`: the
    /// context a saved connection's model really serves. For Ollama this
    /// loads the model there.
    ///
    /// # Errors
    ///
    /// As [`Client::providers`], and [`BuildRefused::BadPart`] for an id or
    /// a model a path or query cannot hold.
    pub fn provider_served_window(
        &self,
        key: &ApiKey,
        provider: &str,
        model: &str,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ProviderServedWindow,
            key,
            &[("provider_id", provider)],
            Query::new().text("model", model),
        )
    }
}
