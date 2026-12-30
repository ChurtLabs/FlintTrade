//! Snapshots round-trip a workspace: take, change everything, restore, and
//! the workspace reads exactly as it did.

use std::fs;
use std::path::Path;

use flinttrade_store::sqlite::{self, OpenOptions};
use flinttrade_store::{
    LeaseError, Snapshot, SnapshotError, SnapshotKind, Workspace, WorkspaceLease,
};
use rusqlite::Connection;

fn rows(path: &Path) -> Vec<(i64, String)> {
    let db = Connection::open(path).expect("open");
    let mut statement = db
        .prepare("SELECT id, note FROM orders ORDER BY id")
        .expect("prepare");
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("query")
        .map(Result::unwrap)
        .collect()
}

/// A small workspace: a WAL database with writes still in its log, a nested
/// database, a binary file, settings, a lock file and a log.
fn build(root: &Path) -> Connection {
    fs::create_dir_all(root.join("data")).expect("data");
    fs::create_dir_all(root.join("logs")).expect("logs");
    fs::write(root.join("workspace.json"), br#"{"version":"1.4.0"}"#).expect("settings");
    fs::write(root.join("data/flint.duckdb"), [0_u8, 1, 2, 3, 0xff, 0x80])
        .expect("duckdb stand-in");
    fs::write(root.join(".migration.lock"), b"").expect("lock");
    fs::write(root.join("logs/app.log"), b"started").expect("log");
    fs::create_dir_all(root.join("python-box")).expect("python");
    fs::write(root.join("python-box/python.wasm"), b"python").expect("python");
    fs::create_dir_all(root.join("recordings/2026-12-29")).expect("recordings");
    fs::write(root.join("recordings/2026-12-29/000001.csv"), b"tick").expect("part");
    let nested = sqlite::open(
        &root.join("data/historify_queue.db"),
        OpenOptions::default(),
    )
    .expect("nested");
    nested
        .execute_batch("CREATE TABLE jobs (id INTEGER PRIMARY KEY); INSERT INTO jobs VALUES (7);")
        .expect("jobs");
    drop(nested);
    // Kept open with checkpoints off, so its rows sit only in the -wal file.
    let live = sqlite::open(
        &root.join("order-lifecycle.sqlite3"),
        OpenOptions::default(),
    )
    .expect("live");
    live.execute_batch(
        "PRAGMA wal_autocheckpoint = 0;
         CREATE TABLE orders (id INTEGER PRIMARY KEY, note TEXT NOT NULL);
         INSERT INTO orders VALUES (1, 'NIFTY 24500 CE buy'), (2, 'exit');",
    )
    .expect("orders");
    live
}

#[test]
fn restore_puts_back_every_file_and_keeps_what_it_replaced() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("flinttrade");
    let live = build(&root);
    assert!(root.join("order-lifecycle.sqlite3-wal").exists());

    let workspace = Workspace::at(&root).expect("workspace");
    let lease = WorkspaceLease::acquire(&workspace).expect("lease");
    let snapshot = Snapshot::take(&lease, "0.9.0").expect("snapshot");
    assert!(snapshot.name().starts_with("0.9.0-"));
    let listed: Vec<(&str, SnapshotKind)> = snapshot
        .files()
        .iter()
        .map(|f| (f.path.as_str(), f.kind))
        .collect();
    assert_eq!(
        listed,
        [
            ("data/flint.duckdb", SnapshotKind::File),
            ("data/historify_queue.db", SnapshotKind::Sqlite),
            ("order-lifecycle.sqlite3", SnapshotKind::Sqlite),
            ("workspace.json", SnapshotKind::File),
        ]
    );
    snapshot.verify().expect("verify");

    // A migration that goes wrong: rows change, a file goes, a new one comes.
    live.execute_batch("UPDATE orders SET note = 'lost'; INSERT INTO orders VALUES (3, 'new');")
        .expect("change");
    drop(live);
    fs::write(root.join("workspace.json"), br#"{"version":"2.0.0"}"#).expect("settings");
    fs::remove_file(root.join("data/flint.duckdb")).expect("remove");
    fs::write(root.join("new-store.sqlite"), b"from the new version").expect("new");

    let restored = snapshot.restore(&lease).expect("restore");
    assert_eq!(restored.restored.len(), 4);
    assert_eq!(
        rows(&root.join("order-lifecycle.sqlite3")),
        [(1, "NIFTY 24500 CE buy".into()), (2, "exit".into())]
    );
    assert_eq!(
        fs::read(root.join("workspace.json")).expect("settings"),
        br#"{"version":"1.4.0"}"#
    );
    assert_eq!(
        fs::read(root.join("data/flint.duckdb")).expect("duckdb"),
        [0_u8, 1, 2, 3, 0xff, 0x80]
    );
    assert!(!root.join("new-store.sqlite").exists());
    assert!(!root.join("order-lifecycle.sqlite3-wal").exists());
    // Left alone: the lock file, the logs, the Python for scripts and the
    // recorded prices.
    assert!(root.join("python-box/python.wasm").exists());
    assert_eq!(
        fs::read(root.join("recordings/2026-12-29/000001.csv")).expect("part"),
        b"tick"
    );
    assert!(root.join(".migration.lock").exists());
    assert_eq!(
        fs::read(root.join("logs/app.log")).expect("log"),
        b"started"
    );

    let kept = restored.replaced_dir.expect("replaced dir");
    assert!(restored.replaced.contains(&"new-store.sqlite".to_owned()));
    assert_eq!(
        fs::read(kept.join("new-store.sqlite")).expect("kept"),
        b"from the new version"
    );
    assert_eq!(
        fs::read(kept.join("workspace.json")).expect("kept"),
        br#"{"version":"2.0.0"}"#
    );
    // The replaced database moved with its log, so it still reads as it was.
    assert_eq!(
        rows(&kept.join("order-lifecycle.sqlite3")),
        [(1, "lost".into()), (2, "lost".into()), (3, "new".into())]
    );

    // The snapshot itself is untouched and can be restored again.
    snapshot.verify().expect("still intact");
    assert_eq!(Snapshot::list(&lease).expect("list").len(), 1);
}

#[test]
fn a_damaged_snapshot_restores_nothing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("ws");
    drop(build(&root));
    let workspace = Workspace::at(&root).expect("workspace");
    let lease = WorkspaceLease::acquire(&workspace).expect("lease");
    let snapshot = Snapshot::take(&lease, "pre").expect("snapshot");
    fs::write(snapshot.dir().join("workspace.json"), b"{}").expect("tamper");
    fs::write(root.join("workspace.json"), b"current").expect("current");

    let error = snapshot.restore(&lease).expect_err("damaged");
    assert!(
        matches!(error, SnapshotError::Damaged { ref path, .. } if path == "workspace.json"),
        "{error}"
    );
    assert_eq!(
        fs::read(root.join("workspace.json")).expect("unchanged"),
        b"current"
    );
}

#[test]
fn only_one_owner_at_a_time() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("ws");
    fs::create_dir_all(&root).expect("ws");
    let workspace = Workspace::at(&root).expect("workspace");
    let first = WorkspaceLease::acquire(&workspace).expect("first");
    assert!(matches!(
        WorkspaceLease::acquire(&workspace),
        Err(LeaseError::Busy(_))
    ));
    // The same lock files the backend uses.
    assert!(root.join("backend_instance.lock").is_file());
    assert!(dir.path().join(".ws.backend-instance.lock").is_file());
    drop(first);
    WorkspaceLease::acquire(&workspace).expect("free again");
}

/// The app's own first start makes the folder, for this user only; every
/// other command needs a workspace that is there.
#[test]
fn only_a_start_makes_the_workspace() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("ws");
    let workspace = Workspace::at(&root).expect("workspace");
    assert!(matches!(
        WorkspaceLease::acquire(&workspace),
        Err(LeaseError::Missing(_))
    ));
    assert!(!root.exists());
    let first = WorkspaceLease::acquire_to_run(&workspace).expect("first start");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&root).expect("made").permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }
    assert!(matches!(
        WorkspaceLease::acquire_to_run(&workspace),
        Err(LeaseError::Busy(_))
    ));
    drop(first);
    WorkspaceLease::acquire_to_run(&workspace).expect("a later start");
}

#[cfg(unix)]
#[test]
fn a_workspace_folder_made_before_the_first_start_is_closed_to_others() {
    use std::os::unix::fs::PermissionsExt as _;
    let home = tempfile::tempdir().expect("tempdir");
    let folder = home.path().join("workspace");
    let mode = || fs::metadata(&folder).expect("folder").permissions().mode() & 0o7777;
    let give = |mode| {
        fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).expect("permissions");
    };
    fs::create_dir(&folder).expect("the desk's own folder");
    give(0o755);
    let workspace = Workspace::at(&folder).expect("workspace");
    let lease = WorkspaceLease::acquire_to_run(&workspace).expect("first start");
    assert_eq!(mode(), 0o700);
    flinttrade_store::vault::Vault::open(&lease, "a password").expect("the vault opens");
    drop(lease);

    give(0o1777);
    WorkspaceLease::acquire_to_run(&workspace).expect("a shared folder");
    assert_eq!(mode(), 0o1777);
}

#[test]
fn pending_maintenance_blocks_the_lease() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("ws");
    fs::create_dir_all(&root).expect("ws");
    fs::create_dir_all(dir.path().join(".ws.maintenance")).expect("maintenance");
    fs::write(dir.path().join(".ws.maintenance/pending.json"), b"{}").expect("pending");
    let workspace = Workspace::at(&root).expect("workspace");
    assert!(matches!(
        WorkspaceLease::acquire(&workspace),
        Err(LeaseError::MaintenancePending(_))
    ));
}

#[cfg(unix)]
#[test]
fn symbolic_links_are_refused_not_followed() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("ws");
    fs::create_dir_all(&root).expect("ws");
    std::os::unix::fs::symlink("/etc/hostname", root.join("elsewhere")).expect("link");
    let workspace = Workspace::at(&root).expect("workspace");
    let lease = WorkspaceLease::acquire(&workspace).expect("lease");
    assert!(matches!(
        Snapshot::take(&lease, "x"),
        Err(SnapshotError::Unsupported(_))
    ));
    assert!(Snapshot::list(&lease).expect("list").is_empty());
}

#[cfg(unix)]
#[test]
fn snapshots_are_private_to_the_user() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("ws");
    drop(build(&root));
    let workspace = Workspace::at(&root).expect("workspace");
    let lease = WorkspaceLease::acquire(&workspace).expect("lease");
    let snapshot = Snapshot::take(&lease, "perm").expect("snapshot");
    let mode = |path: &Path| fs::metadata(path).expect("meta").permissions().mode() & 0o777;
    assert_eq!(mode(snapshot.dir()), 0o700);
    for file in snapshot.files() {
        assert_eq!(
            mode(&snapshot.dir().join(&file.path)),
            0o600,
            "{}",
            file.path
        );
    }
    assert_eq!(mode(&snapshot.dir().join("manifest.json")), 0o600);
}
