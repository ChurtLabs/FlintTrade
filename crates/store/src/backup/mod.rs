//! The user's backup: one encrypted file, made each day and before every
//! update, that moves FlintTrade to a new computer or puts it back.
//!
//! The user picks a passphrase once ([`Backups::set_up`]). FlintTrade then
//! keeps only what it needs to write backups, not to read them: a public key,
//! and the private key wrapped with the passphrase, which goes into every
//! backup. Nobody can open a backup without the passphrase, FlintTrade
//! included, and a lost passphrase cannot be recovered.
//!
//! A backup holds the workspace and the desk's layouts and look, with a list
//! of every file's size and SHA-256. It never holds keys: the broker vault,
//! the account's password and PIN, service keys and paired devices stay on
//! this computer. Prices and contract lists are left out unless the user asks
//! for them. Whatever else was left out is in the manifest, with the reason.
//!
//! [`Backups::make`] is safe while FlintTrade runs. SQLite databases are
//! copied with SQLite's online backup. Any other file is copied and then
//! looked at again: one that changed meanwhile is copied afresh, and left out
//! of that backup, by name, if it never holds still.
//!
//! [`Backups::restore`] needs the workspace to itself. It checks the whole
//! backup before it changes anything, moves what it replaces into
//! `snapshots/.replaced-<time>/`, and is undone if it stops part way. It
//! leaves this computer's keys alone. It also keeps this computer's own
//! safety records (the stop button, the day's loss, the orders sent, the
//! audit log), because older ones could forget a stop or a loss.
//!
//! A screen restores in two steps: [`Backups::prepare_restore`] opens and
//! checks the backup while FlintTrade runs, and [`Backups::finish_restore`]
//! puts it in place at the next start.

mod archive;
mod kinds;
mod restore;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub use age::secrecy::{ExposeSecret, SecretString};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use flinttrade_core::ist::IST;
use serde::{Deserialize, Serialize};
use time::format_description::FormatItem;
use time::macros::format_description;
use time::{OffsetDateTime, PrimitiveDateTime};

use crate::lease::{self, LeaseError};
use crate::snapshot::{
    SnapshotError, SnapshotFile, SnapshotKind, copy_private, create_private_dir,
    create_private_dir_all, digest, io_at, set_private, sibling, slash_path, sync_dir,
    workspace_files, write_private,
};
use crate::sqlite;
use crate::workspace::{BACKUPS_DIR, Workspace};
use kinds::Kind;
pub use restore::{Accounts, LastRestore, RestoredBackup, Waiting};

/// The ending of a backup's file name.
pub const EXTENSION: &str = "ftbackup";
/// The fewest characters a passphrase may have.
pub const MIN_PASSPHRASE: usize = 12;
/// How many daily backups are kept unless the user says otherwise.
pub const KEEP_DAILY: u16 = 14;
/// How many backups made before an update are kept.
const KEEP_BEFORE_UPDATE: usize = 3;

const FORMAT: u32 = 1;
const SETTINGS: &str = "settings.json";
const LAST: &str = "last.json";
const LOCK: &str = "making.lock";
const WORK: &str = ".work";
/// scrypt's work: 2^18 rounds, about a second and 256 MiB.
const WORK_FACTOR: u8 = 18;
/// The workspace's and the desk's files, as a backup names them.
const WORKSPACE_PART: &str = "workspace";
const DESK_PART: &str = "desk";
/// How often a file that keeps changing is copied before it is left out.
const COPY_TRIES: u32 = 5;
const COPY_WAIT: Duration = Duration::from_millis(100);
const NAME_TIME: &[FormatItem<'_>] =
    format_description!("[year][month][day]T[hour][minute][second]Z");

/// A backup could not be set up, made, read or restored.
#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    /// No passphrase was chosen yet.
    #[error("backups are not set up: choose a passphrase first")]
    NotSetUp,
    /// The backup settings cannot be used.
    #[error("the backup settings cannot be read; choose a passphrase again")]
    Settings,
    /// The passphrase is too short.
    #[error("a backup passphrase needs at least {MIN_PASSPHRASE} characters")]
    ShortPassphrase,
    /// The folder is not there, such as a drive that is not plugged in.
    #[error("the backup folder {0} is not there")]
    NoFolder(PathBuf),
    /// The folder is inside the workspace, or is not a full path.
    #[error("the backup folder {0} must be a full path outside FlintTrade's own folder")]
    BadFolder(PathBuf),
    /// Another backup is being made.
    #[error("another backup is being made")]
    Busy,
    /// The passphrase does not open this backup.
    #[error("that passphrase does not open this backup")]
    WrongPassphrase,
    /// The file is something else.
    #[error("{0} is not a FlintTrade backup")]
    NotABackup(PathBuf),
    /// The backup cannot be used as it is.
    #[error("the backup is damaged: {0}")]
    Damaged(&'static str),
    /// A newer FlintTrade made it.
    #[error("the backup was made by a newer FlintTrade; update first")]
    Newer,
    /// The settings on this computer cannot be read, and the vault needs them.
    #[error(
        "this computer's settings (workspace.json) cannot be read, so its broker accounts cannot be kept; nothing was changed"
    )]
    CurrentSettings,
    /// A file would be put back through a link, outside the workspace.
    #[error("{0} is a link, or in a linked folder; move the link away first. Nothing was changed")]
    Linked(PathBuf),
    /// Encryption failed.
    #[error("the backup could not be encrypted: {0}")]
    Encrypt(String),
    /// A file could not be read, copied or put in place.
    #[error(transparent)]
    Files(#[from] SnapshotError),
    /// The lock on the backups could not be taken.
    #[error(transparent)]
    Lock(LeaseError),
}

pub(crate) type Result<T> = std::result::Result<T, BackupError>;

fn io_error(action: &'static str, path: &Path) -> impl FnOnce(io::Error) -> BackupError {
    let wrap = io_at(action, path);
    move |error| BackupError::Files(wrap(error))
}

/// Why a backup is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// The day's own.
    Daily,
    /// Before a new version is installed.
    BeforeUpdate,
    /// The user asked. Never deleted by FlintTrade.
    Asked,
}

impl Reason {
    const ALL: [Self; 3] = [Self::Daily, Self::BeforeUpdate, Self::Asked];

    fn word(self) -> &'static str {
        match self {
            Self::Daily => "daily",
            Self::BeforeUpdate => "before-update",
            Self::Asked => "asked",
        }
    }
}

/// What the user chose, and what writing a backup needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    format: u32,
    public_key: String,
    wrapped_key: String,
    /// Where backups go; `None` is the `backups` folder in the workspace.
    pub folder: Option<PathBuf>,
    /// How many daily backups are kept.
    pub keep_daily: u16,
    /// Prices and contract lists go in too.
    pub include_prices: bool,
}

/// The user's choices when setting backups up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choices {
    /// Another folder for the backups, such as one on another drive.
    pub folder: Option<PathBuf>,
    /// How many daily backups to keep; at least one.
    pub keep_daily: u16,
    /// Back prices and contract lists up too.
    pub include_prices: bool,
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            folder: None,
            keep_daily: KEEP_DAILY,
            include_prices: false,
        }
    }
}

/// Something a backup does not hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftOut {
    /// The file or folder.
    pub path: String,
    /// Why, in words for the user.
    pub why: String,
}

/// What a backup says about itself. Its files' paths start with `workspace/`
/// or `desk/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    format: u32,
    /// The FlintTrade version that made it.
    pub version: String,
    /// When it was made, in RFC 3339 UTC.
    pub created_utc: String,
    /// Why it was made.
    pub reason: Reason,
    /// Every file in it.
    pub files: Vec<SnapshotFile>,
    /// What it leaves out, apart from working files.
    pub left_out: Vec<LeftOut>,
}

impl Manifest {
    fn read(body: &[u8]) -> Result<Self> {
        #[derive(Deserialize)]
        struct Head {
            format: u32,
        }
        const UNREADABLE: BackupError = BackupError::Damaged("its list of files cannot be read");
        let head: Head = serde_json::from_slice(body).map_err(|_| UNREADABLE)?;
        if head.format > FORMAT {
            return Err(BackupError::Newer);
        }
        serde_json::from_slice(body).map_err(|_| UNREADABLE)
    }
}

/// A backup in the backup folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupFile {
    /// Where it is.
    pub path: PathBuf,
    /// When it was made.
    pub created: OffsetDateTime,
    /// Why it was made.
    pub reason: Reason,
    /// Its size in bytes.
    pub size: u64,
}

/// A backup that was just made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    /// Where it is.
    pub path: PathBuf,
    /// How many files it holds.
    pub files: usize,
    /// What should be in it and is not. Keys and prices, which are left out
    /// on purpose, are only in its manifest.
    pub missing: Vec<LeftOut>,
}

/// How the last try went, for the screen that shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastTry {
    /// When, in RFC 3339 UTC.
    pub at_utc: String,
    /// Why it was made.
    pub reason: Reason,
    /// The backup, or `None` when it failed.
    pub path: Option<PathBuf>,
    /// What went wrong, in words for the user.
    pub error: Option<String>,
    /// What should be in the backup and is not.
    pub missing: Vec<LeftOut>,
}

/// The backups of one workspace.
#[derive(Debug, Clone)]
pub struct Backups {
    workspace: Workspace,
    desk: Option<PathBuf>,
}

/// Where the desk keeps its own files, its layouts and look, on this
/// computer; the desk itself decides the same way. `None` when the system
/// does not say where settings go.
#[must_use]
pub fn desk_folder() -> Option<PathBuf> {
    let from = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let base = if cfg!(windows) {
        from("APPDATA")
    } else if cfg!(target_os = "macos") {
        from("HOME").map(|home| home.join("Library/Application Support"))
    } else {
        from("XDG_CONFIG_HOME").or_else(|| from("HOME").map(|home| home.join(".config")))
    };
    base.map(|base| base.join("FlintTrade"))
}

impl Backups {
    /// The backups of `workspace`, with the desk's layouts and look from the
    /// folder `desk`, if there is one.
    #[must_use]
    pub fn new(workspace: &Workspace, desk: Option<PathBuf>) -> Self {
        Self {
            workspace: workspace.clone(),
            desk,
        }
    }

    /// Choose a passphrase, and where backups go. Backups made from now on
    /// open with it; older ones keep the passphrase they were made with.
    ///
    /// # Errors
    ///
    /// When the passphrase is too short, the folder cannot be used, or the
    /// settings cannot be written.
    pub fn set_up(&self, passphrase: &SecretString, choices: Choices) -> Result<()> {
        self.set_up_with(passphrase, choices, WORK_FACTOR)
    }

    /// [`Backups::set_up`] with less passphrase work, for tests only.
    ///
    /// # Errors
    ///
    /// As [`Backups::set_up`].
    #[doc(hidden)]
    pub fn set_up_with(&self, passphrase: &SecretString, choices: Choices, work: u8) -> Result<()> {
        if passphrase.expose_secret().chars().count() < MIN_PASSPHRASE {
            return Err(BackupError::ShortPassphrase);
        }
        if let Some(folder) = &choices.folder {
            if !folder.is_absolute() {
                return Err(BackupError::BadFolder(folder.clone()));
            }
            let real = folder
                .canonicalize()
                .map_err(|_| BackupError::NoFolder(folder.clone()))?;
            let root = self.workspace.root();
            let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
            if real.starts_with(&root) {
                return Err(BackupError::BadFolder(folder.clone()));
            }
        }
        let (public_key, wrapped) = archive::new_key(passphrase, work)?;
        self.save(&Settings {
            format: FORMAT,
            public_key,
            wrapped_key: STANDARD.encode(wrapped),
            folder: choices.folder,
            keep_daily: choices.keep_daily.max(1),
            include_prices: choices.include_prices,
        })
    }

    /// What the user chose, or `None` before backups are set up.
    ///
    /// # Errors
    ///
    /// When the settings are there but cannot be read.
    pub fn settings(&self) -> Result<Option<Settings>> {
        let path = self.own_dir().join(SETTINGS);
        match fs::read(&path) {
            Ok(body) => serde_json::from_slice(&body)
                .ok()
                .filter(|settings: &Settings| settings.format == FORMAT)
                .map(Some)
                .ok_or(BackupError::Settings),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(io_error("cannot read", &path)(error)),
        }
    }

    /// How the last try went.
    #[must_use]
    pub fn last_try(&self) -> Option<LastTry> {
        let body = fs::read(self.own_dir().join(LAST)).ok()?;
        serde_json::from_slice(&body).ok()
    }

    /// Whether the day's backup is still to be made: backups are set up, and
    /// the folder holds none from `now`'s day in India, or is not there.
    ///
    /// # Errors
    ///
    /// When the settings or the folder cannot be read.
    pub fn is_due(&self, now: OffsetDateTime) -> Result<bool> {
        if self.settings()?.is_none() {
            return Ok(false);
        }
        let made = match self.list() {
            // Making it says so, and records the failed try.
            Err(BackupError::NoFolder(_)) => return Ok(true),
            list => list?,
        };
        let today = now.to_offset(IST).date();
        Ok(!made
            .iter()
            .any(|backup| backup.created.to_offset(IST).date() == today))
    }

    /// The backups in the backup folder, oldest first.
    ///
    /// # Errors
    ///
    /// When backups are not set up, or the folder cannot be read.
    pub fn list(&self) -> Result<Vec<BackupFile>> {
        let settings = self.settings()?.ok_or(BackupError::NotSetUp)?;
        let folder = self.folder(&settings)?;
        let mut found = Vec::new();
        for entry in fs::read_dir(&folder).map_err(io_error("cannot read", &folder))? {
            let entry = entry.map_err(io_error("cannot read", &folder))?;
            let Some((created, reason)) = read_name(&entry.file_name().to_string_lossy()) else {
                continue;
            };
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_file() {
                found.push(BackupFile {
                    path: entry.path(),
                    created,
                    reason,
                    size: meta.len(),
                });
            }
        }
        found.sort_by(|a, b| (a.created, &a.path).cmp(&(b.created, &b.path)));
        Ok(found)
    }

    /// Make a backup now. `version` is the running FlintTrade's.
    ///
    /// The file appears under its name only once it is whole and on the disk.
    /// Older daily backups past the number kept are then deleted.
    ///
    /// # Errors
    ///
    /// When backups are not set up, another one is being made, the folder is
    /// not there or a file cannot be copied. The try is recorded either way.
    pub fn make(&self, reason: Reason, version: &str) -> Result<Made> {
        let settings = self.settings()?.ok_or(BackupError::NotSetUp)?;
        let _lock = self.lock()?;
        let now = OffsetDateTime::now_utc();
        let work = self.own_dir().join(WORK);
        let made =
            fresh_dir(&work).and_then(|()| self.write(&settings, &work, reason, version, now));
        let _ = fs::remove_dir_all(&work);
        let _ = self.record(&LastTry {
            at_utc: rfc3339(now),
            reason,
            path: made.as_ref().ok().map(|made| made.path.clone()),
            error: made.as_ref().err().map(ToString::to_string),
            missing: made
                .as_ref()
                .map(|made| made.missing.clone())
                .unwrap_or_default(),
        });
        if made.is_ok() {
            // A backup that could not be deleted is tried again next time.
            let _ = self.thin_out(&settings);
        }
        made
    }

    fn write(
        &self,
        settings: &Settings,
        work: &Path,
        reason: Reason,
        version: &str,
        now: OffsetDateTime,
    ) -> Result<Made> {
        let folder = self.folder(settings)?;
        let wrapped = STANDARD
            .decode(&settings.wrapped_key)
            .map_err(|_| BackupError::Settings)?;
        let (path, draft) = free_name(&folder, now, reason);
        clear_drafts(&folder);
        let work = Work {
            dir: work,
            draft: &draft,
        };
        let written = work.write(self, settings, &wrapped, reason, version, now);
        let (files, missing) = match written {
            Ok(written) => written,
            Err(error) => {
                let _ = fs::remove_file(&draft);
                return Err(error);
            }
        };
        fs::rename(&draft, &path).map_err(io_error("cannot publish", &path))?;
        sync_dir(&folder)?;
        Ok(Made {
            path,
            files,
            missing,
        })
    }

    /// Everything a backup looks at: each file's name in the backup, where it
    /// is, and what it is; and the links and special files, which it cannot
    /// copy.
    fn sources(&self) -> Result<(Vec<Source>, Vec<String>)> {
        let root = self.workspace.root();
        let mut odd = Vec::new();
        let mut sources: Vec<Source> = workspace_files(root, &mut |path| {
            odd.push(slash_path(path));
            Ok(())
        })?
        .into_iter()
        .map(|relative| (slash_path(&relative), relative))
        .filter(|(path, _)| !is_desk_file(path))
        .map(|(path, relative)| Source {
            kind: kinds::kind(&path),
            name: format!("{WORKSPACE_PART}/{path}"),
            at: root.join(relative),
            path,
        })
        .collect();
        for (name, at) in self.desk_files() {
            sources.push(Source {
                name: format!("{DESK_PART}/{name}"),
                at,
                kind: Kind::Own,
                path: name,
            });
        }
        Ok((sources, odd))
    }

    /// The desk's own files. On Windows and macOS its folder is the
    /// workspace, whose name differs only in capitals.
    fn desk_files(&self) -> Vec<(String, PathBuf)> {
        let Some(entries) = self.desk.as_ref().and_then(|dir| fs::read_dir(dir).ok()) else {
            return Vec::new();
        };
        let mut files: Vec<(String, PathBuf)> = entries
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .map(|entry| {
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    entry.path(),
                )
            })
            .filter(|(name, _)| is_desk_file(name))
            .collect();
        files.sort();
        files
    }

    /// Delete daily and before-update backups past the number kept.
    fn thin_out(&self, settings: &Settings) -> Result<()> {
        let backups = self.list()?;
        for (reason, keep) in [
            (Reason::Daily, usize::from(settings.keep_daily)),
            (Reason::BeforeUpdate, KEEP_BEFORE_UPDATE),
        ] {
            for old in backups
                .iter()
                .rev()
                .filter(|backup| backup.reason == reason)
                .skip(keep)
            {
                fs::remove_file(&old.path).map_err(io_error("cannot remove", &old.path))?;
            }
        }
        Ok(())
    }

    fn own_dir(&self) -> PathBuf {
        self.workspace.join(BACKUPS_DIR)
    }

    /// The backup folder, which must be there when the user chose it: a drive
    /// that is not plugged in must not become a folder on this one.
    fn folder(&self, settings: &Settings) -> Result<PathBuf> {
        match &settings.folder {
            Some(folder) if folder.is_dir() => Ok(folder.clone()),
            Some(folder) => Err(BackupError::NoFolder(folder.clone())),
            None => {
                let own = self.own_dir();
                create_private_dir(&own)?;
                Ok(own)
            }
        }
    }

    fn lock(&self) -> Result<fs::File> {
        create_private_dir(&self.own_dir())?;
        lease::lock(&self.own_dir().join(LOCK)).map_err(|error| match error {
            LeaseError::Busy(_) => BackupError::Busy,
            other => BackupError::Lock(other),
        })
    }

    fn save(&self, settings: &Settings) -> Result<()> {
        self.replace(
            SETTINGS,
            &serde_json::to_vec_pretty(settings).unwrap_or_default(),
        )
    }

    fn record(&self, last: &LastTry) -> Result<()> {
        self.replace(LAST, &serde_json::to_vec_pretty(last).unwrap_or_default())
    }

    fn replace(&self, name: &str, body: &[u8]) -> Result<()> {
        let dir = self.own_dir();
        create_private_dir_all(&dir)?;
        let path = dir.join(name);
        let draft = sibling(&path, ".new");
        let _ = fs::remove_file(&draft);
        write_private(&draft, body)?;
        fs::rename(&draft, &path).map_err(io_error("cannot write", &path))?;
        sync_dir(&dir)?;
        Ok(())
    }
}

/// A file a backup looks at.
struct Source {
    /// Its name in the backup.
    name: String,
    /// Where it is.
    at: PathBuf,
    /// Its path in the workspace or the desk's folder.
    path: String,
    kind: Kind,
}

/// Where one backup is being written.
struct Work<'a> {
    /// A folder for the copies.
    dir: &'a Path,
    /// The backup, under the name it has until it is whole.
    draft: &'a Path,
}

impl Work<'_> {
    fn write(
        &self,
        backups: &Backups,
        settings: &Settings,
        wrapped: &[u8],
        reason: Reason,
        version: &str,
        now: OffsetDateTime,
    ) -> Result<(usize, Vec<LeftOut>)> {
        let (sources, odd) = backups.sources()?;
        let mut left_out: Vec<LeftOut> = Vec::new();
        // What the user would expect in the backup, and is not.
        let mut problems: Vec<LeftOut> = odd
            .into_iter()
            .map(|path| left(path, "it is a link or a special file"))
            .collect();
        let mut out = archive::Writer::create(self.draft, &settings.public_key, wrapped)?;
        let mut files = Vec::new();
        for source in &sources {
            match source.kind {
                Kind::Scratch => continue,
                Kind::Key => {
                    left_out.push(left(
                        source.path.clone(),
                        "it is a key, or opens only with one",
                    ));
                    continue;
                }
                Kind::Prices if !settings.include_prices => {
                    left_out.push(left(source.path.clone(), "prices can be downloaded again"));
                    continue;
                }
                Kind::Prices | Kind::Own | Kind::Safety(_) => {}
            }
            // DuckDB's log is copied with its database, or not at all.
            if let Some(database) = source.path.strip_suffix(".wal")
                && sources.iter().any(|other| other.path == database)
            {
                continue;
            }
            match self.copy(source)? {
                Copied::Whole(copies) => {
                    for (name, copy, kind) in copies {
                        let (size, sha256) = digest(&copy)?;
                        out.add(&name, &copy, size)
                            .map_err(io_error("cannot write", self.draft))?;
                        fs::remove_file(&copy).map_err(io_error("cannot clear", &copy))?;
                        files.push(SnapshotFile {
                            path: name,
                            kind,
                            size,
                            sha256,
                        });
                    }
                }
                Copied::Gone => {}
                Copied::Restless => {
                    problems.push(left(source.path.clone(), "it was in use and kept changing"))
                }
                Copied::Unreadable => {
                    problems.push(left(source.path.clone(), "the database could not be read"));
                }
            }
        }
        left_out.extend(problems.iter().cloned());
        let count = files.len();
        out.finish(&Manifest {
            format: FORMAT,
            version: version.to_owned(),
            created_utc: rfc3339(now),
            reason,
            files,
            left_out,
        })
        .map_err(io_error("cannot write", self.draft))?;
        Ok((count, problems))
    }

    /// Copy a file, and DuckDB's log beside it, as they were at one moment.
    fn copy(&self, source: &Source) -> Result<Copied> {
        self.copy_waiting(source, &|| std::thread::sleep(COPY_WAIT))
    }

    /// The same, with `wait` for the time between two looks at the file.
    fn copy_waiting(&self, source: &Source, wait: &dyn Fn()) -> Result<Copied> {
        let copy = self.dir.join("file");
        match sqlite::is_sqlite_file(&source.at) {
            Ok(true) => {
                if sqlite::backup(&source.at, &copy).is_err() {
                    let _ = fs::remove_file(&copy);
                    return Ok(Copied::Unreadable);
                }
                set_private(&copy)?;
                return Ok(Copied::Whole(vec![(
                    source.name.clone(),
                    copy,
                    SnapshotKind::Sqlite,
                )]));
            }
            Ok(false) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Copied::Gone),
            Err(error) => return Err(io_error("cannot read", &source.at)(error)),
        }
        let log = sibling(&source.at, ".wal");
        let log_copy = self.dir.join("file.wal");
        for attempt in 0..COPY_TRIES {
            if attempt > 0 {
                wait();
            }
            let before = (stamp(&source.at), stamp(&log));
            if before.0.is_none() {
                return Ok(Copied::Gone);
            }
            for old in [&copy, &log_copy] {
                let _ = fs::remove_file(old);
            }
            let copied = copy_private(&source.at, &copy).and_then(|()| match before.1 {
                Some(_) => copy_private(&log, &log_copy),
                None => Ok(()),
            });
            // A write in the last moments may not show in the file's time yet.
            if [before.0, before.1].into_iter().flatten().any(is_recent) {
                wait();
            }
            // On Windows a database that is open elsewhere cannot be read.
            if copied.is_ok() && before == (stamp(&source.at), stamp(&log)) {
                let mut copies = vec![(source.name.clone(), copy, SnapshotKind::File)];
                if before.1.is_some() {
                    copies.push((format!("{}.wal", source.name), log_copy, SnapshotKind::File));
                }
                return Ok(Copied::Whole(copies));
            }
        }
        for old in [&copy, &log_copy] {
            let _ = fs::remove_file(old);
        }
        Ok(Copied::Restless)
    }
}

enum Copied {
    /// Each copy's name in the backup, where it is and how it was made.
    Whole(Vec<(String, PathBuf, SnapshotKind)>),
    /// The file went away meanwhile.
    Gone,
    /// The file never held still.
    Restless,
    /// SQLite could not read it.
    Unreadable,
}

type Stamp = (u64, SystemTime);

/// A file's size and the time it last changed; `None` when it is not there.
fn stamp(path: &Path) -> Option<Stamp> {
    let meta = path.metadata().ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

fn is_recent((_, changed): Stamp) -> bool {
    changed
        .elapsed()
        .map_or(true, |since| since < Duration::from_secs(2))
}

fn left(path: String, why: &str) -> LeftOut {
    LeftOut {
        path,
        why: why.to_owned(),
    }
}

/// One of the desk's own files, such as `desk-layout.json`.
fn is_desk_file(name: &str) -> bool {
    name.starts_with("desk-") && name.ends_with(".json") && !name.contains('/')
}

fn rfc3339(moment: OffsetDateTime) -> String {
    moment
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

/// The file name of a backup, such as
/// `FlintTrade-20261229T033000Z-daily.ftbackup`.
fn file_name(moment: OffsetDateTime, reason: Reason) -> String {
    let stamp = moment.format(NAME_TIME).unwrap_or_default();
    format!("FlintTrade-{stamp}-{}.{EXTENSION}", reason.word())
}

fn read_name(name: &str) -> Option<(OffsetDateTime, Reason)> {
    let rest = name
        .strip_prefix("FlintTrade-")?
        .strip_suffix(EXTENSION)?
        .strip_suffix('.')?;
    let (stamp, word) = rest.split_once('-')?;
    let reason = Reason::ALL
        .into_iter()
        .find(|reason| reason.word() == word)?;
    let made = PrimitiveDateTime::parse(stamp, NAME_TIME).ok()?;
    Some((made.assume_utc(), reason))
}

/// A name no backup in `folder` has, and the name it has until it is whole.
fn free_name(folder: &Path, mut moment: OffsetDateTime, reason: Reason) -> (PathBuf, PathBuf) {
    loop {
        let path = folder.join(file_name(moment, reason));
        if path.symlink_metadata().is_err() {
            let draft = sibling(&path, ".partial");
            return (path, draft);
        }
        moment += Duration::from_secs(1);
    }
}

/// Remove what a backup that was cut off left behind.
fn clear_drafts(folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name
            .strip_suffix(".partial")
            .is_some_and(|name| read_name(name).is_some())
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// An empty folder at `path`, for this user only.
fn fresh_dir(path: &Path) -> Result<()> {
    if path.symlink_metadata().is_ok() {
        fs::remove_dir_all(path).map_err(io_error("cannot clear", path))?;
    }
    create_private_dir_all(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use time::macros::datetime;

    #[test]
    fn a_file_that_keeps_changing_is_left_out_and_one_that_stops_is_whole() {
        let dir = tempfile::tempdir().expect("tempdir");
        let at = dir.path().join("action_center.duckdb");
        let log = sibling(&at, ".wal");
        fs::write(&log, "log").expect("log");
        let source = Source {
            name: "workspace/action_center.duckdb".to_owned(),
            at: at.clone(),
            path: "action_center.duckdb".to_owned(),
            kind: Kind::Own,
        };
        // Another program writes each time the backup waits, `writes` times.
        // Times to come always count as recent, however slow the computer is.
        let copy = |writes: u64| {
            let round = Cell::new(0);
            let write = || {
                if round.get() <= writes {
                    fs::write(&at, round.get().to_string()).expect("write");
                    let when = SystemTime::now() + Duration::from_secs(3600 + round.get());
                    let file = fs::OpenOptions::new().write(true).open(&at).expect("open");
                    file.set_modified(when).expect("time");
                    round.set(round.get() + 1);
                }
            };
            write();
            let work = Work {
                dir: dir.path(),
                draft: dir.path(),
            };
            work.copy_waiting(&source, &write).expect("copy")
        };
        assert!(matches!(copy(u64::MAX), Copied::Restless));
        assert!(!dir.path().join("file").exists());
        let Copied::Whole(copies) = copy(3) else {
            panic!("it stopped changing");
        };
        let bodies: Vec<_> = copies
            .iter()
            .map(|(_, copy, _)| fs::read_to_string(copy).expect("copy"))
            .collect();
        assert_eq!(bodies, ["3", "log"]);
    }

    #[test]
    fn names_say_when_and_why() {
        let when = datetime!(2026-12-29 03:30:05 UTC);
        for reason in Reason::ALL {
            let name = file_name(when, reason);
            assert_eq!(read_name(&name), Some((when, reason)), "{name}");
        }
        assert_eq!(
            file_name(when, Reason::BeforeUpdate),
            "FlintTrade-20261229T033005Z-before-update.ftbackup"
        );
        for other in [
            "FlintTrade-20261229T033005Z-daily.ftbackup.partial",
            "FlintTrade-20261229T033005Z-mine.ftbackup",
            "FlintTrade-notes.ftbackup",
            "holiday.jpg",
        ] {
            assert_eq!(read_name(other), None, "{other}");
        }
    }

    #[test]
    fn only_the_desks_own_files_are_the_desks() {
        assert!(is_desk_file("desk-layout.json"));
        assert!(!is_desk_file("workspace.json"));
        assert!(!is_desk_file("strategies/desk-a.json"));
    }
}
