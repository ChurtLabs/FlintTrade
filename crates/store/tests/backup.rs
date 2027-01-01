//! The user's backup: made, read back, and restored here and on a new
//! computer.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use flinttrade_store::backup::{
    Accounts, BackupError, Backups, Choices, Reason, RestoredBackup, SecretString,
};
use flinttrade_store::{LeaseError, Workspace, WorkspaceLease};
use rusqlite::Connection;
use time::{Duration, OffsetDateTime};

const PASSPHRASE: &str = "monsoon ledger 2026";
/// Little enough work for a test; real backups use far more.
const WORK: u8 = 4;

fn passphrase() -> SecretString {
    SecretString::from(PASSPHRASE.to_owned())
}

/// One computer: its workspace and its desk folder.
struct Computer {
    dir: tempfile::TempDir,
}

impl Computer {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("flinttrade")).expect("workspace");
        fs::create_dir_all(dir.path().join("desk")).expect("desk");
        Self { dir }
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("flinttrade")
    }

    fn desk(&self) -> PathBuf {
        self.dir.path().join("desk")
    }

    fn workspace(&self) -> Workspace {
        Workspace::at(self.root()).expect("workspace")
    }

    fn backups(&self) -> Backups {
        Backups::new(&self.workspace(), Some(self.desk()))
    }

    fn set_up(&self) -> Backups {
        let backups = self.backups();
        backups
            .set_up_with(&passphrase(), Choices::default(), WORK)
            .expect("set up");
        backups
    }

    fn write(&self, path: &str, body: impl AsRef<[u8]>) {
        let path = self.root().join(path);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(path, body).expect("write");
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.root().join(path)).unwrap_or_else(|error| panic!("{path}: {error}"))
    }

    fn has(&self, path: &str) -> bool {
        self.root().join(path).exists()
    }

    fn database(&self, path: &str, note: &str) {
        let path = self.root().join(path);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        let _ = fs::remove_file(&path);
        let db = Connection::open(path).expect("open");
        db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE notes (note TEXT NOT NULL);")
            .expect("schema");
        db.execute("INSERT INTO notes VALUES (?1)", [note])
            .expect("row");
    }

    fn note(&self, path: &str) -> String {
        Connection::open(self.root().join(path))
            .expect("open")
            .query_row("SELECT note FROM notes", [], |row| row.get(0))
            .expect("note")
    }

    fn restore(&self, file: &Path) -> Result<RestoredBackup, BackupError> {
        let lease = WorkspaceLease::acquire(&self.workspace()).expect("lease");
        self.backups().restore(&lease, file, &passphrase())
    }

    /// Every file and its contents, apart from the backups' own.
    fn everything(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut found = BTreeMap::new();
        let mut pending = vec![self.root(), self.desk()];
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(dir).expect("folder") {
                let path = entry.expect("entry").path();
                if path.ends_with("flinttrade/backups")
                    || path.ends_with("flinttrade/snapshots")
                    || path.extension().is_some_and(|end| end == "lock")
                {
                } else if path.is_dir() {
                    pending.push(path);
                } else {
                    let body = fs::read(&path).expect("file");
                    found.insert(path, body);
                }
            }
        }
        found
    }
}

fn settings(account: &str, generation: i64, theme: &str) -> String {
    format!(
        r#"{{"version": "1.4.0", "workspace_instance_id": "id-of-{account}", "workspace_generation": {generation}, "broker_authority_generation": 3, "services": {{"connection_epoch": 2, "connections": ["{account}-service"], "routing": {{}}, "budgets": {{}}, "access_grants": {{}}}}, "ui": {{"theme": "{theme}"}}, "llm": {{"provider": "", "host": "", "model": "", "api_key_ref": "{account}-key"}}, "notifications": {{"telegram_enabled": true, "telegram_bot_token_ref": "{account}-bot", "telegram_chat_id": "7"}}, "brokers": {{"registered": ["{account}"]}}, "_broker_account_store": {{"epoch": 4}}}}"#
    )
}

/// A computer that has been traded on.
fn used() -> Computer {
    let pc = Computer::new();
    pc.write("workspace.json", settings("old", 5, "dark"));
    pc.database("journal.sqlite", "first trade");
    pc.write(
        "journal_screenshots/a.png",
        [0x89, b'P', b'N', b'G', 0, 0xff],
    );
    pc.write("strategies/token_bucket.py", "print('mine')");
    pc.write("action_center.duckdb", "duck");
    pc.write("action_center.duckdb.wal", "duck log");
    pc.database("emergency_intents.sqlite", "not stopped");
    pc.database("order-lifecycle.sqlite3", "one order");
    pc.write("archive/audit/audit_2026-12-28.jsonl", "{\"one\":1}\n");
    // What must never leave.
    pc.database("credentials.db", "UPSTOX-KEY-MATERIAL");
    pc.write("master_password", "VAULT-PASSWORD-TEXT");
    pc.database("auth.db", "PIN-HASH-TEXT");
    pc.write("secrets/llm", "LLM-KEY-TEXT");
    // What can be downloaded again.
    pc.write("ticks.duckdb", "prices");
    pc.write("contracts/upstox.db", "contracts");
    pc.write("logs/app.log", "started");
    pc.write("python-box/dad25093f2457233/python.wasm", "python");
    fs::write(pc.desk().join("desk-layout.json"), "{\"layout\":1}").expect("layout");
    fs::write(pc.desk().join("other.txt"), "not the desk's").expect("other");
    pc
}

#[test]
fn a_backup_holds_everything_but_keys_and_prices() {
    let pc = used();
    let backups = pc.set_up();
    let made = backups.make(Reason::Asked, "0.1.0").expect("make");
    assert_eq!(made.missing, []);

    let manifest = backups.check(&made.path, &passphrase()).expect("check");
    assert_eq!(manifest.version, "0.1.0");
    assert_eq!(manifest.reason, Reason::Asked);
    let files: Vec<&str> = manifest.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        files,
        [
            "workspace/action_center.duckdb",
            "workspace/action_center.duckdb.wal",
            "workspace/archive/audit/audit_2026-12-28.jsonl",
            "workspace/emergency_intents.sqlite",
            "workspace/journal.sqlite",
            "workspace/journal_screenshots/a.png",
            "workspace/order-lifecycle.sqlite3",
            "workspace/strategies/token_bucket.py",
            "workspace/workspace.json",
            "desk/desk-layout.json",
        ]
    );
    assert_eq!(made.files, files.len());
    let left: Vec<&str> = manifest.left_out.iter().map(|l| l.path.as_str()).collect();
    assert_eq!(
        left,
        [
            "auth.db",
            "contracts/upstox.db",
            "credentials.db",
            "master_password",
            "secrets/llm",
            "ticks.duckdb",
        ]
    );
    // Nothing of it can be read in the file, and nothing is left behind.
    let raw = fs::read(&made.path).expect("raw");
    for text in ["first trade", "journal.sqlite", "print('mine')", PASSPHRASE] {
        assert!(
            !raw.windows(text.len()).any(|part| part == text.as_bytes()),
            "{text}"
        );
    }
    assert!(!pc.has("backups/.work"));
    let kept = pc.read("backups/settings.json");
    assert!(!kept.contains(PASSPHRASE) && !kept.contains("AGE-SECRET-KEY"));
}

#[test]
fn prices_go_in_when_the_user_asks() {
    let pc = used();
    pc.write("recordings/2026-12-29/000001.csv", "tick");
    let backups = pc.backups();
    let choices = Choices {
        include_prices: true,
        ..Choices::default()
    };
    backups
        .set_up_with(&passphrase(), choices, WORK)
        .expect("set up");
    let made = backups.make(Reason::Daily, "0.1.0").expect("make");
    let manifest = backups.check(&made.path, &passphrase()).expect("check");
    let has = |path: &str| manifest.files.iter().any(|file| file.path == path);
    assert!(has("workspace/ticks.duckdb") && has("workspace/contracts/upstox.db"));
    assert!(has("workspace/recordings/2026-12-29/000001.csv"));
    assert!(!has("workspace/master_password"));
}

#[test]
fn a_new_computer_gets_everything_and_asks_for_the_brokers_again() {
    let old = used();
    let made = old.set_up().make(Reason::Asked, "0.1.0").expect("make");

    let new = Computer::new();
    let done = new.restore(&made.path).expect("restore");
    assert_eq!(done.accounts, Accounts::ToConnect);
    assert_eq!(done.kept, Vec::<String>::new());
    assert_eq!(done.replaced_dir, None);
    assert_eq!(done.restored, made.files);
    assert_eq!(new.note("journal.sqlite"), "first trade");
    assert_eq!(new.note("emergency_intents.sqlite"), "not stopped");
    assert_eq!(new.read("strategies/token_bucket.py"), "print('mine')");
    assert_eq!(new.read("action_center.duckdb.wal"), "duck log");
    assert_eq!(
        fs::read_to_string(new.desk().join("desk-layout.json")).expect("layout"),
        "{\"layout\":1}"
    );
    assert!(!new.has("credentials.db") && !new.has("master_password"));

    let settings: serde_json::Value =
        serde_json::from_str(&new.read("workspace.json")).expect("settings");
    assert_eq!(settings["ui"]["theme"], "dark");
    assert_eq!(settings["brokers"]["registered"], serde_json::json!([]));
    assert_eq!(settings["services"]["connections"], serde_json::json!([]));
    assert_eq!(settings["llm"]["api_key_ref"], "");
    assert_eq!(settings["notifications"]["telegram_enabled"], false);
    assert!(settings.get("_broker_account_store").is_none());
    assert_eq!(settings["workspace_generation"], 6);

    // Its own backups go on, with the same passphrase.
    let next = new.backups().make(Reason::Daily, "0.1.0").expect("next");
    new.backups()
        .check(&next.path, &passphrase())
        .expect("opens");
}

#[test]
fn restoring_here_keeps_the_keys_and_the_safety_records() {
    let pc = used();
    let made = pc.set_up().make(Reason::Asked, "0.1.0").expect("make");

    pc.write("workspace.json", settings("new", 9, "light"));
    pc.database("journal.sqlite", "spoilt");
    pc.write("strategies/later.py", "print('later')");
    pc.database("emergency_intents.sqlite", "STOPPED");
    pc.write("archive/audit/audit_2026-12-29.jsonl", "{\"two\":2}\n");
    pc.write("master_password", "newer password");
    pc.write("ticks.duckdb", "newer prices");
    fs::write(pc.desk().join("desk-layout.json"), "{\"layout\":2}").expect("layout");

    let done = pc.restore(&made.path).expect("restore");
    assert_eq!(done.accounts, Accounts::Kept);
    assert_eq!(pc.note("journal.sqlite"), "first trade");
    assert_eq!(
        fs::read_to_string(pc.desk().join("desk-layout.json")).expect("layout"),
        "{\"layout\":1}"
    );
    // A stop pressed since the backup is not forgotten.
    assert_eq!(pc.note("emergency_intents.sqlite"), "STOPPED");
    assert!(pc.has("archive/audit/audit_2026-12-29.jsonl"));
    assert!(done.kept.contains(&"emergency_intents.sqlite".to_owned()));
    assert_eq!(pc.read("master_password"), "newer password");
    assert_eq!(pc.read("ticks.duckdb"), "newer prices");

    let settings: serde_json::Value =
        serde_json::from_str(&pc.read("workspace.json")).expect("settings");
    assert_eq!(settings["ui"]["theme"], "dark");
    assert_eq!(settings["brokers"]["registered"][0], "new");
    assert_eq!(settings["workspace_instance_id"], "id-of-new");
    assert_eq!(settings["services"]["connections"][0], "new-service");
    assert_eq!(settings["workspace_generation"], 10);

    // Nothing is lost: what was replaced is kept.
    let aside = done.replaced_dir.expect("replaced");
    assert_eq!(
        fs::read_to_string(aside.join("strategies/later.py")).expect("later"),
        "print('later')"
    );
    assert!(!pc.has("strategies/later.py"));
    assert_eq!(
        fs::read_to_string(aside.join("desk/desk-layout.json")).expect("layout"),
        "{\"layout\":2}"
    );
}

#[test]
fn a_damaged_safety_record_is_replaced() {
    let pc = used();
    let made = pc.set_up().make(Reason::Asked, "0.1.0").expect("make");
    pc.write("emergency_intents.sqlite", "not a database");
    let done = pc.restore(&made.path).expect("restore");
    assert_eq!(pc.note("emergency_intents.sqlite"), "not stopped");
    assert!(!done.kept.contains(&"emergency_intents.sqlite".to_owned()));
}

#[test]
fn a_wrong_passphrase_or_a_changed_file_changes_nothing() {
    let pc = used();
    let backups = pc.set_up();
    let made = backups.make(Reason::Asked, "0.1.0").expect("make");
    let before = pc.everything();

    let wrong = SecretString::from("monsoon ledger 2025".to_owned());
    let lease = WorkspaceLease::acquire(&pc.workspace()).expect("lease");
    assert!(matches!(
        backups.restore(&lease, &made.path, &wrong),
        Err(BackupError::WrongPassphrase)
    ));

    let whole = fs::read(&made.path).expect("whole");
    let bad = pc.dir.path().join("bad.ftbackup");
    // Cut anywhere, or one bit turned anywhere, after the magic words.
    for at in (0..24).map(|part| 24 + (whole.len() - 25) * part / 23) {
        fs::write(&bad, &whole[..at]).expect("cut");
        assert!(
            backups.restore(&lease, &bad, &passphrase()).is_err(),
            "cut {at}"
        );
        let mut turned = whole.clone();
        turned[at] ^= 1;
        fs::write(&bad, &turned).expect("turned");
        assert!(
            backups.restore(&lease, &bad, &passphrase()).is_err(),
            "turned {at}"
        );
    }
    let mut longer = whole;
    longer.extend_from_slice(b"more");
    fs::write(&bad, &longer).expect("longer");
    assert!(backups.restore(&lease, &bad, &passphrase()).is_err());
    fs::write(&bad, "holiday photo").expect("photo");
    assert!(matches!(
        backups.restore(&lease, &bad, &passphrase()),
        Err(BackupError::NotABackup(_))
    ));
    let after = pc.everything();
    let changed: Vec<_> = before
        .iter()
        .filter(|(path, body)| after.get(*path) != Some(*body))
        .map(|(path, _)| path)
        .chain(after.keys().filter(|path| !before.contains_key(*path)))
        .collect();
    assert_eq!(changed, Vec::<&PathBuf>::new());
}

#[test]
fn a_restore_that_fails_part_way_is_undone() {
    let pc = used();
    let made = pc.set_up().make(Reason::Asked, "0.1.0").expect("make");
    pc.database("journal.sqlite", "today");
    // The last file, the settings, cannot be put back with a folder in its way.
    pc.write("workspace.json.restoring/in the way", "x");
    let before = pc.everything();
    assert!(matches!(pc.restore(&made.path), Err(BackupError::Files(_))));
    assert_eq!(pc.everything(), before);
    assert!(
        !pc.dir
            .path()
            .join(".flinttrade.maintenance/pending.json")
            .exists()
    );
    drop(WorkspaceLease::acquire(&pc.workspace()).expect("lease"));
}

#[test]
fn a_restore_the_computer_stopped_is_undone_at_the_next_start() {
    let pc = used();
    pc.write("journal.txt", "new");
    pc.write("added.txt", "from the backup");
    let aside = pc.root().join("snapshots/.replaced-x");
    fs::create_dir_all(&aside).expect("aside");
    fs::write(aside.join("journal.txt"), "old").expect("old");
    let marker = pc.dir.path().join(".flinttrade.maintenance/pending.json");
    fs::create_dir_all(marker.parent().expect("parent")).expect("folder");
    let step = |name: &str, held: bool| serde_json::json!({"target": pc.root().join(name), "aside": name, "held": held});
    let pending = serde_json::json!({
        "operation": "flinttrade-restore",
        "aside_dir": aside,
        // The last one was never reached.
        "steps": [step("journal.txt", true), step("added.txt", false), step("workspace.json", true)],
    });
    fs::write(&marker, pending.to_string()).expect("marker");
    let settings = pc.read("workspace.json");

    // The desk has it undone before it opens any of the files.
    assert!(pc.workspace().restore_waits());
    drop(WorkspaceLease::acquire(&pc.workspace()).expect("lease"));
    assert!(!pc.workspace().restore_waits());
    assert_eq!(pc.read("journal.txt"), "old");
    assert!(!pc.has("added.txt"));
    assert_eq!(pc.read("workspace.json"), settings);
    assert!(!marker.exists() && !aside.exists());

    // Another program's marker is not ours to clear.
    fs::write(&marker, r#"{"operation":"purge"}"#).expect("marker");
    assert!(matches!(
        WorkspaceLease::acquire(&pc.workspace()),
        Err(LeaseError::MaintenancePending(_))
    ));
}

#[test]
fn a_backup_can_be_made_while_flinttrade_writes() {
    let pc = used();
    let backups = pc.set_up();
    let running = WorkspaceLease::acquire(&pc.workspace()).expect("running");
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let db = Connection::open(pc.root().join("journal.sqlite")).expect("open");
            db.busy_timeout(std::time::Duration::from_secs(5))
                .expect("wait");
            let mut round = 0_u64;
            while !stop.load(Ordering::Relaxed) {
                round += 1;
                db.execute("INSERT INTO notes VALUES (?1)", [round.to_string()])
                    .expect("insert");
                // Two halves that must match, and rarely do for long.
                pc.write("action_center.duckdb", round.to_string());
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        });
        let made = backups.make(Reason::Daily, "0.1.0");
        stop.store(true, Ordering::Relaxed);
        let made = made.expect("make");
        let missing: Vec<&str> = made.missing.iter().map(|l| l.path.as_str()).collect();
        assert_eq!(backups.last_try().expect("last").missing, made.missing);
        let manifest = backups.check(&made.path, &passphrase()).expect("check");
        // The writer may have paused for long enough, so it is in with its log
        // or is named as missing; never one half alone.
        let halves = manifest
            .files
            .iter()
            .filter(|f| f.path.contains("action_center"))
            .count();
        match missing[..] {
            [] => assert_eq!(halves, 2),
            _ => assert_eq!((&missing[..], halves), (&["action_center.duckdb"][..], 0)),
        }
    });
    drop(running);
}

#[test]
fn old_daily_backups_go_and_the_users_own_stay() {
    let pc = used();
    let backups = pc.backups();
    let choices = Choices {
        keep_daily: 2,
        ..Choices::default()
    };
    backups
        .set_up_with(&passphrase(), choices, WORK)
        .expect("set up");
    let asked = backups.make(Reason::Asked, "0.1.0").expect("asked");
    let body = fs::read(&asked.path).expect("body");
    for day in 1..=5 {
        pc.write(
            &format!("backups/FlintTrade-2026120{day}T033000Z-daily.ftbackup"),
            &body,
        );
    }
    pc.write("backups/notes.txt", "mine");
    pc.write(
        "backups/FlintTrade-20261206T033000Z-daily.ftbackup.partial",
        "cut off",
    );
    backups.make(Reason::Daily, "0.1.0").expect("daily");
    let left = backups.list().expect("list");
    let count = |reason| left.iter().filter(|b| b.reason == reason).count();
    assert_eq!((count(Reason::Daily), count(Reason::Asked)), (2, 1));
    assert!(pc.has("backups/FlintTrade-20261205T033000Z-daily.ftbackup"));
    assert!(pc.has("backups/notes.txt"));
    assert!(!pc.has("backups/FlintTrade-20261206T033000Z-daily.ftbackup.partial"));
}

#[test]
fn a_backup_is_due_once_a_day() {
    let pc = used();
    let now = OffsetDateTime::now_utc();
    assert!(!pc.backups().is_due(now).expect("not set up"));
    let backups = pc.set_up();
    assert!(backups.is_due(now).expect("due"));
    let made = backups.make(Reason::Daily, "0.1.0").expect("make");
    let at = backups.list().expect("list")[0].created;
    assert!(!backups.is_due(at).expect("done"));
    assert!(backups.is_due(at + Duration::DAY).expect("tomorrow"));
    assert_eq!(backups.last_try().expect("last").path, Some(made.path));
}

#[test]
fn a_folder_that_is_not_there_is_an_error_not_a_new_folder() {
    let pc = used();
    let drive = pc.dir.path().join("usb");
    let with = |folder: &Path| Choices {
        folder: Some(folder.to_path_buf()),
        ..Choices::default()
    };
    let backups = pc.backups();
    assert!(matches!(
        backups.set_up_with(&passphrase(), with(&drive), WORK),
        Err(BackupError::NoFolder(_))
    ));
    assert!(matches!(
        backups.set_up_with(&passphrase(), with(&pc.root().join("secrets")), WORK),
        Err(BackupError::BadFolder(_))
    ));
    let short = SecretString::from("short".to_owned());
    assert!(matches!(
        backups.set_up_with(&short, Choices::default(), WORK),
        Err(BackupError::ShortPassphrase)
    ));
    assert!(matches!(
        backups.make(Reason::Asked, "0.1.0"),
        Err(BackupError::NotSetUp)
    ));

    fs::create_dir(&drive).expect("plugged in");
    backups
        .set_up_with(&passphrase(), with(&drive), WORK)
        .expect("set up");
    let made = backups.make(Reason::Daily, "0.1.0").expect("make");
    assert!(made.path.starts_with(&drive));
    fs::remove_dir_all(&drive).expect("unplugged");
    assert!(matches!(
        backups.make(Reason::Daily, "0.1.0"),
        Err(BackupError::NoFolder(_))
    ));
    assert!(!drive.exists());
    assert!(backups.last_try().expect("last").error.is_some());
}

#[cfg(unix)]
#[test]
fn links_are_neither_followed_nor_written_through() {
    use std::os::unix::fs::{PermissionsExt as _, symlink};
    let pc = used();
    let outside = pc.dir.path().join("outside");
    fs::create_dir(&outside).expect("outside");
    fs::write(outside.join("a.py"), "elsewhere").expect("file");
    let backups = pc.set_up();
    let made = backups.make(Reason::Asked, "0.1.0").expect("make");
    let mode = fs::metadata(&made.path).expect("meta").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    fs::remove_dir_all(pc.root().join("strategies")).expect("remove");
    symlink(&outside, pc.root().join("strategies")).expect("link");
    assert!(matches!(
        pc.restore(&made.path),
        Err(BackupError::Linked(_))
    ));
    assert_eq!(fs::read_dir(&outside).expect("outside").count(), 1);
    let again = backups.make(Reason::Asked, "0.1.0").expect("again");
    assert_eq!(again.missing[0].path, "strategies");
}

#[test]
fn a_restore_can_wait_for_the_next_start() {
    let old = used();
    let file = old
        .set_up()
        .make(Reason::Asked, "0.1.0")
        .expect("made")
        .path;
    let new = Computer::new();
    new.write("strategies/mine.py", "new");
    let backups = new.backups();

    let wrong = SecretString::from("not the passphrase");
    assert!(backups.prepare_restore(&file, &wrong).is_err());
    assert!(backups.waiting().is_none());
    let before = new.everything();
    backups.prepare_restore(&file, &passphrase()).expect("wait");
    assert_eq!(new.everything(), before);
    backups.cancel_restore().expect("cancel");
    let start = || {
        let lease = WorkspaceLease::acquire(&new.workspace()).expect("lease");
        backups.finish_restore(&lease).expect("start")
    };
    assert_eq!(start(), None);
    assert_eq!(new.everything(), before);

    // A wrong try does not lose the one that waits.
    backups.prepare_restore(&file, &passphrase()).expect("wait");
    assert!(backups.prepare_restore(&file, &wrong).is_err());
    assert_eq!(backups.waiting().expect("waits").path, file);
    let done = start().expect("restored");
    assert_eq!(done.error, None);
    assert_eq!(done.accounts, Some(Accounts::ToConnect));
    assert!(new.read("workspace.json").contains("dark"));
    assert_eq!(backups.last_restore(), Some(done));
    assert!(!new.has("backups/.waiting") && !new.has("backups/.work"));
    assert!(backups.settings().expect("settings").is_some());
    assert_eq!(start(), None);
}

#[test]
fn a_waiting_restore_that_fails_is_tried_once_and_changes_nothing() {
    let old = used();
    let file = old
        .set_up()
        .make(Reason::Asked, "0.1.0")
        .expect("made")
        .path;
    let backups = old.backups();
    old.write("workspace.json", settings("old", 6, "light"));
    backups.prepare_restore(&file, &passphrase()).expect("wait");
    old.write("workspace.json", "{ not settings");
    let before = old.everything();
    let lease = WorkspaceLease::acquire(&old.workspace()).expect("lease");
    let done = backups
        .finish_restore(&lease)
        .expect("start")
        .expect("tried");
    assert!(done.error.expect("why").contains("nothing was changed"));
    assert_eq!(old.everything(), before);
    assert_eq!(backups.finish_restore(&lease).expect("start"), None);
}

#[test]
fn an_update_that_fails_puts_everything_back_but_the_prices() {
    let here = Computer::new();
    here.database("journal.sqlite", "before");
    here.write("master_password", "key");
    here.write("ticks.duckdb", "prices");
    let lease = WorkspaceLease::acquire(&here.workspace()).expect("lease");
    let snapshot = Backups::before_update(&lease, "0.1.0").expect("snapshot");
    assert!(!snapshot.dir().join("ticks.duckdb").exists());

    here.database("journal.sqlite", "moved to a new layout");
    here.write("master_password", "changed");
    here.write("ticks.duckdb", "more prices");
    here.write("new.sqlite", "only the new version has it");
    here.write("updates/state.json", "{}");
    snapshot.restore(&lease).expect("restore");
    assert_eq!(here.note("journal.sqlite"), "before");
    assert_eq!(here.read("master_password"), "key");
    assert_eq!(here.read("ticks.duckdb"), "more prices");
    assert!(!here.has("new.sqlite"));
    assert!(here.has("updates/state.json"));
}

#[test]
fn going_back_later_keeps_the_keys_and_the_safety_records() {
    let here = Computer::new();
    here.write(
        "workspace.json",
        r#"{"theme": "old", "workspace_generation": 3}"#,
    );
    here.database("journal.sqlite", "before");
    here.database("daily_pnl_state.sqlite", "no loss yet");
    here.write("credentials.db", "one broker");
    here.write("remote/devices.json", "two phones");
    let lease = WorkspaceLease::acquire(&here.workspace()).expect("lease");
    let snapshot = Backups::before_update(&lease, "0.1.0").expect("snapshot");

    here.write(
        "workspace.json",
        r#"{"theme": "new", "workspace_generation": 9}"#,
    );
    here.database("journal.sqlite", "after");
    here.database("daily_pnl_state.sqlite", "a loss today");
    here.write("credentials.db", "two brokers");
    here.write("remote/devices.json", "one phone");
    let done = Backups::new(&here.workspace(), None)
        .restore_snapshot(&lease, &snapshot)
        .expect("restore");
    assert_eq!(here.note("journal.sqlite"), "before");
    assert_eq!(here.note("daily_pnl_state.sqlite"), "a loss today");
    assert_eq!(here.read("credentials.db"), "two brokers");
    assert_eq!(here.read("remote/devices.json"), "one phone");
    assert!(here.read("workspace.json").contains("old"));
    assert!(done.replaced_dir.is_some());
}
