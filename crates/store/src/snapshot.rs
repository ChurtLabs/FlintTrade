//! Workspace snapshots, taken before every migration and restored on
//! rollback.
//!
//! A snapshot is a directory under `<workspace>/snapshots/` holding a copy of
//! every file in the workspace and a `manifest.json` that lists each one
//! with its size and SHA-256. SQLite databases are copied with SQLite's
//! online backup, so a database with an unmerged write-ahead log is copied
//! whole; everything else (DuckDB files, the settings, the secrets files) is
//! copied byte for byte. A snapshot only counts once its directory has its
//! final name: it is built under a hidden name and renamed when complete.
//!
//! Restoring checks every file against the manifest first and changes
//! nothing if one is missing or altered. It then puts each file back and
//! moves whatever the workspace held instead, including files the snapshot
//! never had, into `snapshots/.replaced-<stamp>/`, so a restore loses nothing.
//!
//! Both need a [`WorkspaceLease`], so neither can run while FlintTrade has the
//! workspace open.
//!
//! Left out of a snapshot: the `snapshots`, `backups` and `updates`
//! directories, `logs`, lock files, and SQLite's `-wal`, `-shm` and `-journal` files, whose contents
//! the online backup already folds into each database.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use time::macros::format_description;

use crate::lease::WorkspaceLease;
use crate::sqlite;
use crate::swap::{self, Change};
use crate::workspace::{BACKUPS_DIR, PYTHON_BOX_DIR, SNAPSHOTS_DIR, UPDATES_DIR};

/// The manifest's file name inside a snapshot.
const MANIFEST: &str = "manifest.json";
/// The manifest format this code writes and reads.
const FORMAT: u32 = 1;
/// The recorded prices and the downloaded ones. They can be many gigabytes,
/// and no migration changes them, so a snapshot leaves them out. A backup
/// takes them when asked for prices.
const PRICES: [&str; 2] = ["recordings", "candles"];
/// Top-level workspace entries neither a snapshot nor a backup copies.
const SKIPPED_TOP: &[&str] = &[
    SNAPSHOTS_DIR,
    BACKUPS_DIR,
    UPDATES_DIR,
    "logs",
    PYTHON_BOX_DIR,
];
/// File-name endings a snapshot leaves out: locks and SQLite sidecars.
const SKIPPED_SUFFIXES: &[&str] = &[".lock", "-wal", "-shm", "-journal"];

/// A snapshot could not be taken, read or restored.
#[derive(Debug, thiserror::Error)]
pub enum SnapshotError {
    /// A file system operation failed.
    #[error("{action} {path}: {source}")]
    Io {
        /// What was being done.
        action: &'static str,
        /// The file or directory.
        path: PathBuf,
        /// What went wrong.
        source: io::Error,
    },
    /// SQLite could not back up a database.
    #[error("cannot back up the database {path}: {source}")]
    Sqlite {
        /// The database.
        path: PathBuf,
        /// What went wrong.
        source: rusqlite::Error,
    },
    /// The workspace holds something a snapshot cannot copy faithfully.
    #[error(
        "the workspace holds {0}, which is a symbolic link or special file; a snapshot copies only plain files and directories"
    )]
    Unsupported(PathBuf),
    /// The tag has characters that cannot go in a directory name.
    #[error(
        "a snapshot tag may hold only letters, digits, '.', '-' and '_', and at most 64 of them: {0:?}"
    )]
    BadTag(String),
    /// No snapshot by that name.
    #[error("there is no snapshot named {0}")]
    NotFound(String),
    /// The manifest is missing, unreadable or from a newer version.
    #[error("the snapshot {name} has an unusable manifest: {reason}")]
    BadManifest {
        /// The snapshot.
        name: String,
        /// Why it cannot be used.
        reason: String,
    },
    /// A file no longer matches the manifest.
    #[error("the snapshot {name} is damaged: {path} {problem}")]
    Damaged {
        /// The snapshot.
        name: String,
        /// The file, relative to the snapshot.
        path: String,
        /// What is wrong with it.
        problem: &'static str,
    },
}

/// How a file was copied into a snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotKind {
    /// A SQLite database, copied with the online backup.
    Sqlite,
    /// Any other file, copied byte for byte.
    File,
}

/// One file in a snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotFile {
    /// The path relative to the workspace, with `/` between parts.
    pub path: String,
    /// How it was copied.
    pub kind: SnapshotKind,
    /// Its size in bytes, as stored in the snapshot.
    pub size: u64,
    /// The SHA-256 of the stored copy, in lower-case hex.
    pub sha256: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Manifest {
    format: u32,
    tag: String,
    created_utc: String,
    files: Vec<SnapshotFile>,
    /// Files that were there and are not in it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    left_out: Vec<String>,
}

/// A complete snapshot of a workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    name: String,
    dir: PathBuf,
    tag: String,
    created_utc: String,
    files: Vec<SnapshotFile>,
    left_out: Vec<String>,
}

/// What a restore did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restored {
    /// The files put back from the snapshot, relative to the workspace.
    pub restored: Vec<String>,
    /// Where the workspace's previous files were moved, if any were.
    pub replaced_dir: Option<PathBuf>,
    /// The files moved there, relative to the workspace.
    pub replaced: Vec<String>,
}

impl Snapshot {
    /// Snapshot the leased workspace, tagged with `tag` (usually the app
    /// version about to migrate, such as `0.9.0`).
    ///
    /// # Errors
    ///
    /// When the tag is unusable, the workspace holds a symbolic link or
    /// special file, or a copy fails. A failed snapshot leaves only a hidden
    /// partial directory behind, which [`Snapshot::list`] ignores.
    pub fn take(lease: &WorkspaceLease, tag: &str) -> Result<Self, SnapshotError> {
        Self::take_without(lease, tag, &|_| false)
    }

    /// [`Snapshot::take`], leaving out the files `skip` names by their path in
    /// the workspace. A restore leaves those as it finds them.
    ///
    /// # Errors
    ///
    /// As [`Snapshot::take`].
    pub fn take_without(
        lease: &WorkspaceLease,
        tag: &str,
        skip: &dyn Fn(&str) -> bool,
    ) -> Result<Self, SnapshotError> {
        check_tag(tag)?;
        let workspace = lease.workspace();
        let dir = workspace.snapshots_dir();
        create_private_dir(&dir)?;
        let now = OffsetDateTime::now_utc();
        let stamp = now
            .format(format_description!(
                "[year][month][day]T[hour][minute][second]Z"
            ))
            .map_err(|_| SnapshotError::BadTag(tag.to_owned()))?;
        let created_utc = now
            .format(&time::format_description::well_known::Rfc3339)
            .map_err(|_| SnapshotError::BadTag(tag.to_owned()))?;
        let name = unique_name(&dir, &format!("{tag}-{stamp}"));
        let staging = dir.join(format!(".{name}.partial"));
        if staging.exists() {
            fs::remove_dir_all(&staging).map_err(io_at("cannot clear", &staging))?;
        }
        create_private_dir(&staging)?;

        let mut files = Vec::new();
        let mut left_out = Vec::new();
        let mut links = Vec::new();
        for relative in snapshot_files(workspace.root(), &mut |path| {
            if skip(&slash_path(path)) {
                links.push(slash_path(path));
                return Ok(());
            }
            Err(SnapshotError::Unsupported(workspace.root().join(path)))
        })? {
            if skip(&slash_path(&relative)) {
                left_out.push(slash_path(&relative));
                continue;
            }
            let source = workspace.root().join(&relative);
            let target = staging.join(&relative);
            if let Some(parent) = target.parent() {
                create_private_dir_all(parent)?;
            }
            let kind = if sqlite::is_sqlite_file(&source).map_err(io_at("cannot read", &source))? {
                sqlite::backup(&source, &target).map_err(|source_error| SnapshotError::Sqlite {
                    path: source.clone(),
                    source: source_error,
                })?;
                set_private(&target)?;
                SnapshotKind::Sqlite
            } else {
                copy_private(&source, &target)?;
                SnapshotKind::File
            };
            sync_file(&target)?;
            let (size, sha256) = digest(&target)?;
            files.push(SnapshotFile {
                path: slash_path(&relative),
                kind,
                size,
                sha256,
            });
        }

        left_out.append(&mut links);
        let manifest = Manifest {
            format: FORMAT,
            tag: tag.to_owned(),
            created_utc: created_utc.clone(),
            files,
            left_out,
        };
        let manifest_path = staging.join(MANIFEST);
        write_private(
            &manifest_path,
            &serde_json::to_vec_pretty(&manifest).unwrap_or_default(),
        )?;
        sync_tree(&staging)?;
        let final_dir = dir.join(&name);
        fs::rename(&staging, &final_dir).map_err(io_at("cannot publish", &final_dir))?;
        sync_dir(&dir)?;
        Ok(Self {
            name,
            dir: final_dir,
            tag: manifest.tag,
            created_utc,
            files: manifest.files,
            left_out: manifest.left_out,
        })
    }

    /// The complete snapshots in the leased workspace, oldest first.
    ///
    /// # Errors
    ///
    /// When the snapshots directory cannot be read. Snapshots whose manifest
    /// cannot be read are skipped here; [`Snapshot::open`] reports why.
    pub fn list(lease: &WorkspaceLease) -> Result<Vec<Self>, SnapshotError> {
        let dir = lease.workspace().snapshots_dir();
        let Ok(entries) = fs::read_dir(&dir) else {
            return Ok(Vec::new());
        };
        let mut found = Vec::new();
        for entry in entries {
            let entry = entry.map_err(io_at("cannot read", &dir))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            if let Ok(snapshot) = Self::open(lease, &name) {
                found.push(snapshot);
            }
        }
        found.sort_by(|a, b| (&a.created_utc, &a.name).cmp(&(&b.created_utc, &b.name)));
        Ok(found)
    }

    /// Read the snapshot called `name` in the leased workspace.
    ///
    /// # Errors
    ///
    /// When it does not exist or its manifest is unusable.
    pub fn open(lease: &WorkspaceLease, name: &str) -> Result<Self, SnapshotError> {
        if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\']) {
            return Err(SnapshotError::NotFound(name.to_owned()));
        }
        let dir = lease.workspace().snapshots_dir().join(name);
        let bad = |reason: String| SnapshotError::BadManifest {
            name: name.to_owned(),
            reason,
        };
        let text = match fs::read(dir.join(MANIFEST)) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(SnapshotError::NotFound(name.to_owned()));
            }
            Err(error) => return Err(bad(error.to_string())),
        };
        let manifest: Manifest =
            serde_json::from_slice(&text).map_err(|error| bad(error.to_string()))?;
        if manifest.format != FORMAT {
            return Err(bad(format!("format {} is not {FORMAT}", manifest.format)));
        }
        let mut seen = BTreeSet::new();
        for file in &manifest.files {
            if safe_relative(&file.path).is_none() || !seen.insert(file.path.as_str()) {
                return Err(bad(format!("it lists an unusable path {:?}", file.path)));
            }
        }
        Ok(Self {
            name: name.to_owned(),
            dir,
            tag: manifest.tag,
            created_utc: manifest.created_utc,
            files: manifest.files,
            left_out: manifest.left_out,
        })
    }

    /// The snapshot's directory name, such as `0.9.0-20261214T093000Z`.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Where the snapshot is stored.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The tag it was taken with.
    #[must_use]
    pub fn tag(&self) -> &str {
        &self.tag
    }

    /// When it was taken, in RFC 3339 UTC.
    #[must_use]
    pub fn created_utc(&self) -> &str {
        &self.created_utc
    }

    /// The files it holds.
    #[must_use]
    pub fn files(&self) -> &[SnapshotFile] {
        &self.files
    }

    /// Check every file against the manifest: present, the same size and
    /// the same SHA-256.
    ///
    /// # Errors
    ///
    /// [`SnapshotError::Damaged`] for the first file that does not match.
    pub fn verify(&self) -> Result<(), SnapshotError> {
        for file in &self.files {
            let damaged = |problem| SnapshotError::Damaged {
                name: self.name.clone(),
                path: file.path.clone(),
                problem,
            };
            let Some(relative) = safe_relative(&file.path) else {
                return Err(damaged("has an unusable path"));
            };
            let path = self.dir.join(relative);
            match path.symlink_metadata() {
                Ok(meta) if meta.is_file() => {}
                Ok(_) => return Err(damaged("is not a plain file")),
                Err(_) => return Err(damaged("is missing")),
            }
            let (size, sha256) = digest(&path)?;
            if size != file.size {
                return Err(damaged("has changed size"));
            }
            if sha256 != file.sha256 {
                return Err(damaged("has changed contents"));
            }
        }
        Ok(())
    }

    /// Put the leased workspace back as it was when this snapshot was taken.
    ///
    /// The snapshot is verified first; if any file fails, nothing changes.
    /// Each workspace file the snapshot lists, and each one it does not
    /// (outside what snapshots leave out), is moved into
    /// `snapshots/.replaced-<stamp>/` before the snapshot's copy takes its
    /// place. Stale SQLite `-wal`, `-shm` and `-journal` files beside a
    /// restored database go there too, so they cannot be replayed into it.
    ///
    /// # Errors
    ///
    /// When verification fails, or a move or copy fails part way; the
    /// workspace is then put back as it was. A restore the computer stopped
    /// is undone the same way by the next [`WorkspaceLease`].
    pub fn restore(&self, lease: &WorkspaceLease) -> Result<Restored, SnapshotError> {
        self.verify()?;
        let root = lease.workspace().root();
        let listed: BTreeSet<&str> = self.files.iter().map(|file| file.path.as_str()).collect();
        let stays: BTreeSet<&str> = self.left_out.iter().map(String::as_str).collect();
        let mut to_replace: BTreeSet<PathBuf> = BTreeSet::new();
        for relative in snapshot_files(root, &mut |path| {
            if stays.contains(slash_path(path).as_str()) {
                return Ok(());
            }
            Err(SnapshotError::Unsupported(root.join(path)))
        })? {
            let path = slash_path(&relative);
            if !listed.contains(path.as_str()) && !stays.contains(path.as_str()) {
                to_replace.insert(relative);
            }
        }
        for file in &self.files {
            let Some(relative) = safe_relative(&file.path) else {
                continue;
            };
            for suffix in ["", "-wal", "-shm", "-journal"] {
                let mut name = relative.clone().into_os_string();
                name.push(suffix);
                let candidate = PathBuf::from(name);
                if root.join(&candidate).symlink_metadata().is_ok() {
                    to_replace.insert(candidate);
                }
            }
        }

        let changes: Vec<Change> = to_replace
            .iter()
            .filter(|path| !listed.contains(slash_path(path).as_str()))
            .map(|path| (slash_path(path), None))
            .chain(self.files.iter().filter_map(|file| {
                let source = self.dir.join(safe_relative(&file.path)?);
                Some((file.path.clone(), Some(source)))
            }))
            .map(|(path, source)| Change {
                target: root.join(&path),
                aside: path,
                source,
            })
            .collect();
        let (replaced_dir, replaced) = swap::swap(lease, &changes)?;
        Ok(Restored {
            restored: self.files.iter().map(|file| file.path.clone()).collect(),
            replaced_dir,
            replaced,
        })
    }
}

fn check_tag(tag: &str) -> Result<(), SnapshotError> {
    let ok = !tag.is_empty()
        && tag.len() <= 64
        && !tag.starts_with('.')
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if ok {
        Ok(())
    } else {
        Err(SnapshotError::BadTag(tag.to_owned()))
    }
}

pub(crate) fn unique_name(dir: &Path, base: &str) -> String {
    let taken =
        |name: &str| dir.join(name).exists() || dir.join(format!(".{name}.partial")).exists();
    if !taken(base) {
        return base.to_owned();
    }
    (2_u32..)
        .map(|n| format!("{base}-{n}"))
        .find(|name| !taken(name))
        .unwrap_or_else(|| base.to_owned())
}

/// The files a snapshot copies and puts back ([`workspace_files`]).
fn snapshot_files(
    root: &Path,
    odd: &mut dyn FnMut(&Path) -> Result<(), SnapshotError>,
) -> Result<Vec<PathBuf>, SnapshotError> {
    let mut files = workspace_files(root, odd)?;
    files.retain(|path| !PRICES.iter().any(|prices| path.starts_with(prices)));
    Ok(files)
}

/// Every plain file in the workspace worth a copy, relative to `root`, in a
/// stable order. `odd` is told of each link and special file, and may
/// refuse it.
pub(crate) fn workspace_files(
    root: &Path,
    odd: &mut dyn FnMut(&Path) -> Result<(), SnapshotError>,
) -> Result<Vec<PathBuf>, SnapshotError> {
    let mut files = Vec::new();
    let mut pending = vec![PathBuf::new()];
    while let Some(relative) = pending.pop() {
        let dir = root.join(&relative);
        let mut entries = Vec::new();
        for entry in fs::read_dir(&dir).map_err(io_at("cannot read", &dir))? {
            entries.push(entry.map_err(io_at("cannot read", &dir))?);
        }
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let name = entry.file_name();
            let name_text = name.to_string_lossy();
            let child = relative.join(&name);
            if relative.as_os_str().is_empty() && SKIPPED_TOP.contains(&name_text.as_ref()) {
                continue;
            }
            let kind = entry
                .file_type()
                .map_err(io_at("cannot read", &root.join(&child)))?;
            if kind.is_dir() {
                pending.push(child);
            } else if kind.is_file() {
                if !SKIPPED_SUFFIXES
                    .iter()
                    .any(|suffix| name_text.ends_with(suffix))
                {
                    files.push(child);
                }
            } else {
                odd(&child)?;
            }
        }
    }
    files.sort();
    Ok(files)
}

pub(crate) fn slash_path(path: &Path) -> String {
    path.components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// The manifest path as a relative path that stays inside the workspace.
pub(crate) fn safe_relative(path: &str) -> Option<PathBuf> {
    if path.is_empty() || path.contains('\\') {
        return None;
    }
    let relative = PathBuf::from(path);
    let normal = relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    (normal && path.split('/').all(|part| !part.is_empty())).then_some(relative)
}

pub(crate) fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path
        .file_name()
        .map(std::ffi::OsStr::to_os_string)
        .unwrap_or_default();
    name.push(suffix);
    path.with_file_name(name)
}

pub(crate) fn digest(path: &Path) -> Result<(u64, String), SnapshotError> {
    let mut file = File::open(path).map_err(io_at("cannot read", path))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 1 << 16];
    let mut size = 0_u64;
    loop {
        let read = file.read(&mut buffer).map_err(io_at("cannot read", path))?;
        if read == 0 {
            break;
        }
        size += read as u64;
        hasher.update(&buffer[..read]);
    }
    let hex = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok((size, hex))
}

pub(crate) fn io_at(action: &'static str, path: &Path) -> impl FnOnce(io::Error) -> SnapshotError {
    let path = path.to_path_buf();
    move |source| SnapshotError::Io {
        action,
        path,
        source,
    }
}

pub(crate) fn create_private_dir(path: &Path) -> Result<(), SnapshotError> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    match builder.create(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && path.is_dir() => Ok(()),
        Err(error) => Err(io_at("cannot create", path)(error)),
    }
}

pub(crate) fn create_private_dir_all(path: &Path) -> Result<(), SnapshotError> {
    if path.is_dir() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        create_private_dir_all(parent)?;
    }
    create_private_dir(path)
}

pub(crate) fn private_new_file(path: &Path) -> Result<File, SnapshotError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path).map_err(io_at("cannot create", path))
}

pub(crate) fn copy_private(source: &Path, target: &Path) -> Result<(), SnapshotError> {
    let mut from = File::open(source).map_err(io_at("cannot read", source))?;
    let mut to = private_new_file(target)?;
    io::copy(&mut from, &mut to).map_err(io_at("cannot copy to", target))?;
    to.flush().map_err(io_at("cannot write", target))?;
    Ok(())
}

pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> Result<(), SnapshotError> {
    let mut file = private_new_file(path)?;
    file.write_all(bytes).map_err(io_at("cannot write", path))?;
    file.sync_all().map_err(io_at("cannot sync", path))
}

pub(crate) fn set_private(path: &Path) -> Result<(), SnapshotError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(io_at("cannot secure", path))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub(crate) fn sync_file(path: &Path) -> Result<(), SnapshotError> {
    // Windows flushes only a file that was opened for writing.
    OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|file| file.sync_all())
        .map_err(io_at("cannot sync", path))
}

pub(crate) fn sync_dir(path: &Path) -> Result<(), SnapshotError> {
    // Directories can be synced on Unix; Windows has no handle for it and
    // its renames are durable once the call returns.
    #[cfg(unix)]
    File::open(path)
        .and_then(|dir| dir.sync_all())
        .map_err(io_at("cannot sync", path))?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

pub(crate) fn sync_tree(root: &Path) -> Result<(), SnapshotError> {
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).map_err(io_at("cannot read", &dir))? {
            let entry = entry.map_err(io_at("cannot read", &dir))?;
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                pending.push(entry.path());
            }
        }
        sync_dir(&dir)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_are_plain_names() {
        for good in ["0.9.0", "pre-migrate_v4", "a"] {
            assert!(check_tag(good).is_ok(), "{good}");
        }
        for bad in ["", ".hidden", "a/b", "a b", "../x", &"x".repeat(65)] {
            assert!(check_tag(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn manifest_paths_stay_inside_the_workspace() {
        assert_eq!(
            safe_relative("candles/candles.duckdb"),
            Some(PathBuf::from("candles/candles.duckdb"))
        );
        for bad in [
            "",
            "/etc/passwd",
            "../x",
            "a/../b",
            "a//b",
            "./a",
            "a\\b",
            "a/",
        ] {
            assert!(safe_relative(bad).is_none(), "{bad}");
        }
    }
}
