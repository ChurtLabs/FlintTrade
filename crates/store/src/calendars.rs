//! The exchanges' holiday lists, each kept as it was published.
//!
//! An exchange adds a holiday or a special session during the year, so a
//! test of a past day needs the list as it stood then. A list is kept only
//! when it differs from the one before, as
//! `<workspace>/calendars/holidays-<day it was read>.json`.

use std::path::{Path, PathBuf};
use std::{fs, io};

use time::Date;
use time::format_description::well_known::Iso8601;

use crate::files::{create_private_folders, save_whole};

const FOLDER: &str = "calendars";
const NAME: &str = "holidays-";
const ENDING: &str = ".json";

/// One workspace's kept lists.
#[derive(Debug, Clone)]
pub struct Calendars {
    folder: PathBuf,
}

impl Calendars {
    /// The lists of the workspace at `workspace`. Nothing is made yet.
    #[must_use]
    pub fn of_workspace(workspace: &Path) -> Self {
        Self {
            folder: workspace.join(FOLDER),
        }
    }

    /// Keeps `list` as read on `day`; `false` when it says what the one
    /// before says. A second list on one day replaces the first.
    ///
    /// # Errors
    ///
    /// When the disk refuses it; what was kept before stays.
    pub fn save(&self, day: Date, list: &[u8]) -> io::Result<bool> {
        if self.known_on(day)?.is_some_and(|(_, held)| held == list) {
            return Ok(false);
        }
        create_private_folders(&self.folder)?;
        save_whole(&self.folder.join(format!("{NAME}{day}{ENDING}")), list)?;
        Ok(true)
    }

    /// The list as it stood on `day`, and the day it was read.
    ///
    /// # Errors
    ///
    /// When the lists cannot be read.
    pub fn known_on(&self, day: Date) -> io::Result<Option<(Date, Vec<u8>)>> {
        let entries = match fs::read_dir(&self.folder) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut newest = None;
        for entry in entries {
            let name = entry?.file_name();
            let read = name
                .to_str()
                .and_then(|name| name.strip_prefix(NAME)?.strip_suffix(ENDING))
                .and_then(|text| Date::parse(text, &Iso8601::DATE).ok());
            newest = newest.max(read.filter(|read| *read <= day));
        }
        newest
            .map(|read| {
                let path = self.folder.join(format!("{NAME}{read}{ENDING}"));
                Ok((read, fs::read(path)?))
            })
            .transpose()
    }
}
