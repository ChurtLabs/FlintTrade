//! Where the workspace lives, resolved exactly as
//! `flinttrade_core.workspace.workspace_dir` resolves it.

use std::env;
use std::path::{Path, PathBuf};

use crate::swap;

/// The workspace directory could not be resolved.
#[derive(Debug, thiserror::Error)]
pub enum WorkspaceError {
    /// No home directory to put the default workspace in.
    #[error("no home directory: set FLINTTRADE_WORKSPACE_DIR or FLINTTRADE_HOME")]
    NoHome,
    /// The directory could not be made absolute.
    #[error("cannot resolve the workspace path {path}: {source}")]
    Resolve {
        /// The path that was being resolved.
        path: PathBuf,
        /// What went wrong.
        source: std::io::Error,
    },
}

/// A FlintTrade workspace: the directory holding the vault, the databases,
/// the settings and the market data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workspace {
    root: PathBuf,
}

impl Workspace {
    /// Use `root` as the workspace. Relative paths are made absolute against
    /// the current directory; the directory need not exist yet.
    ///
    /// # Errors
    ///
    /// When the current directory cannot be read.
    pub fn at(root: impl AsRef<Path>) -> Result<Self, WorkspaceError> {
        let root = root.as_ref();
        let root = std::path::absolute(root).map_err(|source| WorkspaceError::Resolve {
            path: root.to_path_buf(),
            source,
        })?;
        Ok(Self { root })
    }

    /// Resolve the active workspace in the backend's order:
    /// `FLINTTRADE_WORKSPACE_DIR`, then `FLINTTRADE_HOME`, then the platform
    /// default (`~/.flinttrade` on Linux, `~/Library/Application
    /// Support/flinttrade` on macOS, `%APPDATA%\flinttrade` on Windows).
    ///
    /// # Errors
    ///
    /// When neither variable is set and there is no home directory.
    pub fn resolve() -> Result<Self, WorkspaceError> {
        let var = |name: &str| env::var_os(name).filter(|value| !value.is_empty());
        if let Some(dir) = var("FLINTTRADE_WORKSPACE_DIR").or_else(|| var("FLINTTRADE_HOME")) {
            return Self::at(expand_user(PathBuf::from(dir)));
        }
        Self::at(default_home(var("APPDATA"))?)
    }

    /// The workspace directory.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// A path inside the workspace.
    #[must_use]
    pub fn join(&self, relative: impl AsRef<Path>) -> PathBuf {
        self.root.join(relative)
    }

    /// The directory installers and the state of an update are kept in,
    /// `<workspace>/updates`.
    #[must_use]
    pub fn updates_dir(&self) -> PathBuf {
        self.root.join(UPDATES_DIR)
    }

    /// Whether a backup waits to be put back at the next start, or a restore
    /// was cut off and is to be undone then.
    #[must_use]
    pub fn restore_waits(&self) -> bool {
        let root = self.root.canonicalize();
        self.join(BACKUPS_DIR)
            .join(WAITING_LIST)
            .symlink_metadata()
            .is_ok()
            || root.is_ok_and(|root| swap::marker(&root).symlink_metadata().is_ok())
    }

    /// The directory snapshots are kept in, `<workspace>/snapshots`.
    #[must_use]
    pub fn snapshots_dir(&self) -> PathBuf {
        self.root.join(SNAPSHOTS_DIR)
    }
}

/// The layout of the workspace's files. Raise it when a version writes a file
/// the version before cannot read: going back a version then brings the older
/// files back too.
///
/// 2: `master_password` may name an entry in the system keychain.
pub const DATA_FORMAT: u32 = 2;

/// The snapshots directory's name inside the workspace.
pub(crate) const SNAPSHOTS_DIR: &str = "snapshots";
/// The backups directory's name inside the workspace.
pub(crate) const BACKUPS_DIR: &str = "backups";
/// What in it says that a restore waits for the next start.
pub(crate) const WAITING_LIST: &str = "waiting.json";
/// The updates directory's name inside the workspace.
pub(crate) const UPDATES_DIR: &str = "updates";
/// The folder of the optional Python download for scripts. It can be
/// downloaded again, so neither a snapshot nor a backup copies it.
pub const PYTHON_BOX_DIR: &str = "python-box";

pub(crate) fn home_dir() -> Option<PathBuf> {
    // Python's Path.home(): HOME on POSIX, USERPROFILE on Windows.
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

pub(crate) fn expand_user(path: PathBuf) -> PathBuf {
    match path.strip_prefix("~") {
        Ok(rest) => home_dir().map_or(path.clone(), |home| home.join(rest)),
        Err(_) => path,
    }
}

fn default_home(appdata: Option<std::ffi::OsString>) -> Result<PathBuf, WorkspaceError> {
    if cfg!(windows) {
        if let Some(appdata) = appdata {
            return Ok(PathBuf::from(appdata).join("flinttrade"));
        }
        return Ok(home_dir()
            .ok_or(WorkspaceError::NoHome)?
            .join("AppData")
            .join("Roaming")
            .join("flinttrade"));
    }
    let home = home_dir().ok_or(WorkspaceError::NoHome)?;
    if cfg!(target_os = "macos") {
        return Ok(home
            .join("Library")
            .join("Application Support")
            .join("flinttrade"));
    }
    Ok(home.join(".flinttrade"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_roots_become_absolute() {
        let workspace = Workspace::at("some/where").expect("absolute");
        assert!(workspace.root().is_absolute());
        assert!(workspace.root().ends_with("some/where"));
        assert_eq!(
            workspace.snapshots_dir(),
            workspace.root().join("snapshots")
        );
    }

    #[test]
    fn tilde_expands_to_home_only_at_the_start() {
        let plain = PathBuf::from("/srv/flint");
        assert_eq!(expand_user(plain.clone()), plain);
        if let Some(home) = home_dir() {
            assert_eq!(expand_user(PathBuf::from("~/flint")), home.join("flint"));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_default_is_dot_flinttrade() {
        if let Some(home) = home_dir() {
            assert_eq!(default_home(None).expect("home"), home.join(".flinttrade"));
        }
    }
}
