//! Replays the download watchlist's recorded operations
//! (`crates/core/tests/vectors/historical/store.json`, kind `watchlist_ops`)
//! against `flinttrade_store::watchlist`. Arguments only the Python binding
//! sees (a symbol that is not text, text with an unpaired surrogate) are
//! replayed by the Python test instead.

use std::path::PathBuf;

use flinttrade_store::watchlist::{WatchlistDb, WatchlistRow};
use rusqlite::types::Value as Sql;
use serde_json::{Value, json};

fn cases() -> Vec<Value> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../core/tests/vectors/historical/store.json");
    let all: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(path).expect("vectors")).expect("json");
    all.into_iter()
        .filter(|c| c["kind"] == "watchlist_ops")
        .collect()
}

fn sql(value: &Value) -> Sql {
    match value {
        Value::Null => Sql::Null,
        Value::Bool(b) => Sql::Integer(i64::from(*b)),
        Value::Number(n) => n
            .as_i64()
            .map_or_else(|| Sql::Real(n.as_f64().expect("number")), Sql::Integer),
        Value::String(s) => Sql::Text(s.clone()),
        other => panic!("not a SQLite value: {other}"),
    }
}

fn json_of(value: &Sql) -> Value {
    match value {
        Sql::Null => Value::Null,
        Sql::Integer(i) => json!(i),
        Sql::Real(f) => json!(f),
        Sql::Text(t) => json!(t),
        Sql::Blob(b) => json!(b),
    }
}

fn truth(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn rows(rows: &[WatchlistRow]) -> Value {
    rows.iter()
        .map(|r| {
            json!({
                "symbol": json_of(&r.symbol),
                "exchange": json_of(&r.exchange),
                "interval": json_of(&r.interval),
                "enabled": r.enabled,
            })
        })
        .collect()
}

#[test]
fn watchlist_operations_match_python() {
    let scratch = tempfile::tempdir().expect("tempdir");
    let mut replayed = 0;
    for (i, case) in cases().iter().enumerate() {
        let note = case["note"].as_str().unwrap_or_default();
        let path = scratch
            .path()
            .join(format!("watchlist-{i}"))
            .join("nested")
            .join("watchlist.db");
        let mut db = WatchlistDb::open(&path).expect("open");
        let ops = case["input"].as_array().expect("ops");
        let answers = case["python"].as_array().expect("answers");
        for (op, want) in ops.iter().zip(answers) {
            let op = op.as_array().expect("op");
            let name = op[0].as_str().expect("name");
            let texts = op[1..]
                .iter()
                .take(2)
                .map(Value::as_str)
                .collect::<Option<Vec<_>>>()
                .filter(|_| op.iter().all(|v| !v.is_object()));
            match name {
                "list" => assert_eq!(rows(&db.list().expect("list")), *want, "{note}"),
                "enabled" => {
                    assert_eq!(rows(&db.enabled().expect("enabled")), *want, "{note}");
                }
                "reopen" => {
                    drop(db);
                    db = WatchlistDb::open(&path).expect("reopen");
                }
                "raw" => {
                    let values: Vec<Sql> = op[1..].iter().map(sql).collect();
                    db.connection()
                        .execute(
                            "INSERT OR REPLACE INTO watchlist VALUES (?, ?, ?, ?)",
                            rusqlite::params_from_iter(values),
                        )
                        .expect("raw");
                }
                _ if texts.is_none() => continue,
                "add" => {
                    let texts = texts.expect("texts");
                    let interval = op.get(3).map_or(Sql::Text("1d".into()), sql);
                    match db.add(texts[0], texts[1], &interval) {
                        Ok(()) => assert!(want.get("raises").is_none(), "{note}"),
                        Err(error) => {
                            assert_eq!(want["raises"], "IntegrityError", "{note}");
                            assert_eq!(error.to_string(), want["message"], "{note}");
                        }
                    }
                }
                "remove" => {
                    let texts = texts.expect("texts");
                    db.remove(texts[0], texts[1]).expect("remove");
                }
                "toggle" => {
                    let texts = texts.expect("texts");
                    db.toggle(texts[0], texts[1], truth(&op[3]))
                        .expect("toggle");
                }
                other => panic!("unknown op {other}"),
            }
            replayed += 1;
        }
    }
    assert!(replayed > 60, "replayed {replayed}");
}

#[test]
fn a_duckdb_file_is_moved_aside() {
    let scratch = tempfile::tempdir().expect("tempdir");
    let path = scratch.path().join("watchlist.db");
    let mut header = vec![0_u8; 8];
    header.extend_from_slice(b"DUCK");
    header.resize(4096, 0);
    std::fs::write(&path, header).expect("write");
    let db = WatchlistDb::open(&path).expect("open");
    db.add("SBIN", "NSE", &Sql::Text("1d".into())).expect("add");
    assert!(scratch.path().join("watchlist.db.pre-sqlite.bak").is_file());
    assert_eq!(db.list().expect("list").len(), 1);
}

#[test]
fn a_damaged_database_is_not_thrown_away() {
    let scratch = tempfile::tempdir().expect("tempdir");
    let path = scratch.path().join("watchlist.db");
    std::fs::write(&path, vec![7_u8; 4096]).expect("write");
    assert!(WatchlistDb::open(&path).is_err());
    assert!(path.is_file());
}
