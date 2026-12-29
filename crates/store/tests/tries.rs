//! The record of tries: it only grows, and it survives a restart.

use flinttrade_core::tries::{RecordError, TryHistory, TryRecord};
use flinttrade_store::tries::{DB_NAME, TriesDb};
use time::macros::date;

fn file() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join(DB_NAME);
    (dir, path)
}

#[test]
fn every_version_counts_once_through_a_restart() {
    let (_dir, path) = file();
    let mut db = TriesDb::open(&path).expect("open");
    assert_eq!(db.at(1).record("orb", &["a", "b"]), Ok(2));
    assert_eq!(db.at(2).record("orb", &["b", "c"]), Ok(3));
    assert_eq!(db.at(3).record("trend", &["a"]), Ok(1));
    drop(db);
    let mut db = TriesDb::open(&path).expect("open again");
    assert_eq!(db.at(4).record("orb", &["d"]), Ok(4));
    let rows: i64 = db
        .connection()
        .query_row("SELECT count(*) FROM tries", [], |row| row.get(0))
        .expect("count");
    assert_eq!(rows, 6, "every run is kept, repeats too");
}

#[test]
fn the_sealed_period_opens_once_even_after_a_restart() {
    let (_dir, path) = file();
    let from = date!(2026 - 01 - 01);
    let mut db = TriesDb::open(&path).expect("open");
    assert_eq!(db.at(1).open_sealed("orb", "a", from), Ok(()));
    drop(db);
    let mut db = TriesDb::open(&path).expect("open again");
    let later = date!(2026 - 06 - 01);
    assert_eq!(
        db.at(2).open_sealed("orb", "b", later),
        Err(RecordError::AlreadyOpened)
    );
    assert_eq!(db.at(2).open_sealed("trend", "a", from), Ok(()));
}

#[test]
fn nothing_can_be_changed_or_removed() {
    let (_dir, path) = file();
    let mut db = TriesDb::open(&path).expect("open");
    db.at(1).record("orb", &["a"]).expect("record");
    db.at(1)
        .open_sealed("orb", "a", date!(2026 - 01 - 01))
        .expect("open");
    for statement in [
        "DELETE FROM tries",
        "UPDATE tries SET version = 'x'",
        "DELETE FROM sealed_openings",
        "UPDATE sealed_openings SET playbook = 'x'",
        "INSERT OR REPLACE INTO sealed_openings VALUES ('orb', 'b', '2026-06-01', 2)",
    ] {
        assert!(
            db.connection().execute(statement, []).is_err(),
            "{statement}"
        );
    }
}

#[test]
fn a_newer_file_is_refused() {
    let (_dir, path) = file();
    let db = TriesDb::open(&path).expect("open");
    db.connection()
        .execute_batch("PRAGMA user_version = 2")
        .expect("pragma");
    drop(db);
    assert!(TriesDb::open(&path).is_err());
}

#[test]
fn the_first_try_of_each_version_keeps_its_time() {
    let (_dir, path) = file();
    let mut db = TriesDb::open(&path).expect("open");
    db.at(10).record("orb", &["b", "a"]).expect("record");
    db.at(20).record("orb", &["a", "c"]).expect("record");
    db.at(30).record("trend", &["z"]).expect("record");
    let first = |name: &str, ms| (name.to_owned(), ms);
    assert_eq!(
        db.at(40).first_tries("orb"),
        Ok(vec![first("b", 10), first("a", 10), first("c", 20)])
    );
    assert_eq!(db.at(40).first_tries("none"), Ok(Vec::new()));
}
