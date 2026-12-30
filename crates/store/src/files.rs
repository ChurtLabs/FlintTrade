//! Files the app keeps in the workspace: made for this user only, and
//! replaced so that a crash leaves the old one or the new one, never half.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

/// What a file's name ends with while [`save_whole`] writes it.
pub const SAVING: &str = ".saving";

/// Write `path` so that it is either all there or as it was before.
///
/// # Errors
///
/// The operating system's.
pub fn save_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut saving = path.as_os_str().to_owned();
    saving.push(SAVING);
    let saving = PathBuf::from(saving);
    let save = || {
        remove_if_there(&saving)?;
        let mut file = private_new_file(&saving)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&saving, path)?;
        sync_folder(path)
    };
    save().inspect_err(|_| {
        let _ = remove_if_there(&saving);
    })
}

/// Removes the file at `path`, if there is one.
///
/// # Errors
///
/// The operating system's.
pub fn remove_if_there(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Makes `folder` and those above it, for this user only.
///
/// # Errors
///
/// The operating system's.
pub fn create_private_folders(folder: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(folder)
}

/// A new file at `path`, for this user only.
///
/// # Errors
///
/// The operating system's.
pub fn private_new_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

/// Make a rename in `path`'s folder durable, where the system can.
///
/// # Errors
///
/// The operating system's.
pub fn sync_folder(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    if let Some(folder) = path.parent() {
        File::open(folder)?.sync_all()?;
    }
    let _ = path;
    Ok(())
}
