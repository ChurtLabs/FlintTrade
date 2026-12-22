//! Data recipes: Studio's dataset generator (`/api/data-recipe`). A recipe
//! names columns, seed data and the models that fill them in; a run makes a
//! preview or a full dataset, which training then reads.
//!
//! FlintTrade's first use is turning the trade journal into labelled rows.
//! Studio runs one recipe job at a time and remembers only the latest until
//! it restarts, so the desk reads [`Client::recipe_job_current`] before
//! starting another. A recipe that names a local model needs that model
//! already loaded in Studio; a run never loads one.
//!
//! Two things a key may not ask for, which the client refuses before
//! sending ([`recipe_refusal`]): a local (`stdio`) MCP server, which Studio
//! would run as a command on its computer, and a provider key read from
//! Studio's own environment (`api_key_env` and the like). Recipes carry
//! their provider keys in the body, so a request's `Debug` shows only its
//! size. Every route goes with the user's full key.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::client::{BuildRefused, Client, Query, Request, Route, json_body};
use crate::hub::HfToken;
use crate::key::ApiKey;
use crate::training::with_body_token;
use crate::wire::{Form, base64, safe_id};

/// The largest seed file Studio takes as base64 (100 MB).
pub const SEED_UPLOAD_LIMIT_BYTES: usize = 100 * 1024 * 1024;

/// The largest document a recipe takes (500 MB).
pub const DOCUMENT_UPLOAD_LIMIT_BYTES: usize = 500 * 1024 * 1024;

/// The document types a recipe takes as seed text.
pub const DOCUMENT_EXTENSIONS: [&str; 41] = [
    ".pdf",
    ".docx",
    ".txt",
    ".md",
    ".markdown",
    ".html",
    ".htm",
    ".xhtml",
    ".xht",
    ".doc",
    ".docm",
    ".dotx",
    ".dotm",
    ".odt",
    ".ott",
    ".rtf",
    ".epub",
    ".mobi",
    ".fb2",
    ".xlsx",
    ".xlsm",
    ".xltx",
    ".xltm",
    ".xls",
    ".xlt",
    ".ods",
    ".ots",
    ".pptx",
    ".pptm",
    ".potx",
    ".potm",
    ".ppsx",
    ".ppsm",
    ".ppt",
    ".pps",
    ".odp",
    ".otp",
    ".eml",
    ".msg",
    ".mht",
    ".mhtml",
];

/// A preview or a full run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExecutionType {
    /// A few rows, kept in memory.
    Preview,
    /// The whole dataset, written to disk.
    #[default]
    Full,
}

/// `run` of a recipe job.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct RecipeRun {
    /// Preview or full.
    pub execution_type: ExecutionType,
    /// Rows to make (Studio's default 1000).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<u32>,
    /// A name for the run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_name: Option<String>,
    /// Merge the batches into one file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_batches: Option<bool>,
    /// The generator's own run settings, as Studio takes them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_config: Option<Value>,
}

/// A recipe and how to run it: the body of a job and of a validation.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct RecipePayload {
    /// The recipe: `columns`, `model_configs`, `seed_config`,
    /// `mcp_providers` and the rest, as Studio's editor writes them.
    pub recipe: Value,
    /// How to run it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<RecipeRun>,
}

/// The keys under which a recipe would name an environment variable for
/// Studio to read a credential from.
const ENV_CREDENTIAL_KEYS: [&str; 3] = ["api_key_env", "token_env", "hf_token_env"];

fn names_env_credential(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(names_env_credential),
        Value::Object(fields) => fields.iter().any(|(key, item)| {
            (ENV_CREDENTIAL_KEYS.contains(&key.as_str())
                && item.as_str().is_some_and(|s| !s.trim().is_empty()))
                || names_env_credential(item)
        }),
        _ => false,
    }
}

fn has_stdio_mcp(providers: Option<&Value>) -> bool {
    providers.and_then(Value::as_array).is_some_and(|list| {
        list.iter()
            .any(|p| p.get("provider_type").and_then(Value::as_str) == Some("stdio"))
    })
}

/// Why Studio would refuse `recipe` from a key, or FlintTrade never sends
/// it; `None` when it may go.
#[must_use]
pub fn recipe_refusal(recipe: &Value) -> Option<&'static str> {
    let Some(fields) = recipe.as_object() else {
        return Some("a recipe is a JSON object");
    };
    if fields.get("columns").is_none_or(|c| {
        c.as_array().is_none_or(Vec::is_empty)
            && c.as_object().is_none_or(serde_json::Map::is_empty)
    }) {
        return Some("Recipe must include columns.");
    }
    if has_stdio_mcp(fields.get("mcp_providers")) {
        return Some("a local MCP server would run a command on Studio's computer");
    }
    if names_env_credential(recipe) {
        return Some(
            "a recipe sent with a key brings its own provider keys, not Studio's environment",
        );
    }
    None
}

/// `POST /api/data-recipe/jobs`: `{job_id}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct JobCreated {
    /// The job.
    pub job_id: String,
}

/// A job's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobState {
    /// Made, not started.
    Created,
    /// Waiting for the worker.
    Pending,
    /// Running.
    Active,
    /// Stopping.
    Cancelling,
    /// Stopped.
    Cancelled,
    /// Failed.
    Error,
    /// Done.
    Completed,
    /// Another account's job is running (`/jobs/current` only).
    Busy,
    /// Nothing running for another account (`/jobs/current` only).
    Idle,
    /// A state a newer Studio sends.
    #[serde(other)]
    Unknown,
}

impl JobState {
    /// Whether the job has ended.
    #[must_use]
    pub const fn is_over(self) -> bool {
        matches!(self, Self::Cancelled | Self::Error | Self::Completed)
    }
}

/// Counts of done and failed rows, with a rate and time left.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Progress {
    /// Done.
    pub done: Option<u64>,
    /// In all.
    pub total: Option<u64>,
    /// Per cent done.
    pub percent: Option<f64>,
    /// Seconds left.
    pub eta_sec: Option<f64>,
    /// Rows a second.
    pub rate: Option<f64>,
    /// Made well.
    pub ok: Option<u64>,
    /// Failed.
    pub failed: Option<u64>,
}

/// A batch's place.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Batch {
    /// Its index.
    pub idx: Option<u64>,
    /// Batches in all.
    pub total: Option<u64>,
}

/// A recipe job (`GET /api/data-recipe/jobs/{id}/status`, `/jobs/current`,
/// a cancel's answer). A job of another account reads as only
/// [`JobState::Busy`] or [`JobState::Idle`].
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RecipeJob {
    /// The job; absent for another account's.
    #[serde(default)]
    pub job_id: Option<String>,
    /// Its state.
    pub status: JobState,
    /// Its step: `create`, `dag`, `sampling`, `generating`, `profiling`
    /// and others.
    #[serde(default)]
    pub stage: Option<String>,
    /// The column being made.
    #[serde(default)]
    pub current_column: Option<String>,
    /// Columns done.
    #[serde(default)]
    pub completed_columns: Vec<String>,
    /// The batch.
    #[serde(default)]
    pub batch: Option<Batch>,
    /// Rows.
    #[serde(default)]
    pub progress: Option<Progress>,
    /// The current column's rows.
    #[serde(default)]
    pub column_progress: Option<Progress>,
    /// Each model's tokens and requests, by its alias in the recipe.
    #[serde(default)]
    pub model_usage: BTreeMap<String, Value>,
    /// Rows made.
    #[serde(default)]
    pub rows: Option<u64>,
    /// Columns made.
    #[serde(default)]
    pub cols: Option<u64>,
    /// Why it failed.
    #[serde(default)]
    pub error: Option<String>,
    /// A profile is ready.
    #[serde(default)]
    pub has_analysis: bool,
    /// Rows held in memory (a preview).
    #[serde(default)]
    pub dataset_rows: Option<u64>,
    /// Where a full run wrote its files: what training reads.
    #[serde(default)]
    pub artifact_path: Option<String>,
    /// Preview or full.
    #[serde(default)]
    pub execution_type: Option<ExecutionType>,
    /// Started, seconds since 1970.
    #[serde(default)]
    pub started_at: Option<f64>,
    /// Ended.
    #[serde(default)]
    pub finished_at: Option<f64>,
}

/// `GET /api/data-recipe/jobs/{id}/dataset`: a page of rows.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RecipeRows {
    /// The rows, column to value.
    pub dataset: Vec<serde_json::Map<String, Value>>,
    /// Rows in all.
    pub total: u64,
    /// The page size asked for.
    pub limit: u64,
    /// The first row's place.
    pub offset: u64,
}

/// The largest page of rows Studio sends.
pub const ROWS_PAGE_LIMIT: u32 = 500;

/// `JSONL` or zipped Parquet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DownloadFormat {
    /// One JSON object a line.
    #[default]
    Jsonl,
    /// A zip of Parquet files; only for a full run on disk.
    Parquet,
}

impl DownloadFormat {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Jsonl => "jsonl",
            Self::Parquet => "parquet",
        }
    }
}

/// `GET /api/data-recipe/jobs/{id}/download-url`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DownloadLink {
    /// A path under `/api/data-recipe` with a signed token; FlintTrade does
    /// not use it (it downloads with its key).
    pub path: String,
    /// The file's name.
    pub filename: String,
}

/// `POST /api/data-recipe/jobs/{id}/publish`, without the token, which the
/// client adds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct PublishRequest {
    /// `owner/name` of the dataset repo.
    pub repo_id: String,
    /// The dataset card's text (1 to 4000 characters).
    pub description: String,
    /// Make the repo private.
    pub private: bool,
}

/// Its answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Published {
    /// The repo's page.
    pub url: String,
    /// What Studio says.
    pub message: String,
}

/// One event of a recipe job's stream: `type` is `job.started`,
/// `job.completed`, `job.error`, `log` and others.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RecipeEvent {
    /// Its kind.
    #[serde(rename = "type", default)]
    pub kind: String,
    /// Its place, to resume after.
    #[serde(default)]
    pub seq: Option<u64>,
    /// When, seconds since 1970.
    #[serde(default)]
    pub ts: Option<f64>,
    /// A log line's text.
    #[serde(default)]
    pub message: Option<String>,
    /// The rest, as sent.
    #[serde(flatten)]
    pub rest: BTreeMap<String, Value>,
}

/// `POST /api/data-recipe/mcp/tools`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct McpToolsRequest {
    /// The MCP servers, as a recipe's `mcp_providers` names them.
    pub mcp_providers: Vec<Value>,
    /// How long to wait for each.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_sec: Option<f64>,
}

/// One server's tools.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct McpProviderTools {
    /// The server's name.
    pub name: String,
    /// Its tools.
    #[serde(default)]
    pub tools: Vec<String>,
    /// Why it could not be read.
    #[serde(default)]
    pub error: Option<String>,
}

/// Its answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct McpTools {
    /// Each server.
    #[serde(default)]
    pub providers: Vec<McpProviderTools>,
    /// Tool names more than one server offers, with the servers.
    #[serde(default)]
    pub duplicate_tools: BTreeMap<String, Vec<String>>,
}

/// A saved recipe. Times are milliseconds since 1970.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedRecipe {
    /// Its id (1 to 128 characters).
    pub id: String,
    /// Its name.
    pub name: String,
    /// The recipe as the editor saves it.
    pub payload: Value,
    /// Made.
    pub created_at: u64,
    /// Last changed: send it back as [`SaveRecipe::base_updated_at`].
    pub updated_at: u64,
    /// The learning recipe it came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub learning_recipe_id: Option<String>,
    /// That recipe's title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub learning_recipe_title: Option<String>,
}

/// `PUT /api/data-recipe/recipes/{id}`: the recipe and the version it was
/// read at, so a change made meanwhile is refused (409) instead of lost.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveRecipe {
    /// The recipe.
    #[serde(flatten)]
    pub recipe: SavedRecipe,
    /// The `updatedAt` read; `None` for a new recipe.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_updated_at: Option<u64>,
}

/// `GET /api/data-recipe/recipes`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RecipeList {
    /// The recipes.
    pub recipes: Vec<SavedRecipe>,
}

/// `GET /api/data-recipe/recipes/{id}/executions`: the run records the
/// editor keeps, as it wrote them (`id`, `recipeId`, `createdAt` and
/// more).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ExecutionList {
    /// The records.
    pub executions: Vec<serde_json::Map<String, Value>>,
}

/// `POST /api/data-recipe/recipes/import`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct RecipeImport {
    /// Recipes (10,000 at most).
    pub recipes: Vec<SavedRecipe>,
    /// Run records (50,000 at most), each with `id`, `recipeId` and
    /// `createdAt`.
    pub executions: Vec<serde_json::Map<String, Value>>,
}

/// Its answer: how many of each were saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Imported {
    /// Recipes.
    pub recipes: u64,
    /// Run records.
    pub executions: u64,
}

/// `GET /api/data-recipe/seed/github/env-token`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct GithubToken {
    /// The server has a GitHub token; its value is never sent.
    pub has_token: bool,
}

/// `POST /api/data-recipe/seed/inspect`, without the token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SeedInspectRequest {
    /// `owner/name` on Hugging Face.
    pub dataset_name: String,
    /// The subset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subset: Option<String>,
    /// The split (Studio's default `train`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub split: Option<String>,
    /// Rows to preview, 1 to 50.
    pub preview_size: u32,
}

/// How `inspect-upload` is to read uploaded documents.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DocumentSeed {
    /// The upload block.
    pub block_id: String,
    /// The uploaded files' ids.
    pub file_ids: Vec<String>,
    /// Their names, in the same order.
    pub file_names: Vec<String>,
    /// Rows to preview, 1 to 50.
    pub preview_size: u32,
    /// `unstructured` for documents.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed_source_type: Option<String>,
    /// Characters a chunk (1 to 20,000).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unstructured_chunk_size: Option<u32>,
    /// Characters chunks share.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unstructured_chunk_overlap: Option<u32>,
}

/// A seed's preview.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SeedInspect {
    /// The dataset or file.
    pub dataset_name: String,
    /// The path the recipe's seed names.
    pub resolved_path: String,
    /// Its columns.
    #[serde(default)]
    pub columns: Vec<String>,
    /// The first rows.
    #[serde(default)]
    pub preview_rows: Vec<serde_json::Map<String, Value>>,
    /// The split.
    #[serde(default)]
    pub split: Option<String>,
    /// The subset.
    #[serde(default)]
    pub subset: Option<String>,
    /// Several files' paths.
    #[serde(default)]
    pub resolved_paths: Option<Vec<String>>,
    /// Rows in all, when known.
    #[serde(default)]
    pub total_rows: Option<u64>,
}

/// `POST /api/data-recipe/seed/upload-unstructured-file`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DocumentUploaded {
    /// The file's id in its block.
    pub file_id: String,
    /// Its name.
    pub filename: String,
    /// Its size.
    pub size_bytes: u64,
    /// `ok`, or `error` with why: an upload that fails still answers 200.
    pub status: String,
    /// Why it failed.
    #[serde(default)]
    pub error: Option<String>,
}

/// The seed deletes' answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SeedDeleted {
    /// `ok`.
    pub status: String,
    /// For a block: whether there was a folder to delete.
    #[serde(default)]
    pub deleted: Option<bool>,
}

/// One problem `validate` found.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ValidateError {
    /// What is wrong.
    pub message: String,
    /// Where in the recipe.
    #[serde(default)]
    pub path: Option<String>,
    /// Its code.
    #[serde(default)]
    pub code: Option<String>,
}

/// `POST /api/data-recipe/validate`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Validation {
    /// Studio would run it.
    pub valid: bool,
    /// What is wrong.
    #[serde(default)]
    pub errors: Vec<ValidateError>,
    /// The generator's own words.
    #[serde(default)]
    pub raw_detail: Option<String>,
}

fn checked(payload: &RecipePayload) -> Result<(), BuildRefused> {
    recipe_refusal(&payload.recipe).map_or(Ok(()), |why| Err(BuildRefused::BadData(why)))
}

fn checked_providers(providers: &[Value]) -> Result<(), BuildRefused> {
    let list = Value::Array(providers.to_vec());
    if has_stdio_mcp(Some(&list)) {
        return Err(BuildRefused::BadData(
            "a local MCP server would run a command on Studio's computer",
        ));
    }
    if names_env_credential(&list) {
        return Err(BuildRefused::BadData(
            "a request sent with a key brings its own provider keys",
        ));
    }
    Ok(())
}

fn recipe_id(id: &str) -> Result<(), BuildRefused> {
    if id.is_empty() || id.len() > 128 {
        Err(BuildRefused::BadPart)
    } else {
        Ok(())
    }
}

impl Client {
    /// `POST /api/data-recipe/jobs`: start a run. Studio answers 409 while
    /// another runs.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key, and
    /// [`BuildRefused::BadData`] for a recipe [`recipe_refusal`] refuses.
    pub fn recipe_job_create(
        &self,
        key: &ApiKey,
        payload: &RecipePayload,
    ) -> Result<Request, BuildRefused> {
        checked(payload)?;
        self.send_json(Route::RecipeJobCreate, key, &[], payload)
    }

    /// `GET /api/data-recipe/jobs/current`: the latest job; 404 when none
    /// since Studio started.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key.
    pub fn recipe_job_current(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::RecipeJobCurrent, key, &[], Query::new())
    }

    /// `GET /api/data-recipe/jobs/{job_id}/status`.
    ///
    /// # Errors
    ///
    /// As [`Client::recipe_job_current`], and [`BuildRefused::BadPart`] for
    /// an id that cannot be a path part.
    pub fn recipe_job_status(&self, key: &ApiKey, job: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::RecipeJobStatus,
            key,
            &[("job_id", job)],
            Query::new(),
        )
    }

    /// `GET /api/data-recipe/jobs/{job_id}/analysis`: the finished job's
    /// column profile, as Studio's generator writes it.
    ///
    /// # Errors
    ///
    /// As [`Client::recipe_job_status`].
    pub fn recipe_job_analysis(&self, key: &ApiKey, job: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::RecipeJobAnalysis,
            key,
            &[("job_id", job)],
            Query::new(),
        )
    }

    /// `POST /api/data-recipe/jobs/{job_id}/cancel`.
    ///
    /// # Errors
    ///
    /// As [`Client::recipe_job_status`].
    pub fn recipe_job_cancel(&self, key: &ApiKey, job: &str) -> Result<Request, BuildRefused> {
        self.call(
            Route::RecipeJobCancel,
            Some(key),
            &[("job_id", job)],
            Query::new(),
            None,
        )
    }

    /// `GET /api/data-recipe/jobs/{job_id}/dataset?limit=&offset=`.
    ///
    /// # Errors
    ///
    /// As [`Client::recipe_job_status`], and [`BuildRefused::BadPart`] for
    /// a page of 0 or over [`ROWS_PAGE_LIMIT`] rows.
    pub fn recipe_job_dataset(
        &self,
        key: &ApiKey,
        job: &str,
        limit: u32,
        offset: u64,
    ) -> Result<Request, BuildRefused> {
        if limit == 0 || limit > ROWS_PAGE_LIMIT {
            return Err(BuildRefused::BadPart);
        }
        let query = Query::new()
            .num("limit", Some(limit))
            .num("offset", Some(offset));
        self.read_at(Route::RecipeJobDataset, key, &[("job_id", job)], query)
    }

    /// `GET /api/data-recipe/jobs/{job_id}/download?format=`: the finished
    /// rows as a file, with the key in the header. A preview downloads only
    /// as JSONL.
    ///
    /// # Errors
    ///
    /// As [`Client::recipe_job_status`].
    pub fn recipe_job_download(
        &self,
        key: &ApiKey,
        job: &str,
        format: DownloadFormat,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().text("format", format.as_str());
        Ok(self
            .read_at(Route::RecipeJobDownload, key, &[("job_id", job)], query)?
            .accepting("application/octet-stream"))
    }

    /// `GET /api/data-recipe/jobs/{job_id}/download-url?format=`.
    ///
    /// # Errors
    ///
    /// As [`Client::recipe_job_status`].
    pub fn recipe_job_download_url(
        &self,
        key: &ApiKey,
        job: &str,
        format: DownloadFormat,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().text("format", format.as_str());
        self.read_at(Route::RecipeJobDownloadUrl, key, &[("job_id", job)], query)
    }

    /// `POST /api/data-recipe/jobs/{job_id}/events?after=`: the job's
    /// events, streamed; read them with [`crate::wire::FrameReader`] and
    /// [`RecipeEvent`].
    ///
    /// # Errors
    ///
    /// As [`Client::recipe_job_status`].
    pub fn recipe_job_events(
        &self,
        key: &ApiKey,
        job: &str,
        after: Option<u64>,
    ) -> Result<Request, BuildRefused> {
        Ok(self
            .call(
                Route::RecipeJobEvents,
                Some(key),
                &[("job_id", job)],
                Query::new().num("after", after),
                None,
            )?
            .accepting("text/event-stream"))
    }

    /// `POST /api/data-recipe/jobs/{job_id}/publish`: push a finished full
    /// run to a Hugging Face dataset repo. A key must bring its own token.
    ///
    /// # Errors
    ///
    /// As [`Client::recipe_job_status`], and [`BuildRefused::BadData`] for
    /// a repo id without an owner or a description Studio refuses.
    pub fn recipe_job_publish(
        &self,
        key: &ApiKey,
        job: &str,
        publish: &PublishRequest,
        token: &HfToken,
    ) -> Result<Request, BuildRefused> {
        let repo = publish.repo_id.trim();
        if repo.len() < 3 || !repo.contains('/') {
            return Err(BuildRefused::BadData("a dataset repo is owner/name"));
        }
        let description = publish.description.trim();
        if description.is_empty() || description.chars().count() > 4000 {
            return Err(BuildRefused::BadData(
                "a description of 1 to 4000 characters",
            ));
        }
        let body = with_body_token(publish, Some(token));
        self.send_json(Route::RecipeJobPublish, key, &[("job_id", job)], &body)
    }

    /// `POST /api/data-recipe/mcp/tools`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key, and
    /// [`BuildRefused::BadData`] for a local server or one reading Studio's
    /// environment.
    pub fn recipe_mcp_tools(
        &self,
        key: &ApiKey,
        request: &McpToolsRequest,
    ) -> Result<Request, BuildRefused> {
        checked_providers(&request.mcp_providers)?;
        self.send_json(Route::RecipeMcpTools, key, &[], request)
    }

    /// `GET /api/data-recipe/recipes`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key.
    pub fn recipes(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::Recipes, key, &[], Query::new())
    }

    /// `GET /api/data-recipe/recipes/{recipe_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::recipes`], and [`BuildRefused::BadPart`] for an id
    /// Studio refuses.
    pub fn recipe(&self, key: &ApiKey, id: &str) -> Result<Request, BuildRefused> {
        recipe_id(id)?;
        self.read_at(Route::Recipe, key, &[("recipe_id", id)], Query::new())
    }

    /// `PUT /api/data-recipe/recipes/{recipe_id}`: 409 when it was changed
    /// since `base_updated_at`, 410 when it was deleted.
    ///
    /// # Errors
    ///
    /// As [`Client::recipe`], and [`BuildRefused::BadData`] for a recipe
    /// with a local MCP server.
    pub fn recipe_save(&self, key: &ApiKey, save: &SaveRecipe) -> Result<Request, BuildRefused> {
        recipe_id(&save.recipe.id)?;
        if has_stdio_mcp(save.recipe.payload.pointer("/recipe/mcp_providers"))
            || has_stdio_mcp(save.recipe.payload.get("mcp_providers"))
        {
            return Err(BuildRefused::BadData(
                "a local MCP server would run a command on Studio's computer",
            ));
        }
        self.send_json(
            Route::RecipeSave,
            key,
            &[("recipe_id", &save.recipe.id)],
            save,
        )
    }

    /// `DELETE /api/data-recipe/recipes/{recipe_id}`: 204.
    ///
    /// # Errors
    ///
    /// As [`Client::recipe`].
    pub fn recipe_delete(&self, key: &ApiKey, id: &str) -> Result<Request, BuildRefused> {
        recipe_id(id)?;
        self.read_at(Route::RecipeDelete, key, &[("recipe_id", id)], Query::new())
    }

    /// `GET /api/data-recipe/recipes/{recipe_id}/executions`.
    ///
    /// # Errors
    ///
    /// As [`Client::recipe`].
    pub fn recipe_executions(&self, key: &ApiKey, id: &str) -> Result<Request, BuildRefused> {
        recipe_id(id)?;
        self.read_at(
            Route::RecipeExecutions,
            key,
            &[("recipe_id", id)],
            Query::new(),
        )
    }

    /// `PUT /api/data-recipe/recipes/{recipe_id}/executions/{execution_id}`:
    /// save a run record (204). It runs nothing.
    ///
    /// # Errors
    ///
    /// As [`Client::recipe`], and [`BuildRefused::BadData`] for a record
    /// whose `id` or `recipeId` differ from the path.
    pub fn recipe_execution_save(
        &self,
        key: &ApiKey,
        recipe: &str,
        record: &serde_json::Map<String, Value>,
    ) -> Result<Request, BuildRefused> {
        recipe_id(recipe)?;
        let id = record.get("id").and_then(Value::as_str).unwrap_or_default();
        recipe_id(id)?;
        if record.get("recipeId").and_then(Value::as_str) != Some(recipe)
            || record.get("createdAt").and_then(Value::as_u64).is_none()
        {
            return Err(BuildRefused::BadData(
                "a run record names its recipe and when it was made",
            ));
        }
        self.send_json(
            Route::RecipeExecutionSave,
            key,
            &[("recipe_id", recipe), ("execution_id", id)],
            record,
        )
    }

    /// `POST /api/data-recipe/recipes/import`.
    ///
    /// # Errors
    ///
    /// As [`Client::recipes`], and [`BuildRefused::BadData`] for more than
    /// Studio takes or a recipe with a local MCP server.
    pub fn recipes_import(
        &self,
        key: &ApiKey,
        import: &RecipeImport,
    ) -> Result<Request, BuildRefused> {
        if import.recipes.len() > 10_000 || import.executions.len() > 50_000 {
            return Err(BuildRefused::BadData(
                "at most 10,000 recipes and 50,000 records",
            ));
        }
        if import.recipes.iter().any(|r| {
            has_stdio_mcp(r.payload.pointer("/recipe/mcp_providers"))
                || has_stdio_mcp(r.payload.get("mcp_providers"))
        }) {
            return Err(BuildRefused::BadData(
                "a local MCP server would run a command on Studio's computer",
            ));
        }
        self.send_json(Route::RecipesImport, key, &[], import)
    }

    /// `GET /api/data-recipe/seed/github/env-token`.
    ///
    /// # Errors
    ///
    /// As [`Client::recipes`].
    pub fn recipe_github_token(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::RecipeGithubToken, key, &[], Query::new())
    }

    /// `POST /api/data-recipe/seed/inspect`: a Hugging Face dataset as a
    /// seed; a private one needs the user's token.
    ///
    /// # Errors
    ///
    /// As [`Client::recipes`], and [`BuildRefused::BadData`] for a name
    /// that is not `owner/name` or a preview outside 1 to 50 rows.
    pub fn recipe_seed_inspect(
        &self,
        key: &ApiKey,
        request: &SeedInspectRequest,
        token: Option<&HfToken>,
    ) -> Result<Request, BuildRefused> {
        if !request.dataset_name.trim().contains('/') {
            return Err(BuildRefused::BadData(
                "a Hugging Face dataset is owner/name",
            ));
        }
        if !(1..=50).contains(&request.preview_size) {
            return Err(BuildRefused::BadData("a preview of 1 to 50 rows"));
        }
        let body = with_body_token(request, token);
        self.send_json(Route::RecipeSeedInspect, key, &[], &body)
    }

    /// `POST /api/data-recipe/seed/inspect-upload` with one file, sent as
    /// base64: CSV, JSON, JSONL or Parquet as a structured seed.
    ///
    /// # Errors
    ///
    /// As [`Client::recipes`], and [`BuildRefused::BadData`] for an empty
    /// file, one over 100 MB, or a preview outside 1 to 50 rows.
    pub fn recipe_seed_inspect_file(
        &self,
        key: &ApiKey,
        file_name: &str,
        bytes: &[u8],
        preview_size: u32,
    ) -> Result<Request, BuildRefused> {
        if bytes.is_empty() || bytes.len() > SEED_UPLOAD_LIMIT_BYTES {
            return Err(BuildRefused::BadData("a seed file of 1 byte to 100 MB"));
        }
        if !(1..=50).contains(&preview_size) {
            return Err(BuildRefused::BadData("a preview of 1 to 50 rows"));
        }
        let name = crate::wire::form_file_name(file_name);
        if name.is_empty() {
            return Err(BuildRefused::BadData("a seed file needs a name"));
        }
        let body = serde_json::json!({
            "filename": name,
            "content_base64": base64(bytes),
            "preview_size": preview_size,
        });
        self.send_json(Route::RecipeSeedInspectUpload, key, &[], &body)
    }

    /// `POST /api/data-recipe/seed/inspect-upload` over documents uploaded
    /// with [`Client::recipe_seed_upload`].
    ///
    /// # Errors
    ///
    /// As [`Client::recipes`], and [`BuildRefused::BadData`] for no files,
    /// names that do not match the files, ids Studio refuses or a preview
    /// outside 1 to 50 rows.
    pub fn recipe_seed_inspect_documents(
        &self,
        key: &ApiKey,
        seed: &DocumentSeed,
    ) -> Result<Request, BuildRefused> {
        if seed.file_ids.is_empty() || seed.file_ids.len() != seed.file_names.len() {
            return Err(BuildRefused::BadData("each file id with its name"));
        }
        if !(1..=50).contains(&seed.preview_size) {
            return Err(BuildRefused::BadData("a preview of 1 to 50 rows"));
        }
        safe_id(&seed.block_id)?;
        for id in &seed.file_ids {
            safe_id(id)?;
        }
        self.send_json(Route::RecipeSeedInspectUpload, key, &[], seed)
    }

    /// `POST /api/data-recipe/seed/upload-unstructured-file`: one document
    /// into `block`, its text extracted. A failed extraction still answers
    /// 200 with `status: "error"`.
    ///
    /// # Errors
    ///
    /// As [`Client::recipes`], [`BuildRefused::BadPart`] for a block id
    /// Studio refuses, and [`BuildRefused::BadData`] for an empty file, one
    /// over 500 MB, or a type not in [`DOCUMENT_EXTENSIONS`].
    pub fn recipe_seed_upload(
        &self,
        key: &ApiKey,
        block: &str,
        file_name: &str,
        bytes: &[u8],
    ) -> Result<Request, BuildRefused> {
        safe_id(block)?;
        if bytes.is_empty() || bytes.len() > DOCUMENT_UPLOAD_LIMIT_BYTES {
            return Err(BuildRefused::BadData("a document of 1 byte to 500 MB"));
        }
        let ext = crate::wire::extension(file_name).unwrap_or_default();
        if !DOCUMENT_EXTENSIONS.contains(&ext.as_str()) {
            return Err(BuildRefused::BadData("a document type recipes do not take"));
        }
        let form = Form::new()
            .file("file", file_name, bytes)
            .text("block_id", block)
            .finish();
        self.call(
            Route::RecipeSeedUpload,
            Some(key),
            &[],
            Query::new(),
            Some(form),
        )
    }

    /// `DELETE /api/data-recipe/seed/unstructured-file/{block_id}/{file_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::recipes`], and [`BuildRefused::BadPart`] for ids Studio
    /// refuses.
    pub fn recipe_seed_file_delete(
        &self,
        key: &ApiKey,
        block: &str,
        file: &str,
    ) -> Result<Request, BuildRefused> {
        safe_id(block)?;
        safe_id(file)?;
        self.read_at(
            Route::RecipeSeedFileDelete,
            key,
            &[("block_id", block), ("file_id", file)],
            Query::new(),
        )
    }

    /// `DELETE /api/data-recipe/seed/unstructured-block/{block_id}`: every
    /// document of a block (only blocks Studio named itself, 32 hex
    /// digits; older ones answer `deleted: false`).
    ///
    /// # Errors
    ///
    /// As [`Client::recipe_seed_file_delete`].
    pub fn recipe_seed_block_delete(
        &self,
        key: &ApiKey,
        block: &str,
    ) -> Result<Request, BuildRefused> {
        safe_id(block)?;
        self.read_at(
            Route::RecipeSeedBlockDelete,
            key,
            &[("block_id", block)],
            Query::new(),
        )
    }

    /// `POST /api/data-recipe/validate`: check a recipe without running it.
    ///
    /// # Errors
    ///
    /// As [`Client::recipe_job_create`].
    pub fn recipe_validate(
        &self,
        key: &ApiKey,
        payload: &RecipePayload,
    ) -> Result<Request, BuildRefused> {
        checked(payload)?;
        self.call(
            Route::RecipeValidate,
            Some(key),
            &[],
            Query::new(),
            json_body(payload),
        )
    }
}
