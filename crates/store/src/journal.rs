//! The trade journal's database, `journal.sqlite`, and its screenshot files.
//!
//! The tables, indexes, full-text index and triggers are the ones
//! `flinttrade_journal.trade_journal` created, and every query is the one it
//! ran, so Rust and Python read and write the same file. Rows cross as SQLite
//! values in the table's column order, as Python's `sqlite3.Row` held them;
//! the entry model and its checks are the caller's
//! ([`flinttrade_core::journal`]).
//!
//! Screenshot images live beside the database in `journal_screenshots/`, one
//! file per row named `<id>.<ext>`; the caller passes that directory. A file
//! is read or written outside the connection, so a large image never holds up
//! other journal calls.
//!
//! Times written here (a note's `updated_at`, a screenshot's `created_at`)
//! are the IST wall clock with its offset, as `datetime.now(IST).isoformat()`
//! wrote them.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use flinttrade_core::journal::{isotime, notes, screenshot};
use rusqlite::types::Value;
use rusqlite::{Connection, ErrorCode, params_from_iter};
use sha2::{Digest, Sha256};

/// SQLite's values, as rows hold them.
pub use rusqlite::types::Value as SqlValue;

/// The journal's file name in the workspace.
pub const DB_NAME: &str = "journal.sqlite";

/// The screenshot directory's name beside the database.
pub const SCREENSHOTS_DIR_NAME: &str = "journal_screenshots";

/// The schema, statement by statement, as the Python journal wrote it.
pub const SCHEMA: [&str; 12] = [
    "
    CREATE TABLE IF NOT EXISTS journal_entries (
        id                  TEXT PRIMARY KEY,
        symbol              TEXT NOT NULL,
        exchange            TEXT NOT NULL,
        side                TEXT NOT NULL,
        quantity            INTEGER NOT NULL,
        entry_price         REAL NOT NULL,
        exit_price          REAL,
        entry_time          TEXT,
        exit_time           TEXT,
        strategy            TEXT,
        tags                TEXT,
        notes               TEXT,
        screenshot_path     TEXT,
        emotion_before      TEXT,
        emotion_after       TEXT,
        setup_quality       INTEGER,
        execution_quality   INTEGER,
        pnl                 REAL,
        pnl_pct             REAL,
        risk_reward_ratio   REAL,
        created_at          TEXT NOT NULL,
        updated_at          TEXT NOT NULL
    )
    ",
    "CREATE INDEX IF NOT EXISTS idx_journal_symbol ON journal_entries (symbol)",
    "CREATE INDEX IF NOT EXISTS idx_journal_strategy ON journal_entries (strategy)",
    "CREATE INDEX IF NOT EXISTS idx_journal_entry_time ON journal_entries (entry_time)",
    "
    CREATE TABLE IF NOT EXISTS journal_tags (
        entry_id TEXT NOT NULL,
        tag      TEXT NOT NULL,
        PRIMARY KEY (entry_id, tag)
    )
    ",
    "CREATE INDEX IF NOT EXISTS idx_journal_tags_tag ON journal_tags (tag)",
    "
    CREATE VIRTUAL TABLE IF NOT EXISTS journal_fts
    USING fts5(id UNINDEXED, symbol, notes, tags, strategy)
    ",
    "
    CREATE TRIGGER IF NOT EXISTS journal_ai AFTER INSERT ON journal_entries BEGIN
        INSERT INTO journal_fts(rowid, id, symbol, notes, tags, strategy)
        VALUES (new.rowid, new.id, new.symbol,
                COALESCE(new.notes, ''), COALESCE(new.tags, ''), COALESCE(new.strategy, ''));
    END
    ",
    "
    CREATE TRIGGER IF NOT EXISTS journal_ad AFTER DELETE ON journal_entries BEGIN
        DELETE FROM journal_fts WHERE rowid = old.rowid;
    END
    ",
    "
    CREATE TRIGGER IF NOT EXISTS journal_au_after AFTER UPDATE ON journal_entries BEGIN
        DELETE FROM journal_fts WHERE rowid = new.rowid;
        INSERT INTO journal_fts(rowid, id, symbol, notes, tags, strategy)
        VALUES (new.rowid, new.id, new.symbol,
                COALESCE(new.notes, ''), COALESCE(new.tags, ''), COALESCE(new.strategy, ''));
    END
    ",
    "
    CREATE TABLE IF NOT EXISTS daily_notes (
        date        TEXT PRIMARY KEY,
        content     TEXT NOT NULL,
        updated_at  TEXT NOT NULL
    )
    ",
    "
    CREATE TABLE IF NOT EXISTS journal_screenshots (
        id              TEXT PRIMARY KEY,
        trade_key       TEXT NOT NULL,
        content_sha256  TEXT NOT NULL,
        content_type    TEXT NOT NULL,
        size            INTEGER NOT NULL,
        created_at      TEXT NOT NULL,
        UNIQUE(trade_key, content_sha256)
    )
    ",
];

/// Every `journal_entries` column, in table order.
pub const ENTRY_COLUMNS: [&str; 22] = [
    "id",
    "symbol",
    "exchange",
    "side",
    "quantity",
    "entry_price",
    "exit_price",
    "entry_time",
    "exit_time",
    "strategy",
    "tags",
    "notes",
    "screenshot_path",
    "emotion_before",
    "emotion_after",
    "setup_quality",
    "execution_quality",
    "pnl",
    "pnl_pct",
    "risk_reward_ratio",
    "created_at",
    "updated_at",
];

/// The columns an update may set: every column but `id` and `created_at`.
pub const UPDATE_COLUMNS: [&str; 20] = [
    "symbol",
    "exchange",
    "side",
    "quantity",
    "entry_price",
    "exit_price",
    "entry_time",
    "exit_time",
    "strategy",
    "tags",
    "notes",
    "screenshot_path",
    "emotion_before",
    "emotion_after",
    "setup_quality",
    "execution_quality",
    "pnl",
    "pnl_pct",
    "risk_reward_ratio",
    "updated_at",
];

/// One row: each column's name and value, in the table's order.
pub type Row = Vec<(String, Value)>;

/// What went wrong.
#[derive(Debug, thiserror::Error)]
pub enum JournalError {
    /// SQLite failed: a constraint (`NOT NULL`, `UNIQUE`), a locked or
    /// corrupt file.
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    /// The file system failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// A column the journal does not write.
    #[error("{0} is not a journal column")]
    Column(String),
    /// A screenshot was refused.
    #[error("screenshot refused: {}", .0.code())]
    Refused(screenshot::Refusal),
}

impl JournalError {
    /// Whether SQLite refused the write for a constraint, as Python's
    /// `sqlite3.IntegrityError`.
    #[must_use]
    pub fn is_constraint(&self) -> bool {
        matches!(self, Self::Sqlite(rusqlite::Error::SqliteFailure(e, _)) if e.code == ErrorCode::ConstraintViolation)
    }
}

/// A `Result` with [`JournalError`].
pub type Result<T, E = JournalError> = std::result::Result<T, E>;

/// Filters for [`JournalDb::list_entries`], as `JournalFilters` held them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryFilters {
    /// Earliest entry date, `YYYY-MM-DD` (the entry time's text, else the
    /// creation time's).
    pub start_date: Option<String>,
    /// Latest entry date.
    pub end_date: Option<String>,
    /// Exact symbol.
    pub symbol: Option<String>,
    /// Exact strategy.
    pub strategy: Option<String>,
    /// Every one of these tags.
    pub tags: Vec<String>,
    /// Side, upper-cased before the match.
    pub side: Option<String>,
    /// At most this many rows (SQLite's `LIMIT`; negative for no limit).
    pub limit: i64,
    /// Rows skipped first.
    pub offset: i64,
}

impl Default for EntryFilters {
    fn default() -> Self {
        Self {
            start_date: None,
            end_date: None,
            symbol: None,
            strategy: None,
            tags: Vec::new(),
            side: None,
            limit: 500,
            offset: 0,
        }
    }
}

/// A daily note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DailyNote {
    /// The IST trading day, `YYYY-MM-DD`.
    pub date: String,
    /// The note.
    pub content: String,
    /// When it was last saved.
    pub updated_at: String,
}

/// A daily note as the listing shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteListing {
    /// The IST trading day.
    pub date: String,
    /// When it was last saved.
    pub updated_at: String,
    /// Words, as Python's `len(content.split())` counts them.
    pub word_count: usize,
    /// The first 120 characters.
    pub preview: String,
}

/// A screenshot's row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screenshot {
    /// Its id, a UUID.
    pub id: String,
    /// The trade it belongs to, as the terminal names it.
    pub trade_key: String,
    /// SHA-256 of the image, lower-case hex.
    pub content_sha256: String,
    /// `image/png`, `image/jpeg`, `image/webp` or `image/gif`.
    pub content_type: String,
    /// The image's size in bytes.
    pub size: i64,
    /// When it was attached.
    pub created_at: String,
}

impl Screenshot {
    /// Its image file in `dir`.
    #[must_use]
    pub fn path(&self, dir: &Path) -> PathBuf {
        screenshot_path(dir, &self.id, &self.content_type)
    }
}

/// The image file for screenshot `id` of `content_type` in `dir`.
#[must_use]
pub fn screenshot_path(dir: &Path, id: &str, content_type: &str) -> PathBuf {
    dir.join(format!("{id}.{}", screenshot::extension(content_type)))
}

/// The current IST time as `datetime.now(IST).isoformat()` writes it.
#[must_use]
pub fn now_ist_text() -> String {
    let now = time::OffsetDateTime::now_utc()
        .to_offset(time::UtcOffset::from_hms(5, 30, 0).expect("IST is a valid offset"));
    isotime::isoformat(&isotime::PyDateTime {
        year: now.year(),
        month: u8::from(now.month()),
        day: now.day(),
        hour: now.hour(),
        minute: now.minute(),
        second: now.second(),
        microsecond: now.microsecond(),
        offset_us: Some(isotime::IST_OFFSET_US),
    })
}

/// A random UUID, version 4, as Python's `str(uuid.uuid4())`.
#[must_use]
pub fn uuid4() -> String {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).expect("the operating system's random source");
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// The journal database.
#[derive(Debug)]
pub struct JournalDb {
    connection: Connection,
}

const SQLITE_HEADER_DUCK_OFFSET: usize = 8;

/// Moves a DuckDB file from before the SQLite move aside, as
/// `flinttrade_core.db` does, and answers where it went. Anything else is
/// left alone.
fn quarantine_duckdb(path: &Path) -> Option<PathBuf> {
    let mut header = [0_u8; SQLITE_HEADER_DUCK_OFFSET + 4];
    let mut file = fs::File::open(path).ok()?;
    io::Read::read_exact(&mut file, &mut header).ok()?;
    drop(file);
    if &header[SQLITE_HEADER_DUCK_OFFSET..] != b"DUCK" {
        return None;
    }
    let name = path.file_name()?.to_string_lossy().into_owned();
    let mut backup = path.with_file_name(format!("{name}.pre-sqlite.bak"));
    let mut counter = 1;
    while backup.exists() {
        backup = path.with_file_name(format!("{name}.pre-sqlite.bak.{counter}"));
        counter += 1;
    }
    fs::rename(path, &backup).ok()?;
    let backup_name = backup.file_name()?.to_string_lossy().into_owned();
    for suffix in [".wal", "-wal", "-shm"] {
        let sidecar = path.with_file_name(format!("{name}{suffix}"));
        if sidecar.exists() {
            let _ = fs::rename(
                &sidecar,
                backup.with_file_name(format!("{backup_name}{suffix}")),
            );
        }
    }
    Some(backup)
}

fn rows(statement: &mut rusqlite::Statement<'_>, params: &[Value]) -> Result<Vec<Row>> {
    let names: Vec<String> = statement.column_names().map(str::to_owned).collect();
    let mut out = Vec::new();
    let mut cursor = statement.query(params_from_iter(params.iter()))?;
    while let Some(row) = cursor.next()? {
        let mut values = Vec::with_capacity(names.len());
        for (i, name) in names.iter().enumerate() {
            values.push((name.clone(), row.get::<_, Value>(i)?));
        }
        out.push(values);
    }
    Ok(out)
}

fn screenshot_of(row: &rusqlite::Row<'_>) -> rusqlite::Result<Screenshot> {
    Ok(Screenshot {
        id: row.get("id")?,
        trade_key: row.get("trade_key")?,
        content_sha256: row.get("content_sha256")?,
        content_type: row.get("content_type")?,
        size: row.get("size")?,
        created_at: row.get("created_at")?,
    })
}

impl JournalDb {
    /// Opens the journal at `path` (`:memory:` for one in memory) with the
    /// backend's pragmas. A DuckDB file left from before the SQLite move is
    /// moved aside to `<name>.pre-sqlite.bak` and a new database made, as
    /// Python's `open_sqlite` does.
    ///
    /// # Errors
    ///
    /// When the file cannot be opened or is not a SQLite database.
    pub fn open(path: &Path) -> Result<Self> {
        let open = || crate::sqlite::open(path, crate::sqlite::OpenOptions::default());
        let connection = match open() {
            Ok(connection) => connection,
            Err(error) if path.as_os_str() != ":memory:" && path.is_file() => {
                if quarantine_duckdb(path).is_some() {
                    open()?
                } else {
                    return Err(error.into());
                }
            }
            Err(error) => return Err(error.into()),
        };
        Ok(Self { connection })
    }

    /// Creates the tables, indexes, full-text index and triggers. Safe to
    /// call again.
    ///
    /// # Errors
    ///
    /// When SQLite refuses a statement.
    pub fn initialise(&self) -> Result<()> {
        for statement in SCHEMA {
            self.connection.execute(statement, [])?;
        }
        Ok(())
    }

    /// The connection, for tests and checks.
    #[must_use]
    pub const fn connection(&self) -> &Connection {
        &self.connection
    }

    fn sync_tags(tx: &rusqlite::Transaction<'_>, entry_id: &str, tags: &[String]) -> Result<()> {
        tx.execute("DELETE FROM journal_tags WHERE entry_id = ?", [entry_id])?;
        let mut insert =
            tx.prepare("INSERT OR IGNORE INTO journal_tags (entry_id, tag) VALUES (?, ?)")?;
        for tag in tags.iter().filter(|t| !t.is_empty()) {
            insert.execute([entry_id, tag.as_str()])?;
        }
        Ok(())
    }

    /// Adds an entry from its columns and indexes its non-empty `tags`.
    ///
    /// # Errors
    ///
    /// [`JournalError::Column`] for a column the table does not have; SQLite's
    /// refusal (a missing value, an id already used).
    pub fn add_entry(&mut self, row: &[(String, Value)], tags: &[String]) -> Result<()> {
        for (name, _) in row {
            if !ENTRY_COLUMNS.contains(&name.as_str()) {
                return Err(JournalError::Column(name.clone()));
            }
        }
        let id = row
            .iter()
            .find(|(name, _)| name == "id")
            .and_then(|(_, v)| match v {
                Value::Text(id) => Some(id.clone()),
                _ => None,
            })
            .ok_or_else(|| JournalError::Column("id".to_owned()))?;
        let names: Vec<&str> = row.iter().map(|(n, _)| n.as_str()).collect();
        let marks: Vec<&str> = row.iter().map(|_| "?").collect();
        let sql = format!(
            "INSERT INTO journal_entries ({}) VALUES ({})",
            names.join(", "),
            marks.join(", ")
        );
        let tx = self.connection.transaction()?;
        tx.execute(&sql, params_from_iter(row.iter().map(|(_, v)| v)))?;
        Self::sync_tags(&tx, &id, tags)?;
        tx.commit()?;
        Ok(())
    }

    /// The entry with `id`.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn get_entry(&self, id: &str) -> Result<Option<Row>> {
        let mut statement = self
            .connection
            .prepare_cached("SELECT * FROM journal_entries WHERE id = ?")?;
        Ok(rows(&mut statement, &[Value::Text(id.to_owned())])?
            .into_iter()
            .next())
    }

    /// Entries matching `filters`, newest entry time (else creation time)
    /// first, then by id.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn list_entries(&self, filters: &EntryFilters) -> Result<Vec<Row>> {
        // The stored IST date prefix, else the creation time's: SQLite's
        // date() would move pre-05:30 IST entries to the day before.
        const DATE: &str = "substr(COALESCE(entry_time, created_at), 1, 10)";
        let mut clauses: Vec<String> = Vec::new();
        let mut params: Vec<Value> = Vec::new();
        let non_empty =
            |v: &Option<String>| v.as_deref().filter(|s| !s.is_empty()).map(str::to_owned);
        if let Some(start) = non_empty(&filters.start_date) {
            clauses.push(format!("{DATE} >= ?"));
            params.push(Value::Text(start));
        }
        if let Some(end) = non_empty(&filters.end_date) {
            clauses.push(format!("{DATE} <= ?"));
            params.push(Value::Text(end));
        }
        if let Some(symbol) = non_empty(&filters.symbol) {
            clauses.push("symbol = ?".to_owned());
            params.push(Value::Text(symbol));
        }
        if let Some(strategy) = non_empty(&filters.strategy) {
            clauses.push("strategy = ?".to_owned());
            params.push(Value::Text(strategy));
        }
        if let Some(side) = non_empty(&filters.side) {
            clauses.push("side = ?".to_owned());
            params.push(Value::Text(flinttrade_core::journal::pytext::upper(&side)));
        }
        let wanted = flinttrade_core::journal::tags::wanted(&filters.tags);
        if !wanted.is_empty() {
            let marks: Vec<&str> = wanted.iter().map(|_| "?").collect();
            clauses.push(format!(
                "id IN (SELECT entry_id FROM journal_tags WHERE tag IN ({}) \
                 GROUP BY entry_id HAVING COUNT(DISTINCT tag) = ?)",
                marks.join(", ")
            ));
            let count = i64::try_from(wanted.len()).unwrap_or(i64::MAX);
            params.extend(wanted.into_iter().map(Value::Text));
            params.push(Value::Integer(count));
        }
        let filter = if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", clauses.join(" AND "))
        };
        let sql = format!(
            "SELECT * FROM journal_entries {filter} \
             ORDER BY COALESCE(entry_time, created_at) DESC, id LIMIT ? OFFSET ?"
        );
        params.push(Value::Integer(filters.limit));
        params.push(Value::Integer(filters.offset));
        let mut statement = self.connection.prepare(&sql)?;
        rows(&mut statement, &params)
    }

    /// Sets `columns` on entry `id` and re-indexes its `tags`.
    ///
    /// # Errors
    ///
    /// [`JournalError::Column`] for a column an update may not set; SQLite's
    /// refusal.
    pub fn update_entry(
        &mut self,
        id: &str,
        columns: &[(String, Value)],
        tags: &[String],
    ) -> Result<()> {
        for (name, _) in columns {
            if !UPDATE_COLUMNS.contains(&name.as_str()) {
                return Err(JournalError::Column(name.clone()));
            }
        }
        let tx = self.connection.transaction()?;
        if !columns.is_empty() {
            let set: Vec<String> = columns.iter().map(|(n, _)| format!("{n} = ?")).collect();
            let sql = format!("UPDATE journal_entries SET {} WHERE id = ?", set.join(", "));
            let mut params: Vec<Value> = columns.iter().map(|(_, v)| v.clone()).collect();
            params.push(Value::Text(id.to_owned()));
            tx.execute(&sql, params_from_iter(params.iter()))?;
        }
        Self::sync_tags(&tx, id, tags)?;
        tx.commit()?;
        Ok(())
    }

    /// Deletes entry `id` and its tags; `false` when there was none.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn delete_entry(&mut self, id: &str) -> Result<bool> {
        if self.get_entry(id)?.is_none() {
            return Ok(false);
        }
        let tx = self.connection.transaction()?;
        tx.execute("DELETE FROM journal_tags WHERE entry_id = ?", [id])?;
        tx.execute("DELETE FROM journal_entries WHERE id = ?", [id])?;
        tx.commit()?;
        Ok(true)
    }

    /// Full-text search over symbol, notes, tags and strategy, most relevant
    /// first. A blank query finds nothing; a query FTS5 cannot read is tried
    /// again as one quoted phrase, and finds nothing if that fails too.
    ///
    /// # Errors
    ///
    /// Never for the query itself.
    pub fn search(&self, query: &str, limit: i64, offset: i64) -> Result<Vec<Row>> {
        let term = query.trim_matches(flinttrade_core::journal::pytext::is_space);
        if term.is_empty() {
            return Ok(Vec::new());
        }
        let run = |text: String| -> Result<Vec<Row>> {
            let mut statement = self.connection.prepare(
                "SELECT je.* FROM journal_entries je \
                 JOIN journal_fts f ON f.rowid = je.rowid \
                 WHERE journal_fts MATCH ? ORDER BY rank LIMIT ? OFFSET ?",
            )?;
            rows(
                &mut statement,
                &[
                    Value::Text(text),
                    Value::Integer(limit),
                    Value::Integer(offset),
                ],
            )
        };
        match run(term.to_owned()) {
            Ok(found) => Ok(found),
            Err(_) => Ok(run(format!("\"{}\"", term.replace('"', "\"\""))).unwrap_or_default()),
        }
    }

    // ------------------------------------------------------------------
    // Daily notes
    // ------------------------------------------------------------------

    /// The note for `date`.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn daily_note(&self, date: &str) -> Result<Option<DailyNote>> {
        let mut statement = self
            .connection
            .prepare_cached("SELECT date, content, updated_at FROM daily_notes WHERE date = ?")?;
        let mut found = statement.query_map([date], |row| {
            Ok(DailyNote {
                date: row.get(0)?,
                content: row.get(1)?,
                updated_at: row.get(2)?,
            })
        })?;
        Ok(found.next().transpose()?)
    }

    /// Saves the note for `date` and answers its `updated_at`; empty
    /// `content` deletes it and answers `None`.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn upsert_daily_note(&self, date: &str, content: &str) -> Result<Option<String>> {
        if content.is_empty() {
            self.connection
                .execute("DELETE FROM daily_notes WHERE date = ?", [date])?;
            return Ok(None);
        }
        let now = now_ist_text();
        self.connection.execute(
            "INSERT INTO daily_notes (date, content, updated_at) VALUES (?, ?, ?) \
             ON CONFLICT(date) DO UPDATE SET content = excluded.content, updated_at = excluded.updated_at",
            [date, content, now.as_str()],
        )?;
        Ok(Some(now))
    }

    /// Every note, newest day first, with its word count and preview.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn list_daily_notes(&self) -> Result<Vec<NoteListing>> {
        let mut statement = self
            .connection
            .prepare("SELECT date, content, updated_at FROM daily_notes ORDER BY date DESC")?;
        let listed = statement.query_map([], |row| {
            let content: String = row.get(1)?;
            Ok(NoteListing {
                date: row.get(0)?,
                updated_at: row.get(2)?,
                word_count: notes::word_count(&content),
                preview: notes::preview(&content).to_owned(),
            })
        })?;
        Ok(listed.collect::<rusqlite::Result<_>>()?)
    }

    // ------------------------------------------------------------------
    // Screenshots
    // ------------------------------------------------------------------

    /// Attaches the image in `data_url` to `trade_key`, writing it to `dir`.
    /// The same image on the same trade answers the row already there
    /// (writing its file again if it has gone) with `false`.
    ///
    /// # Errors
    ///
    /// [`JournalError::Refused`] for a trade key or data URL the journal
    /// refuses; the file system's or SQLite's failure. A failed insert
    /// removes the file it wrote.
    pub fn add_screenshot(
        &self,
        dir: &Path,
        trade_key: &str,
        data_url: &str,
    ) -> Result<(Screenshot, Vec<u8>, bool)> {
        if !screenshot::trade_key_ok(trade_key) {
            return Err(JournalError::Refused(screenshot::Refusal::TradeKey));
        }
        let (content_type, blob) =
            screenshot::decode_data_url(data_url).map_err(JournalError::Refused)?;
        let sha: String = Sha256::digest(&blob)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let existing = {
            let mut statement = self.connection.prepare_cached(
                "SELECT * FROM journal_screenshots WHERE trade_key = ? AND content_sha256 = ?",
            )?;
            let mut found = statement.query_map([trade_key, sha.as_str()], screenshot_of)?;
            found.next().transpose()?
        };
        if let Some(record) = existing {
            let path = record.path(dir);
            if !path.exists() {
                write_file(&path, &blob)?;
            }
            return Ok((record, blob, false));
        }
        let record = Screenshot {
            id: uuid4(),
            trade_key: trade_key.to_owned(),
            content_sha256: sha,
            content_type: content_type.to_owned(),
            size: i64::try_from(blob.len()).unwrap_or(i64::MAX),
            created_at: now_ist_text(),
        };
        let path = record.path(dir);
        write_file(&path, &blob)?;
        let inserted = self.connection.execute(
            "INSERT INTO journal_screenshots (id, trade_key, content_sha256, content_type, size, created_at) \
             VALUES (?, ?, ?, ?, ?, ?)",
            rusqlite::params![
                record.id,
                record.trade_key,
                record.content_sha256,
                record.content_type,
                record.size,
                record.created_at
            ],
        );
        if let Err(error) = inserted {
            // No file without its row.
            let _ = fs::remove_file(&path);
            return Err(error.into());
        }
        Ok((record, blob, true))
    }

    /// Every screenshot row, newest first, then by id.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn screenshots(&self) -> Result<Vec<Screenshot>> {
        let mut statement = self
            .connection
            .prepare("SELECT * FROM journal_screenshots ORDER BY created_at DESC, id")?;
        let listed = statement.query_map([], screenshot_of)?;
        Ok(listed.collect::<rusqlite::Result<_>>()?)
    }

    /// The screenshot row `id`.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn screenshot(&self, id: &str) -> Result<Option<Screenshot>> {
        let mut statement = self
            .connection
            .prepare_cached("SELECT * FROM journal_screenshots WHERE id = ?")?;
        let mut found = statement.query_map([id], screenshot_of)?;
        Ok(found.next().transpose()?)
    }

    /// Deletes screenshot `id` and then its file in `dir`; `false` when there
    /// was no such row. A file that cannot be removed is left.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn delete_screenshot(&self, dir: &Path, id: &str) -> Result<bool> {
        let Some(record) = self.screenshot(id)? else {
            return Ok(false);
        };
        self.connection
            .execute("DELETE FROM journal_screenshots WHERE id = ?", [id])?;
        let _ = fs::remove_file(record.path(dir));
        Ok(true)
    }
}

fn write_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, bytes)
}

/// The image file at `path`, or `None` when it cannot be read.
#[must_use]
pub fn read_screenshot_file(path: &Path) -> Option<Vec<u8>> {
    fs::read(path).ok()
}

/// Whether the image file at `path` exists.
#[must_use]
pub fn screenshot_file_exists(path: &Path) -> bool {
    path.exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> JournalDb {
        let db = JournalDb::open(Path::new(":memory:")).expect("open");
        db.initialise().expect("schema");
        db
    }

    fn entry(id: &str, symbol: &str, time: &str, tags: &str) -> Vec<(String, Value)> {
        let t = |s: &str| Value::Text(s.to_owned());
        vec![
            ("id".into(), t(id)),
            ("symbol".into(), t(symbol)),
            ("exchange".into(), t("NSE")),
            ("side".into(), t("BUY")),
            ("quantity".into(), Value::Integer(10)),
            ("entry_price".into(), Value::Real(100.0)),
            ("entry_time".into(), t(time)),
            ("tags".into(), t(tags)),
            ("notes".into(), t("clean breakout")),
            ("created_at".into(), t(time)),
            ("updated_at".into(), t(time)),
        ]
    }

    fn ids(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match &r[0].1 {
                Value::Text(id) => id.clone(),
                other => panic!("id {other:?}"),
            })
            .collect()
    }

    #[test]
    fn entries_list_filter_search_and_delete() {
        let mut db = db();
        db.add_entry(
            &entry("a", "INFY", "2026-04-07T09:00:00+05:30", "[\"x\", \"y\"]"),
            &["x".into(), "y".into()],
        )
        .expect("add a");
        db.add_entry(
            &entry("b", "TCS", "2026-04-08T09:00:00+05:30", "[\"x\"]"),
            &["x".into()],
        )
        .expect("add b");
        let all = db.list_entries(&EntryFilters::default()).expect("list");
        assert_eq!(ids(&all), ["b", "a"]);
        assert_eq!(all[0].len(), ENTRY_COLUMNS.len());
        let tagged = EntryFilters {
            tags: vec!["x".into(), "y".into(), "x".into()],
            ..EntryFilters::default()
        };
        assert_eq!(ids(&db.list_entries(&tagged).expect("tags")), ["a"]);
        let day = EntryFilters {
            start_date: Some("2026-04-08".into()),
            side: Some("buy".into()),
            ..EntryFilters::default()
        };
        assert_eq!(ids(&db.list_entries(&day).expect("day")), ["b"]);
        assert_eq!(
            ids(&db.search("breakout", 100, 0).expect("search")).len(),
            2
        );
        assert_eq!(ids(&db.search("TCS", 100, 0).expect("search")), ["b"]);
        // Unbalanced quotes are read as a phrase, never an error.
        assert!(
            db.search("\"unbalanced", 100, 0)
                .expect("phrase")
                .is_empty()
        );
        assert!(db.search("  ", 100, 0).expect("blank").is_empty());
        db.update_entry("a", &[("notes".into(), Value::Text("omega".into()))], &[])
            .expect("update");
        assert_eq!(ids(&db.search("omega", 100, 0).expect("search")), ["a"]);
        assert!(db.list_entries(&tagged).expect("tags").is_empty());
        assert!(db.delete_entry("a").expect("delete"));
        assert!(!db.delete_entry("a").expect("again"));
        assert!(db.search("omega", 100, 0).expect("search").is_empty());
    }

    #[test]
    fn a_column_outside_the_table_is_refused() {
        let mut db = db();
        let mut row = entry("a", "INFY", "2026-04-07T09:00:00+05:30", "[]");
        row.push((
            "id = id; DROP TABLE journal_entries; --".into(),
            Value::Null,
        ));
        assert!(matches!(
            db.add_entry(&row, &[]),
            Err(JournalError::Column(_))
        ));
        let set = [("created_at".to_owned(), Value::Null)];
        assert!(matches!(
            db.update_entry("a", &set, &[]),
            Err(JournalError::Column(_))
        ));
    }

    #[test]
    fn a_missing_value_is_a_constraint() {
        let mut db = db();
        let mut row = entry("a", "INFY", "2026-04-07T09:00:00+05:30", "[]");
        row[5].1 = Value::Null;
        let error = db
            .add_entry(&row, &[])
            .expect_err("entry_price is required");
        assert!(error.is_constraint());
    }

    #[test]
    fn notes_save_list_and_delete() {
        let db = db();
        let saved = db
            .upsert_daily_note("2026-04-07", "two words")
            .expect("save");
        let saved = saved.expect("a time");
        assert!(saved.ends_with("+05:30"));
        db.upsert_daily_note("2026-04-08", "one").expect("save");
        let listed = db.list_daily_notes().expect("list");
        assert_eq!(listed[0].date, "2026-04-08");
        assert_eq!(listed[1].word_count, 2);
        assert_eq!(
            db.upsert_daily_note("2026-04-07", "").expect("delete"),
            None
        );
        assert!(db.daily_note("2026-04-07").expect("read").is_none());
    }

    #[test]
    fn screenshots_dedupe_and_files() {
        let temp = tempfile::tempdir().expect("temp dir");
        let dir = temp.path().join(SCREENSHOTS_DIR_NAME);
        let db = db();
        let url = format!("data:image/png;base64,{}", screenshot::encode(b"png-bytes"));
        let (first, blob, created) = db.add_screenshot(&dir, "t1", &url).expect("add");
        assert!(created);
        assert_eq!(blob, b"png-bytes");
        assert_eq!(fs::read(first.path(&dir)).expect("file"), b"png-bytes");
        fs::remove_file(first.path(&dir)).expect("remove");
        let (again, _, created) = db.add_screenshot(&dir, "t1", &url).expect("again");
        assert!(!created);
        assert_eq!(again, first);
        assert!(first.path(&dir).exists(), "a missing file is written again");
        assert!(matches!(
            db.add_screenshot(&dir, "", &url),
            Err(JournalError::Refused(screenshot::Refusal::TradeKey))
        ));
        assert_eq!(db.screenshots().expect("list").len(), 1);
        assert!(db.delete_screenshot(&dir, &first.id).expect("delete"));
        assert!(!first.path(&dir).exists());
        assert!(!db.delete_screenshot(&dir, &first.id).expect("again"));
    }

    #[test]
    fn uuids_are_version_4() {
        let id = uuid4();
        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..15], "4");
        assert!(matches!(&id[19..20], "8" | "9" | "a" | "b"));
    }

    #[test]
    fn a_duckdb_file_is_moved_aside() {
        let temp = tempfile::tempdir().expect("temp dir");
        let dir = temp.path();
        let path = dir.join(DB_NAME);
        let mut bytes = vec![0_u8; 8];
        bytes.extend_from_slice(b"DUCK");
        bytes.resize(4096, 0);
        fs::write(&path, &bytes).expect("write");
        let db = JournalDb::open(&path).expect("open");
        db.initialise().expect("schema");
        assert!(dir.join("journal.sqlite.pre-sqlite.bak").exists());
    }
}
