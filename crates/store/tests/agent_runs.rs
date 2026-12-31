//! `flinttrade_store::agent_runs`: runs and their record round-trip, only
//! one is at work, an interrupted one does not go on, and the file is the
//! one the Python engine made.

use flinttrade_core::ist::IstDateTime;
use flinttrade_store::agent_runs::{AgentRunsDb, DB_NAME};
use flinttrade_store::databases;
use serde_json::json;
use time::macros::{date, time};

fn at(minute: u8) -> IstDateTime {
    IstDateTime::new(
        date!(2026 - 12 - 31),
        time!(10:00) + time::Duration::minutes(i64::from(minute)),
    )
}

fn open() -> (tempfile::TempDir, AgentRunsDb) {
    let dir = tempfile::tempdir().expect("dir");
    let db = AgentRunsDb::open(&dir.path().join(DB_NAME)).expect("open");
    (dir, db)
}

#[test]
fn a_run_and_its_record_come_back() {
    let (_dir, db) = open();
    let plan = json!({"symbols": ["ITC"]});
    db.begin("a", &plan, &json!({}), at(0)).expect("begin");
    db.record("a", "run_started", &json!({"mode": "practice"}), at(0))
        .expect("record");
    db.record("a", "cycle_finished", &json!({"cycle": 1}), at(1))
        .expect("record");
    db.save("a", ("failed", "Why."), &json!({"cycle_count": 1}), at(2))
        .expect("save");
    db.begin("b", &plan, &json!({}), at(3)).expect("begin");

    let runs = db.runs(10).expect("runs");
    let ids: Vec<_> = runs.iter().map(|run| run.run_id.as_str()).collect();
    assert_eq!(ids, ["b", "a"], "the newest first");
    let first = db.run("a").expect("run").expect("there");
    assert_eq!(
        (first.status.as_str(), first.error.as_str()),
        ("failed", "Why.")
    );
    assert_eq!(first.config, plan);
    assert_eq!(first.snapshot["cycle_count"], 1);
    assert_eq!(first.created_at, "2026-12-31T04:30:00Z");

    let events = db.events("a", 0, 10).expect("events");
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].kind, "cycle_finished");
    let after = db.events("a", events[0].seq, 10).expect("events");
    assert_eq!(after, events[1..]);
    assert_eq!(db.events("a", 0, 1).expect("events"), events[..1]);
    assert!(db.events("b", 0, 10).expect("events").is_empty());
    assert_eq!(db.run("c").expect("run"), None);
}

#[test]
fn only_one_run_is_at_work_and_an_interrupted_one_ends() {
    let (_dir, db) = open();
    db.begin("a", &json!({}), &json!({}), at(0)).expect("begin");
    assert!(db.begin("b", &json!({}), &json!({}), at(1)).is_err());
    assert_eq!(
        db.end_interrupted("It was cut off.", at(2)).expect("end"),
        1
    );
    assert_eq!(db.end_interrupted("Again.", at(3)).expect("end"), 0);
    let run = db.run("a").expect("run").expect("there");
    assert_eq!(
        (run.status.as_str(), run.error.as_str()),
        ("failed", "It was cut off.")
    );
    db.begin("b", &json!({}), &json!({}), at(4)).expect("begin");
}

#[test]
fn the_file_matches_the_store_catalogue() {
    let known = databases::identify(DB_NAME).expect("it is in the catalogue");
    let (dir, db) = open();
    drop(db);
    let connection = rusqlite::Connection::open(dir.path().join(DB_NAME)).expect("open");
    let schema = databases::schema(&connection).expect("schema");
    assert_eq!(schema, known.schema);
}
