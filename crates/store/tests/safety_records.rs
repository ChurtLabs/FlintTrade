//! The audit chain and the emergency journal against files today's Python
//! wrote (`scripts/record_store_fixtures/safety_records.py`), and one of
//! each written here for Python to read
//! (`packages/services/engine/tests/test_rust_safety_records.py`).

use std::fs;
use std::path::{Path, PathBuf};

use flinttrade_core::ist::IstDateTime;
use flinttrade_store::audit_chain::GENESIS_HASH;
use flinttrade_store::databases::{identify, schema};
use flinttrade_store::emergency_journal::{
    EMERGENCY_JOURNAL_FILE, EVERY_ACCOUNT, EmergencySource, IntentState, MANUAL_SESSION, NewIntent,
    reason_hash,
};
use flinttrade_store::pyjson::Value;
use flinttrade_store::{AuditChain, AuditError, EmergencyJournal, EmergencyJournalError};
use rusqlite::Connection;
use time::macros::{date, time};

const ACCOUNT: &str = "dhan:1100223344";
const OTHER: &str = "upstox:UP7781";
const EXIT: &str = "exit_all_positions";
const CANCEL: &str = "cancel_all_orders";

fn fixtures(writer: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/safety_records")
        .join(writer)
}

fn copied(writer: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("dir");
    for entry in fs::read_dir(fixtures(writer)).expect("fixtures") {
        let path = entry.expect("entry").path();
        fs::copy(&path, dir.path().join(path.file_name().expect("name"))).expect("copy");
    }
    dir
}

fn on(day: time::Date) -> impl FnOnce() -> time::OffsetDateTime {
    move || IstDateTime::new(day, time!(10:30)).as_offset()
}

fn reason(text: &str) -> Vec<(String, Value)> {
    vec![("reason".to_owned(), Value::Str(text.to_owned()))]
}

fn lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .expect("read")
        .lines()
        .map(str::to_owned)
        .collect()
}

// ---------------------------------------------------------------------------
// The audit chain
// ---------------------------------------------------------------------------

#[test]
fn a_chain_python_wrote_holds_here_and_goes_on() {
    let dir = copied("python");
    let chain = AuditChain::at(dir.path());
    let report = chain.verify().expect("verify");
    assert_eq!(report.broken, None);
    assert_eq!(
        report.checked, 5,
        "the record from before the chain is not one"
    );
    assert!(report.anchored_at_genesis);

    let newest = dir.path().join("audit_2026-12-26.jsonl");
    let last = lines(&newest).pop().expect("last");
    let hash = chain
        .append_with(
            "KILL_SWITCH_ACTIVATED",
            reason("again"),
            on(date!(2026 - 12 - 26)),
        )
        .expect("append");
    let written = lines(&newest).pop().expect("written");
    let previous = flinttrade_store::pyjson::parse(&last).expect("json");
    assert_eq!(
        written,
        format!(
            r#"{{"ts": "2026-12-26T10:30:00+05:30", "event_type": "KILL_SWITCH_ACTIVATED", "reason": "again", "seq": 5, "prev_hash": "{}", "hash": "{hash}"}}"#,
            previous.get("hash").and_then(Value::as_str).expect("hash")
        )
    );
    assert_eq!(chain.verify().expect("verify").checked, 6);
}

#[test]
fn a_day_reads_on_its_own_whoever_wrote_it() {
    let dir = copied("python");
    let chain = AuditChain::at(dir.path());
    let mut read = 0;
    let mut day = date!(2026 - 09 - 01);
    while day < date!(2027 - 01 - 01) {
        read += chain.day(day).expect("day").len();
        day = day.next_day().expect("next");
    }
    // The compressed days and the record from before the chain too.
    assert_eq!(read, 6);

    // What a crash left half written is no record yet.
    let newest = dir.path().join("audit_2026-12-26.jsonl");
    let whole = chain.day(date!(2026 - 12 - 26)).expect("day").len();
    let mut text = fs::read_to_string(&newest).expect("read");
    text.push_str(r#"{"ts": "2026-"#);
    fs::write(&newest, &text).expect("write");
    let torn = chain.day(date!(2026 - 12 - 26)).expect("day");
    assert_eq!(torn.len(), whole);

    // A whole line that does not read is a fault, not a quiet day.
    fs::write(&newest, text + "\n").expect("write");
    assert!(matches!(
        chain.day(date!(2026 - 12 - 26)),
        Err(AuditError::Io(_))
    ));

    // Reading makes nothing.
    let nowhere = dir.path().join("nowhere");
    let none = AuditChain::at(&nowhere).day(date!(2026 - 12 - 26));
    assert!(none.expect("none").is_empty());
    assert!(!nowhere.exists());
}

#[test]
fn a_new_log_starts_at_the_first_record_and_runs_on_across_days() {
    let dir = tempfile::tempdir().expect("dir");
    let chain = AuditChain::at(dir.path().join("archive/audit"));
    let first = chain
        .append_with("ONE", Vec::new(), on(date!(2026 - 12 - 24)))
        .expect("first");
    chain
        .append_with("TWO", Vec::new(), on(date!(2026 - 12 - 26)))
        .expect("second");
    let path = chain.dir().join("audit_2026-12-24.jsonl");
    assert!(lines(&path)[0].contains(GENESIS_HASH));
    assert!(lines(&chain.dir().join("audit_2026-12-26.jsonl"))[0].contains(&first));
    let report = chain.verify().expect("verify");
    assert_eq!((report.checked, report.anchored_at_genesis), (2, true));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = fs::metadata(&path).expect("meta").permissions().mode();
        assert_eq!(mode & 0o077, 0, "private to the user");
    }

    assert!(matches!(
        chain.append_with("BACK", Vec::new(), on(date!(2026 - 12 - 25))),
        Err(AuditError::LaterDay(_))
    ));
    assert!(matches!(
        chain.append("SEALED", vec![("seq".to_owned(), Value::int(9))]),
        Err(AuditError::Field(_))
    ));
    assert_eq!(chain.verify().expect("verify").checked, 2);
}

#[test]
fn nothing_is_written_behind_a_break() {
    let day = "audit_2026-12-26.jsonl";
    type Edit = fn(&mut Vec<String>);
    let edits: [(&str, Edit); 4] = [
        ("does not match its hash", |l| {
            l[0] = l[0].replace("flash crash", "a quiet day");
        }),
        ("does not link", |l| {
            l.remove(0);
        }),
        ("missing its hash", |l| l.insert(1, "{}".to_owned())),
        ("invalid JSON", |l| l.push("{".to_owned())),
    ];
    for (reason, edit) in edits {
        let dir = copied("python");
        let path = dir.path().join(day);
        let mut records = lines(&path);
        edit(&mut records);
        fs::write(&path, records.join("\n") + "\n").expect("write");
        let before = fs::read(&path).expect("read");
        let chain = AuditChain::at(dir.path());
        let broken = chain.verify().expect("verify").broken.expect(reason);
        assert!(broken.reason.contains(reason), "{}", broken.reason);
        assert_eq!(broken.file, day);
        assert!(matches!(
            chain.append_with("NEXT", Vec::new(), on(date!(2026 - 12 - 26))),
            Err(AuditError::Broken(found)) if found == broken
        ));
        assert_eq!(fs::read(&path).expect("read"), before, "{reason}");
    }

    // A compressed day that is damaged is a break too.
    let dir = copied("python");
    fs::write(dir.path().join("audit_2026-09-01.jsonl.gz"), b"not gzip").expect("write");
    let broken = AuditChain::at(dir.path()).verify().expect("verify").broken;
    assert_eq!(broken.expect("break").line, None);
}

#[test]
fn a_half_written_last_line_is_dropped_and_the_records_kept() {
    let dir = copied("python");
    let path = dir.path().join("audit_2026-12-26.jsonl");
    let whole = fs::read_to_string(&path).expect("read");
    fs::write(
        &path,
        format!("{whole}{{\"ts\": \"2026-{}", "x".repeat(9000)),
    )
    .expect("tear");
    let chain = AuditChain::at(dir.path());
    chain
        .append_with("NEXT", Vec::new(), on(date!(2026 - 12 - 26)))
        .expect("append");
    assert!(fs::read_to_string(&path).expect("read").starts_with(&whole));
    assert_eq!(chain.verify().expect("verify").checked, 6);
}

#[test]
fn writers_at_the_same_time_make_one_chain() {
    let dir = tempfile::tempdir().expect("dir");
    std::thread::scope(|scope| {
        for writer in 0..4 {
            let chain = AuditChain::at(dir.path());
            scope.spawn(move || {
                for _ in 0..5 {
                    chain
                        .append(&format!("WRITER_{writer}"), Vec::new())
                        .expect("append");
                }
            });
        }
    });
    let report = AuditChain::at(dir.path()).verify().expect("verify");
    assert_eq!((report.checked, report.broken), (20, None));
}

// ---------------------------------------------------------------------------
// The emergency journal
// ---------------------------------------------------------------------------

fn exit(source: EmergencySource, scope: &str) -> NewIntent {
    NewIntent {
        source,
        selector: ACCOUNT.to_owned(),
        parent_verb: EXIT.to_owned(),
        verb: "place_reducing_order".to_owned(),
        payload_hash: reason_hash(scope),
        scope: scope.to_owned(),
        target_order_id: String::new(),
        exit_tag: "FTE-1".to_owned(),
    }
}

fn conflict<T: std::fmt::Debug>(result: Result<T, EmergencyJournalError>) -> bool {
    matches!(result, Err(EmergencyJournalError::Conflict(_)))
}

#[test]
fn a_journal_python_wrote_reads_here() {
    let dir = copied("python");
    let journal = EmergencyJournal::new(dir.path());
    journal.check().expect("check");
    let latches = journal.all_active().expect("latches");
    assert_eq!(latches.len(), 1, "the daily-loss latch was settled");
    let latch = &latches[0];
    assert_eq!(latch.source, EmergencySource::L5);
    assert_eq!(latch.selector, EVERY_ACCOUNT);
    assert_eq!(latch.session_key, MANUAL_SESSION);
    assert_eq!(latch.revision, 2);
    assert_eq!(latch.affected, [ACCOUNT, OTHER]);

    let open = journal
        .unresolved(ACCOUNT, &[CANCEL, EXIT], None)
        .expect("open");
    let states: Vec<_> = open.iter().map(|intent| intent.state).collect();
    assert_eq!(
        states,
        [
            IntentState::Reserved,
            IntentState::OutcomeUnknown,
            IntentState::Acknowledged
        ]
    );
    assert_eq!(open[0].write.target_order_id, "101");
    assert_eq!(
        open[2].broker_order_ids,
        ["250313000123460", "250313000123461"]
    );
    assert!(open.iter().all(|i| i.episode_id == Some(latch.id)));
    assert!(conflict(journal.deactivate(latch)), "its writes are open");

    // Read back and settled here, the latch then ends.
    let ids: Vec<i64> = open.iter().map(|intent| intent.id).collect();
    let settle = |ids: &[i64]| {
        journal
            .settle(ACCOUNT, &[CANCEL, EXIT], EmergencySource::L5, ids)
            .expect("settle")
    };
    assert!(!settle(&ids[1..]), "not the writes that were read back");
    assert!(settle(&ids));
    journal.deactivate(latch).expect("ends");
    assert!(journal.all_active().expect("latches").is_empty());
}

#[test]
fn a_new_journal_has_exactly_pythons_schema() {
    let dir = tempfile::tempdir().expect("dir");
    EmergencyJournal::new(dir.path()).check().expect("made");
    let path = dir.path().join(EMERGENCY_JOURNAL_FILE);
    let db = Connection::open(&path).expect("open");
    let known = identify(EMERGENCY_JOURNAL_FILE).expect("known");
    assert_eq!(schema(&db).expect("schema"), known.schema);
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(Some(version), known.user_version);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = fs::metadata(&path).expect("meta").permissions().mode();
        assert_eq!(mode & 0o077, 0, "private to the user");
    }
}

#[test]
fn a_latch_blocks_its_accounts_until_it_is_ended_as_it_was_read() {
    let dir = tempfile::tempdir().expect("dir");
    let journal = EmergencyJournal::new(dir.path());
    let (l5, mtm) = (EmergencySource::L5, EmergencySource::Mtm);
    let (latch, new) = journal
        .activate(l5, EVERY_ACCOUNT, MANUAL_SESSION, "flash crash")
        .expect("latch");
    assert!(new);
    // A second press keeps the same latch, and it outlives the process.
    let again = EmergencyJournal::new(dir.path())
        .activate(l5, EVERY_ACCOUNT, MANUAL_SESSION, "other")
        .expect("again");
    assert_eq!(again, (latch.clone(), false));
    assert!(journal.blocks(l5, ACCOUNT).expect("blocks"));
    assert!(!journal.blocks(mtm, ACCOUNT).expect("blocks"));

    let updated = journal
        .add_targets(&latch, &[ACCOUNT.to_owned()])
        .expect("targets");
    assert_eq!(updated.affected, [ACCOUNT]);
    assert_eq!(
        journal
            .add_targets(&updated, &[ACCOUNT.to_owned()])
            .expect("same"),
        updated
    );
    assert!(conflict(journal.add_targets(&latch, &[OTHER.to_owned()])));
    assert!(conflict(journal.deactivate(&latch)), "it changed since");
    journal.deactivate(&updated).expect("ends");
    assert!(conflict(journal.deactivate(&updated)), "only once");
    assert!(!journal.blocks(l5, ACCOUNT).expect("blocks"));

    // The daily-loss latch is on one account and moves on to a later day.
    let day = |key| journal.activate(mtm, ACCOUNT, key, "loss").expect("mtm").0;
    let first = day("2026-12-24");
    assert_eq!(day("2026-12-23"), first);
    let later = day("2026-12-26");
    assert_eq!((later.id, later.revision), (first.id, 2));
    assert_eq!(later.session_key, "2026-12-26");
    assert!(journal.blocks(mtm, ACCOUNT).expect("blocks"));
    assert!(!journal.blocks(mtm, OTHER).expect("blocks"));
    for (source, selector, key) in [
        (mtm, EVERY_ACCOUNT, "2026-12-26"),
        (mtm, ACCOUNT, "today"),
        (l5, "dhan", MANUAL_SESSION),
        (EmergencySource::Adhoc, ACCOUNT, MANUAL_SESSION),
    ] {
        assert!(matches!(
            journal.activate(source, selector, key, ""),
            Err(EmergencyJournalError::Invalid(_))
        ));
    }
}

#[test]
fn a_write_is_kept_once_and_never_sent_again() {
    let dir = tempfile::tempdir().expect("dir");
    let journal = EmergencyJournal::new(dir.path());
    let l5 = EmergencySource::L5;
    let write = exit(l5, "position:RELIANCE");
    assert!(conflict(journal.reserve(&write)), "no latch yet");
    journal
        .activate(l5, EVERY_ACCOUNT, MANUAL_SESSION, "test")
        .expect("latch");
    let (kept, new) = journal.reserve(&write).expect("reserve");
    assert!(new);
    assert_eq!(kept.write, write);

    // Lost on the way: it stays, and a second try finds it.
    journal.mark_unknown(kept.id).expect("unknown");
    journal.release(kept.id).expect("release");
    let (found, new) = journal.reserve(&write).expect("again");
    assert!(!new);
    assert_eq!(
        (found.id, found.state),
        (kept.id, IntentState::OutcomeUnknown)
    );
    journal
        .acknowledge(kept.id, &["42".to_owned()])
        .expect("answered");
    assert!(matches!(
        journal.acknowledge(kept.id, &["4 2".to_owned()]),
        Err(EmergencyJournalError::Invalid(_))
    ));
    assert!(
        journal
            .settle(ACCOUNT, &[EXIT], l5, &[kept.id])
            .expect("settle")
    );
    assert!(conflict(journal.mark_unknown(kept.id)), "it is closed");

    // One that was certainly never sent is forgotten, and may be tried again.
    let (unsent, _) = journal.reserve(&write).expect("reserve");
    journal.release(unsent.id).expect("release");
    assert!(journal.reserve(&write).expect("again").1);
}

#[test]
fn an_older_or_damaged_journal_is_refused_and_left_alone() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join(EMERGENCY_JOURNAL_FILE);
    Connection::open(&path)
        .expect("open")
        .execute_batch("CREATE TABLE emergency_intents (intent_id INTEGER PRIMARY KEY)")
        .expect("older");
    let journal = EmergencyJournal::new(dir.path());
    assert!(matches!(
        journal.blocks(EmergencySource::L5, ACCOUNT),
        Err(EmergencyJournalError::Unusable(_))
    ));
    fs::write(&path, b"not a database at all").expect("damage");
    assert!(journal.all_active().is_err());
    assert_eq!(fs::read(&path).expect("read"), b"not a database at all");
}

// ---------------------------------------------------------------------------
// For Python to read
// ---------------------------------------------------------------------------

#[test]
fn files_written_here_are_kept_for_python() {
    if std::env::var_os("FLINTTRADE_RECORD_FIXTURES").is_some() {
        let dir = tempfile::tempdir().expect("dir");
        let chain = AuditChain::at(dir.path());
        let detail = Value::Array(vec![
            Value::Float(1e-7),
            Value::Float(f64::NAN),
            Value::Null,
            Value::Str("₹ \" \\ \u{1} \u{7f} 😀".to_owned()),
        ]);
        chain
            .append_with(
                "DETAIL",
                vec![("detail".to_owned(), detail)],
                on(date!(2026 - 12 - 24)),
            )
            .expect("append");
        chain
            .append_with(
                "KILL_SWITCH_ACTIVATED",
                reason("flash crash"),
                on(date!(2026 - 12 - 26)),
            )
            .expect("append");
        let journal = EmergencyJournal::new(dir.path());
        let l5 = EmergencySource::L5;
        let (latch, _) = journal
            .activate(l5, EVERY_ACCOUNT, MANUAL_SESSION, "flash crash")
            .expect("latch");
        journal
            .add_targets(&latch, &[ACCOUNT.to_owned()])
            .expect("targets");
        let (kept, _) = journal
            .reserve(&exit(l5, "position:RELIANCE"))
            .expect("reserve");
        journal
            .acknowledge(kept.id, &["42".to_owned()])
            .expect("answered");
        Connection::open(dir.path().join(EMERGENCY_JOURNAL_FILE))
            .expect("open")
            .execute_batch("PRAGMA journal_mode = DELETE")
            .expect("one file");
        let out = fixtures("rust");
        fs::create_dir_all(&out).expect("out");
        for name in [
            "audit_2026-12-24.jsonl",
            "audit_2026-12-26.jsonl",
            EMERGENCY_JOURNAL_FILE,
        ] {
            fs::copy(dir.path().join(name), out.join(name)).expect("copy");
        }
    }
    let dir = copied("rust");
    let report = AuditChain::at(dir.path()).verify().expect("verify");
    assert_eq!((report.checked, report.broken), (2, None));
    let open = EmergencyJournal::new(dir.path())
        .unresolved(ACCOUNT, &[EXIT], Some(EmergencySource::L5))
        .expect("open");
    assert_eq!(open.len(), 1);
}
