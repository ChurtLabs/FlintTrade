//! The trade journal's own file, `journal.sqlite`: the note of each day.
//!
//! The fills the journal shows are kept elsewhere
//! ([`crate::practice`] and [`crate::broker_trades`]).

use std::path::Path;

use flinttrade_core::ist::IstDateTime;
use rusqlite::{Connection, OptionalExtension as _, Result};
use time::format_description::well_known::Rfc3339;
use time::{Date, OffsetDateTime};

use crate::sqlite::{self, OpenOptions};

/// The journal's file name in the workspace.
pub const DB_NAME: &str = "journal.sqlite";

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS daily_notes (
        date        TEXT PRIMARY KEY,
        content     TEXT NOT NULL,
        updated_at  TEXT NOT NULL
    )";

/// The note of a trading day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DailyNote {
    /// The note.
    pub content: String,
    /// When it was last saved, in IST.
    pub updated_at: String,
}

/// The journal database.
#[derive(Debug)]
pub struct JournalDb {
    connection: Connection,
}

impl JournalDb {
    /// Opens the journal at `path`, made new when there is none.
    ///
    /// # Errors
    ///
    /// When the file cannot be opened or is not a SQLite database.
    pub fn open(path: &Path) -> Result<Self> {
        let connection = sqlite::open(path, OpenOptions::default())?;
        connection.execute(SCHEMA, [])?;
        Ok(Self { connection })
    }

    /// The note for `date`.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn daily_note(&self, date: Date) -> Result<Option<DailyNote>> {
        self.connection
            .query_row(
                "SELECT content, updated_at FROM daily_notes WHERE date = ?",
                [date.to_string()],
                |row| {
                    Ok(DailyNote {
                        content: row.get(0)?,
                        updated_at: row.get(1)?,
                    })
                },
            )
            .optional()
    }

    /// Saves the note for `date` and answers when; empty `content` deletes it
    /// and answers `None`.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn save_daily_note(&self, date: Date, content: &str) -> Result<Option<String>> {
        let date = date.to_string();
        if content.is_empty() {
            self.connection
                .execute("DELETE FROM daily_notes WHERE date = ?", [date])?;
            return Ok(None);
        }
        let now = IstDateTime::from_offset(OffsetDateTime::now_utc());
        let now = now
            .as_offset()
            .format(&Rfc3339)
            .expect("a year of four digits");
        self.connection.execute(
            "INSERT INTO daily_notes (date, content, updated_at) VALUES (?, ?, ?) \
             ON CONFLICT(date) DO UPDATE SET content = excluded.content, updated_at = excluded.updated_at",
            [date.as_str(), content, now.as_str()],
        )?;
        Ok(Some(now))
    }
}

#[cfg(test)]
mod tests {
    use time::macros::date;

    use super::*;

    #[test]
    fn a_note_is_saved_replaced_and_deleted() {
        let journal = JournalDb::open(Path::new(":memory:")).expect("open");
        let day = date!(2026 - 04 - 07);
        assert_eq!(journal.daily_note(day).expect("read"), None);
        let saved = journal.save_daily_note(day, "one").expect("save");
        assert!(saved.expect("a time").ends_with("+05:30"));
        let updated_at = journal.save_daily_note(day, "two").expect("save");
        let note = journal.daily_note(day).expect("read").expect("a note");
        assert_eq!(note.content, "two");
        assert_eq!(Some(note.updated_at), updated_at);
        assert_eq!(journal.save_daily_note(day, "").expect("delete"), None);
        assert_eq!(journal.daily_note(day).expect("read"), None);
    }
}
