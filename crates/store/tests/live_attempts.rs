//! The record of Live orders with no clear answer.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::safety::lifecycle::{
    AttemptRecord as _, DispatchIntent, DispatchState, FieldValue, LifecycleLedger, OrderIntent,
};
use flinttrade_store::live_attempts::{DB_NAME, LiveAttemptsDb, LiveAttemptsError};
use time::macros::{date, time};

#[test]
fn an_attempt_comes_back_whole_and_the_next_one_gets_a_new_number() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("nested").join(DB_NAME);
    let now = IstDateTime::new(date!(2026 - 12 - 29), time!(10:30:00.123456));
    let intent = DispatchIntent {
        adapter_id: "upstox".to_owned(),
        account_id: "main".to_owned(),
        operation: "place_order".to_owned(),
        items: vec![OrderIntent {
            symbol: "NIFTY".to_owned(),
            price: Decimal::new(9_005, 2),
            ..OrderIntent::default()
        }],
        modify_requested: [("price".to_owned(), FieldValue::Number(Decimal::new(1, 1)))].into(),
        ..DispatchIntent::default()
    };
    let mut ledger = LifecycleLedger::new();
    let mut db = LiveAttemptsDb::open(&path).expect("open");
    for _ in 0..2 {
        let id = ledger
            .prepare_dispatch(intent.clone(), false, now)
            .expect("prepared");
        db.keep(ledger.attempt(&id).expect("there")).expect("kept");
        ledger.mark_invoked(&id, now).expect("invoked");
        db.keep(ledger.attempt(&id).expect("there")).expect("kept");
    }
    db.forget("attempt-000000000001").expect("forgotten");
    drop(db);

    let kept = LiveAttemptsDb::open(&path)
        .expect("open")
        .kept()
        .expect("read");
    let expected = ledger.attempt("attempt-000000000002").expect("there");
    assert_eq!(kept, std::slice::from_ref(expected));
    assert_eq!(kept[0].state, DispatchState::Invoked);

    let mut after = LifecycleLedger::of_kept(kept);
    assert_eq!(after.recover_after_restart(now), ["attempt-000000000002"]);
    assert_eq!(after.unresolved_outcomes().len(), 1);
    let next = after.prepare_dispatch(intent, false, now).expect("next");
    assert_eq!(next, "attempt-000000000003");
}

#[test]
fn a_kept_exit_is_there_until_it_is_forgotten() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join(DB_NAME);
    let db = LiveAttemptsDb::open(&path).expect("open");
    for (id, selector) in [
        ("b", "upstox:main"),
        ("a", "upstox:main"),
        ("c", "zerodha:main"),
    ] {
        db.add_kept_exit(id, selector, id).expect("added");
    }
    assert!(db.add_kept_exit("a", "upstox:main", "again").is_err());
    assert!(db.change_kept_exit("a", "changed").expect("changed"));
    drop(db);
    let db = LiveAttemptsDb::open(&path).expect("open again");
    assert_eq!(db.kept_exits().expect("read"), ["b", "changed", "c"]);
    db.forget_kept_exit("b").expect("forgotten");
    // One that was cancelled meanwhile does not come back.
    assert!(!db.change_kept_exit("b", "back").expect("asked"));
    db.forget_kept_exits("upstox:main").expect("forgotten");
    assert_eq!(db.kept_exits().expect("read"), ["c"]);
}

#[test]
fn what_does_not_read_is_an_error() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join(DB_NAME);
    let db = LiveAttemptsDb::open(&path).expect("open");
    assert!(db.kept().expect("empty").is_empty());
    db.connection()
        .execute("INSERT INTO live_attempts VALUES ('attempt-1', '{}')", [])
        .expect("written");
    assert!(matches!(db.kept(), Err(LiveAttemptsError::Unreadable)));
    db.connection()
        .execute_batch("PRAGMA user_version = 6")
        .expect("newer");
    drop(db);
    assert!(matches!(
        LiveAttemptsDb::open(&path),
        Err(LiveAttemptsError::Newer(6))
    ));
}

#[test]
fn an_account_sent_an_order_stays_listed_and_one_only_closed_is_not() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join(DB_NAME);
    let now = IstDateTime::new(date!(2026 - 12 - 29), time!(10:30));
    let mut ledger = LifecycleLedger::new();
    let mut db = LiveAttemptsDb::open(&path).expect("open");
    assert!(db.accounts().expect("none").is_empty());
    for (account, emergency) in [("second", false), ("main", false), ("closed", true)] {
        let intent = DispatchIntent {
            adapter_id: "upstox".to_owned(),
            account_id: account.to_owned(),
            operation: "place_order".to_owned(),
            ..DispatchIntent::default()
        };
        let id = ledger
            .prepare_dispatch(intent, emergency, now)
            .expect("prepared");
        db.keep(ledger.attempt(&id).expect("there")).expect("kept");
        db.forget(&id).expect("forgotten");
    }
    drop(db);
    let db = LiveAttemptsDb::open(&path).expect("open");
    assert!(db.kept().expect("read").is_empty());
    assert_eq!(
        db.accounts().expect("read"),
        ["upstox:main", "upstox:second"]
    );
}

#[test]
fn what_an_account_was_last_seen_to_hold_is_kept_until_it_is_removed() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join(DB_NAME);
    let db = LiveAttemptsDb::open(&path).expect("open");
    // A file from before this was kept gains the table.
    db.connection()
        .execute_batch("DROP TABLE live_seen; PRAGMA user_version = 1")
        .expect("as it was");
    drop(db);
    let db = LiveAttemptsDb::open(&path).expect("open");
    assert_eq!(db.seen("upstox:main").expect("read"), None);
    db.keep_seen("upstox:main", Some("one")).expect("kept");
    db.keep_seen("upstox:main", Some("two")).expect("kept");
    db.keep_seen("dhan:main", Some("other")).expect("kept");
    drop(db);
    let db = LiveAttemptsDb::open(&path).expect("open");
    let seen = db.seen("upstox:main").expect("read");
    assert_eq!(seen.as_deref(), Some("two"));
    db.keep_seen("upstox:main", None).expect("forgotten");
    assert_eq!(db.seen("upstox:main").expect("read"), None);
    assert!(db.seen("dhan:main").expect("read").is_some());
}

#[test]
fn what_was_asked_of_a_brokers_loss_exit_is_kept_by_account() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("live_attempts.sqlite");
    let db = LiveAttemptsDb::open(&path).expect("opens");
    assert_eq!(db.loss_exit("dhan:main").expect("reads"), None);
    db.keep_loss_exit("dhan:main", Some("one")).expect("kept");
    db.keep_loss_exit("dhan:main", Some("two")).expect("kept");
    drop(db);
    let db = LiveAttemptsDb::open(&path).expect("opens");
    let asked = db.loss_exit("dhan:main").expect("reads");
    assert_eq!(asked.as_deref(), Some("two"));
    assert_eq!(db.loss_exit("dhan:other").expect("reads"), None);
    db.keep_loss_exit("dhan:main", None).expect("forgotten");
    assert_eq!(db.loss_exit("dhan:main").expect("reads"), None);
}

#[test]
fn an_audit_record_waits_until_the_log_has_it() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join(DB_NAME);
    let db = LiveAttemptsDb::open(&path).expect("open");
    // A file from before this was kept gains the table.
    db.connection()
        .execute_batch("DROP TABLE live_audit; PRAGMA user_version = 4")
        .expect("as it was");
    drop(db);
    let db = LiveAttemptsDb::open(&path).expect("open");
    let first = db.keep_audit_record("one").expect("kept");
    let second = db.keep_audit_record("two").expect("kept");
    db.change_audit_record(second, "two, answered")
        .expect("changed");
    drop(db);
    let db = LiveAttemptsDb::open(&path).expect("open");
    let read = |db: &LiveAttemptsDb| db.audit_records().expect("read");
    assert_eq!(
        read(&db),
        [
            (first, "one".to_owned()),
            (second, "two, answered".to_owned())
        ]
    );
    db.forget_audit_record(first).expect("forgotten");
    db.forget_audit_record(second).expect("forgotten");
    assert!(read(&db).is_empty());
    // A number is never given twice: one record is not taken for another.
    assert!(db.keep_audit_record("three").expect("kept") > second);
}
