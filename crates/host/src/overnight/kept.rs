//! The overnight run's settings and reports, in the workspace's `overnight`
//! folder.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use flinttrade_agent::night::{Ending, Report};
use flinttrade_store::files::{create_private_folders, remove_if_there, save_whole};
use serde::{Deserialize, Serialize};
use time::Date;

use super::plan::Settings;

const SETTINGS: &str = "settings.json";
/// The reports kept: a little over the three months the sealed dates stay.
const REPORTS: usize = 100;

time::serde::format_description!(day, Date, "[year]-[month]-[day]");

/// A night's report with what is needed to read it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeptReport {
    /// Names the days, prices and costs it tested on.
    pub basis: String,
    /// The first sealed day.
    #[serde(with = "day")]
    pub sealed_from: Date,
    /// The user's name for each idea that is one of their strategies.
    pub names: BTreeMap<String, String>,
    /// The report itself.
    #[serde(flatten)]
    pub report: Report,
}

impl KeptReport {
    /// Whether `idea` was tested to the end that night.
    pub fn has_tested(&self, idea: &str) -> bool {
        self.report
            .tested
            .iter()
            .any(|test| test.idea == idea && !matches!(test.ending, Ending::Broken(_)))
    }
}

/// The folder.
#[derive(Debug)]
pub struct Kept(PathBuf);

impl Kept {
    pub fn of(workspace: &Path) -> Self {
        Self(workspace.join("overnight"))
    }

    /// The settings; off when none were saved.
    pub fn settings(&self) -> io::Result<Settings> {
        match std::fs::read(self.0.join(SETTINGS)) {
            Ok(text) => Ok(serde_json::from_slice(&text)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Settings::default()),
            Err(error) => Err(error),
        }
    }

    pub fn set(&self, settings: &Settings) -> io::Result<()> {
        create_private_folders(&self.0)?;
        save_whole(&self.0.join(SETTINGS), &serde_json::to_vec(settings)?)
    }

    fn reports(&self) -> PathBuf {
        self.0.join("reports")
    }

    /// The files of the reports, the newest first.
    fn files(&self) -> io::Result<Vec<(i64, PathBuf)>> {
        let folder = match std::fs::read_dir(self.reports()) {
            Ok(folder) => folder,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut files = Vec::new();
        for entry in folder {
            let path = entry?.path();
            let began = path
                .file_name()
                .and_then(|name| name.to_str()?.strip_suffix(".json")?.parse().ok());
            files.extend(began.map(|began| (began, path)));
        }
        files.sort_unstable_by(|a, b| b.cmp(a));
        Ok(files)
    }

    /// Every report kept, the newest first.
    pub fn all(&self) -> io::Result<Vec<KeptReport>> {
        self.files()?.iter().map(|(_, path)| read(path)).collect()
    }

    pub fn latest(&self) -> io::Result<Option<KeptReport>> {
        self.files()?
            .first()
            .map(|(_, path)| read(path))
            .transpose()
    }

    /// Keeps a report in place of the same night's earlier one.
    pub fn save(&self, kept: &KeptReport) -> io::Result<()> {
        create_private_folders(&self.reports())?;
        let name = format!("{}.json", kept.report.began.unix_millis());
        save_whole(&self.reports().join(name), &serde_json::to_vec(kept)?)?;
        for (_, old) in self.files()?.iter().skip(REPORTS) {
            remove_if_there(old)?;
        }
        Ok(())
    }
}

fn read(path: &Path) -> io::Result<KeptReport> {
    Ok(serde_json::from_slice(&std::fs::read(path)?)?)
}
