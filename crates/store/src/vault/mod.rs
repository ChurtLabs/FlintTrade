//! The credential vault, `credentials.db`.
//!
//! The vault is the SQLite file in which FlintTrade keeps each broker
//! account's credentials, encrypted with a key derived from the master
//! password. This module reads and writes it exactly as the Python vault in
//! `flinttrade_gateway.credentials` does: the same schema text, checked
//! character for character; the same Fernet tokens and PBKDF2 keys; the same
//! selector generations; and the same migrations from every older schema,
//! with what an old vault cannot carry forward kept in quarantine rather
//! than dropped. A vault either module writes, the other opens.
//!
//! Before a migration changes anything, the whole workspace is snapshotted,
//! and every stored credential is decrypted with the password given, so a
//! wrong password stops a migration before it starts.
//!
//! The account ledger in schema 3 and 4 (`account_store_*`,
//! `account_operations`, `account_audit_outbox`) belongs to broker account
//! enrolment ([`crate::broker_accounts`]). Once a workspace is enrolled its
//! vault is written only through that ledger: the plain writes here are
//! refused with [`VaultError::Conflict`].

mod ddl;
pub(crate) mod fernet;
pub(crate) mod files;
pub(crate) mod identity;
mod migrate;
mod validate;

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension as _, TransactionBehavior, params};

pub use identity::{BrokerSelector, GENERATION_MAX, SelectorInvalid};

use crate::lease::WorkspaceLease;
use crate::pyjson::{self, Style, Value};
use crate::snapshot::{Snapshot, SnapshotError};
use crate::sqlite::{self, Durability, OpenOptions};

/// The vault's file name in the workspace.
pub const VAULT_FILE: &str = "credentials.db";
/// The schema version this module reads and writes.
pub const SCHEMA_VERSION: i64 = 4;

/// Where a selector's credentials first came from.
pub const ORIGINS: [&str; 4] = [
    "legacy_pre_workspace_authority",
    "legacy_interim_candidate",
    "legacy_interim_writer",
    "managed",
];
/// Made before workspaces had an identity; a fresh sign-in adopts it.
pub(crate) const LEGACY: &str = ORIGINS[0];
const CANDIDATE: &str = ORIGINS[1];
pub(crate) const MANAGED: &str = ORIGINS[3];

/// Why a vault operation failed. [`VaultError::code`] gives the same stable
/// code the Python vault raises.
#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    /// No credentials, setup or selector by that name.
    #[error("credential_not_found")]
    NotFound,
    /// The version given is not the selector's current version.
    #[error("credential_stale")]
    Stale,
    /// The change would conflict with another account or reach the limit.
    #[error("credential_conflict")]
    Conflict,
    /// The selector, broker, label or credentials are not acceptable.
    #[error("credential_validation_failed")]
    Validation,
    /// The vault is not one this module recognises, or is damaged.
    #[error("credential_vault_invalid")]
    Invalid,
    /// The vault's files are readable by others and must be made private.
    #[error("credential_vault_hardening_required")]
    HardeningRequired,
    /// A credential did not decrypt with this password.
    #[error("credential_operation_failed")]
    Unreadable,
    /// The enrolled vault's account ledger does not hold together.
    #[error("account_transaction_unavailable")]
    Ledger,
    /// The snapshot before a migration failed, so nothing was changed.
    #[error("credential_vault_snapshot_failed: {0}")]
    Snapshot(#[from] SnapshotError),
    /// SQLite failed.
    #[error("credential_operation_failed: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// The files could not be read or written.
    #[error("credential_operation_failed: {0}")]
    Io(#[from] std::io::Error),
}

impl VaultError {
    /// The stable code, as the Python vault raises it.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            VaultError::NotFound => "credential_not_found",
            VaultError::Stale => "credential_stale",
            VaultError::Conflict => "credential_conflict",
            VaultError::Validation => "credential_validation_failed",
            VaultError::Invalid => "credential_vault_invalid",
            VaultError::HardeningRequired => "credential_vault_hardening_required",
            VaultError::Ledger => "account_transaction_unavailable",
            VaultError::Snapshot(_) => "credential_vault_snapshot_failed",
            VaultError::Unreadable | VaultError::Sqlite(_) | VaultError::Io(_) => {
                "credential_operation_failed"
            }
        }
    }
}

impl From<files::FileProblem> for VaultError {
    fn from(problem: files::FileProblem) -> Self {
        match problem {
            files::FileProblem::Unsafe => VaultError::Invalid,
            files::FileProblem::NotHardened => VaultError::HardeningRequired,
            files::FileProblem::Io(error) => VaultError::Io(error),
        }
    }
}

pub(crate) type Result<T> = std::result::Result<T, VaultError>;

/// One selector's generation in one vault. Every change to a selector's
/// credentials or setup moves its generation on by one, and a write must name
/// the version it expects, so two writers cannot both win.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialVersion {
    /// The selector.
    pub selector: BrokerSelector,
    /// The vault's identity, a version-4 UUID.
    pub vault_incarnation: String,
    /// The generation, 0 for a selector the vault has never held.
    pub generation: i64,
}

/// Where a selector stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectorState {
    /// Its current version.
    pub version: CredentialVersion,
    /// Whether it holds credentials or setup.
    pub present: bool,
    /// Whether it holds credentials.
    pub credential_present: bool,
    /// Whether it holds a setup record.
    pub setup_present: bool,
    /// Where it came from, if the vault has ever held it.
    pub origin: Option<String>,
}

/// One account's details, without its credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// The selector.
    pub selector: BrokerSelector,
    /// The broker.
    pub broker: String,
    /// The label shown for it.
    pub label: String,
    /// Whether it is marked primary.
    pub is_primary: bool,
    /// When it was first stored, as Python's `datetime.isoformat()` wrote it.
    pub created_at: String,
    /// Its current version.
    pub version: CredentialVersion,
}

/// One quarantined row, without its contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quarantined {
    /// The quarantine entry's id.
    pub quarantine_id: String,
    /// The vault the row came from.
    pub source_vault_incarnation: String,
    /// The row's generation.
    pub row_generation: i64,
    /// Why it was quarantined.
    pub reason: String,
    /// Where it came from.
    pub provenance: String,
}

/// What opening the vault did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    /// The vault was already at schema 4.
    Current,
    /// A new, empty vault was created.
    Created,
    /// The vault was migrated from an older schema, after this snapshot.
    Migrated {
        /// The schema it was at.
        from: i64,
        /// The snapshot taken first.
        snapshot: String,
    },
}

/// An open vault. Each operation opens its own connection and transaction,
/// as the Python vault does, so the two can take turns on one file.
pub struct Vault {
    path: PathBuf,
    password: Vec<u8>,
    incarnation: String,
}

impl std::fmt::Debug for Vault {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Vault")
            .field("path", &self.path)
            .field("incarnation", &self.incarnation)
            .finish()
    }
}

impl Drop for Vault {
    fn drop(&mut self) {
        self.password.fill(0);
    }
}

impl Vault {
    /// Open the workspace's vault, creating it if there is none and migrating
    /// it to schema 4 if it is older. A migration first decrypts every stored
    /// credential with `password` and snapshots the workspace.
    ///
    /// # Errors
    ///
    /// [`VaultError::Invalid`] for anything the Python vault would refuse,
    /// [`VaultError::HardeningRequired`] if its files are not private,
    /// [`VaultError::Unreadable`] if a migration finds a credential this
    /// password does not open, and [`VaultError::Ledger`] if an enrolled
    /// schema-3 vault's ledger does not hold together.
    pub fn open(lease: &WorkspaceLease, password: &str) -> Result<(Vault, Opened)> {
        let path = lease.workspace().join(VAULT_FILE);
        let mut vault = Vault {
            path,
            password: password.as_bytes().to_vec(),
            incarnation: String::new(),
        };
        let exists = files::check_family(&vault.path)?;
        let fresh = if exists {
            if std::fs::metadata(&vault.path)?.len() == 0 {
                return Err(VaultError::Invalid);
            }
            false
        } else {
            files::create_private(&vault.path)?;
            true
        };
        let (incarnation, opened) = migrate::initialise(&vault, lease, fresh)?;
        vault.incarnation = incarnation;
        Ok((vault, opened))
    }

    /// The vault's identity.
    #[must_use]
    pub fn incarnation(&self) -> &str {
        &self.incarnation
    }

    /// The vault file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn connect(&self) -> Result<Connection> {
        files::check_family(&self.path)?;
        let connection = sqlite::open(
            &self.path,
            OpenOptions {
                durability: Durability::Full,
                strict_existing: true,
                ..OpenOptions::default()
            },
        )?;
        files::check_family(&self.path)?;
        let journal: String = connection.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
        let synchronous: i64 = connection.query_row("PRAGMA synchronous", [], |row| row.get(0))?;
        if journal != "wal" || synchronous != 2 {
            return Err(VaultError::Invalid);
        }
        Ok(connection)
    }

    /// Run `work` in one transaction on a validated schema-4 vault, checking
    /// the vault again before committing.
    fn transaction<T>(
        &self,
        write: bool,
        work: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T>,
    ) -> Result<T> {
        self.transact(write, false, work)
    }

    /// [`Self::transaction`]; `ledger` says the account ledger is the one
    /// asking, which alone writes to an enrolled vault.
    pub(crate) fn transact<T, E: From<VaultError>>(
        &self,
        write: bool,
        ledger: bool,
        work: impl FnOnce(&rusqlite::Transaction<'_>) -> std::result::Result<T, E>,
    ) -> std::result::Result<T, E> {
        let mut connection = self.connect()?;
        let behavior = if write {
            TransactionBehavior::Immediate
        } else {
            TransactionBehavior::Deferred
        };
        let transaction = connection
            .transaction_with_behavior(behavior)
            .map_err(VaultError::from)?;
        self.check(&transaction)?;
        if write && !ledger && enrolled(&transaction)? {
            return Err(VaultError::Conflict.into());
        }
        let value = work(&transaction)?;
        self.check(&transaction)?;
        files::check_family(&self.path).map_err(VaultError::from)?;
        transaction.commit().map_err(VaultError::from)?;
        Ok(value)
    }

    fn check(&self, connection: &Connection) -> Result<()> {
        let incarnation = validate::authority(connection, SCHEMA_VERSION, false)?;
        if incarnation != self.incarnation {
            return Err(VaultError::Stale);
        }
        Ok(())
    }

    fn version(&self, selector: &BrokerSelector, generation: i64) -> CredentialVersion {
        CredentialVersion {
            selector: selector.clone(),
            vault_incarnation: self.incarnation.clone(),
            generation,
        }
    }

    pub(crate) fn state(
        &self,
        connection: &Connection,
        selector: &BrokerSelector,
    ) -> Result<SelectorState> {
        let row: Option<(i64, i64, String)> = connection
            .query_row(
                "SELECT generation,present,origin FROM credential_selector_versions WHERE adapter_id=? AND account_id=?",
                params![selector.adapter_id(), selector.account_id()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let setup: Option<i64> = connection
            .query_row(
                "SELECT present FROM broker_selector_setup WHERE adapter_id=? AND account_id=?",
                params![selector.adapter_id(), selector.account_id()],
                |row| row.get(0),
            )
            .optional()?;
        Ok(SelectorState {
            version: self.version(selector, row.as_ref().map_or(0, |row| row.0)),
            present: row.as_ref().is_some_and(|row| row.1 != 0),
            credential_present: account_row(connection, selector)?.is_some(),
            setup_present: setup.is_some_and(|present| present != 0),
            origin: row.map(|row| row.2),
        })
    }

    fn available(&self, connection: &Connection, selector: &BrokerSelector) -> Result<()> {
        if selector.is_bridge()
            || self.state(connection, selector)?.origin.as_deref() == Some(CANDIDATE)
        {
            return Err(VaultError::Conflict);
        }
        Ok(())
    }

    pub(crate) fn expect(
        &self,
        connection: &Connection,
        selector: &BrokerSelector,
        expected: &CredentialVersion,
    ) -> Result<()> {
        if !identity::is_canonical_uuid4(&expected.vault_incarnation)
            || !(0..=GENERATION_MAX).contains(&expected.generation)
        {
            return Err(VaultError::Validation);
        }
        if *expected != self.state(connection, selector)?.version {
            return Err(VaultError::Stale);
        }
        self.available(connection, selector)
    }

    pub(crate) fn check_bump(
        &self,
        connection: &Connection,
        selector: &BrokerSelector,
    ) -> Result<()> {
        if self.state(connection, selector)?.version.generation == GENERATION_MAX {
            return Err(VaultError::Conflict);
        }
        Ok(())
    }

    pub(crate) fn bump(
        &self,
        connection: &Connection,
        selector: &BrokerSelector,
    ) -> Result<CredentialVersion> {
        self.check_bump(connection, selector)?;
        let current = self.state(connection, selector)?;
        let generation = current.version.generation + 1;
        connection.execute(
            "INSERT INTO credential_selector_versions VALUES(?,?,?,?,?)
                        ON CONFLICT(adapter_id,account_id) DO UPDATE SET
                        generation=excluded.generation,present=excluded.present",
            params![
                selector.adapter_id(),
                selector.account_id(),
                generation,
                i64::from(current.credential_present || current.setup_present),
                current.origin.as_deref().unwrap_or(MANAGED),
            ],
        )?;
        Ok(self.version(selector, generation))
    }

    /// Where a selector stands.
    ///
    /// # Errors
    ///
    /// As for any read of the vault.
    pub fn selector_state(&self, selector: &BrokerSelector) -> Result<SelectorState> {
        self.transaction(false, |connection| self.state(connection, selector))
    }

    /// Whether broker account enrolment has taken over this vault.
    ///
    /// # Errors
    ///
    /// As for any read of the vault.
    pub fn account_enrolled(&self) -> Result<bool> {
        self.transaction(false, |connection| {
            let enrolled: i64 = connection.query_row(
                "SELECT account_enrolled FROM credential_vault_metadata WHERE singleton=1",
                [],
                |row| row.get(0),
            )?;
            Ok(enrolled != 0)
        })
    }

    /// One account's details, or `None` if it holds no credentials.
    ///
    /// # Errors
    ///
    /// As for any read of the vault.
    pub fn account(&self, selector: &BrokerSelector) -> Result<Option<Account>> {
        if selector.is_bridge() {
            return Ok(None);
        }
        self.transaction(false, |connection| {
            let state = self.state(connection, selector)?;
            if state.origin.as_deref() == Some(CANDIDATE) {
                return Ok(None);
            }
            Ok(account_row(connection, selector)?.map(|row| Account {
                selector: selector.clone(),
                broker: row.broker,
                label: row.label,
                is_primary: row.is_primary,
                created_at: row.created_at,
                version: state.version,
            }))
        })
    }

    /// Every account the vault lists, oldest first, as the Python vault's
    /// `list_accounts` gives them.
    ///
    /// # Errors
    ///
    /// As for any read of the vault.
    pub fn accounts(&self) -> Result<Vec<Account>> {
        self.transaction(false, |connection| {
            let mut statement = connection.prepare(
                "SELECT a.adapter_id,a.account_id,a.broker,a.label,a.is_primary,a.created_at,v.generation
                 FROM accounts a JOIN credential_selector_versions v
                 ON a.adapter_id=v.adapter_id AND a.account_id=v.account_id
                 WHERE v.origin!=? AND a.adapter_id!=? ORDER BY a.created_at",
            )?;
            let rows = statement.query_map(params![CANDIDATE, identity::BRIDGE_ADAPTER], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, i64>(6)?,
                ))
            })?;
            let mut accounts = Vec::new();
            for row in rows {
                let (adapter, account, broker, label, primary, created_at, generation) = row?;
                let selector = BrokerSelector::new(&adapter, &account).map_err(|_| VaultError::Invalid)?;
                let version = self.version(&selector, generation);
                accounts.push(Account { selector, broker, label, is_primary: primary != 0, created_at, version });
            }
            Ok(accounts)
        })
    }

    /// A selector's credentials, decrypted.
    ///
    /// # Errors
    ///
    /// [`VaultError::NotFound`] if it holds none, [`VaultError::Unreadable`]
    /// if they do not decrypt with this password.
    pub fn credentials(&self, selector: &BrokerSelector) -> Result<Value> {
        if selector.is_bridge() {
            return Err(VaultError::NotFound);
        }
        self.transaction(false, |connection| {
            if self.state(connection, selector)?.origin.as_deref() == Some(CANDIDATE) {
                return Err(VaultError::NotFound);
            }
            let row = account_row(connection, selector)?.ok_or(VaultError::NotFound)?;
            self.decrypt(&row.salt, &row.encrypted)
        })
    }

    /// A selector's setup record.
    ///
    /// # Errors
    ///
    /// [`VaultError::NotFound`] if it holds none.
    pub fn setup(&self, selector: &BrokerSelector) -> Result<Value> {
        if selector.is_bridge() {
            return Err(VaultError::NotFound);
        }
        self.transaction(false, |connection| {
            if self.state(connection, selector)?.origin.as_deref() == Some(CANDIDATE) {
                return Err(VaultError::NotFound);
            }
            let text: String = connection
                .query_row(
                    "SELECT setup_json FROM broker_selector_setup WHERE adapter_id=? AND account_id=? AND present=1",
                    params![selector.adapter_id(), selector.account_id()],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or(VaultError::NotFound)?;
            pyjson::parse(&text).map_err(|_| VaultError::Invalid)
        })
    }

    /// Store new credentials for a selector, replacing any it holds, and
    /// return its new version.
    ///
    /// # Errors
    ///
    /// [`VaultError::Stale`] if `expected` is not its current version,
    /// [`VaultError::Validation`] for a bad selector, broker, label or
    /// payload, and [`VaultError::Conflict`] if another adapter already holds
    /// this account id or the vault is enrolled.
    pub fn put_credentials(
        &self,
        selector: &BrokerSelector,
        broker: &str,
        label: &str,
        credentials: &Value,
        expected: &CredentialVersion,
    ) -> Result<CredentialVersion> {
        mutable(selector)?;
        self.transaction(true, |connection| {
            self.expect(connection, selector, expected)?;
            self.check_bump(connection, selector)?;
            self.put(connection, selector, broker, label, credentials)?;
            self.bump(connection, selector)
        })
    }

    /// Replace the credentials a selector holds, keeping its broker and label.
    ///
    /// # Errors
    ///
    /// As for [`Vault::put_credentials`], and [`VaultError::NotFound`] if it
    /// holds none.
    pub fn update_credentials(
        &self,
        selector: &BrokerSelector,
        credentials: &Value,
        expected: &CredentialVersion,
    ) -> Result<CredentialVersion> {
        mutable(selector)?;
        self.transaction(true, |connection| {
            self.expect(connection, selector, expected)?;
            let row = account_row(connection, selector)?.ok_or(VaultError::NotFound)?;
            self.check_bump(connection, selector)?;
            self.put(connection, selector, &row.broker, &row.label, credentials)?;
            self.bump(connection, selector)
        })
    }

    /// Remove a selector's credentials.
    ///
    /// # Errors
    ///
    /// As for [`Vault::put_credentials`].
    pub fn remove_credentials(
        &self,
        selector: &BrokerSelector,
        expected: &CredentialVersion,
    ) -> Result<CredentialVersion> {
        self.remove(selector, expected, true, false)
    }

    /// Remove a selector's setup record.
    ///
    /// # Errors
    ///
    /// As for [`Vault::put_credentials`].
    pub fn remove_setup(
        &self,
        selector: &BrokerSelector,
        expected: &CredentialVersion,
    ) -> Result<CredentialVersion> {
        self.remove(selector, expected, false, true)
    }

    /// Remove a selector's credentials and setup record.
    ///
    /// # Errors
    ///
    /// As for [`Vault::put_credentials`].
    pub fn remove_selector(
        &self,
        selector: &BrokerSelector,
        expected: &CredentialVersion,
    ) -> Result<CredentialVersion> {
        self.remove(selector, expected, true, true)
    }

    /// The quarantined rows, by id.
    ///
    /// # Errors
    ///
    /// As for any read of the vault.
    pub fn quarantine(&self) -> Result<Vec<Quarantined>> {
        self.transaction(false, |connection| {
            let mut statement = connection.prepare(
                "SELECT quarantine_id,source_vault_incarnation,row_generation,reason,provenance
                 FROM credential_quarantine ORDER BY quarantine_id",
            )?;
            let rows = statement.query_map([], |row| {
                Ok(Quarantined {
                    quarantine_id: row.get(0)?,
                    source_vault_incarnation: row.get(1)?,
                    row_generation: row.get(2)?,
                    reason: row.get(3)?,
                    provenance: row.get(4)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    fn remove(
        &self,
        selector: &BrokerSelector,
        expected: &CredentialVersion,
        credentials: bool,
        setup: bool,
    ) -> Result<CredentialVersion> {
        mutable(selector)?;
        self.transaction(true, |connection| {
            self.expect(connection, selector, expected)?;
            self.clear(connection, selector, credentials, setup)
        })
    }

    pub(crate) fn clear(
        &self,
        connection: &Connection,
        selector: &BrokerSelector,
        credentials: bool,
        setup: bool,
    ) -> Result<CredentialVersion> {
        self.check_bump(connection, selector)?;
        if credentials {
            connection.execute(
                "DELETE FROM accounts WHERE adapter_id=? AND account_id=?",
                params![selector.adapter_id(), selector.account_id()],
            )?;
        }
        if setup {
            connection.execute(
                "INSERT INTO broker_selector_setup VALUES(?,?,0,NULL)
                        ON CONFLICT(adapter_id,account_id) DO UPDATE SET present=0,setup_json=NULL",
                params![selector.adapter_id(), selector.account_id()],
            )?;
        }
        self.bump(connection, selector)
    }

    pub(crate) fn put(
        &self,
        connection: &Connection,
        selector: &BrokerSelector,
        broker: &str,
        label: &str,
        credentials: &Value,
    ) -> Result<()> {
        metadata(selector, broker, label)?;
        if account_row(connection, selector)?.is_none() {
            not_taken(connection, selector)?;
        }
        let (salt, encrypted) = self.encrypt(credentials)?;
        connection.execute(
            "INSERT INTO accounts(account_id,adapter_id,broker,label,salt,encrypted_creds,is_primary,created_at)
                        VALUES(?,?,?,?,?,?,0,?) ON CONFLICT(adapter_id,account_id) DO UPDATE SET
                        broker=excluded.broker,label=excluded.label,salt=excluded.salt,encrypted_creds=excluded.encrypted_creds",
            params![selector.account_id(), selector.adapter_id(), broker, label, salt, encrypted, now_isoformat()],
        )?;
        Ok(())
    }

    /// Encrypt a credentials object as the Python vault does: a fresh salt,
    /// and the payload as `json.dumps` writes it.
    pub(crate) fn encrypt(&self, credentials: &Value) -> Result<(Vec<u8>, Vec<u8>)> {
        if !matches!(credentials, Value::Object(_)) {
            return Err(VaultError::Validation);
        }
        let mut salt = vec![0_u8; fernet::SALT_BYTES];
        let mut iv = [0_u8; 16];
        getrandom::fill(&mut salt)
            .map_err(|_| VaultError::Io(std::io::Error::other("random source")))?;
        getrandom::fill(&mut iv)
            .map_err(|_| VaultError::Io(std::io::Error::other("random source")))?;
        let plaintext = pyjson::dumps(credentials, Style::DEFAULT);
        let seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        let token = fernet::Key::derive(&self.password, &salt).encrypt_with(
            plaintext.as_bytes(),
            seconds,
            iv,
        );
        Ok((salt, token))
    }

    /// Decrypt a stored token. Like the Python vault, the payload must be a
    /// JSON object.
    pub(crate) fn decrypt(&self, salt: &[u8], token: &[u8]) -> Result<Value> {
        let plaintext = fernet::Key::derive(&self.password, salt)
            .decrypt(token)
            .map_err(|_| VaultError::Unreadable)?;
        let text = String::from_utf8(plaintext).map_err(|_| VaultError::Unreadable)?;
        let value = pyjson::parse(&text).map_err(|_| VaultError::Unreadable)?;
        if !matches!(value, Value::Object(_)) {
            return Err(VaultError::Validation);
        }
        Ok(value)
    }
}

/// Whether the account ledger has taken over this vault's writes.
fn enrolled(connection: &Connection) -> Result<bool> {
    Ok(connection
        .query_row("SELECT 1 FROM account_store_head", [], |_| Ok(()))
        .optional()?
        .is_some())
}

/// One account id belongs to one adapter at a time.
pub(crate) fn not_taken(connection: &Connection, selector: &BrokerSelector) -> Result<()> {
    let taken = connection
        .query_row(
            "SELECT 1 FROM credential_selector_versions WHERE account_id=? AND adapter_id!=? AND present=1 LIMIT 1",
            params![selector.account_id(), selector.adapter_id()],
            |_| Ok(()),
        )
        .optional()?;
    if taken.is_some() {
        return Err(VaultError::Conflict);
    }
    Ok(())
}

fn mutable(selector: &BrokerSelector) -> Result<()> {
    if selector.is_bridge() {
        Err(VaultError::Validation)
    } else {
        Ok(())
    }
}

/// The broker must itself be a valid adapter id for the account, and equal
/// the selector's adapter.
fn metadata(selector: &BrokerSelector, broker: &str, _label: &str) -> Result<()> {
    if BrokerSelector::new(broker, selector.account_id()).is_err()
        || (!selector.is_bridge() && broker != selector.adapter_id())
    {
        return Err(VaultError::Validation);
    }
    Ok(())
}

pub(crate) struct AccountRow {
    broker: String,
    label: String,
    salt: Vec<u8>,
    encrypted: Vec<u8>,
    is_primary: bool,
    created_at: String,
}

fn account_row(connection: &Connection, selector: &BrokerSelector) -> Result<Option<AccountRow>> {
    Ok(connection
        .query_row(
            "SELECT broker,label,salt,encrypted_creds,is_primary,created_at FROM accounts WHERE adapter_id=? AND account_id=?",
            params![selector.adapter_id(), selector.account_id()],
            |row| {
                Ok(AccountRow {
                    broker: row.get(0)?,
                    label: row.get(1)?,
                    salt: row.get(2)?,
                    encrypted: row.get(3)?,
                    is_primary: row.get::<_, i64>(4)? != 0,
                    created_at: row.get(5)?,
                })
            },
        )
        .optional()?)
}

/// `datetime.now(UTC).isoformat()`: microseconds when they are not zero,
/// and `+00:00`.
fn now_isoformat() -> String {
    let now = time::OffsetDateTime::now_utc();
    let date = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        now.year(),
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    );
    match now.microsecond() {
        0 => format!("{date}+00:00"),
        micros => format!("{date}.{micros:06}+00:00"),
    }
}

/// Take a snapshot of the workspace before a migration.
pub(crate) fn snapshot_before(lease: &WorkspaceLease, from: i64) -> Result<String> {
    Ok(
        Snapshot::take(lease, &format!("vault-schema-{from}-to-{SCHEMA_VERSION}"))?
            .name()
            .to_owned(),
    )
}
