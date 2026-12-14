//! The checks the Python vault makes on every open and every transaction
//! (`_validate_authority` and `_validate_quarantine`), and the raw-cell
//! records quarantine keeps.

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use rusqlite::Connection;
use rusqlite::types::ValueRef;

use super::identity::{self, BRIDGE_ACCOUNT, BRIDGE_ADAPTER, BrokerSelector, GENERATION_MAX};
use super::{ORIGINS, Result, VaultError, ddl};
use crate::pyjson::{self, Style, Value};

/// Why migration quarantined the reserved bridge rows.
pub(super) const RESERVED: &str = "reserved_openalgo_default";
pub(super) const REASONS: [&str; 4] = [
    "legacy_identity_invalid",
    "legacy_role_unresolved",
    "legacy_identity_collision",
    RESERVED,
];
pub(super) const ACCOUNT_COLUMNS: [&str; 8] = [
    "account_id",
    "adapter_id",
    "broker",
    "label",
    "salt",
    "encrypted_creds",
    "is_primary",
    "created_at",
];
const SETUP_COLUMNS: [&str; 4] = ["adapter_id", "account_id", "present", "setup_json"];
const VERSION_COLUMNS: [&str; 5] = [
    "adapter_id",
    "account_id",
    "generation",
    "present",
    "origin",
];

/// The brokers a pre-authority vault could name, from which a migration may
/// infer a row's adapter. Closed: later brokers do not widen what an old
/// vault is taken to mean.
pub(super) const LEGACY_BROKERS: [&str; 37] = [
    "zerodha",
    "fyers",
    "flattrade",
    "arrow",
    "tradesmart",
    "hdfcsecurities",
    "hdfcsky",
    "pocketful",
    "paytm",
    "dhan",
    "aliceblue",
    "upstox",
    "compositedge",
    "rmoney",
    "angel",
    "fivepaisa",
    "zebu",
    "shoonya",
    "firstock",
    "tradejini",
    "mstock",
    "kotak",
    "kotakneo",
    "motilal",
    "nubra",
    "samco",
    "deltaexchange",
    "groww",
    "wisdom",
    "ibulls",
    "iifl",
    "iiflcapital",
    "jainamxts",
    "indmoney",
    "fivepaisaxts",
    "definedge",
    "dhan_sandbox",
];

fn legacy_broker(name: &str) -> bool {
    !name.is_empty() && LEGACY_BROKERS.contains(&name)
}

/// One stored value with its SQLite storage class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Cell {
    Null,
    Int(i64),
    Text(String),
    Blob(Vec<u8>),
}

impl Cell {
    pub(super) fn from_ref(value: ValueRef<'_>) -> Result<Cell> {
        Ok(match value {
            ValueRef::Null => Cell::Null,
            ValueRef::Integer(number) => Cell::Int(number),
            ValueRef::Text(bytes) => {
                Cell::Text(String::from_utf8(bytes.to_vec()).map_err(|_| VaultError::Invalid)?)
            }
            ValueRef::Blob(bytes) => Cell::Blob(bytes.to_vec()),
            ValueRef::Real(_) => return Err(VaultError::Invalid),
        })
    }

    pub(super) fn text(&self) -> Option<&str> {
        match self {
            Cell::Text(text) => Some(text),
            _ => None,
        }
    }

    fn int(&self) -> Option<i64> {
        match self {
            Cell::Int(number) => Some(*number),
            _ => None,
        }
    }

    fn blob(&self) -> Option<&[u8]> {
        match self {
            Cell::Blob(bytes) => Some(bytes),
            _ => None,
        }
    }
}

impl rusqlite::ToSql for Cell {
    fn to_sql(&self, assign: rusqlite::types::Assign<'_>) -> rusqlite::Result<()> {
        let value = match self {
            Cell::Null => ValueRef::Null,
            Cell::Int(number) => ValueRef::Integer(*number),
            Cell::Text(text) => ValueRef::Text(text.as_bytes()),
            Cell::Blob(bytes) => ValueRef::Blob(bytes),
        };
        value.to_sql(assign)
    }
}

/// A row as a name-to-cell map.
pub(super) type Row = BTreeMap<String, Cell>;

/// The rows of a query as name-to-cell maps.
pub(super) fn rows(
    connection: &Connection,
    sql: &str,
    args: &[&dyn rusqlite::ToSql],
) -> Result<Vec<Row>> {
    let mut statement = connection.prepare(sql)?;
    let names: Vec<String> = statement.column_names().map(str::to_owned).collect();
    let mut query = statement.query(args)?;
    let mut out = Vec::new();
    while let Some(row) = query.next()? {
        let mut map = Row::new();
        for (index, name) in names.iter().enumerate() {
            map.insert(name.clone(), Cell::from_ref(row.get_ref(index)?)?);
        }
        out.push(map);
    }
    Ok(out)
}

fn cell<'a>(row: &'a Row, name: &str) -> &'a Cell {
    row.get(name).unwrap_or(&Cell::Null)
}

/// A row's cells as the Python vault records them for quarantine: each
/// column's name, storage class, and value, with text and blobs as base64.
pub(super) fn raw_cells(connection: &Connection, table: &str, rowid: i64) -> Result<Value> {
    let columns: Vec<String> = connection
        .prepare(&format!("PRAGMA table_info({table})"))?
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<rusqlite::Result<_>>()?;
    let terms: Vec<String> = columns
        .iter()
        .map(|name| {
            format!("typeof(\"{name}\"), CASE WHEN typeof(\"{name}\") IN ('text','blob') THEN CAST(\"{name}\" AS BLOB) ELSE \"{name}\" END")
        })
        .collect();
    let sql = format!("SELECT {} FROM {table} WHERE rowid=?", terms.join(","));
    let mut statement = connection.prepare(&sql)?;
    let mut query = statement.query([rowid])?;
    let row = query.next()?.ok_or(VaultError::Invalid)?;
    let mut cells = Vec::new();
    for (index, name) in columns.iter().enumerate() {
        let kind: String = row.get(index * 2)?;
        let value = match (kind.as_str(), row.get_ref(index * 2 + 1)?) {
            ("text" | "blob", ValueRef::Blob(bytes)) => Value::Str(STANDARD.encode(bytes)),
            // An empty TEXT cast to BLOB can read back as an empty blob or text.
            ("text" | "blob", ValueRef::Text(bytes)) => Value::Str(STANDARD.encode(bytes)),
            ("integer", ValueRef::Integer(number)) => Value::int(number),
            ("null", ValueRef::Null) => Value::Null,
            _ => return Err(VaultError::Invalid),
        };
        cells.push(Value::Array(vec![
            Value::Str(name.clone()),
            Value::Str(kind),
            value,
        ]));
    }
    Ok(Value::Array(cells))
}

/// The bytes the Python vault stores for a quarantined row.
pub(super) fn envelope(cells: &Value, version: &Value) -> Vec<u8> {
    pyjson::dumps(
        &Value::Array(vec![Value::int(1), cells.clone(), version.clone()]),
        Style::COMPACT,
    )
    .into_bytes()
}

/// Read back raw cells, as `_decode_cells` does.
fn decode_cells(cells: &Value, allowed: &[&str], optional_adapter: bool) -> Result<Row> {
    let Value::Array(items) = cells else {
        return Err(VaultError::Invalid);
    };
    let mut decoded = Row::new();
    for item in items {
        let Value::Array(parts) = item else {
            return Err(VaultError::Invalid);
        };
        let [Value::Str(name), Value::Str(kind), value] = parts.as_slice() else {
            return Err(VaultError::Invalid);
        };
        if !allowed.contains(&name.as_str()) || decoded.contains_key(name) {
            return Err(VaultError::Invalid);
        }
        let decoded_value = match (kind.as_str(), value) {
            ("text" | "blob", Value::Str(text)) => {
                let raw = STANDARD.decode(text).map_err(|_| VaultError::Invalid)?;
                if STANDARD.encode(&raw) != *text {
                    return Err(VaultError::Invalid);
                }
                if kind == "text" {
                    Cell::Text(String::from_utf8(raw).map_err(|_| VaultError::Invalid)?)
                } else {
                    Cell::Blob(raw)
                }
            }
            ("integer", Value::Int(_)) => Cell::Int(value.as_i64().ok_or(VaultError::Invalid)?),
            ("null", Value::Null) => Cell::Null,
            _ => return Err(VaultError::Invalid),
        };
        decoded.insert(name.clone(), decoded_value);
    }
    let names: BTreeSet<&str> = decoded.keys().map(String::as_str).collect();
    let expected: BTreeSet<&str> = allowed.iter().copied().collect();
    let mut without_adapter = expected.clone();
    without_adapter.remove("adapter_id");
    if names != expected && !(optional_adapter && names == without_adapter) {
        return Err(VaultError::Invalid);
    }
    Ok(decoded)
}

/// A pre-authority row's adapter, or why it cannot have one
/// (`_legacy_identity`).
pub(super) fn legacy_identity(row: &Row) -> std::result::Result<String, &'static str> {
    let adapter = row.get("adapter_id");
    let account = cell(row, "account_id");
    if adapter.and_then(Cell::text) == Some(BRIDGE_ADAPTER)
        && account.text() == Some(BRIDGE_ACCOUNT)
    {
        return Err(RESERVED);
    }
    let account_text = account.text().filter(|text| identity::account_valid(text));
    let broker_text = cell(row, "broker")
        .text()
        .filter(|text| identity::adapter_valid(text));
    let (Some(account_text), Some(broker_text)) = (account_text, broker_text) else {
        return Err("legacy_identity_invalid");
    };
    let _ = account_text;
    let blank =
        matches!(adapter, None | Some(Cell::Null)) || adapter.and_then(Cell::text) == Some("");
    if !blank {
        match adapter.and_then(Cell::text) {
            Some(text) if identity::adapter_valid(text) => {}
            _ => return Err("legacy_identity_invalid"),
        }
    }
    if blank {
        if !legacy_broker(broker_text) {
            return Err("legacy_role_unresolved");
        }
        return Ok(broker_text.to_owned());
    }
    let adapter_text = adapter.and_then(Cell::text).unwrap_or_default();
    if !(legacy_broker(adapter_text) && adapter_text == broker_text) {
        return Err("legacy_role_unresolved");
    }
    Ok(adapter_text.to_owned())
}

/// `_validate_account_storage`.
pub(super) fn account_storage(row: &Row) -> Result<()> {
    let ok = cell(row, "label").text().is_some()
        && matches!(cell(row, "is_primary").int(), Some(0 | 1))
        && cell(row, "salt")
            .blob()
            .is_some_and(|salt| salt.len() == super::fernet::SALT_BYTES)
        && cell(row, "encrypted_creds")
            .blob()
            .is_some_and(|token| !token.is_empty())
        && cell(row, "created_at").text().is_some();
    if ok { Ok(()) } else { Err(VaultError::Invalid) }
}

/// `_validate_account_row`.
pub(super) fn account_row(row: &Row, adapter: &str) -> Result<()> {
    let account = cell(row, "account_id").text().ok_or(VaultError::Invalid)?;
    BrokerSelector::new(adapter, account).map_err(|_| VaultError::Invalid)?;
    let broker = cell(row, "broker").text().ok_or(VaultError::Invalid)?;
    if BrokerSelector::new(broker, account).is_err() || cell(row, "label").text().is_none() {
        return Err(VaultError::Invalid);
    }
    if adapter != BRIDGE_ADAPTER && broker != adapter {
        return Err(VaultError::Invalid);
    }
    account_storage(row)
}

fn selector_of(row: &Row) -> Result<BrokerSelector> {
    let adapter = cell(row, "adapter_id").text().ok_or(VaultError::Invalid)?;
    let account = cell(row, "account_id").text().ok_or(VaultError::Invalid)?;
    BrokerSelector::new(adapter, account).map_err(|_| VaultError::Invalid)
}

fn one_text(
    connection: &Connection,
    sql: &str,
    args: &[&dyn rusqlite::ToSql],
) -> Result<Option<String>> {
    let mut statement = connection.prepare(sql)?;
    let mut query = statement.query(args)?;
    match query.next()? {
        Some(row) => Ok(row.get::<_, Option<String>>(0)?),
        None => Ok(None),
    }
}

fn names(
    connection: &Connection,
    sql: &str,
    args: &[&dyn rusqlite::ToSql],
) -> Result<BTreeSet<String>> {
    let mut statement = connection.prepare(sql)?;
    let found = statement
        .query_map(args, |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(found)
}

/// Whether every index on a table compares with the default BINARY collation.
pub(super) fn binary_indices(connection: &Connection, table: &str) -> Result<bool> {
    for index in names(
        connection,
        "SELECT name FROM pragma_index_list(?)",
        &[&table],
    )? {
        let mut statement = connection.prepare("SELECT coll, key FROM pragma_index_xinfo(?)")?;
        let terms = statement
            .query_map([&index], |row| {
                Ok((row.get::<_, Option<String>>(0)?, row.get::<_, i64>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if terms
            .iter()
            .any(|(collation, key)| *key != 0 && collation.as_deref() != Some("BINARY"))
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Refuse triggers on any vault table (`_reject_authority_triggers`).
pub(super) fn reject_triggers(connection: &Connection) -> Result<()> {
    let mut tables: Vec<&str> = vec!["accounts"];
    tables.extend(ddl::tables(4).iter().map(|(name, _)| *name));
    for schema in ["sqlite_master", "sqlite_temp_master"] {
        let list = tables
            .iter()
            .map(|name| format!("'{name}'"))
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT 1 FROM {schema} WHERE type='trigger' AND lower(tbl_name) IN ({list}) LIMIT 1"
        );
        if connection.prepare(&sql)?.exists([])? {
            return Err(VaultError::Invalid);
        }
    }
    Ok(())
}

/// Whether `accounts` has a shape the vault recognises (`_accounts_schema`).
pub(super) fn accounts_schema(connection: &Connection, legacy: bool, version: i64) -> Result<bool> {
    let Some(sql) = one_text(
        connection,
        "SELECT sql FROM sqlite_master WHERE type='table' AND name='accounts'",
        &[],
    )?
    else {
        return Ok(false);
    };
    let lower = sql.to_ascii_lowercase();
    if has_word(&lower, "collate")
        || without_rowid(&lower)
        || !binary_indices(connection, "accounts")?
    {
        return Ok(false);
    }
    if !legacy && version >= 2 {
        return Ok(sql == ddl::ACCOUNTS);
    }
    let mut statement = connection.prepare("PRAGMA table_xinfo(accounts)")?;
    let columns: BTreeMap<String, (String, i64, i64, i64)> = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(1)?,
                (
                    row.get::<_, String>(2)?,
                    row.get(3)?,
                    row.get(5)?,
                    row.get(6)?,
                ),
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    if columns.values().any(|column| column.3 != 0) {
        return Ok(false);
    }
    let expected = [
        ("account_id", "TEXT"),
        ("broker", "TEXT"),
        ("label", "TEXT"),
        ("salt", "BLOB"),
        ("encrypted_creds", "BLOB"),
        ("is_primary", "INTEGER"),
        ("created_at", "TEXT"),
    ];
    let present: BTreeSet<&str> = columns.keys().map(String::as_str).collect();
    let base: BTreeSet<&str> = expected.iter().map(|(name, _)| *name).collect();
    let mut with_adapter = base.clone();
    with_adapter.insert("adapter_id");
    if present != base && present != with_adapter {
        return Ok(false);
    }
    if !legacy && !present.contains("adapter_id") {
        return Ok(false);
    }
    if columns
        .get("adapter_id")
        .is_some_and(|adapter| !adapter.0.eq_ignore_ascii_case("TEXT"))
    {
        return Ok(false);
    }
    if columns
        .iter()
        .any(|(name, column)| name != "account_id" && column.2 != 0)
    {
        return Ok(false);
    }
    let account = &columns["account_id"];
    if account.2 != 1
        || expected
            .iter()
            .any(|(name, kind)| !columns[*name].0.eq_ignore_ascii_case(kind))
    {
        return Ok(false);
    }
    Ok(expected
        .iter()
        .filter(|(name, _)| *name != "account_id")
        .all(|(name, _)| columns[*name].1 == 1))
}

/// Python's `\bword\b`, on lower-case text.
fn has_word(text: &str, word: &str) -> bool {
    let bytes = text.as_bytes();
    let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80;
    text.match_indices(word).any(|(start, _)| {
        let end = start + word.len();
        (start == 0 || !is_word(bytes[start - 1])) && (end == bytes.len() || !is_word(bytes[end]))
    })
}

/// Python's `\bwithout\s+rowid\b`, on lower-case text.
fn without_rowid(text: &str) -> bool {
    let bytes = text.as_bytes();
    let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80;
    text.match_indices("without").any(|(start, _)| {
        if start > 0 && is_word(bytes[start - 1]) {
            return false;
        }
        let mut at = start + "without".len();
        let gap = at;
        while at < bytes.len() && matches!(bytes[at], b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c) {
            at += 1;
        }
        at > gap
            && text[at..].starts_with("rowid")
            && (at + 5 == bytes.len() || !is_word(bytes[at + 5]))
    })
}

/// Validate a vault at one schema version and return its incarnation
/// (`_validate_authority`). Every failure is [`VaultError::Invalid`].
pub(super) fn authority(
    connection: &Connection,
    version: i64,
    reserved_source: bool,
) -> Result<String> {
    check_authority(connection, version, reserved_source).map_err(|error| match error {
        VaultError::Sqlite(_) | VaultError::Invalid => VaultError::Invalid,
        other => other,
    })
}

#[allow(clippy::too_many_lines)]
fn check_authority(connection: &Connection, version: i64, reserved_source: bool) -> Result<String> {
    let invalid = || VaultError::Invalid;
    reject_triggers(connection)?;
    let schema = ddl::tables(version);
    if schema.is_empty() {
        return Err(invalid());
    }
    let mut expected_tables: BTreeSet<String> =
        schema.iter().map(|(name, _)| (*name).to_owned()).collect();
    expected_tables.insert("accounts".to_owned());
    if names(
        connection,
        "SELECT name FROM sqlite_master WHERE type='table'",
        &[],
    )? != expected_tables
    {
        return Err(invalid());
    }
    let marker: i64 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if marker != version || !accounts_schema(connection, false, version)? {
        return Err(invalid());
    }
    let mut statement = connection.prepare("PRAGMA index_list(accounts)")?;
    let indices: BTreeMap<String, (i64, i64)> = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(1)?, (row.get(2)?, row.get(4)?)))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let index_name = if version == 1 {
        "idx_accounts_adapter_account"
    } else {
        "idx_accounts_account_id"
    };
    let index = indices.get(index_name).ok_or_else(invalid)?;
    let columns: Vec<String> = connection
        .prepare(&format!("PRAGMA index_info({index_name})"))?
        .query_map([], |row| row.get::<_, String>(2))?
        .collect::<rusqlite::Result<_>>()?;
    let wanted: &[&str] = if version == 1 {
        &["adapter_id", "account_id"]
    } else {
        &["account_id"]
    };
    let index_names: BTreeSet<&str> = indices.keys().map(String::as_str).collect();
    if index.0 != i64::from(version == 1)
        || index.1 != 0
        || columns != wanted
        || (version >= 2
            && index_names != BTreeSet::from(["sqlite_autoindex_accounts_1", index_name]))
    {
        return Err(invalid());
    }
    if version >= 2
        && one_text(
            connection,
            "SELECT sql FROM sqlite_master WHERE type='index' AND name=?",
            &[&index_name],
        )?
        .as_deref()
            != Some(ddl::ACCOUNTS_INDEX)
    {
        return Err(invalid());
    }
    for (name, sql) in schema {
        let stored = one_text(
            connection,
            "SELECT sql FROM sqlite_master WHERE type='table' AND name=?",
            &[name],
        )?;
        if stored.as_deref() != Some(*sql) || !binary_indices(connection, name)? {
            return Err(invalid());
        }
    }
    let metadata = rows(connection, "SELECT * FROM credential_vault_metadata", &[])?;
    let [meta] = metadata.as_slice() else {
        return Err(invalid());
    };
    if cell(meta, "singleton").int() != Some(1)
        || cell(meta, "schema_version").int() != Some(version)
    {
        return Err(invalid());
    }
    let incarnation = cell(meta, "vault_incarnation")
        .text()
        .ok_or_else(invalid)?
        .to_owned();
    if !identity::is_canonical_uuid4(&incarnation) {
        return Err(invalid());
    }
    let mut versions: BTreeMap<BrokerSelector, bool> = BTreeMap::new();
    for row in rows(
        connection,
        "SELECT * FROM credential_selector_versions",
        &[],
    )? {
        let selector = selector_of(&row)?;
        let generation = cell(&row, "generation").int();
        let present = cell(&row, "present").int();
        let origin = cell(&row, "origin").text();
        if !generation.is_some_and(|value| (1..=GENERATION_MAX).contains(&value))
            || !matches!(present, Some(0 | 1))
            || !origin.is_some_and(|value| ORIGINS.contains(&value))
        {
            return Err(invalid());
        }
        if selector.is_reserved_bridge() && !reserved_source && present == Some(1) {
            return Err(invalid());
        }
        versions.insert(selector, present == Some(1));
    }
    let mut accounts = BTreeSet::new();
    for row in rows(connection, "SELECT * FROM accounts", &[])? {
        let adapter = cell(&row, "adapter_id")
            .text()
            .ok_or_else(invalid)?
            .to_owned();
        account_row(&row, &adapter)?;
        accounts.insert(selector_of(&row)?);
    }
    let mut setups = BTreeSet::new();
    for row in rows(connection, "SELECT * FROM broker_selector_setup", &[])? {
        let selector = selector_of(&row)?;
        if !versions.contains_key(&selector) {
            return Err(invalid());
        }
        match cell(&row, "present").int() {
            Some(1) => {
                let text = cell(&row, "setup_json").text().ok_or_else(invalid)?;
                let value = pyjson::parse(text).map_err(|_| invalid())?;
                if identity::normalise_setup(&selector, &value).as_deref() != Some(text) {
                    return Err(invalid());
                }
                setups.insert(selector);
            }
            Some(0) => {
                if *cell(&row, "setup_json") != Cell::Null {
                    return Err(invalid());
                }
            }
            _ => return Err(invalid()),
        }
    }
    if !accounts
        .iter()
        .all(|selector| versions.contains_key(selector))
        || versions.iter().any(|(selector, present)| {
            *present != (accounts.contains(selector) || setups.contains(selector))
        })
    {
        return Err(invalid());
    }
    if version >= 2 {
        quarantine(connection, &incarnation)?;
    }
    if version >= 3 {
        let enrolled = cell(meta, "account_enrolled").int();
        let heads: i64 =
            connection.query_row("SELECT count(*) FROM account_store_head", [], |row| {
                row.get(0)
            })?;
        let any = |table: &str| -> Result<bool> {
            Ok(connection
                .prepare(&format!("SELECT 1 FROM {table} LIMIT 1"))?
                .exists([])?)
        };
        if !matches!(enrolled, Some(0 | 1))
            || Some(heads) != enrolled
            || (enrolled == Some(0) && any("account_operations")?)
            || (version >= 4 && enrolled == Some(0) && any("account_audit_outbox")?)
        {
            return Err(invalid());
        }
        for (name, _) in schema {
            let expected: BTreeSet<String> = match *name {
                "credential_selector_versions" => {
                    ["sqlite_autoindex_credential_selector_versions_1"].as_slice()
                }
                "broker_selector_setup" => ["sqlite_autoindex_broker_selector_setup_1"].as_slice(),
                "credential_quarantine" => [
                    "sqlite_autoindex_credential_quarantine_1",
                    "sqlite_autoindex_credential_quarantine_2",
                ]
                .as_slice(),
                "account_operations" => ["sqlite_autoindex_account_operations_1"].as_slice(),
                "account_audit_outbox" => [
                    "sqlite_autoindex_account_audit_outbox_1",
                    "sqlite_autoindex_account_audit_outbox_2",
                ]
                .as_slice(),
                _ => [].as_slice(),
            }
            .iter()
            .map(|name| (*name).to_owned())
            .collect();
            if names(
                connection,
                &format!("SELECT name FROM pragma_index_list('{name}')"),
                &[],
            )? != expected
            {
                return Err(invalid());
            }
        }
        let keys = rows(connection, "SELECT * FROM account_store_key", &[])?;
        let [key] = keys.as_slice() else {
            return Err(invalid());
        };
        if cell(key, "singleton").int() != Some(1)
            || !cell(key, "salt")
                .blob()
                .is_some_and(|salt| salt.len() == 16)
            || cell(key, "encrypted_creds").blob().is_none()
        {
            return Err(invalid());
        }
    }
    Ok(incarnation)
}

/// `_validate_quarantine`.
pub(super) fn quarantine(connection: &Connection, incarnation: &str) -> Result<()> {
    let invalid = || VaultError::Invalid;
    for row in rows(connection, "SELECT * FROM credential_quarantine", &[])? {
        let id = cell(&row, "quarantine_id").text().ok_or_else(invalid)?;
        let source = cell(&row, "source_vault_incarnation")
            .text()
            .ok_or_else(invalid)?;
        let generation = cell(&row, "row_generation").int().ok_or_else(invalid)?;
        let source_version = cell(&row, "source_schema_version").int();
        let table = cell(&row, "source_table").text();
        let reason = cell(&row, "reason").text().ok_or_else(invalid)?;
        let provenance = cell(&row, "provenance").text().ok_or_else(invalid)?;
        let raw = cell(&row, "raw_record").blob().ok_or_else(invalid)?;
        if !identity::is_canonical_uuid4(id)
            || !identity::is_canonical_uuid4(source)
            || source != incarnation
            || !(1..=GENERATION_MAX).contains(&generation)
            || !matches!(source_version, Some(0 | 1))
            || cell(&row, "source_rowid").int().is_none()
            || !matches!(table, Some("accounts" | "broker_selector_setup"))
            || !REASONS.contains(&reason)
            || !ORIGINS.contains(&provenance)
        {
            return Err(invalid());
        }
        let text = std::str::from_utf8(raw).map_err(|_| invalid())?;
        let Value::Array(parts) = pyjson::parse(text).map_err(|_| invalid())? else {
            return Err(invalid());
        };
        let [Value::Int(tag), cells, snapshot] = parts.as_slice() else {
            return Err(invalid());
        };
        if tag != "1" || envelope(cells, snapshot) != raw {
            return Err(invalid());
        }
        let is_account = table == Some("accounts");
        let columns: &[&str] = if is_account {
            &ACCOUNT_COLUMNS
        } else {
            &SETUP_COLUMNS
        };
        let decoded = decode_cells(cells, columns, source_version == Some(0))?;
        if is_account {
            account_storage(&decoded)?;
        }
        if source_version == Some(0) {
            if !is_account || *snapshot != Value::Null || provenance != ORIGINS[0] {
                return Err(invalid());
            }
            match legacy_identity(&decoded) {
                Err(found) if found == reason => {}
                Ok(_) if reason == "legacy_identity_collision" => {}
                _ => return Err(invalid()),
            }
            continue;
        }
        let original = decode_cells(snapshot, &VERSION_COLUMNS, false)?;
        let original_generation = cell(&original, "generation").int();
        if cell(&decoded, "adapter_id").text() != Some(BRIDGE_ADAPTER)
            || cell(&decoded, "account_id").text() != Some(BRIDGE_ACCOUNT)
            || cell(&original, "adapter_id").text() != Some(BRIDGE_ADAPTER)
            || cell(&original, "account_id").text() != Some(BRIDGE_ACCOUNT)
            || !original_generation.is_some_and(|value| (1..GENERATION_MAX).contains(&value))
            || cell(&original, "present").int() != Some(1)
            || cell(&original, "origin").text() != Some(provenance)
            || reason != RESERVED
        {
            return Err(invalid());
        }
        let tombstone = rows(
            connection,
            "SELECT generation,present,origin FROM credential_selector_versions WHERE adapter_id=? AND account_id=?",
            &[&BRIDGE_ADAPTER, &BRIDGE_ACCOUNT],
        )?;
        let [tombstone] = tombstone.as_slice() else {
            return Err(invalid());
        };
        if cell(tombstone, "generation").int() != original_generation.map(|value| value + 1)
            || cell(tombstone, "present").int() != Some(0)
            || cell(tombstone, "origin").text() != Some(provenance)
        {
            return Err(invalid());
        }
        if is_account {
            account_row(&decoded, BRIDGE_ADAPTER)?;
        } else {
            let text = cell(&decoded, "setup_json").text().ok_or_else(invalid)?;
            let bridge =
                BrokerSelector::new(BRIDGE_ADAPTER, BRIDGE_ACCOUNT).map_err(|_| invalid())?;
            let value = pyjson::parse(text).map_err(|_| invalid())?;
            if cell(&decoded, "present").int() != Some(1)
                || identity::normalise_setup(&bridge, &value).as_deref() != Some(text)
            {
                return Err(invalid());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_words_are_found_as_python_finds_them() {
        assert!(has_word("text collate nocase", "collate"));
        assert!(!has_word("text_collate", "collate"));
        assert!(without_rowid(") without  rowid"));
        assert!(without_rowid(")without\nrowid"));
        assert!(!without_rowid(") withoutrowid"));
        assert!(!without_rowid(") without rowids"));
    }
}
