//! What the user chooses about the recording, kept in the workspace.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::Path;

use flinttrade_core::codes::Exchange;
use flinttrade_feed::model::{Detail, InstrumentId};
use flinttrade_feed::subscribe::{Mode, check_limits, key_for};
use serde_json::{Map, Value, json};

/// The settings' file in the workspace.
pub const SETTINGS_FILE: &str = "recorder.json";

/// The smallest size limit: a gigabyte, more than a busy day of quotes.
pub const LEAST_LIMIT_BYTES: u64 = 1_000_000_000;

const DEFAULT_LIMIT_BYTES: u64 = 20_000_000_000;

/// The user's choices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Whether prices are recorded. On at first.
    pub enabled: bool,
    /// The most disk space the recordings may take.
    pub limit_bytes: u64,
    /// What is recorded even when no screen shows it, each with its detail.
    pub instruments: BTreeMap<InstrumentId, Detail>,
}

impl Default for Settings {
    fn default() -> Self {
        let instruments = [
            (Exchange::NseIndex, "Nifty 50"),
            (Exchange::NseIndex, "Nifty Bank"),
            (Exchange::NseIndex, "India VIX"),
            (Exchange::BseIndex, "SENSEX"),
        ]
        .into_iter()
        .filter_map(|(exchange, token)| InstrumentId::new(exchange, token).ok())
        .map(|instrument| (instrument, Detail::Last))
        .collect();
        Self {
            enabled: true,
            limit_bytes: DEFAULT_LIMIT_BYTES,
            instruments,
        }
    }
}

/// A setting that cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsError {
    /// The file could not be read.
    File(String),
    /// It is not an object holding at least one setting.
    Shape,
    /// A name FlintTrade does not know.
    Unknown(String),
    /// `enabled` is not true or false.
    Enabled,
    /// `limit_bytes` is not a whole number of at least
    /// [`LEAST_LIMIT_BYTES`].
    Limit,
    /// `instruments` names one FlintTrade or the broker does not know, a
    /// detail that is not `last`, `greeks` or `depth`, or more than one
    /// connection holds.
    Instruments,
}

impl std::error::Error for SettingsError {}

impl std::fmt::Display for SettingsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::File(why) => write!(f, "The recorder's settings could not be read: {why}"),
            Self::Shape => f.write_str("Send enabled, limit_bytes or instruments."),
            Self::Unknown(name) => write!(f, "{name:?} is not a setting of the recorder."),
            Self::Enabled => f.write_str("enabled must be true or false."),
            Self::Limit => write!(
                f,
                "limit_bytes must be a whole number of at least {LEAST_LIMIT_BYTES}."
            ),
            Self::Instruments => f.write_str(
                "instruments must name what the broker serves, each with last, greeks or depth.",
            ),
        }
    }
}

impl Settings {
    /// These settings with the ones in `change` in their place.
    ///
    /// # Errors
    ///
    /// [`SettingsError`] for the first that cannot be used.
    pub fn changed(&self, change: &Value) -> Result<Self, SettingsError> {
        let change = change
            .as_object()
            .filter(|change| !change.is_empty())
            .ok_or(SettingsError::Shape)?;
        let mut next = self.clone();
        for (name, value) in change {
            match name.as_str() {
                "enabled" => next.enabled = value.as_bool().ok_or(SettingsError::Enabled)?,
                "limit_bytes" => {
                    next.limit_bytes = value
                        .as_u64()
                        .filter(|bytes| *bytes >= LEAST_LIMIT_BYTES)
                        .ok_or(SettingsError::Limit)?;
                }
                "instruments" => {
                    next.instruments = value
                        .as_object()
                        .and_then(instruments)
                        .ok_or(SettingsError::Instruments)?;
                }
                _ => return Err(SettingsError::Unknown(name.clone())),
            }
        }
        Ok(next)
    }

    /// As JSON: the file, and the first part of the route's answer.
    #[must_use]
    pub fn json(&self) -> Value {
        let instruments: Map<String, Value> = self
            .instruments
            .iter()
            .map(|(instrument, detail)| (instrument.to_string(), json!(detail.code())))
            .collect();
        json!({
            "enabled": self.enabled,
            "limit_bytes": self.limit_bytes,
            "instruments": instruments,
        })
    }

    /// The settings in the file at `path`; the defaults when there is none.
    ///
    /// # Errors
    ///
    /// When it cannot be read or holds something else.
    pub(super) fn read(path: &Path) -> Result<Self, SettingsError> {
        let text = match fs::read(path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(SettingsError::File(error.to_string())),
        };
        let value = serde_json::from_slice(&text)
            .map_err(|error| SettingsError::File(error.to_string()))?;
        Self::default().changed(&value)
    }

    /// Replaces the file at `path` in one step.
    pub(super) fn write(&self, path: &Path) -> io::Result<()> {
        let new = path.with_extension("json.new");
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&new)?;
        file.write_all(format!("{:#}\n", self.json()).as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&new, path)
    }
}

/// The instruments and details `value` names; `None` when one does not read,
/// the broker does not serve one, or one connection could not hold them.
fn instruments(value: &Map<String, Value>) -> Option<BTreeMap<InstrumentId, Detail>> {
    let mut named = BTreeMap::new();
    let mut keys = BTreeMap::new();
    for (instrument, detail) in value {
        let instrument: InstrumentId = instrument.parse().ok()?;
        let detail = Detail::from_code(detail.as_str()?)?;
        keys.insert(key_for(&instrument).ok()?, Mode::for_detail(detail));
        named.insert(instrument, detail);
    }
    check_limits(&keys).ok()?;
    Some(named)
}
