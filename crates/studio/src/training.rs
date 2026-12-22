//! Training runs beyond start, watch and stop: the checks before a start,
//! past runs with their metrics, resume, rename and delete, and a run's
//! preview link.
//!
//! Every route here goes with the engine key, except the preview link's,
//! which take the run's own preview key ([`PreviewKey`]) and never the API
//! key. A key gets `ref:` handles for folders; they die when Studio
//! restarts, so keep run ids, never handles.
//!
//! Resume has no route of its own: [`Client::train_resume`] starts the run
//! again from its saved settings with `resume_from_checkpoint` set to its
//! folder, as Studio's own window does. Studio refuses it for a decision
//! model, a run that cannot go on, or one whose model or dataset changed.
//!
//! Some calls change what Studio has in memory ([`changes_loaded_models`]):
//! a start unloads the chat and decision models when they do not fit beside
//! it, an export loads a checkpoint, a preview chat loads the run's model.
//! The desk sends those only when the decision model's lock allows. Nothing
//! here places, changes or cancels an order.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{ChatRequest, GpuDevice, TrainingRunSummary, TrainingStartRequest, TrainingType};
use crate::client::{
    BuildRefused, Client, Query, Request, Route, is_request_id, json_body, without_tools,
};
use crate::hub::HfToken;
use crate::key::ApiKey;

/// The key of a run's preview link (`preview_sig` in a run's summary): a
/// secret that lets anyone who holds it chat with the run's model. It never
/// prints and is overwritten when dropped.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct PreviewKey(String);

impl PreviewKey {
    /// Takes a key; `None` for an empty one or one a header cannot hold.
    #[must_use]
    pub fn new(text: String) -> Option<Self> {
        let key = Self(text);
        let ok =
            !key.0.is_empty() && key.0.len() <= 512 && key.0.bytes().all(|b| b.is_ascii_graphic());
        ok.then_some(key)
    }

    fn usable(&self) -> bool {
        !self.0.is_empty() && self.0.len() <= 512 && self.0.bytes().all(|b| b.is_ascii_graphic())
    }
}

impl std::fmt::Debug for PreviewKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PreviewKey(hidden)")
    }
}

impl Drop for PreviewKey {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        bytes.fill(0);
        std::hint::black_box(&bytes);
    }
}

/// Whether a call changes which models Studio holds in memory, so the desk
/// sends it only when the decision model may be disturbed.
#[must_use]
pub const fn changes_loaded_models(route: Route) -> bool {
    matches!(
        route,
        Route::TrainStart
            | Route::FineTuningCreate
            | Route::ExportLoad
            | Route::ExportRun
            | Route::ExportMerged
            | Route::ExportBase
            | Route::ExportGguf
            | Route::ExportLora
            | Route::PreviewChat
            | Route::PreviewCheckpointChat
            | Route::DatasetAiAssist
            | Route::DatasetsAiAssistOld
    )
}

/// `GET /api/train/offload`: the layers kept in system memory, from the
/// last step logged.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Offload {
    /// Whether the run offloads at all.
    pub active: bool,
    /// The rest of Studio's reading (layers on each side, copy and stall
    /// times, memory), as sent.
    #[serde(flatten)]
    pub reading: BTreeMap<String, Value>,
}

/// `GET /api/train/drafter-capability`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DrafterCapability {
    /// The model asked about.
    pub model_name: String,
    /// It ships its own multi-token head.
    #[serde(default)]
    pub has_native_mtp: bool,
    /// `mtp`, `eagle3` or none.
    #[serde(default)]
    pub strategy: Option<String>,
    /// A drafter can be trained.
    #[serde(default)]
    pub supported: bool,
    /// Why not.
    #[serde(default)]
    pub reason: Option<String>,
    /// vLLM can serve it.
    #[serde(default)]
    pub vllm: bool,
    /// llama.cpp can serve it.
    #[serde(default)]
    pub llama_cpp: bool,
    /// `dspark` may be asked for by name.
    #[serde(default)]
    pub dspark: bool,
    /// Studio could not tell.
    #[serde(default)]
    pub inconclusive: bool,
}

/// A card in a parallel plan.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PlanGpu {
    /// Its index.
    pub index: u32,
    /// Its name.
    pub name: String,
    /// Its memory, GB.
    pub total_gb: f64,
    /// Free memory, GB.
    pub free_gb: f64,
}

/// One way to lay a run out over the cards.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ParallelMode {
    /// `auto`, `single`, `layer_split`, `ddp`, `fsdp2` and others.
    pub mode: String,
    /// Whether it can be used here.
    pub available: bool,
    /// Why not.
    #[serde(default)]
    pub reason: Option<String>,
    /// The cards it needs.
    #[serde(default)]
    pub min_gpus: u32,
}

/// `GET /api/train/parallel/capabilities`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ParallelCapabilities {
    /// `cuda`, `rocm`, `xpu`, `mps` or `cpu`.
    #[serde(default)]
    pub device: Option<String>,
    /// Whether training in several processes works here (never on
    /// Windows).
    #[serde(default)]
    pub multi_process: bool,
    /// Why not.
    #[serde(default)]
    pub multi_process_reason: Option<String>,
    /// The cards.
    #[serde(default)]
    pub gpus: Vec<PlanGpu>,
    /// The modes.
    #[serde(default)]
    pub modes: Vec<ParallelMode>,
}

/// `POST /api/train/parallel/plan`: a setup to size, nothing started.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PlanRequest {
    /// The base model.
    pub model_name: String,
    /// How it would be trained.
    pub training_type: TrainingType,
    /// 4-bit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_in_4bit: Option<bool>,
    /// Batch size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_size: Option<u32>,
    /// Sequence length.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_seq_length: Option<u32>,
    /// LoRA rank.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lora_r: Option<u32>,
    /// The layout to plan; Studio picks when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parallel_mode: Option<String>,
    /// An embedding model.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub is_embedding: bool,
    /// A decision model.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub is_decision: bool,
}

/// A refused mode in a plan: Studio answers it in a 200.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PlanError {
    /// Its code.
    pub code: String,
    /// The mode refused.
    #[serde(default)]
    pub mode: Option<String>,
    /// Why.
    pub message: String,
    /// A mode that would work.
    #[serde(default)]
    pub alternative: Option<String>,
}

/// The memory a plan needs.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PlanEstimate {
    /// GB in all, when Studio could size the model.
    #[serde(default)]
    pub required_gb: Option<f64>,
}

/// The answer to [`PlanRequest`].
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ParallelPlan {
    /// The layout Studio would use.
    pub mode: String,
    /// Processes.
    #[serde(default)]
    pub world_size: u32,
    /// Why that layout.
    #[serde(default)]
    pub reason: Option<String>,
    /// The memory it needs.
    #[serde(default)]
    pub estimate: Option<PlanEstimate>,
    /// Warnings, such as the run not fitting the card.
    #[serde(default)]
    pub warnings: Vec<String>,
    /// Notes.
    #[serde(default)]
    pub notes: Vec<String>,
    /// Every mode, with whether it can be used.
    #[serde(default)]
    pub modes: Vec<ParallelMode>,
    /// The mode asked for was refused.
    #[serde(default)]
    pub error: Option<PlanError>,
}

/// `GET /api/train/hardware/visible`: every card Studio can see.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct VisibleHardware {
    /// Whether any could be read.
    pub available: bool,
    /// The cards.
    #[serde(default)]
    pub devices: Vec<GpuDevice>,
    /// `physical`, `relative` or `unresolved`.
    #[serde(default)]
    pub index_kind: Option<String>,
}

/// `POST /api/train/token-preview`: how a few rows, or a text, would be
/// tokenised and masked. Only the tokenizer is read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TokenPreviewRequest {
    /// The base model.
    pub model_name: String,
    /// A dataset: a stored path or a Hub id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dataset_name: Option<String>,
    /// Or a text, up to 200,000 characters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// The dataset's format.
    pub format_type: String,
    /// Rows to show, 1 to 8.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub num_samples: Option<u32>,
    /// Sequence length.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_seq_length: Option<u32>,
}

/// One token: its id, its text and whether it is trained.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Token(pub i64, pub String, pub bool);

/// One row of a token preview.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TokenSample {
    /// The tokens shown.
    #[serde(default)]
    pub tokens: Vec<Token>,
    /// Tokens in the row.
    #[serde(default)]
    pub num_tokens: u64,
    /// Tokens trained on.
    #[serde(default)]
    pub num_trained: u64,
    /// Tokens not shown.
    #[serde(default)]
    pub num_hidden: u64,
    /// The row's text.
    #[serde(default)]
    pub text: Option<String>,
    /// Its length before it was cut to the sequence length.
    #[serde(default)]
    pub truncated_from: Option<u64>,
}

/// The answer to [`TokenPreviewRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TokenPreview {
    /// The rows.
    #[serde(default)]
    pub samples: Vec<TokenSample>,
    /// The format Studio settled on.
    #[serde(default)]
    pub final_format: Option<String>,
}

/// `POST /api/train/reset`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ResetAnswer {
    /// `ok`, or `superseded` when another run took its place.
    pub status: String,
}

/// A run's saved metrics, in pairs of steps and values.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct RunMetrics {
    /// Every step logged.
    pub step_history: Vec<i64>,
    /// Losses.
    pub loss_history: Vec<f64>,
    /// Their steps.
    pub loss_step_history: Vec<i64>,
    /// Learning rates.
    pub lr_history: Vec<f64>,
    /// Gradient norms.
    pub grad_norm_history: Vec<f64>,
    /// Evaluation losses.
    pub eval_loss_history: Vec<f64>,
    /// Their steps.
    pub eval_step_history: Vec<i64>,
    /// The last epoch.
    pub final_epoch: Option<f64>,
    /// Tokens seen.
    pub final_num_tokens: Option<u64>,
    /// GRPO and preference runs: one reading a step.
    pub rl_history: Vec<BTreeMap<String, Value>>,
}

impl RunMetrics {
    /// The losses with their steps.
    #[must_use]
    pub fn losses(&self) -> Vec<(i64, f64)> {
        let steps = if self.loss_step_history.len() == self.loss_history.len() {
            &self.loss_step_history
        } else {
            &self.step_history
        };
        steps
            .iter()
            .copied()
            .zip(self.loss_history.iter().copied())
            .collect()
    }
}

/// `GET /api/train/runs/{run_id}`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TrainingRunDetail {
    /// The run.
    pub run: TrainingRunSummary,
    /// Its settings as Studio saved them, folders as `ref:` handles.
    #[serde(default)]
    pub config: Value,
    /// Its metrics, kept on disk.
    #[serde(default)]
    pub metrics: RunMetrics,
}

/// `DELETE /api/train/runs/{run_id}`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RunDeleted {
    /// `deleted`.
    pub status: String,
    /// What Studio says.
    pub message: String,
    /// The files went too.
    #[serde(default)]
    pub artifacts_deleted: bool,
    /// Why they were kept: `shared_output_dir` (a resumed run uses them)
    /// or `purge_failed`.
    #[serde(default)]
    pub artifacts_kept_reason: Option<String>,
}

#[derive(Serialize)]
struct Rename<'a> {
    display_name: Option<&'a str>,
}

#[derive(Serialize)]
struct Reset<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_job_id: Option<&'a str>,
}

/// The JSON of `body` with a Hugging Face token added as `hf_token`, for
/// the routes that read it from the body.
pub(crate) fn with_body_token<T: Serialize>(body: &T, token: Option<&HfToken>) -> Value {
    let mut json = serde_json::to_value(body).unwrap_or_default();
    if let (Some(token), Some(fields)) = (token, json.as_object_mut()) {
        fields.insert(
            "hf_token".to_owned(),
            Value::String(token.text().to_owned()),
        );
    }
    json
}

fn checked_id(id: &str) -> Result<(), BuildRefused> {
    if is_request_id(id) {
        Ok(())
    } else {
        Err(BuildRefused::BadRequestId)
    }
}

impl Client {
    /// `POST /api/train/start` with a Hugging Face token in the body, for a
    /// gated model or dataset: Studio never lends its own token to a key.
    ///
    /// # Errors
    ///
    /// As [`Client::train_start`].
    pub fn train_start_with_token(
        &self,
        key: &ApiKey,
        start: &TrainingStartRequest,
        token: &HfToken,
    ) -> Result<Request, BuildRefused> {
        checked_id(&start.start_request_id)?;
        if let Some(why) = start.refusal() {
            return Err(BuildRefused::BadTraining(why));
        }
        self.call(
            Route::TrainStart,
            Some(key),
            &[],
            Query::new(),
            json_body(&with_body_token(start, Some(token))),
        )
    }

    /// `POST /api/train/start` to go on from a past run: its saved settings
    /// with `resume_from_checkpoint` set to its folder and a new start
    /// request id. The resumed run gets a new job id.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key,
    /// [`BuildRefused::BadRequestId`] for an id Studio would refuse, and
    /// [`BuildRefused::BadTraining`] for a run Studio says cannot be
    /// resumed, a decision model or one with no folder.
    pub fn train_resume(
        &self,
        key: &ApiKey,
        detail: &TrainingRunDetail,
        start_request_id: &str,
        token: Option<&HfToken>,
    ) -> Result<Request, BuildRefused> {
        checked_id(start_request_id)?;
        if !detail.run.can_resume {
            return Err(BuildRefused::BadTraining(
                "Studio says this run cannot be resumed",
            ));
        }
        let folder = detail
            .run
            .output_dir
            .as_deref()
            .filter(|d| !d.is_empty())
            .ok_or(BuildRefused::BadTraining(
                "the run has no folder to go on from",
            ))?;
        let mut config = match &detail.config {
            Value::Object(fields) => fields.clone(),
            _ => return Err(BuildRefused::BadTraining("the run's settings are missing")),
        };
        if config.get("is_decision").and_then(Value::as_bool) == Some(true) {
            return Err(BuildRefused::BadTraining(
                "a decision model is never resumed",
            ));
        }
        for secret in ["hf_token", "wandb_token"] {
            config.remove(secret);
        }
        config.insert(
            "resume_from_checkpoint".to_owned(),
            Value::String(folder.to_owned()),
        );
        config.insert(
            "start_request_id".to_owned(),
            Value::String(start_request_id.to_owned()),
        );
        if let Some(token) = token {
            config.insert(
                "hf_token".to_owned(),
                Value::String(token.text().to_owned()),
            );
        }
        self.call(
            Route::TrainStart,
            Some(key),
            &[],
            Query::new(),
            json_body(&Value::Object(config)),
        )
    }

    /// `GET /api/train/offload`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key.
    pub fn train_offload(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::TrainOffload, key, &[], Query::new())
    }

    /// `GET /api/train/drafter-capability` for a model. Studio may fetch
    /// the model's config to answer.
    ///
    /// # Errors
    ///
    /// As [`Client::train_offload`], and [`BuildRefused::BadPart`] for an
    /// empty name.
    pub fn train_drafter_capability(
        &self,
        key: &ApiKey,
        model: &str,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().text("model_name", model);
        self.read_at(Route::TrainDrafterCapability, key, &[], query)
    }

    /// `GET /api/train/parallel/capabilities`.
    ///
    /// # Errors
    ///
    /// As [`Client::train_offload`].
    pub fn train_parallel_capabilities(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::TrainParallelCapabilities, key, &[], Query::new())
    }

    /// `POST /api/train/parallel/plan`. A refused mode is answered in
    /// [`ParallelPlan::error`] with HTTP 200.
    ///
    /// # Errors
    ///
    /// As [`Client::train_drafter_capability`].
    pub fn train_parallel_plan(
        &self,
        key: &ApiKey,
        plan: &PlanRequest,
    ) -> Result<Request, BuildRefused> {
        if plan.model_name.trim().is_empty() {
            return Err(BuildRefused::BadPart);
        }
        self.send_json(Route::TrainParallelPlan, key, &[], plan)
    }

    /// `GET /api/train/hardware/visible`.
    ///
    /// # Errors
    ///
    /// As [`Client::train_offload`].
    pub fn train_hardware_visible(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::TrainHardwareVisible, key, &[], Query::new())
    }

    /// `POST /api/train/token-preview`: needs a dataset or a text. Studio
    /// answers 422 when the tokenizer cannot be read.
    ///
    /// # Errors
    ///
    /// As [`Client::train_offload`], and [`BuildRefused::BadPart`] with
    /// neither a dataset nor a text, or a sample count outside 1 to 8.
    pub fn train_token_preview(
        &self,
        key: &ApiKey,
        preview: &TokenPreviewRequest,
    ) -> Result<Request, BuildRefused> {
        let has_source = preview.text.is_some()
            || preview
                .dataset_name
                .as_deref()
                .is_some_and(|d| !d.is_empty());
        let samples_ok = preview.num_samples.is_none_or(|n| (1..=8).contains(&n));
        if preview.model_name.trim().is_empty() || !has_source || !samples_ok {
            return Err(BuildRefused::BadPart);
        }
        self.send_json(Route::TrainTokenPreview, key, &[], preview)
    }

    /// `POST /api/train/start-requests/{id}/cancel`: 409 when the start no
    /// longer owns the current job, 429 when too many cancels wait.
    ///
    /// # Errors
    ///
    /// As [`Client::train_start_request`].
    pub fn train_start_cancel(&self, key: &ApiKey, id: &str) -> Result<Request, BuildRefused> {
        checked_id(id)?;
        self.call(
            Route::TrainStartCancel,
            Some(key),
            &[("id", id)],
            Query::new(),
            None,
        )
    }

    /// `POST /api/train/reset`: forget a finished run's state in memory
    /// (its saved history stays). 409 while it runs.
    ///
    /// # Errors
    ///
    /// As [`Client::train_metrics`].
    pub fn train_reset(&self, key: &ApiKey, job_id: Option<&str>) -> Result<Request, BuildRefused> {
        if let Some(id) = job_id {
            checked_id(id)?;
        }
        self.send_json(
            Route::TrainReset,
            key,
            &[],
            &Reset {
                expected_job_id: job_id,
            },
        )
    }

    /// `GET /api/train/runs/{run_id}`: an early 404 after a start means the
    /// run is not saved yet.
    ///
    /// # Errors
    ///
    /// As [`Client::train_start_request`].
    pub fn train_run(&self, key: &ApiKey, run_id: &str) -> Result<Request, BuildRefused> {
        checked_id(run_id)?;
        self.read_at(Route::TrainRun, key, &[("run_id", run_id)], Query::new())
    }

    /// `PATCH /api/train/runs/{run_id}`: a name up to 120 characters, or
    /// `None` to clear it.
    ///
    /// # Errors
    ///
    /// As [`Client::train_run`], and [`BuildRefused::BadPart`] for a longer
    /// name.
    pub fn train_run_rename(
        &self,
        key: &ApiKey,
        run_id: &str,
        name: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        checked_id(run_id)?;
        if name.is_some_and(|n| n.chars().count() > 120) {
            return Err(BuildRefused::BadPart);
        }
        self.send_json(
            Route::TrainRunRename,
            key,
            &[("run_id", run_id)],
            &Rename { display_name: name },
        )
    }

    /// `DELETE /api/train/runs/{run_id}`, with its files when `files` is
    /// set. 409 while it runs.
    ///
    /// # Errors
    ///
    /// As [`Client::train_run`].
    pub fn train_run_delete(
        &self,
        key: &ApiKey,
        run_id: &str,
        files: bool,
    ) -> Result<Request, BuildRefused> {
        checked_id(run_id)?;
        let query = Query::new().flag("delete_artifacts", files);
        self.read_at(Route::TrainRunDelete, key, &[("run_id", run_id)], query)
    }

    fn preview(
        &self,
        route: Route,
        params: &[(&str, &str)],
        preview_key: Option<&PreviewKey>,
        body: Option<(Vec<u8>, String)>,
    ) -> Result<Request, BuildRefused> {
        let mut request = self.call(route, None, params, Query::new(), body)?;
        if let Some(preview_key) = preview_key {
            if !preview_key.usable() {
                return Err(BuildRefused::BadPart);
            }
            request
                .headers
                .push(("Authorization", format!("Bearer {}", preview_key.0)));
        }
        Ok(request)
    }

    /// `GET /p/_assets/{path}`: the preview page's logo and fonts. No key.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::BadPart`] for a path Studio would refuse.
    pub fn preview_asset(&self, path: &str) -> Result<Request, BuildRefused> {
        Ok(self
            .preview(Route::PreviewAsset, &[("path", path)], None, None)?
            .accepting("*/*"))
    }

    /// `GET /p/{run}` or `/p/{run}/{checkpoint}`: the preview page, with
    /// the preview key in the `Authorization` header, never in the address.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::BadPart`] for a name Studio would refuse.
    pub fn preview_page(
        &self,
        run: &str,
        checkpoint: Option<&str>,
        preview_key: &PreviewKey,
    ) -> Result<Request, BuildRefused> {
        let request = match checkpoint {
            None => self.preview(Route::PreviewPage, &[("run", run)], Some(preview_key), None)?,
            Some(c) => self.preview(
                Route::PreviewCheckpointPage,
                &[("run", run), ("checkpoint", c)],
                Some(preview_key),
                None,
            )?,
        };
        Ok(request.accepting("text/html"))
    }

    /// `GET /p/{run}/v1/models` or the checkpoint's: the one model served.
    ///
    /// # Errors
    ///
    /// As [`Client::preview_page`].
    pub fn preview_models(
        &self,
        run: &str,
        checkpoint: Option<&str>,
        preview_key: &PreviewKey,
    ) -> Result<Request, BuildRefused> {
        match checkpoint {
            None => self.preview(
                Route::PreviewModels,
                &[("run", run)],
                Some(preview_key),
                None,
            ),
            Some(c) => self.preview(
                Route::PreviewCheckpointModels,
                &[("run", run), ("checkpoint", c)],
                Some(preview_key),
                None,
            ),
        }
    }

    /// `POST /p/{run}/v1/chat/completions` or the checkpoint's: chat with a
    /// run's model through its preview link. Studio loads that model first
    /// (one at a time), caps the answer at 1,024 tokens and turns every
    /// tool off; the body carries `"enable_tools": false` as well.
    ///
    /// # Errors
    ///
    /// As [`Client::preview_page`].
    pub fn preview_chat(
        &self,
        run: &str,
        checkpoint: Option<&str>,
        preview_key: &PreviewKey,
        chat: &ChatRequest,
    ) -> Result<Request, BuildRefused> {
        let body = json_body(&without_tools(chat));
        let request = match checkpoint {
            None => self.preview(Route::PreviewChat, &[("run", run)], Some(preview_key), body)?,
            Some(c) => self.preview(
                Route::PreviewCheckpointChat,
                &[("run", run), ("checkpoint", c)],
                Some(preview_key),
                body,
            )?,
        };
        Ok(if chat.stream {
            request.accepting("text/event-stream")
        } else {
            request
        })
    }
}
