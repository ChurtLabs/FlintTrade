//! Every DuckDB file in a workspace recorded from today's Python stores opens
//! with its owner's checks, reads back whole and rebuilds into a file that
//! holds exactly the same schema, sequences and rows; the market data's
//! Parquet export and import round-trip as the Python pipeline's do.
//!
//! The sample workspace and its row counts are recorded by
//! `scripts/record_store_fixtures/workspace.py`.

use std::collections::BTreeMap;
use std::fs;

use duckdb::types::Value;
use flinttrade_store::databases::{self, DuckdbSchema, Engine};
use flinttrade_store::duck::{self, OHLCV_TABLES};
use flinttrade_store::{DatabaseError, DuckDatabase, DuckdbRow, ParquetFilter, WorkspaceLease};

mod common;
use common::{recorded_counts, sample, tree};

const FLINT: &str = "data/flint.duckdb";

fn duckdb_files() -> Vec<&'static databases::KnownDatabase> {
    databases::catalogue()
        .iter()
        .filter(|known| known.engine == Engine::Duckdb)
        .collect()
}

/// Everything a DuckDB file holds: its schema, each sequence's next value
/// and every row.
#[derive(Debug, PartialEq)]
struct Dump {
    schema: DuckdbSchema,
    rows: BTreeMap<String, Vec<DuckdbRow>>,
}

fn dump(database: &DuckDatabase) -> Dump {
    Dump {
        schema: duck::schema(database.connection()).expect("schema"),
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

fn open(lease: &WorkspaceLease, relative: &str) -> DuckDatabase {
    DuckDatabase::open(lease, relative).unwrap_or_else(|error| panic!("{relative}: {error}"))
}

#[test]
fn every_duckdb_file_opens_with_its_owners_checks_and_reads_back_whole() {
    let sample = sample();
    let counts = recorded_counts();
    let files = duckdb_files();
    assert_eq!(files.len(), 14, "{} DuckDB files", files.len());
    for known in files {
        let database = open(&sample.lease, &known.sample);
        let read: BTreeMap<String, usize> = dump(&database)
            .rows
            .into_iter()
            .map(|(table, rows)| (table, rows.len()))
            .collect();
        assert_eq!(&read, &counts[&known.sample], "{}", known.sample);
    }
}

#[test]
fn every_duckdb_file_rebuilds_into_the_same_file() {
    let sample = sample();
    let out = tempfile::tempdir().expect("tempdir");
    for known in duckdb_files() {
        let database = open(&sample.lease, &known.sample);
        let target = out.path().join(known.sample.replace('/', "_"));
        database.rebuild_into(&target).expect("rebuild");
        let held = dump(&database);
        drop(database);

        // Put the copy where the original was, so it opens with every check.
        fs::rename(&target, sample.root.join(&known.sample)).expect("replace");
        let rebuilt = open(&sample.lease, &known.sample);
        assert_eq!(dump(&rebuilt), held, "{}", known.sample);
    }
}

#[test]
fn a_rebuilt_sequence_carries_on_where_the_original_stopped() {
    let sample = sample();
    let database = open(&sample.lease, "qty_freeze.duckdb");
    let next = |database: &DuckDatabase| -> i64 {
        database
            .connection()
            .query_row("SELECT nextval('blocked_orders_id_seq')", [], |row| {
                row.get(0)
            })
            .expect("nextval")
    };
    let used = next(&database);
    let out = tempfile::tempdir().expect("tempdir");
    let target = out.path().join("qty_freeze.duckdb");
    database.rebuild_into(&target).expect("rebuild");
    assert_eq!(next(&database), used + 1);
    drop(database);
    fs::rename(&target, sample.root.join("qty_freeze.duckdb")).expect("replace");
    assert_eq!(next(&open(&sample.lease, "qty_freeze.duckdb")), used + 1);
}

#[test]
fn a_rebuild_needs_a_new_target_and_a_writable_source() {
    let sample = sample();
    let out = tempfile::tempdir().expect("tempdir");
    let taken = out.path().join("taken.duckdb");
    fs::write(&taken, b"keep").expect("write");
    let database = open(&sample.lease, "shortcuts.duckdb");
    assert!(matches!(
        database.rebuild_into(&taken),
        Err(DatabaseError::Exists(_))
    ));
    assert_eq!(fs::read(&taken).expect("read"), b"keep");
    drop(database);
    let read_only =
        DuckDatabase::open_read_only(&sample.lease, "shortcuts.duckdb").expect("read-only");
    let error = read_only
        .rebuild_into(&out.path().join("new.duckdb"))
        .expect_err("read-only");
    assert_eq!(error.code(), "store_database_read_only");
    assert!(!out.path().join("new.duckdb").exists());
}

#[test]
fn rows_written_through_the_store_read_back() {
    let sample = sample();
    let database = open(&sample.lease, "shortcuts.duckdb");
    let table = database.tables().expect("tables").remove(0);
    let before = database.rows(&table).expect("rows");
    // A copy of an existing row with every text column changed, so any key
    // stays unique.
    let mut row = before.first().expect("a sample row").clone();
    for (_, value) in &mut row.cells {
        if let Value::Text(text) = value {
            text.push_str("-written");
        }
    }
    database.insert(&table, &row).expect("insert");
    let after = database.rows(&table).expect("rows");
    assert_eq!(after.len(), before.len() + 1);
    assert!(after.contains(&row));
    drop(database);
    assert!(
        open(&sample.lease, "shortcuts.duckdb")
            .rows(&table)
            .expect("rows")
            .contains(&row)
    );
}

#[test]
fn a_changed_or_unknown_file_is_refused_and_left_unchanged() {
    let sample = sample();
    duckdb::Connection::open(sample.root.join("error_log.duckdb"))
        .expect("open")
        .execute_batch("CREATE TABLE extra (a INTEGER)")
        .expect("add a table");
    let before = fs::read(sample.root.join("error_log.duckdb")).expect("read");
    let error = DuckDatabase::open(&sample.lease, "error_log.duckdb").expect_err("refused");
    assert_eq!(error.code(), "store_database_schema_mismatch");
    assert!(
        error.to_string().contains("table extra is not expected"),
        "{error}"
    );
    assert_eq!(
        fs::read(sample.root.join("error_log.duckdb")).expect("read"),
        before
    );

    let cases = [
        ("nowhere.duckdb", "store_database_unknown"),
        ("activity.db", "store_database_not_duckdb"),
    ];
    for (relative, code) in cases {
        let error = DuckDatabase::open(&sample.lease, relative).expect_err(relative);
        assert_eq!(error.code(), code, "{relative}");
    }
    fs::remove_file(sample.root.join("traffic_log.duckdb")).expect("remove");
    let error = DuckDatabase::open(&sample.lease, "traffic_log.duckdb").expect_err("missing");
    assert_eq!(error.code(), "store_database_missing");
}

#[test]
fn opening_read_only_changes_nothing_even_with_a_write_ahead_log() {
    let sample = sample();
    // Leave a write-ahead log the way a running backend does.
    // Windows copies no file a writer still has open, so it ends first.
    let writer = duckdb::Connection::open(sample.root.join("action_center.duckdb")).expect("open");
    writer
        .execute_batch(
            "SET checkpoint_threshold = '1TB'; \
             PRAGMA disable_checkpoint_on_shutdown; \
             UPDATE approval_requests SET reason = reason || ' (seen)';",
        )
        .expect("write without a checkpoint");
    drop(writer);
    let copy = tempfile::tempdir().expect("tempdir");
    let root = copy.path().join("workspace");
    drop(sample.lease);
    common::copy_tree(&sample.root, &root);
    let lease =
        WorkspaceLease::acquire(&flinttrade_store::Workspace::at(&root).expect("workspace"))
            .expect("lease");
    let before = tree(&root);
    assert!(root.join("action_center.duckdb.wal").is_file());
    let database = DuckDatabase::open_read_only(&lease, "action_center.duckdb").expect("read-only");
    let seen = database.rows("approval_requests").expect("rows");
    assert!(
        seen.iter()
            .all(|row| row.cells.iter().any(|(name, value)| name == "reason"
                && matches!(value, Value::Text(text) if text.ends_with(" (seen)"))))
    );
    drop(database);
    assert_eq!(tree(&root), before, "a read-only open wrote");
}

#[test]
fn the_ohlcv_tables_export_to_parquet_and_import_back() {
    let sample = sample();
    let database = open(&sample.lease, FLINT);
    let out = tempfile::tempdir().expect("tempdir");
    for table in OHLCV_TABLES {
        let rows = database.rows(table).expect("rows");
        let parquet = out.path().join("export").join(format!("{table}.parquet"));
        let written = database
            .export_parquet(table, &parquet, ParquetFilter::default())
            .expect("export");
        assert_eq!(written, rows.len() as u64, "{table}");

        // Importing the export doubles every row and changes nothing else.
        let imported = database.import_parquet(table, &parquet).expect("import");
        assert_eq!(imported, rows.len() as u64, "{table}");
        let doubled = database.rows(table).expect("rows");
        let mut expected: Vec<DuckdbRow> = rows.iter().chain(&rows).cloned().collect();
        expected.sort_by_key(|row| format!("{row:?}"));
        let mut got = doubled;
        got.sort_by_key(|row| format!("{row:?}"));
        assert_eq!(got, expected, "{table}");
    }
}

#[test]
fn an_export_takes_one_symbol_or_exchange_in_time_order() {
    let sample = sample();
    let database = open(&sample.lease, FLINT);
    let table = "ohlcv_5m";
    let symbol: String = database
        .connection()
        .query_row(&format!("SELECT min(symbol) FROM {table}"), [], |row| {
            row.get(0)
        })
        .expect("a symbol");
    let out = tempfile::tempdir().expect("tempdir");
    let parquet = out.path().join("one.parquet");
    let written = database
        .export_parquet(
            table,
            &parquet,
            ParquetFilter {
                symbol: Some(&symbol),
                exchange: None,
            },
        )
        .expect("export");
    let expected: i64 = database
        .connection()
        .query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE symbol = ?"),
            [&symbol],
            |row| row.get(0),
        )
        .expect("count");
    assert_eq!(written, u64::try_from(expected).expect("count"));
    let mut statement = database
        .connection()
        .prepare(&format!(
            "SELECT * FROM read_parquet('{}')",
            parquet.to_str().expect("utf-8")
        ))
        .expect("read the export");
    let mut rows = statement.query([]).expect("query");
    let columns = rows
        .as_ref()
        .map(|statement| statement.column_names())
        .expect("columns");
    assert_eq!(
        columns,
        [
            "timestamp",
            "symbol",
            "exchange",
            "open",
            "high",
            "low",
            "close",
            "volume",
            "oi"
        ]
    );
    let mut times = Vec::new();
    while let Some(row) = rows.next().expect("row") {
        times.push(row.get::<_, Value>(0).expect("timestamp"));
    }
    assert_eq!(times.len() as u64, written);
    assert!(
        times.windows(2).all(|pair| match (&pair[0], &pair[1]) {
            (Value::Timestamp(_, a), Value::Timestamp(_, b)) => a <= b,
            other => panic!("{other:?}"),
        }),
        "{times:?}"
    );
    let none = database
        .export_parquet(
            table,
            &out.path().join("none.parquet"),
            ParquetFilter {
                symbol: Some(&symbol),
                exchange: Some("NOWHERE"),
            },
        )
        .expect("export");
    assert_eq!(none, 0);
}

#[test]
fn parquet_refuses_other_tables_and_quoted_paths() {
    let sample = sample();
    let database = open(&sample.lease, FLINT);
    let out = tempfile::tempdir().expect("tempdir");
    let refused = [
        database.export_parquet(
            "trades",
            &out.path().join("t.parquet"),
            ParquetFilter::default(),
        ),
        database.export_parquet(
            "ohlcv_1d",
            &out.path().join("it's.parquet"),
            ParquetFilter::default(),
        ),
        database.import_parquet("trades", &out.path().join("t.parquet")),
    ];
    for result in refused {
        assert_eq!(result.expect_err("refused").code(), "store_parquet_refused");
    }
    assert_eq!(fs::read_dir(out.path()).expect("read_dir").count(), 0);
}
