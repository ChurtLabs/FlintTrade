//! Creating a vault and bringing an older one to schema 4, as the Python
//! vault's `_init_db` does. Every step runs in one transaction, so a failed
//! migration leaves the file as it was; the workspace snapshot taken first is
//! a second copy.

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rusqlite::{Connection, OptionalExtension as _, TransactionBehavior, params};

use super::identity::{self, BRIDGE_ACCOUNT, BRIDGE_ADAPTER, GENERATION_MAX};
use super::validate::{self, ACCOUNT_COLUMNS, Cell, Row};
use super::{
    ORIGINS, Opened, Result, SCHEMA_VERSION, Vault, VaultError, ddl, files, snapshot_before,
};
use crate::lease::WorkspaceLease;
use crate::pyjson::Value;

/// What the file holds before anything changes.
struct Found {
    tables: BTreeSet<String>,
    marker: i64,
}

fn found(connection: &Connection) -> Result<Found> {
    let mut statement = connection.prepare("SELECT name FROM sqlite_master WHERE type='table'")?;
    let tables = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<_>>()?;
    let marker = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    Ok(Found { tables, marker })
}

fn is_legacy(found: &Found) -> bool {
    found.marker == 0 && found.tables.len() == 1 && found.tables.contains("accounts")
}

/// Create or migrate the vault and return its incarnation.
pub(super) fn initialise(
    vault: &Vault,
    lease: &WorkspaceLease,
    fresh: bool,
) -> Result<(String, Opened)> {
    let before = {
        let connection = vault.connect()?;
        let before = found(&connection)?;
        if !fresh && before.marker != SCHEMA_VERSION {
            check_before_migrating(vault, &connection, &before)?;
        }
        before
    };
    let opened = if fresh {
        Opened::Created
    } else if before.marker == SCHEMA_VERSION {
        Opened::Current
    } else {
        Opened::Migrated {
            from: before.marker,
            snapshot: snapshot_before(lease, before.marker)?,
        }
    };
    let incarnation = run(vault, fresh, &before).map_err(|error| match error {
        VaultError::Sqlite(_) => VaultError::Invalid,
        other => other,
    })?;
    Ok((incarnation, opened))
}

/// Before a migration: refuse what this port will not migrate, and decrypt
/// every stored credential, so a wrong password changes nothing.
fn check_before_migrating(vault: &Vault, connection: &Connection, before: &Found) -> Result<()> {
    if !matches!(before.marker, 1..=3) && !is_legacy(before) {
        return Err(VaultError::Invalid);
    }
    if before.marker == 3
        && connection
            .prepare("SELECT 1 FROM account_store_head")?
            .exists([])?
    {
        // An enrolled schema-3 vault carries account ledger history whose
        // upgrade belongs with the account code, which has not moved yet.
        return Err(VaultError::LedgerUpgrade);
    }
    for row in validate::rows(connection, "SELECT salt,encrypted_creds FROM accounts", &[])? {
        let (Some(Cell::Blob(salt)), Some(Cell::Blob(token))) =
            (row.get("salt"), row.get("encrypted_creds"))
        else {
            return Err(VaultError::Invalid);
        };
        vault.decrypt(salt, token)?;
    }
    Ok(())
}

fn run(vault: &Vault, fresh: bool, before: &Found) -> Result<String> {
    let mut connection = vault.connect()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let integrity: String =
        transaction.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if integrity != "ok" {
        return Err(VaultError::Invalid);
    }
    validate::reject_triggers(&transaction)?;
    let now = found(&transaction)?;
    if now.marker != before.marker || now.tables != before.tables {
        return Err(VaultError::Stale);
    }
    if fresh {
        if !now.tables.is_empty() || now.marker != 0 {
            return Err(VaultError::Invalid);
        }
        transaction.execute_batch(ddl::ACCOUNTS)?;
        for (_, sql) in ddl::tables(2) {
            transaction.execute_batch(sql)?;
        }
        transaction.execute(
            "INSERT INTO credential_vault_metadata VALUES(1,2,?)",
            [identity::new_uuid()],
        )?;
        transaction.execute_batch(ddl::ACCOUNTS_INDEX)?;
        transaction.execute_batch("PRAGMA user_version=2")?;
    } else if is_legacy(&now) || now.marker == 1 {
        composite(&transaction, now.marker)?;
    } else if !matches!(now.marker, 2..=4) {
        return Err(VaultError::Invalid);
    }
    if user_version(&transaction)? == 2 {
        account_ledger(vault, &transaction)?;
    }
    if user_version(&transaction)? == 3 {
        account_audit(vault, &transaction)?;
    }
    let incarnation = validate::authority(&transaction, SCHEMA_VERSION, false)?;
    files::check_family(vault.path())?;
    transaction.commit()?;
    files::check_family(vault.path())?;
    Ok(incarnation)
}

fn user_version(connection: &Connection) -> Result<i64> {
    Ok(connection.query_row("PRAGMA user_version", [], |row| row.get(0))?)
}

/// Schema 2 to 3: add the account ledger's tables and its key, encrypted
/// with the vault password (`_migrate_account_ledger`).
fn account_ledger(vault: &Vault, connection: &Connection) -> Result<()> {
    let incarnation = validate::authority(connection, 2, false)?;
    let mut mac_key = [0_u8; 32];
    getrandom::fill(&mut mac_key)
        .map_err(|_| VaultError::Io(std::io::Error::other("random source")))?;
    let secret = Value::Object(vec![
        ("schema".to_owned(), Value::int(1)),
        (
            "vault_incarnation".to_owned(),
            Value::Str(incarnation.clone()),
        ),
        ("mac_key".to_owned(), Value::Str(hex(&mac_key))),
    ]);
    mac_key.fill(0);
    let (salt, encrypted) = vault.encrypt(&secret)?;
    connection.execute_batch("DROP TABLE credential_vault_metadata")?;
    connection.execute_batch(ddl::METADATA_V3)?;
    connection.execute(
        "INSERT INTO credential_vault_metadata VALUES(1,3,?,0)",
        [&incarnation],
    )?;
    for sql in [
        ddl::ACCOUNT_STORE_KEY,
        ddl::ACCOUNT_STORE_HEAD,
        ddl::ACCOUNT_OPERATIONS,
    ] {
        connection.execute_batch(sql)?;
    }
    connection.execute(
        "INSERT INTO account_store_key VALUES(1,?,?)",
        params![salt, encrypted],
    )?;
    connection.execute_batch("PRAGMA user_version=3")?;
    Ok(())
}

/// Schema 3 to 4 for a vault with no enrolled account: check the ledger key
/// opens and belongs to this vault, then add the audit outbox
/// (`_migrate_account_audit`).
fn account_audit(vault: &Vault, connection: &Connection) -> Result<()> {
    let incarnation = validate::authority(connection, 3, false)?;
    let (salt, encrypted): (Vec<u8>, Vec<u8>) = connection.query_row(
        "SELECT salt,encrypted_creds FROM account_store_key",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let secret = vault.decrypt(&salt, &encrypted)?;
    let Value::Object(entries) = &secret else {
        return Err(VaultError::Invalid);
    };
    let keys: BTreeSet<&str> = entries.iter().map(|(key, _)| key.as_str()).collect();
    let mac_key = secret
        .get("mac_key")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if keys != BTreeSet::from(["schema", "vault_incarnation", "mac_key"])
        || !matches!(secret.get("schema"), Some(Value::Int(value)) if value == "1")
        || secret.get("vault_incarnation").and_then(Value::as_str) != Some(incarnation.as_str())
        || mac_key.len() != 64
        || !mac_key
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(VaultError::Invalid);
    }
    if connection
        .prepare("SELECT 1 FROM account_store_head")?
        .exists([])?
    {
        return Err(VaultError::LedgerUpgrade);
    }
    if connection
        .prepare("SELECT 1 FROM account_operations")?
        .exists([])?
    {
        return Err(VaultError::Invalid);
    }
    connection.execute_batch(ddl::ACCOUNT_AUDIT_OUTBOX)?;
    connection.execute_batch("DROP TABLE credential_vault_metadata")?;
    connection.execute_batch(ddl::METADATA_V4)?;
    connection.execute(
        "INSERT INTO credential_vault_metadata VALUES(1,4,?,0)",
        [&incarnation],
    )?;
    connection.execute_batch("PRAGMA user_version=4")?;
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A source row with its rowid.
struct Source {
    rowid: i64,
    row: Row,
}

/// Schema 0 or 1 to 2: copy every account with a resolvable, unique identity
/// into a new `accounts` table and quarantine the rest unchanged
/// (`_migrate_composite`).
#[allow(clippy::too_many_lines)]
fn composite(connection: &Connection, marker: i64) -> Result<()> {
    let incarnation = if marker == 0 {
        if !validate::accounts_schema(connection, true, 2)? {
            return Err(VaultError::Invalid);
        }
        identity::new_uuid()
    } else {
        let incarnation = validate::authority(connection, 1, true)?;
        let reserved: Option<(i64, i64)> = connection
            .query_row(
                "SELECT generation,present FROM credential_selector_versions WHERE adapter_id=? AND account_id=?",
                [BRIDGE_ADAPTER, BRIDGE_ACCOUNT],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if reserved
            .is_some_and(|(generation, present)| present != 0 && generation == GENERATION_MAX)
        {
            return Err(VaultError::Invalid);
        }
        incarnation
    };
    let mut sources = Vec::new();
    for mut row in validate::rows(connection, "SELECT rowid AS \"rowid\",* FROM accounts", &[])? {
        let Some(Cell::Int(rowid)) = row.remove("rowid") else {
            return Err(VaultError::Invalid);
        };
        sources.push(Source { rowid, row });
    }
    let mut captured = BTreeMap::new();
    for source in &sources {
        captured.insert(
            source.rowid,
            validate::raw_cells(connection, "accounts", source.rowid)?,
        );
    }
    let mut decisions: BTreeMap<i64, std::result::Result<String, &'static str>> = BTreeMap::new();
    let mut selectors: BTreeMap<(String, String), Vec<i64>> = BTreeMap::new();
    for Source { rowid, row } in &sources {
        validate::account_storage(row)?;
        let decision = if marker == 0 {
            validate::legacy_identity(row)
        } else {
            let adapter = row
                .get("adapter_id")
                .and_then(Cell::text)
                .ok_or(VaultError::Invalid)?;
            let account = row.get("account_id").and_then(Cell::text);
            if adapter == BRIDGE_ADAPTER && account == Some(BRIDGE_ACCOUNT) {
                Err(validate::RESERVED)
            } else {
                Ok(adapter.to_owned())
            }
        };
        if let Ok(adapter) = &decision {
            let account = row
                .get("account_id")
                .and_then(Cell::text)
                .ok_or(VaultError::Invalid)?;
            selectors
                .entry((adapter.clone(), account.to_owned()))
                .or_default()
                .push(*rowid);
        }
        decisions.insert(*rowid, decision);
    }
    for participants in selectors
        .values()
        .filter(|participants| participants.len() > 1)
    {
        for rowid in participants {
            decisions.insert(*rowid, Err("legacy_identity_collision"));
        }
    }
    if marker == 0 {
        for (_, sql) in ddl::tables(2) {
            connection.execute_batch(sql)?;
        }
        connection.execute(
            "INSERT INTO credential_vault_metadata VALUES(1,2,?)",
            [&incarnation],
        )?;
    } else {
        connection.execute_batch(ddl::CREDENTIAL_QUARANTINE)?;
    }
    connection.execute_batch(&ddl::ACCOUNTS.replacen("\"accounts\"", "accounts_v2", 1))?;
    let mut valid = BTreeSet::new();
    let mut excluded = BTreeSet::new();
    for Source { rowid, row } in &sources {
        let adapter = match &decisions[rowid] {
            Err(reason) => {
                quarantine_source(
                    connection,
                    &incarnation,
                    marker,
                    "accounts",
                    *rowid,
                    &captured[rowid],
                    reason,
                    row,
                )?;
                excluded.insert(*rowid);
                continue;
            }
            Ok(adapter) => adapter.clone(),
        };
        let mut migrated = row.clone();
        migrated.insert("adapter_id".to_owned(), Cell::Text(adapter.clone()));
        validate::account_row(&migrated, &adapter)?;
        let values: Vec<&Cell> = ACCOUNT_COLUMNS
            .iter()
            .map(|name| &migrated[*name])
            .collect();
        let parameters: Vec<&dyn rusqlite::ToSql> = values
            .iter()
            .map(|cell| *cell as &dyn rusqlite::ToSql)
            .collect();
        connection.execute(
            &format!(
                "INSERT INTO accounts_v2({}) VALUES(?,?,?,?,?,?,?,?)",
                ACCOUNT_COLUMNS.join(",")
            ),
            parameters.as_slice(),
        )?;
        let account = migrated["account_id"].clone();
        let copied = validate::rows(
            connection,
            "SELECT rowid AS \"rowid\",* FROM accounts_v2 WHERE adapter_id=? AND account_id=?",
            &[&adapter, &account],
        )?;
        let [copied] = copied.as_slice() else {
            return Err(VaultError::Invalid);
        };
        let mut copied = copied.clone();
        let Some(Cell::Int(target)) = copied.remove("rowid") else {
            return Err(VaultError::Invalid);
        };
        if copied != migrated {
            return Err(VaultError::Invalid);
        }
        let mut expected = cell_map(&captured[rowid])?;
        expected.insert(
            "adapter_id".to_owned(),
            Value::Array(vec![
                Value::Str("text".to_owned()),
                Value::Str(STANDARD.encode(adapter.as_bytes())),
            ]),
        );
        if cell_map(&validate::raw_cells(connection, "accounts_v2", target)?)? != expected {
            return Err(VaultError::Invalid);
        }
        if marker == 0 {
            connection.execute(
                "INSERT INTO credential_selector_versions VALUES(?,?,1,1,?)",
                params![adapter, account, ORIGINS[0]],
            )?;
        }
        valid.insert(*rowid);
    }
    let all: BTreeSet<i64> = captured.keys().copied().collect();
    if !valid.is_disjoint(&excluded)
        || valid.union(&excluded).copied().collect::<BTreeSet<_>>() != all
    {
        return Err(VaultError::Invalid);
    }
    let copied: i64 =
        connection.query_row("SELECT count(*) FROM accounts_v2", [], |row| row.get(0))?;
    if usize::try_from(copied).ok() != Some(valid.len()) {
        return Err(VaultError::Invalid);
    }
    let mut setup_count = 0;
    if marker == 1 {
        let reserved = validate::rows(
            connection,
            "SELECT rowid AS \"rowid\",* FROM broker_selector_setup WHERE adapter_id=? AND account_id=?",
            &[&BRIDGE_ADAPTER, &BRIDGE_ACCOUNT],
        )?;
        let reserved = reserved.into_iter().next();
        if let Some(row) = &reserved {
            let present = matches!(row.get("present"), Some(Cell::Int(value)) if *value != 0);
            if present {
                let Some(Cell::Int(rowid)) = row.get("rowid") else {
                    return Err(VaultError::Invalid);
                };
                let cells = validate::raw_cells(connection, "broker_selector_setup", *rowid)?;
                let mut source = row.clone();
                source.remove("rowid");
                quarantine_source(
                    connection,
                    &incarnation,
                    marker,
                    "broker_selector_setup",
                    *rowid,
                    &cells,
                    validate::RESERVED,
                    &source,
                )?;
                setup_count = 1;
            }
        }
        if !excluded.is_empty() || setup_count != 0 {
            let generation: Option<i64> = connection
                .query_row(
                    "SELECT generation FROM credential_selector_versions WHERE adapter_id=? AND account_id=?",
                    [BRIDGE_ADAPTER, BRIDGE_ACCOUNT],
                    |row| row.get(0),
                )
                .optional()?;
            if generation.is_none_or(|value| value == GENERATION_MAX) {
                return Err(VaultError::Invalid);
            }
            connection.execute(
                "UPDATE credential_selector_versions SET generation=generation+1,present=0 WHERE adapter_id=? AND account_id=?",
                [BRIDGE_ADAPTER, BRIDGE_ACCOUNT],
            )?;
            if reserved.is_some() {
                connection.execute(
                    "UPDATE broker_selector_setup SET present=0,setup_json=NULL WHERE adapter_id=? AND account_id=?",
                    [BRIDGE_ADAPTER, BRIDGE_ACCOUNT],
                )?;
            }
        }
        connection.execute_batch("DROP TABLE credential_vault_metadata")?;
        connection.execute_batch(ddl::METADATA_V2)?;
        connection.execute(
            "INSERT INTO credential_vault_metadata VALUES(1,2,?)",
            [&incarnation],
        )?;
    }
    let quarantined: i64 =
        connection.query_row("SELECT count(*) FROM credential_quarantine", [], |row| {
            row.get(0)
        })?;
    if usize::try_from(quarantined).ok() != Some(excluded.len() + setup_count) {
        return Err(VaultError::Invalid);
    }
    validate::quarantine(connection, &incarnation)?;
    connection.execute_batch("DROP TABLE accounts")?;
    connection.execute_batch("ALTER TABLE accounts_v2 RENAME TO accounts")?;
    connection.execute_batch(ddl::ACCOUNTS_INDEX)?;
    connection.execute_batch("PRAGMA user_version=2")?;
    Ok(())
}

/// Raw cells keyed by column name, as `{cell[0]: cell[1:]}`.
fn cell_map(cells: &Value) -> Result<BTreeMap<String, Value>> {
    let Value::Array(items) = cells else {
        return Err(VaultError::Invalid);
    };
    let mut map = BTreeMap::new();
    for item in items {
        let Value::Array(parts) = item else {
            return Err(VaultError::Invalid);
        };
        let [Value::Str(name), rest @ ..] = parts.as_slice() else {
            return Err(VaultError::Invalid);
        };
        map.insert(name.clone(), Value::Array(rest.to_vec()));
    }
    Ok(map)
}

/// Record one excluded source row (`_quarantine_source`).
#[allow(clippy::too_many_arguments)]
fn quarantine_source(
    connection: &Connection,
    incarnation: &str,
    marker: i64,
    table: &str,
    rowid: i64,
    cells: &Value,
    reason: &str,
    row: &Row,
) -> Result<()> {
    let (snapshot, origin) = if marker == 1 {
        let adapter = row.get("adapter_id").ok_or(VaultError::Invalid)?;
        let account = row.get("account_id").ok_or(VaultError::Invalid)?;
        let version: Option<(i64, String)> = connection
            .query_row(
                "SELECT rowid,origin FROM credential_selector_versions WHERE adapter_id=? AND account_id=?",
                params![adapter, account],
                |found| Ok((found.get(0)?, found.get(1)?)),
            )
            .optional()?;
        let (version_rowid, origin) = version.ok_or(VaultError::Invalid)?;
        (
            validate::raw_cells(connection, "credential_selector_versions", version_rowid)?,
            origin,
        )
    } else {
        (Value::Null, ORIGINS[0].to_owned())
    };
    let raw = validate::envelope(cells, &snapshot);
    let id = identity::new_uuid();
    connection.execute(
        "INSERT INTO credential_quarantine VALUES(?,?,?,?,?,1,?,?,?)",
        params![id, incarnation, marker, table, rowid, reason, origin, raw],
    )?;
    let stored: Vec<u8> = connection.query_row(
        "SELECT raw_record FROM credential_quarantine WHERE quarantine_id=?",
        [&id],
        |found| found.get(0),
    )?;
    if stored != raw {
        return Err(VaultError::Invalid);
    }
    Ok(())
}
