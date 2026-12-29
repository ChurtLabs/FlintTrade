//! Saved strategies: every version is kept, and an import's original too.

use flinttrade_store::strategies::{DB_NAME, Origin, StrategiesDb, StrategiesError};
use flinttrade_strategy::StrategyFile;
use flinttrade_strategy::file::CandleSize;

fn file() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join(DB_NAME);
    (dir, path)
}

fn strategy(name: &str, comment: &str) -> StrategyFile {
    let mut file = StrategyFile::new(name, CandleSize::Minutes(15));
    file.comment = Some(comment.to_owned());
    file
}

fn origin() -> Origin {
    Origin {
        platform: "pine".to_owned(),
        source: "//@version=6\r\nstrategy(\"Cross\")\n".to_owned(),
        report: serde_json::json!({"lines": [], "notes": ["one"], "is_strategy": true}),
    }
}

#[test]
fn every_version_is_kept_through_a_restart() {
    let (_dir, path) = file();
    let mut db = StrategiesDb::open(&path).expect("open");
    let first = strategy("Cross", "as imported");
    let second = strategy("Cross, faster", "edited");
    let id = db.create(&first, Some(&origin()), 10).expect("create");
    assert_eq!(db.save(id, 1, &second, 20).expect("save"), 2);
    drop(db);

    let db = StrategiesDb::open(&path).expect("open again");
    assert_eq!(db.load(id, None).expect("latest"), second);
    assert_eq!(db.load(id, Some(1)).expect("first"), first);
    assert_eq!(db.origin(id).expect("origin"), Some(origin()));
    let versions: Vec<_> = db
        .versions(id)
        .expect("versions")
        .iter()
        .map(|version| (version.number, version.saved_ms))
        .collect();
    assert_eq!(versions, [(2, 20), (1, 10)]);
    let list = db.list().expect("list");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "Cross, faster");
    assert_eq!(list[0].latest, 2);
    assert_eq!(list[0].platform.as_deref(), Some("pine"));
    assert_eq!((list[0].created_ms, list[0].updated_ms), (10, 20));
}

#[test]
fn saving_what_is_already_there_adds_no_version() {
    let (_dir, path) = file();
    let mut db = StrategiesDb::open(&path).expect("open");
    let id = db.create(&strategy("A", "x"), None, 1).expect("create");
    assert_eq!(db.save(id, 1, &strategy("A", "x"), 2).expect("save"), 1);
    assert_eq!(db.versions(id).expect("versions").len(), 1);
    assert_eq!(db.list().expect("list")[0].updated_ms, 1);
    assert_eq!(db.origin(id).expect("origin"), None);
}

#[test]
fn a_change_made_on_an_older_version_does_not_hide_a_newer_one() {
    let (_dir, path) = file();
    let mut db = StrategiesDb::open(&path).expect("open");
    let id = db.create(&strategy("A", "1"), None, 1).expect("create");
    db.save(id, 1, &strategy("A", "2"), 2).expect("save");
    // A second window still shows version 1.
    let refused = db.save(id, 1, &strategy("A", "other"), 3);
    assert!(matches!(
        refused,
        Err(StrategiesError::Changed { latest: 2 })
    ));
    assert_eq!(db.load(id, None).expect("latest"), strategy("A", "2"));
}

#[test]
fn a_removed_strategy_can_be_brought_back() {
    let (_dir, path) = file();
    let mut db = StrategiesDb::open(&path).expect("open");
    let one = db.create(&strategy("One", ""), None, 1).expect("create");
    let two = db.create(&strategy("Two", ""), None, 2).expect("create");
    db.remove(one, 3).expect("remove");
    let names = |list: Vec<flinttrade_store::strategies::Summary>| {
        list.into_iter().map(|row| row.name).collect::<Vec<_>>()
    };
    assert_eq!(names(db.list().expect("list")), ["Two"]);
    assert_eq!(names(db.removed().expect("removed")), ["One"]);
    assert!(matches!(db.load(one, None), Err(StrategiesError::NotFound)));
    assert!(matches!(
        db.save(one, 1, &strategy("One", "x"), 4),
        Err(StrategiesError::NotFound)
    ));
    db.restore(one).expect("restore");
    assert_eq!(db.load(one, None).expect("load"), strategy("One", ""));
    // The one changed last stands first.
    assert_eq!(names(db.list().expect("list")), ["Two", "One"]);
    db.remove(two, 5).expect("remove");
    assert!(matches!(db.remove(two, 6), Err(StrategiesError::NotFound)));
    assert!(matches!(db.restore(99), Err(StrategiesError::NotFound)));
}

#[test]
fn what_was_saved_can_not_be_changed_afterwards() {
    let (_dir, path) = file();
    let mut db = StrategiesDb::open(&path).expect("open");
    let id = db
        .create(&strategy("A", ""), Some(&origin()), 1)
        .expect("create");
    for statement in [
        "UPDATE strategy_versions SET file = '{}'",
        "DELETE FROM strategy_versions",
        "UPDATE strategy_origins SET source = ''",
        "DELETE FROM strategy_origins",
        "INSERT OR REPLACE INTO strategy_versions VALUES (1, 1, '{}', 9)",
    ] {
        assert!(
            db.connection().execute(statement, []).is_err(),
            "{statement}"
        );
    }
    assert_eq!(db.load(id, None).expect("load"), strategy("A", ""));
}

#[test]
fn a_strategy_with_a_mistake_is_not_saved() {
    let (_dir, path) = file();
    let mut db = StrategiesDb::open(&path).expect("open");
    let mut wrong = strategy("A", "");
    wrong.prices.candle = CandleSize::Minutes(0);
    assert!(matches!(
        db.create(&wrong, None, 1),
        Err(StrategiesError::Problems(problems)) if !problems.is_empty()
    ));
    assert!(db.list().expect("list").is_empty());
}

#[test]
fn an_original_that_is_too_large_is_refused_whole() {
    let (_dir, path) = file();
    let mut db = StrategiesDb::open(&path).expect("open");
    let large = Origin {
        source: "x".repeat(4 * 1024 * 1024 + 1),
        ..origin()
    };
    assert!(matches!(
        db.create(&strategy("A", ""), Some(&large), 1),
        Err(StrategiesError::TooLarge)
    ));
    assert!(db.list().expect("list").is_empty());
}

#[test]
fn a_newer_file_is_refused() {
    let (_dir, path) = file();
    let db = StrategiesDb::open(&path).expect("open");
    db.connection()
        .execute_batch("PRAGMA user_version = 2")
        .expect("pragma");
    drop(db);
    assert!(matches!(
        StrategiesDb::open(&path),
        Err(StrategiesError::Newer(2))
    ));
}
