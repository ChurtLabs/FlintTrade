//! "Delete everything": what FlintTrade keeps on this computer, and removing
//! it for good.
//!
//! That is the workspace, with its keys, records, prices and the backups kept
//! in it, the desk's own settings folder, and its logs. Folders the user chose
//! for backups, prices or the audit log may hold more than that, so they stay,
//! and are named.
//!
//! Files that are in use cannot all be removed, so a helper process does it
//! once FlintTrade has closed: [`Everything::erase`] first takes the lease.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

use crate::account::forget_vault_password;
use crate::audit_chain::AuditChain;
use crate::backup::{Backups, EXTENSION, desk_folder};
use crate::lease::{LeaseError, WorkspaceLease};
use crate::workspace::{BACKUPS_DIR, Workspace, expand_user, home_dir};

const LOOK: Duration = Duration::from_millis(250);

/// How long [`Everything::erase`] waits.
#[derive(Debug, Clone, Copy)]
pub struct Waits {
    /// For FlintTrade to close.
    pub close: Duration,
    /// From then, for the desk to write its last files and end.
    pub settle: Duration,
    /// For another program to let go of a file.
    pub held: Duration,
}

impl Default for Waits {
    fn default() -> Self {
        Self {
            close: Duration::from_secs(120),
            settle: Duration::from_secs(2),
            held: Duration::from_secs(15),
        }
    }
}

/// What one of the folders is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    /// The workspace: keys, accounts, records, prices, strategies.
    Workspace,
    /// The desk's layouts and look.
    Desk,
    /// The desk's and the engine's logs.
    Logs,
}

/// A folder that goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Goes {
    /// What it is.
    pub what: What,
    /// Where it is.
    pub path: PathBuf,
    /// How much it holds, in bytes.
    pub size: u64,
}

/// Everything could not be listed or removed.
#[derive(Debug, thiserror::Error)]
pub enum EraseError {
    /// The workspace is not a folder that is FlintTrade's alone.
    #[error(
        "{0} is not a folder that only FlintTrade uses, so it is not deleted; delete what you want in it yourself"
    )]
    NotOurs(PathBuf),
    /// FlintTrade did not close.
    #[error("FlintTrade did not close, so nothing was deleted")]
    StillOpen,
    /// The workspace cannot be claimed.
    #[error("{0}")]
    Lease(LeaseError),
    /// Some files stayed.
    #[error("some files could not be deleted, such as {path}: {source}")]
    Left {
        /// One of them.
        path: PathBuf,
        /// Why.
        source: io::Error,
    },
    /// The broker vault's password stayed in the system keychain. The files
    /// went all the same, except those in `files`.
    #[error(
        "the password of your saved broker keys is still in this computer's keychain ({source}); remove the entry named FlintTrade vault there yourself{}",
        .files.as_ref().map(|files| format!("; also, {files}")).unwrap_or_default()
    )]
    Keychain {
        /// Why.
        source: io::Error,
        /// What else stayed.
        files: Option<Box<EraseError>>,
    },
}

/// What FlintTrade keeps on this computer.
#[derive(Debug, Clone)]
pub struct Everything {
    workspace: Workspace,
    others: Vec<(What, PathBuf)>,
}

impl Everything {
    /// Of `workspace` and this user's desk.
    #[must_use]
    pub fn of(workspace: &Workspace) -> Self {
        let others = desk_folder()
            .map(|folder| (What::Desk, folder))
            .into_iter()
            .chain(log_folder().map(|folder| (What::Logs, folder)));
        Self::with(workspace, others.collect())
    }

    /// Of `workspace` and these folders.
    #[must_use]
    pub fn with(workspace: &Workspace, others: Vec<(What, PathBuf)>) -> Self {
        Self {
            workspace: workspace.clone(),
            others,
        }
    }

    /// The folders that go, each once.
    ///
    /// # Errors
    ///
    /// [`EraseError::NotOurs`] when the workspace may hold more than
    /// FlintTrade's files.
    pub fn goes(&self) -> Result<Vec<Goes>, EraseError> {
        let root = self.root()?;
        let mut goes = vec![Goes {
            what: What::Workspace,
            size: size(&root),
            path: root,
        }];
        for (what, path) in &self.others {
            let Ok(path) = path.canonicalize() else {
                continue;
            };
            // On macOS and Windows the desk's folder is the workspace.
            if goes.iter().any(|folder| path.starts_with(&folder.path)) || is_shared(&path) {
                continue;
            }
            goes.push(Goes {
                what: *what,
                size: size(&path),
                path,
            });
        }
        Ok(goes)
    }

    /// The folders outside all of those that the user chose for backups,
    /// prices, archives or the audit log. They stay.
    #[must_use]
    pub fn stays(&self) -> Vec<PathBuf> {
        let root = self.workspace.root();
        let backups = Backups::new(&self.workspace, None).settings();
        let settings: Option<Value> = fs::read(root.join("workspace.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        let storage = settings
            .as_ref()
            .and_then(|settings| settings.get("storage")?.as_object())
            .into_iter()
            .flat_map(|storage| storage.values())
            .filter_map(|folder| Some(expand_user(PathBuf::from(folder.as_str()?))));
        let audit = AuditChain::for_workspace(root).map(|log| log.dir().to_path_buf());
        let goes = self.goes().unwrap_or_default();
        let mut stays: Vec<PathBuf> = Vec::new();
        for folder in (backups.ok().flatten().and_then(|backups| backups.folder))
            .into_iter()
            .chain(storage)
            .chain(audit)
            .filter(|folder| folder.is_absolute())
            .filter_map(|folder| folder.canonicalize().ok())
        {
            let covered = |by: &Path| folder.starts_with(by);
            if !goes.iter().any(|gone| covered(&gone.path)) && !stays.iter().any(|one| covered(one))
            {
                stays.push(folder);
            }
        }
        stays
    }

    /// Whether the workspace holds backups, which go with it.
    #[must_use]
    pub fn has_backups_inside(&self) -> bool {
        fs::read_dir(self.workspace.join(BACKUPS_DIR)).is_ok_and(|files| {
            files
                .filter_map(Result::ok)
                .any(|file| file.path().extension().is_some_and(|end| end == EXTENSION))
        })
    }

    /// The workspace's real folder, if it is one to remove.
    fn root(&self) -> Result<PathBuf, EraseError> {
        let given = self.workspace.root();
        let not_ours = || EraseError::NotOurs(given.to_path_buf());
        let root = given.canonicalize().map_err(|_| not_ours())?;
        let used = ["workspace.json", "auth.db"]
            .iter()
            .any(|name| root.join(name).is_file());
        if used && !is_shared(&root) {
            Ok(root)
        } else {
            Err(not_ours())
        }
    }

    /// Waits for FlintTrade to close, then removes it all, the vault's
    /// password in the system keychain too. Call
    /// [`use_keychain`](crate::account::use_keychain) before.
    ///
    /// # Errors
    ///
    /// When it did not close, and then nothing is removed, or when some files
    /// or the keychain's entry stayed.
    pub fn erase(&self, waits: Waits) -> Result<(), EraseError> {
        self.erase_with(waits, forget_vault_password)
    }

    fn erase_with(
        &self,
        waits: Waits,
        forget: impl FnOnce(&Path) -> io::Result<()>,
    ) -> Result<(), EraseError> {
        let lease = self.lease(waits.close)?;
        let folders = self.goes()?;
        thread::sleep(waits.settle);
        // A file in the workspace names the keychain's entry, so this is
        // first. A keychain that does not answer keeps no file here.
        let forgotten = forget(&folders[0].path);
        let removed = remove(&folders, lease, waits.held);
        match forgotten {
            Ok(()) => removed,
            Err(source) => Err(EraseError::Keychain {
                source,
                files: removed.err().map(Box::new),
            }),
        }
    }

    fn lease(&self, close: Duration) -> Result<WorkspaceLease, EraseError> {
        let until = Instant::now() + close;
        loop {
            match WorkspaceLease::acquire(&self.workspace) {
                Ok(lease) => return Ok(lease),
                Err(LeaseError::Busy(_)) if Instant::now() < until => thread::sleep(LOOK),
                Err(LeaseError::Busy(_)) => return Err(EraseError::StillOpen),
                Err(error) => return Err(EraseError::Lease(error)),
            }
        }
    }
}

/// Removes `folders`, the workspace first, trying for `held` while another
/// program has a file open.
fn remove(folders: &[Goes], lease: WorkspaceLease, held: Duration) -> Result<(), EraseError> {
    let until = Instant::now() + held;
    // The workspace first, as the keys are in it.
    let clear_all = || {
        let mut left = None;
        for folder in folders {
            left = left.or(clear(&folder.path));
        }
        left
    };
    while clear_all().is_some() && Instant::now() < until {
        thread::sleep(LOOK);
    }
    // The locks are the last to go, and some systems keep a file that is
    // open.
    drop(lease);
    if let Some((path, source)) = clear_all() {
        return Err(EraseError::Left { path, source });
    }
    let root = &folders[0].path;
    if let (Some(parent), Some(name)) = (root.parent(), root.file_name()) {
        let name = name.to_string_lossy();
        let beside = ["backend-instance.lock", "maintenance"]
            .iter()
            .find_map(|end| clear(&parent.join(format!(".{name}.{end}"))));
        if let Some((path, source)) = beside {
            return Err(EraseError::Left { path, source });
        }
    }
    // `FlintTrade` over its logs, when nothing else is in it.
    for folder in folders {
        if folder.what == What::Logs
            && let Some(parent) = folder
                .path
                .parent()
                .filter(|dir| dir.ends_with("FlintTrade"))
        {
            let _ = fs::remove_dir(parent);
        }
    }
    Ok(())
}

/// Where the desk keeps its log and its engine's, as the desk's `logbook`
/// has it.
fn log_folder() -> Option<PathBuf> {
    let from = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    if cfg!(target_os = "macos") {
        Some(home_dir()?.join("Library/Logs/FlintTrade"))
    } else if cfg!(windows) {
        let local = from("LOCALAPPDATA").or_else(|| from("APPDATA"));
        Some(local?.join("FlintTrade").join("logs"))
    } else {
        let state = from("XDG_STATE_HOME").or_else(|| Some(home_dir()?.join(".local/state")));
        Some(state?.join("FlintTrade").join("logs"))
    }
}

/// Whether `path` is, or holds, the home folder, this program, or the whole
/// disk.
fn is_shared(path: &Path) -> bool {
    let holds = |inner: Option<PathBuf>| {
        inner
            .and_then(|inner| inner.canonicalize().ok())
            .is_some_and(|inner| inner.starts_with(path))
    };
    path.parent().is_none() || holds(home_dir()) || holds(std::env::current_exe().ok())
}

fn size(path: &Path) -> u64 {
    let Ok(metadata) = path.symlink_metadata() else {
        return 0;
    };
    if !metadata.is_dir() {
        return metadata.len();
    }
    fs::read_dir(path).map_or(0, |inner| {
        inner
            .filter_map(Result::ok)
            .map(|entry| size(&entry.path()))
            .sum()
    })
}

/// Removes `path` and all in it, links themselves and not what they lead to.
/// It goes on past what it cannot remove, and says one of those.
fn clear(path: &Path) -> Option<(PathBuf, io::Error)> {
    let metadata = match path.symlink_metadata() {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => return Some((path.to_path_buf(), error)),
    };
    let mut left = None;
    let removed = if metadata.is_dir() {
        match fs::read_dir(path) {
            Ok(inner) => {
                for entry in inner.filter_map(Result::ok) {
                    left = clear(&entry.path()).or(left);
                }
            }
            Err(error) => return Some((path.to_path_buf(), error)),
        }
        fs::remove_dir(path)
    } else {
        fs::remove_file(path).or_else(|error| {
            // A link to a folder is removed as a folder on Windows.
            if cfg!(windows) && metadata.is_symlink() {
                fs::remove_dir(path)
            } else {
                Err(error)
            }
        })
    };
    left.or_else(|| {
        removed
            .err()
            .filter(|error| error.kind() != io::ErrorKind::NotFound)
            .map(|error| (path.to_path_buf(), error))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO_WAIT: Waits = Waits {
        close: Duration::from_millis(20),
        settle: Duration::ZERO,
        held: Duration::from_millis(20),
    };

    struct Computer {
        dir: tempfile::TempDir,
        workspace: Workspace,
    }

    impl Computer {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("folder");
            let workspace = Workspace::at(dir.path().join("flinttrade")).expect("workspace");
            let this = Self { dir, workspace };
            for file in [
                "flinttrade/workspace.json",
                "flinttrade/secrets/ai_providers.json",
                "flinttrade/desk/layouts.json",
                "config/look.json",
                "state/FlintTrade/logs/desk.log",
                "mine/diary.txt",
            ] {
                let path = this.path(file);
                fs::create_dir_all(path.parent().expect("parent")).expect("folder");
                fs::write(path, "12345").expect("file");
            }
            this
        }

        fn path(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }

        fn everything(&self) -> Everything {
            Everything::with(
                &self.workspace,
                vec![
                    (What::Desk, self.path("config")),
                    (What::Logs, self.path("state/FlintTrade/logs")),
                    (What::Desk, self.path("flinttrade/desk")),
                    (What::Logs, self.path("nowhere")),
                ],
            )
        }
    }

    #[test]
    fn every_folder_is_listed_once_and_nothing_else_is_touched() {
        let computer = Computer::new();
        let everything = computer.everything();
        let goes = everything.goes().expect("list");
        let what: Vec<_> = goes
            .iter()
            .map(|folder| (folder.what, folder.size))
            .collect();
        assert_eq!(
            what,
            [(What::Workspace, 15), (What::Desk, 5), (What::Logs, 5)]
        );
        #[cfg(unix)]
        std::os::unix::fs::symlink(computer.path("mine"), computer.path("flinttrade/link"))
            .expect("link");
        everything.erase(NO_WAIT).expect("erased");
        let left: Vec<_> = fs::read_dir(computer.dir.path())
            .expect("list")
            .map(|entry| entry.expect("entry").file_name())
            .filter(|name| name != "state")
            .collect();
        assert_eq!(left, ["mine"]);
        assert!(!computer.path("state/FlintTrade").exists());
        assert!(computer.path("mine/diary.txt").is_file());
    }

    #[test]
    fn the_keychain_is_asked_first_and_a_refusal_stops_nothing_but_is_named() {
        let computer = Computer::new();
        let secret = computer.path("flinttrade/secrets/ai_providers.json");
        let refused = computer.everything().erase_with(NO_WAIT, |root| {
            assert!(
                root.join("secrets/ai_providers.json").is_file(),
                "asked too late"
            );
            Err(io::ErrorKind::TimedOut.into())
        });
        let Err(error @ EraseError::Keychain { files: None, .. }) = refused else {
            panic!("the refusal is not named: {refused:?}");
        };
        assert!(error.to_string().contains("FlintTrade vault"));
        assert!(!secret.exists());
    }

    #[test]
    fn the_keychain_is_left_alone_when_nothing_is_deleted() {
        let computer = Computer::new();
        let _running = WorkspaceLease::acquire(&computer.workspace).expect("lease");
        let refused = computer
            .everything()
            .erase_with(NO_WAIT, |_| panic!("FlintTrade is still open"));
        assert!(matches!(refused, Err(EraseError::StillOpen)));
    }

    #[test]
    fn nothing_goes_while_flinttrade_runs() {
        let computer = Computer::new();
        let _running = WorkspaceLease::acquire(&computer.workspace).expect("lease");
        let refused = computer.everything().erase(NO_WAIT);
        assert!(matches!(refused, Err(EraseError::StillOpen)));
        assert!(
            computer
                .path("flinttrade/secrets/ai_providers.json")
                .is_file()
        );
    }

    #[test]
    fn a_folder_that_is_not_flinttrades_alone_stays() {
        let computer = Computer::new();
        // A workspace that was pointed at a folder above this program.
        let program = std::env::current_exe().expect("program");
        let above = program.parent().and_then(Path::parent).expect("parent");
        for root in [
            computer.path("mine"),
            above.to_path_buf(),
            PathBuf::from("/"),
        ] {
            let workspace = Workspace::at(root).expect("workspace");
            let goes = Everything::with(&workspace, Vec::new()).goes();
            assert!(matches!(goes, Err(EraseError::NotOurs(_))));
        }
        assert!(is_shared(above));
    }

    #[test]
    fn folders_the_user_chose_stay_and_are_named() {
        let computer = Computer::new();
        let everything = computer.everything();
        assert_eq!(everything.stays(), Vec::<PathBuf>::new());
        for folder in ["copies", "prices"] {
            fs::create_dir(computer.path(folder)).expect("folder");
        }
        let storage = serde_json::json!({
            "storage": {"parquet": computer.path("prices"), "archive": "./archive"},
        });
        fs::write(
            computer.path("flinttrade/workspace.json"),
            storage.to_string(),
        )
        .expect("settings");
        Backups::new(&computer.workspace, None)
            .set_up_with(
                &"a long passphrase".to_owned().into(),
                crate::backup::Choices {
                    folder: Some(computer.path("copies")),
                    ..Default::default()
                },
                2,
            )
            .expect("set up");
        let real = |name: &str| computer.path(name).canonicalize().expect("folder");
        assert_eq!(everything.stays(), [real("copies"), real("prices")]);
        assert!(!everything.has_backups_inside());
        fs::create_dir_all(computer.path("flinttrade/backups")).expect("folder");
        fs::write(computer.path("flinttrade/backups/one.ftbackup"), "1").expect("backup");
        assert!(everything.has_backups_inside());
        everything.erase(NO_WAIT).expect("erased");
        assert!(computer.path("copies").is_dir() && computer.path("prices").is_dir());
    }
}
