//! The Studio window's view model: the desk's connection to Unsloth Studio,
//! in words.
//!
//! The user installs and runs Studio with its own installer, on this
//! computer or on another machine, and gives the desk its address and an API
//! key made in Studio. The desk's runner fills a [`StudioStatus`] from its
//! own state (the address, whether a connection is being checked, how the
//! last check ended) and [`connection_lines`] words it for the Connection
//! tab. This crate does not depend on the Studio crate, so the runner maps
//! its own types onto the plain ones here.
//!
//! Read only. Nothing here connects to anything, and no key is ever part of
//! the status.

use crate::system::{Line, Tone};
use crate::words::studio as w;

/// Why an address was refused, before anything was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressFault {
    /// Nothing was typed.
    Empty,
    /// Not written as `scheme://host:port`.
    NotAnAddress,
    /// A scheme other than `http` or `https`.
    Scheme,
    /// A user name or password in the address.
    UserInfo,
    /// A path other than `/`.
    Path,
    /// A query.
    Query,
    /// A fragment.
    Fragment,
    /// A host that is not an IP address or a well-formed name.
    Host,
    /// A port that is not a number from 1 to 65535.
    Port,
    /// An address no server listens on.
    Unusable,
    /// Plain `http` with a host name other than `localhost`.
    HttpName,
    /// Plain `http` outside this computer and the private ranges.
    HttpPublic,
}

impl AddressFault {
    /// The reason, as a short phrase after "Address refused: ".
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Empty => w::ADDRESS_EMPTY,
            Self::NotAnAddress => w::ADDRESS_NOT_AN_ADDRESS,
            Self::Scheme => w::ADDRESS_SCHEME,
            Self::UserInfo => w::ADDRESS_USER_INFO,
            Self::Path => w::ADDRESS_PATH,
            Self::Query => w::ADDRESS_QUERY,
            Self::Fragment => w::ADDRESS_FRAGMENT,
            Self::Host => w::ADDRESS_HOST,
            Self::Port => w::ADDRESS_PORT,
            Self::Unusable => w::ADDRESS_UNUSABLE,
            Self::HttpName => w::ADDRESS_HTTP_NAME,
            Self::HttpPublic => w::ADDRESS_HTTP_PUBLIC,
        }
    }
}

/// Why the key was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyFault {
    /// No key was typed.
    Missing,
    /// What was typed is not a Studio key.
    NotAKey,
    /// Studio did not accept it.
    Refused,
    /// Studio took it, but it is inference only: it cannot read the
    /// computer, load models or train.
    InferenceOnly,
    /// The example's placeholder key was pasted, not a real one.
    Placeholder,
}

impl KeyFault {
    /// The words for it, a whole sentence.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Missing => w::KEY_MISSING,
            Self::NotAKey => w::KEY_NOT_A_KEY,
            Self::Refused => w::KEY_REFUSED_DETAIL,
            Self::InferenceOnly => w::KEY_INFERENCE_ONLY,
            Self::Placeholder => w::KEY_PLACEHOLDER,
        }
    }
}

/// Why Studio could not be reached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreachable {
    /// Nothing answered at the address, or not in time.
    NoAnswer,
    /// Something answered, but not Studio.
    NotStudio,
    /// The encrypted connection could not be made: the certificate is not
    /// trusted, or the server does not speak https.
    Secure,
    /// Studio answered with an error.
    Failed,
}

impl Unreachable {
    /// The words for it, a whole sentence.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::NoAnswer => w::UNREACHABLE_NO_ANSWER,
            Self::NotStudio => w::UNREACHABLE_NOT_STUDIO,
            Self::Secure => w::UNREACHABLE_SECURE,
            Self::Failed => w::UNREACHABLE_FAILED,
        }
    }
}

/// Where the desk's connection to Studio stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Connection {
    /// No key held: never connected, or disconnected.
    #[default]
    NotConnected,
    /// Checking the address and the key.
    Connecting,
    /// Studio answered and took the key.
    Connected,
    /// The address was refused before anything was sent.
    AddressRefused(AddressFault),
    /// The key was refused, by the desk or by Studio. The desk holds no key.
    KeyRefused(KeyFault),
    /// Studio could not be reached. The desk holds no key.
    Unreachable(Unreachable),
}

/// How the Studio connected compares with the release the desk was
/// written for.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Release {
    /// The same release.
    Same,
    /// Another release, as Studio names it.
    Other(String),
    /// A build from source (`dev`, `GitHub main`).
    Source(String),
    /// Studio did not say.
    #[default]
    Unknown,
}

/// Whether Studio is ready, as `/api/health` says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HealthReading {
    /// `healthy`.
    pub healthy: bool,
    /// Still detecting the hardware: whether it can train is not known yet.
    pub detecting: bool,
    /// It can chat but not train, with Studio's reason (`no_gpu`, ...).
    pub chat_only: Option<String>,
    /// Studio's own tools are paused.
    pub tools_paused: bool,
}

/// One graphics card, as Studio reads it. `None` is unknown, never zero.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GpuLine {
    /// Its name.
    pub name: String,
    /// Its memory, GB.
    pub total_gb: Option<f64>,
    /// Memory in use, GB.
    pub used_gb: Option<f64>,
    /// How busy, 0 to 100.
    pub busy_pct: Option<f64>,
    /// Its temperature, °C.
    pub temperature_c: Option<f64>,
}

/// What the desk last read from the connected Studio: its release, its
/// health and the computer it runs on.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StudioReading {
    /// The release Studio says it is, with the package version.
    pub release: Option<String>,
    /// How that compares with the pin.
    pub compared: Release,
    /// Its health.
    pub health: HealthReading,
    /// The operating system.
    pub platform: Option<String>,
    /// What it computes on: `cuda`, `cpu`, ...
    pub backend: Option<String>,
    /// Logical processor cores.
    pub cores: Option<u32>,
    /// How busy the processor is, 0 to 100.
    pub cpu_pct: Option<f64>,
    /// Memory free and in all, GB.
    pub memory_gb: Option<(f64, f64)>,
    /// Disk free and in all, GB; `None` when Studio could not read it.
    pub disk_gb: Option<(f64, f64)>,
    /// The cards Studio can use.
    pub gpus: Vec<GpuLine>,
    /// The settings that bear on the decision model and back-tests; `None`
    /// when Studio would not say (a managed account, an older Studio).
    pub settings: Option<SettingsReading>,
}

/// Studio's own settings that bear on the decision model and on back-tests,
/// as read with the full key. The desk changes none of them: they are
/// changed in Unsloth Studio's own Settings.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SettingsReading {
    /// How many models may stay loaded: `off`, `fit` or `always`.
    pub multi_model: Option<String>,
    /// The share of graphics memory models may use, 0 to 1.
    pub vram_share: Option<f64>,
    /// Seconds after which an idle chat model is unloaded; 0 is never.
    pub idle_unload_seconds: Option<u64>,
    /// Whether Studio loads the model a request names.
    pub loads_by_request: Option<bool>,
    /// Whether Studio puts today's date into chat prompts.
    pub date_in_chats: Option<bool>,
}

/// Everything the Connection tab shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StudioStatus {
    /// Where the connection stands.
    pub connection: Connection,
    /// The address connected to, or last tried, as the desk writes it.
    pub address: Option<String>,
    /// Whether that address is `https`.
    pub encrypted: bool,
    /// The release the desk's client was written for, `2026.12.14`.
    pub version: String,
    /// Its commit, in full.
    pub commit: String,
    /// What was read from Studio while connected.
    pub reading: Option<StudioReading>,
}

fn line(label: &'static str, value: impl Into<String>, tone: Tone) -> Line {
    Line {
        label,
        value: value.into(),
        detail: None,
        tone,
    }
}

fn with_detail(mut l: Line, detail: &str) -> Line {
    l.detail = Some(detail.to_owned());
    l
}

/// The status line: Not connected, Connecting, Connected, Address refused
/// with its reason, Key refused or Studio not reachable, with why.
#[must_use]
pub fn status_line(connection: Connection) -> Line {
    match connection {
        Connection::NotConnected => with_detail(
            line(w::STATUS, w::NOT_CONNECTED, Tone::Plain),
            w::NOT_CONNECTED_DETAIL,
        ),
        Connection::Connecting => line(w::STATUS, w::CONNECTING, Tone::Plain),
        Connection::Connected => line(w::STATUS, w::CONNECTED, Tone::Good),
        Connection::AddressRefused(fault) => {
            line(w::STATUS, w::address_refused(fault.label()), Tone::Bad)
        }
        Connection::KeyRefused(fault) => {
            with_detail(line(w::STATUS, w::KEY_REFUSED, Tone::Bad), fault.label())
        }
        Connection::Unreachable(why) => {
            with_detail(line(w::STATUS, w::UNREACHABLE, Tone::Bad), why.label())
        }
    }
}

/// The Connection tab's lines, in order: the status, the address with
/// whether the key travels encrypted, where the key is kept, and the release
/// the desk was written for.
#[must_use]
pub fn connection_lines(status: &StudioStatus) -> Vec<Line> {
    let mut lines = vec![status_line(status.connection)];
    if let Some(address) = &status.address {
        let detail = if status.encrypted {
            w::ENCRYPTED
        } else {
            w::NOT_ENCRYPTED
        };
        lines.push(with_detail(
            line(w::ADDRESS, address.clone(), Tone::Plain),
            detail,
        ));
    }
    let key = if status.connection == Connection::Connected {
        line(w::KEY, w::KEY_HELD, Tone::Good)
    } else {
        line(w::KEY, w::KEY_NONE, Tone::Plain)
    };
    lines.push(with_detail(key, w::KEY_DETAIL));
    lines.push(with_detail(
        line(
            w::VERSION,
            w::version(&status.version, &status.commit),
            Tone::Plain,
        ),
        w::VERSION_DETAIL,
    ));
    if status.connection == Connection::Connected
        && let Some(reading) = &status.reading
    {
        lines.extend(reading_lines(reading));
    }
    lines
}

/// The lines for what was read from Studio: its release against the pin,
/// its health, the computer, and one line for each graphics card.
#[must_use]
pub fn reading_lines(reading: &StudioReading) -> Vec<Line> {
    let mut lines = Vec::new();
    let release = reading
        .release
        .clone()
        .unwrap_or_else(|| w::UNKNOWN.to_owned());
    lines.push(match &reading.compared {
        Release::Same => with_detail(
            line(w::STUDIO_RELEASE, release, Tone::Good),
            w::RELEASE_SAME,
        ),
        Release::Other(_) => with_detail(
            line(w::STUDIO_RELEASE, release, Tone::Warn),
            w::RELEASE_OTHER,
        ),
        Release::Source(_) => with_detail(
            line(w::STUDIO_RELEASE, release, Tone::Warn),
            w::RELEASE_SOURCE,
        ),
        Release::Unknown => line(w::STUDIO_RELEASE, release, Tone::Plain),
    });
    let h = &reading.health;
    lines.push(if !h.healthy {
        line(w::HEALTH, w::HEALTH_NOT_READY, Tone::Bad)
    } else if h.detecting {
        with_detail(
            line(w::HEALTH, w::HEALTH_READY, Tone::Good),
            w::HEALTH_DETECTING,
        )
    } else if let Some(reason) = &h.chat_only {
        with_detail(
            line(w::HEALTH, w::HEALTH_CHAT_ONLY, Tone::Warn),
            &w::chat_only(reason),
        )
    } else if h.tools_paused {
        with_detail(
            line(w::HEALTH, w::HEALTH_READY, Tone::Good),
            w::TOOLS_PAUSED,
        )
    } else {
        line(w::HEALTH, w::HEALTH_READY, Tone::Good)
    });
    lines.push(with_detail(
        line(
            w::COMPUTER,
            w::computer(reading.platform.as_deref(), reading.cores, reading.cpu_pct),
            Tone::Plain,
        ),
        &w::memory_and_disk(reading.memory_gb, reading.disk_gb),
    ));
    if reading.gpus.is_empty() {
        let on = reading.backend.as_deref().unwrap_or("cpu");
        lines.push(with_detail(
            line(w::GPU, w::NO_GPU, Tone::Plain),
            &w::computes_on(on),
        ));
    }
    for gpu in &reading.gpus {
        lines.push(with_detail(
            line(w::GPU, gpu.name.clone(), Tone::Plain),
            &w::gpu(gpu.used_gb, gpu.total_gb, gpu.busy_pct, gpu.temperature_c),
        ));
    }
    if let Some(settings) = &reading.settings {
        lines.extend(settings_lines(settings));
    }
    lines
}

/// The lines for Studio's own settings that bear on the decision model:
/// how models are kept, idle unloading, and the date in chat prompts. Idle
/// unloading and loading by request can drop the decision model, so they
/// are a warning; the date in prompts is one for back-tests through chat.
#[must_use]
pub fn settings_lines(settings: &SettingsReading) -> Vec<Line> {
    let mut lines = Vec::new();
    if settings.multi_model.is_some() || settings.vram_share.is_some() {
        lines.push(with_detail(
            line(
                w::MODELS_KEPT,
                w::models_kept(settings.multi_model.as_deref(), settings.vram_share),
                Tone::Plain,
            ),
            w::SETTINGS_IN_STUDIO,
        ));
    }
    if settings.idle_unload_seconds.is_some() || settings.loads_by_request.is_some() {
        let idle = settings.idle_unload_seconds.unwrap_or(0);
        let by_request = settings.loads_by_request.unwrap_or(false);
        let tone = if idle > 0 || by_request {
            Tone::Warn
        } else {
            Tone::Good
        };
        lines.push(with_detail(
            line(w::UNLOADING, w::unloading(idle, by_request), tone),
            if tone == Tone::Warn {
                w::UNLOADING_WARN
            } else {
                w::SETTINGS_IN_STUDIO
            },
        ));
    }
    if let Some(on) = settings.date_in_chats {
        lines.push(if on {
            with_detail(
                line(w::DATE_IN_CHATS, w::ON, Tone::Warn),
                w::DATE_IN_CHATS_ON,
            )
        } else {
            line(w::DATE_IN_CHATS, w::OFF, Tone::Plain)
        });
    }
    lines
}

/// What the Connection tab's buttons may do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Buttons {
    /// Connect (or connect again with what is typed) is allowed.
    pub connect: bool,
    /// Disconnect is allowed.
    pub disconnect: bool,
    /// Open Studio in the browser is allowed.
    pub open: bool,
    /// Reading Studio's health and the computer again is allowed.
    pub refresh: bool,
}

/// Which buttons are live: Connect whenever no check is running,
/// Disconnect and the browser only while connected.
#[must_use]
pub const fn buttons(connection: Connection) -> Buttons {
    let connected = matches!(connection, Connection::Connected);
    Buttons {
        connect: !matches!(connection, Connection::Connecting),
        disconnect: connected,
        open: connected,
        refresh: connected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status() -> StudioStatus {
        StudioStatus {
            connection: Connection::Connected,
            address: Some("http://127.0.0.1:8888".to_owned()),
            encrypted: false,
            version: "2026.12.14".to_owned(),
            commit: "01bb3ee8504b776179b984d7db728372f96187ae".to_owned(),
            reading: None,
        }
    }

    fn reading() -> StudioReading {
        StudioReading {
            release: Some("v0.1.940-beta (2026.12.14)".to_owned()),
            compared: Release::Same,
            health: HealthReading {
                healthy: true,
                ..HealthReading::default()
            },
            platform: Some("Windows-11".to_owned()),
            backend: Some("cuda".to_owned()),
            cores: Some(16),
            cpu_pct: Some(7.5),
            memory_gb: Some((19.4, 31.9)),
            disk_gb: Some((412.8, 1000.2)),
            gpus: vec![GpuLine {
                name: "NVIDIA GeForce RTX 3070".to_owned(),
                total_gb: Some(8.0),
                used_gb: Some(2.41),
                busy_pct: Some(12.0),
                temperature_c: Some(48.0),
            }],
            settings: None,
        }
    }

    #[test]
    fn studios_settings_show_after_the_cards_and_warn_where_they_can_drop_a_model() {
        let settings = SettingsReading {
            multi_model: Some("off".to_owned()),
            vram_share: Some(0.97),
            idle_unload_seconds: Some(0),
            loads_by_request: Some(false),
            date_in_chats: Some(true),
        };
        let r = StudioReading {
            settings: Some(settings.clone()),
            ..reading()
        };
        let lines = reading_lines(&r);
        let labels: Vec<_> = lines.iter().map(|l| l.label).collect();
        assert_eq!(
            labels[labels.len() - 3..],
            [w::MODELS_KEPT, w::UNLOADING, w::DATE_IN_CHATS]
        );
        let n = lines.len();
        assert_eq!(lines[n - 3].value, "One at a time · 97% of graphics memory");
        assert_eq!(lines[n - 2].tone, Tone::Good);
        assert_eq!(lines[n - 2].value, "Never");
        assert_eq!(lines[n - 1].tone, Tone::Warn);
        let idle = settings_lines(&SettingsReading {
            idle_unload_seconds: Some(600),
            loads_by_request: Some(true),
            ..settings.clone()
        });
        assert_eq!(idle[1].tone, Tone::Warn);
        assert_eq!(
            idle[1].value,
            "After 10 min idle · loads the model a request names"
        );
        assert_eq!(idle[1].detail.as_deref(), Some(w::UNLOADING_WARN));
        assert!(settings_lines(&SettingsReading::default()).is_empty());
        let off = settings_lines(&SettingsReading {
            date_in_chats: Some(false),
            ..SettingsReading::default()
        });
        assert_eq!(off[0].value, w::OFF);
    }

    #[test]
    fn a_reading_shows_the_release_health_computer_and_card() {
        let s = StudioStatus {
            reading: Some(reading()),
            ..status()
        };
        let lines = connection_lines(&s);
        let labels: Vec<_> = lines.iter().map(|l| l.label).collect();
        assert_eq!(
            labels,
            [
                w::STATUS,
                w::ADDRESS,
                w::KEY,
                w::VERSION,
                w::STUDIO_RELEASE,
                w::HEALTH,
                w::COMPUTER,
                w::GPU
            ]
        );
        assert_eq!(lines[4].tone, Tone::Good);
        assert_eq!(lines[5].value, w::HEALTH_READY);
        assert_eq!(lines[6].value, "Windows-11, 16 cores, 8% busy");
        assert_eq!(
            lines[6].detail.as_deref(),
            Some("Memory 19.4 GB free of 31.9 GB · Disk 412.8 GB free of 1000.2 GB")
        );
        assert_eq!(lines[7].value, "NVIDIA GeForce RTX 3070");
        assert_eq!(
            lines[7].detail.as_deref(),
            Some("Memory 2.4 GB of 8.0 GB in use · 12% busy · 48 °C")
        );
        // Nothing read is shown until connected.
        let gone = StudioStatus {
            connection: Connection::NotConnected,
            ..s
        };
        assert_eq!(connection_lines(&gone).len(), 4);
    }

    #[test]
    fn unknown_figures_say_unknown_and_another_release_warns() {
        let mut r = reading();
        r.compared = Release::Other("v0.1.950-beta".to_owned());
        r.health.chat_only = Some("no_gpu".to_owned());
        r.disk_gb = None;
        r.gpus[0].used_gb = None;
        r.gpus[0].busy_pct = None;
        r.gpus[0].temperature_c = None;
        let lines = reading_lines(&r);
        assert_eq!(lines[0].tone, Tone::Warn);
        assert_eq!(lines[0].detail.as_deref(), Some(w::RELEASE_OTHER));
        assert_eq!(lines[1].value, w::HEALTH_CHAT_ONLY);
        assert_eq!(lines[1].tone, Tone::Warn);
        assert!(
            lines[2]
                .detail
                .as_deref()
                .unwrap()
                .ends_with("Disk unknown")
        );
        assert_eq!(
            lines[3].detail.as_deref(),
            Some("Memory in use unknown of 8.0 GB")
        );
        r.gpus.clear();
        r.backend = Some("cpu".to_owned());
        let lines = reading_lines(&r);
        assert_eq!(lines[3].value, w::NO_GPU);
        r.health.healthy = false;
        assert_eq!(reading_lines(&r)[1].tone, Tone::Bad);
    }

    #[test]
    fn lines_come_in_order() {
        let lines = connection_lines(&status());
        let labels: Vec<_> = lines.iter().map(|l| l.label).collect();
        assert_eq!(labels, [w::STATUS, w::ADDRESS, w::KEY, w::VERSION]);
        assert_eq!(lines[0].value, w::CONNECTED);
        assert_eq!(lines[0].tone, Tone::Good);
        assert_eq!(lines[1].detail.as_deref(), Some(w::NOT_ENCRYPTED));
        assert_eq!(lines[2].value, w::KEY_HELD);
        assert_eq!(lines[3].value, "2026.12.14 (01bb3ee)");
    }

    #[test]
    fn no_address_no_address_line_and_no_key() {
        let s = StudioStatus {
            connection: Connection::NotConnected,
            address: None,
            ..status()
        };
        let lines = connection_lines(&s);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].value, w::NOT_CONNECTED);
        assert_eq!(lines[1].value, w::KEY_NONE);
        let https = StudioStatus {
            encrypted: true,
            ..status()
        };
        assert_eq!(
            connection_lines(&https)[1].detail.as_deref(),
            Some(w::ENCRYPTED)
        );
    }

    #[test]
    fn each_state_says_what_happened() {
        for (connection, value, tone) in [
            (Connection::NotConnected, w::NOT_CONNECTED, Tone::Plain),
            (Connection::Connecting, w::CONNECTING, Tone::Plain),
            (Connection::Connected, w::CONNECTED, Tone::Good),
            (
                Connection::KeyRefused(KeyFault::Refused),
                w::KEY_REFUSED,
                Tone::Bad,
            ),
            (
                Connection::Unreachable(Unreachable::NoAnswer),
                w::UNREACHABLE,
                Tone::Bad,
            ),
        ] {
            let l = status_line(connection);
            assert_eq!((l.value.as_str(), l.tone), (value, tone), "{connection:?}");
        }
        let refused = status_line(Connection::AddressRefused(AddressFault::HttpPublic));
        assert_eq!(
            refused.value,
            format!("Address refused: {}", w::ADDRESS_HTTP_PUBLIC)
        );
        assert_eq!(refused.tone, Tone::Bad);
        let key = status_line(Connection::KeyRefused(KeyFault::NotAKey));
        assert_eq!(key.detail.as_deref(), Some(w::KEY_NOT_A_KEY));
        let secure = status_line(Connection::Unreachable(Unreachable::Secure));
        assert_eq!(secure.detail.as_deref(), Some(w::UNREACHABLE_SECURE));
    }

    #[test]
    fn every_reason_has_its_own_words() {
        let faults = [
            AddressFault::Empty,
            AddressFault::NotAnAddress,
            AddressFault::Scheme,
            AddressFault::UserInfo,
            AddressFault::Path,
            AddressFault::Query,
            AddressFault::Fragment,
            AddressFault::Host,
            AddressFault::Port,
            AddressFault::Unusable,
            AddressFault::HttpName,
            AddressFault::HttpPublic,
        ];
        let mut seen = std::collections::HashSet::new();
        for fault in faults {
            assert!(seen.insert(fault.label()), "{fault:?}");
            assert!(!fault.label().is_empty());
        }
    }

    #[test]
    fn buttons_follow_the_connection() {
        let connected = buttons(Connection::Connected);
        assert!(connected.connect && connected.disconnect && connected.open && connected.refresh);
        let checking = buttons(Connection::Connecting);
        assert!(!checking.connect && !checking.disconnect && !checking.open);
        for connection in [
            Connection::NotConnected,
            Connection::AddressRefused(AddressFault::Path),
            Connection::KeyRefused(KeyFault::Refused),
            Connection::Unreachable(Unreachable::NotStudio),
        ] {
            let b = buttons(connection);
            assert!(
                b.connect && !b.disconnect && !b.open && !b.refresh,
                "{connection:?}"
            );
        }
    }
}
