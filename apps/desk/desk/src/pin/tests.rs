//! The PIN lock against a real SQLite file built as Python builds it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use rusqlite::Connection;

use super::hash::tests::PIN_246810;
use super::*;

/// `AuthService._init_db`'s tables, copied from
/// `flinttrade_core/auth_service.py`, then the columns and the index its
/// migrations add, so the file is the one a current backend leaves.
const PYTHON_SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS account (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        username TEXT NOT NULL,
        email TEXT NOT NULL,
        password_hash TEXT NOT NULL,
        pin_hash TEXT NOT NULL,
        totp_secret_encrypted BLOB NOT NULL,
        totp_salt BLOB NOT NULL,
        totp_enabled INTEGER NOT NULL DEFAULT 0,
        created_at TEXT NOT NULL,
        password_changed_at REAL NOT NULL DEFAULT 0
    );
    CREATE TABLE IF NOT EXISTS backup_codes (
        code_hash TEXT PRIMARY KEY,
        used INTEGER DEFAULT 0
    );
    CREATE TABLE IF NOT EXISTS login_attempts (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        timestamp REAL NOT NULL,
        success INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS account_session (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        operator_id TEXT NOT NULL,
        epoch INTEGER NOT NULL
    );
    ALTER TABLE account ADD COLUMN setup_finished INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE account ADD COLUMN setup_vault_presecured INTEGER;
    CREATE UNIQUE INDEX IF NOT EXISTS account_one_operator ON account ((1));
";

/// A directory removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "flinttrade-desk-pin-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            unix_now().to_bits()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn db(&self) -> PathBuf {
        self.0.join(account::FILE_NAME)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A workspace whose account has `pin_hash`, in WAL as Python leaves it.
fn workspace(pin_hash: &str) -> TempDir {
    let dir = TempDir::new();
    let db = Connection::open(dir.db()).expect("open");
    db.execute_batch("PRAGMA journal_mode = WAL;").expect("wal");
    db.execute_batch(PYTHON_SCHEMA).expect("schema");
    db.execute(
        "INSERT INTO account (id, username, email, password_hash, pin_hash,
             totp_secret_encrypted, totp_salt, created_at)
         VALUES (1, 'demo', 'demo@example.invalid', 'not-a-hash', ?, x'00', x'00',
             '2026-12-01T00:00:00+00:00')",
        [pin_hash],
    )
    .expect("account");
    dir
}

fn pin_lock(dir: &TempDir) -> PinLock {
    match find_in(dir.path()) {
        Found::Pin(lock) => lock,
        other => panic!("expected a PIN, found {other:?}"),
    }
}

/// Every row of `login_attempts` as `(timestamp, success)`.
fn attempts(dir: &TempDir) -> Vec<(f64, i64)> {
    let db = Connection::open(dir.db()).expect("open");
    let mut statement = db
        .prepare("SELECT timestamp, success FROM login_attempts ORDER BY id")
        .expect("prepare");
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows")
}

/// The schema as SQLite keeps it.
fn schema(dir: &TempDir) -> Vec<(String, Option<String>)> {
    let db = Connection::open(dir.db()).expect("open");
    let mut statement = db
        .prepare("SELECT name, sql FROM sqlite_master ORDER BY name")
        .expect("prepare");
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows")
}

/// Adds a failed row as Python's `_record_attempt(success=False)` would.
fn python_failure(dir: &TempDir, at: f64) {
    let db = Connection::open(dir.db()).expect("open");
    db.execute(
        "INSERT INTO login_attempts (timestamp, success) VALUES (?, ?)",
        rusqlite::params![at, 0],
    )
    .expect("insert");
}

#[test]
fn no_workspace_and_no_pin_mean_no_lock() {
    let dir = TempDir::new();
    let missing = dir.path().join("not-there");
    assert!(matches!(find_in(&missing), Found::NoWorkspace(Some(_))));
    // A workspace without an account database: nothing is created.
    assert!(matches!(find_in(dir.path()), Found::NoWorkspace(Some(_))));
    assert!(!dir.db().exists());

    // A database the backend has not set up yet: no account table.
    Connection::open(dir.db())
        .expect("open")
        .execute_batch("CREATE TABLE other (x INTEGER);")
        .expect("table");
    assert!(matches!(find_in(dir.path()), Found::NoPin(_)));

    // An account with the optional PIN skipped: pin_hash is empty.
    let skipped = workspace("");
    assert!(matches!(find_in(skipped.path()), Found::NoPin(_)));

    // No account row at all.
    let empty = workspace("");
    Connection::open(empty.db())
        .expect("open")
        .execute("DELETE FROM account", [])
        .expect("delete");
    assert!(matches!(find_in(empty.path()), Found::NoPin(_)));
}

#[test]
fn a_pin_that_cannot_be_read_keeps_the_desk_locked() {
    let malformed = workspace("not-a-pin-hash");
    assert!(matches!(
        find_in(malformed.path()),
        Found::Unreadable(_, AccountError::MalformedPin)
    ));

    let no_attempts = workspace(PIN_246810);
    Connection::open(no_attempts.db())
        .expect("open")
        .execute_batch("DROP TABLE login_attempts;")
        .expect("drop");
    assert!(matches!(
        find_in(no_attempts.path()),
        Found::Unreadable(_, AccountError::Layout(_))
    ));

    let not_sqlite = TempDir::new();
    std::fs::write(not_sqlite.db(), b"this is not a database file at all").expect("write");
    assert!(matches!(
        find_in(not_sqlite.path()),
        Found::Unreadable(_, AccountError::Sqlite(_))
    ));
}

#[test]
fn the_right_pin_unlocks_and_is_recorded_as_python_records_it() {
    let dir = workspace(PIN_246810);
    let before = schema(&dir);
    let lock = pin_lock(&dir);
    assert_eq!(
        lock.try_pin(b"246810", || 1_800_000_000.25),
        Ok(Outcome::Unlocked)
    );
    assert_eq!(attempts(&dir), vec![(1_800_000_000.25, 1)]);
    // No schema change, no migration.
    assert_eq!(schema(&dir), before);
}

#[test]
fn a_wrong_pin_is_recorded_as_a_failure() {
    let dir = workspace(PIN_246810);
    let lock = pin_lock(&dir);
    let now = 1_800_000_000.0;
    assert_eq!(
        lock.try_pin(b"135790", || now),
        Ok(Outcome::Wrong {
            lockout: Lockout::Open
        })
    );
    assert_eq!(attempts(&dir), vec![(now, 0)]);
}

#[test]
fn five_failures_lock_and_the_right_pin_is_then_refused_unrecorded() {
    let dir = workspace(PIN_246810);
    let lock = pin_lock(&dir);
    let start = 1_800_000_000.0;
    for i in 0..4 {
        let at = start + f64::from(i);
        assert_eq!(
            lock.try_pin(b"111111", || at),
            Ok(Outcome::Wrong {
                lockout: Lockout::Open
            })
        );
    }
    let fifth = start + 4.0;
    assert_eq!(
        lock.try_pin(b"111111", || fifth),
        Ok(Outcome::Wrong {
            lockout: Lockout::Until(start + 900.0)
        })
    );
    let later = start + 60.0;
    assert_eq!(
        lock.try_pin(b"246810", || later),
        Ok(Outcome::LockedOut {
            until: start + 900.0
        })
    );
    assert_eq!(attempts(&dir).len(), 5);
    assert_eq!(lock.lockout(later), Ok(Lockout::Until(start + 900.0)));
    // Once the oldest of the five is fifteen minutes old, the PIN works.
    let after = start + 900.0;
    assert_eq!(lock.lockout(after), Ok(Lockout::Open));
    assert_eq!(lock.try_pin(b"246810", || after), Ok(Outcome::Unlocked));
}

#[test]
fn failures_python_recorded_count_and_a_success_does_not_reset_them() {
    let dir = workspace(PIN_246810);
    let lock = pin_lock(&dir);
    let now = 1_800_000_000.0;
    // Wrong passwords in the Python app, then a right PIN on the desk.
    for i in 0..4 {
        python_failure(&dir, now - 100.0 + f64::from(i));
    }
    assert_eq!(lock.try_pin(b"246810", || now), Ok(Outcome::Unlocked));
    // One more failure anywhere locks: the success did not clear the four.
    python_failure(&dir, now + 1.0);
    assert_eq!(
        lock.lockout(now + 2.0),
        Ok(Lockout::Until(now - 100.0 + 900.0))
    );
    // A failure older than the window does not count.
    let old = workspace(PIN_246810);
    for i in 0..4 {
        python_failure(&old, now - f64::from(i));
    }
    python_failure(&old, now - 900.0);
    assert_eq!(pin_lock(&old).lockout(now), Ok(Lockout::Open));
}

#[test]
fn a_pin_that_is_not_six_digits_touches_nothing() {
    let dir = workspace(PIN_246810);
    let lock = pin_lock(&dir);
    for bad in [
        &b"24681"[..],
        b"2468100",
        b"24681a",
        "２４６８１０".as_bytes(),
    ] {
        assert_eq!(lock.try_pin(bad, || 1.0), Ok(Outcome::NotSixDigits));
    }
    assert!(attempts(&dir).is_empty());
}

#[test]
fn a_pin_removed_while_locked_records_nothing() {
    let dir = workspace(PIN_246810);
    let lock = pin_lock(&dir);
    Connection::open(dir.db())
        .expect("open")
        .execute("UPDATE account SET pin_hash = '' WHERE id = 1", [])
        .expect("update");
    assert_eq!(lock.try_pin(b"246810", || 1.0), Ok(Outcome::NoPin));
    assert!(attempts(&dir).is_empty());
}

#[test]
fn a_try_waits_for_a_writer_holding_the_database() {
    let dir = workspace(PIN_246810);
    let lock = pin_lock(&dir);
    let path = dir.db();
    let (held, release) = std::sync::mpsc::channel();
    let writer = std::thread::spawn(move || {
        let db = Connection::open(path).expect("open");
        db.execute_batch("BEGIN IMMEDIATE;").expect("begin");
        held.send(()).expect("send");
        std::thread::sleep(Duration::from_millis(700));
        db.execute_batch("COMMIT;").expect("commit");
    });
    release.recv().expect("held");
    // The busy timeout waits out the other writer instead of failing.
    assert_eq!(lock.try_pin(b"246810", || 5.0), Ok(Outcome::Unlocked));
    writer.join().expect("writer");
    assert_eq!(attempts(&dir), vec![(5.0, 1)]);
}

/// The Python app's own `AuthService` agrees with the desk on the shared
/// file. It runs when `flinttrade_core` and its dependencies import (set
/// `FLINTTRADE_DESK_PYTHON` to an interpreter that has them, for example the
/// project's virtual environment) and is skipped otherwise.
#[test]
fn python_agrees_on_the_shared_lockout() {
    let python = std::env::var("FLINTTRADE_DESK_PYTHON").unwrap_or_else(|_| "python3".into());
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../packages/core/core/src");
    let scratch = TempDir::new();
    let run = |script: &str| -> Option<String> {
        let output = std::process::Command::new(&python)
            .args(["-I", "-B", "-c", script])
            .env("FLINTTRADE_WORKSPACE_DIR", scratch.path())
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    // `-I` ignores PYTHONPATH and the current directory, so add the source
    // to sys.path by hand; `-B` writes no bytecode into the tree.
    let prelude = format!(
        "import sys; sys.path.insert(0, {:?}); from flinttrade_core.auth_service import AuthService; ",
        source.display().to_string()
    );
    if run(&format!("{prelude}print('ok')")).as_deref() != Some("ok") {
        eprintln!("skipped: flinttrade_core does not import with {python}");
        return;
    }
    let python_says = |dir: &TempDir, calls: &str| -> String {
        let script = format!(
            "{prelude}svc = AuthService({:?}); print({calls}); svc.close()",
            dir.db().display().to_string()
        );
        run(&script).expect("python ran")
    };

    // The desk records four wrong PINs; Python still lets the right one in.
    let dir = workspace(PIN_246810);
    let lock = pin_lock(&dir);
    for _ in 0..4 {
        assert!(matches!(
            lock.try_pin(b"999999", unix_now),
            Ok(Outcome::Wrong { .. })
        ));
    }
    assert_eq!(
        python_says(
            &dir,
            "svc.has_pin(), svc.is_locked(), svc.verify_pin('246810')"
        ),
        "True False True"
    );
    // A fifth wrong PIN on the desk locks Python out too.
    assert!(matches!(
        lock.try_pin(b"999999", unix_now),
        Ok(Outcome::Wrong {
            lockout: Lockout::Until(_)
        })
    ));
    assert_eq!(
        python_says(&dir, "svc.is_locked(), svc.verify_pin('246810')"),
        "True False"
    );

    // Five wrong PINs in Python lock the desk.
    let other = workspace(PIN_246810);
    assert_eq!(
        python_says(&other, "[svc.verify_pin('000001') for _ in range(5)]"),
        "[False, False, False, False, False]"
    );
    assert!(matches!(
        pin_lock(&other).try_pin(b"246810", unix_now),
        Ok(Outcome::LockedOut { .. })
    ));
}
