//! The Rust vault against vaults today's Python wrote: it opens each schema
//! the Python vault opens, migrates the older ones to the same rows, schema
//! and quarantine records Python produces, and decrypts every credential.
//! `scripts/record_store_fixtures/vault.py` records the fixtures.

use std::fs;
use std::path::{Path, PathBuf};

use flinttrade_store::pyjson::{self, Style, Value};
use flinttrade_store::vault::{BrokerSelector, Opened, Vault, VaultError};
use flinttrade_store::{Snapshot, Workspace, WorkspaceLease};
use rusqlite::Connection;
use rusqlite::types::ValueRef;
use serde_json::{Value as Json, json};

const PASSWORD: &str = "fixture-password-Ω";

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/vault")
}

fn expected() -> Json {
    let text = fs::read_to_string(fixtures().join("expected.json")).expect("expected.json");
    serde_json::from_str(&text).expect("expected.json parses")
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("chmod");
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) {}

/// A private workspace holding a copy of a fixture vault, and its lease.
fn workspace(fixture: Option<&str>) -> (tempfile::TempDir, WorkspaceLease) {
    let dir = tempfile::tempdir().expect("tempdir");
    set_mode(dir.path(), 0o700);
    if let Some(name) = fixture {
        let target = dir.path().join("credentials.db");
        fs::copy(fixtures().join(name), &target).expect("copy fixture");
        set_mode(&target, 0o600);
    }
    let workspace = Workspace::at(dir.path()).expect("workspace");
    let lease = WorkspaceLease::acquire(&workspace).expect("lease");
    (dir, lease)
}

fn selector(adapter: &str, account: &str) -> BrokerSelector {
    BrokerSelector::new(adapter, account).expect("selector")
}

fn to_json(value: &Value) -> Json {
    serde_json::from_str(&pyjson::dumps(value, Style::DEFAULT)).expect("json")
}

fn from_json(value: &Json) -> Value {
    pyjson::parse(&value.to_string()).expect("pyjson")
}

/// Every row of every table, as the recorder writes them.
fn dump(path: &Path) -> Json {
    let masked = [
        ("credential_vault_metadata", "vault_incarnation"),
        ("credential_quarantine", "quarantine_id"),
        ("credential_quarantine", "source_vault_incarnation"),
        ("account_store_key", "salt"),
        ("account_store_key", "encrypted_creds"),
    ];
    let db = Connection::open(path).expect("open");
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    let mut schema = Vec::new();
    let mut statement = db
        .prepare("SELECT type,name,tbl_name,sql FROM sqlite_master ORDER BY name")
        .expect("schema");
    let mut rows = statement.query([]).expect("schema rows");
    while let Some(row) = rows.next().expect("row") {
        let sql: Option<String> = row.get(3).expect("sql");
        schema.push(json!([
            row.get::<_, String>(0).unwrap(),
            row.get::<_, String>(1).unwrap(),
            row.get::<_, String>(2).unwrap(),
            sql
        ]));
    }
    let names: Vec<String> = db
        .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
        .expect("tables")
        .query_map([], |row| row.get(0))
        .expect("names")
        .map(Result::unwrap)
        .collect();
    let mut tables = serde_json::Map::new();
    for name in names {
        let mut statement = db
            .prepare(&format!("SELECT * FROM {name} ORDER BY rowid"))
            .expect("select");
        let columns: Vec<String> = statement.column_names().map(str::to_owned).collect();
        let mut out = Vec::new();
        let mut rows = statement.query([]).expect("rows");
        while let Some(row) = rows.next().expect("row") {
            let mut map = serde_json::Map::new();
            for (index, column) in columns.iter().enumerate() {
                let cell = if masked.contains(&(name.as_str(), column.as_str())) {
                    json!(["masked", null])
                } else {
                    match row.get_ref(index).expect("cell") {
                        ValueRef::Null => json!(["null", null]),
                        ValueRef::Integer(number) => json!(["integer", number]),
                        ValueRef::Text(text) => {
                            json!(["text", String::from_utf8(text.to_vec()).expect("utf-8")])
                        }
                        ValueRef::Blob(bytes) => {
                            use base64::Engine as _;
                            json!([
                                "blob",
                                base64::engine::general_purpose::STANDARD.encode(bytes)
                            ])
                        }
                        ValueRef::Real(_) => panic!("no real values in the vault"),
                    }
                };
                map.insert(column.clone(), cell);
            }
            out.push(Json::Object(map));
        }
        tables.insert(name, Json::Array(out));
    }
    json!({ "user_version": version, "schema": schema, "tables": tables })
}

fn check_against_python(name: &str) {
    let all = expected();
    let want = &all["vaults"][name];
    let (dir, lease) = workspace(Some(&format!("{name}.db")));
    let (vault, opened) =
        Vault::open(&lease, PASSWORD).unwrap_or_else(|error| panic!("{name}: {error:?}"));
    let from = want["from"].as_i64().expect("from");
    match &opened {
        Opened::Current => assert_eq!(from, 4, "{name}"),
        Opened::Migrated {
            from: found,
            snapshot,
        } => {
            assert_eq!(*found, from, "{name}");
            let snapshots = Snapshot::list(&lease).expect("snapshots");
            assert!(
                snapshots.iter().any(|item| item.name() == snapshot),
                "{name}: snapshot kept"
            );
        }
        Opened::Created => panic!("{name}: an existing vault was treated as new"),
    }
    if let Some(incarnation) = want["incarnation"].as_str() {
        assert_eq!(vault.incarnation(), incarnation, "{name}: identity kept");
    }

    let accounts: Vec<Json> = vault
        .accounts()
        .expect("accounts")
        .into_iter()
        .map(|account| {
            json!({
                "account_id": account.selector.account_id(),
                "adapter_id": account.selector.adapter_id(),
                "broker": account.broker,
                "label": account.label,
                "is_primary": account.is_primary,
                "created_at": account.created_at,
            })
        })
        .collect();
    assert_eq!(Json::Array(accounts), want["accounts"], "{name}: accounts");

    for (key, credentials) in want["credentials"].as_object().expect("credentials") {
        let (adapter, account) = key.split_once(':').expect("key");
        let found = vault
            .credentials(&selector(adapter, account))
            .expect("decrypt");
        assert_eq!(to_json(&found), *credentials, "{name}: {key}");
    }
    for (key, state) in want["states"].as_object().expect("states") {
        let (adapter, account) = key.split_once(':').expect("key");
        let found = vault
            .selector_state(&selector(adapter, account))
            .expect("state");
        assert_eq!(
            json!({
                "generation": found.version.generation,
                "present": found.present,
                "credential_present": found.credential_present,
                "setup_present": found.setup_present,
                "origin": found.origin,
            }),
            *state,
            "{name}: {key}"
        );
    }
    let mut quarantine: Vec<Json> = vault
        .quarantine()
        .expect("quarantine")
        .into_iter()
        .map(|item| json!([item.reason, item.provenance, item.row_generation]))
        .collect();
    quarantine.sort_by_key(ToString::to_string);
    let mut want_quarantine = want["quarantine"].as_array().expect("quarantine").clone();
    want_quarantine.sort_by_key(ToString::to_string);
    assert_eq!(quarantine, want_quarantine, "{name}: quarantine");

    let path = vault.path().to_path_buf();
    drop(vault);
    assert_eq!(
        dump(&path),
        want["after"],
        "{name}: every row, the schema and the quarantine records match Python's"
    );
    drop(dir);
}

#[test]
fn opens_a_current_vault_python_wrote() {
    check_against_python("v4");
}

#[test]
fn migrates_schema_three_as_python_does() {
    check_against_python("v3");
}

#[test]
fn migrates_schema_two_as_python_does() {
    check_against_python("v2");
}

#[test]
fn migrates_schema_one_and_quarantines_the_bridge_rows_as_python_does() {
    check_against_python("v1");
}

#[test]
fn migrates_a_pre_authority_vault_as_python_does() {
    check_against_python("v0");
}

#[test]
fn migrates_a_pre_authority_vault_with_adapters_as_python_does() {
    check_against_python("v0-adapter");
}

#[test]
fn a_wrong_password_migrates_nothing() {
    let (dir, lease) = workspace(Some("v2.db"));
    let path = dir.path().join("credentials.db");
    let before = fs::read(&path).expect("read");
    assert!(matches!(
        Vault::open(&lease, "not the password"),
        Err(VaultError::Unreadable)
    ));
    assert_eq!(fs::read(&path).expect("read"), before);
    assert!(
        Snapshot::list(&lease).expect("snapshots").is_empty(),
        "nothing to snapshot when nothing changes"
    );
}

#[test]
fn a_wrong_password_opens_a_current_vault_but_reads_nothing() {
    let (_dir, lease) = workspace(Some("v4.db"));
    let (vault, _) = Vault::open(&lease, "not the password").expect("open");
    assert!(matches!(
        vault.credentials(&selector("dhan", "1100223344")),
        Err(VaultError::Unreadable)
    ));
}

#[test]
fn an_enrolled_schema_three_vault_is_left_to_the_account_code() {
    let (dir, lease) = workspace(Some("v3.db"));
    let path = dir.path().join("credentials.db");
    {
        let db = Connection::open(&path).expect("open");
        db.execute_batch(&format!(
            "UPDATE credential_vault_metadata SET account_enrolled=1;
             INSERT INTO account_store_head VALUES(1,'{{}}','{}');",
            "0".repeat(64)
        ))
        .expect("enrol");
        db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .expect("checkpoint");
    }
    let before = fs::read(&path).expect("read");
    assert!(matches!(
        Vault::open(&lease, PASSWORD),
        Err(VaultError::LedgerUpgrade)
    ));
    assert_eq!(fs::read(&path).expect("read"), before);
}

#[test]
fn an_enrolled_vault_reads_but_refuses_writes() {
    let (dir, lease) = workspace(Some("v4.db"));
    let path = dir.path().join("credentials.db");
    {
        let db = Connection::open(&path).expect("open");
        db.execute_batch(&format!(
            "UPDATE credential_vault_metadata SET account_enrolled=1;
             INSERT INTO account_store_head VALUES(1,'{{}}','{}');",
            "0".repeat(64)
        ))
        .expect("enrol");
    }
    let (vault, opened) = Vault::open(&lease, PASSWORD).expect("open");
    assert_eq!(opened, Opened::Current);
    assert!(vault.account_enrolled().expect("enrolled"));
    let dhan = selector("dhan", "1100223344");
    assert!(vault.credentials(&dhan).is_ok());
    let state = vault.selector_state(&dhan).expect("state");
    let update = from_json(&json!({"access_token": "new"}));
    assert!(matches!(
        vault.update_credentials(&dhan, &update, &state.version),
        Err(VaultError::Conflict)
    ));
}

#[test]
fn writes_follow_python_versions_and_refusals() {
    let (_dir, lease) = workspace(None);
    let (vault, opened) = Vault::open(&lease, PASSWORD).expect("create");
    assert_eq!(opened, Opened::Created);
    let dhan = selector("dhan", "1100223344");
    let fresh = vault.selector_state(&dhan).expect("state");
    assert_eq!(fresh.version.generation, 0);
    assert!(!fresh.present);
    let payload = from_json(&json!({"client_id": "1100223344", "access_token": "tok"}));
    let first = vault
        .put_credentials(&dhan, "dhan", "Dhan", &payload, &fresh.version)
        .expect("put");
    assert_eq!(first.generation, 1);
    assert!(matches!(
        vault.put_credentials(&dhan, "dhan", "Dhan", &payload, &fresh.version),
        Err(VaultError::Stale)
    ));
    let other = selector("upstox", "1100223344");
    let other_state = vault.selector_state(&other).expect("state");
    assert!(matches!(
        vault.put_credentials(&other, "upstox", "Upstox", &payload, &other_state.version),
        Err(VaultError::Conflict)
    ));
    assert!(matches!(
        vault.put_credentials(&dhan, "upstox", "Dhan", &payload, &first),
        Err(VaultError::Validation)
    ));
    let bridge = selector("openalgo", "someone");
    let bridge_state = vault.selector_state(&bridge).expect("state");
    assert!(matches!(
        vault.put_credentials(&bridge, "dhan", "Bridge", &payload, &bridge_state.version),
        Err(VaultError::Validation)
    ));
    let changed = from_json(&json!({"access_token": "new", "n": [1, 2.5, null]}));
    let second = vault
        .update_credentials(&dhan, &changed, &first)
        .expect("update");
    assert_eq!(second.generation, 2);
    assert_eq!(
        to_json(&vault.credentials(&dhan).expect("read")),
        to_json(&changed)
    );
    let removed = vault.remove_selector(&dhan, &second).expect("remove");
    assert_eq!(removed.generation, 3);
    assert!(matches!(
        vault.credentials(&dhan),
        Err(VaultError::NotFound)
    ));
    assert!(vault.accounts().expect("accounts").is_empty());
}

#[cfg(unix)]
#[test]
fn files_others_can_read_are_refused() {
    let (dir, lease) = workspace(Some("v4.db"));
    set_mode(&dir.path().join("credentials.db"), 0o644);
    assert!(matches!(
        Vault::open(&lease, PASSWORD),
        Err(VaultError::HardeningRequired)
    ));
    set_mode(&dir.path().join("credentials.db"), 0o600);
    set_mode(dir.path(), 0o755);
    assert!(matches!(
        Vault::open(&lease, PASSWORD),
        Err(VaultError::HardeningRequired)
    ));
}

#[test]
fn an_empty_file_is_not_a_new_vault() {
    let (dir, lease) = workspace(None);
    let path = dir.path().join("credentials.db");
    fs::write(&path, b"").expect("empty");
    set_mode(&path, 0o600);
    assert!(matches!(
        Vault::open(&lease, PASSWORD),
        Err(VaultError::Invalid)
    ));
}

/// The vault `packages/integrations/gateway/tests/test_credentials_rust_vault.py`
/// opens with today's Python. Written again when `FLINTTRADE_RECORD_FIXTURES`
/// is set; otherwise checked.
#[test]
fn rust_written_vault_reads_back() {
    let target = fixtures().join("rust-written.db");
    let dhan = selector("dhan", "1100223344");
    let upstox = selector("upstox", "UP-77");
    let dhan_payload = from_json(
        &json!({"client_id": "1100223344", "access_token": "tok-é-₹", "nested": {"lots": [1, 2.5, null, true]}}),
    );
    let upstox_payload = pyjson::parse(r#"{"api_key": "k-1", "api_secret": "s\u0000\u001f\"\\/"}"#)
        .expect("payload");
    if std::env::var_os("FLINTTRADE_RECORD_FIXTURES").is_some() {
        let (dir, lease) = workspace(None);
        let (vault, _) = Vault::open(&lease, PASSWORD).expect("create");
        let first = vault
            .put_credentials(
                &dhan,
                "dhan",
                "Dhan main",
                &from_json(&json!({"access_token": "old"})),
                &vault.selector_state(&dhan).expect("state").version,
            )
            .expect("put");
        vault
            .update_credentials(&dhan, &dhan_payload, &first)
            .expect("update");
        vault
            .put_credentials(
                &upstox,
                "upstox",
                "Upstox ₹",
                &upstox_payload,
                &vault.selector_state(&upstox).expect("state").version,
            )
            .expect("put");
        let path = vault.path().to_path_buf();
        drop(vault);
        drop(lease);
        Connection::open(&path)
            .expect("open")
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .expect("checkpoint");
        fs::copy(&path, &target).expect("write fixture");
        drop(dir);
    }
    let (_dir, lease) = workspace(Some("rust-written.db"));
    let (vault, opened) = Vault::open(&lease, PASSWORD).expect("open");
    assert_eq!(opened, Opened::Current);
    assert_eq!(
        to_json(&vault.credentials(&dhan).expect("dhan")),
        to_json(&dhan_payload)
    );
    assert_eq!(
        to_json(&vault.credentials(&upstox).expect("upstox")),
        to_json(&upstox_payload)
    );
    assert_eq!(
        vault
            .selector_state(&dhan)
            .expect("state")
            .version
            .generation,
        2
    );
}
