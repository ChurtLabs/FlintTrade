//! The notice history, `notices.db`: every notice the desk showed that you
//! may need later.
//!
//! A notice is one row of `notices`: when it was shown, its category
//! ([`Category`]: orders, safety, system or AI), the account it came from,
//! its title and text, an optional link the app reads back (the screen the
//! notice is about) and whether it has been read. Times are milliseconds
//! since the Unix epoch and always come from the caller: the store reads no
//! clock.
//!
//! The history is bounded: it keeps the newest [`MAX_NOTICES`] and drops
//! the oldest as new ones arrive. A notice can be marked read, dismissed
//! (deleted) one at a time, or cleared by category or all at once, and the
//! history can be searched ([`NoticeDb::search`]) for the Journal.
//!
//! The database is new with the notice history, so Rust owns its schema
//! from the start (`user_version` 1). It needs only SQLite, so an app can
//! use it without the store's DuckDB feature. Nothing here places or
//! changes an order.

use std::fs;
use std::io;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension as _};
use serde::{Deserialize, Serialize};

/// The database's file name in the workspace.
pub const DB_NAME: &str = "notices.db";

/// The schema version this store writes.
pub const USER_VERSION: i64 = 1;

/// The most notices kept; the oldest are dropped first.
pub const MAX_NOTICES: usize = 5_000;

/// The tables.
pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS notices (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    at_ms    INTEGER NOT NULL,
    category TEXT NOT NULL CHECK (category IN ('orders', 'safety', 'system', 'ai')),
    account  TEXT NOT NULL,
    title    TEXT NOT NULL,
    body     TEXT NOT NULL,
    link     TEXT,
    read     INTEGER NOT NULL DEFAULT 0 CHECK (read IN (0, 1))
);
CREATE INDEX IF NOT EXISTS notices_by_category ON notices (category, id);
";

/// What a notice is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    /// Fills and refusals.
    Orders,
    /// Safety blocks: the kill switch, the MTM breaker, a limit. These
    /// matter most: a missed one can cost money.
    Safety,
    /// The app and its connections: a broker or feed going down,
    /// reconciliation mismatches, scan alerts.
    System,
    /// The decision model and the Studio: the model turning Degraded, a job
    /// finishing.
    Ai,
}

impl Category {
    /// Every category, in the order the history lists them.
    pub const ALL: [Self; 4] = [Self::Orders, Self::Safety, Self::System, Self::Ai];

    /// The category as the database stores it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Orders => "orders",
            Self::Safety => "safety",
            Self::System => "system",
            Self::Ai => "ai",
        }
    }

    /// The category the database stored as `text`, if it is one.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == text)
    }
}

/// A notice to record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewNotice {
    /// When it was shown, in milliseconds since the Unix epoch.
    pub at_ms: i64,
    /// What it is about.
    pub category: Category,
    /// The account it came from: the desk's mode then, such as `Practice`.
    pub account: String,
    /// Its title.
    pub title: String,
    /// Its text.
    pub body: String,
    /// What the app opens from it: the screen it is about. The store keeps
    /// it as given.
    pub link: Option<String>,
}

/// A stored notice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Notice {
    /// Its id, never reused.
    pub id: i64,
    /// When it was shown.
    pub at_ms: i64,
    /// What it is about.
    pub category: Category,
    /// The account it came from.
    pub account: String,
    /// Its title.
    pub title: String,
    /// Its text.
    pub body: String,
    /// What the app opens from it.
    pub link: Option<String>,
    /// Whether it has been read.
    pub read: bool,
}

/// What went wrong.
#[derive(Debug, thiserror::Error)]
pub enum NoticeError {
    /// SQLite failed: a locked or corrupt file.
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    /// The parent directory could not be made.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// A stored category is not one this store knows (written by something
    /// else).
    #[error("notice {id} has an unknown category {category:?}")]
    Category {
        /// The notice.
        id: i64,
        /// What was stored.
        category: String,
    },
    /// The file holds a newer schema than this store knows.
    #[error("notices.db has schema version {0}; this FlintTrade knows version 1")]
    Newer(i64),
}

/// A `Result` with [`NoticeError`].
pub type Result<T> = std::result::Result<T, NoticeError>;

const COLUMNS: &str = "id, at_ms, category, account, title, body, link, read";

/// The notice history.
#[derive(Debug)]
pub struct NoticeDb {
    connection: Connection,
}

impl NoticeDb {
    /// Opens the history at `path` with the backend's pragmas, making its
    /// parent directory and the table if they are missing.
    ///
    /// # Errors
    ///
    /// When the directory cannot be made, the file cannot be opened or is not
    /// a SQLite database, or it holds a newer schema.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let connection = crate::sqlite::open(path, crate::sqlite::OpenOptions::default())?;
        Self::ready(connection)
    }

    /// A history kept in memory only, gone when it is dropped: for tests,
    /// and for a run that must write nothing.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn open_in_memory() -> Result<Self> {
        Self::ready(Connection::open_in_memory()?)
    }

    fn ready(connection: Connection) -> Result<Self> {
        let version: i64 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version > USER_VERSION {
            return Err(NoticeError::Newer(version));
        }
        connection.execute_batch(SCHEMA)?;
        if version < USER_VERSION {
            connection.execute_batch(&format!("PRAGMA user_version = {USER_VERSION}"))?;
        }
        Ok(Self { connection })
    }

    /// The connection, for tests and checks.
    #[must_use]
    pub const fn connection(&self) -> &Connection {
        &self.connection
    }

    /// Records a notice, unread, and drops the oldest past
    /// [`MAX_NOTICES`], in one transaction. Answers the stored notice.
    ///
    /// # Errors
    ///
    /// When SQLite fails; nothing is recorded then.
    pub fn add(&mut self, notice: &NewNotice) -> Result<Notice> {
        let transaction = self.connection.transaction()?;
        transaction.execute(
            "INSERT INTO notices (at_ms, category, account, title, body, link, read)
             VALUES (?, ?, ?, ?, ?, ?, 0)",
            rusqlite::params![
                notice.at_ms,
                notice.category.as_str(),
                notice.account,
                notice.title,
                notice.body,
                notice.link,
            ],
        )?;
        let id = transaction.last_insert_rowid();
        // Keep the newest MAX_NOTICES: everything at or below the id just
        // past them goes.
        transaction.execute(
            "DELETE FROM notices WHERE id <= (
                 SELECT id FROM notices ORDER BY id DESC LIMIT 1 OFFSET ?
             )",
            [i64::try_from(MAX_NOTICES).unwrap_or(i64::MAX)],
        )?;
        transaction.commit()?;
        Ok(Notice {
            id,
            at_ms: notice.at_ms,
            category: notice.category,
            account: notice.account.clone(),
            title: notice.title.clone(),
            body: notice.body.clone(),
            link: notice.link.clone(),
            read: false,
        })
    }

    /// The notice with this id, if there is one.
    ///
    /// # Errors
    ///
    /// When SQLite fails or its category is unknown.
    pub fn get(&self, id: i64) -> Result<Option<Notice>> {
        let raw = self
            .connection
            .query_row(
                &format!("SELECT {COLUMNS} FROM notices WHERE id = ?"),
                [id],
                raw_row,
            )
            .optional()?;
        raw.map(read).transpose()
    }

    /// The newest `limit` notices, newest first, of `category` or of every
    /// category.
    ///
    /// # Errors
    ///
    /// When SQLite fails or a category is unknown.
    pub fn list(&self, category: Option<Category>, limit: usize) -> Result<Vec<Notice>> {
        self.rows(
            &format!(
                "SELECT {COLUMNS} FROM notices WHERE (?1 IS NULL OR category = ?1)
                 ORDER BY id DESC LIMIT ?2"
            ),
            rusqlite::params![category.map(Category::as_str), limit_of(limit)],
        )
    }

    /// The newest `limit` notices whose title, text or account holds
    /// `query`, newest first, of `category` or of every category. Letters
    /// match in either case; `%` and `_` are matched as themselves. An empty
    /// or blank query matches every notice.
    ///
    /// # Errors
    ///
    /// When SQLite fails or a category is unknown.
    pub fn search(
        &self,
        query: &str,
        category: Option<Category>,
        limit: usize,
    ) -> Result<Vec<Notice>> {
        let pattern = format!("%{}%", escape_like(query.trim()));
        self.rows(
            &format!(
                "SELECT {COLUMNS} FROM notices
                 WHERE (?1 IS NULL OR category = ?1)
                   AND (title LIKE ?2 ESCAPE '\\' OR body LIKE ?2 ESCAPE '\\'
                        OR account LIKE ?2 ESCAPE '\\')
                 ORDER BY id DESC LIMIT ?3"
            ),
            rusqlite::params![category.map(Category::as_str), pattern, limit_of(limit)],
        )
    }

    fn rows(&self, sql: &str, params: impl rusqlite::Params) -> Result<Vec<Notice>> {
        let mut statement = self.connection.prepare(sql)?;
        let raws = statement
            .query_map(params, raw_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        raws.into_iter().map(read).collect()
    }

    /// How many notices there are, of `category` or of every category.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn count(&self, category: Option<Category>) -> Result<usize> {
        self.counted(
            "SELECT COUNT(*) FROM notices WHERE (?1 IS NULL OR category = ?1)",
            category,
        )
    }

    /// How many notices are unread, of `category` or of every category.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn unread(&self, category: Option<Category>) -> Result<usize> {
        self.counted(
            "SELECT COUNT(*) FROM notices WHERE read = 0 AND (?1 IS NULL OR category = ?1)",
            category,
        )
    }

    fn counted(&self, sql: &str, category: Option<Category>) -> Result<usize> {
        let count: i64 =
            self.connection
                .query_row(sql, [category.map(Category::as_str)], |row| row.get(0))?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    /// Marks a notice read; answers whether it exists.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn mark_read(&self, id: i64) -> Result<bool> {
        let changed = self
            .connection
            .execute("UPDATE notices SET read = 1 WHERE id = ?", [id])?;
        Ok(changed > 0)
    }

    /// Marks every unread notice of `category`, or of every category, read;
    /// answers how many changed.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn mark_all_read(&self, category: Option<Category>) -> Result<usize> {
        let changed = self.connection.execute(
            "UPDATE notices SET read = 1 WHERE read = 0 AND (?1 IS NULL OR category = ?1)",
            [category.map(Category::as_str)],
        )?;
        Ok(changed)
    }

    /// Deletes a notice; answers whether it existed.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn dismiss(&self, id: i64) -> Result<bool> {
        let changed = self
            .connection
            .execute("DELETE FROM notices WHERE id = ?", [id])?;
        Ok(changed > 0)
    }

    /// Deletes every notice of `category`, or every notice; answers how many
    /// went.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn clear(&self, category: Option<Category>) -> Result<usize> {
        let changed = self.connection.execute(
            "DELETE FROM notices WHERE (?1 IS NULL OR category = ?1)",
            [category.map(Category::as_str)],
        )?;
        Ok(changed)
    }
}

/// `limit` for SQLite, which takes a signed number.
fn limit_of(limit: usize) -> i64 {
    i64::try_from(limit).unwrap_or(i64::MAX)
}

/// `text` with `\`, `%` and `_` escaped for `LIKE … ESCAPE '\'`.
fn escape_like(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

type RawRow = (
    i64,
    i64,
    String,
    String,
    String,
    String,
    Option<String>,
    i64,
);

fn raw_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
    ))
}

fn read((id, at_ms, category, account, title, body, link, read): RawRow) -> Result<Notice> {
    let Some(parsed) = Category::parse(&category) else {
        return Err(NoticeError::Category { id, category });
    };
    Ok(Notice {
        id,
        at_ms,
        category: parsed,
        account,
        title,
        body,
        link,
        read: read != 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_round_trip_through_their_text() {
        for category in Category::ALL {
            assert_eq!(Category::parse(category.as_str()), Some(category));
        }
        assert_eq!(Category::parse("Orders"), None);
        assert_eq!(Category::parse(""), None);
    }

    #[test]
    fn like_patterns_match_themselves() {
        assert_eq!(escape_like("50% off_now\\"), "50\\% off\\_now\\\\");
        assert_eq!(escape_like("plain"), "plain");
    }
}
