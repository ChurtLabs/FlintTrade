//! The vault's DDL, copied verbatim from the Python vault. The Python vault
//! compares each table's stored `CREATE` text with these strings exactly, so
//! not one character may change.

pub(super) const ACCOUNTS: &str = r#"CREATE TABLE "accounts" (
    account_id TEXT NOT NULL, adapter_id TEXT NOT NULL,
    broker TEXT NOT NULL, label TEXT NOT NULL, salt BLOB NOT NULL,
    encrypted_creds BLOB NOT NULL, is_primary INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL,
    PRIMARY KEY(adapter_id, account_id)
)"#;
pub(super) const ACCOUNTS_INDEX: &str =
    r#"CREATE INDEX idx_accounts_account_id ON accounts(account_id)"#;

pub(super) const METADATA_V1: &str = r#"CREATE TABLE credential_vault_metadata (
        singleton INTEGER PRIMARY KEY CHECK(singleton=1),
        schema_version INTEGER NOT NULL CHECK(typeof(schema_version)='integer' AND schema_version=1),
        vault_incarnation TEXT NOT NULL
    )"#;
pub(super) const METADATA_V2: &str = r#"CREATE TABLE credential_vault_metadata (
        singleton INTEGER PRIMARY KEY CHECK(singleton=1),
        schema_version INTEGER NOT NULL CHECK(typeof(schema_version)='integer' AND schema_version=2),
        vault_incarnation TEXT NOT NULL
    )"#;
pub(super) const METADATA_V3: &str = r#"CREATE TABLE credential_vault_metadata (
        singleton INTEGER PRIMARY KEY CHECK(singleton=1),
        schema_version INTEGER NOT NULL CHECK(typeof(schema_version)='integer' AND schema_version=3),
        vault_incarnation TEXT NOT NULL,
        account_enrolled INTEGER NOT NULL CHECK(typeof(account_enrolled)='integer' AND account_enrolled IN (0,1))
    )"#;
pub(super) const METADATA_V4: &str = r#"CREATE TABLE credential_vault_metadata (
        singleton INTEGER PRIMARY KEY CHECK(singleton=1),
        schema_version INTEGER NOT NULL CHECK(typeof(schema_version)='integer' AND schema_version=4),
        vault_incarnation TEXT NOT NULL,
        account_enrolled INTEGER NOT NULL CHECK(typeof(account_enrolled)='integer' AND account_enrolled IN (0,1))
    )"#;
pub(super) const CREDENTIAL_SELECTOR_VERSIONS: &str = r#"CREATE TABLE credential_selector_versions (
        adapter_id TEXT NOT NULL, account_id TEXT NOT NULL,
        generation INTEGER NOT NULL CHECK(typeof(generation)='integer' AND generation BETWEEN 1 AND 9223372036854775807),
        present INTEGER NOT NULL CHECK(typeof(present)='integer' AND present IN (0,1)),
        origin TEXT NOT NULL CHECK(origin IN ('legacy_pre_workspace_authority','legacy_interim_candidate',
                                             'legacy_interim_writer','managed')),
        PRIMARY KEY(adapter_id, account_id)
    )"#;
pub(super) const BROKER_SELECTOR_SETUP: &str = r#"CREATE TABLE broker_selector_setup (
        adapter_id TEXT NOT NULL, account_id TEXT NOT NULL,
        present INTEGER NOT NULL CHECK(typeof(present)='integer' AND present IN (0,1)),
        setup_json TEXT,
        CHECK((present=0 AND setup_json IS NULL) OR (present=1 AND typeof(setup_json)='text')),
        PRIMARY KEY(adapter_id, account_id)
    )"#;
pub(super) const CREDENTIAL_QUARANTINE: &str = r#"CREATE TABLE credential_quarantine (
    quarantine_id TEXT NOT NULL PRIMARY KEY,
    source_vault_incarnation TEXT NOT NULL,
    source_schema_version INTEGER NOT NULL
        CHECK(typeof(source_schema_version)='integer' AND source_schema_version IN (0,1)),
    source_table TEXT NOT NULL CHECK(source_table IN ('accounts','broker_selector_setup')),
    source_rowid INTEGER NOT NULL CHECK(typeof(source_rowid)='integer'),
    row_generation INTEGER NOT NULL
        CHECK(typeof(row_generation)='integer' AND row_generation BETWEEN 1 AND 9223372036854775807),
    reason TEXT NOT NULL CHECK(reason IN ('legacy_identity_invalid','legacy_role_unresolved',
        'legacy_identity_collision','reserved_openalgo_default')),
    provenance TEXT NOT NULL CHECK(provenance IN ('legacy_pre_workspace_authority','legacy_interim_candidate',
        'legacy_interim_writer','managed')),
    raw_record BLOB NOT NULL CHECK(typeof(raw_record)='blob'),
    UNIQUE(source_vault_incarnation,source_schema_version,source_table,source_rowid)
)"#;
pub(super) const ACCOUNT_STORE_KEY: &str = r#"CREATE TABLE account_store_key (
        singleton INTEGER PRIMARY KEY CHECK(singleton=1),
        salt BLOB NOT NULL CHECK(typeof(salt)='blob' AND length(salt)=16),
        encrypted_creds BLOB NOT NULL CHECK(typeof(encrypted_creds)='blob')
    )"#;
pub(super) const ACCOUNT_STORE_HEAD: &str = r#"CREATE TABLE account_store_head (
        singleton INTEGER PRIMARY KEY CHECK(singleton=1),
        body TEXT NOT NULL CHECK(typeof(body)='text'),
        mac TEXT NOT NULL CHECK(typeof(mac)='text' AND length(mac)=64)
    )"#;
pub(super) const ACCOUNT_OPERATIONS: &str = r#"CREATE TABLE account_operations (
        operation_id TEXT NOT NULL PRIMARY KEY,
        body TEXT NOT NULL CHECK(typeof(body)='text'),
        request_mac TEXT NOT NULL CHECK(typeof(request_mac)='text' AND length(request_mac)=64),
        private_salt BLOB, private_cipher BLOB,
        plan_salt BLOB, plan_cipher BLOB,
        mac TEXT NOT NULL CHECK(typeof(mac)='text' AND length(mac)=64),
        CHECK((private_salt IS NULL AND private_cipher IS NULL) OR
              (typeof(private_salt)='blob' AND length(private_salt)=16 AND typeof(private_cipher)='blob')),
        CHECK((plan_salt IS NULL AND plan_cipher IS NULL) OR
              (typeof(plan_salt)='blob' AND length(plan_salt)=16 AND typeof(plan_cipher)='blob'))
    )"#;
pub(super) const ACCOUNT_AUDIT_OUTBOX: &str = r#"CREATE TABLE account_audit_outbox (
    operation_id TEXT NOT NULL PRIMARY KEY,
    event_id TEXT NOT NULL UNIQUE,
    body TEXT NOT NULL CHECK(typeof(body)='text'),
    delivered INTEGER NOT NULL CHECK(typeof(delivered)='integer' AND delivered IN (0,1)),
    mac TEXT NOT NULL CHECK(typeof(mac)='text' AND length(mac)=64)
)"#;

/// The tables each schema version holds besides `accounts`, with their DDL.
pub(super) fn tables(version: i64) -> &'static [(&'static str, &'static str)] {
    match version {
        1 => &[
            ("credential_vault_metadata", METADATA_V1),
            ("credential_selector_versions", CREDENTIAL_SELECTOR_VERSIONS),
            ("broker_selector_setup", BROKER_SELECTOR_SETUP),
        ],
        2 => &[
            ("credential_vault_metadata", METADATA_V2),
            ("credential_selector_versions", CREDENTIAL_SELECTOR_VERSIONS),
            ("broker_selector_setup", BROKER_SELECTOR_SETUP),
            ("credential_quarantine", CREDENTIAL_QUARANTINE),
        ],
        3 => &[
            ("credential_vault_metadata", METADATA_V3),
            ("credential_selector_versions", CREDENTIAL_SELECTOR_VERSIONS),
            ("broker_selector_setup", BROKER_SELECTOR_SETUP),
            ("credential_quarantine", CREDENTIAL_QUARANTINE),
            ("account_store_key", ACCOUNT_STORE_KEY),
            ("account_store_head", ACCOUNT_STORE_HEAD),
            ("account_operations", ACCOUNT_OPERATIONS),
        ],
        4 => &[
            ("credential_vault_metadata", METADATA_V4),
            ("credential_selector_versions", CREDENTIAL_SELECTOR_VERSIONS),
            ("broker_selector_setup", BROKER_SELECTOR_SETUP),
            ("credential_quarantine", CREDENTIAL_QUARANTINE),
            ("account_store_key", ACCOUNT_STORE_KEY),
            ("account_store_head", ACCOUNT_STORE_HEAD),
            ("account_operations", ACCOUNT_OPERATIONS),
            ("account_audit_outbox", ACCOUNT_AUDIT_OUTBOX),
        ],
        _ => &[],
    }
}
