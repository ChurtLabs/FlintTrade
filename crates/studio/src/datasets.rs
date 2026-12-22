//! Datasets for training: the files uploaded to Studio and the datasets a
//! recipe made, Hugging Face datasets downloaded to Studio's computer, a
//! dataset's format with ten rows, its configs and splits, and the helper
//! that suggests what each column is.
//!
//! Every route goes with the engine key. For a gated or private Hub
//! dataset the caller adds its own token with
//! [`crate::client::Request::with_hf_token`]: Studio never lends its own to
//! a key. Paths in these answers are real paths on Studio's computer (Studio
//! does not hide them here): never log them.
//!
//! The upload itself is [`Client::dataset_upload`]. Deleting an upload is a
//! DELETE with a JSON body; no route deletes a recipe-made dataset. The
//! column helper loads a small model in Studio, so the desk asks it only
//! when the decision model may be disturbed
//! ([`crate::training::changes_loaded_models`]). The `/api/datasets` routes
//! are Studio's older forms, kept for coverage.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::client::{BuildRefused, Client, Query, Request, Route, dataset_file_name, file_form};
use crate::hub::Transport;
use crate::key::ApiKey;

/// A dataset Studio holds (`GET /api/hub/datasets/local`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LocalDataset {
    /// Its id: for an upload, the stored file's name, which
    /// [`Client::dataset_upload_delete`] takes.
    pub id: String,
    /// Its name to show.
    pub label: String,
    /// Its path on Studio's computer, for
    /// [`crate::api::TrainingStartRequest::local_datasets`].
    pub path: String,
    /// `upload` or `recipe`; absent in the older route.
    #[serde(default)]
    pub source: Option<String>,
    /// Its rows, known for recipe-made datasets only.
    #[serde(default)]
    pub rows: Option<u64>,
    /// When it last changed, in seconds since 1970.
    #[serde(default)]
    pub updated_at: Option<f64>,
}

impl LocalDataset {
    /// Whether it was uploaded, so it can be deleted.
    #[must_use]
    pub fn is_upload(&self) -> bool {
        self.source.as_deref() == Some("upload")
    }
}

/// `GET /api/hub/datasets/local`, and the older `/api/datasets/local`
/// (recipe-made only).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LocalDatasets {
    /// The datasets.
    #[serde(default)]
    pub datasets: Vec<LocalDataset>,
}

/// A downloaded Hub dataset.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CachedDataset {
    /// The repo.
    pub repo_id: String,
    /// Its size on disk.
    #[serde(default)]
    pub size_bytes: u64,
    /// When it last changed, in seconds since 1970.
    #[serde(default)]
    pub last_modified: Option<f64>,
    /// Its folder.
    #[serde(default)]
    pub cache_path: Option<String>,
    /// A half download.
    #[serde(default)]
    pub partial: bool,
    /// The half download can go on.
    #[serde(default)]
    pub partial_resumable: bool,
}

/// `GET /api/hub/datasets/cached`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CachedDatasets {
    /// The datasets.
    #[serde(default)]
    pub cached: Vec<CachedDataset>,
}

/// `POST /api/hub/datasets/check-format`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CheckFormatRequest {
    /// A stored path or a Hub id.
    pub dataset_name: String,
    /// For a vision model.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub is_vlm: bool,
    /// The config.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subset: Option<String>,
    /// The split, `train` when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub train_split: Option<String>,
    /// Read only a downloaded copy.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub prefer_local_cache: bool,
}

/// The answer to [`CheckFormatRequest`].
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CheckFormat {
    /// The columns' roles must be given by hand.
    pub requires_manual_mapping: bool,
    /// `alpaca`, `sharegpt`, `chatml`, `raw` and others.
    pub detected_format: String,
    /// The columns.
    #[serde(default)]
    pub columns: Vec<String>,
    /// It holds images.
    #[serde(default)]
    pub is_image: bool,
    /// It holds audio.
    #[serde(default)]
    pub is_audio: bool,
    /// What Studio suggests each column is.
    #[serde(default)]
    pub suggested_mapping: Option<BTreeMap<String, String>>,
    /// The column holding a chat.
    #[serde(default)]
    pub chat_column: Option<String>,
    /// Ten rows.
    #[serde(default)]
    pub preview_samples: Option<Vec<BTreeMap<String, Value>>>,
    /// Its rows in all.
    #[serde(default)]
    pub total_rows: Option<u64>,
    /// A warning.
    #[serde(default)]
    pub warning: Option<String>,
}

/// `POST /api/hub/datasets/ai-assist-mapping`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct AiAssistRequest {
    /// The columns.
    pub columns: Vec<String>,
    /// A few rows.
    pub samples: Vec<BTreeMap<String, Value>>,
    /// The dataset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dataset_name: Option<String>,
    /// The model it will train.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_name: Option<String>,
}

/// The helper's suggestion: `success` false with a warning is a 200.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AiAssist {
    /// Whether it suggested anything.
    pub success: bool,
    /// Each column's role.
    #[serde(default)]
    pub suggested_mapping: Option<BTreeMap<String, String>>,
    /// Why not.
    #[serde(default)]
    pub warning: Option<String>,
    /// A system prompt it suggests.
    #[serde(default)]
    pub system_prompt: Option<String>,
    /// `chat`, `instruction` and others.
    #[serde(default)]
    pub dataset_type: Option<String>,
}

/// One config and split of a dataset.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DatasetSplit {
    /// The dataset.
    pub dataset: String,
    /// The config.
    pub config: String,
    /// The split.
    pub split: String,
}

/// `POST /api/hub/datasets/hub-options` and `local-options`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DatasetOptions {
    /// A downloaded copy was found (local options only).
    #[serde(default)]
    pub cache_available: bool,
    /// Its configs and splits.
    #[serde(default)]
    pub splits: Vec<DatasetSplit>,
}

#[derive(Serialize)]
struct Named<'a> {
    dataset_name: &'a str,
}

/// `POST /api/hub/datasets/download`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DatasetDownload {
    /// The Hub dataset.
    pub repo_id: String,
    /// How to fetch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport_mode: Option<Transport>,
}

/// The answer to [`DatasetDownload`] (HTTP 202).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DatasetDownloadStarted {
    /// The dataset.
    pub repo_id: String,
    /// The job's state.
    pub state: String,
    /// False means nothing started, though the status is 202.
    pub accepted: bool,
    /// It joined one already running.
    #[serde(default)]
    pub attached: bool,
    /// The job's generation, for a cancel.
    pub generation: u64,
}

/// `POST /api/hub/datasets/download/cancel`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DatasetCancel {
    /// The dataset.
    pub repo_id: String,
    /// The job to stop.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
}

/// The answer to [`DatasetCancel`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DatasetCancelAnswer {
    /// The dataset.
    pub repo_id: String,
    /// `cancelling` at first.
    pub state: String,
}

/// A delete's answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DatasetDeleted {
    /// `deleted`.
    pub status: String,
    /// The upload's id, for an upload.
    #[serde(default)]
    pub id: Option<String>,
    /// The repo, for a download.
    #[serde(default)]
    pub repo_id: Option<String>,
}

#[derive(Serialize)]
struct UploadId<'a> {
    id: &'a str,
}

#[derive(Serialize)]
struct CachedId<'a> {
    repo_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_path: Option<&'a str>,
}

fn named(name: &str) -> Result<Named<'_>, BuildRefused> {
    if name.trim().is_empty() {
        Err(BuildRefused::BadPart)
    } else {
        Ok(Named { dataset_name: name })
    }
}

impl Client {
    /// `GET /api/hub/datasets/local`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key.
    pub fn dataset_local(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::DatasetLocal, key, &[], Query::new())
    }

    /// `DELETE /api/hub/datasets/local/upload` of one upload, by its
    /// [`LocalDataset::id`], which goes in the JSON body.
    ///
    /// # Errors
    ///
    /// As [`Client::dataset_local`], and [`BuildRefused::BadPart`] for an
    /// empty id or one with a folder in it.
    pub fn dataset_upload_delete(&self, key: &ApiKey, id: &str) -> Result<Request, BuildRefused> {
        if id.trim().is_empty() || id.contains(['/', '\\']) {
            return Err(BuildRefused::BadPart);
        }
        self.send_json(Route::DatasetUploadDelete, key, &[], &UploadId { id })
    }

    /// `GET /api/hub/datasets/cached`.
    ///
    /// # Errors
    ///
    /// As [`Client::dataset_local`].
    pub fn dataset_cached(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::DatasetCached, key, &[], Query::new())
    }

    /// `DELETE /api/hub/datasets/cached`: a downloaded dataset off the
    /// disk, by repo and, when one of several, its folder.
    ///
    /// # Errors
    ///
    /// As [`Client::dataset_upload_delete`].
    pub fn dataset_cached_delete(
        &self,
        key: &ApiKey,
        repo: &str,
        cache_path: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        if repo.trim().is_empty() {
            return Err(BuildRefused::BadPart);
        }
        let body = CachedId {
            repo_id: repo,
            cache_path,
        };
        self.send_json(Route::DatasetCachedDelete, key, &[], &body)
    }

    /// `POST /api/hub/datasets/check-format`.
    ///
    /// # Errors
    ///
    /// As [`Client::dataset_upload_delete`].
    pub fn dataset_check_format(
        &self,
        key: &ApiKey,
        check: &CheckFormatRequest,
    ) -> Result<Request, BuildRefused> {
        named(&check.dataset_name)?;
        self.send_json(Route::DatasetCheckFormat, key, &[], check)
    }

    /// `POST /api/hub/datasets/ai-assist-mapping`. It loads a small helper
    /// model in Studio and may download it.
    ///
    /// # Errors
    ///
    /// As [`Client::dataset_upload_delete`], for no columns.
    pub fn dataset_ai_assist(
        &self,
        key: &ApiKey,
        assist: &AiAssistRequest,
    ) -> Result<Request, BuildRefused> {
        if assist.columns.is_empty() {
            return Err(BuildRefused::BadPart);
        }
        self.send_json(Route::DatasetAiAssist, key, &[], assist)
    }

    /// `POST /api/hub/datasets/hub-options`.
    ///
    /// # Errors
    ///
    /// As [`Client::dataset_upload_delete`].
    pub fn dataset_hub_options(&self, key: &ApiKey, name: &str) -> Result<Request, BuildRefused> {
        self.send_json(Route::DatasetHubOptions, key, &[], &named(name)?)
    }

    /// `POST /api/hub/datasets/local-options`.
    ///
    /// # Errors
    ///
    /// As [`Client::dataset_upload_delete`].
    pub fn dataset_local_options(&self, key: &ApiKey, name: &str) -> Result<Request, BuildRefused> {
        self.send_json(Route::DatasetLocalOptions, key, &[], &named(name)?)
    }

    /// `POST /api/hub/datasets/download`.
    ///
    /// # Errors
    ///
    /// As [`Client::dataset_upload_delete`].
    pub fn dataset_download(
        &self,
        key: &ApiKey,
        download: &DatasetDownload,
    ) -> Result<Request, BuildRefused> {
        if download.repo_id.trim().is_empty() {
            return Err(BuildRefused::BadPart);
        }
        self.send_json(Route::DatasetDownload, key, &[], download)
    }

    /// `GET /api/hub/datasets/download-status`, read as
    /// [`crate::hub::DownloadStatus`].
    ///
    /// # Errors
    ///
    /// As [`Client::dataset_upload_delete`].
    pub fn dataset_download_status(
        &self,
        key: &ApiKey,
        repo: &str,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().text("repo_id", repo);
        self.read_at(Route::DatasetDownloadStatus, key, &[], query)
    }

    /// `GET /api/hub/datasets/download-progress`, read as
    /// [`crate::hub::DownloadProgress`].
    ///
    /// # Errors
    ///
    /// As [`Client::dataset_upload_delete`].
    pub fn dataset_download_progress(
        &self,
        key: &ApiKey,
        repo: &str,
        expected: u64,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new()
            .text("repo_id", repo)
            .num("expected_bytes", Some(expected));
        self.read_at(Route::DatasetDownloadProgress, key, &[], query)
    }

    /// `POST /api/hub/datasets/download/cancel`.
    ///
    /// # Errors
    ///
    /// As [`Client::dataset_upload_delete`].
    pub fn dataset_download_cancel(
        &self,
        key: &ApiKey,
        cancel: &DatasetCancel,
    ) -> Result<Request, BuildRefused> {
        if cancel.repo_id.trim().is_empty() {
            return Err(BuildRefused::BadPart);
        }
        self.send_json(Route::DatasetDownloadCancel, key, &[], cancel)
    }

    /// `GET /api/hub/datasets/active-downloads`, of one repo when given,
    /// read as [`crate::hub::ActiveDownloads`].
    ///
    /// # Errors
    ///
    /// As [`Client::dataset_local`].
    pub fn dataset_active_downloads(
        &self,
        key: &ApiKey,
        repo: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().opt("repo_id", repo);
        self.read_at(Route::DatasetActiveDownloads, key, &[], query)
    }

    /// `GET /api/hub/datasets/transport-status`, read as
    /// [`crate::hub::TransportStatus`].
    ///
    /// # Errors
    ///
    /// As [`Client::dataset_upload_delete`].
    pub fn dataset_transport_status(
        &self,
        key: &ApiKey,
        repo: &str,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().text("repo_id", repo);
        self.read_at(Route::DatasetTransportStatus, key, &[], query)
    }

    /// `POST /api/datasets/upload`: the older upload, answered as
    /// [`crate::api::UploadedDataset`].
    ///
    /// # Errors
    ///
    /// As [`Client::dataset_upload`].
    pub fn datasets_upload_old(
        &self,
        key: &ApiKey,
        file_name: &str,
        bytes: &[u8],
    ) -> Result<Request, BuildRefused> {
        let name = dataset_file_name(file_name).ok_or(BuildRefused::BadDataset)?;
        if bytes.is_empty() {
            return Err(BuildRefused::BadDataset);
        }
        self.call(
            Route::DatasetsUploadOld,
            Some(key),
            &[],
            Query::new(),
            Some(file_form("file", &name, bytes)),
        )
    }

    /// `GET /api/datasets/local`: the older list, of recipe-made datasets
    /// only.
    ///
    /// # Errors
    ///
    /// As [`Client::dataset_local`].
    pub fn datasets_local_old(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::DatasetsLocalOld, key, &[], Query::new())
    }

    /// `POST /api/datasets/check-format`: the older form.
    ///
    /// # Errors
    ///
    /// As [`Client::dataset_check_format`].
    pub fn datasets_check_format_old(
        &self,
        key: &ApiKey,
        check: &CheckFormatRequest,
    ) -> Result<Request, BuildRefused> {
        named(&check.dataset_name)?;
        self.send_json(Route::DatasetsCheckFormatOld, key, &[], check)
    }

    /// `POST /api/datasets/ai-assist-mapping`: the older form; it loads the
    /// helper model too.
    ///
    /// # Errors
    ///
    /// As [`Client::dataset_ai_assist`].
    pub fn datasets_ai_assist_old(
        &self,
        key: &ApiKey,
        assist: &AiAssistRequest,
    ) -> Result<Request, BuildRefused> {
        if assist.columns.is_empty() {
            return Err(BuildRefused::BadPart);
        }
        self.send_json(Route::DatasetsAiAssistOld, key, &[], assist)
    }

    /// `GET /api/datasets/download-progress`: the older form, with no
    /// expected size.
    ///
    /// # Errors
    ///
    /// As [`Client::dataset_upload_delete`].
    pub fn datasets_download_progress_old(
        &self,
        key: &ApiKey,
        repo: &str,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().text("repo_id", repo);
        self.read_at(Route::DatasetsDownloadProgressOld, key, &[], query)
    }
}
