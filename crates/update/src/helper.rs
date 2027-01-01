//! The helper that installs a version while FlintTrade is closed.
//!
//! It is a copy of the engine that was running, so it works whatever state
//! the installed programs are in.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use flinttrade_store::backup::{BackupError, Backups, Reason, desk_folder};
use flinttrade_store::{LeaseError, Snapshot, Workspace, WorkspaceLease};
use sha2::{Digest as _, Sha256};

use crate::machine::Machine;
use crate::state::{self, Installed, Job, Outcome, Result as Ended, Stage, Started};

/// How long the helper waits.
#[derive(Debug, Clone, Copy)]
pub struct Waits {
    /// For FlintTrade to close.
    pub close: Duration,
    /// For the new version to say that it runs.
    pub start: Duration,
    /// Between two looks.
    pub look: Duration,
}

impl Default for Waits {
    fn default() -> Self {
        Self {
            close: Duration::from_secs(120),
            start: Duration::from_secs(180),
            look: Duration::from_millis(250),
        }
    }
}

/// Do the job in the updates folder `dir`, and say there how it ended.
///
/// # Errors
///
/// When there is no job, another helper is at it, or its end cannot be
/// written down.
pub fn finish(dir: &Path, machine: &mut dyn Machine, waits: Waits) -> io::Result<Ended> {
    let _lock = lock(dir)?.ok_or_else(|| io::Error::other("another update is going on"))?;
    let job = job(dir).ok_or_else(|| io::Error::other("there is no update to do"))?;
    let mut work = Work {
        dir,
        job,
        machine,
        waits,
        note: None,
    };
    let (outcome, why) = work.run();
    let ended = work.ended(outcome, why);
    state::write(dir, state::RESULT, &ended)?;
    state::clear(dir, state::JOB)?;
    Ok(ended)
}

/// The installation that is going on, if there is one.
#[must_use]
pub fn job(dir: &Path) -> Option<Job> {
    state::read(dir, state::JOB)
}

/// The helper's lock, or `None` while a helper holds it.
pub(crate) fn lock(dir: &Path) -> io::Result<Option<File>> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(state::LOCK))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

struct Work<'a> {
    dir: &'a Path,
    job: Job,
    machine: &'a mut dyn Machine,
    waits: Waits,
    note: Option<String>,
}

type Step<T> = Result<T, String>;

/// Why the new version is not there.
enum Failed {
    /// The old version is still installed, whole.
    Untouched(String),
    /// The old version has to be put back.
    PartWay(String),
}

impl From<String> for Failed {
    fn from(why: String) -> Self {
        Self::PartWay(why)
    }
}

impl Work<'_> {
    fn run(&mut self) -> (Outcome, Option<String>) {
        let lease = match self.lease("FlintTrade did not close") {
            Ok(lease) => lease,
            Err(why) => return (Outcome::Unchanged, Some(why)),
        };
        if let Err(why) = self.prepare(lease) {
            // The desk has closed, so open it again.
            let _ = self.machine.open();
            return (Outcome::Unchanged, Some(why));
        }
        let why = match self.install_new() {
            Ok(()) => return (Outcome::Done, None),
            Err(Failed::Untouched(why)) => {
                let _ = self.machine.open();
                return (Outcome::Unchanged, Some(why));
            }
            Err(Failed::PartWay(why)) => why,
        };
        match self.undo() {
            Ok(()) => (Outcome::PutBack, Some(why)),
            Err(also) => (Outcome::NeedsHelp, Some(format!("{why}; then {also}"))),
        }
    }

    /// Everything that can fail before anything changes.
    fn prepare(&mut self, lease: WorkspaceLease) -> Step<()> {
        self.installer(&self.job.to)?;
        self.installer(&self.job.from)?;
        let snapshot = Backups::before_update(&lease, &self.job.from.version).map_err(text)?;
        self.job.snapshot = Some(snapshot.name().to_owned());
        if let Some(name) = &self.job.older_files {
            Snapshot::open(&lease, name)
                .and_then(|older| older.verify())
                .map_err(text)?;
        }
        let backups = Backups::new(lease.workspace(), desk_folder());
        match backups.make(Reason::BeforeUpdate, &self.job.from.version) {
            Ok(_) => {}
            Err(BackupError::NotSetUp) => {
                self.note = Some(
                    "No encrypted backup was made, because backups are not set up.".to_owned(),
                );
            }
            // The snapshot is what an undo needs; this one is for the user.
            Err(error) => self.note = Some(format!("The encrypted backup was not made: {error}.")),
        }
        self.stage(Stage::Installing)
    }

    fn install_new(&mut self) -> Result<(), Failed> {
        let installer = self.installer(&self.job.to)?;
        self.machine
            .install(&installer, &self.job.to.sha256)
            .map_err(|failed| {
                let why = text(failed.error);
                if failed.changed {
                    Failed::PartWay(why)
                } else {
                    Failed::Untouched(why)
                }
            })?;
        if let Some(name) = self.job.older_files.clone() {
            let lease = self.lease("the workspace is in use")?;
            older_files(&lease, &name)?;
        }
        self.start(&self.job.to.version.clone())?;
        let installed = Installed {
            current: self.job.to.clone(),
            before: self.job.from.clone(),
            snapshot: self.job.snapshot.clone().unwrap_or_default(),
            data_format: self.job.data_format,
        };
        let last: Option<Installed> = state::read(self.dir, state::INSTALLED);
        // It runs, so a failure here only costs the way back.
        if let Err(error) = state::write(self.dir, state::INSTALLED, &installed) {
            self.note = Some(format!("Going back will not be possible: {error}."));
        } else {
            self.tidy(last.as_ref(), &installed);
        }
        Ok(())
    }

    /// Remove what only the installation before this one needed.
    fn tidy(&self, last: Option<&Installed>, now: &Installed) {
        let Some(last) = last else { return };
        for old in [&last.current, &last.before] {
            if old.file != now.current.file && old.file != now.before.file {
                let _ = fs::remove_file(self.dir.join(&old.file));
            }
        }
        if let Ok(workspace) = Workspace::at(&self.job.workspace)
            && !last.snapshot.is_empty()
            && !last.snapshot.contains(['/', '\\'])
            && last.snapshot != now.snapshot
        {
            let _ = fs::remove_dir_all(workspace.snapshots_dir().join(&last.snapshot));
        }
    }

    fn undo(&mut self) -> Step<()> {
        self.stage(Stage::Undoing)?;
        self.machine.close();
        let lease = self.lease("the new version did not close")?;
        put_back(&lease, self.job.snapshot.as_deref())?;
        drop(lease);
        let installer = self.installer(&self.job.from)?;
        self.machine
            .install(&installer, &self.job.from.sha256)
            .map_err(|failed| text(failed.error))?;
        self.start(&self.job.from.version.clone())
    }

    /// Open the desk and wait for `version` to say that it runs.
    fn start(&mut self, version: &str) -> Step<()> {
        if self.job.stage != Stage::Undoing {
            self.stage(Stage::Starting)?;
        }
        state::clear(self.dir, state::STARTED).map_err(text)?;
        self.machine.open().map_err(text)?;
        let until = Instant::now() + self.waits.start;
        loop {
            if let Some(started) = state::read::<Started>(self.dir, state::STARTED) {
                return if started.version == version {
                    Ok(())
                } else {
                    Err(format!("version {} started instead", started.version))
                };
            }
            if self.machine.has_ended() {
                return Err(format!("version {version} closed as it started"));
            }
            if Instant::now() >= until {
                return Err(format!("version {version} did not start in time"));
            }
            thread::sleep(self.waits.look);
        }
    }

    fn lease(&self, busy: &str) -> Step<WorkspaceLease> {
        let workspace = Workspace::at(&self.job.workspace).map_err(text)?;
        let until = Instant::now() + self.waits.close;
        loop {
            match WorkspaceLease::acquire(&workspace) {
                Ok(lease) => return Ok(lease),
                Err(LeaseError::Busy(_)) if Instant::now() < until => {
                    thread::sleep(self.waits.look);
                }
                Err(LeaseError::Busy(_)) => return Err(busy.to_owned()),
                Err(error) => return Err(text(error)),
            }
        }
    }

    /// The installer's path, once its contents are what was proved.
    fn installer(&self, kept: &state::Kept) -> Step<PathBuf> {
        let path = self.dir.join(&kept.file);
        let sha256 = sha256(&path).map_err(|error| format!("{}: {error}", kept.file))?;
        if sha256 == kept.sha256 {
            Ok(path)
        } else {
            Err(format!("{} has changed since it was checked", kept.file))
        }
    }

    fn stage(&mut self, stage: Stage) -> Step<()> {
        self.job.stage = stage;
        state::write(self.dir, state::JOB, &self.job).map_err(text)
    }

    fn ended(&self, outcome: Outcome, why: Option<String>) -> Ended {
        Ended {
            wanted: self.job.to.version.clone(),
            from: self.job.from.version.clone(),
            outcome,
            why,
            note: self.note.clone(),
        }
    }
}

/// Finish what a helper left when the computer stopped, before the engine
/// opens any file. `version` is the one that is starting.
///
/// # Errors
///
/// When the workspace's files cannot be put right. The engine must not start
/// on them.
pub fn recover(dir: &Path, lease: &WorkspaceLease, version: &str) -> io::Result<()> {
    if !dir.join(state::JOB).exists() {
        return Ok(());
    }
    // A helper at work is waiting for this very start.
    let Some(_lock) = lock(dir)? else {
        return Ok(());
    };
    let Some(job) = state::read::<Job>(dir, state::JOB) else {
        return state::clear(dir, state::JOB);
    };
    let mut why = "the computer or the update stopped part way".to_owned();
    let outcome = if version == job.to.version {
        if let (Stage::Installing, Some(name)) = (job.stage, &job.older_files) {
            older_files(lease, name).map_err(io::Error::other)?;
        }
        let installed = Installed {
            current: job.to.clone(),
            before: job.from.clone(),
            snapshot: job.snapshot.clone().unwrap_or_default(),
            data_format: job.data_format,
        };
        state::write(dir, state::INSTALLED, &installed)?;
        Outcome::Done
    } else if matches!(job.stage, Stage::Starting | Stage::Undoing) {
        // The other version may have changed the files.
        put_back(lease, job.snapshot.as_deref()).map_err(io::Error::other)?;
        Outcome::PutBack
    } else {
        why.push_str("; nothing was changed");
        Outcome::Unchanged
    };
    let ended = Ended {
        wanted: job.to.version,
        from: job.from.version,
        why: (outcome != Outcome::Done).then_some(why),
        outcome,
        note: None,
    };
    state::write(dir, state::RESULT, &ended)?;
    state::clear(dir, state::JOB)
}

/// Say that `version` runs. The engine calls this once it has answered for a
/// little while.
///
/// # Errors
///
/// When it cannot be written.
pub fn say_started(dir: &Path, version: &str, data_format: u32) -> io::Result<()> {
    if !dir.join(state::JOB).exists() {
        return Ok(());
    }
    let started = Started {
        version: version.to_owned(),
        data_format,
    };
    state::write(dir, state::STARTED, &started)
}

fn put_back(lease: &WorkspaceLease, snapshot: Option<&str>) -> Step<()> {
    let name = snapshot.ok_or("there is no copy of the workspace")?;
    Snapshot::open(lease, name)
        .and_then(|snapshot| snapshot.restore(lease))
        .map(|_| ())
        .map_err(text)
}

fn older_files(lease: &WorkspaceLease, name: &str) -> Step<()> {
    let snapshot = Snapshot::open(lease, name).map_err(text)?;
    Backups::new(lease.workspace(), None)
        .restore_snapshot(lease, &snapshot)
        .map(|_| ())
        .map_err(text)
}

/// A file's SHA-256, in lower-case hex.
pub(crate) fn sha256(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 1 << 16];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok(hex(hasher));
        }
        hasher.update(&buffer[..read]);
    }
}

pub(crate) fn hex(hasher: Sha256) -> String {
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[expect(clippy::needless_pass_by_value, reason = "passed to map_err")]
fn text(error: impl ToString) -> String {
    error.to_string()
}
