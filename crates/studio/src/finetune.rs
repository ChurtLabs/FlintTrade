//! OpenAI's file and fine-tuning forms, which Studio also serves:
//! `/v1/files` and `/v1/fine_tuning/jobs`.
//!
//! These are a second way to train, kept for coverage and for a queue: a
//! job started while the GPU is busy waits (64 at most for an account,
//! checked every five seconds) instead of being refused, and queued jobs are
//! lost when Studio restarts. FlintTrade's main path is `/api/train`
//! ([`crate::client::Client::train_start`]), which can stop without saving
//! and resume. A file uploaded here lands in the same store as
//! [`crate::client::Client::dataset_upload`]; there is no delete or content
//! route here (delete through
//! [`crate::client::Client::dataset_upload_delete`]). Errors come in
//! OpenAI's envelope, and a field Studio does not take is a 400.
//!
//! Job `ftjob_X` is training run `job_X`, except queued jobs
//! (`ftjob_q...`). Pausing and resuming a job are always refused by Studio,
//! so the client builds neither. Every route goes with the engine key.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::client::{BuildRefused, Client, Query, Request, Route, file_form, json_body};
use crate::hub::HfToken;
use crate::key::ApiKey;

/// A file's record.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FileObject {
    /// `file-` and 32 hex digits.
    pub id: String,
    /// Its size.
    #[serde(default)]
    pub bytes: u64,
    /// When it was stored, in seconds since 1970.
    #[serde(default)]
    pub created_at: i64,
    /// Its name.
    pub filename: String,
    /// Always `fine-tune`.
    #[serde(default)]
    pub purpose: String,
}

/// An OpenAI list page.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Page<T> {
    /// The rows.
    pub data: Vec<T>,
    /// More follow.
    #[serde(default)]
    pub has_more: bool,
}

/// `hyperparameters` of a job.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Hyperparameters {
    /// Epochs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub n_epochs: Option<u32>,
    /// Batch size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_size: Option<u32>,
    /// A multiple of `2e-4`, as text (`0.5`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub learning_rate_multiplier: Option<String>,
}

/// `POST /v1/fine_tuning/jobs`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct JobRequest {
    /// The base model.
    pub model: String,
    /// A [`FileObject::id`].
    pub training_file: String,
    /// One for evaluation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub validation_file: Option<String>,
    /// The settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hyperparameters: Option<Hyperparameters>,
    /// Becomes the run's project name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suffix: Option<String>,
    /// The seed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<i64>,
    /// 4-bit, one of the start fields Studio takes beside OpenAI's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_in_4bit: Option<bool>,
    /// A step limit, another.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_steps: Option<u32>,
}

/// A job's error.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct JobError {
    /// Its code.
    #[serde(default)]
    pub code: Option<String>,
    /// What went wrong.
    #[serde(default)]
    pub message: Option<String>,
}

/// A job's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    /// Checking its files.
    ValidatingFiles,
    /// Waiting for the GPU.
    Queued,
    /// Training.
    Running,
    /// Done.
    Succeeded,
    /// Failed.
    Failed,
    /// Cancelled.
    Cancelled,
    /// A state a newer Studio sends.
    #[serde(other)]
    Unknown,
}

/// A fine-tuning job.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Job {
    /// `ftjob_...`.
    pub id: String,
    /// Its state.
    pub status: JobStatus,
    /// The base model.
    #[serde(default)]
    pub model: Option<String>,
    /// The run's folder name once it succeeded: what loads it.
    #[serde(default)]
    pub fine_tuned_model: Option<String>,
    /// Tokens trained.
    #[serde(default)]
    pub trained_tokens: Option<u64>,
    /// Why it failed.
    #[serde(default)]
    pub error: Option<JobError>,
    /// When it was made.
    #[serde(default)]
    pub created_at: Option<i64>,
    /// When it ended.
    #[serde(default)]
    pub finished_at: Option<i64>,
}

/// A step's reading in a job event.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct EventData {
    /// The step.
    #[serde(default)]
    pub step: Option<i64>,
    /// Steps in all.
    #[serde(default)]
    pub total_steps: Option<i64>,
    /// The loss.
    #[serde(default)]
    pub train_loss: Option<f64>,
    /// The evaluation loss.
    #[serde(default)]
    pub valid_loss: Option<f64>,
}

/// A job event, newest first.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct JobEvent {
    /// Its id.
    pub id: String,
    /// `info` or `error`.
    #[serde(default)]
    pub level: String,
    /// What happened.
    #[serde(default)]
    pub message: String,
    /// A step's reading, for `metrics` events.
    #[serde(default)]
    pub data: Option<EventData>,
}

/// A checkpoint of a job.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct JobCheckpoint {
    /// Its id.
    pub id: String,
    /// `run/checkpoint-n`: what loads it.
    pub fine_tuned_model_checkpoint: String,
    /// Its step.
    #[serde(default)]
    pub step_number: i64,
    /// Its losses.
    #[serde(default)]
    pub metrics: Option<Value>,
}

fn job_id(id: &str) -> Result<(), BuildRefused> {
    let ok = id.starts_with("ftjob_")
        && id.len() <= 160
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'));
    if ok {
        Ok(())
    } else {
        Err(BuildRefused::BadPart)
    }
}

fn page(after: Option<&str>, limit: Option<u32>) -> Query {
    Query::new().opt("after", after).num("limit", limit)
}

impl Client {
    /// `GET /v1/files`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key.
    pub fn files(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::Files, key, &[], Query::new())
    }

    /// `POST /v1/files` with `purpose=fine-tune`.
    ///
    /// # Errors
    ///
    /// As [`Client::dataset_upload`].
    pub fn file_upload(
        &self,
        key: &ApiKey,
        file_name: &str,
        bytes: &[u8],
    ) -> Result<Request, BuildRefused> {
        let name = crate::client::dataset_file_name(file_name).ok_or(BuildRefused::BadDataset)?;
        if bytes.is_empty() {
            return Err(BuildRefused::BadDataset);
        }
        let (mut body, content_type) = file_form("file", &name, bytes);
        // The purpose goes as a second part before the closing boundary.
        let boundary = content_type
            .rsplit_once("boundary=")
            .map(|(_, b)| b.to_owned())
            .unwrap_or_default();
        let end = format!("--{boundary}--\r\n");
        body.truncate(body.len() - end.len());
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"purpose\"\r\n\r\nfine-tune\r\n{end}"
            )
            .as_bytes(),
        );
        self.call(
            Route::FileUpload,
            Some(key),
            &[],
            Query::new(),
            Some((body, content_type)),
        )
    }

    /// `GET /v1/files/{file_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::files`], and [`BuildRefused::BadPart`] for an id that is
    /// not `file-` and hex digits.
    pub fn file(&self, key: &ApiKey, id: &str) -> Result<Request, BuildRefused> {
        let hex = id.strip_prefix("file-").unwrap_or_default();
        if hex.is_empty() || hex.len() > 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(BuildRefused::BadPart);
        }
        self.read_at(Route::File, key, &[("file_id", id)], Query::new())
    }

    /// `GET /v1/fine_tuning/jobs`: queued jobs first, then every run.
    ///
    /// # Errors
    ///
    /// As [`Client::files`].
    pub fn fine_tuning_jobs(
        &self,
        key: &ApiKey,
        after: Option<&str>,
        limit: Option<u32>,
    ) -> Result<Request, BuildRefused> {
        let limit = limit.map(|l| l.clamp(1, 100));
        self.read_at(Route::FineTuningJobs, key, &[], page(after, limit))
    }

    /// `POST /v1/fine_tuning/jobs`: starts the job, or queues it while the
    /// GPU is busy. A gated base model's token goes in the body.
    ///
    /// # Errors
    ///
    /// As [`Client::files`], and [`BuildRefused::BadPart`] for no model or
    /// no file.
    pub fn fine_tuning_create(
        &self,
        key: &ApiKey,
        job: &JobRequest,
        token: Option<&HfToken>,
    ) -> Result<Request, BuildRefused> {
        if job.model.trim().is_empty() || job.training_file.trim().is_empty() {
            return Err(BuildRefused::BadPart);
        }
        let body = crate::training::with_body_token(job, token);
        self.call(
            Route::FineTuningCreate,
            Some(key),
            &[],
            Query::new(),
            json_body(&body),
        )
    }

    /// `GET /v1/fine_tuning/jobs/{job_id}`.
    ///
    /// # Errors
    ///
    /// As [`Client::files`], and [`BuildRefused::BadPart`] for an id that is
    /// not `ftjob_...`.
    pub fn fine_tuning_job(&self, key: &ApiKey, id: &str) -> Result<Request, BuildRefused> {
        job_id(id)?;
        self.read_at(Route::FineTuningJob, key, &[("job_id", id)], Query::new())
    }

    /// `POST /v1/fine_tuning/jobs/{job_id}/cancel`: stops it and keeps a
    /// partial model.
    ///
    /// # Errors
    ///
    /// As [`Client::fine_tuning_job`].
    pub fn fine_tuning_cancel(&self, key: &ApiKey, id: &str) -> Result<Request, BuildRefused> {
        job_id(id)?;
        self.call(
            Route::FineTuningCancel,
            Some(key),
            &[("job_id", id)],
            Query::new(),
            None,
        )
    }

    /// `GET /v1/fine_tuning/jobs/{job_id}/checkpoints`, newest first.
    ///
    /// # Errors
    ///
    /// As [`Client::fine_tuning_job`].
    pub fn fine_tuning_checkpoints(
        &self,
        key: &ApiKey,
        id: &str,
        limit: Option<u32>,
    ) -> Result<Request, BuildRefused> {
        job_id(id)?;
        let limit = limit.map(|l| l.clamp(1, 100));
        self.read_at(
            Route::FineTuningCheckpoints,
            key,
            &[("job_id", id)],
            page(None, limit),
        )
    }

    /// `GET /v1/fine_tuning/jobs/{job_id}/events`, newest first, as JSON.
    ///
    /// # Errors
    ///
    /// As [`Client::fine_tuning_job`].
    pub fn fine_tuning_events(
        &self,
        key: &ApiKey,
        id: &str,
        after: Option<&str>,
        limit: Option<u32>,
    ) -> Result<Request, BuildRefused> {
        job_id(id)?;
        let limit = limit.map(|l| l.clamp(1, 1000));
        self.read_at(
            Route::FineTuningEvents,
            key,
            &[("job_id", id)],
            page(after, limit),
        )
    }
}
