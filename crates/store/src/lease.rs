//! Exclusive ownership of a workspace.
//!
//! FlintTrade owns a workspace by holding two kernel file locks for its whole
//! life: a fence beside the workspace, `<parent>/.<name>.backend-instance.lock`,
//! and `backend_instance.lock` inside it. A [`WorkspaceLease`] takes both, in
//! that order, so a snapshot or a restore can never run while FlintTrade uses
//! the workspace, and FlintTrade cannot start while one is running.

use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::swap;
use crate::workspace::Workspace;

const LOCK_RETRY: Duration = Duration::from_millis(20);

/// The workspace could not be claimed.
#[derive(Debug, thiserror::Error)]
pub enum LeaseError {
    /// Another FlintTrade or a maintenance command holds it.
    #[error(
        "FlintTrade is already running with this workspace, or a maintenance command is using it (lock file: {0}); stop it first"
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
    // the reverse of acquisition.
    _instance: File,
    _fence: File,
}

impl WorkspaceLease {
    /// Claim `workspace`, failing at once if anything else holds it.
    ///
    /// # Errors
    ///
    /// [`LeaseError::Busy`] while FlintTrade or another command owns the
    /// workspace; the other variants when the workspace or its locks are
    /// missing or not what they should be.
    pub fn acquire(workspace: &Workspace) -> Result<Self, LeaseError> {
        let root = workspace.root();
        // Symbolic links are resolved first, so the fence sits beside the
        // real directory.
        let root = root
            .canonicalize()
            .map_err(|_| LeaseError::Missing(root.to_path_buf()))?;
        Self::claim(root, false)
    }

    /// [`WorkspaceLease::acquire`] for the process that runs the workspace:
    /// a first start makes the folder, for this user only, once the fence
    /// beside it is held. The folder's parent must exist.
    ///
    /// # Errors
    ///
    /// As [`WorkspaceLease::acquire`], and when the folder cannot be made.
    pub fn acquire_to_run(workspace: &Workspace) -> Result<Self, LeaseError> {
        let given = workspace.root();
        let missing = || LeaseError::Missing(given.to_path_buf());
        let root = match given.canonicalize() {
            Ok(root) => root,
            // A link to nowhere is not a workspace that is yet to be made.
            Err(_) if given.symlink_metadata().is_ok() => {
                return Err(LeaseError::Ambiguous(given.to_path_buf()));
            }
            Err(_) => given
                .parent()
                .and_then(|parent| parent.canonicalize().ok())
                .zip(given.file_name())
                .map(|(parent, name)| parent.join(name))
                .ok_or_else(missing)?,
        };
        Self::claim(root, true)
    }

    fn claim(root: PathBuf, make: bool) -> Result<Self, LeaseError> {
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
            // A restore that was cut off is undone here, with the fence held
            // and before anything can open the workspace.
            let instance = lock(&root.join("backend_instance.lock"))?;
            let undone = swap::undo_interrupted(&root);
            drop(instance);
            if !matches!(undone, Ok(true)) {
                return Err(LeaseError::MaintenancePending(pending));
            }
        }
        if make {
            make_private(&root).map_err(|source| LeaseError::Io {
                path: root.clone(),
                source,
            })?;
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

/// Makes `root` for this user only. A folder of the user's own that is there
/// becomes so too: the desk can make it first, as its settings folder is the
/// workspace on macOS, and the vault opens in no folder that others can read.
fn make_private(root: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    match builder.create(root) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && root.is_dir() => {
            #[cfg(unix)]
            close_to_others(root)?;
            Ok(())
        }
        other => other,
    }
}

/// Leaves a folder that is someone else's, or one many share, as it is.
#[cfg(unix)]
fn close_to_others(folder: &Path) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    let metadata = std::fs::symlink_metadata(folder)?;
    let mode = metadata.mode() & 0o7777;
    let own = metadata.uid() == rustix::process::getuid().as_raw();
    if own && mode & 0o7000 == 0 && mode & 0o077 != 0 {
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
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
