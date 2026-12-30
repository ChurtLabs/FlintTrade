//! Broker account changes against workspaces today's Python stopped half way
//! (`scripts/record_store_fixtures/accounts.py`): recovery leaves the same
//! settings text and the same ledger rows, byte for byte. Then whole changes
//! made here, and what each refuses.

use std::fs;
use std::path::{Path, PathBuf};

use flinttrade_store::audit_chain::AuditChain;
use flinttrade_store::broker_accounts::{
    Actor, Kind, Request, Settings, SignInOutcome, SignedIn, Stage, begin_settings,
};
use flinttrade_store::pyjson::{self, Style, Value};
use flinttrade_store::vault::{BrokerSelector, Opened, Vault, VaultError};
use flinttrade_store::{BrokerAccounts, BrokerAccountsError, Workspace, WorkspaceLease};
use rusqlite::Connection;
use rusqlite::types::ValueRef;
use serde_json::{Value as Json, json};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/accounts")
}

fn recorded() -> Json {
    let text = fs::read_to_string(fixtures().join("expected.json")).expect("expected.json");
    serde_json::from_str(&text).expect("json")
}

/// The password the recorders encrypt with.
fn password() -> String {
    let path = fixtures().with_file_name("vault").join("expected.json");
    let all: Json = serde_json::from_str(&fs::read_to_string(path).expect("read")).expect("json");
    all["password"].as_str().expect("password").to_owned()
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("chmod");
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) {}

/// A private copy of a recorded workspace, opened.
struct Sample {
    dir: tempfile::TempDir,
    lease: WorkspaceLease,
    vault: Vault,
    opened: Opened,
}

fn sample(name: &str, vault_file: &str) -> Sample {
    let dir = tempfile::tempdir().expect("dir");
    set_mode(dir.path(), 0o700);
    for (from, to) in [
        (vault_file, "credentials.db"),
        ("workspace.json", "workspace.json"),
    ] {
        fs::copy(fixtures().join(name).join(from), dir.path().join(to)).expect("copy");
        set_mode(&dir.path().join(to), 0o600);
    }
    open(dir)
}

fn open(dir: tempfile::TempDir) -> Sample {
    let lease =
        WorkspaceLease::acquire(&Workspace::at(dir.path()).expect("workspace")).expect("lease");
    let (vault, opened) = Vault::open(&lease, &password()).expect("vault");
    Sample {
        dir,
        lease,
        vault,
        opened,
    }
}

impl Sample {
    fn accounts(&self) -> BrokerAccounts<'_> {
        BrokerAccounts::open(&self.vault, &self.lease).expect("accounts")
    }

    fn settings_text(&self) -> String {
        fs::read_to_string(self.dir.path().join("workspace.json")).expect("settings")
    }

    fn sql(&self, statement: &str) {
        Connection::open(self.dir.path().join("credentials.db"))
            .expect("open")
            .execute_batch(statement)
            .expect("sql");
    }

    /// Every row of the ledger, as the recorder writes them.
    fn ledger(&self) -> Json {
        let db = Connection::open(self.dir.path().join("credentials.db")).expect("open");
        let mut tables = serde_json::Map::new();
        for table in [
            "account_store_head",
            "account_operations",
            "account_audit_outbox",
        ] {
            let mut statement = db
                .prepare(&format!("SELECT * FROM {table} ORDER BY rowid"))
                .expect("select");
            let columns = statement.column_count();
            let rows: Vec<Json> = statement
                .query_map([], |row| {
                    (0..columns)
                        .map(|index| {
                            Ok(match row.get_ref(index)? {
                                ValueRef::Null => Json::Null,
                                ValueRef::Integer(number) => json!(number),
                                ValueRef::Text(text) => json!(std::str::from_utf8(text).unwrap()),
                                ValueRef::Blob(bytes) => {
                                    json!(data_encoding::BASE64.encode(bytes))
                                }
                                ValueRef::Real(_) => panic!("no real values"),
                            })
                        })
                        .collect::<rusqlite::Result<Vec<Json>>>()
                        .map(Json::Array)
                })
                .expect("rows")
                .collect::<Result<_, _>>()
                .expect("row");
            tables.insert(table.to_owned(), Json::Array(rows));
        }
        Json::Object(tables)
    }
}

fn value(json: &Json) -> Value {
    pyjson::parse(&json.to_string()).expect("value")
}

fn plain(value: &Value) -> Json {
    serde_json::from_str(&pyjson::dumps(value, Style::DEFAULT)).expect("json")
}

fn brokers(settings: &Settings) -> Json {
    plain(settings.value().get("brokers").expect("brokers"))
}

fn selector(adapter: &str, account: &str) -> BrokerSelector {
    BrokerSelector::new(adapter, account).expect("selector")
}

fn main_account() -> BrokerSelector {
    selector("dhan", "SAMPLE-1")
}

/// A fresh version-4 UUID.
fn new_id() -> String {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).expect("random");
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = data_encoding::HEXLOWER.encode(&bytes);
    [
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    ]
    .join("-")
}

/// A request made against the workspace as it is now.
fn request(sample: &Sample, kind: Kind, selector: &BrokerSelector) -> Request {
    let settings = sample.accounts().settings().expect("settings");
    Request {
        operation_id: new_id(),
        kind,
        selector: selector.clone(),
        actor: Actor {
            actor: "sample-operator".to_owned(),
            session_binding: format!("session:{}", "b2".repeat(32)),
        },
        expected_workspace: settings.revision().clone(),
        expected_brokers: settings.brokers_revision().clone(),
        expected_credential: sample
            .vault
            .selector_state(selector)
            .expect("state")
            .version,
        label: "Sample ₹".to_owned(),
        credentials: (kind != Kind::Remove).then(|| value(&json!({"token": "given"}))),
        data_roles: Vec::new(),
    }
}

/// Runs a whole change and answers the id of its operation.
fn change(sample: &Sample, request: &Request, read_only: bool) -> String {
    let accounts = sample.accounts();
    let id = &request.operation_id;
    accounts.admit(request).expect("admit");
    let kept = value(&json!({"token": "kept-₹"}));
    if request.kind == Kind::Remove {
        accounts.plan(id, None).expect("plan");
    } else {
        accounts.start_sign_in(id).expect("start");
        let signed_in = SignedIn {
            credentials: &kept,
            read_only,
        };
        accounts.plan(id, Some(signed_in)).expect("plan");
    }
    let receipt = accounts.commit(id).expect("commit");
    assert_eq!(receipt.state, Stage::Committed);
    assert_eq!(accounts.commit(id).expect("again"), receipt);
    accounts.release(id).expect("release");
    id.clone()
}

/// A workspace just put under the ledger, with no account.
fn enrolled() -> Sample {
    let sample = sample("enrolment-begun", "credentials.db");
    sample.accounts().enrol().expect("enrol");
    sample
}

#[test]
fn recovery_leaves_what_pythons_leaves() {
    let all = recorded();
    std::thread::scope(|scope| {
        for (name, want) in all["recovered"].as_object().expect("cases") {
            scope.spawn(|| recovers(name, want));
        }
    });
}

fn recovers(name: &str, want: &Json) {
    let sample = sample(name, "credentials.db");
    assert_eq!(sample.opened, Opened::Current, "{name}");
    let accounts = sample.accounts();
    match accounts.recover() {
        Ok(receipt) => {
            let want = want
                .get("receipt")
                .unwrap_or_else(|| panic!("{name} is refused"));
            assert_eq!(receipt.is_none(), want.is_null(), "{name}");
            if let Some(receipt) = receipt {
                assert_eq!(want["state"], receipt.state.code(), "{name}");
                assert_eq!(want["reason"], json!(receipt.reason), "{name}");
            }
        }
        Err(error) => assert_eq!(want["refused"], error.code(), "{name}"),
    }
    assert_eq!(json!(sample.settings_text()), want["settings"], "{name}");
    assert_eq!(sample.ledger(), want["ledger"], "{name}");
    let credentials = match sample.vault.credentials(&main_account()) {
        Ok(credentials) => plain(&credentials),
        Err(VaultError::NotFound) => Json::Null,
        Err(error) => panic!("{name}: {error:?}"),
    };
    assert_eq!(credentials, want["credentials"], "{name}");
    // Doing it again changes nothing more.
    let _ = accounts.recover();
    assert_eq!(sample.ledger(), want["ledger"], "{name}");
}

#[test]
fn an_older_ledger_is_upgraded_as_python_upgrades_it() {
    let sample = sample("settled", "v3.db");
    assert!(matches!(sample.opened, Opened::Migrated { from: 3, .. }));
    assert_eq!(sample.ledger(), recorded()["upgraded"]);
    sample.accounts().settings().expect("coherent");
}

#[test]
fn an_older_ledger_that_was_edited_is_not_upgraded() {
    let dir = tempfile::tempdir().expect("dir");
    set_mode(dir.path(), 0o700);
    let path = dir.path().join("credentials.db");
    fs::copy(fixtures().join("settled/v3.db"), &path).expect("copy");
    set_mode(&path, 0o600);
    Connection::open(&path)
        .expect("open")
        .execute_batch(
            "UPDATE account_operations SET request_mac=(SELECT max(mac) FROM account_operations);
             PRAGMA wal_checkpoint(TRUNCATE);",
        )
        .expect("edit");
    let before = fs::read(&path).expect("read");
    let lease =
        WorkspaceLease::acquire(&Workspace::at(dir.path()).expect("workspace")).expect("lease");
    let opened = Vault::open(&lease, &password());
    assert!(matches!(opened, Err(VaultError::Ledger)));
    assert_eq!(fs::read(&path).expect("read"), before);
}

#[test]
fn an_account_is_added_used_signed_in_again_and_removed() {
    let sample = enrolled();
    let account = main_account();
    let before = brokers(&sample.accounts().settings().expect("settings"));

    let mut connect = request(&sample, Kind::Connect, &account);
    connect.data_roles = vec!["quote".to_owned()];
    change(&sample, &connect, false);
    let settings = sample.accounts().settings().expect("settings");
    let mut want = before.clone();
    want["registered"]
        .as_array_mut()
        .expect("list")
        .push(json!("dhan:SAMPLE-1"));
    want["data"]["quote"] = json!("dhan:SAMPLE-1");
    assert_eq!(brokers(&settings), want, "registered, and nothing more");
    let held = sample
        .vault
        .account(&account)
        .expect("read")
        .expect("there");
    assert_eq!(
        (held.label.as_str(), held.version.generation),
        ("Sample ₹", 1)
    );
    assert_eq!(
        plain(&sample.vault.credentials(&account).expect("credentials")),
        json!({"token": "kept-₹"})
    );

    // Credentials alone leave the broker section's revision as it was.
    let revision = settings.brokers_revision().clone();
    change(&sample, &request(&sample, Kind::Rotate, &account), false);
    change(&sample, &request(&sample, Kind::Reconnect, &account), true);
    let settings = sample.accounts().settings().expect("settings");
    assert_eq!(*settings.brokers_revision(), revision);
    assert_eq!(brokers(&settings), want);

    change(&sample, &request(&sample, Kind::Remove, &account), false);
    let settings = sample.accounts().settings().expect("settings");
    assert_eq!(brokers(&settings), before);
    assert_eq!(settings.brokers_revision().generation, 3);
    assert!(sample.vault.account(&account).expect("read").is_none());
}

#[test]
fn a_change_needs_what_it_saw_and_waits_for_the_one_before_it() {
    let sample = enrolled();
    let accounts = sample.accounts();
    let account = main_account();
    let connect = request(&sample, Kind::Connect, &account);

    for kind in [Kind::Reconnect, Kind::Rotate, Kind::Remove] {
        let none = request(&sample, kind, &account);
        let refused = accounts.admit(&none);
        assert!(matches!(refused, Err(BrokerAccountsError::Conflict)));
    }
    let mut stale = connect.clone();
    stale.expected_workspace.generation += 1;
    assert!(matches!(
        accounts.admit(&stale),
        Err(BrokerAccountsError::Workspace)
    ));
    let mut stale = connect.clone();
    stale.expected_credential.generation = 1;
    assert!(matches!(
        accounts.admit(&stale),
        Err(BrokerAccountsError::Vault(VaultError::Stale))
    ));

    let admitted = accounts.admit(&connect).expect("admit");
    assert_eq!(admitted.stage, Stage::Admitted);
    assert_eq!(admitted.request.credentials, None, "kept apart, encrypted");
    assert_eq!(accounts.admit(&connect).expect("again"), admitted);
    let mut other = connect.clone();
    other.credentials = Some(value(&json!({"token": "another"})));
    assert!(matches!(
        accounts.admit(&other),
        Err(BrokerAccountsError::Conflict)
    ));
    let second = request(&sample, Kind::Connect, &selector("upstox", "SAMPLE-2"));
    assert!(matches!(
        accounts.admit(&second),
        Err(BrokerAccountsError::Conflict)
    ));
    let id = &connect.operation_id;
    assert!(accounts.release(id).is_err(), "not over");
    assert!(accounts.commit(id).is_err(), "nothing planned");

    let receipt = accounts
        .reject(id, "authentication_rejected")
        .expect("reject");
    assert_eq!(receipt.state, Stage::Rejected);
    assert_eq!(
        accounts.sign_in_outcome(&account).expect("read"),
        Some(SignInOutcome::Rejected)
    );
    accounts.release(id).expect("release");
    assert_eq!(accounts.active().expect("read"), None);
    accounts.admit(&second).expect("the next one");
}

#[test]
fn a_request_that_is_not_well_formed_is_refused() {
    let sample = enrolled();
    let good = request(&sample, Kind::Connect, &main_account());
    let refused = |change: &dyn Fn(&mut Request)| {
        let mut request = good.clone();
        change(&mut request);
        let refused = sample.accounts().admit(&request);
        assert!(
            matches!(refused, Err(BrokerAccountsError::Contract)),
            "{refused:?}"
        );
    };
    refused(&|request| request.operation_id = "one".to_owned());
    refused(&|request| request.actor.actor = "two words".to_owned());
    refused(&|request| request.actor.session_binding = "session:short".to_owned());
    refused(&|request| request.label = "x".repeat(257));
    refused(&|request| request.data_roles = vec!["orders".to_owned()]);
    refused(&|request| request.data_roles = vec!["quote".to_owned(); 2]);
    refused(&|request| request.credentials = Some(Value::Null));
    refused(&|request| request.credentials = Some(value(&json!({"token": "x".repeat(70_000)}))));
    refused(&|request| {
        request.kind = Kind::Rotate;
        request.data_roles = vec!["quote".to_owned()];
    });
    refused(&|request| request.kind = Kind::Remove);
    assert!(!format!("{good:?}").contains("given"), "no credentials");
}

#[test]
fn an_unknown_sign_in_holds_its_account_until_a_fresh_one() {
    let sample = enrolled();
    let account = main_account();
    change(&sample, &request(&sample, Kind::Connect, &account), false);
    let accounts = sample.accounts();
    let rotate = request(&sample, Kind::Rotate, &account);
    accounts.admit(&rotate).expect("admit");
    accounts.start_sign_in(&rotate.operation_id).expect("start");
    let receipt = accounts
        .abandon(&rotate.operation_id, "caller_cancelled")
        .expect("abandon");
    assert_eq!(receipt.state, Stage::AuthenticationUnknown);
    assert!(accounts.release(&rotate.operation_id).is_err());
    accounts
        .release_unconfirmed(&rotate.operation_id)
        .expect("release");
    assert_eq!(
        accounts.sign_in_outcome(&account).expect("read"),
        Some(SignInOutcome::Unconfirmed)
    );
    let refused = accounts.admit(&request(&sample, Kind::Rotate, &account));
    assert!(matches!(refused, Err(BrokerAccountsError::Conflict)));
    change(&sample, &request(&sample, Kind::Reconnect, &account), false);
    assert_eq!(accounts.sign_in_outcome(&account).expect("read"), None);
}

#[test]
fn settings_changed_behind_the_ledger_stop_everything() {
    let sample = enrolled();
    let account = main_account();
    let id = change(&sample, &request(&sample, Kind::Connect, &account), false);
    let rotate = request(&sample, Kind::Rotate, &account);
    let good = sample.settings_text();
    let path = sample.dir.path().join("workspace.json");

    let mut edited: Json = serde_json::from_str(&good).expect("json");
    edited["brokers"]["execution"]["default"] = json!("dhan:SAMPLE-1");
    fs::write(&path, edited.to_string()).expect("write");
    let accounts = sample.accounts();
    assert!(matches!(
        accounts.settings(),
        Err(BrokerAccountsError::Workspace)
    ));
    assert!(matches!(
        accounts.admit(&rotate),
        Err(BrokerAccountsError::Workspace)
    ));
    assert!(accounts.recover().is_err());
    assert!(accounts.operation(&id).expect("read").workspace_conflicted);

    fs::write(&path, &good).expect("write");
    accounts.admit(&rotate).expect("admit");
    accounts.start_sign_in(&rotate.operation_id).expect("start");
    fs::write(&path, edited.to_string()).expect("write");
    assert!(accounts.recover().is_err());
    let blocked = accounts.operation(&rotate.operation_id).expect("read");
    assert_eq!(blocked.stage, Stage::Blocked);
    fs::write(&path, &good).expect("write");
    assert!(accounts.release(&rotate.operation_id).is_err());
}

#[test]
fn other_settings_may_change_while_an_account_does() {
    let sample = enrolled();
    let accounts = sample.accounts();
    let connect = request(&sample, Kind::Connect, &main_account());
    let id = &connect.operation_id;
    accounts.admit(&connect).expect("admit");
    accounts.start_sign_in(id).expect("start");
    let kept = value(&json!({"token": "kept"}));
    accounts
        .plan(
            id,
            Some(SignedIn {
                credentials: &kept,
                read_only: false,
            }),
        )
        .expect("plan");
    let mut edited: Json = serde_json::from_str(&sample.settings_text()).expect("json");
    let generation = edited["workspace_generation"].as_i64().expect("number") + 1;
    edited["workspace_generation"] = json!(generation);
    edited["ui"]["theme"] = json!("light");
    fs::write(sample.dir.path().join("workspace.json"), edited.to_string()).expect("write");
    let receipt = accounts.commit(id).expect("commit");
    let done = receipt.committed.expect("committed");
    assert_eq!(done.workspace.generation, generation + 1);
    let settings: Json = serde_json::from_str(&sample.settings_text()).expect("json");
    assert_eq!(settings["ui"]["theme"], "light");
}

#[test]
fn an_edited_ledger_row_is_found() {
    let sample = enrolled();
    let account = main_account();
    change(&sample, &request(&sample, Kind::Connect, &account), false);
    sample.sql("UPDATE account_audit_outbox SET delivered=1;");
    assert!(matches!(
        BrokerAccounts::open(&sample.vault, &sample.lease).err(),
        Some(BrokerAccountsError::Unavailable)
    ));
}

#[test]
fn credentials_from_before_workspaces_had_an_identity_need_a_fresh_sign_in() {
    let account = main_account();
    let sample = enrolled();
    change(&sample, &request(&sample, Kind::Connect, &account), false);
    sample.sql("UPDATE credential_selector_versions SET origin='legacy_pre_workspace_authority';");
    let accounts = sample.accounts();
    for (kind, fresh) in [(Kind::Rotate, true), (Kind::Reconnect, false)] {
        let mut old = request(&sample, kind, &account);
        if !fresh {
            old.credentials = None;
        }
        let refused = accounts.admit(&old);
        assert!(matches!(refused, Err(BrokerAccountsError::Conflict)));
    }
    change(&sample, &request(&sample, Kind::Reconnect, &account), false);
    let state = sample.vault.selector_state(&account).expect("state");
    assert_eq!(state.origin.as_deref(), Some("managed"));
}

#[test]
fn finished_changes_reach_the_audit_log_once() {
    let sample = enrolled();
    let account = main_account();
    change(&sample, &request(&sample, Kind::Connect, &account), false);
    change(&sample, &request(&sample, Kind::Remove, &account), false);
    let chain = AuditChain::at(sample.dir.path().join("audit"));
    let accounts = sample.accounts();

    // One reached the log before a stop; it is not written again.
    let ledger = sample.ledger();
    let first = &ledger["account_audit_outbox"][0];
    let mut fields = match pyjson::parse(first[2].as_str().expect("body")).expect("json") {
        Value::Object(fields) => fields,
        _ => panic!("an object"),
    };
    fields.retain(|(name, _)| name != "event_id");
    let event = first[1].as_str().expect("id");
    chain
        .append_once("BROKER_ACCOUNT_MUTATION_SETTLED", event, fields)
        .expect("append");

    assert_eq!(accounts.deliver_audit(&chain).expect("deliver"), 2);
    assert_eq!(accounts.deliver_audit(&chain).expect("again"), 0);
    let report = chain.verify().expect("verify");
    assert_eq!((report.checked, report.broken), (2, None));
    let refused = chain.append_once("BROKER_ACCOUNT_MUTATION_SETTLED", event, Vec::new());
    assert!(refused.is_err(), "another event under the same id");
    for file in fs::read_dir(chain.dir()).expect("dir") {
        let text = fs::read_to_string(file.expect("entry").path()).expect("read");
        assert!(!text.contains("SAMPLE-1") && !text.contains("sample-operator"));
    }
}

/// The workspace `packages/integrations/gateway/tests/test_accounts_rust_ledger.py`
/// goes on from with today's Python. Written again when
/// `FLINTTRADE_RECORD_FIXTURES` is set; otherwise checked.
#[test]
fn the_rust_written_workspace_holds_together() {
    let target = fixtures().join("rust-written");
    if std::env::var_os("FLINTTRADE_RECORD_FIXTURES").is_some() {
        let written = enrolled();
        let account = main_account();
        change(&written, &request(&written, Kind::Connect, &account), false);
        let left = request(&written, Kind::Rotate, &account);
        let accounts = written.accounts();
        accounts.admit(&left).expect("admit");
        accounts.start_sign_in(&left.operation_id).expect("start");
        let kept = value(&json!({"token": "rotated-₹"}));
        let signed_in = SignedIn {
            credentials: &kept,
            read_only: false,
        };
        accounts
            .plan(&left.operation_id, Some(signed_in))
            .expect("plan");
        written.sql("PRAGMA wal_checkpoint(TRUNCATE);");
        fs::create_dir_all(&target).expect("mkdir");
        for name in ["credentials.db", "workspace.json"] {
            fs::copy(written.dir.path().join(name), target.join(name)).expect("copy");
        }
    }
    let sample = sample("rust-written", "credentials.db");
    let receipt = sample.accounts().recover().expect("recover");
    assert_eq!(receipt.expect("finished").state, Stage::Committed);
}

#[test]
fn a_new_account_whose_first_sign_in_got_no_answer_can_be_added_again() {
    let sample = enrolled();
    let account = main_account();
    let first = request(&sample, Kind::Connect, &account);
    let id = &first.operation_id;
    let accounts = sample.accounts();
    accounts.admit(&first).expect("admit");
    accounts.start_sign_in(id).expect("start");
    let receipt = accounts.abandon(id, "outcome_unknown").expect("abandon");
    assert_eq!(receipt.state, Stage::AuthenticationUnknown);
    accounts.release_unconfirmed(id).expect("release");

    change(&sample, &request(&sample, Kind::Connect, &account), false);
    assert!(sample.vault.account(&account).expect("read").is_some());
    assert_eq!(accounts.sign_in_outcome(&account).expect("read"), None);
}

#[test]
fn a_new_workspace_gets_settings_that_accounts_can_be_added_to() {
    let dir = tempfile::tempdir().expect("dir");
    set_mode(dir.path(), 0o700);
    let new = open(dir);
    assert!(new.accounts().settings().is_err(), "there are none yet");
    assert!(begin_settings(&new.lease).expect("written"));
    let first = new.settings_text();
    let accounts = new.accounts();
    accounts.enrol().expect("the ledger");
    let settings = accounts.settings().expect("settings");
    assert_eq!(settings.revision().generation, 2, "marked for the ledger");
    assert_eq!(settings.brokers_revision().generation, 1);

    // Settings that are there stay, whatever they hold.
    assert!(!begin_settings(&new.lease).expect("left"));
    let path = new.dir.path().join("workspace.json");
    fs::write(&path, "not settings").expect("write");
    assert!(!begin_settings(&new.lease).expect("left"));
    assert_eq!(fs::read_to_string(&path).expect("read"), "not settings");
    assert!(first.contains("\"registered\": []"));
}
