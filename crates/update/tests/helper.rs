//! Installing, putting back and going back, on a computer that is a folder.

use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use flinttrade_store::{Snapshot, Workspace, WorkspaceLease};
use flinttrade_update::helper::{Waits, finish, recover, say_started};
use flinttrade_update::machine::{Machine, NotInstalled};
use flinttrade_update::{Installed, Job, Kept, Outcome, Package, Stage};
use sha2::{Digest as _, Sha256};

const WAITS: Waits = Waits {
    close: Duration::from_millis(60),
    start: Duration::from_millis(60),
    look: Duration::from_millis(5),
};

/// What a version does when it opens.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Opens {
    Well,
    /// Changes the workspace's files, then ends.
    Crashes,
    /// Changes them, then never says anything.
    Hangs,
}

struct Computer {
    dir: tempfile::TempDir,
    installed: Rc<RefCell<String>>,
    new: Opens,
    refuses: Option<&'static str>,
    /// How often something was to be installed.
    asked: u32,
    open: bool,
}

impl Computer {
    /// Version 0.1.0 runs, and 0.2.0 is ready.
    fn new(new: Opens) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let this = Self {
            dir,
            installed: Rc::new(RefCell::new("0.1.0".to_owned())),
            new,
            refuses: None,
            asked: 0,
            open: false,
        };
        fs::create_dir_all(this.updates()).expect("updates");
        this.write("journal.txt", "one trade");
        this.write("ticks.duckdb", "prices");
        this.job(&job(&this, "0.2.0", "0.1.0"));
        this
    }

    fn workspace(&self) -> Workspace {
        Workspace::at(self.dir.path().join("flinttrade")).expect("workspace")
    }

    fn updates(&self) -> PathBuf {
        self.workspace().updates_dir()
    }

    fn write(&self, name: &str, body: &str) {
        fs::write(self.workspace().join(name), body).expect("write");
    }

    fn read(&self, name: &str) -> String {
        fs::read_to_string(self.workspace().join(name)).expect("read")
    }

    fn job(&self, job: &Job) {
        let body = serde_json::to_vec(job).expect("job");
        fs::write(self.updates().join("job.json"), body).expect("job");
    }

    fn installed(&self) -> Installed {
        let body = fs::read(self.updates().join("installed.json")).expect("installed");
        serde_json::from_slice(&body).expect("installed")
    }

    fn lease(&self) -> WorkspaceLease {
        WorkspaceLease::acquire(&self.workspace()).expect("lease")
    }

    fn version(&self) -> String {
        self.installed.borrow().clone()
    }

    fn finish(&mut self) -> flinttrade_update::Ended {
        let dir = self.updates();
        let ended = finish(&dir, self, WAITS).expect("finished");
        assert!(!dir.join("job.json").exists());
        ended
    }
}

impl Machine for Computer {
    fn install(&mut self, installer: &Path, sha256: &str) -> Result<(), NotInstalled> {
        self.asked += 1;
        let version = fs::read_to_string(installer).map_err(NotInstalled::unchanged)?;
        assert_eq!(sha256, hash(&version));
        if self.refuses == Some("install") && version == "0.2.0" {
            let error = io::Error::other("the installer ended with 1");
            return Err(NotInstalled::part_way(error));
        }
        if self.refuses == Some("password") {
            let error = io::Error::other("the computer's password was not given");
            return Err(NotInstalled::unchanged(error));
        }
        assert!(!self.open, "installed over a running version");
        *self.installed.borrow_mut() = version;
        Ok(())
    }

    fn open(&mut self) -> io::Result<()> {
        let version = self.version();
        let opens = if version == "0.2.0" {
            self.new
        } else {
            Opens::Well
        };
        let _lease = self.lease();
        if opens != Opens::Well {
            self.write("journal.txt", "half moved to the new layout");
        }
        self.open = opens != Opens::Crashes;
        if opens == Opens::Well {
            say_started(&self.updates(), &version, 1)?;
        }
        Ok(())
    }

    fn has_ended(&mut self) -> bool {
        !self.open
    }

    fn close(&mut self) {
        self.open = false;
    }
}

fn hash(body: &str) -> String {
    Sha256::digest(body.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn kept(computer: &Computer, version: &str) -> Kept {
    let file = format!("installer-{version}");
    fs::write(computer.updates().join(&file), version).expect("installer");
    Kept {
        version: version.to_owned(),
        file,
        sha256: hash(version),
    }
}

fn job(computer: &Computer, to: &str, from: &str) -> Job {
    Job {
        to: kept(computer, to),
        from: kept(computer, from),
        data_format: 1,
        older_files: None,
        package: Package::AppImage,
        desk: PathBuf::from("/nowhere"),
        workspace: computer.workspace().root().to_path_buf(),
        stage: Stage::Waiting,
        snapshot: None,
    }
}

#[test]
fn a_version_that_starts_stays_and_the_one_before_is_kept() {
    let mut computer = Computer::new(Opens::Well);
    let ended = computer.finish();
    assert_eq!((ended.outcome, ended.why), (Outcome::Done, None));
    assert!(ended.note.expect("note").contains("not set up"));
    assert_eq!(computer.version(), "0.2.0");
    let installed = computer.installed();
    assert_eq!(installed.before.version, "0.1.0");
    let snapshot = Snapshot::open(&computer.lease(), &installed.snapshot).expect("snapshot");
    assert!(
        snapshot
            .files()
            .iter()
            .any(|file| file.path == "journal.txt")
    );
}

#[test]
fn a_version_that_does_not_start_is_undone_with_its_files() {
    for (new, why) in [
        (Opens::Crashes, "closed as it started"),
        (Opens::Hangs, "did not start in time"),
    ] {
        let mut computer = Computer::new(new);
        let ended = computer.finish();
        assert_eq!(ended.outcome, Outcome::PutBack);
        assert!(ended.why.expect("why").contains(why));
        assert_eq!(computer.version(), "0.1.0");
        assert_eq!(computer.read("journal.txt"), "one trade");
        assert_eq!(computer.read("ticks.duckdb"), "prices");
        assert!(computer.open, "the old version runs again");
    }
}

#[test]
fn an_installer_that_fails_leaves_the_old_version_running() {
    let mut computer = Computer::new(Opens::Well);
    computer.refuses = Some("install");
    let ended = computer.finish();
    assert_eq!(ended.outcome, Outcome::PutBack);
    assert_eq!(computer.version(), "0.1.0");
    assert!(computer.open);
}

#[test]
fn a_password_that_is_not_given_is_asked_for_once_and_changes_nothing() {
    let mut computer = Computer::new(Opens::Well);
    computer.refuses = Some("password");
    let ended = computer.finish();
    assert_eq!(ended.outcome, Outcome::Unchanged);
    assert!(ended.why.expect("why").contains("password was not given"));
    assert_eq!((computer.version().as_str(), computer.asked), ("0.1.0", 1));
    assert!(computer.open, "the desk is opened again");
}

#[test]
fn nothing_changes_when_flinttrade_stays_open() {
    let mut computer = Computer::new(Opens::Well);
    let _running = computer.lease();
    let ended = computer.finish();
    assert_eq!(ended.outcome, Outcome::Unchanged);
    assert!(ended.why.expect("why").contains("did not close"));
    assert_eq!(computer.version(), "0.1.0");
}

#[test]
fn an_installer_that_was_changed_is_not_run() {
    let mut computer = Computer::new(Opens::Well);
    let changed = computer.updates().join("installer-0.2.0");
    fs::write(&changed, "something else").expect("change");
    let ended = computer.finish();
    assert_eq!(ended.outcome, Outcome::Unchanged);
    assert!(ended.why.expect("why").contains("changed since"));
    assert_eq!(computer.version(), "0.1.0");
    assert!(computer.open, "the desk is opened again");
}

#[test]
fn going_back_brings_older_files_only_when_they_are_needed() {
    for needed in [false, true] {
        let mut computer = Computer::new(Opens::Well);
        computer.finish();
        computer.open = false;
        computer.write("journal.txt", "two trades");
        let mut back = job(&computer, "0.1.0", "0.2.0");
        back.older_files = needed.then(|| computer.installed().snapshot);
        computer.job(&back);
        assert_eq!(computer.finish().outcome, Outcome::Done);
        assert_eq!(computer.version(), "0.1.0");
        let wanted = if needed { "one trade" } else { "two trades" };
        assert_eq!(computer.read("journal.txt"), wanted);
        // And forward again, if the user likes.
        assert_eq!(computer.installed().before.version, "0.2.0");
    }
}

/// The computer stops at `stage`, and `version` is what starts next.
fn stopped_at(stage: Stage, version: &str) -> (Computer, flinttrade_update::Ended) {
    let computer = Computer::new(Opens::Well);
    let mut job = job(&computer, "0.2.0", "0.1.0");
    let snapshot = Snapshot::take(&computer.lease(), "0.1.0").expect("snapshot");
    job.snapshot = Some(snapshot.name().to_owned());
    job.stage = stage;
    computer.job(&job);
    computer.write("journal.txt", "half moved to the new layout");
    recover(&computer.updates(), &computer.lease(), version).expect("recovered");
    assert!(!computer.updates().join("job.json").exists());
    let body = fs::read(computer.updates().join("result.json")).expect("result");
    let ended = serde_json::from_slice(&body).expect("result");
    (computer, ended)
}

#[test]
fn a_computer_that_stops_part_way_starts_on_files_that_fit() {
    let (computer, ended) = stopped_at(Stage::Starting, "0.2.0");
    assert_eq!(ended.outcome, Outcome::Done);
    assert_eq!(computer.installed().before.version, "0.1.0");

    let (computer, ended) = stopped_at(Stage::Undoing, "0.1.0");
    assert_eq!(ended.outcome, Outcome::PutBack);
    assert_eq!(computer.read("journal.txt"), "one trade");

    // Nothing had opened the files yet, so they are left alone.
    let (computer, ended) = stopped_at(Stage::Installing, "0.1.0");
    assert_eq!(ended.outcome, Outcome::Unchanged);
    assert_eq!(computer.read("journal.txt"), "half moved to the new layout");
}
