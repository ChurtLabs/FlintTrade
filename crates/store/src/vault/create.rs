//! Creating a vault, and checking one that is there. Each runs in one
//! transaction, so a vault is made whole or not at all.

use rusqlite::{TransactionBehavior, params};

use super::{Result, SCHEMA_VERSION, Vault, VaultError, ddl, files, identity, validate};
use crate::pyjson::Value;

/// Makes the tables where the file is `fresh`, checks the vault and returns
/// its incarnation.
pub(super) fn initialise(vault: &Vault, fresh: bool) -> Result<String> {
    run(vault, fresh).map_err(|error| match error {
        VaultError::Sqlite(_) => VaultError::Invalid,
        other => other,
    })
}

fn run(vault: &Vault, fresh: bool) -> Result<String> {
    let mut connection = vault.connect()?;
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let integrity: String =
        transaction.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    if integrity != "ok" {
        return Err(VaultError::Invalid);
    }
    validate::reject_triggers(&transaction)?;
    if fresh {
        make(vault, &transaction)?;
    }
    let incarnation = validate::authority(&transaction)?;
    files::check_family(vault.path())?;
    transaction.commit()?;
    files::check_family(vault.path())?;
    Ok(incarnation)
}

/// The tables of a new vault, its identity, and the account ledger's key,
/// encrypted with the vault password.
fn make(vault: &Vault, connection: &rusqlite::Connection) -> Result<()> {
    let tables: i64 =
        connection.query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0))?;
    if tables != 0 {
        return Err(VaultError::Invalid);
    }
    connection.execute_batch(ddl::ACCOUNTS)?;
    for (_, sql) in ddl::TABLES {
        connection.execute_batch(sql)?;
    }
    connection.execute_batch(ddl::ACCOUNTS_INDEX)?;
    let incarnation = identity::new_uuid();
    connection.execute(
        "INSERT INTO credential_vault_metadata VALUES(1,?,?,0)",
        params![SCHEMA_VERSION, incarnation],
    )?;
    let mut mac_key = [0_u8; 32];
    getrandom::fill(&mut mac_key)
        .map_err(|_| VaultError::Io(std::io::Error::other("random source")))?;
    let secret = Value::Object(vec![
        ("schema".to_owned(), Value::int(1)),
        ("vault_incarnation".to_owned(), Value::Str(incarnation)),
        ("mac_key".to_owned(), Value::Str(hex(&mac_key))),
    ]);
    mac_key.fill(0);
    let (salt, encrypted) = vault.encrypt(&secret)?;
    connection.execute(
        "INSERT INTO account_store_key VALUES(1,?,?)",
        params![salt, encrypted],
    )?;
    connection.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
