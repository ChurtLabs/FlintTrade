//! Studio's older model routes (`/api/models/*`), the chat template routes
//! and the fit check.
//!
//! The older routes answer much as the hub's do ([`crate::hub`]); the
//! client builds them all, and FlintTrade reads them with the hub's types
//! where the shapes are the same. Three return real folder paths even to a
//! key (`cached-model-path`, `loras`, `checkpoints`): never log them.
//!
//! [`Client::kv_cache_estimate`] is the fit check: the memory a downloaded
//! GGUF needs at a context length. [`fit`] compares it with the graphics
//! card's free memory; Studio gives no verdict itself.

use serde::{Deserialize, Serialize};

use crate::client::{BuildRefused, Client, Query, Request, Route};
use crate::hub::{AddScanFolder, CachedTarget};
use crate::key::ApiKey;

/// `GET /api/models/kv-cache-estimate`: every field is null when Studio
/// cannot size the model (not downloaded, not GGUF), so null is unknown,
/// never zero.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct KvEstimate {
    /// The weights.
    pub weights_bytes: Option<u64>,
    /// The KV cache at `n_ctx`.
    pub kv_bytes: Option<u64>,
    /// llama.cpp's working buffers.
    pub compute_bytes: Option<u64>,
    /// The image projector.
    pub projector_bytes: Option<u64>,
    /// A draft model.
    pub spec_bytes: Option<u64>,
    /// All of it.
    pub total_bytes: Option<u64>,
    /// What lands on the graphics card.
    pub gpu_bytes: Option<u64>,
    /// What stays on the card at the shortest context, with the rest moved
    /// to the processor.
    pub gpu_floor_bytes: Option<u64>,
    /// The model's own context length.
    pub native_context: Option<u64>,
    /// The context priced.
    pub n_ctx: Option<u64>,
    /// False when the loader may shrink the context to fit.
    pub context_is_pinned: Option<bool>,
}

/// What [`fit`] says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// It fits on the card with room to spare.
    Fits,
    /// It fits only with part of it on the processor: slower.
    PartlyOnProcessor,
    /// It does not fit even at the shortest context.
    TooBig,
    /// Studio could not size it, or the card's free memory is unknown.
    Unknown,
}

/// The share of free graphics memory a model may take and still "fit":
/// the rest is room for the desktop and other programs.
pub const FIT_SHARE: f64 = 0.9;

/// Whether `estimate` fits in `free_gpu_bytes` of graphics memory.
#[must_use]
pub fn fit(estimate: &KvEstimate, free_gpu_bytes: Option<u64>) -> Fit {
    let Some(free) = free_gpu_bytes else {
        return Fit::Unknown;
    };
    #[allow(clippy::cast_precision_loss)]
    let room = free as f64 * FIT_SHARE;
    #[allow(clippy::cast_precision_loss)]
    let within = |bytes: u64| bytes as f64 <= room;
    match (estimate.gpu_bytes, estimate.gpu_floor_bytes) {
        (Some(gpu), _) if within(gpu) => Fit::Fits,
        (Some(_), Some(floor)) if within(floor) => Fit::PartlyOnProcessor,
        (Some(_), _) => Fit::TooBig,
        (None, _) => Fit::Unknown,
    }
}

/// What to price in [`Client::kv_cache_estimate`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KvQuery {
    /// The repo, or a downloaded model's folder.
    pub repo_id: String,
    /// The quant, such as `Q4_K_M`.
    pub quant: String,
    /// The context length; the model's own when absent.
    pub n_ctx: Option<u64>,
    /// The KV cache type, such as `q8_0`.
    pub cache_type_kv: Option<String>,
    /// Parallel reply slots; the server's own when absent.
    pub n_parallel: Option<u32>,
    /// Leave the image projector out.
    pub disable_vision: bool,
}

/// `GET /api/models/config/{model}`: a model's type and context.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ModelConfig {
    /// Reads images.
    pub is_vision: bool,
    /// An embedding model.
    pub is_embedding: bool,
    /// A decision model.
    pub is_decision: bool,
    /// Speech.
    pub is_audio: bool,
    /// The context length.
    pub max_position_embeddings: Option<u64>,
    /// The size of its weights.
    pub model_size_bytes: Option<u64>,
}

/// `GET /api/models/check-vision/{model}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct VisionCheck {
    /// The model.
    pub model_name: String,
    /// Reads images.
    pub is_vision: bool,
}

/// `GET /api/models/check-embedding/{model}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct EmbeddingCheck {
    /// The model.
    pub model_name: String,
    /// An embedding model.
    pub is_embedding: bool,
}

/// `POST /api/models/remote-code-scan`: what Studio found in a model's own
/// code before trusting it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct CodeScan {
    /// The model ships code of its own.
    pub has_remote_code: bool,
    /// Studio blocked it outright.
    pub security_blocked: bool,
    /// The user may approve it.
    pub approvable: bool,
    /// What the approval must name.
    pub fingerprint: Option<String>,
    /// `malware_blocked` and others.
    pub error_kind: Option<String>,
}

/// `GET /api/models/export-size`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ExportSize {
    /// The model.
    pub model: String,
    /// Its size in 16 bits.
    #[serde(default)]
    pub fp16_bytes: Option<u64>,
    /// Its parameters.
    #[serde(default)]
    pub total_params: Option<u64>,
    /// Where the size came from, `unavailable` when unknown.
    #[serde(default)]
    pub source: String,
}

/// `GET /api/picker/chat-template/{model}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ChatTemplate {
    /// The model.
    pub model_name: String,
    /// Its template.
    #[serde(default)]
    pub chat_template: Option<String>,
    /// It thinks before answering.
    #[serde(default)]
    pub supports_reasoning: Option<bool>,
}

/// `POST /api/picker/validate-chat-template`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TemplateCheck {
    /// Studio takes it.
    pub valid: bool,
    /// Why not.
    #[serde(default)]
    pub error: Option<String>,
}

/// What to delete with [`Client::models_delete_finetuned`]: Studio wants
/// the real path here, which the user picks from Studio's own lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeleteFinetuned {
    /// Its folder.
    pub model_path: String,
    /// `training` or `export`.
    pub source: String,
    /// The export's type.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub export_type: Option<String>,
    /// One exported quant only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gguf_variant: Option<String>,
}

fn named(value: &str) -> Result<(), BuildRefused> {
    if value.trim().is_empty() {
        Err(BuildRefused::BadPart)
    } else {
        Ok(())
    }
}

impl Client {
    /// `GET /api/models/kv-cache-estimate`: the fit check, for a downloaded
    /// GGUF quant; read with [`fit`].
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key, and
    /// [`BuildRefused::BadPart`] for an empty repo or quant.
    pub fn kv_cache_estimate(&self, key: &ApiKey, ask: &KvQuery) -> Result<Request, BuildRefused> {
        let query = Query::new()
            .text("repo_id", &ask.repo_id)
            .text("quant", &ask.quant)
            .num("n_ctx", ask.n_ctx)
            .opt("cache_type_kv", ask.cache_type_kv.as_deref())
            .num("n_parallel", ask.n_parallel)
            .flag("disable_vision", ask.disable_vision);
        self.read_at(Route::ModelsKvCacheEstimate, key, &[], query)
    }

    /// `GET /api/models/config/{model}`.
    ///
    /// # Errors
    ///
    /// As [`Client::kv_cache_estimate`].
    pub fn model_config(
        &self,
        key: &ApiKey,
        model: &str,
        as_decision: bool,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().flag("as_decision", as_decision);
        self.read_at(Route::ModelsConfig, key, &[("model", model)], query)
    }

    /// `GET /api/models/check-vision/{model}`.
    ///
    /// # Errors
    ///
    /// As [`Client::kv_cache_estimate`].
    pub fn model_check_vision(&self, key: &ApiKey, model: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ModelsCheckVision,
            key,
            &[("model", model)],
            Query::new(),
        )
    }

    /// `GET /api/models/check-embedding/{model}`.
    ///
    /// # Errors
    ///
    /// As [`Client::kv_cache_estimate`].
    pub fn model_check_embedding(
        &self,
        key: &ApiKey,
        model: &str,
    ) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::ModelsCheckEmbedding,
            key,
            &[("model", model)],
            Query::new(),
        )
    }

    /// `POST /api/models/remote-code-scan`: before loading a repo that
    /// ships its own code.
    ///
    /// # Errors
    ///
    /// As [`Client::kv_cache_estimate`].
    pub fn model_code_scan(&self, key: &ApiKey, model: &str) -> Result<Request, BuildRefused> {
        named(model)?;
        let body = serde_json::json!({ "model_name": model });
        self.send_json(Route::ModelsRemoteCodeScan, key, &[], &body)
    }

    /// `POST /api/models/discard-remote-code`: drop a repo that only the
    /// code scan downloaded.
    ///
    /// # Errors
    ///
    /// As [`Client::kv_cache_estimate`].
    pub fn model_discard_code(&self, key: &ApiKey, model: &str) -> Result<Request, BuildRefused> {
        named(model)?;
        let body = serde_json::json!({ "model_name": model });
        self.send_json(Route::ModelsDiscardRemoteCode, key, &[], &body)
    }

    /// `GET /api/models/export-size`: a model's 16-bit size.
    ///
    /// # Errors
    ///
    /// As [`Client::kv_cache_estimate`].
    pub fn model_export_size(&self, key: &ApiKey, model: &str) -> Result<Request, BuildRefused> {
        let query = Query::new().text("model", model);
        self.read_at(Route::ModelsExportSize, key, &[], query)
    }

    /// `GET /api/models/list`: suggested and loaded models.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key.
    pub fn models_list(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ModelsList, key, &[], Query::new())
    }

    /// `GET /api/models/local`, read as [`crate::hub::LocalModels`].
    ///
    /// # Errors
    ///
    /// As [`Client::models_list`].
    pub fn models_local(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ModelsLocal, key, &[], Query::new())
    }

    /// `GET /api/models/cached-gguf`, read as [`crate::hub::Cached`].
    ///
    /// # Errors
    ///
    /// As [`Client::models_list`].
    pub fn models_cached_gguf(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ModelsCachedGguf, key, &[], Query::new())
    }

    /// `GET /api/models/cached-models`, read as [`crate::hub::Cached`].
    ///
    /// # Errors
    ///
    /// As [`Client::models_list`].
    pub fn models_cached_models(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ModelsCachedModels, key, &[], Query::new())
    }

    /// `GET /api/models/cached-model-path`: the real folder of a download.
    ///
    /// # Errors
    ///
    /// As [`Client::kv_cache_estimate`].
    pub fn models_cached_path(
        &self,
        key: &ApiKey,
        repo: &str,
        quant: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().text("repo_id", repo).opt("variant", quant);
        self.read_at(Route::ModelsCachedPath, key, &[], query)
    }

    /// `GET /api/models/gguf-variants`, read as [`crate::hub::Quants`]
    /// with the model's context length.
    ///
    /// # Errors
    ///
    /// As [`Client::kv_cache_estimate`].
    pub fn models_gguf_variants(&self, key: &ApiKey, repo: &str) -> Result<Request, BuildRefused> {
        let query = Query::new().text("repo_id", repo);
        self.read_at(Route::ModelsGgufVariants, key, &[], query)
    }

    /// `GET /api/models/gguf-download-progress`, read as
    /// [`crate::hub::DownloadProgress`].
    ///
    /// # Errors
    ///
    /// As [`Client::kv_cache_estimate`].
    pub fn models_gguf_progress(
        &self,
        key: &ApiKey,
        repo: &str,
        quant: &str,
        expected: u64,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new()
            .text("repo_id", repo)
            .text("variant", quant)
            .num("expected_bytes", Some(expected));
        self.read_at(Route::ModelsGgufProgress, key, &[], query)
    }

    /// `GET /api/models/download-progress`, read as
    /// [`crate::hub::DownloadProgress`].
    ///
    /// # Errors
    ///
    /// As [`Client::kv_cache_estimate`].
    pub fn models_download_progress(
        &self,
        key: &ApiKey,
        repo: &str,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().text("repo_id", repo);
        self.read_at(Route::ModelsDownloadProgress, key, &[], query)
    }

    /// `DELETE /api/models/delete-cached`, the older delete.
    ///
    /// # Errors
    ///
    /// As [`Client::kv_cache_estimate`].
    pub fn models_delete_cached(
        &self,
        key: &ApiKey,
        target: &CachedTarget,
    ) -> Result<Request, BuildRefused> {
        named(&target.repo_id)?;
        self.send_json(Route::ModelsDeleteCached, key, &[], target)
    }

    /// `POST /api/models/reveal-cached-model`: opens the file manager on
    /// the computer Studio runs on.
    ///
    /// # Errors
    ///
    /// As [`Client::kv_cache_estimate`].
    pub fn models_reveal_cached(
        &self,
        key: &ApiKey,
        target: &CachedTarget,
    ) -> Result<Request, BuildRefused> {
        named(&target.repo_id)?;
        self.send_json(Route::ModelsRevealCached, key, &[], target)
    }

    /// `DELETE /api/models/delete-finetuned`: Studio answers 409 while
    /// training runs.
    ///
    /// # Errors
    ///
    /// As [`Client::kv_cache_estimate`].
    pub fn models_delete_finetuned(
        &self,
        key: &ApiKey,
        target: &DeleteFinetuned,
    ) -> Result<Request, BuildRefused> {
        named(&target.model_path)?;
        named(&target.source)?;
        self.send_json(Route::ModelsDeleteFinetuned, key, &[], target)
    }

    /// `GET /api/models/loras`: trained adapters and exports, with their
    /// real folders.
    ///
    /// # Errors
    ///
    /// As [`Client::models_list`].
    pub fn models_loras(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ModelsLoras, key, &[], Query::new())
    }

    /// `GET /api/models/loras/{lora}/base-model`: `lora` is the adapter's
    /// folder from [`Client::models_loras`].
    ///
    /// # Errors
    ///
    /// As [`Client::kv_cache_estimate`].
    pub fn models_lora_base(&self, key: &ApiKey, lora: &str) -> Result<Request, BuildRefused> {
        self.read_at(Route::ModelsLoraBase, key, &[("lora", lora)], Query::new())
    }

    /// `GET /api/models/checkpoints`: training runs and their checkpoints.
    ///
    /// # Errors
    ///
    /// As [`Client::models_list`].
    pub fn models_checkpoints(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ModelsCheckpoints, key, &[], Query::new())
    }

    /// `GET /api/models/browse-folders`: the sub-folders of `path` on
    /// Studio's computer, or of its home folder.
    ///
    /// # Errors
    ///
    /// As [`Client::models_list`].
    pub fn models_browse_folders(
        &self,
        key: &ApiKey,
        path: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().opt("path", path);
        self.read_at(Route::ModelsBrowseFolders, key, &[], query)
    }

    /// `GET /api/models/recommended-folders`.
    ///
    /// # Errors
    ///
    /// As [`Client::models_list`].
    pub fn models_recommended_folders(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ModelsRecommendedFolders, key, &[], Query::new())
    }

    /// `GET /api/models/scan-folders`, the older form.
    ///
    /// # Errors
    ///
    /// As [`Client::models_list`].
    pub fn models_scan_folders(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::ModelsScanFolders, key, &[], Query::new())
    }

    /// `POST /api/models/scan-folders`, the older form.
    ///
    /// # Errors
    ///
    /// As [`Client::kv_cache_estimate`].
    pub fn models_scan_folder_add(
        &self,
        key: &ApiKey,
        folder: &AddScanFolder,
    ) -> Result<Request, BuildRefused> {
        named(&folder.path)?;
        self.send_json(Route::ModelsScanFolderAdd, key, &[], folder)
    }

    /// `DELETE /api/models/scan-folders/{folder_id}`, the older form.
    ///
    /// # Errors
    ///
    /// As [`Client::models_list`].
    pub fn models_scan_folder_remove(
        &self,
        key: &ApiKey,
        id: u64,
    ) -> Result<Request, BuildRefused> {
        let id = id.to_string();
        self.read_at(
            Route::ModelsScanFolderRemove,
            key,
            &[("folder_id", &id)],
            Query::new(),
        )
    }

    /// `GET /api/picker/chat-template/{model}`.
    ///
    /// # Errors
    ///
    /// As [`Client::kv_cache_estimate`].
    pub fn chat_template(
        &self,
        key: &ApiKey,
        model: &str,
        quant: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().opt("gguf_variant", quant);
        self.read_at(Route::ChatTemplate, key, &[("model", model)], query)
    }

    /// `POST /api/picker/validate-chat-template`.
    ///
    /// # Errors
    ///
    /// As [`Client::models_list`].
    pub fn chat_template_check(
        &self,
        key: &ApiKey,
        template: &str,
    ) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "template": template });
        self.send_json(Route::ChatTemplateValidate, key, &[], &body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;

    #[test]
    fn the_fit_check_compares_with_free_graphics_memory() {
        let estimate = KvEstimate {
            gpu_bytes: Some(5 * GB),
            gpu_floor_bytes: Some(2 * GB),
            ..KvEstimate::default()
        };
        assert_eq!(fit(&estimate, Some(7 * GB)), Fit::Fits);
        assert_eq!(fit(&estimate, Some(4 * GB)), Fit::PartlyOnProcessor);
        assert_eq!(fit(&estimate, Some(GB)), Fit::TooBig);
        assert_eq!(fit(&estimate, None), Fit::Unknown);
        assert_eq!(fit(&KvEstimate::default(), Some(8 * GB)), Fit::Unknown);
    }
}
