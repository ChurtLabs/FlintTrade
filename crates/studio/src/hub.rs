//! Studio's model hub: the models on Studio's computer, their quants, the
//! download of a model with its progress, and deleting one.
//!
//! Every route here goes with the engine key. A key never gets Studio's own
//! Hugging Face token: for a gated or private repo the caller adds one with
//! [`crate::client::Request::with_hf_token`]. Folder paths come back empty
//! to a key, and a model that lives at a path gets a `ref:` handle instead,
//! which dies when Studio restarts: list again rather than keep one.
//!
//! A download is polled: [`Client::hub_download`] starts it (HTTP 202,
//! but [`DownloadStarted::accepted`] false means nothing started),
//! [`Client::hub_download_status`] gives its state and
//! [`Client::hub_gguf_progress`] or [`Client::hub_download_progress`] its
//! bytes. Progress stops at 0.99 until Studio has checked the files on
//! disk. ModelScope, which Studio relays in Hugging Face's form, is here
//! too; Studio refuses every write to it, so the client builds none.

use serde::{Deserialize, Serialize};

use crate::client::{BuildRefused, Client, Query, Request, Route};
use crate::key::ApiKey;

/// A Hugging Face token the user gives for a gated or private repo. It
/// never prints and is overwritten when dropped.
pub struct HfToken(String);

impl HfToken {
    /// Takes a token; `None` for an empty one or one over Studio's 512
    /// characters, or one with characters a header cannot hold.
    #[must_use]
    pub fn new(text: String) -> Option<Self> {
        let token = Self(text);
        let ok = !token.0.is_empty()
            && token.0.len() <= 512
            && token.0.bytes().all(|b| b.is_ascii_graphic());
        ok.then_some(token)
    }

    pub(crate) fn text(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for HfToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HfToken(hidden)")
    }
}

impl Drop for HfToken {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.0).into_bytes();
        bytes.fill(0);
        std::hint::black_box(&bytes);
    }
}

/// What a model can be used for, as Studio's inventory says.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Capabilities {
    /// Can be trained.
    pub can_train: bool,
    /// Why it cannot be trained.
    pub train_block_reason: Option<String>,
    /// Can be chatted with.
    pub can_chat: bool,
    /// Can be deleted.
    pub can_delete: bool,
    /// Can be downloaded.
    pub can_download: bool,
    /// Needs a quant chosen before it loads.
    pub requires_variant: bool,
    /// Takes a LoRA adapter.
    pub supports_lora: bool,
    /// Reads images.
    pub supports_vision: bool,
}

/// One model on Studio's computer (`GET /api/hub/local`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LocalModel {
    /// Its id.
    pub id: String,
    /// The row's key in the inventory.
    #[serde(default)]
    pub inventory_id: Option<String>,
    /// What to send as `model_path` to load it.
    #[serde(default)]
    pub load_id: Option<String>,
    /// Its name to show.
    pub display_name: String,
    /// Its folder: empty to a key.
    #[serde(default)]
    pub path: String,
    /// Its size on disk.
    #[serde(default)]
    pub size_bytes: u64,
    /// `gguf`, `safetensors` and others.
    #[serde(default)]
    pub model_format: Option<String>,
    /// Where Studio found it: `hf_cache`, `models_dir`, `lmstudio`,
    /// `ollama`, `unsloth` and others.
    pub source: String,
    /// Its Hugging Face id, when known.
    #[serde(default)]
    pub model_id: Option<String>,
    /// What it is for: text, image, audio and others.
    #[serde(default)]
    pub task: Option<String>,
    /// What it can be used for.
    #[serde(default)]
    pub capabilities: Capabilities,
    /// A download that has not finished.
    #[serde(default)]
    pub partial: bool,
}

/// `GET /api/hub/local`, `/api/hub/unsloth-models`, `/api/models/local`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LocalModels {
    /// The models.
    #[serde(default)]
    pub models: Vec<LocalModel>,
}

/// One quant of a GGUF repo.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Quant {
    /// The file.
    pub filename: String,
    /// Its quant, such as `Q4_K_M`.
    pub quant: String,
    /// Its name to show.
    #[serde(default)]
    pub display_label: Option<String>,
    /// Its size.
    #[serde(default)]
    pub size_bytes: u64,
    /// What a download fetches.
    #[serde(default)]
    pub download_size_bytes: u64,
    /// What is left to fetch of a half download (the newer route only).
    #[serde(default)]
    pub download_remaining_bytes: Option<u64>,
    /// Studio's guess of the memory it takes, in GB.
    #[serde(default)]
    pub estimated_resident_gb: Option<f64>,
    /// Downloaded.
    #[serde(default)]
    pub downloaded: bool,
    /// A half download is on disk.
    #[serde(default)]
    pub partial: bool,
    /// Newer weights are online.
    #[serde(default)]
    pub update_available: bool,
    /// The download's handle for delete, while Studio runs.
    #[serde(default)]
    pub cache_ref: Option<String>,
    /// The context length (the older route only).
    #[serde(default)]
    pub context_length: Option<u64>,
}

/// `GET /api/hub/gguf-variants` and its older twin.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Quants {
    /// The repo.
    pub repo_id: String,
    /// Its quants.
    #[serde(default)]
    pub variants: Vec<Quant>,
    /// It reads images.
    #[serde(default)]
    pub has_vision: bool,
    /// The quant Studio suggests.
    #[serde(default)]
    pub default_variant: Option<String>,
    /// Whether Studio can load it at all.
    #[serde(default)]
    pub loadable: Option<bool>,
    /// The model's context length (the older route only).
    #[serde(default)]
    pub context_length: Option<u64>,
}

impl Quants {
    /// The quant called `quant`.
    #[must_use]
    pub fn find(&self, quant: &str) -> Option<&Quant> {
        self.variants.iter().find(|v| v.quant == quant)
    }
}

/// How a download fetches files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    /// Studio picks.
    Auto,
    /// Hugging Face's Xet.
    Xet,
    /// Plain HTTP, which can resume but not fetch a file over 50 GB.
    Http,
}

/// `POST /api/hub/download`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DownloadRequest {
    /// The Hugging Face repo.
    pub repo_id: String,
    /// The quant, for a GGUF repo: without it Studio downloads everything
    /// but the GGUF files.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gguf_variant: Option<String>,
    /// How to fetch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport_mode: Option<Transport>,
    /// The installed copy to update: its path or `ref:` handle.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update_cache_path: Option<String>,
}

/// The answer to [`DownloadRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DownloadStarted {
    /// `repo::quant`.
    pub job_key: String,
    /// The job's state.
    pub state: String,
    /// Whether a download started or was joined: false means nothing
    /// started, though the status is 202.
    pub accepted: bool,
    /// It joined one already running.
    #[serde(default)]
    pub attached: bool,
    /// The job's generation, for a cancel that cannot stop a newer job.
    pub generation: u64,
    /// How it fetches.
    #[serde(default)]
    pub transport: Option<String>,
}

/// `POST /api/hub/download/cancel`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CancelDownload {
    /// The repo.
    pub repo_id: String,
    /// The quant.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gguf_variant: Option<String>,
    /// The job to stop, from [`DownloadStarted::generation`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
}

/// A download job's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloadState {
    /// None running: also what an unknown repo reads.
    Idle,
    /// Fetching.
    Running,
    /// Stopping.
    Cancelling,
    /// Stopped.
    Cancelled,
    /// Done.
    Complete,
    /// Failed.
    Error,
    /// A state a newer Studio sends.
    #[serde(other)]
    Unknown,
}

impl DownloadState {
    /// Whether the job has ended.
    #[must_use]
    pub const fn is_over(self) -> bool {
        matches!(
            self,
            Self::Idle | Self::Cancelled | Self::Complete | Self::Error
        )
    }
}

/// `GET /api/hub/download-status`; the cancel answers with the state too.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DownloadStatus {
    /// The state.
    pub state: DownloadState,
    /// Why it failed.
    #[serde(default)]
    pub error: Option<String>,
    /// The job's generation.
    #[serde(default)]
    pub generation: u64,
    /// A higher attempt means a file started again: bytes can go down.
    #[serde(default)]
    pub attempt: u64,
}

/// The answer to a cancel.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CancelAnswer {
    /// `repo::quant`.
    pub job_key: String,
    /// `cancelling` at first: poll until `cancelled`.
    pub state: String,
}

/// `GET /api/hub/gguf-download-progress` and `/api/hub/download-progress`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DownloadProgress {
    /// Bytes fetched.
    #[serde(default)]
    pub downloaded_bytes: u64,
    /// Bytes in finished files.
    #[serde(default)]
    pub completed_bytes: u64,
    /// The bytes expected.
    #[serde(default)]
    pub expected_bytes: u64,
    /// 0 to 1; stops at 0.99 until the files are checked on disk.
    #[serde(default)]
    pub progress: f64,
    /// Every file is on disk and checked.
    #[serde(default)]
    pub complete_on_disk: bool,
    /// False: the bytes are unknown, not zero.
    #[serde(default = "yes")]
    pub cache_measured: bool,
}

const fn yes() -> bool {
    true
}

impl DownloadProgress {
    /// The share done, 0 to 1, when known: `None` while Studio could not
    /// measure it.
    #[must_use]
    pub fn fraction(&self) -> Option<f64> {
        if self.complete_on_disk {
            Some(1.0)
        } else if self.cache_measured {
            Some(self.progress.clamp(0.0, 1.0))
        } else {
            None
        }
    }
}

/// One download in [`ActiveDownloads`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ActiveDownload {
    /// The repo.
    #[serde(default)]
    pub repo_id: Option<String>,
    /// The quant.
    #[serde(default)]
    pub variant: Option<String>,
    /// The state.
    pub state: String,
    /// The job's generation.
    #[serde(default)]
    pub generation: u64,
    /// A model load owns it: cancel the load instead.
    #[serde(default)]
    pub load_attached: Option<bool>,
}

/// `GET /api/hub/active-downloads`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ActiveDownloads {
    /// The downloads running now.
    #[serde(default)]
    pub downloads: Vec<ActiveDownload>,
}

/// `GET /api/hub/transport-status`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TransportStatus {
    /// A half download is on disk.
    pub has_partial: bool,
    /// How it was being fetched.
    #[serde(default)]
    pub last_transport: Option<String>,
    /// It can go on from where it stopped.
    pub resumable: bool,
}

/// One downloaded repo, GGUF or not.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CachedRepo {
    /// The repo.
    pub repo_id: String,
    /// Its size on disk.
    #[serde(default)]
    pub size_bytes: u64,
    /// The handle for delete, while Studio runs.
    #[serde(default)]
    pub cache_ref: Option<String>,
    /// What to send to load it.
    #[serde(default)]
    pub load_id: Option<String>,
    /// A half download.
    #[serde(default)]
    pub partial: Option<bool>,
    /// What it is for.
    #[serde(default)]
    pub task: Option<String>,
}

/// `GET /api/hub/cached-gguf` and `/api/hub/cached-models`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Cached {
    /// The repos.
    #[serde(default)]
    pub cached: Vec<CachedRepo>,
    /// False: the look was not finished, so a missing repo may still be
    /// there.
    #[serde(default = "yes")]
    pub scan_confirmed: bool,
}

/// A shared part a model needs.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Companion {
    /// Its repo.
    pub repo_id: String,
    /// Its size.
    #[serde(default)]
    pub size_bytes: u64,
    /// The models that need it.
    #[serde(default)]
    pub needed_by: Vec<String>,
}

/// `POST /api/hub/delete-impact`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DeleteImpact {
    /// The repo.
    pub repo_id: String,
    /// The quant.
    #[serde(default)]
    pub variant: Option<String>,
    /// What the delete frees.
    #[serde(default)]
    pub reclaimed_bytes: u64,
    /// Shared parts deleted with it.
    #[serde(default)]
    pub freeable_companions: Vec<Companion>,
    /// Shared parts kept for other models.
    #[serde(default)]
    pub retained_companions: Vec<Companion>,
    /// Why it cannot be deleted now, such as a load or a download.
    #[serde(default)]
    pub blocked_by: Vec<String>,
}

/// Which download to delete or price: the repo, a quant, and the row's
/// `cache_ref` (without it Studio takes the active copy).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CachedTarget {
    /// The repo.
    pub repo_id: String,
    /// One quant only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    /// The row's `cache_ref`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_path: Option<String>,
}

#[derive(Serialize)]
struct DeleteCachedBody<'a> {
    #[serde(flatten)]
    target: &'a CachedTarget,
    only_if_orphan: bool,
}

/// `DELETE /api/hub/delete-cached`, `/api/hub/engram-table`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Deleted {
    /// `deleted`.
    pub status: String,
    /// The repo.
    pub repo_id: String,
}

/// A model outside the Hugging Face cache, by its listed `load_id` or id:
/// a key sees no path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LocalTarget {
    /// Its path, or its `ref:` handle.
    pub path: String,
    /// Its id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// One extra folder Studio looks in for models.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ScanFolder {
    /// Its id.
    pub id: u64,
    /// Its path: empty to a key.
    #[serde(default)]
    pub path: String,
    /// When it was added.
    #[serde(default)]
    pub created_at: String,
    /// Its sub-folders too.
    #[serde(default)]
    pub recursive: bool,
    /// `ok`, or why it cannot be read.
    #[serde(default)]
    pub status: String,
}

/// `POST /api/hub/scan-folders`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AddScanFolder {
    /// The folder on Studio's computer.
    pub path: String,
    /// Its sub-folders too.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recursive: Option<bool>,
}

/// `POST /api/hub/token/validate`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenState {
    /// No token was sent.
    Missing,
    /// Hugging Face took it.
    Valid,
    /// Hugging Face refused it.
    Invalid,
    /// Asked too often: wait.
    RateLimited,
    /// Hugging Face could not be asked.
    Unavailable,
    /// A state a newer Studio sends.
    #[serde(other)]
    Unknown,
}

/// The answer to a token check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct TokenCheck {
    /// What Hugging Face said.
    pub status: TokenState,
    /// How long to wait when rate limited.
    #[serde(default)]
    pub retry_after_seconds: Option<u64>,
}

/// `GET /api/hub/checkpoint-update`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CheckpointUpdate {
    /// The repo.
    pub repo_id: String,
    /// Newer weights are online.
    #[serde(default)]
    pub update_available: bool,
}

/// ModelScope's two kinds of repo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoKind {
    /// Models.
    Models,
    /// Datasets.
    Datasets,
}

impl RepoKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Models => "models",
            Self::Datasets => "datasets",
        }
    }
}

/// A ModelScope search: in Hugging Face's form; the next page's address
/// comes in the answer's `Link` header.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelScopeSearch {
    /// Words to look for.
    pub search: Option<String>,
    /// One owner's repos.
    pub author: Option<String>,
    /// A task, such as `text-generation`.
    pub pipeline_tag: Option<String>,
    /// The order, such as `downloads`.
    pub sort: Option<String>,
    /// The page, from 1.
    pub page: Option<u32>,
}

/// One ModelScope repo: `kind`, `owner/name`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Repo<'a> {
    /// Models or datasets.
    pub kind: RepoKind,
    /// The owner.
    pub owner: &'a str,
    /// The name.
    pub name: &'a str,
}

impl Client {
    /// `GET /api/hub/local`: every model on Studio's computer, from every
    /// place Studio looks.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key.
    pub fn hub_local(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::HubLocal, key, &[], Query::new())
    }

    /// `GET /api/hub/unsloth-models`: models trained or exported in Studio.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_local`].
    pub fn hub_unsloth_models(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::HubUnslothModels, key, &[], Query::new())
    }

    /// `GET /api/hub/gguf-variants`: a GGUF repo's quants, each with its
    /// size and whether it is downloaded. `offline` reads only what is on
    /// disk.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_local`], and [`BuildRefused::BadPart`] for an empty
    /// repo.
    pub fn hub_gguf_variants(
        &self,
        key: &ApiKey,
        repo: &str,
        offline: bool,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().text("repo_id", repo).flag("offline", offline);
        self.read_at(Route::HubGgufVariants, key, &[], query)
    }

    /// `POST /api/hub/download`: starts a download, or joins one running.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_local`], and [`BuildRefused::BadPart`] for an empty
    /// repo.
    pub fn hub_download(
        &self,
        key: &ApiKey,
        download: &DownloadRequest,
    ) -> Result<Request, BuildRefused> {
        if download.repo_id.trim().is_empty() {
            return Err(BuildRefused::BadPart);
        }
        self.send_json(Route::HubDownload, key, &[], download)
    }

    /// `GET /api/hub/download-status` for a repo and, for GGUF, its quant.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_gguf_variants`].
    pub fn hub_download_status(
        &self,
        key: &ApiKey,
        repo: &str,
        quant: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new()
            .text("repo_id", repo)
            .opt("gguf_variant", quant);
        self.read_at(Route::HubDownloadStatus, key, &[], query)
    }

    /// `GET /api/hub/gguf-download-progress` for one quant; `expected` is
    /// the quant's [`Quant::download_size_bytes`].
    ///
    /// # Errors
    ///
    /// As [`Client::hub_gguf_variants`].
    pub fn hub_gguf_progress(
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
        self.read_at(Route::HubGgufProgress, key, &[], query)
    }

    /// `GET /api/hub/download-progress` for a whole model.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_gguf_variants`].
    pub fn hub_download_progress(
        &self,
        key: &ApiKey,
        repo: &str,
        expected: u64,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new()
            .text("repo_id", repo)
            .num("expected_bytes", Some(expected));
        self.read_at(Route::HubDownloadProgress, key, &[], query)
    }

    /// `POST /api/hub/download/cancel`. Studio answers `cancelling`; poll
    /// the status until `cancelled`. 409 means a model load owns the
    /// download: unload or cancel the load instead.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_download`].
    pub fn hub_download_cancel(
        &self,
        key: &ApiKey,
        cancel: &CancelDownload,
    ) -> Result<Request, BuildRefused> {
        if cancel.repo_id.trim().is_empty() {
            return Err(BuildRefused::BadPart);
        }
        self.send_json(Route::HubDownloadCancel, key, &[], cancel)
    }

    /// `GET /api/hub/active-downloads`, of one repo when given.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_local`].
    pub fn hub_active_downloads(
        &self,
        key: &ApiKey,
        repo: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().opt("repo_id", repo);
        self.read_at(Route::HubActiveDownloads, key, &[], query)
    }

    /// `GET /api/hub/transport-status`: whether a half download can resume.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_gguf_variants`].
    pub fn hub_transport_status(
        &self,
        key: &ApiKey,
        repo: &str,
        quant: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new()
            .text("repo_id", repo)
            .opt("gguf_variant", quant);
        self.read_at(Route::HubTransportStatus, key, &[], query)
    }

    /// `GET /api/hub/cached-gguf`.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_local`].
    pub fn hub_cached_gguf(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::HubCachedGguf, key, &[], Query::new())
    }

    /// `GET /api/hub/cached-models`.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_local`].
    pub fn hub_cached_models(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::HubCachedModels, key, &[], Query::new())
    }

    /// `GET /api/hub/checkpoint-update` for a downloaded full checkpoint.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_gguf_variants`].
    pub fn hub_checkpoint_update(&self, key: &ApiKey, repo: &str) -> Result<Request, BuildRefused> {
        let query = Query::new().text("repo_id", repo);
        self.read_at(Route::HubCheckpointUpdate, key, &[], query)
    }

    /// `POST /api/hub/delete-impact`: ask this before a delete.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_download`].
    pub fn hub_delete_impact(
        &self,
        key: &ApiKey,
        target: &CachedTarget,
    ) -> Result<Request, BuildRefused> {
        if target.repo_id.trim().is_empty() {
            return Err(BuildRefused::BadPart);
        }
        self.send_json(Route::HubDeleteImpact, key, &[], target)
    }

    /// `DELETE /api/hub/delete-cached`, a DELETE with a JSON body. With
    /// `only_if_orphan` Studio refuses (409) when a model needs it again.
    /// Studio refuses while it is loaded or downloading.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_download`].
    pub fn hub_delete_cached(
        &self,
        key: &ApiKey,
        target: &CachedTarget,
        only_if_orphan: bool,
    ) -> Result<Request, BuildRefused> {
        if target.repo_id.trim().is_empty() {
            return Err(BuildRefused::BadPart);
        }
        let body = DeleteCachedBody {
            target,
            only_if_orphan,
        };
        self.send_json(Route::HubDeleteCached, key, &[], &body)
    }

    /// `DELETE /api/hub/engram-table`: one Engram lookup table of a repo.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_download`].
    pub fn hub_engram_delete(
        &self,
        key: &ApiKey,
        repo: &str,
        precision: &str,
    ) -> Result<Request, BuildRefused> {
        if repo.trim().is_empty() || precision.trim().is_empty() {
            return Err(BuildRefused::BadPart);
        }
        let body = serde_json::json!({ "repo_id": repo, "precision": precision });
        self.send_json(Route::HubEngramDelete, key, &[], &body)
    }

    /// `DELETE /api/hub/local/delete`: a model outside the Hugging Face
    /// cache.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_download`].
    pub fn hub_local_delete(
        &self,
        key: &ApiKey,
        target: &LocalTarget,
    ) -> Result<Request, BuildRefused> {
        if target.path.trim().is_empty() {
            return Err(BuildRefused::BadPart);
        }
        self.send_json(Route::HubLocalDelete, key, &[], target)
    }

    /// `POST /api/hub/local/reveal`: opens the file manager on the computer
    /// Studio runs on, not this one.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_local_delete`].
    pub fn hub_local_reveal(
        &self,
        key: &ApiKey,
        target: &LocalTarget,
    ) -> Result<Request, BuildRefused> {
        if target.path.trim().is_empty() {
            return Err(BuildRefused::BadPart);
        }
        self.send_json(Route::HubLocalReveal, key, &[], target)
    }

    /// `GET /api/hub/models-folder`: its path comes back empty to a key.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_local`].
    pub fn hub_models_folder(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::HubModelsFolder, key, &[], Query::new())
    }

    /// `GET /api/hub/hidden-models`.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_local`].
    pub fn hub_hidden_models(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::HubHiddenModels, key, &[], Query::new())
    }

    /// `GET /api/hub/orphan-companions`.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_local`].
    pub fn hub_orphans(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::HubOrphans, key, &[], Query::new())
    }

    /// `GET /api/hub/scan-folders`.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_local`].
    pub fn hub_scan_folders(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::HubScanFolders, key, &[], Query::new())
    }

    /// `POST /api/hub/scan-folders`: a folder on Studio's computer.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_local_delete`].
    pub fn hub_scan_folder_add(
        &self,
        key: &ApiKey,
        folder: &AddScanFolder,
    ) -> Result<Request, BuildRefused> {
        if folder.path.trim().is_empty() {
            return Err(BuildRefused::BadPart);
        }
        self.send_json(Route::HubScanFolderAdd, key, &[], folder)
    }

    /// `DELETE /api/hub/scan-folders/{folder_id}`: the files stay.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_local`].
    pub fn hub_scan_folder_remove(&self, key: &ApiKey, id: u64) -> Result<Request, BuildRefused> {
        let id = id.to_string();
        self.read_at(
            Route::HubScanFolderRemove,
            key,
            &[("folder_id", &id)],
            Query::new(),
        )
    }

    /// `GET /api/hub/sdxl-checkpoint`: whether a `.safetensors` file in a
    /// repo loads as an SDXL image model; answers `true` or `false`.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_gguf_variants`].
    pub fn hub_sdxl_checkpoint(
        &self,
        key: &ApiKey,
        repo: &str,
        file: &str,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().text("repo_id", repo).text("filename", file);
        self.read_at(Route::HubSdxlCheckpoint, key, &[], query)
    }

    /// `POST /api/hub/token/validate`: checks `token` with Hugging Face.
    /// The token goes in its header, never in the body or the address.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_local`].
    pub fn hub_token_validate(
        &self,
        key: &ApiKey,
        token: &HfToken,
    ) -> Result<Request, BuildRefused> {
        Ok(self
            .call(Route::HubTokenValidate, Some(key), &[], Query::new(), None)?
            .with_hf_token(token))
    }

    /// `GET /api/hub/proxy/{path}`: a read through the Hugging Face mirror
    /// Studio was set to use; `path` starts with the mirror's tag from
    /// [`crate::api::Health`]. Studio answers 409 for a stale tag.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_gguf_variants`].
    pub fn hub_proxy(&self, key: &ApiKey, path: &str) -> Result<Request, BuildRefused> {
        Ok(self
            .read_at(Route::HubProxy, key, &[("path", path)], Query::new())?
            .accepting("*/*"))
    }

    /// `HEAD /api/hub/proxy/{path}`.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_proxy`].
    pub fn hub_proxy_head(&self, key: &ApiKey, path: &str) -> Result<Request, BuildRefused> {
        Ok(self
            .read_at(Route::HubProxyHead, key, &[("path", path)], Query::new())?
            .accepting("*/*"))
    }

    /// `GET /api/hub/modelscope/`: 200 when Studio can reach ModelScope,
    /// 503 when not. No key.
    #[must_use]
    pub fn modelscope_ping(&self) -> Request {
        self.no_key(Route::ModelScopePing, &[])
    }

    /// `HEAD /api/hub/modelscope/`. No key.
    #[must_use]
    pub fn modelscope_ping_head(&self) -> Request {
        self.no_key(Route::ModelScopePingHead, &[])
    }

    /// `GET /api/hub/modelscope/api/{kinds}`: a search.
    ///
    /// # Errors
    ///
    /// As [`Client::hub_gguf_variants`], for an empty word.
    pub fn modelscope_search(
        &self,
        key: &ApiKey,
        kind: RepoKind,
        search: &ModelScopeSearch,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new()
            .opt("search", search.search.as_deref())
            .opt("author", search.author.as_deref())
            .opt("pipeline_tag", search.pipeline_tag.as_deref())
            .opt("sort", search.sort.as_deref())
            .num("p", search.page);
        self.read_at(
            Route::ModelScopeSearch,
            key,
            &[("kinds", kind.as_str())],
            query,
        )
    }

    fn repo_call(
        &self,
        route: Route,
        key: &ApiKey,
        repo: Repo<'_>,
        more: &[(&str, &str)],
    ) -> Result<Request, BuildRefused> {
        let mut params = vec![
            ("kinds", repo.kind.as_str()),
            ("owner", repo.owner),
            ("name", repo.name),
        ];
        params.extend_from_slice(more);
        self.read_at(route, key, &params, Query::new())
    }

    /// `GET /api/hub/modelscope/api/{kinds}/{owner}/{name}`.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::BadPart`] for an empty owner or name.
    pub fn modelscope_repo(&self, key: &ApiKey, repo: Repo<'_>) -> Result<Request, BuildRefused> {
        self.repo_call(Route::ModelScopeRepo, key, repo, &[])
    }

    /// `GET .../auth-check`: 200 when the repo exists.
    ///
    /// # Errors
    ///
    /// As [`Client::modelscope_repo`].
    pub fn modelscope_auth_check(
        &self,
        key: &ApiKey,
        repo: Repo<'_>,
    ) -> Result<Request, BuildRefused> {
        self.repo_call(Route::ModelScopeAuthCheck, key, repo, &[])
    }

    /// `GET .../revision/{revision}`.
    ///
    /// # Errors
    ///
    /// As [`Client::modelscope_repo`].
    pub fn modelscope_revision(
        &self,
        key: &ApiKey,
        repo: Repo<'_>,
        revision: &str,
    ) -> Result<Request, BuildRefused> {
        self.repo_call(
            Route::ModelScopeRevision,
            key,
            repo,
            &[("revision", revision)],
        )
    }

    /// `GET .../tree/{revision}`, or `.../tree/{revision}/{path}` for one
    /// folder.
    ///
    /// # Errors
    ///
    /// As [`Client::modelscope_repo`].
    pub fn modelscope_tree(
        &self,
        key: &ApiKey,
        repo: Repo<'_>,
        revision: &str,
        folder: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        match folder {
            Some(path) => self.repo_call(
                Route::ModelScopeTreePath,
                key,
                repo,
                &[("revision", revision), ("path", path)],
            ),
            None => self.repo_call(Route::ModelScopeTree, key, repo, &[("revision", revision)]),
        }
    }

    /// `POST .../paths-info/{revision}`: the size and hash of `paths`, sent
    /// as a form.
    ///
    /// # Errors
    ///
    /// As [`Client::modelscope_repo`], and for no paths.
    pub fn modelscope_paths_info(
        &self,
        key: &ApiKey,
        repo: Repo<'_>,
        revision: &str,
        paths: &[String],
    ) -> Result<Request, BuildRefused> {
        if paths.is_empty() {
            return Err(BuildRefused::BadPart);
        }
        let mut request = self.repo_call(
            Route::ModelScopePathsInfo,
            key,
            repo,
            &[("revision", revision)],
        )?;
        // A form with one `paths` field for each file, as Hugging Face's
        // own client sends it.
        let body: Vec<String> = paths
            .iter()
            .map(|path| format!("paths={}", crate::decision::query_escape(path)))
            .collect();
        request.body = Some(body.join("&").into_bytes());
        request.headers.push((
            "Content-Type",
            "application/x-www-form-urlencoded".to_owned(),
        ));
        Ok(request)
    }

    /// `GET /api/hub/modelscope/{owner}/{name}` or `.../datasets/...`: a
    /// redirect to the repo's ModelScope page. No key.
    ///
    /// # Errors
    ///
    /// As [`Client::modelscope_repo`].
    pub fn modelscope_page(&self, repo: Repo<'_>) -> Result<Request, BuildRefused> {
        let route = match repo.kind {
            RepoKind::Models => Route::ModelScopeModelPage,
            RepoKind::Datasets => Route::ModelScopeDatasetPage,
        };
        self.call(
            route,
            None,
            &[("owner", repo.owner), ("name", repo.name)],
            Query::new(),
            None,
        )
        .map(|r| r.accepting("text/html"))
    }

    /// `GET` (or with `head`, `HEAD`) of a repo file through Studio:
    /// `.../resolve/{revision}/{path}`. Studio relays a small file and
    /// redirects to ModelScope for the rest. No key.
    ///
    /// # Errors
    ///
    /// As [`Client::modelscope_repo`].
    pub fn modelscope_file(
        &self,
        repo: Repo<'_>,
        revision: &str,
        path: &str,
        head: bool,
    ) -> Result<Request, BuildRefused> {
        let route = match (repo.kind, head) {
            (RepoKind::Models, false) => Route::ModelScopeModelFile,
            (RepoKind::Models, true) => Route::ModelScopeModelFileHead,
            (RepoKind::Datasets, false) => Route::ModelScopeDatasetFile,
            (RepoKind::Datasets, true) => Route::ModelScopeDatasetFileHead,
        };
        self.call(
            route,
            None,
            &[
                ("owner", repo.owner),
                ("name", repo.name),
                ("revision", revision),
                ("path", path),
            ],
            Query::new(),
            None,
        )
        .map(|r| r.accepting("*/*"))
    }

    /// A request to a route that takes no key.
    pub(crate) fn no_key(&self, route: Route, params: &[(&str, &str)]) -> Request {
        match self.call(route, None, params, Query::new(), None) {
            Ok(request) => request,
            Err(_) => unreachable!("a route without a key or parameters"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_never_prints_and_refuses_what_a_header_cannot_hold() {
        let token = HfToken::new("hf_secret123".to_owned()).unwrap();
        assert_eq!(format!("{token:?}"), "HfToken(hidden)");
        assert!(HfToken::new(String::new()).is_none());
        assert!(HfToken::new("hf has space".to_owned()).is_none());
        assert!(HfToken::new("x".repeat(513)).is_none());
    }

    #[test]
    fn progress_is_unknown_until_measured() {
        let mut progress = DownloadProgress {
            downloaded_bytes: 0,
            completed_bytes: 0,
            expected_bytes: 10,
            progress: 0.0,
            complete_on_disk: false,
            cache_measured: false,
        };
        assert_eq!(progress.fraction(), None);
        progress.cache_measured = true;
        progress.progress = 0.99;
        assert_eq!(progress.fraction(), Some(0.99));
        progress.complete_on_disk = true;
        assert_eq!(progress.fraction(), Some(1.0));
    }
}
