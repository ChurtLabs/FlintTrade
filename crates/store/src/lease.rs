//! Exclusive ownership of a workspace.
//!
//! The Python backend owns a workspace by holding two kernel file locks for
//! its whole life: a fence beside the workspace,
//! `<parent>/.<name>.backend-instance.lock`, and `backend_instance.lock`
//! inside it (`flinttrade_core.backend_instance`). A [`WorkspaceLease`]
//! takes the same two locks in the same order, so a snapshot or restore can
//! never run while a backend, or another maintenance command, is using the
//! workspace, and a backend cannot start while one is running.

use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::workspace::Workspace;

const LOCK_RETRY: Duration = Duration::from_millis(20);

/// The workspace could not be claimed.
#[derive(Debug, thiserror::Error)]
pub enum LeaseError {
    /// Another backend or maintenance command holds it.
    #[error(
        "another FlintTrade backend or maintenance command is using this workspace (lock file: {0}); stop it first"
    )]
    Busy(PathBuf),
    /// Maintenance left a pending marker that only explicit recovery clears.
    #[error(
        "maintenance cleanup is pending for this workspace ({0}); explicit recovery is required first"
    )]
    MaintenancePending(PathBuf),
    /// A lock path is not a plain file owned by this user.
    #[error("the workspace lock {0} is not a plain file owned by this user; refusing to use it")]
    Ambiguous(PathBuf),
    /// The workspace directory does not exist.
    #[error("the workspace {0} does not exist")]
    Missing(PathBuf),
    /// Any other input or output failure.
    #[error("cannot claim the workspace lock {path}: {source}")]
    Io {
        /// The lock file.
        path: PathBuf,
        /// What went wrong.
        source: io::Error,
    },
}

/// Exclusive use of one workspace, released when dropped.
#[derive(Debug)]
pub struct WorkspaceLease {
    workspace: Workspace,
    // Field order is release order: the inner lock first, then the fence,
    // the reverse of acquisition, as the backend releases them.
    _instance: File,
    _fence: File,
}

impl WorkspaceLease {
    /// Claim `workspace`, failing at once if anything else holds it.
    ///
    /// # Errors
    ///
    /// [`LeaseError::Busy`] while a backend or another command owns the
    /// workspace; the other variants when the workspace or its locks are
    /// missing or not what they should be.
    pub fn acquire(workspace: &Workspace) -> Result<Self, LeaseError> {
        let root = workspace.root();
        // The backend resolves symbolic links first, so the fence sits beside
        // the real directory.
        let root = root
            .canonicalize()
            .map_err(|_| LeaseError::Missing(root.to_path_buf()))?;
        let (Some(parent), Some(name)) = (root.parent(), root.file_name()) else {
            return Err(LeaseError::Ambiguous(root));
        };
        let mut fence_name = std::ffi::OsString::from(".");
        fence_name.push(name);
        let mut pending_dir = fence_name.clone();
        fence_name.push(".backend-instance.lock");
        pending_dir.push(".maintenance");

        let fence = lock(&parent.join(fence_name))?;
        let pending = parent.join(pending_dir).join("pending.json");
        if pending.symlink_metadata().is_ok() {
            return Err(LeaseError::MaintenancePending(pending));
        }
        let instance = lock(&root.join("backend_instance.lock"))?;
        Ok(Self {
            workspace: Workspace::at(&root).map_err(|_| LeaseError::Missing(root.clone()))?,
            _instance: instance,
            _fence: fence,
        })
    }

    /// The workspace this lease owns.
    #[must_use]
    pub fn workspace(&self) -> &Workspace {
        &self.workspace
    }
}

/// Takes the kernel lock on `path`, made when it is not there, or fails at
/// once. It is held until the file is dropped.
pub(crate) fn lock(path: &Path) -> Result<File, LeaseError> {
    let io_error = |source| LeaseError::Io {
        path: path.to_path_buf(),
        source,
    };
    if path
        .symlink_metadata()
        .is_ok_and(|meta| meta.file_type().is_symlink())
    {
        return Err(LeaseError::Ambiguous(path.to_path_buf()));
    }
    let file = match open_lock(path, true) {
        Ok(file) => file,
        // Never recreate an established lock file; open the existing inode.
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            open_lock(path, false).map_err(io_error)?
        }
        Err(error) => return Err(io_error(error)),
    };
    check_owner(&file, path)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(LeaseError::Busy(path.to_path_buf())),
        Err(TryLockError::Error(error)) => Err(io_error(error)),
    }
}

/// [`lock`], waiting up to `wait` for whoever holds it.
pub(crate) fn lock_within(path: &Path, wait: Duration) -> Result<File, LeaseError> {
    let started = Instant::now();
    loop {
        match lock(path) {
            Err(LeaseError::Busy(_)) if started.elapsed() < wait => {
                std::thread::sleep(LOCK_RETRY);
            }
            other => return other,
        }
    }
}

#[cfg(unix)]
fn open_lock(path: &Path, create: bool) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
    if create {
        options.create_new(true);
    }
    options.open(path)
}

#[cfg(not(unix))]
fn open_lock(path: &Path, create: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    if create {
        options.create_new(true);
    }
    options.open(path)
}

#[cfg(unix)]
fn check_owner(file: &File, path: &Path) -> Result<(), LeaseError> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata().map_err(|source| LeaseError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if !meta.is_file() || meta.nlink() != 1 || meta.uid() != rustix::process::getuid().as_raw() {
        return Err(LeaseError::Ambiguous(path.to_path_buf()));
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_owner(file: &File, path: &Path) -> Result<(), LeaseError> {
    let meta = file.metadata().map_err(|source| LeaseError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if !meta.is_file() {
        return Err(LeaseError::Ambiguous(path.to_path_buf()));
    }
    Ok(())
}
