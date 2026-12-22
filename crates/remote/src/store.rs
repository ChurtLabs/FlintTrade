//! The remote-access folder: `<workspace>/remote`.
//!
//! It holds two small JSON files: the pending pairing code
//! (`pairing.json`, its hash only) and the paired devices (`devices.json`,
//! each credential's hash only). The desk (or the `flinttrade-remote`
//! command on the computer itself) writes the pairing code and revokes
//! devices; the gateway redeems codes and checks credentials. Every change
//! is made under an exclusive lock on `remote/.lock`, so a revoke and a
//! pairing at the same moment never undo each other, and every file is
//! replaced whole (written beside it, flushed, renamed over it).
//!
//! The folder is private to the user: 0700, and its files 0600, on Unix.

use std::fs::{self, File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;

/// The folder's name inside the workspace.
pub const DIR: &str = "remote";
const LOCK: &str = ".lock";
/// The most bytes read of either file: both are small.
const FILE_LIMIT: u64 = 256 * 1024;

/// The remote-access folder of one workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteDir {
    root: PathBuf,
}

impl RemoteDir {
    /// The folder at `root` (made when first written).
    #[must_use]
    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// `<workspace>/remote` for the workspace the backend uses.
    ///
    /// # Errors
    ///
    /// When the workspace cannot be resolved.
    pub fn of_workspace() -> anyhow::Result<Self> {
        let workspace = flinttrade_store::workspace::Workspace::resolve()?;
        Ok(Self::at(workspace.join(DIR)))
    }

    /// The folder.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn ensure(&self) -> std::io::Result<()> {
        fs::create_dir_all(&self.root)?;
        restrict_dir(&self.root)
    }

    /// Runs `change` while holding the exclusive lock.
    pub(crate) fn exclusive<T>(
        &self,
        change: impl FnOnce(&Self) -> std::io::Result<T>,
    ) -> std::io::Result<T> {
        self.ensure()?;
        let lock = self.lock_file()?;
        lock.lock()?;
        let answer = change(self);
        let _ = lock.unlock();
        answer
    }

    /// Runs `read` while holding the shared lock, so it never sees a file
    /// between two changes. A folder that does not exist yet reads as empty.
    pub(crate) fn shared<T>(
        &self,
        read: impl FnOnce(&Self) -> std::io::Result<T>,
    ) -> std::io::Result<T> {
        if !self.root.exists() {
            return read(self);
        }
        let lock = self.lock_file()?;
        lock.lock_shared()?;
        let answer = read(self);
        let _ = lock.unlock();
        answer
    }

    fn lock_file(&self) -> std::io::Result<File> {
        let path = self.root.join(LOCK);
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)?;
        restrict_file(&path)?;
        Ok(file)
    }

    /// Reads `name`; `None` when it does not exist.
    pub(crate) fn read<T: DeserializeOwned>(&self, name: &str) -> std::io::Result<Option<T>> {
        let path = self.root.join(name);
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if file.metadata()?.len() > FILE_LIMIT {
            return Err(std::io::Error::other(format!("{name} is too large")));
        }
        let value = serde_json::from_reader(std::io::BufReader::new(file))
            .map_err(|error| std::io::Error::other(format!("{name} is unreadable: {error}")))?;
        Ok(Some(value))
    }

    /// Replaces `name` whole with `value`.
    pub(crate) fn write<T: Serialize>(&self, name: &str, value: &T) -> std::io::Result<()> {
        let path = self.root.join(name);
        let temporary = self.root.join(format!(".{name}.new"));
        let text = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
        {
            let mut file = OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&temporary)?;
            restrict_file(&temporary)?;
            file.write_all(&text)?;
            file.sync_all()?;
        }
        fs::rename(&temporary, &path)?;
        restrict_file(&path)
    }

    /// Removes `name` if it is there.
    pub(crate) fn remove(&self, name: &str) -> std::io::Result<()> {
        match fs::remove_file(self.root.join(name)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }
}

#[cfg(unix)]
fn restrict_dir(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

#[cfg(unix)]
fn restrict_file(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

// Windows: the folder sits in the user's own profile, whose ACL already
// keeps other users out; the vault does not check its ACL yet either.
#[cfg(not(unix))]
fn restrict_dir(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(not(unix))]
fn restrict_file(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_whole_files_privately() {
        let temp = tempfile::tempdir().expect("temp");
        let dir = RemoteDir::at(temp.path().join("remote"));
        dir.exclusive(|dir| dir.write("x.json", &vec![1, 2, 3]))
            .expect("write");
        let read: Option<Vec<i32>> = dir.shared(|dir| dir.read("x.json")).expect("read");
        assert_eq!(read, Some(vec![1, 2, 3]));
        assert!(!dir.root().join(".x.json.new").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = |p: &Path| fs::metadata(p).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode(dir.root()), 0o700);
            assert_eq!(mode(&dir.root().join("x.json")), 0o600);
        }
        dir.exclusive(|dir| dir.remove("x.json")).expect("remove");
        dir.exclusive(|dir| dir.remove("x.json"))
            .expect("remove twice");
        let gone: Option<Vec<i32>> = dir.shared(|dir| dir.read("x.json")).expect("read");
        assert_eq!(gone, None);
    }

    #[test]
    fn a_missing_folder_reads_as_empty() {
        let temp = tempfile::tempdir().expect("temp");
        let dir = RemoteDir::at(temp.path().join("absent"));
        let read: Option<Vec<i32>> = dir.shared(|dir| dir.read("x.json")).expect("read");
        assert_eq!(read, None);
        assert!(!dir.root().exists());
    }
}
