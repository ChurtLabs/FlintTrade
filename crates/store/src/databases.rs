//! Every database file a workspace holds, and the SQLite ones opened, read
//! and written exactly as the Python stores that own them keep them.
//!
//! [`catalogue`] names each file the backend keeps in a workspace: where it
//! lives, which Python class owns it, how that class opens it, the marker
//! files it needs and its schema exactly as SQLite stores it. The catalogue is
//! recorded from today's Python stores by
//! `scripts/record_store_fixtures/workspace.py` and compiled in; a Python test
//! fails when a store's schema changes until it is recorded again.
//!
//! [`Database::open`] opens a SQLite file with its owner's pragmas, checks its
//! markers and refuses it unless its schema and `user_version` are exactly the
//! catalogue's. Upgrading an older layout stays with the Python owner until
//! that service moves to Rust, so an older file is refused, never changed.
//! Rows are read and written generically; typed access arrives with each
//! service. DuckDB files are named here and opened by [`crate::DuckDatabase`].

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use rusqlite::types::Value;
use rusqlite::{Connection, OpenFlags, params_from_iter};
use serde::Deserialize;

use crate::lease::WorkspaceLease;
use crate::sqlite::{self, Durability, OpenOptions};

/// The catalogue as recorded, compiled in.
const CATALOGUE: &str = include_str!("../schemas/catalogue.json");

/// The marker an authority database (`auth_state.sqlite`,
/// `webhook_secrets.db`) keeps beside it, as `.<name>.authority`.
pub(crate) const AUTHORITY_MARKER: &[u8] = b"flinttrade-auth-authority-v1\n";

/// Which engine a file belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    /// SQLite.
    Sqlite,
    /// DuckDB.
    Duckdb,
}

/// How the owning Python store opens its file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Opener {
    /// `flinttrade_core.db.open_sqlite`.
    OpenSqlite,
    /// An authority database: `?mode=rw`, `synchronous = FULL`, and the
    /// `.<name>.authority` marker beside it.
    Authority,
    /// A model-evidence database: `open_sqlite` with `FULL` durability, a
    /// `model_authority` row and a `<name>.authority.json` marker that
    /// records its exact schema.
    ModelEvidence,
    /// `sqlite3.connect` with the store's own pragmas.
    PlainSqlite,
    /// `duckdb.connect`.
    Duckdb,
}

/// The pragmas the owner sets when it opens its file; `None` where it sets
/// none and SQLite's default applies.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Pragmas {
    /// `journal_mode`.
    pub journal_mode: Option<String>,
    /// `synchronous`.
    pub synchronous: Option<String>,
    /// `foreign_keys`.
    pub foreign_keys: Option<String>,
    /// `busy_timeout` in milliseconds.
    pub busy_timeout: Option<u32>,
}

/// One object of a SQLite schema, as `sqlite_master` holds it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SchemaObject {
    /// `table`, `index`, `trigger` or `view`.
    pub kind: String,
    /// The object's name.
    pub name: String,
    /// The table it belongs to.
    pub table: String,
    /// The statement that made it, exactly as stored; `None` for SQLite's
    /// automatic indexes.
    pub sql: Option<String>,
}

/// One database file a workspace holds.
#[derive(Debug, Clone)]
pub struct KnownDatabase {
    /// Where it lives in a workspace, with forward slashes. `{broker}` or
    /// `{run_id}` stands for one path segment where there is a file per
    /// broker or per run.
    pub path: String,
    /// The file the catalogue was read from in the recorded sample workspace.
    pub sample: String,
    /// Its engine.
    pub engine: Engine,
    /// The Python module and class that own it.
    pub owner: String,
    /// How the owner opens it.
    pub opener: Opener,
    /// The pragmas the owner sets.
    pub pragmas: Pragmas,
    /// The marker files, relative to the workspace, the owner needs beside it.
    pub markers: Vec<String>,
    /// SQLite's `user_version`; `None` for DuckDB.
    pub user_version: Option<i64>,
    /// The SQLite schema, ordered by name; empty for DuckDB.
    pub schema: Vec<SchemaObject>,
    /// The DuckDB schema; empty for SQLite.
    pub duckdb: DuckdbSchema,
}

/// A DuckDB file's schema as `duckdb_columns()`, `duckdb_sequences()` and
/// `duckdb_indexes()` report it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DuckdbSchema {
    /// Each column, ordered by table and position.
    pub columns: Vec<DuckdbColumn>,
    /// Each sequence, ordered by name.
    pub sequences: Vec<DuckdbSequence>,
    /// Each index, ordered by name.
    pub indexes: Vec<DuckdbIndex>,
}

/// One column of a DuckDB table.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct DuckdbColumn {
    /// The table.
    pub table: String,
    /// The column.
    pub name: String,
    /// Its type, as DuckDB names it.
    pub data_type: String,
    /// Its position in the table, from 1.
    pub index: i64,
}

/// One DuckDB sequence.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct DuckdbSequence {
    /// Its name.
    pub name: String,
    /// The statement DuckDB reports for it. Its `START` clause carries the
    /// sequence's current value, so it is left out when two are compared.
    pub sql: String,
}

/// One DuckDB index.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct DuckdbIndex {
    /// Its name.
    pub name: String,
    /// The table it indexes.
    pub table: String,
    /// The statement that made it.
    pub sql: Option<String>,
}

impl KnownDatabase {
    /// Whether `relative` (forward slashes) is this file's path.
    #[must_use]
    pub fn matches(&self, relative: &str) -> bool {
        let mut pattern = self.path.split('/');
        let mut path = relative.split('/');
        loop {
            match (pattern.next(), path.next()) {
                (None, None) => return true,
                (Some(want), Some(have)) => {
                    if !segment_matches(want, have) {
                        return false;
                    }
                }
                _ => return false,
            }
        }
    }
}

/// A segment such as `{broker}.db` against `dhan.db`: a placeholder stands
/// for one or more characters, never `.` or `..` alone.
fn segment_matches(want: &str, have: &str) -> bool {
    match (want.find('{'), want.find('}')) {
        (Some(open), Some(close)) if open < close => {
            if have == "." || have == ".." {
                return false;
            }
            let (prefix, suffix) = (&want[..open], &want[close + 1..]);
            have.len() > prefix.len() + suffix.len()
                && have.starts_with(prefix)
                && have.ends_with(suffix)
                && !have[prefix.len()..have.len() - suffix.len()].contains('/')
        }
        _ => want == have,
    }
}

#[derive(Deserialize)]
struct RawCatalogue {
    files: Vec<RawFile>,
}

#[derive(Deserialize)]
struct RawFile {
    path: String,
    sample: String,
    engine: Engine,
    owner: String,
    opener: Opener,
    pragmas: Pragmas,
    markers: Vec<String>,
    #[serde(default)]
    user_version: Option<i64>,
    schema: Vec<serde_json::Value>,
    #[serde(default)]
    sequences: Vec<(String, String)>,
    #[serde(default)]
    indexes: Vec<(String, String, Option<String>)>,
}

fn parse(text: &str) -> Result<Vec<KnownDatabase>, String> {
    let raw: RawCatalogue = serde_json::from_str(text).map_err(|error| error.to_string())?;
    raw.files
        .into_iter()
        .map(|file| {
            let (schema, duckdb) = match file.engine {
                Engine::Sqlite => (
                    file.schema
                        .into_iter()
                        .map(|row| {
                            serde_json::from_value::<(String, String, String, Option<String>)>(row)
                                .map(|(kind, name, table, sql)| SchemaObject {
                                    kind,
                                    name,
                                    table,
                                    sql,
                                })
                                .map_err(|error| format!("{}: {error}", file.path))
                        })
                        .collect::<Result<Vec<_>, _>>()?,
                    DuckdbSchema::default(),
                ),
                Engine::Duckdb => (
                    Vec::new(),
                    DuckdbSchema {
                        columns: file
                            .schema
                            .into_iter()
                            .map(|row| {
                                serde_json::from_value::<(String, String, String, i64)>(row)
                                    .map(|(table, name, data_type, index)| DuckdbColumn {
                                        table,
                                        name,
                                        data_type,
                                        index,
                                    })
                                    .map_err(|error| format!("{}: {error}", file.path))
                            })
                            .collect::<Result<Vec<_>, _>>()?,
                        sequences: file
                            .sequences
                            .into_iter()
                            .map(|(name, sql)| DuckdbSequence { name, sql })
                            .collect(),
                        indexes: file
                            .indexes
                            .into_iter()
                            .map(|(name, table, sql)| DuckdbIndex { name, table, sql })
                            .collect(),
                    },
                ),
            };
            Ok(KnownDatabase {
                path: file.path,
                sample: file.sample,
                engine: file.engine,
                owner: file.owner,
                opener: file.opener,
                pragmas: file.pragmas,
                markers: file.markers,
                user_version: file.user_version,
                schema,
                duckdb,
            })
        })
        .collect()
}

/// Every database file a workspace holds, ordered by path.
///
/// # Panics
///
/// Never at run time: the compiled-in catalogue is checked by the crate's
/// tests.
pub fn catalogue() -> &'static [KnownDatabase] {
    static PARSED: OnceLock<Vec<KnownDatabase>> = OnceLock::new();
    PARSED.get_or_init(|| parse(CATALOGUE).expect("the compiled-in catalogue parses"))
}

/// The catalogue entry for `relative`, a path inside the workspace with
/// forward slashes.
#[must_use]
pub fn identify(relative: &str) -> Option<&'static KnownDatabase> {
    catalogue().iter().find(|known| known.matches(relative))
}

/// What went wrong opening or using a database.
#[derive(Debug, thiserror::Error)]
pub enum DatabaseError {
    /// The path is not one the catalogue names.
    #[error("{0} is not a database FlintTrade keeps")]
    Unknown(String),
    /// The file is a DuckDB database, opened with [`crate::DuckDatabase`].
    #[error("{0} is a DuckDB database")]
    NotSqlite(String),
    /// The file is a SQLite database, opened with [`Database`].
    #[error("{0} is a SQLite database")]
    NotDuckdb(String),
    /// A DuckDB file opened read-only was asked to write.
    #[error("{0} is open read-only")]
    ReadOnly(String),
    /// A Parquet export or import was refused.
    #[error("{0}")]
    Parquet(String),
    /// The file does not exist.
    #[error("{0} does not exist")]
    Missing(String),
    /// A marker the owner needs is missing or does not match the database.
    #[error("{path}: {detail}")]
    Marker {
        /// The database.
        path: String,
        /// What is wrong.
        detail: String,
    },
    /// The schema or `user_version` differs from the catalogue's.
    #[error("{path}: the schema differs from the one FlintTrade writes: {}", .differences.join("; "))]
    Schema {
        /// The database.
        path: String,
        /// Each difference.
        differences: Vec<String>,
    },
    /// The target of a rebuild already exists.
    #[error("{0} already exists")]
    Exists(String),
    /// SQLite failed.
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    /// DuckDB failed.
    #[cfg(feature = "duckdb")]
    #[error(transparent)]
    Duckdb(#[from] duckdb::Error),
    /// The file system failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl DatabaseError {
    /// A stable code for the error.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unknown(_) => "store_database_unknown",
            Self::NotSqlite(_) => "store_database_not_sqlite",
            Self::NotDuckdb(_) => "store_database_not_duckdb",
            Self::ReadOnly(_) => "store_database_read_only",
            Self::Parquet(_) => "store_parquet_refused",
            Self::Missing(_) => "store_database_missing",
            Self::Marker { .. } => "store_database_marker_invalid",
            Self::Schema { .. } => "store_database_schema_mismatch",
            Self::Exists(_) => "store_database_exists",
            Self::Sqlite(_) | Self::Io(_) => "store_operation_failed",
            #[cfg(feature = "duckdb")]
            Self::Duckdb(_) => "store_operation_failed",
        }
    }
}

type Result<T, E = DatabaseError> = std::result::Result<T, E>;

/// One row of a table: its rowid, where the table has one, and its stored
/// columns in table order.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// The rowid; `None` for a `WITHOUT ROWID` table.
    pub rowid: Option<i64>,
    /// Each stored column and its value. Generated and hidden columns are
    /// left out, since they cannot be written.
    pub cells: Vec<(String, Value)>,
}

/// A SQLite database of the workspace, opened as its owner opens it.
pub struct Database {
    connection: Connection,
    known: &'static KnownDatabase,
    relative: String,
}

impl fmt::Debug for Database {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Database")
            .field("path", &self.relative)
            .field("owner", &self.known.owner)
            .finish_non_exhaustive()
    }
}

impl Database {
    /// Open the existing database at `relative` in the leased workspace with
    /// its owner's pragmas, after checking its markers, schema and
    /// `user_version` against the catalogue. Nothing is created or changed.
    ///
    /// # Errors
    ///
    /// When the path is not in the catalogue, names a DuckDB file or a file
    /// that does not exist, a marker is missing or wrong, or the schema
    /// differs.
    pub fn open(lease: &WorkspaceLease, relative: &str) -> Result<Self> {
        Self::open_at(lease.workspace().root(), relative, false)
    }

    /// [`Database::open`] read-only and with no pragmas, so that nothing in
    /// the file can change, not even its journal mode: for checking a
    /// workspace.
    ///
    /// # Errors
    ///
    /// As [`Database::open`].
    pub fn open_read_only(lease: &WorkspaceLease, relative: &str) -> Result<Self> {
        Self::open_at(lease.workspace().root(), relative, true)
    }

    fn open_at(root: &Path, relative: &str, read_only: bool) -> Result<Self> {
        let known = identify(relative).ok_or_else(|| DatabaseError::Unknown(relative.into()))?;
        if known.engine != Engine::Sqlite {
            return Err(DatabaseError::NotSqlite(relative.into()));
        }
        let path = root.join(relative);
        if !path.is_file() {
            return Err(DatabaseError::Missing(relative.into()));
        }
        check_markers(root, relative, known)?;
        let connection = if read_only {
            let connection = open_untouched(&path)?;
            connection.busy_timeout(Duration::from_secs(5))?;
            connection
        } else {
            connect(&path, known)?
        };
        let database = Self {
            connection,
            known,
            relative: relative.into(),
        };
        let differences = database.differences()?;
        if !differences.is_empty() {
            return Err(DatabaseError::Schema {
                path: relative.into(),
                differences,
            });
        }
        if known.opener == Opener::ModelEvidence {
            database.check_model_authority(root)?;
        }
        Ok(database)
    }

    /// The catalogue entry this database was opened as.
    #[must_use]
    pub fn known(&self) -> &'static KnownDatabase {
        self.known
    }

    /// The open connection, for callers that read or write with SQL.
    #[must_use]
    pub fn connection(&self) -> &Connection {
        &self.connection
    }

    /// How this database's schema and `user_version` differ from the
    /// catalogue's; empty when they match exactly.
    ///
    /// # Errors
    ///
    /// When SQLite cannot read the schema.
    pub fn differences(&self) -> Result<Vec<String>> {
        let mut differences = schema_differences(&schema(&self.connection)?, &self.known.schema);
        let version: i64 = self
            .connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if Some(version) != self.known.user_version {
            differences.push(format!(
                "user_version is {version}, expected {}",
                self.known.user_version.unwrap_or_default()
            ));
        }
        Ok(differences)
    }

    /// The names of the tables, SQLite's own and full-text index tables
    /// included, in creation order.
    ///
    /// # Errors
    ///
    /// When SQLite fails.
    pub fn tables(&self) -> Result<Vec<String>> {
        let mut statement = self
            .connection
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY rowid")?;
        let names = statement
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(names)
    }

    /// Every row of `table`, by rowid where it has one.
    ///
    /// # Errors
    ///
    /// When the table does not exist or SQLite fails.
    pub fn rows(&self, table: &str) -> Result<Vec<Row>> {
        read_rows(&self.connection, table)
    }

    /// Insert one row into `table`, a rowid included where `rowid` is set,
    /// and return the new rowid. The table's triggers and constraints apply.
    ///
    /// # Errors
    ///
    /// When a column does not exist, a constraint or trigger refuses the row,
    /// or SQLite fails.
    pub fn insert(&self, table: &str, row: &Row) -> Result<i64> {
        insert_row(&self.connection, table, row)?;
        Ok(self.connection.last_insert_rowid())
    }

    /// Write a new database at `target`, which must not exist, holding this
    /// one's exact schema, `user_version` and rows. Tables are made first and
    /// filled, full-text index tables included, and indexes and triggers come
    /// last, so the copy holds what the original holds and no trigger runs
    /// twice. Marker files are not copied.
    ///
    /// # Errors
    ///
    /// When `target` exists or SQLite fails.
    pub fn rebuild_into(&self, target: &Path) -> Result<()> {
        if target.exists() {
            return Err(DatabaseError::Exists(target.display().to_string()));
        }
        let copy = Connection::open_with_flags(
            target,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let objects = creation_order(&self.connection)?;
        let virtual_tables: Vec<&str> = objects
            .iter()
            .filter(|object| object.kind == "table" && is_virtual(object))
            .map(|object| object.name.as_str())
            .collect();
        let shadow = |name: &str| {
            virtual_tables
                .iter()
                .any(|table| name.len() > table.len() + 1 && name.starts_with(&format!("{table}_")))
        };
        copy.execute_batch("PRAGMA foreign_keys = OFF; BEGIN IMMEDIATE;")?;
        for object in &objects {
            if object.kind == "table"
                && !object.name.starts_with("sqlite_")
                && !shadow(&object.name)
                && let Some(sql) = &object.sql
            {
                copy.execute_batch(sql)?;
            }
        }
        for object in &objects {
            if object.kind != "table" || is_virtual(object) {
                continue;
            }
            if shadow(&object.name) || object.name == "sqlite_sequence" {
                copy.execute(&format!("DELETE FROM {}", quote(&object.name)), [])?;
            }
            for row in read_rows(&self.connection, &object.name)? {
                insert_row(&copy, &object.name, &row)?;
            }
        }
        for object in &objects {
            if object.kind != "table"
                && let Some(sql) = &object.sql
            {
                copy.execute_batch(sql)?;
            }
        }
        let version: i64 = self
            .connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        copy.execute_batch(&format!("PRAGMA user_version = {version}; COMMIT;"))?;
        let journal: String = self
            .connection
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
        if journal.eq_ignore_ascii_case("wal") {
            copy.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
        }
        copy.close().map_err(|(_, error)| error)?;
        Ok(())
    }

    /// For a model-evidence database: the `model_authority` row and the
    /// marker's recorded schema match the database.
    fn check_model_authority(&self, root: &Path) -> Result<()> {
        let marker = model_evidence_marker(&self.relative);
        let text = fs::read(root.join(&marker))?;
        let recorded: serde_json::Value =
            serde_json::from_slice(&text).map_err(|error| self.marker(&marker, error))?;
        let id = recorded.get("id").and_then(serde_json::Value::as_str);
        let schema = recorded.get("schema").and_then(serde_json::Value::as_array);
        let (Some(id), Some(schema)) = (id, schema) else {
            return Err(self.marker(&marker, "it has no id or schema"));
        };
        let mut statement = self.connection.prepare(
            "SELECT sql FROM sqlite_master WHERE name NOT GLOB 'sqlite_*' ORDER BY name",
        )?;
        let actual: Vec<Option<String>> = statement
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let expected: Vec<Option<String>> = schema
            .iter()
            .map(|sql| sql.as_str().map(str::to_owned))
            .collect();
        if actual != expected {
            return Err(self.marker(&marker, "its schema is not the database's"));
        }
        let rows: Vec<String> = self
            .connection
            .prepare("SELECT id FROM model_authority")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        if rows != [id] {
            return Err(self.marker(&marker, "its id is not the database's"));
        }
        Ok(())
    }

    fn marker(&self, marker: &str, detail: impl fmt::Display) -> DatabaseError {
        DatabaseError::Marker {
            path: self.relative.clone(),
            detail: format!("{marker}: {detail}"),
        }
    }
}

/// `<dir>/<name>.authority.json` for `<dir>/<name>`.
fn model_evidence_marker(relative: &str) -> String {
    format!("{relative}.authority.json")
}

/// `<dir>/.<name>.authority` for `<dir>/<name>`.
fn authority_marker(relative: &str) -> String {
    match relative.rsplit_once('/') {
        Some((dir, name)) => format!("{dir}/.{name}.authority"),
        None => format!(".{relative}.authority"),
    }
}

pub(crate) fn check_markers(root: &Path, relative: &str, known: &KnownDatabase) -> Result<()> {
    // Only files with one copy per workspace have markers, so each is a fixed path.
    for marker in &known.markers {
        if !root.join(marker).is_file() {
            return Err(DatabaseError::Marker {
                path: relative.into(),
                detail: format!("{marker} is missing"),
            });
        }
    }
    if known.opener == Opener::Authority {
        let marker = authority_marker(relative);
        if fs::read(root.join(&marker))? != AUTHORITY_MARKER {
            return Err(DatabaseError::Marker {
                path: relative.into(),
                detail: format!("{marker} is not an authority marker"),
            });
        }
    }
    Ok(())
}

/// Open `path` read-only so that no file is written, not even the `-shm`
/// index SQLite keeps beside a database in WAL mode. With no `-wal` file
/// beside it every committed row is in the database itself, so it opens as
/// immutable; with one, it opens read-only so the log is read too.
fn open_untouched(path: &Path) -> rusqlite::Result<Connection> {
    let mut log = path.as_os_str().to_owned();
    log.push("-wal");
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    if Path::new(&log).exists() {
        return Connection::open_with_flags(path, flags);
    }
    let mut uri = String::from("file:");
    for byte in path.to_string_lossy().bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                uri.push(char::from(byte));
            }
            _ => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    uri.push_str("?immutable=1");
    Connection::open_with_flags(uri, flags | OpenFlags::SQLITE_OPEN_URI)
}

/// Open `path`, which must exist, the way its owner does.
fn connect(path: &Path, known: &KnownDatabase) -> Result<Connection> {
    let full = known
        .pragmas
        .synchronous
        .as_deref()
        .is_some_and(|level| level.eq_ignore_ascii_case("full"));
    let connection = match known.opener {
        Opener::OpenSqlite | Opener::ModelEvidence => sqlite::open(
            path,
            OpenOptions {
                durability: if full {
                    Durability::Full
                } else {
                    Durability::Normal
                },
                strict_existing: true,
                ..OpenOptions::default()
            },
        )?,
        Opener::Authority | Opener::PlainSqlite | Opener::Duckdb => {
            let connection = Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?;
            let pragmas = &known.pragmas;
            connection.busy_timeout(Duration::from_millis(u64::from(
                pragmas.busy_timeout.unwrap_or(5000),
            )))?;
            if let Some(mode) = &pragmas.journal_mode {
                connection.query_row(&format!("PRAGMA journal_mode = {mode}"), [], |_| Ok(()))?;
            }
            for (name, value) in [
                ("synchronous", &pragmas.synchronous),
                ("foreign_keys", &pragmas.foreign_keys),
            ] {
                if let Some(value) = value {
                    connection.execute_batch(&format!("PRAGMA {name} = {value}"))?;
                }
            }
            connection
        }
    };
    Ok(connection)
}

/// The schema of an open database, ordered by name.
///
/// # Errors
///
/// When SQLite fails.
pub fn schema(connection: &Connection) -> rusqlite::Result<Vec<SchemaObject>> {
    objects(
        connection,
        "SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY name",
    )
}

fn creation_order(connection: &Connection) -> rusqlite::Result<Vec<SchemaObject>> {
    objects(
        connection,
        "SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY rowid",
    )
}

fn objects(connection: &Connection, sql: &str) -> rusqlite::Result<Vec<SchemaObject>> {
    let mut statement = connection.prepare(sql)?;
    statement
        .query_map([], |row| {
            Ok(SchemaObject {
                kind: row.get(0)?,
                name: row.get(1)?,
                table: row.get(2)?,
                sql: row.get(3)?,
            })
        })?
        .collect()
}

fn is_virtual(object: &SchemaObject) -> bool {
    object.sql.as_deref().is_some_and(|sql| {
        sql.trim_start()
            .get(..20)
            .is_some_and(|start| start.eq_ignore_ascii_case("create virtual table"))
    })
}

/// Each difference between a schema and the catalogue's, in words.
fn schema_differences(actual: &[SchemaObject], expected: &[SchemaObject]) -> Vec<String> {
    let index = |objects: &[SchemaObject]| -> BTreeMap<(String, String), Option<String>> {
        objects
            .iter()
            .map(|object| {
                (
                    (object.kind.clone(), object.name.clone()),
                    object.sql.clone(),
                )
            })
            .collect()
    };
    let (actual, expected) = (index(actual), index(expected));
    let mut differences = Vec::new();
    for ((kind, name), sql) in &expected {
        match actual.get(&(kind.clone(), name.clone())) {
            None => differences.push(format!("{kind} {name} is missing")),
            Some(found) if found != sql => differences.push(format!("{kind} {name} is different")),
            Some(_) => {}
        }
    }
    for (kind, name) in actual.keys() {
        if !expected.contains_key(&(kind.clone(), name.clone())) {
            differences.push(format!("{kind} {name} is not expected"));
        }
    }
    differences
}

/// `"name"` with any `"` doubled.
fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// The columns of `table` that hold stored values, in table order.
fn stored_columns(connection: &Connection, table: &str) -> rusqlite::Result<Vec<String>> {
    let mut statement = connection.prepare(&format!("PRAGMA table_xinfo({})", quote(table)))?;
    statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(1)?, row.get::<_, i64>(6)?))
        })?
        .filter_map(|column| match column {
            // hidden: 0 for an ordinary column; 1 hidden in a virtual table,
            // 2 and 3 generated.
            Ok((name, 0)) => Some(Ok(name)),
            Ok(_) => None,
            Err(error) => Some(Err(error)),
        })
        .collect()
}

fn has_rowid(connection: &Connection, table: &str) -> bool {
    connection
        .prepare(&format!("SELECT rowid FROM {} LIMIT 0", quote(table)))
        .is_ok()
}

fn read_rows(connection: &Connection, table: &str) -> Result<Vec<Row>> {
    let columns = stored_columns(connection, table)?;
    let rowid = has_rowid(connection, table);
    let mut select: Vec<String> = columns.iter().map(|column| quote(column)).collect();
    if rowid {
        select.insert(0, "rowid".into());
    }
    if select.is_empty() {
        return Ok(Vec::new());
    }
    let order = if rowid { " ORDER BY rowid" } else { "" };
    let mut statement = connection.prepare(&format!(
        "SELECT {} FROM {}{order}",
        select.join(", "),
        quote(table)
    ))?;
    let offset = usize::from(rowid);
    let rows = statement
        .query_map([], |row| {
            Ok(Row {
                rowid: if rowid { Some(row.get(0)?) } else { None },
                cells: columns
                    .iter()
                    .enumerate()
                    .map(|(at, column)| Ok((column.clone(), row.get::<_, Value>(at + offset)?)))
                    .collect::<rusqlite::Result<_>>()?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

fn insert_row(connection: &Connection, table: &str, row: &Row) -> Result<()> {
    let mut names: Vec<String> = row.cells.iter().map(|(name, _)| quote(name)).collect();
    let mut values: Vec<&Value> = row.cells.iter().map(|(_, value)| value).collect();
    let rowid = row.rowid.map(Value::Integer);
    if let Some(rowid) = &rowid {
        names.insert(0, "rowid".into());
        values.insert(0, rowid);
    }
    let marks = vec!["?"; values.len()].join(", ");
    connection.execute(
        &format!(
            "INSERT INTO {} ({}) VALUES ({marks})",
            quote(table),
            names.join(", ")
        ),
        params_from_iter(values),
    )?;
    Ok(())
}

/// The first bytes of a DuckDB file carry `DUCK` at offset 8.
const DUCKDB_MAGIC: &[u8; 4] = b"DUCK";

/// What [`check_workspace`] found for one database file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finding {
    /// A file the catalogue names, with the owner's markers and schema (and
    /// for SQLite, `user_version`) exactly as FlintTrade writes them.
    Matches {
        /// Its tables.
        tables: usize,
        /// Its rows across every table.
        rows: usize,
    },
    /// A file the catalogue names that the store would refuse.
    Refused {
        /// The error's code.
        code: &'static str,
        /// What is wrong.
        detail: String,
    },
    /// The credential vault, which is checked when it is opened with its
    /// password ([`crate::Vault`]).
    Vault,
    /// A database file the catalogue does not name, such as a legacy file an
    /// older release left or a backup.
    Unknown,
}

/// Check every database file in the leased workspace against the catalogue,
/// read-only, ordered by path: no file is written. Snapshots, logs and
/// lock files are skipped; so are files that are not SQLite or DuckDB databases.
///
/// # Errors
///
/// When the workspace cannot be walked.
pub fn check_workspace(lease: &WorkspaceLease) -> Result<Vec<(String, Finding)>> {
    let root = lease.workspace().root();
    let mut files = Vec::new();
    walk(root, root, &mut files)?;
    files.sort();
    let mut findings = Vec::new();
    for relative in files {
        let path = root.join(&relative);
        let Some(engine) = engine_of(&path)? else {
            continue;
        };
        let finding = match (identify(&relative), engine) {
            (None, Engine::Sqlite) if relative == crate::vault::VAULT_FILE => Finding::Vault,
            (None, _) => Finding::Unknown,
            #[cfg(not(feature = "duckdb"))]
            (Some(known), Engine::Duckdb) if known.engine == Engine::Duckdb => Finding::Refused {
                code: "store_duckdb_unavailable",
                detail: format!("{relative}: built without DuckDB"),
            },
            #[cfg(feature = "duckdb")]
            (Some(known), Engine::Duckdb) if known.engine == Engine::Duckdb => {
                match crate::DuckDatabase::open_read_only(lease, &relative) {
                    Ok(database) => {
                        let tables = database.tables()?;
                        let mut rows = 0;
                        for table in &tables {
                            rows += usize::try_from(database.count(table)?).unwrap_or_default();
                        }
                        Finding::Matches {
                            tables: tables.len(),
                            rows,
                        }
                    }
                    Err(error) => Finding::Refused {
                        code: error.code(),
                        detail: error.to_string(),
                    },
                }
            }
            (Some(_), _) => match Database::open_read_only(lease, &relative) {
                Ok(database) => {
                    let mut rows = 0;
                    let tables = database.tables()?;
                    for table in &tables {
                        let count: i64 = database.connection().query_row(
                            &format!("SELECT COUNT(*) FROM {}", quote(table)),
                            [],
                            |row| row.get(0),
                        )?;
                        rows += usize::try_from(count).unwrap_or_default();
                    }
                    Finding::Matches {
                        tables: tables.len(),
                        rows,
                    }
                }
                Err(error) => Finding::Refused {
                    code: error.code(),
                    detail: error.to_string(),
                },
            },
        };
        findings.push((relative, finding));
    }
    Ok(findings)
}

/// Collect the files under `dir`, skipping snapshots, logs, links and lock
/// files, which Windows lets nobody read while they are held.
fn walk(root: &Path, dir: &Path, files: &mut Vec<String>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        let Some(relative) = relative_path(root, &path) else {
            continue;
        };
        if kind.is_dir() {
            if relative != "snapshots" && relative != "logs" {
                walk(root, &path, files)?;
            }
        } else if kind.is_file() && path.extension() != Some("lock".as_ref()) {
            files.push(relative);
        }
    }
    Ok(())
}

/// Which engine wrote `path`, judged by its first bytes; `None` for any
/// other file.
fn engine_of(path: &Path) -> Result<Option<Engine>> {
    use std::io::Read as _;
    let mut header = [0_u8; 16];
    let mut file = fs::File::open(path)?;
    let mut read = 0;
    while read < header.len() {
        match file.read(&mut header[read..])? {
            0 => break,
            n => read += n,
        }
    }
    if read == header.len() && &header == b"SQLite format 3\0" {
        Ok(Some(Engine::Sqlite))
    } else if read >= 12 && &header[8..12] == DUCKDB_MAGIC {
        Ok(Some(Engine::Duckdb))
    } else {
        Ok(None)
    }
}

/// The path of `path` inside `root`, with forward slashes; `None` outside it.
#[must_use]
pub fn relative_path(root: &Path, path: &Path) -> Option<String> {
    let relative: PathBuf = path.strip_prefix(root).ok()?.to_path_buf();
    let parts: Option<Vec<&str>> = relative.iter().map(|part| part.to_str()).collect();
    Some(parts?.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_catalogue_parses_and_names_each_file_once() {
        let files = catalogue();
        assert!(files.len() > 40, "{} files", files.len());
        for known in files {
            assert_eq!(identify(&known.sample).map(|k| &k.path), Some(&known.path));
            if known.engine == Engine::Sqlite {
                assert!(!known.schema.is_empty(), "{}", known.path);
                assert!(known.user_version.is_some(), "{}", known.path);
            }
        }
    }

    #[test]
    fn patterns_match_one_segment() {
        let known = identify("contracts/upstox.db").expect("per-broker contracts");
        assert_eq!(known.path, "contracts/{broker}.db");
        assert!(identify("contracts/a/b.db").is_none());
        assert!(identify("contracts/.db").is_none());
        assert!(identify("execution-sessions/run-7/state.sqlite").is_some());
        assert!(identify("execution-sessions/../state.sqlite").is_none());
        assert!(identify("nowhere.db").is_none());
    }

    #[test]
    fn markers_are_named_as_python_names_them() {
        assert_eq!(
            authority_marker("auth_state.sqlite"),
            ".auth_state.sqlite.authority"
        );
        assert_eq!(authority_marker("a/b.db"), "a/.b.db.authority");
        assert_eq!(
            model_evidence_marker("training-jobs.sqlite"),
            "training-jobs.sqlite.authority.json"
        );
    }
}
