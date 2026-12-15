//! Opening SQLite databases the way the backend does
//! (`flinttrade_core.db.open_sqlite`).

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

/// How hard a commit waits for the disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Durability {
    /// `synchronous = NORMAL`: the backend's default.
    #[default]
    Normal,
    /// `synchronous = FULL`: the vault, orders and other records that must
    /// survive a power cut the moment they commit.
    Full,
}

/// How to open a database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenOptions {
    /// How hard a commit waits for the disk.
    pub durability: Durability,
    /// The page cache size in KiB (`cache_size = -<kib>`).
    pub cache_size_kib: u32,
    /// Open only a database that already exists; never create one.
    pub strict_existing: bool,
}

impl Default for OpenOptions {
    fn default() -> Self {
        Self {
            durability: Durability::Normal,
            cache_size_kib: 65_536,
            strict_existing: false,
        }
    }
}

/// The first sixteen bytes of every SQLite database file.
const SQLITE_HEADER: &[u8; 16] = b"SQLite format 3\0";

/// Open `path` with the backend's pragmas: WAL, the chosen synchronous
/// level, a five-second busy timeout, foreign keys on, autocheckpoint every
/// 1000 pages, temporary tables in memory and the given cache size.
/// Statements run in autocommit, as with Python's `isolation_level=None`.
///
/// # Errors
///
/// When the file cannot be opened or is not a SQLite database.
pub fn open(path: &Path, options: OpenOptions) -> rusqlite::Result<Connection> {
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_URI
        | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    if !options.strict_existing {
        flags |= OpenFlags::SQLITE_OPEN_CREATE;
    }
    let connection = Connection::open_with_flags(path, flags)?;
    // Python's sqlite3 timeout=10.0 governs the connect; the pragma below then
    // sets the busy handler every statement uses.
    connection.busy_timeout(Duration::from_secs(10))?;
    let synchronous = match options.durability {
        Durability::Normal => "NORMAL",
        Durability::Full => "FULL",
    };
    connection.execute_batch(&format!(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = {synchronous};
         PRAGMA busy_timeout = 5000;
         PRAGMA foreign_keys = ON;
         PRAGMA wal_autocheckpoint = 1000;
         PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = -{};",
        options.cache_size_kib
    ))?;
    Ok(connection)
}

/// Where DuckDB writes its magic number in a database file's header.
const DUCKDB_MAGIC_OFFSET: usize = 8;

/// Opens `path` as [`open`] does, but a DuckDB file left from before the
/// SQLite move is first moved aside to `<name>.pre-sqlite.bak` (with its
/// sidecars) and a new database made, as Python's `open_sqlite` does. A file
/// that is neither SQLite nor DuckDB still fails, so a damaged database is
/// never thrown away.
///
/// # Errors
///
/// When the file cannot be opened or is not a SQLite database.
pub fn open_recovering(path: &Path, options: OpenOptions) -> rusqlite::Result<Connection> {
    match open(path, options) {
        Ok(connection) => Ok(connection),
        Err(error)
            if !options.strict_existing && path.as_os_str() != ":memory:" && path.is_file() =>
        {
            if quarantine_duckdb(path).is_some() {
                open(path, options)
            } else {
                Err(error)
            }
        }
        Err(error) => Err(error),
    }
}

/// Moves a DuckDB file from before the SQLite move aside, as
/// `flinttrade_core.db` does, and answers where it went. Anything else is
/// left alone.
#[must_use]
pub fn quarantine_duckdb(path: &Path) -> Option<PathBuf> {
    let mut header = [0_u8; DUCKDB_MAGIC_OFFSET + 4];
    let mut file = File::open(path).ok()?;
    file.read_exact(&mut header).ok()?;
    drop(file);
    if &header[DUCKDB_MAGIC_OFFSET..] != b"DUCK" {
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

/// Whether `path` is a SQLite database, judged by its header alone.
///
/// # Errors
///
/// When the file cannot be read.
pub fn is_sqlite_file(path: &Path) -> io::Result<bool> {
    let mut header = [0_u8; 16];
    let mut file = File::open(path)?;
    match file.read_exact(&mut header) {
        Ok(()) => Ok(&header == SQLITE_HEADER),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error),
    }
}

/// Copy the database at `source` into a new file at `target` with SQLite's
/// online backup, so the copy is consistent even if the source has a
/// write-ahead log that has not been checkpointed. The source is opened
/// read-only and left untouched; the target must not exist.
///
/// # Errors
///
/// When either file cannot be opened or the backup fails.
pub fn backup(source: &Path, target: &Path) -> rusqlite::Result<()> {
    let from = Connection::open_with_flags(
        source,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    from.busy_timeout(Duration::from_secs(10))?;
    let mut to = Connection::open_with_flags(
        target,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    {
        let backup = rusqlite::backup::Backup::new(&from, &mut to)?;
        backup.run_to_completion(4096, Duration::from_millis(10), None)?;
    }
    // A backup copies pages, journal mode included; leave the copy as a
    // single self-contained file with no write-ahead log beside it.
    to.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    to.close().map_err(|(_, error)| error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_applies_the_backend_pragmas() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("a.sqlite");
        let db = open(
            &path,
            OpenOptions {
                durability: Durability::Full,
                ..OpenOptions::default()
            },
        )
        .expect("open");
        let text = |pragma: &str| {
            db.query_row(&format!("PRAGMA {pragma}"), [], |row| {
                row.get::<_, rusqlite::types::Value>(0)
            })
            .expect(pragma)
        };
        assert_eq!(
            text("journal_mode"),
            rusqlite::types::Value::Text("wal".into())
        );
        assert_eq!(text("synchronous"), rusqlite::types::Value::Integer(2));
        assert_eq!(text("busy_timeout"), rusqlite::types::Value::Integer(5000));
        assert_eq!(text("foreign_keys"), rusqlite::types::Value::Integer(1));
        assert_eq!(
            text("wal_autocheckpoint"),
            rusqlite::types::Value::Integer(1000)
        );
        assert_eq!(text("temp_store"), rusqlite::types::Value::Integer(2));
        assert_eq!(text("cache_size"), rusqlite::types::Value::Integer(-65_536));
        assert!(db.is_autocommit());
    }

    #[test]
    fn strict_open_never_creates() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("missing.sqlite");
        assert!(
            open(
                &path,
                OpenOptions {
                    strict_existing: true,
                    ..OpenOptions::default()
                }
            )
            .is_err()
        );
        assert!(!path.exists());
    }

    #[test]
    fn backup_copies_uncheckpointed_writes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let source = dir.path().join("live.sqlite");
        let db = open(&source, OpenOptions::default()).expect("open");
        db.execute_batch(
            "PRAGMA wal_autocheckpoint = 0; CREATE TABLE t (v); INSERT INTO t VALUES (1), (2);",
        )
        .expect("write");
        let target = dir.path().join("copy.sqlite");
        backup(&source, &target).expect("backup");
        assert!(is_sqlite_file(&target).expect("header"));
        assert!(!dir.path().join("copy.sqlite-wal").exists());
        let copy = Connection::open(&target).expect("copy");
        let total: i64 = copy
            .query_row("SELECT sum(v) FROM t", [], |row| row.get(0))
            .expect("sum");
        assert_eq!(total, 3);
    }

    #[test]
    fn header_check_tells_sqlite_from_other_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let other = dir.path().join("workspace.json");
        std::fs::write(&other, b"{}").expect("write");
        assert!(!is_sqlite_file(&other).expect("short file"));
    }
}
