//! The credential vault: what it keeps, what it refuses, and what a wrong
//! password can and cannot do.

use std::fs;
use std::path::{Path, PathBuf};

use flinttrade_store::pyjson::{self, Style, Value};
use flinttrade_store::vault::{BrokerSelector, Opened, Vault, VaultError};
use flinttrade_store::{Workspace, WorkspaceLease};
use rusqlite::Connection;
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

#[test]
fn a_vault_opens_with_every_account_and_credential_it_holds() {
    let want = expected();
    let (_dir, lease) = workspace(Some("v4.db"));
    let (vault, opened) = Vault::open(&lease, PASSWORD).expect("open");
    assert_eq!(opened, Opened::Current);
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
    assert_eq!(Json::Array(accounts), want["accounts"]);
    for (key, credentials) in want["credentials"].as_object().expect("credentials") {
        let (adapter, account) = key.split_once(':').expect("key");
        let found = vault
            .credentials(&selector(adapter, account))
            .expect("decrypt");
        assert_eq!(to_json(&found), *credentials, "{key}");
    }
}

#[test]
fn a_vault_of_another_version_or_layout_is_refused_and_left_alone() {
    for change in [
        "PRAGMA user_version=3",
        "CREATE TABLE extra (a INTEGER)",
        "DROP INDEX idx_accounts_account_id",
    ] {
        let (dir, lease) = workspace(Some("v4.db"));
        let path = dir.path().join("credentials.db");
        Connection::open(&path)
            .expect("open")
            .execute_batch(&format!("{change}; PRAGMA wal_checkpoint(TRUNCATE)"))
            .expect("change");
        let before = fs::read(&path).expect("read");
        assert!(
            matches!(Vault::open(&lease, PASSWORD), Err(VaultError::Invalid)),
            "{change}"
        );
        assert_eq!(fs::read(&path).expect("read"), before, "{change}");
    }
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
fn writes_name_the_generation_they_change() {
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

#[test]
fn what_is_written_reads_back_after_opening_again() {
    let dhan = selector("dhan", "1100223344");
    let upstox = selector("upstox", "UP-77");
    let dhan_payload = from_json(
        &json!({"client_id": "1100223344", "access_token": "tok-é-₹", "nested": {"lots": [1, 2.5, null, true]}}),
    );
    let upstox_payload = pyjson::parse(r#"{"api_key": "k-1", "api_secret": "s\u0000\u001f\"\\/"}"#)
        .expect("payload");
    let (_dir, lease) = workspace(None);
    let (vault, opened) = Vault::open(&lease, PASSWORD).expect("create");
    assert_eq!(opened, Opened::Created);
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
    drop(vault);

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
