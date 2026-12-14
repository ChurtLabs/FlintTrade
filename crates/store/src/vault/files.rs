//! The file checks the Python vault makes before it touches `credentials.db`.
//!
//! On Unix the folder must be a real directory owned by the user with mode
//! `0700`, and the database and any `-wal`, `-shm` or `-journal` file beside
//! it must be a regular file with one link, owned by the user, mode `0600`.
//! On Windows the Python vault checks the files' access lists; this crate
//! does not yet, and checks only that they are regular files.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// What is wrong with the vault's files.
#[derive(Debug)]
pub(crate) enum FileProblem {
    /// Owned by someone else, a link, not a regular file, or shared.
    Unsafe,
    /// Right owner and kind, but readable by others.
    NotHardened,
    /// The files could not be read.
    Io(io::Error),
}

impl From<io::Error> for FileProblem {
    fn from(error: io::Error) -> Self {
        FileProblem::Io(error)
    }
}

pub(crate) const MEMBERS: [&str; 3] = ["-wal", "-shm", "-journal"];

pub(crate) fn member(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// Check the folder that holds the vault.
pub(crate) fn check_folder(path: &Path) -> Result<(), FileProblem> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() {
        return Err(FileProblem::Unsafe);
    }
    check_owner(&metadata, 0o700)
}

/// Check one file of the vault, if it exists. Returns whether it exists.
pub(crate) fn check_file(path: &Path) -> Result<bool, FileProblem> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    if !metadata.is_file() {
        return Err(FileProblem::Unsafe);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if metadata.nlink() != 1 {
            return Err(FileProblem::Unsafe);
        }
    }
    check_owner(&metadata, 0o600)?;
    Ok(true)
}

/// Check the vault and the files SQLite keeps beside it.
pub(crate) fn check_family(path: &Path) -> Result<bool, FileProblem> {
    let folder = path.parent().ok_or(FileProblem::Unsafe)?;
    check_folder(folder)?;
    let exists = check_file(path)?;
    for suffix in MEMBERS {
        if check_file(&member(path, suffix))? && !exists {
            return Err(FileProblem::Unsafe);
        }
    }
    Ok(exists)
}

/// Create an empty vault file, private to the user.
pub(crate) fn create_private(path: &Path) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let file = options.open(path)?;
    file.sync_all()
}

#[cfg(unix)]
fn check_owner(metadata: &fs::Metadata, mode: u32) -> Result<(), FileProblem> {
    use std::os::unix::fs::MetadataExt as _;
    if metadata.uid() != rustix::process::getuid().as_raw() {
        return Err(FileProblem::Unsafe);
    }
    if metadata.mode() & 0o7777 != mode {
        return Err(FileProblem::NotHardened);
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_owner(_metadata: &fs::Metadata, _mode: u32) -> Result<(), FileProblem> {
    Ok(())
}
