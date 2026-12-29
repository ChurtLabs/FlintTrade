//! The reports kept on this computer, and when the user lets them go.

use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::facts::Facts;
use crate::note;

const VERSION: &str = include_str!("../../../VERSION");
const SETTINGS: &str = "settings.json";
const WAITING: &str = "waiting";
const SENT: &str = "sent";
/// A program that crashes over and over must not fill the disk.
const MOST_WAITING: usize = 20;
/// The user's copies of what was sent.
const MOST_SENT: usize = 100;

/// When reports go.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Choice {
    /// The user reads each one and decides.
    #[default]
    Ask,
    /// Crash reports go without asking.
    Send,
    /// None is made and none goes.
    Never,
}

/// The user's choice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// When reports go.
    pub choice: Choice,
    /// Whether the user chose, or this is how FlintTrade starts.
    pub chosen: bool,
}

/// One report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    /// A random number, which says nothing about the user or their other
    /// reports.
    pub number: String,
    version: String,
    system: String,
    processor: String,
    facts: Facts,
    note: String,
}

/// A report, and whether it went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    /// The report.
    pub report: Report,
    /// Whether it was sent.
    pub sent: bool,
}

/// A report could not be made, read or kept.
#[derive(Debug, thiserror::Error)]
pub enum ReportError {
    /// The user chose never to send reports.
    #[error("Problem reports are off. You can turn them on in Settings.")]
    Off,
    /// No report has this number.
    #[error("There is no report with this number.")]
    NotFound,
    /// The user has too many reports waiting.
    #[error("{MOST_WAITING} reports are waiting. Send or delete some first.")]
    Full,
    /// The disk, or the system's random numbers.
    #[error("The report could not be kept: {0}")]
    Io(#[from] io::Error),
}

impl Report {
    fn new(facts: Facts, words: &str) -> io::Result<Self> {
        let mut bytes = [0_u8; 8];
        getrandom::fill(&mut bytes).map_err(io::Error::other)?;
        let mut number = String::new();
        for (at, byte) in bytes.iter().enumerate() {
            let dash = if at > 0 && at % 2 == 0 { "-" } else { "" };
            let _ = write!(number, "{dash}{byte:02X}");
        }
        Ok(Self {
            number,
            version: VERSION.trim().trim_start_matches('v').to_owned(),
            system: std::env::consts::OS.to_owned(),
            processor: std::env::consts::ARCH.to_owned(),
            facts: facts.checked(),
            note: note::clean(words),
        })
    }

    /// What the user is shown, and exactly what is sent.
    #[must_use]
    pub fn text(&self) -> String {
        let facts = &self.facts;
        let mut text = String::new();
        let mut line = |name: &str, value: &str| {
            let _ = writeln!(text, "{name}: {value}");
        };
        line("FlintTrade report", &self.number);
        line("Version", &self.version);
        line("System", &format!("{}, {}", self.system, self.processor));
        match facts.crash {
            Some(app) => line("What", &format!("a crash in {app}")),
            None => line("What", "a problem"),
        }
        if let Some(place) = &facts.place {
            line("Where in the code", place);
        }
        if let Some(screen) = facts.screen {
            line("Screen", &screen.to_string());
        }
        if let Some(code) = &facts.code {
            line("Error", code);
        }
        if let Some(broker) = facts.broker {
            line("Broker", &broker.to_string());
        }
        if let Some(code) = &facts.broker_code {
            line("Broker's error", code);
        }
        if let Some(mode) = facts.mode {
            line("Mode", &mode.to_string());
        }
        if !self.note.is_empty() {
            let _ = write!(text, "\n{}\n", self.note);
        }
        text
    }

    /// Whether this is a crash with no words from the user.
    #[must_use]
    pub const fn is_plain_crash(&self) -> bool {
        self.facts.crash.is_some() && self.note.is_empty()
    }

    /// GitHub's form for a new issue, filled in with this report. An issue is
    /// public and shows the user's GitHub name.
    #[must_use]
    pub fn github_issue(&self) -> String {
        let title = match (self.facts.crash, &self.facts.place) {
            (Some(app), Some(place)) => format!("Crash in {app} at {place}"),
            (Some(app), None) => format!("Crash in {app}"),
            _ => "Problem report".to_owned(),
        };
        format!(
            "{}/issues/new?title={}&body={}",
            flinttrade_core::repository::url(),
            encoded(&title),
            encoded(&self.text())
        )
    }
}

/// `text` as one value in an address.
fn encoded(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// The reports in one folder.
#[derive(Debug, Clone)]
pub struct Reports {
    folder: PathBuf,
}

impl Reports {
    /// The reports in `folder`, which is made when it is first needed.
    #[must_use]
    pub const fn at(folder: PathBuf) -> Self {
        Self { folder }
    }

    /// The user's choice. Settings that can't be read count as "ask".
    #[must_use]
    pub fn settings(&self) -> Settings {
        read(&self.folder.join(SETTINGS)).unwrap_or_default()
    }

    /// Keeps the user's choice. "Never" also deletes the
    /// crash reports that wait, but not what the user wrote.
    ///
    /// # Errors
    ///
    /// When the disk refuses.
    pub fn choose(&self, choice: Choice) -> Result<(), ReportError> {
        write(
            &self.folder.join(SETTINGS),
            &Settings {
                choice,
                chosen: true,
            },
        )?;
        if choice == Choice::Never {
            for report in self.waiting().iter().filter(|r| r.is_plain_crash()) {
                self.delete(&report.number)?;
            }
        }
        Ok(())
    }

    /// Makes a report the user asked for, to be shown to them.
    ///
    /// # Errors
    ///
    /// When too many wait, or the disk refuses. A user who turned reports off
    /// can still write one themselves: they read it before it goes.
    pub fn write(&self, facts: Facts, note: &str) -> Result<Report, ReportError> {
        if self.waiting().len() >= MOST_WAITING {
            return Err(ReportError::Full);
        }
        // Only a crash has a place or a program that crashed.
        self.keep(
            Facts {
                crash: None,
                place: None,
                ..facts
            },
            note,
        )
    }

    /// Keeps the report of a crash. One at the same place that still waits is
    /// enough, and `None` says so.
    ///
    /// # Errors
    ///
    /// When reports are off, too many wait, or the disk refuses.
    pub fn crashed(&self, facts: Facts) -> Result<Option<Report>, ReportError> {
        if self.settings().choice == Choice::Never {
            return Err(ReportError::Off);
        }
        let facts = facts.checked();
        let waiting = self.waiting();
        if waiting.iter().any(|report| report.facts == facts) {
            return Ok(None);
        }
        if waiting.len() >= MOST_WAITING {
            return Err(ReportError::Full);
        }
        self.keep(facts, "").map(Some)
    }

    fn keep(&self, facts: Facts, note: &str) -> Result<Report, ReportError> {
        let report = Report::new(facts, note)?;
        write(&self.file(WAITING, &report.number)?, &report)?;
        Ok(report)
    }

    /// Puts the user's note on a report that waits.
    ///
    /// # Errors
    ///
    /// When it is not waiting, or the disk refuses.
    pub fn add_note(&self, number: &str, words: &str) -> Result<Report, ReportError> {
        let file = self.file(WAITING, number)?;
        let mut report: Report = read(&file).ok_or(ReportError::NotFound)?;
        report.note = note::clean(words);
        write(&file, &report)?;
        Ok(report)
    }

    /// The report with this number, sent or waiting.
    ///
    /// # Errors
    ///
    /// When there is none.
    pub fn find(&self, number: &str) -> Result<Kept, ReportError> {
        for (folder, sent) in [(WAITING, false), (SENT, true)] {
            if let Some(report) = read(&self.file(folder, number)?) {
                return Ok(Kept { report, sent });
            }
        }
        Err(ReportError::NotFound)
    }

    /// The reports that wait, newest first.
    #[must_use]
    pub fn waiting(&self) -> Vec<Report> {
        self.list(WAITING)
    }

    /// The user's copies of the reports that went, newest first.
    #[must_use]
    pub fn sent(&self) -> Vec<Report> {
        self.list(SENT)
    }

    /// Moves a report that went to the user's copies.
    ///
    /// # Errors
    ///
    /// When it was not waiting, or the disk refuses.
    pub fn mark_sent(&self, number: &str) -> Result<(), ReportError> {
        let waiting = self.file(WAITING, number)?;
        let report: Report = read(&waiting).ok_or(ReportError::NotFound)?;
        write(&self.file(SENT, number)?, &report)?;
        fs::remove_file(waiting)?;
        for old in self.sent().iter().skip(MOST_SENT) {
            fs::remove_file(self.file(SENT, &old.number)?)?;
        }
        Ok(())
    }

    /// Deletes a report that waits.
    ///
    /// # Errors
    ///
    /// When it is not waiting, or the disk refuses.
    pub fn delete(&self, number: &str) -> Result<(), ReportError> {
        match fs::remove_file(self.file(WAITING, number)?) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Err(ReportError::NotFound),
            done => Ok(done?),
        }
    }

    /// The file of report `number`. A number is letters, digits and dashes
    /// only, so it can't name another file.
    fn file(&self, folder: &str, number: &str) -> Result<PathBuf, ReportError> {
        let shaped = number.len() == 19
            && number
                .bytes()
                .all(|b| b == b'-' || b.is_ascii_digit() || (b'A'..=b'F').contains(&b));
        if !shaped {
            return Err(ReportError::NotFound);
        }
        Ok(self.folder.join(folder).join(format!("{number}.json")))
    }

    fn list(&self, folder: &str) -> Vec<Report> {
        let Ok(entries) = fs::read_dir(self.folder.join(folder)) else {
            return Vec::new();
        };
        let mut found: Vec<_> = entries
            .flatten()
            .filter_map(|entry| {
                let made = entry.metadata().and_then(|meta| meta.modified()).ok()?;
                let report: Report = read(&entry.path())?;
                (entry.file_name().to_str() == Some(&format!("{}.json", report.number)))
                    .then_some((made, report))
            })
            .collect();
        found.sort_by_key(|(made, _)| std::cmp::Reverse(*made));
        found.into_iter().map(|(_, report)| report).collect()
    }
}

/// What `path` holds, or `None` when it can't be read.
fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// Writes `value` to a file beside `path` and moves it over, so that a stop
/// halfway leaves the old one.
fn write<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let part = path.with_extension(format!("{}.part", std::process::id()));
    let mut file = fs::File::create(&part)?;
    file.write_all(&serde_json::to_vec_pretty(value)?)?;
    file.sync_all()?;
    drop(file);
    fs::rename(part, path)
}
