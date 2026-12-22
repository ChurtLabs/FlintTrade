//! Studio's serving engines: llama.cpp, which runs GGUF chat models, and
//! the optional engines (vLLM, SGLang, Strata, ExLlamaV3).
//!
//! Every route here goes with the engine key, and the installing ones need
//! the installation's owner. An llama.cpp update or backend switch unloads
//! the running model and loads it again: the desk never offers one in
//! market hours. On a Windows PC with one 8 GB card, llama.cpp with a GGUF
//! quant is the sensible engine; vLLM and SGLang run there only inside
//! Unsloth's own Linux system (WSL).

use serde::{Deserialize, Serialize};

use crate::client::{BuildRefused, Client, Query, Request, Route};
use crate::key::ApiKey;

/// An optional engine's install job.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct EngineJob {
    /// `idle`, `running`, `waiting` (for a restart), `error` and others.
    pub state: String,
    /// The step it is on.
    pub phase: Option<String>,
    /// What it says.
    pub message: String,
}

/// One optional engine (`GET /api/engines`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Engine {
    /// Its id: `vllm`, `sglang`, `strata`, `tabbyapi`.
    pub engine: String,
    /// Its name to show.
    pub name: String,
    /// The version Studio would install.
    #[serde(default)]
    pub version: Option<String>,
    /// The version installed.
    #[serde(default)]
    pub installed_version: Option<String>,
    /// Installed.
    #[serde(default)]
    pub installed: bool,
    /// Serving a model now.
    #[serde(default)]
    pub in_use: bool,
    /// The installed version is the one Studio wants.
    #[serde(default)]
    pub current: bool,
    /// The previous install can come back.
    #[serde(default)]
    pub can_rollback: bool,
    /// Why it cannot run on this computer: read it before installing, as
    /// Studio takes the install and only then fails.
    #[serde(default)]
    pub unsupported_reason: Option<String>,
    /// What an install downloads.
    #[serde(default)]
    pub download_bytes: Option<u64>,
    /// `local` or `wsl`.
    #[serde(default)]
    pub host: Option<String>,
    /// Its install job.
    #[serde(default)]
    pub job: EngineJob,
}

/// The optional engines' ids at the pin.
pub const ENGINES: [&str; 4] = ["vllm", "sglang", "strata", "tabbyapi"];

/// llama.cpp's update or switch job.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LlamaJob {
    /// `idle`, `running`, `success` or `error`.
    pub state: String,
    /// `update` or `switch`.
    pub operation: Option<String>,
    /// What it says.
    pub message: String,
    /// The model must be loaded again.
    pub reload_required: Option<bool>,
    /// Why it failed.
    pub error: Option<String>,
    /// 0 to 1.
    pub progress: Option<f64>,
}

/// `GET /api/llama/update-status`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LlamaUpdateStatus {
    /// Studio can update llama.cpp here.
    pub supported: bool,
    /// A newer llama.cpp, whisper.cpp or audio.cpp exists.
    pub update_available: bool,
    /// The installed release.
    pub installed_tag: Option<String>,
    /// The newest release.
    pub latest_tag: Option<String>,
    /// How old the installed one is.
    pub age_days: Option<u64>,
    /// What the update downloads.
    pub update_size_bytes: Option<u64>,
    /// The job.
    pub job: LlamaJob,
}

/// The answer to an update or a switch: always HTTP 200; read `started`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LlamaAction {
    /// It started.
    pub started: bool,
    /// Why not: `already_running`, `up_to_date`, `custom_path` and others.
    #[serde(default)]
    pub reason: Option<String>,
    /// What Studio says.
    #[serde(default)]
    pub message: Option<String>,
    /// The job.
    #[serde(default)]
    pub job: LlamaJob,
}

/// One change in [`LlamaChangelog`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LlamaChange {
    /// What changed, in a line.
    pub summary: String,
}

/// `GET /api/llama/update-changelog`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct LlamaChangelog {
    /// The tags asked for are still the ones Studio compares.
    pub matched: bool,
    /// The changes.
    pub changes: Vec<LlamaChange>,
    /// How many there are in all.
    pub total_changes: u64,
    /// Why it could not be read.
    pub error: Option<String>,
}

/// llama.cpp's GPU backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    /// Studio picks.
    Auto,
    /// The processor only.
    Cpu,
    /// NVIDIA.
    Cuda,
    /// AMD.
    Rocm,
    /// Any card, through Vulkan.
    Vulkan,
}

/// `GET /api/llama/backend`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct LlamaBackend {
    /// Studio can switch it here.
    pub supported: bool,
    /// Why not.
    pub reason: Option<String>,
    /// The one installed.
    pub backend: Option<String>,
    /// The one asked for.
    pub backend_request: String,
    /// The installed release.
    pub installed_tag: Option<String>,
    /// The job.
    pub job: LlamaJob,
}

fn engine_id(engine: &str) -> Result<&str, BuildRefused> {
    if ENGINES.contains(&engine) {
        Ok(engine)
    } else {
        Err(BuildRefused::BadPart)
    }
}

impl Client {
    /// `GET /api/engines`: poll it while an install runs; there is no
    /// stream.
    ///
    /// # Errors
    ///
    /// [`BuildRefused::KeyTooNarrow`] with the Assistant's key.
    pub fn engines(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::Engines, key, &[], Query::new())
    }

    /// `POST /api/engines/{engine}/install`: with `repair`, a current
    /// engine is installed again too. Studio answers 409 while it is in use.
    ///
    /// # Errors
    ///
    /// As [`Client::engines`], and [`BuildRefused::BadPart`] for an engine
    /// not in [`ENGINES`].
    pub fn engine_install(
        &self,
        key: &ApiKey,
        engine: &str,
        repair: bool,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new().boolean("repair", Some(repair));
        self.call(
            Route::EngineInstall,
            Some(key),
            &[("engine", engine_id(engine)?)],
            query,
            None,
        )
    }

    /// `POST /api/engines/{engine}/cancel`.
    ///
    /// # Errors
    ///
    /// As [`Client::engine_install`].
    pub fn engine_cancel(&self, key: &ApiKey, engine: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::EngineCancel,
            key,
            &[("engine", engine_id(engine)?)],
            Query::new(),
        )
    }

    /// `DELETE /api/engines/{engine}`.
    ///
    /// # Errors
    ///
    /// As [`Client::engine_install`].
    pub fn engine_remove(&self, key: &ApiKey, engine: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::EngineRemove,
            key,
            &[("engine", engine_id(engine)?)],
            Query::new(),
        )
    }

    /// `POST /api/engines/{engine}/rollback`.
    ///
    /// # Errors
    ///
    /// As [`Client::engine_install`].
    pub fn engine_rollback(&self, key: &ApiKey, engine: &str) -> Result<Request, BuildRefused> {
        self.read_at(
            Route::EngineRollback,
            key,
            &[("engine", engine_id(engine)?)],
            Query::new(),
        )
    }

    /// `DELETE /api/engines/wsl/environment`: Windows only. Deletes
    /// Unsloth's own Linux system and every engine inside it.
    ///
    /// # Errors
    ///
    /// As [`Client::engines`].
    pub fn wsl_remove(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::WslRemove, key, &[], Query::new())
    }

    /// `GET /api/llama/update-status`; `force` skips Studio's day-long
    /// cache.
    ///
    /// # Errors
    ///
    /// As [`Client::engines`].
    pub fn llama_update_status(&self, key: &ApiKey, force: bool) -> Result<Request, BuildRefused> {
        let query = Query::new().flag("force_refresh", force);
        self.read_at(Route::LlamaUpdateStatus, key, &[], query)
    }

    /// `POST /api/llama/update`: updates llama.cpp, whisper.cpp and
    /// audio.cpp. It unloads the running chat model first; the desk sends
    /// it only outside market hours.
    ///
    /// # Errors
    ///
    /// As [`Client::engines`].
    pub fn llama_update(&self, key: &ApiKey) -> Result<Request, BuildRefused> {
        self.read_at(Route::LlamaUpdate, key, &[], Query::new())
    }

    /// `GET /api/llama/update-changelog` between the two tags shown.
    ///
    /// # Errors
    ///
    /// As [`Client::engines`].
    pub fn llama_changelog(
        &self,
        key: &ApiKey,
        installed: Option<&str>,
        latest: Option<&str>,
    ) -> Result<Request, BuildRefused> {
        let query = Query::new()
            .opt("installed_tag", installed)
            .opt("latest_tag", latest);
        self.read_at(Route::LlamaChangelog, key, &[], query)
    }

    /// `GET /api/llama/backend`.
    ///
    /// # Errors
    ///
    /// As [`Client::engines`].
    pub fn llama_backend(&self, key: &ApiKey, force: bool) -> Result<Request, BuildRefused> {
        let query = Query::new().flag("force_refresh", force);
        self.read_at(Route::LlamaBackend, key, &[], query)
    }

    /// `POST /api/llama/backend`: switches llama.cpp's backend, which
    /// unloads the running chat model as an update does.
    ///
    /// # Errors
    ///
    /// As [`Client::engines`].
    pub fn llama_backend_switch(
        &self,
        key: &ApiKey,
        backend: Backend,
    ) -> Result<Request, BuildRefused> {
        let body = serde_json::json!({ "backend": backend });
        self.send_json(Route::LlamaBackendSwitch, key, &[], &body)
    }
}
