//! What automation keeps in the workspace: each job's record, the strategy
//! schedules and what the user was told.

use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use flinttrade_automation::strategy_schedule::Schedule;
use flinttrade_core::ist::IstDateTime;
use flinttrade_store::files::{create_private_folders, save_whole};
use serde::{Deserialize, Serialize};
use time::Date;

/// The folder in the workspace, and the file in it.
pub const FOLDER: &str = "automation";
const FILE: &str = "state.json";
/// The notes kept; the oldest go first.
const NOTES: usize = 100;
/// The moments a job remembers having done.
const DONE: usize = 10;

time::serde::format_description!(ymd, Date, "[year]-[month]-[day]");

/// One job's record.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct JobRecord {
    pub paused: bool,
    pub last_run: Option<IstDateTime>,
    pub run_count: u64,
    pub error_count: u64,
    /// Why its last run failed.
    pub problem: Option<String>,
    /// The moments of the day it has dealt with.
    pub done: VecDeque<IstDateTime>,
}

impl JobRecord {
    /// Counts a run that ended at `at`.
    pub fn ran(&mut self, at: IstDateTime, problem: Option<String>) {
        self.last_run = Some(at);
        self.run_count += 1;
        self.error_count += u64::from(problem.is_some());
        self.problem = problem;
    }

    /// Remembers `moment` as dealt with. `false` when it was already.
    pub fn take(&mut self, moment: IstDateTime) -> bool {
        if self.done.contains(&moment) {
            return false;
        }
        self.done.push_back(moment);
        while self.done.len() > DONE {
            self.done.pop_front();
        }
        true
    }
}

/// What a note is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum About {
    /// Shares that began to match a scan alert.
    Scan,
    /// The day's report is ready.
    Report,
    /// Intraday positions are about to be closed.
    SquareOff,
    /// No broker is signed in.
    SignIn,
    /// A strategy schedule did, or did not do, something.
    Schedule,
}

/// Something the user was told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    /// Its number, never used again.
    pub id: u64,
    pub at: IstDateTime,
    pub about: About,
    /// It tells of something that went wrong or needs the user.
    pub warning: bool,
    pub title: String,
    pub body: String,
}

/// Everything in the file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub jobs: BTreeMap<String, JobRecord>,
    pub last_schedule: u64,
    pub schedules: Vec<Schedule>,
    pub last_note: u64,
    /// The newest last.
    pub notes: VecDeque<Note>,
    /// The last day the kill switch was pressed on.
    #[serde(with = "ymd::option")]
    pub killed_on: Option<Date>,
}

impl State {
    pub fn job(&mut self, name: &str) -> &mut JobRecord {
        self.jobs.entry(name.to_owned()).or_default()
    }

    pub fn tell(&mut self, at: IstDateTime, about: About, warning: bool, words: (String, String)) {
        self.last_note += 1;
        self.notes.push_back(Note {
            id: self.last_note,
            at,
            about,
            warning,
            title: words.0,
            body: words.1,
        });
        while self.notes.len() > NOTES {
            self.notes.pop_front();
        }
    }
}

/// The file could not be read or written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unkept;

/// The file of one workspace. One that can't be read is never written over.
pub struct Kept {
    file: PathBuf,
    state: Mutex<Option<State>>,
}

impl Kept {
    pub fn open(workspace: &Path) -> Self {
        let file = workspace.join(FOLDER).join(FILE);
        let state = match std::fs::read(&file) {
            Ok(text) => serde_json::from_slice(&text)
                .inspect_err(|error| eprintln!("flinttrade-host: {}: {error}", file.display()))
                .ok(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Some(State::default()),
            Err(error) => {
                eprintln!("flinttrade-host: {}: {error}", file.display());
                None
            }
        };
        Self {
            file,
            state: Mutex::new(state),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<State>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn read<T>(&self, look: impl FnOnce(&State) -> T) -> Result<T, Unkept> {
        self.lock().as_ref().map(look).ok_or(Unkept)
    }

    /// Changes it and saves it, or leaves it as it was.
    pub fn change<T>(&self, act: impl FnOnce(&mut State) -> T) -> Result<T, Unkept> {
        let mut held = self.lock();
        let mut state = held.as_ref().ok_or(Unkept)?.clone();
        let done = act(&mut state);
        let save = || {
            if let Some(folder) = self.file.parent() {
                create_private_folders(folder)?;
            }
            save_whole(&self.file, &serde_json::to_vec_pretty(&state)?)
        };
        save().map_err(|error: io::Error| {
            eprintln!("flinttrade-host: {}: {error}", self.file.display());
            Unkept
        })?;
        *held = Some(state);
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    use time::macros::{date, time};

    use super::*;

    fn at(hour: u8) -> IstDateTime {
        IstDateTime::new(
            date!(2026 - 12 - 18),
            time!(0:00) + time::Duration::hours(i64::from(hour)),
        )
    }

    #[test]
    fn it_is_all_there_after_a_restart() {
        let dir = tempfile::tempdir().expect("dir");
        let kept = Kept::open(dir.path());
        kept.change(|state| {
            state.tell(at(10), About::Scan, false, ("One".into(), "two".into()));
            state.killed_on = Some(at(10).date());
            let job = state.job("report");
            job.ran(at(9), Some("broken".into()));
            assert!(job.take(at(9)));
            assert!(!job.take(at(9)), "done once");
        })
        .expect("kept");
        let again = Kept::open(dir.path());
        again
            .read(|state| {
                assert_eq!(state.notes[0].title, "One");
                assert_eq!(state.killed_on, Some(date!(2026 - 12 - 18)));
                let job = &state.jobs["report"];
                assert_eq!((job.run_count, job.error_count), (1, 1));
                assert!(job.done.contains(&at(9)));
            })
            .expect("read");
    }

    #[test]
    fn a_file_that_does_not_read_is_never_written_over() {
        let dir = tempfile::tempdir().expect("dir");
        let file = dir.path().join(FOLDER).join(FILE);
        std::fs::create_dir_all(file.parent().expect("folder")).expect("folder");
        std::fs::write(&file, "not json").expect("write");
        let kept = Kept::open(dir.path());
        assert!(kept.read(|_| ()).is_err());
        assert!(kept.change(|_| ()).is_err());
        assert_eq!(std::fs::read_to_string(&file).expect("read"), "not json");
    }

    #[test]
    fn only_the_newest_notes_are_kept() {
        let mut state = State::default();
        for _ in 0..NOTES + 5 {
            state.tell(at(10), About::Scan, false, (String::new(), String::new()));
        }
        assert_eq!(state.notes.len(), NOTES);
        assert_eq!(state.notes[0].id, 6);
    }
}
