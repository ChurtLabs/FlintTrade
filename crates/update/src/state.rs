//! What the updates folder holds between one run and the next.

use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::machine::Package;

/// The user's choices. Written by the running FlintTrade.
pub(crate) const SETTINGS: &str = "settings.json";
/// The newest release seen. Written by the running FlintTrade.
pub(crate) const FOUND: &str = "found.json";
/// The installers that are ready to use. Written by the running FlintTrade.
pub(crate) const READY: &str = "ready.json";
/// The version that is installed and the one before. Written by the helper.
pub(crate) const INSTALLED: &str = "installed.json";
/// An installation that is going on.
pub(crate) const JOB: &str = "job.json";
/// How the last installation ended. Written by the helper.
pub(crate) const RESULT: &str = "result.json";
/// A new version's word that it runs. Written by the running FlintTrade.
pub(crate) const STARTED: &str = "started.json";
/// The newest rule and charge tables. Written by the running FlintTrade.
pub(crate) const RULES: &str = "rules.json";
/// The safety notices. Written by the running FlintTrade.
pub(crate) const NOTICES: &str = "safety-notices.json";
/// Held by the helper for as long as it works.
pub(crate) const LOCK: &str = "helper.lock";

/// The user's choices about updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// Whether FlintTrade looks for new versions by itself.
    pub look: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self { look: true }
    }
}

/// An installer in the updates folder, proved and ready to use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    /// The version it installs.
    pub version: String,
    /// Its name in the updates folder.
    pub file: String,
    /// Its SHA-256, in lower-case hex.
    pub sha256: String,
}

/// The installed version, and the one the user can go back to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    /// The version that runs.
    pub current: Kept,
    /// The version before it.
    pub before: Kept,
    /// The workspace as the version before left it.
    pub snapshot: String,
    /// The version of the workspace's files that the version before reads.
    pub data_format: u32,
}

/// How far an installation has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Waiting for FlintTrade to close, then saving the workspace.
    Waiting,
    /// The installer is running, or has just run.
    Installing,
    /// Waiting for the new version to say that it runs.
    Starting,
    /// It did not start: the old version and its files are being put back.
    Undoing,
}

/// One installation, a new version or the one before.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    /// What to install.
    pub to: Kept,
    /// The version that runs now, to put back.
    pub from: Kept,
    /// The version of the workspace's files that the running version uses.
    pub data_format: u32,
    /// A snapshot whose files the installed version needs, when it cannot
    /// read today's.
    pub older_files: Option<String>,
    /// How FlintTrade was installed.
    pub package: Package,
    /// The desk's program.
    pub desk: PathBuf,
    /// The workspace.
    pub workspace: PathBuf,
    /// How far it has come.
    pub stage: Stage,
    /// The workspace as it was before the installation.
    pub snapshot: Option<String>,
}

/// How an installation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The wanted version runs.
    Done,
    /// It did not start, so the version before runs again, with its files.
    PutBack,
    /// Nothing was changed.
    Unchanged,
    /// Neither version could be started; the user has to install one.
    NeedsHelp,
}

/// The last installation, for the screen that tells the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Result {
    /// The version that was wanted.
    pub wanted: String,
    /// The version that was running.
    pub from: String,
    /// How it ended.
    pub outcome: Outcome,
    /// What went wrong, if anything.
    pub why: Option<String>,
    /// Something the user should know although it worked.
    pub note: Option<String>,
}

/// A version's word that it runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Started {
    pub version: String,
    pub data_format: u32,
}

/// Read one of the files; `None` when it is not there or cannot be used.
pub(crate) fn read<T: DeserializeOwned>(dir: &Path, name: &str) -> Option<T> {
    serde_json::from_slice(&fs::read(dir.join(name)).ok()?).ok()
}

/// Write one of the files whole, or leave it as it was.
pub(crate) fn write<T: Serialize>(dir: &Path, name: &str, value: &T) -> io::Result<()> {
    let partial = dir.join(format!("{name}.partial"));
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(&partial)?;
    file.write_all(&serde_json::to_vec_pretty(value)?)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&partial, dir.join(name))
}

/// Remove one of the files, if it is there.
pub(crate) fn clear(dir: &Path, name: &str) -> io::Result<()> {
    match fs::remove_file(dir.join(name)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
