//! Every SQLite database in a workspace recorded from today's Python stores
//! opens with its owner's checks, reads back whole, and rebuilds into a file
//! that holds exactly the same schema and rows and opens the same way.
//!
//! The sample workspace and its row counts are recorded by
//! `scripts/record_store_fixtures/workspace.py`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use flinttrade_store::databases::{self, Engine, Row, SchemaObject};
use flinttrade_store::{Database, DatabaseError, Workspace, WorkspaceLease};
use rusqlite::Connection;
use rusqlite::types::Value;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/workspace")
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("mkdir");
    for entry in fs::read_dir(from).expect("read_dir") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).expect("copy");
        }
    }
}

/// A private copy of the sample workspace and its lease.
struct Sample {
    _dir: tempfile::TempDir,
    root: PathBuf,
    lease: WorkspaceLease,
}

fn sample() -> Sample {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("workspace");
    copy_tree(&fixtures().join("sample"), &root);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).expect("chmod");
    }
    let lease = WorkspaceLease::acquire(&Workspace::at(&root).expect("workspace")).expect("lease");
    Sample {
        _dir: dir,
        root,
        lease,
    }
}

fn sqlite_files() -> Vec<&'static databases::KnownDatabase> {
    databases::catalogue()
        .iter()
        .filter(|known| known.engine == Engine::Sqlite)
        .collect()
}

/// Everything a database holds: `user_version`, schema and every row.
#[derive(Debug, PartialEq)]
struct Dump {
    user_version: i64,
    schema: Vec<SchemaObject>,
    rows: BTreeMap<String, Vec<Row>>,
}

fn dump(database: &Database) -> Dump {
    let connection = database.connection();
    Dump {
        user_version: connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("user_version"),
        schema: databases::schema(connection).expect("schema"),
        rows: database
            .tables()
            .expect("tables")
            .into_iter()
            .map(|table| {
                let rows = database.rows(&table).expect("rows");
                (table, rows)
            })
            .collect(),
    }
}

#[test]
fn every_sqlite_file_opens_with_its_owners_checks_and_reads_back_whole() {
    let sample = sample();
    let counts: BTreeMap<String, BTreeMap<String, usize>> =
        serde_json::from_str(&fs::read_to_string(fixtures().join("rows.json")).expect("rows.json"))
            .expect("rows.json parses");
    let files = sqlite_files();
    assert!(files.len() >= 30, "{} SQLite files", files.len());
    for known in files {
        let database = Database::open(&sample.lease, &known.sample)
            .unwrap_or_else(|error| panic!("{}: {error}", known.sample));
        let held = dump(&database);
        let expected = &counts[&known.sample];
        let read: BTreeMap<String, usize> = held
            .rows
            .iter()
            .map(|(table, rows)| (table.clone(), rows.len()))
            .collect();
        assert_eq!(&read, expected, "{}: row counts", known.sample);
        assert!(
            read.values().sum::<usize>() > 0,
            "{}: the sample holds no rows",
            known.sample
        );
    }
}

#[test]
fn every_sqlite_file_rebuilds_into_the_same_schema_and_rows() {
    let original = sample();
    let rebuilt = sample();
    let scratch = tempfile::tempdir().expect("scratch");
    for known in sqlite_files() {
        let source = Database::open(&original.lease, &known.sample)
            .unwrap_or_else(|error| panic!("{}: {error}", known.sample));
        let target = scratch.path().join(known.sample.replace('/', "__"));
        source
            .rebuild_into(&target)
            .unwrap_or_else(|error| panic!("{}: rebuild: {error}", known.sample));
        // Put the rebuilt file where the original was, beside the same
        // markers, and open it with the owner's checks.
        let place = rebuilt.root.join(&known.sample);
        fs::remove_file(&place).expect("remove");
        fs::copy(&target, &place).expect("place");
        let copy = Database::open(&rebuilt.lease, &known.sample)
            .unwrap_or_else(|error| panic!("{}: reopen: {error}", known.sample));
        assert_eq!(dump(&copy), dump(&source), "{}", known.sample);
        let journal = |connection: &Connection| -> String {
            connection
                .query_row("PRAGMA journal_mode", [], |row| row.get(0))
                .expect("journal_mode")
        };
        assert_eq!(
            journal(copy.connection()),
            journal(source.connection()),
            "{}: journal mode",
            known.sample
        );
    }
    assert!(
        matches!(
            Database::open(&original.lease, "watchlist.db")
                .expect("open")
                .rebuild_into(&scratch.path().join("watchlist.db")),
            Err(DatabaseError::Exists(_))
        ),
        "a rebuild never writes over a file"
    );
}

#[test]
fn rows_written_through_the_store_read_back() {
    let sample = sample();
    let database = Database::open(&sample.lease, "watchlist.db").expect("open");
    let table = "watchlist";
    let before = database.rows(table).expect("rows");
    let mut row = before.first().expect("a sample row").clone();
    row.rowid = None;
    for (column, value) in &mut row.cells {
        match column.as_str() {
            "symbol" => *value = Value::Text("HDFCBANK".into()),
            "exchange" => *value = Value::Text("NSE".into()),
            _ => {}
        }
    }
    let rowid = database.insert(table, &row).expect("insert");
    let after = database.rows(table).expect("rows");
    assert_eq!(after.len(), before.len() + 1);
    let written = after.last().expect("the new row");
    assert_eq!(written.rowid, Some(rowid));
    assert!(
        written
            .cells
            .contains(&("symbol".into(), Value::Text("HDFCBANK".into())))
    );
    drop(database);
    // Python's own constraint still applies: a symbol on an exchange is
    // listed once.
    let database = Database::open(&sample.lease, "watchlist.db").expect("reopen");
    assert!(database.insert(table, &row).is_err());
}

fn open_error(sample: &Sample, relative: &str) -> DatabaseError {
    Database::open(&sample.lease, relative).expect_err(relative)
}

#[test]
fn a_changed_schema_is_refused_and_left_alone() {
    let sample = sample();
    let path = sample.root.join("security.db");
    {
        let connection = Connection::open(&path).expect("open");
        connection
            .execute_batch("CREATE TABLE extra (id INTEGER PRIMARY KEY)")
            .expect("add a table");
    }
    let before = fs::read(&path).expect("read");
    let error = open_error(&sample, "security.db");
    assert_eq!(error.code(), "store_database_schema_mismatch", "{error}");
    assert!(
        error.to_string().contains("table extra is not expected"),
        "{error}"
    );
    assert_eq!(fs::read(&path).expect("read"), before);
}

#[test]
fn an_older_user_version_is_refused() {
    let sample = sample();
    let path = sample.root.join("order-lifecycle.sqlite3");
    Connection::open(&path)
        .expect("open")
        .execute_batch("PRAGMA user_version = 7")
        .expect("downgrade");
    let error = open_error(&sample, "order-lifecycle.sqlite3");
    assert_eq!(error.code(), "store_database_schema_mismatch");
    assert!(
        error.to_string().contains("user_version is 7, expected 8"),
        "{error}"
    );
}

#[test]
fn markers_are_checked_as_their_owners_check_them() {
    let sample = sample();
    fs::remove_file(sample.root.join("knowledge/authority.json")).expect("remove");
    assert_eq!(
        open_error(&sample, "knowledge/memory.sqlite").code(),
        "store_database_marker_invalid"
    );

    fs::write(
        sample.root.join(".auth_state.sqlite.authority"),
        b"something else\n",
    )
    .expect("overwrite");
    assert_eq!(
        open_error(&sample, "auth_state.sqlite").code(),
        "store_database_marker_invalid"
    );

    let marker = sample.root.join("training-jobs.sqlite.authority.json");
    let mut recorded: serde_json::Value =
        serde_json::from_slice(&fs::read(&marker).expect("read")).expect("json");
    recorded["id"] = serde_json::Value::String("00000000-0000-4000-8000-000000000000".into());
    fs::write(&marker, serde_json::to_vec(&recorded).expect("json")).expect("write");
    let error = open_error(&sample, "training-jobs.sqlite");
    assert_eq!(error.code(), "store_database_marker_invalid");
    assert!(error.to_string().contains("its id"), "{error}");
}

#[test]
fn unknown_missing_and_duckdb_files_are_refused() {
    let sample = sample();
    assert_eq!(
        open_error(&sample, "notes.db").code(),
        "store_database_unknown"
    );
    assert_eq!(
        open_error(&sample, "contracts/upstox.db").code(),
        "store_database_missing"
    );
    assert_eq!(
        open_error(&sample, "data/flint.duckdb").code(),
        "store_database_not_sqlite"
    );
}

/// Every file under `root` and its bytes.
fn tree(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).expect("read_dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                pending.push(path);
            } else {
                files.insert(path.clone(), fs::read(&path).expect("read"));
            }
        }
    }
    files
}

#[test]
fn checking_a_workspace_reports_every_database_and_writes_nothing() {
    use databases::Finding;

    let sample = sample();
    Connection::open(sample.root.join("security.db"))
        .expect("open")
        .execute_batch("DROP TABLE security_ip_bans")
        .expect("drop a table");
    Connection::open(sample.root.join("notes.db"))
        .expect("create")
        .execute_batch("CREATE TABLE note (body TEXT)")
        .expect("unknown database");
    fs::write(
        sample.root.join("credentials.db"),
        b"SQLite format 3\0 stand-in",
    )
    .expect("vault stand-in");
    let before = tree(&sample.root);

    let findings: BTreeMap<String, Finding> = databases::check_workspace(&sample.lease)
        .expect("check")
        .into_iter()
        .collect();

    assert_eq!(
        tree(&sample.root),
        before,
        "checking wrote to the workspace"
    );
    for known in databases::catalogue() {
        let finding = &findings[&known.sample];
        match (known.engine, known.sample.as_str()) {
            (Engine::Duckdb, _) => assert_eq!(finding, &Finding::DuckdbNotChecked),
            (Engine::Sqlite, "security.db") => assert!(
                matches!(finding, Finding::Refused { code: "store_database_schema_mismatch", detail }
                    if detail.contains("table security_ip_bans is missing")),
                "{finding:?}"
            ),
            (Engine::Sqlite, path) => {
                assert!(
                    matches!(finding, Finding::Matches { .. }),
                    "{path}: {finding:?}"
                );
            }
        }
    }
    assert_eq!(findings["notes.db"], Finding::Unknown);
    assert_eq!(findings["credentials.db"], Finding::Vault);
    assert_eq!(findings.len(), databases::catalogue().len() + 2);
}
