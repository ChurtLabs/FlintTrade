//! `flinttrade_store::notices`: notices round-trip newest first, are marked
//! read one at a time or by category, are dismissed and cleared, keep only
//! the newest [`MAX_NOTICES`], are found by search, survive a reopen, and
//! the file refuses a newer schema.

use flinttrade_store::notices::{
    Category, DB_NAME, MAX_NOTICES, NewNotice, NoticeDb, NoticeError, USER_VERSION,
};

const NOW: i64 = 1_797_744_600_000;

fn notice(at: i64, category: Category, title: &str, body: &str) -> NewNotice {
    NewNotice {
        at_ms: NOW + at,
        category,
        account: "Practice".to_owned(),
        title: title.to_owned(),
        body: body.to_owned(),
        link: None,
    }
}

fn open() -> (tempfile::TempDir, NoticeDb) {
    let dir = tempfile::tempdir().expect("temp dir");
    let db = NoticeDb::open(&dir.path().join("nested").join(DB_NAME)).expect("open");
    (dir, db)
}

fn titles(notices: &[flinttrade_store::notices::Notice]) -> Vec<&str> {
    notices.iter().map(|n| n.title.as_str()).collect()
}

#[test]
fn notices_round_trip_newest_first_and_unread() {
    let (_dir, mut db) = open();
    let filled = db
        .add(&NewNotice {
            link: Some("widget:orders".to_owned()),
            ..notice(0, Category::Orders, "Order not placed", "BUY 2 lots")
        })
        .expect("add");
    let halted = db
        .add(&notice(
            1,
            Category::Safety,
            "Safety",
            "Kill switch on. Exits still go through.",
        ))
        .expect("add");
    assert!(halted.id > filled.id);
    assert!(!filled.read && !halted.read);

    let got = db.get(filled.id).expect("get").expect("there");
    assert_eq!(got, filled);
    assert_eq!(got.link.as_deref(), Some("widget:orders"));
    assert_eq!(got.account, "Practice");
    assert_eq!(got.at_ms, NOW);
    assert!(db.get(halted.id + 10).expect("get").is_none());

    let all = db.list(None, 10).expect("list");
    assert_eq!(titles(&all), ["Safety", "Order not placed"]);
    assert_eq!(
        titles(&db.list(Some(Category::Orders), 10).expect("list")),
        ["Order not placed"]
    );
    assert!(db.list(Some(Category::Ai), 10).expect("list").is_empty());
    assert_eq!(db.list(None, 1).expect("list").len(), 1);
    assert_eq!(db.count(None).expect("count"), 2);
    assert_eq!(db.unread(None).expect("unread"), 2);
    assert_eq!(db.unread(Some(Category::Safety)).expect("unread"), 1);
}

#[test]
fn notices_are_read_dismissed_and_cleared() {
    let (_dir, mut db) = open();
    let a = db.add(&notice(0, Category::Orders, "a", "")).expect("add");
    let b = db.add(&notice(1, Category::Safety, "b", "")).expect("add");
    let c = db.add(&notice(2, Category::System, "c", "")).expect("add");
    let d = db.add(&notice(3, Category::System, "d", "")).expect("add");

    assert!(db.mark_read(a.id).expect("read"));
    assert!(db.mark_read(a.id).expect("read again"));
    assert!(!db.mark_read(d.id + 1).expect("no such"));
    assert!(db.get(a.id).expect("get").expect("there").read);
    assert_eq!(db.unread(None).expect("unread"), 3);

    // By category, then the rest.
    assert_eq!(db.mark_all_read(Some(Category::System)).expect("read"), 2);
    assert_eq!(db.unread(None).expect("unread"), 1);
    assert_eq!(db.mark_all_read(None).expect("read"), 1);
    assert_eq!(db.unread(None).expect("unread"), 0);

    // Dismissing deletes one; a second time finds nothing.
    assert!(db.dismiss(b.id).expect("dismiss"));
    assert!(!db.dismiss(b.id).expect("dismiss again"));
    assert_eq!(titles(&db.list(None, 10).expect("list")), ["d", "c", "a"]);

    // Clearing a category leaves the others.
    assert_eq!(db.clear(Some(Category::System)).expect("clear"), 2);
    assert_eq!(titles(&db.list(None, 10).expect("list")), ["a"]);
    assert_eq!(db.clear(None).expect("clear"), 1);
    assert_eq!(db.count(None).expect("count"), 0);
    // Ids are never reused.
    let e = db.add(&notice(4, Category::Ai, "e", "")).expect("add");
    assert!(e.id > d.id);
    assert_ne!(c.id, e.id);
}

#[test]
fn the_history_keeps_the_newest_notices() {
    let mut db = NoticeDb::open_in_memory().expect("open");
    let extra = 7;
    for i in 0..(MAX_NOTICES + extra) {
        let at = i64::try_from(i).expect("small");
        db.add(&notice(at, Category::Orders, &format!("n{i}"), ""))
            .expect("add");
    }
    assert_eq!(db.count(None).expect("count"), MAX_NOTICES);
    let newest = db.list(None, 1).expect("list");
    assert_eq!(newest[0].title, format!("n{}", MAX_NOTICES + extra - 1));
    let oldest = db.list(None, MAX_NOTICES).expect("list");
    assert_eq!(
        oldest.last().expect("oldest").title,
        format!("n{extra}"),
        "the first {extra} were dropped"
    );
}

#[test]
fn search_finds_title_text_and_account_in_either_case() {
    let mut db = NoticeDb::open_in_memory().expect("open");
    db.add(&notice(
        0,
        Category::Orders,
        "Order not placed",
        "BUY 2 lots NIFTY 24,000 CE",
    ))
    .expect("add");
    db.add(&notice(
        1,
        Category::Safety,
        "Safety",
        "MTM breaker tripped: 100% of the limit",
    ))
    .expect("add");
    db.add(&notice(
        2,
        Category::System,
        "Scan alert",
        "RSI strong_now matched",
    ))
    .expect("add");

    assert_eq!(
        titles(&db.search("nifty", None, 10).expect("search")),
        ["Order not placed"]
    );
    assert_eq!(
        titles(&db.search("  BREAKER ", None, 10).expect("search")),
        ["Safety"]
    );
    // The account is searched too.
    assert_eq!(db.search("practice", None, 10).expect("search").len(), 3);
    // % and _ match themselves, not anything.
    assert_eq!(
        titles(&db.search("100%", None, 10).expect("search")),
        ["Safety"]
    );
    assert!(db.search("1%0", None, 10).expect("search").is_empty());
    assert_eq!(
        titles(&db.search("g_n", None, 10).expect("search")),
        ["Scan alert"]
    );
    assert!(db.search("x_y", None, 10).expect("search").is_empty());
    // By category, with a limit, and a blank query matching all.
    assert!(
        db.search("nifty", Some(Category::Safety), 10)
            .expect("search")
            .is_empty()
    );
    assert_eq!(db.search("", None, 2).expect("search").len(), 2);
    assert_eq!(
        titles(&db.search(" ", Some(Category::System), 10).expect("search")),
        ["Scan alert"]
    );
}

#[test]
fn the_history_survives_a_reopen_and_refuses_a_newer_schema() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join(DB_NAME);
    {
        let mut db = NoticeDb::open(&path).expect("open");
        let n = db
            .add(&notice(0, Category::Safety, "Safety", "Kill switch on."))
            .expect("add");
        db.mark_read(n.id).expect("read");
        let version: i64 = db
            .connection()
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("version");
        assert_eq!(version, USER_VERSION);
    }
    let db = NoticeDb::open(&path).expect("reopen");
    let kept = db.list(None, 10).expect("list");
    assert_eq!(kept.len(), 1);
    assert!(kept[0].read);
    assert_eq!(kept[0].category, Category::Safety);
    drop(db);

    // A category this store does not know is refused, not dropped.
    {
        let db = NoticeDb::open(&path).expect("reopen");
        db.connection()
            .execute_batch(
                "PRAGMA ignore_check_constraints = ON;
                 INSERT INTO notices (at_ms, category, account, title, body) \
                 VALUES (1, 'weather', 'Practice', 't', 'b');",
            )
            .expect("insert");
        assert!(matches!(
            db.list(None, 10),
            Err(NoticeError::Category { .. })
        ));
        db.connection()
            .execute_batch("DELETE FROM notices WHERE category = 'weather'")
            .expect("delete");
        db.connection()
            .execute_batch("PRAGMA user_version = 2")
            .expect("version");
    }
    assert!(matches!(NoticeDb::open(&path), Err(NoticeError::Newer(2))));
}
