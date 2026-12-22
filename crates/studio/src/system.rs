//! Studio's version, its own update check, and its readings of the computer
//! it runs on: processor, memory, disk and graphics cards.
//!
//! The shapes come from `studio/backend/main.py` (`/api/system`,
//! `/api/system/disk`, `/api/system/gpu-visibility`, `/api/system/hardware`,
//! `/api/studio/*`), `routes/system_live.py`, `routes/llama_compat.py`
//! (`/version`), `routes/unsloth_instance.py` (`/v1/unsloth/capabilities`),
//! `routes/auth.py` and `models/auth.py` (`/api/auth/status`,
//! `/api/auth/model-access`), `utils/update_status.py`,
//! `utils/release_notes.py` and `hub/schemas/downloads.py` at
//! [`crate::pin::UNSLOTH_COMMIT`]. Each type carries the fields FlintTrade
//! shows or decides on; Studio adds fields often, and unknown ones are
//! ignored. A figure Studio could not read comes back `null`, which stays
//! `None` here and is shown as unknown, never as zero.
//!
//! Studio can say whether a newer release exists, but no route installs
//! one: the user updates Studio with its own installer.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::pin::{STUDIO_RELEASE, UNSLOTH_VERSION};

/// `GET /version`: Studio's release. An inference-only key reaches it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Version {
    /// `v0.1.940-beta`, `dev`, or `GitHub <branch>`.
    pub version: String,
}

/// What `object` says in [`Capabilities`].
pub const CAPABILITIES_OBJECT: &str = "unsloth.instance.capabilities";

/// `GET /v1/unsloth/capabilities`: the handshake one Studio makes with
/// another.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Capabilities {
    /// [`CAPABILITIES_OBJECT`].
    pub object: String,
    /// The handshake's version, 1 at the pin.
    pub protocol_version: u32,
    /// Studio's release.
    pub studio_version: String,
    /// What the server offers.
    #[serde(default)]
    pub capabilities: CapabilityFlags,
}

/// The flags in [`Capabilities`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
pub struct CapabilityFlags {
    /// Whether Studio's server tools (web, Python, terminal) are on.
    /// FlintTrade sends `enable_tools: false` with every chat either way.
    #[serde(default)]
    pub tools: bool,
}

/// `GET /api/auth/status`, which needs no key: whether Studio has been set
/// up and how it signs in.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AuthStatus {
    /// Whether an account exists.
    pub initialized: bool,
    /// `single` or `multi`.
    #[serde(default)]
    pub login_mode: Option<String>,
    /// False once Studio has managed accounts besides the owner.
    #[serde(default)]
    pub full_access: Option<bool>,
    /// Whether the seeded password must still be changed in Studio's own
    /// window. Keys work meanwhile.
    pub requires_password_change: bool,
    /// Seconds until Studio shuts itself down for keeping the seeded
    /// password, when it will.
    #[serde(default)]
    pub bootstrap_deadline_seconds: Option<u64>,
}

/// `POST /api/auth/model-access`: which of the models named this account
/// may use. Always all of them for the owner.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ModelAccess {
    /// The names allowed, in the order sent.
    pub allowed: Vec<String>,
}

/// `GET /api/system`'s processor.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Cpu {
    /// Logical cores.
    #[serde(default)]
    pub logical_count: Option<u32>,
    /// Physical cores.
    #[serde(default)]
    pub physical_count: Option<u32>,
    /// How busy, 0 to 100.
    #[serde(default)]
    pub usage_percent: Option<f64>,
}

/// `GET /api/system`'s memory, in GiB as Studio counts it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Memory {
    /// In all.
    pub total_gb: f64,
    /// Free to use.
    pub available_gb: f64,
    /// In use, 0 to 100.
    pub percent_used: f64,
    /// Studio's own process, MB.
    #[serde(default)]
    pub process_used_mb: Option<u64>,
}

/// A disk reading, in GB of 10^9 bytes as Studio counts it. `None` means
/// Studio could not tell.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Disk {
    /// In all.
    #[serde(default)]
    pub total_gb: Option<f64>,
    /// Free.
    #[serde(default)]
    pub free_gb: Option<f64>,
    /// In use, 0 to 100.
    #[serde(default)]
    pub percent_used: Option<f64>,
}

impl Disk {
    /// Whether the reading says anything: `/api/system` writes zeros when
    /// it could not read the disk.
    #[must_use]
    pub fn is_known(&self) -> bool {
        self.total_gb.is_some_and(|t| t > 0.0) && self.free_gb.is_some()
    }
}

/// `GET /api/system/disk`: free space where model downloads land, the
/// tightest of the volumes they go to. A key gets the path empty.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DownloadDisk {
    /// The space.
    #[serde(flatten)]
    pub disk: Disk,
}

/// One graphics card, as `/api/system` reads it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct GpuReading {
    /// Its index on the computer.
    #[serde(default)]
    pub index: Option<u32>,
    /// Its name.
    #[serde(default)]
    pub name: Option<String>,
    /// Its memory, GB.
    #[serde(default)]
    pub memory_total_gb: Option<f64>,
    /// Memory in use, GB; `None` when Studio cannot tell.
    #[serde(default)]
    pub vram_used_gb: Option<f64>,
    /// Memory free, GB; `None` when Studio cannot tell.
    #[serde(default)]
    pub vram_free_gb: Option<f64>,
    /// How busy, 0 to 100.
    #[serde(default)]
    pub gpu_utilization_pct: Option<f64>,
    /// Its temperature, °C.
    #[serde(default)]
    pub temperature_c: Option<f64>,
    /// Power drawn, W.
    #[serde(default)]
    pub power_draw_w: Option<f64>,
}

/// The cards Studio can use, under `gpu` in `/api/system` and as the whole
/// answer of `/api/system/gpu-visibility`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Gpus {
    /// Whether there is a card Studio can use.
    #[serde(default)]
    pub available: bool,
    /// `cuda`, `rocm`, `xpu`, `mlx`, `vulkan` or `cpu`.
    #[serde(default)]
    pub backend: Option<String>,
    /// The cards.
    #[serde(default)]
    pub devices: Vec<GpuReading>,
}

/// `GET /api/system`: the computer Studio runs on.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SystemInfo {
    /// The operating system, as Python names it.
    pub platform: String,
    /// What Studio computes on: `cuda`, `rocm`, `xpu`, `mlx` or `cpu`.
    #[serde(default)]
    pub device_backend: Option<String>,
    /// The processor.
    pub cpu: Cpu,
    /// The memory.
    pub memory: Memory,
    /// The system disk.
    pub disk: Disk,
    /// The disk models download to, when it is another volume.
    #[serde(default)]
    pub models_disk: Option<Disk>,
    /// The cards training and PyTorch use.
    pub gpu: Gpus,
    /// The cards llama.cpp uses, when they differ.
    #[serde(default)]
    pub inference_gpu: Option<Gpus>,
    /// `torch`, `transformers`, ... and their versions.
    #[serde(default)]
    pub ml_packages: BTreeMap<String, String>,
    /// Whether models can be exported here.
    #[serde(default)]
    pub export_supported: Option<bool>,
    /// Why not, when not.
    #[serde(default)]
    pub export_unsupported_message: Option<String>,
}

/// `GET /api/system/hardware`'s card summary.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct GpuSummary {
    /// The main card's name.
    #[serde(default)]
    pub gpu_name: Option<String>,
    /// Its memory, GB.
    #[serde(default)]
    pub vram_total_gb: Option<f64>,
    /// Its free memory, GB.
    #[serde(default)]
    pub vram_free_gb: Option<f64>,
}

/// `GET /api/system/hardware`: the main card and the versions of the
/// software Studio runs on.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SystemHardware {
    /// The main card.
    pub gpu: GpuSummary,
    /// What Studio computes on.
    #[serde(default)]
    pub device_backend: Option<String>,
    /// `unsloth`, `torch`, `transformers`, `mlx`, `cuda`, `rocm`, `xpu`:
    /// `None` for what is not installed.
    #[serde(default)]
    pub versions: BTreeMap<String, Option<String>>,
    /// The llama.cpp build, with `include_details` only.
    #[serde(default)]
    pub llama_cpp: Option<String>,
}

/// `GET /api/system/live`'s processor.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LiveCpu {
    /// The processor's name.
    #[serde(default)]
    pub name: Option<String>,
    /// Its temperature, °C, where the system tells.
    #[serde(default)]
    pub temperature_c: Option<f64>,
    /// Each core's use since the last reading, 0 to 100.
    #[serde(default)]
    pub per_core_percent: Option<Vec<f64>>,
}

/// `GET /api/system/live`: rates since the previous reading. The first
/// call only takes a baseline, so its rates are `None`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SystemLive {
    /// Seconds since the previous reading; `None` on the first.
    #[serde(default)]
    pub interval_s: Option<f64>,
    /// The processor.
    pub cpu: LiveCpu,
    /// Software versions.
    #[serde(default)]
    pub software: BTreeMap<String, serde_json::Value>,
}

impl SystemLive {
    /// Whether this reading has rates, not only the baseline.
    #[must_use]
    pub const fn has_rates(&self) -> bool {
        self.interval_s.is_some()
    }
}

/// `GET /api/studio/update-status`, and `GET /api/studio/install-source`
/// in the same shape without the online check.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UpdateStatus {
    /// The Unsloth package version running.
    pub current_version: String,
    /// The newest on PyPI, when Studio looked and could tell.
    #[serde(default)]
    pub latest_version: Option<String>,
    /// Whether that is newer.
    #[serde(default)]
    pub update_available: bool,
    /// `pypi`, `docker`, `editable`, `local_repo`, `unknown`, ...
    pub install_source: String,
    /// Why there is no answer: `disabled`, `offline`, `local_source`, ...
    #[serde(default)]
    pub reason: Option<String>,
    /// What went wrong, when something did.
    #[serde(default)]
    pub error: Option<String>,
}

/// `GET /api/studio/release-notes?version=`: the newest release's notes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ReleaseNotes {
    /// The version asked about, echoed.
    pub version: String,
    /// The notes, in Markdown, cut by Studio when long.
    #[serde(default)]
    pub markdown: Option<String>,
    /// The release's tag.
    #[serde(default)]
    pub tag: Option<String>,
    /// Whether the release published notes.
    #[serde(default)]
    pub matched: bool,
    /// What went wrong, when something did.
    #[serde(default)]
    pub error: Option<String>,
}

/// Whether Studio takes `version` in a release-notes query
/// (`^[0-9A-Za-z][0-9A-Za-z.!+-]{0,63}$` and a version shape).
#[must_use]
pub fn is_version_query(version: &str) -> bool {
    let bytes = version.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes.len() <= 64
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'!' | b'+' | b'-'))
        && bytes.iter().any(u8::is_ascii_digit)
}

/// One download method in [`TransportCapabilities`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Transport {
    /// Whether it works here.
    pub available: bool,
    /// Why not.
    #[serde(default)]
    pub reason: Option<String>,
}

/// `GET /api/studio/download-transport-capabilities`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TransportCapabilities {
    /// Plain https downloads.
    pub http: Transport,
    /// Hugging Face's Xet downloads.
    pub xet: Transport,
    /// What `auto` picks: `xet` or `http`.
    pub auto_resolves_to: String,
    /// Whether a broken download picks up where it stopped.
    #[serde(default)]
    pub partials_resumable: bool,
    /// Whether a speed limit is set.
    #[serde(default)]
    pub speed_limited: bool,
}

/// How the Studio connected compares with the release FlintTrade's client
/// was written for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinMatch {
    /// The pinned release ([`STUDIO_RELEASE`], or the package
    /// [`UNSLOTH_VERSION`]).
    Same,
    /// Another release: it may answer differently.
    Other {
        /// What Studio said it is.
        release: String,
    },
    /// A build from source (`dev`, `GitHub main`): no release to compare.
    Source {
        /// What Studio said it is.
        release: String,
    },
    /// Studio did not say: the answer came without a key, or without the
    /// versions.
    Unknown,
}

impl PinMatch {
    /// Compares Studio's `studio_version` and package `version` with the
    /// pin. Either matching is enough: a release built from a tag says its
    /// tag, an install from PyPI says its package version.
    #[must_use]
    pub fn of(studio_version: Option<&str>, package_version: Option<&str>) -> Self {
        let studio = studio_version.map(str::trim).filter(|s| !s.is_empty());
        let package = package_version.map(str::trim).filter(|s| !s.is_empty());
        if studio == Some(STUDIO_RELEASE) || package == Some(UNSLOTH_VERSION) {
            return Self::Same;
        }
        match (studio, package) {
            (Some(s), _)
                if s.starts_with('v') && s.as_bytes().get(1).is_some_and(u8::is_ascii_digit) =>
            {
                Self::Other {
                    release: s.to_owned(),
                }
            }
            (Some(s), None) => Self::Source {
                release: s.to_owned(),
            },
            (_, Some(p)) => Self::Other {
                release: p.to_owned(),
            },
            (None, None) => Self::Unknown,
        }
    }

    /// From a health answer made with a key.
    #[must_use]
    pub fn of_health(health: &crate::api::Health) -> Self {
        Self::of(health.studio_version.as_deref(), health.version.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pin_matches_by_tag_or_package() {
        assert_eq!(PinMatch::of(Some(STUDIO_RELEASE), None), PinMatch::Same);
        assert_eq!(PinMatch::of(None, Some(UNSLOTH_VERSION)), PinMatch::Same);
        assert_eq!(
            PinMatch::of(Some("v0.1.941-beta"), Some("2026.12.16")),
            PinMatch::Other {
                release: "v0.1.941-beta".to_owned()
            }
        );
        assert_eq!(
            PinMatch::of(Some("GitHub main"), None),
            PinMatch::Source {
                release: "GitHub main".to_owned()
            }
        );
        assert_eq!(
            PinMatch::of(Some("dev"), Some("2026.12.16")),
            PinMatch::Other {
                release: "2026.12.16".to_owned()
            }
        );
        assert_eq!(PinMatch::of(None, None), PinMatch::Unknown);
        assert_eq!(PinMatch::of(Some(" "), None), PinMatch::Unknown);
    }

    #[test]
    fn version_queries_follow_studios_pattern() {
        assert!(is_version_query("2026.12.16"));
        assert!(is_version_query("v0.1.941-beta"));
        assert!(!is_version_query("latest"));
        assert!(!is_version_query("../etc"));
        assert!(!is_version_query("-1"));
        assert!(!is_version_query(&"1".repeat(65)));
    }

    #[test]
    fn a_zero_disk_is_unknown() {
        let zero = Disk {
            total_gb: Some(0.0),
            free_gb: Some(0.0),
            percent_used: Some(0.0),
        };
        assert!(!zero.is_known());
    }
}
