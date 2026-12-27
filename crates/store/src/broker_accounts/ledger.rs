//! The account ledger inside the vault: its rows, the keyed digests that tie
//! them together, and the check made before and after every transaction.
//!
//! `account_operations` holds one row per operation, `account_audit_outbox`
//! one event per finished operation, and `account_store_head` the enrolment,
//! the last change, which operation is in progress, and a digest of every
//! other row. Each is signed with a key the vault password encrypts, so a
//! row edited, removed or put back from a copy is found.

use std::collections::BTreeMap;

use hmac::{Hmac, KeyInit as _, Mac as _};
use rusqlite::{Connection, OptionalExtension as _, params};
use sha2::Sha256;

use super::contracts::{
    Intent, Operation, Plan, Record, Request, Stage, Witness, canonical, ensure, field, is_digest,
    maybe, object, optional, read, sha256, text,
};
use super::{BrokerAccountsError, Result};
use crate::pyjson::Value;
use crate::vault::identity::uuid4_from;
use crate::vault::{BrokerSelector, Vault, VaultError};

/// The most operations one ledger keeps.
pub(super) const MAX_OPERATIONS: i64 = 10_000;

type Sealed = (Vec<u8>, Vec<u8>);

/// The ledger of one vault, unlocked.
pub(crate) struct Ledger {
    key: [u8; 32],
    sealed_key: Sealed,
    incarnation: String,
}

impl Drop for Ledger {
    fn drop(&mut self) {
        self.key.fill(0);
    }
}

/// The ledger's first row.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Head {
    pub(super) intent: Intent,
    /// The last change; `None` until the settings hold the enrolment too.
    pub(super) witness: Option<Witness>,
    /// The operation in progress. There is one at a time.
    pub(super) claim: Option<String>,
    pub(super) operations: i64,
    /// `None` only in a schema-3 vault.
    rows: Option<String>,
}

impl Head {
    pub(super) fn new(intent: Intent) -> Self {
        Self {
            intent,
            witness: None,
            claim: None,
            operations: 0,
            rows: None,
        }
    }
}

impl Record for Head {
    fn value(&self) -> Value {
        let mut value = object([
            ("intent", self.intent.value()),
            ("witness", optional(self.witness.as_ref(), Record::value)),
            ("claim", optional(self.claim.as_deref(), text)),
            ("operation_count", Value::int(self.operations)),
        ]);
        if let Some(rows) = &self.rows {
            value.set("operations_digest", text(rows));
        }
        value
    }

    fn from(value: &Value) -> Result<Self> {
        let word = |value: &Value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or(BrokerAccountsError::Contract)
        };
        Ok(Self {
            intent: Record::from(field(value, "intent")?)?,
            witness: maybe(value, "witness", Record::from)?,
            claim: maybe(value, "claim", word)?,
            operations: field(value, "operation_count")?
                .as_i64()
                .ok_or(BrokerAccountsError::Contract)?,
            rows: value.get("operations_digest").map(word).transpose()?,
        })
    }
}

/// One operation's row.
pub(super) struct Row {
    pub(super) operation: Operation,
    pub(super) request_mac: String,
    /// The whole request, encrypted, until the operation ends.
    pub(super) private: Option<Sealed>,
    /// The planned change, encrypted, while there is one.
    pub(super) plan: Option<Sealed>,
}

/// An audit event waiting to be written to the audit log.
pub(super) struct Pending {
    pub(super) operation_id: String,
    /// Its id and its text.
    pub(super) event: (String, String),
}

struct Stored {
    operation_id: String,
    body: String,
    request_mac: String,
    private: Option<Sealed>,
    plan: Option<Sealed>,
    mac: String,
}

const COLUMNS: &str =
    "operation_id,body,request_mac,private_salt,private_cipher,plan_salt,plan_cipher,mac";

fn stored(row: &rusqlite::Row<'_>) -> rusqlite::Result<Stored> {
    Ok(Stored {
        operation_id: row.get(0)?,
        body: row.get(1)?,
        request_mac: row.get(2)?,
        private: Option::zip(row.get(3)?, row.get(4)?),
        plan: Option::zip(row.get(5)?, row.get(6)?),
        mac: row.get(7)?,
    })
}

impl Ledger {
    /// Unlocks the ledger's key.
    pub(crate) fn open(
        vault: &Vault,
        connection: &Connection,
        incarnation: &str,
    ) -> std::result::Result<Self, VaultError> {
        let sealed_key: Sealed = connection.query_row(
            "SELECT salt,encrypted_creds FROM account_store_key",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let secret = vault.decrypt(&sealed_key.0, &sealed_key.1)?;
        let key = match &secret {
            Value::Object(entries)
                if entries.len() == 3
                    && secret.get("schema") == Some(&Value::int(1))
                    && secret.get("vault_incarnation") == Some(&text(incarnation)) =>
            {
                secret.get("mac_key").and_then(Value::as_str)
            }
            _ => None,
        };
        let key = key
            .filter(|key| is_digest(key))
            .and_then(unhex)
            .ok_or(VaultError::Ledger)?;
        Ok(Self {
            key,
            sealed_key,
            incarnation: incarnation.to_owned(),
        })
    }

    /// Brings a schema-3 ledger to schema 4: checks it, adds the audit
    /// outbox with an event for every finished operation, and signs the head
    /// again over them. Returns whether the vault is enrolled.
    pub(crate) fn upgrade(
        &self,
        connection: &Connection,
        outbox: &str,
    ) -> std::result::Result<bool, VaultError> {
        let work = || -> Result<bool> {
            self.validate(connection, true)?;
            connection.execute_batch(outbox)?;
            for row in self.rows(connection)? {
                let operation: Operation = read(&row.body)?;
                if operation.stage.is_terminal() {
                    self.ensure_event(connection, &operation)?;
                }
            }
            let head = self.head(connection)?;
            if let Some(head) = &head {
                self.write_head(connection, head)?;
            }
            self.validate(connection, false)?;
            Ok(head.is_some())
        };
        work().map_err(|error| match error {
            BrokerAccountsError::Vault(error) => error,
            _ => VaultError::Ledger,
        })
    }

    fn mac(&self, domain: &str, parts: &[&[u8]]) -> String {
        let mut mac =
            Hmac::<Sha256>::new_from_slice(&self.key).expect("HMAC takes a key of any length");
        mac.update(b"account-ledger/v1/");
        mac.update(domain.as_bytes());
        for part in parts {
            mac.update(&(part.len() as u64).to_be_bytes());
            mac.update(part);
        }
        mac.finalize()
            .into_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// The digest that says two requests are the same one.
    pub(super) fn request_mac(&self, request: &Request) -> Result<String> {
        Ok(self.mac("request", &[request.text()?.as_bytes()]))
    }

    fn row_mac(&self, row: &Stored) -> String {
        let parts = |sealed: &'_ Option<Sealed>| sealed.clone().unwrap_or_default();
        let (private, plan) = (parts(&row.private), parts(&row.plan));
        self.mac(
            "operation",
            &[
                row.operation_id.as_bytes(),
                row.body.as_bytes(),
                row.request_mac.as_bytes(),
                &private.0,
                &private.1,
                &plan.0,
                &plan.1,
            ],
        )
    }

    fn event_mac(&self, operation_id: &str, event: &(String, String), delivered: i64) -> String {
        self.mac(
            "audit-outbox",
            &[
                operation_id.as_bytes(),
                event.0.as_bytes(),
                event.1.as_bytes(),
                delivered.to_string().as_bytes(),
            ],
        )
    }

    fn rows(&self, connection: &Connection) -> Result<Vec<Stored>> {
        let mut statement =
            connection.prepare(&format!("SELECT {COLUMNS} FROM account_operations"))?;
        let rows = statement.query_map([], stored)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The digest over every row but the head.
    fn rows_digest(&self, connection: &Connection) -> Result<String> {
        let mut parts: Vec<Vec<u8>> = Vec::new();
        let mut statement = connection.prepare(
            "SELECT operation_id,mac FROM account_operations ORDER BY operation_id COLLATE BINARY",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            parts.push(b"operation".to_vec());
            for column in 0..2 {
                parts.push(row.get::<_, String>(column)?.into_bytes());
            }
        }
        let mut statement = connection.prepare(
            "SELECT operation_id,event_id,mac FROM account_audit_outbox ORDER BY operation_id COLLATE BINARY",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            parts.push(b"audit".to_vec());
            for column in 0..3 {
                parts.push(row.get::<_, String>(column)?.into_bytes());
            }
        }
        let parts: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        Ok(self.mac("retained-rows", &parts))
    }

    pub(super) fn head(&self, connection: &Connection) -> Result<Option<Head>> {
        connection
            .query_row("SELECT body FROM account_store_head", [], |row| {
                row.get::<_, String>(0)
            })
            .optional()?
            .map(|body| read(&body))
            .transpose()
    }

    pub(super) fn write_head(&self, connection: &Connection, head: &Head) -> Result<()> {
        let body = Head {
            rows: Some(self.rows_digest(connection)?),
            ..head.clone()
        }
        .text()?;
        let mac = self.mac("head", &[body.as_bytes()]);
        connection.execute(
            "INSERT INTO account_store_head VALUES(1,?,?)
             ON CONFLICT(singleton) DO UPDATE SET body=excluded.body,mac=excluded.mac",
            params![body, mac],
        )?;
        Ok(())
    }

    /// One operation's row, if the ledger has it.
    pub(super) fn find(&self, connection: &Connection, operation_id: &str) -> Result<Option<Row>> {
        connection
            .query_row(
                &format!("SELECT {COLUMNS} FROM account_operations WHERE operation_id=?"),
                [operation_id],
                stored,
            )
            .optional()?
            .map(|row| {
                Ok(Row {
                    operation: read(&row.body)?,
                    request_mac: row.request_mac,
                    private: row.private,
                    plan: row.plan,
                })
            })
            .transpose()
    }

    /// The newest operation on one account.
    pub(super) fn latest(
        &self,
        connection: &Connection,
        selector: &BrokerSelector,
    ) -> Result<Option<Operation>> {
        let mut statement =
            connection.prepare("SELECT body FROM account_operations ORDER BY rowid DESC")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let operation: Operation = read(&row.get::<_, String>(0)?)?;
            if operation.request.selector == *selector {
                return Ok(Some(operation));
            }
        }
        Ok(None)
    }

    /// Writes one operation's row, its audit event once it has ended, and the
    /// head over them.
    pub(super) fn save(&self, connection: &Connection, row: &Row) -> Result<()> {
        let mut stored = Stored {
            operation_id: row.operation.request.operation_id.clone(),
            body: row.operation.text()?,
            request_mac: row.request_mac.clone(),
            private: row.private.clone(),
            plan: row.plan.clone(),
            mac: String::new(),
        };
        stored.mac = self.row_mac(&stored);
        let (private_salt, private_cipher) = stored.private.unzip();
        let (plan_salt, plan_cipher) = stored.plan.unzip();
        connection.execute(
            "INSERT INTO account_operations VALUES(?,?,?,?,?,?,?,?) ON CONFLICT(operation_id) DO UPDATE SET
             body=excluded.body,private_salt=excluded.private_salt,private_cipher=excluded.private_cipher,
             plan_salt=excluded.plan_salt,plan_cipher=excluded.plan_cipher,mac=excluded.mac",
            params![
                stored.operation_id,
                stored.body,
                stored.request_mac,
                private_salt,
                private_cipher,
                plan_salt,
                plan_cipher,
                stored.mac
            ],
        )?;
        if row.operation.stage.is_terminal() {
            self.ensure_event(connection, &row.operation)?;
        }
        if let Some(head) = self.head(connection)? {
            self.write_head(connection, &head)?;
        }
        Ok(())
    }

    fn ensure_event(&self, connection: &Connection, operation: &Operation) -> Result<()> {
        let event = self.event(operation)?;
        let operation_id = &operation.request.operation_id;
        let held: Option<(String, String)> = connection
            .query_row(
                "SELECT event_id,body FROM account_audit_outbox WHERE operation_id=?",
                [operation_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some(held) = held {
            return ensure(held == event);
        }
        connection.execute(
            "INSERT INTO account_audit_outbox VALUES(?,?,?,0,?)",
            params![
                operation_id,
                event.0,
                event.1,
                self.event_mac(operation_id, &event, 0)
            ],
        )?;
        Ok(())
    }

    /// The events not in the audit log yet: operation, event id and text.
    pub(super) fn pending(&self, connection: &Connection) -> Result<Vec<Pending>> {
        let mut statement = connection.prepare(
            "SELECT operation_id,event_id,body FROM account_audit_outbox WHERE delivered=0
             ORDER BY operation_id COLLATE BINARY",
        )?;
        let rows = statement.query_map([], |row| {
            Ok(Pending {
                operation_id: row.get(0)?,
                event: (row.get(1)?, row.get(2)?),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Notes that an event is in the audit log.
    pub(super) fn delivered(&self, connection: &Connection, pending: &Pending) -> Result<()> {
        let mac = self.event_mac(&pending.operation_id, &pending.event, 1);
        let changed = connection.execute(
            "UPDATE account_audit_outbox SET delivered=1,mac=? WHERE operation_id=? AND event_id=? AND body=?",
            params![mac, pending.operation_id, pending.event.0, pending.event.1],
        )?;
        ensure(changed == 1)?;
        let head = self
            .head(connection)?
            .ok_or(BrokerAccountsError::Contract)?;
        self.write_head(connection, &head)
    }

    /// A finished operation's audit event: its id, and its text, which names
    /// the account, the operator and the session only by keyed digests.
    fn event(&self, operation: &Operation) -> Result<(String, String)> {
        let request = &operation.request;
        let receipt = operation
            .receipt
            .as_ref()
            .ok_or(BrokerAccountsError::Contract)?;
        let vault = request.expected_credential.vault_incarnation.as_bytes();
        let id = self.mac("audit-id", &[vault, request.operation_id.as_bytes()]);
        let id: [u8; 32] = unhex(&id).ok_or(BrokerAccountsError::Contract)?;
        let mut bytes = [0_u8; 16];
        bytes.copy_from_slice(&id[..16]);
        let event_id = uuid4_from(bytes);

        let before = [
            request.expected_credential.generation,
            request.expected_workspace.generation,
            request.expected_brokers.generation,
        ];
        let after = receipt.committed.as_ref().map(|done| {
            [
                done.credential.generation,
                done.workspace.generation,
                done.brokers.generation,
            ]
        });
        if let Some([credential, workspace, brokers]) = after {
            ensure(
                before[0].checked_add(1) == Some(credential)
                    && workspace > before[1]
                    && brokers >= before[2],
            )?;
        }
        let after = |index: usize| optional(after, |after| Value::int(after[index]));
        let reference = |domain: &str, parts: &[&str]| {
            let mut all = vec![vault];
            all.extend(parts.iter().map(|part| part.as_bytes()));
            text(&self.mac(domain, &all))
        };
        let mut value = object([
            ("event_id", text(&event_id)),
            ("schema", Value::int(1)),
            (
                "operation_ref",
                reference("audit-operation", &[&request.operation_id]),
            ),
            (
                "selector_ref",
                reference(
                    "audit-selector",
                    &[request.selector.adapter_id(), request.selector.account_id()],
                ),
            ),
            (
                "actor_ref",
                reference("audit-actor", &[&request.actor.actor]),
            ),
            (
                "session_ref",
                reference("audit-session", &[&request.actor.session_binding]),
            ),
            ("kind", text(request.kind.code())),
            ("state", text(operation.stage.code())),
            ("expected_credential_generation", Value::int(before[0])),
            ("credential_generation", after(0)),
            ("expected_workspace_generation", Value::int(before[1])),
            ("workspace_generation", after(1)),
            ("expected_broker_generation", Value::int(before[2])),
            ("broker_generation", after(2)),
        ]);
        let digest = sha256("account-audit/v1", &canonical(&value)?);
        value.set("evidence_digest", text(&digest));
        Ok((event_id, canonical(&value)?))
    }

    /// Checks the whole ledger. `legacy` is a schema-3 one, before the
    /// upgrade, with no audit outbox.
    ///
    /// # Errors
    ///
    /// [`BrokerAccountsError::Unavailable`] for anything that does not hold.
    pub(super) fn validate(&self, connection: &Connection, legacy: bool) -> Result<()> {
        self.check(connection, legacy)
            .map_err(|_| BrokerAccountsError::Unavailable)
    }

    fn check(&self, connection: &Connection, legacy: bool) -> Result<()> {
        let key: Sealed = connection.query_row(
            "SELECT salt,encrypted_creds FROM account_store_key",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        ensure(key == self.sealed_key)?;
        let rows = self.rows(connection)?;
        let mut events: BTreeMap<String, (String, String, i64, String)> = BTreeMap::new();
        if !legacy {
            let mut statement = connection.prepare(
                "SELECT operation_id,event_id,body,delivered,mac FROM account_audit_outbox",
            )?;
            let mut found = statement.query([])?;
            while let Some(row) = found.next()? {
                events.insert(
                    row.get(0)?,
                    (row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?),
                );
            }
        }
        let head: Option<(String, String)> = connection
            .query_row("SELECT body,mac FROM account_store_head", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()?;
        let Some((body, mac)) = head else {
            return ensure(rows.is_empty() && events.is_empty());
        };
        ensure(mac == self.mac("head", &[body.as_bytes()]))?;
        let head: Head = read(&body)?;
        let digest = if legacy {
            None
        } else {
            Some(self.rows_digest(connection)?)
        };
        let intent = &head.intent;
        ensure(
            head.rows == digest
                && intent.vault_incarnation == self.incarnation
                && usize::try_from(head.operations).is_ok_and(|count| count == rows.len())
                && head.operations <= MAX_OPERATIONS
                && (head.witness.is_some() || rows.is_empty())
                && head.witness.as_ref().is_none_or(|witness| {
                    witness.vault_incarnation == intent.vault_incarnation
                        && witness.workspace_instance == intent.workspace_instance
                }),
        )?;

        let mut operations: BTreeMap<String, Operation> = BTreeMap::new();
        for row in rows {
            ensure(row.mac == self.row_mac(&row) && is_digest(&row.request_mac))?;
            let operation: Operation = read(&row.body)?;
            let request = &operation.request;
            let stage = operation.stage;
            ensure(
                request.operation_id == row.operation_id
                    && request.expected_workspace.instance_id == intent.workspace_instance
                    && request.expected_credential.vault_incarnation == intent.vault_incarnation
                    && row.private.is_none() == stage.is_terminal()
                    && row.plan.is_some() == (stage == Stage::PlanReady)
                    && operation.witness.is_some() == (stage == Stage::Committed),
            )?;
            if let (Some(witness), Some(done)) = (
                &operation.witness,
                operation
                    .receipt
                    .as_ref()
                    .and_then(|receipt| receipt.committed.as_ref()),
            ) {
                ensure(
                    done.workspace == witness.commit_workspace
                        && done.brokers == witness.commit_brokers
                        && done.credential.vault_incarnation == intent.vault_incarnation
                        && request.expected_credential.generation.checked_add(1)
                            == Some(done.credential.generation),
                )?;
            }
            if !legacy {
                let event = events.remove(&row.operation_id);
                ensure(event.is_some() == stage.is_terminal())?;
                if let Some((event_id, body, delivered, mac)) = event {
                    let event = (event_id, body);
                    ensure(
                        event == self.event(&operation)?
                            && mac == self.event_mac(&row.operation_id, &event, delivered),
                    )?;
                }
            }
            ensure(stage.is_terminal() || head.claim.as_ref() == Some(&row.operation_id))?;
            operations.insert(row.operation_id, operation);
        }
        ensure(
            events.is_empty()
                && head
                    .claim
                    .as_ref()
                    .is_none_or(|claim| operations.contains_key(claim)),
        )?;
        match &head.witness {
            None => Ok(()),
            Some(witness) if witness.epoch == 0 => ensure(
                witness.operation_id == intent.operation_id
                    && witness.before_digest == intent.before_digest,
            ),
            Some(witness) => ensure(
                operations
                    .get(&witness.operation_id)
                    .is_some_and(|operation| operation.witness.as_ref() == Some(witness)),
            ),
        }
    }

    /// The request and plan an operation was recorded with.
    pub(super) fn material(&self, vault: &Vault, row: &Row) -> Result<(Request, Option<Plan>)> {
        let work = || -> Result<(Request, Option<Plan>)> {
            let open = |sealed: &Sealed| vault.decrypt(&sealed.0, &sealed.1);
            let private = row
                .private
                .as_ref()
                .ok_or(BrokerAccountsError::Contract)
                .and_then(|sealed| Ok(open(sealed)?))?;
            ensure(matches!(&private, Value::Object(entries) if entries.len() == 1))?;
            let value = field(&private, "request")?;
            let request: Request = Record::from(value)?;
            ensure(
                canonical(value)? == request.text()?
                    && canonical(&request.identity())?
                        == canonical(&row.operation.request.identity())?
                    && self.request_mac(&request)? == row.request_mac,
            )?;
            let plan = match &row.plan {
                None => None,
                Some(sealed) => {
                    let plan: Plan = Record::from(&open(sealed)?)?;
                    ensure(plan.fits(request.kind))?;
                    Some(plan)
                }
            };
            Ok((request, plan))
        };
        work().map_err(|_| BrokerAccountsError::Unavailable)
    }
}

fn unhex(text: &str) -> Option<[u8; 32]> {
    let mut bytes = [0_u8; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(index * 2..index * 2 + 2)?, 16).ok()?;
    }
    Some(bytes)
}
