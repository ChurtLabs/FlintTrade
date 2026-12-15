//! `flinttrade_store::scan_alerts`: alerts round-trip, switch on and off,
//! update and delete; runs record notification times in one transaction;
//! the cooldown's old times are dropped; and the file opens as the store
//! catalogue says it should.

use flinttrade_automation::scan_alert::{self, AlertSpec};
use flinttrade_store::databases;
use flinttrade_store::scan_alerts::{DB_NAME, ScanAlertDb, ScanAlertError, USER_VERSION};
use serde_json::json;

const MINUTE: i64 = 60_000;
const NOW: i64 = 1_797_744_600_000;

fn spec(name: &str) -> AlertSpec {
    scan_alert::validate(
        &json!({
            "name": name,
            "conditions": [
                {"indicator": "rsi", "operator": "below", "value": 30, "params": {"period": 14}},
                {"indicator": "volume_spike", "operator": "above", "value": 2.0},
            ],
            "universe": "custom",
            "symbols": ["RELIANCE", "TCS", "M&M"],
            "every_minutes": 15,
            "cooldown_minutes": 60,
        }),
        &["nifty50"],
    )
    .expect("valid")
    .spec
}

fn open() -> (tempfile::TempDir, ScanAlertDb) {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = ScanAlertDb::open(&dir.path().join("nested").join(DB_NAME)).expect("open");
    (dir, db)
}

#[test]
fn alerts_round_trip_and_start_off() {
    let (_dir, db) = open();
    let first = db.create(&spec("RSI dip"), false, NOW).expect("create");
    let second = db
        .create(&spec("Volume burst"), true, NOW + 1)
        .expect("create");
    assert!(second > first);

    let got = db.get(first).expect("get").expect("there");
    assert_eq!(got.spec, spec("RSI dip"));
    assert!(!got.enabled);
    assert_eq!(got.last_run_ms, None);
    assert_eq!((got.created_ms, got.updated_ms), (NOW, NOW));

    let all = db.list().expect("list");
    assert_eq!(
        all.iter().map(|a| a.id).collect::<Vec<_>>(),
        [first, second]
    );
    let on = db.enabled().expect("enabled");
    assert_eq!(on.iter().map(|a| a.id).collect::<Vec<_>>(), [second]);
    assert!(db.get(9999).expect("get").is_none());

    let shown = serde_json::to_value(&got).expect("json");
    assert_eq!(shown["id"], json!(first));
    assert_eq!(shown["name"], json!("RSI dip"));
    assert_eq!(shown["enabled"], json!(false));
    assert_eq!(shown["conditions"][0]["params"]["period"], json!(14));
}

#[test]
fn switching_updating_and_deleting() {
    let (_dir, mut db) = open();
    let id = db.create(&spec("RSI dip"), false, NOW).expect("create");
    assert!(db.set_enabled(id, true, NOW + MINUTE).expect("enable"));
    let got = db.get(id).expect("get").expect("there");
    assert!(got.enabled);
    assert_eq!(got.updated_ms, NOW + MINUTE);

    let mut changed = spec("RSI dip, tighter");
    changed.cooldown_minutes = 120;
    assert!(
        db.update(id, &changed, None, NOW + 2 * MINUTE)
            .expect("update")
    );
    let got = db.get(id).expect("get").expect("there");
    assert_eq!(got.spec, changed);
    assert!(got.enabled, "an update without enabled keeps the switch");
    assert!(
        db.update(id, &changed, Some(false), NOW + 3 * MINUTE)
            .expect("update")
    );
    assert!(!db.get(id).expect("get").expect("there").enabled);

    assert!(db.record_run(id, NOW, &["TCS".to_owned()]).expect("run"));
    assert!(db.delete(id).expect("delete"));
    assert!(!db.delete(id).expect("delete again"));
    assert!(db.get(id).expect("get").is_none());
    assert!(
        db.notified(id).expect("notified").is_empty(),
        "times go with the alert"
    );
    assert!(!db.set_enabled(id, true, NOW).expect("enable gone"));
    assert!(!db.update(id, &changed, None, NOW).expect("update gone"));
    assert!(
        !db.record_run(id, NOW, &["TCS".to_owned()])
            .expect("run gone")
    );

    // Ids are never reused.
    let next = db.create(&spec("Again"), false, NOW).expect("create");
    assert!(next > id);
}

#[test]
fn runs_record_times_and_drop_stale_ones() {
    let (_dir, mut db) = open();
    let id = db.create(&spec("RSI dip"), true, NOW).expect("create");
    let other = db.create(&spec("Other"), true, NOW).expect("create");
    let long_ago = NOW - 2 * 1440 * MINUTE;
    assert!(
        db.record_run(id, long_ago, &["INFY".to_owned()])
            .expect("run")
    );
    assert!(
        db.record_run(other, long_ago, &["INFY".to_owned()])
            .expect("run")
    );
    assert!(
        db.record_run(
            id,
            NOW - 30 * MINUTE,
            &["TCS".to_owned(), "RELIANCE".to_owned()]
        )
        .expect("run")
    );
    assert_eq!(
        db.get(id).expect("get").expect("there").last_run_ms,
        Some(NOW - 30 * MINUTE)
    );
    assert!(db.record_run(id, NOW, &["TCS".to_owned()]).expect("run"));
    assert_eq!(
        db.notified(id).expect("notified"),
        [
            ("RELIANCE".to_owned(), NOW - 30 * MINUTE),
            ("TCS".to_owned(), NOW)
        ]
    );
    // Another alert's times are its own.
    assert_eq!(
        db.notified(other).expect("notified"),
        [("INFY".to_owned(), long_ago)]
    );
    // A run with no new matches still records the run.
    assert!(db.record_run(id, NOW + MINUTE, &[]).expect("run"));
    assert_eq!(
        db.get(id).expect("get").expect("there").last_run_ms,
        Some(NOW + MINUTE)
    );
}

#[test]
fn a_foreign_definition_or_a_newer_file_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join(DB_NAME);
    let db = ScanAlertDb::open(&path).expect("open");
    db.connection()
        .execute(
            "INSERT INTO scan_alerts (definition, enabled, created_ms, updated_ms) VALUES ('{}', 1, 0, 0)",
            [],
        )
        .expect("insert");
    assert!(matches!(db.list(), Err(ScanAlertError::Definition { .. })));
    db.connection()
        .execute_batch("PRAGMA user_version = 2")
        .expect("bump");
    drop(db);
    assert!(matches!(
        ScanAlertDb::open(&path),
        Err(ScanAlertError::Newer(2))
    ));
}

#[test]
fn the_file_matches_the_store_catalogue() {
    let known = databases::identify(DB_NAME).expect("scan_alerts.db is in the catalogue");
    assert_eq!(known.user_version, Some(USER_VERSION));
    let (_dir, db) = open();
    let schema = databases::schema(db.connection()).expect("schema");
    assert_eq!(schema, known.schema);
}
