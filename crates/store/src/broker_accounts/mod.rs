//! Adding, signing in and removing broker accounts, across the two files
//! that hold them: credentials in the vault (`credentials.db`) and where they
//! are used in the settings (`workspace.json`).
//!
//! No single write covers both files, so every change is an operation in a
//! ledger inside the vault, taken in this order:
//!
//! 1. [`admit`](BrokerAccounts::admit) records the request. One operation
//!    runs at a time.
//! 2. [`start_sign_in`](BrokerAccounts::start_sign_in) is recorded before the
//!    broker is asked anything. A stop from here on leaves the outcome
//!    unknown, and only a fresh sign-in can follow.
//! 3. [`plan`](BrokerAccounts::plan) keeps the change to make, encrypted.
//! 4. [`commit`](BrokerAccounts::commit) writes the settings, marked with the
//!    operation, and then the vault. The settings decide: once their mark is
//!    there, [`recover`](BrokerAccounts::recover) finishes the vault's half.
//! 5. [`release`](BrokerAccounts::release) lets the next operation in.
//!
//! The vault keeps the same mark, so a change made to either file behind this
//! module's back shows: nothing is then written until it is sorted out.
//! Every finished operation leaves an audit event, which
//! [`deliver_audit`](BrokerAccounts::deliver_audit) writes to the audit log.
//!
//! This module never talks to a broker. Holding a [`WorkspaceLease`] is what
//! allows a change, as the backend's own lease does in Python, whose files
//! these are (`flinttrade_gateway.account_transaction_store`,
//! `flinttrade_core.broker_account_workspace`).

mod contracts;
mod ledger;
mod settings;

use std::path::PathBuf;

use rusqlite::Connection;

pub use contracts::{
    Abandoned, Actor, Committed, DATA_ROLES, Kind, Operation, Receipt, Request, Revision, Stage,
    Witness,
};
pub(crate) use ledger::Ledger;
pub use settings::Settings;

use crate::audit_chain::{AuditChain, AuditError};
use crate::lease::WorkspaceLease;
use crate::pyjson::{self, Value};
use crate::vault::identity::new_uuid;
use crate::vault::{
    BrokerSelector, GENERATION_MAX, LEGACY, MANAGED, VAULT_FILE, Vault, VaultError, not_taken,
};
use contracts::{Intent, Plan, Record as _, is_reason};
use ledger::{Head, MAX_OPERATIONS, Row};
use settings::{Held, Patch};

/// The audit log's name for a finished operation.
const AUDIT_EVENT: &str = "BROKER_ACCOUNT_MUTATION_SETTLED";

/// Gives a new workspace its settings, which every account change needs.
/// Returns whether it had none. Python does this where it runs.
///
/// # Errors
///
/// [`BrokerAccountsError::Workspace`] if they cannot be written.
pub fn begin_settings(lease: &WorkspaceLease) -> Result<bool> {
    settings::begin(lease.workspace().root())
}

/// Why an account change was refused. [`BrokerAccountsError::code`] gives the
/// stable code Python raises.
#[derive(Debug, thiserror::Error)]
pub enum BrokerAccountsError {
    /// A value is not one the ledger can keep.
    #[error("account_contract_invalid")]
    Contract,
    /// The ledger does not hold together, or could not be read.
    #[error("account_transaction_unavailable")]
    Unavailable,
    /// The operation does not fit what the ledger or the account holds now.
    #[error("account_operation_conflict")]
    Conflict,
    /// The settings could not be used, or do not match the ledger.
    #[error("broker_account_workspace_unavailable")]
    Workspace,
    /// The vault refused.
    #[error(transparent)]
    Vault(#[from] VaultError),
    /// The audit log refused an event. It stays waiting.
    #[error(transparent)]
    Audit(#[from] AuditError),
}

impl From<rusqlite::Error> for BrokerAccountsError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Vault(error.into())
    }
}

impl BrokerAccountsError {
    /// The stable code.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Contract => "account_contract_invalid",
            Self::Unavailable => "account_transaction_unavailable",
            Self::Conflict => "account_operation_conflict",
            Self::Workspace => "broker_account_workspace_unavailable",
            Self::Vault(error) => error.code(),
            Self::Audit(_) => "account_audit_unavailable",
        }
    }
}

pub(crate) type Result<T> = std::result::Result<T, BrokerAccountsError>;

const CONFLICT: BrokerAccountsError = BrokerAccountsError::Conflict;
const INCOHERENT: BrokerAccountsError = BrokerAccountsError::Workspace;

fn require(holds: bool, otherwise: BrokerAccountsError) -> Result<()> {
    if holds { Ok(()) } else { Err(otherwise) }
}

/// How the last sign-in on an account ended, when that needs showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInOutcome {
    /// Nobody knows whether the broker accepted it.
    Unconfirmed,
    /// The broker refused it.
    Rejected,
}

/// What a sign-in gave.
#[derive(Clone, Copy)]
pub struct SignedIn<'a> {
    /// What the session is renewed with from now on; an object.
    pub credentials: &'a Value,
    /// Whether the session can only read.
    pub read_only: bool,
}

/// The broker accounts of one workspace.
pub struct BrokerAccounts<'a> {
    vault: &'a Vault,
    ledger: Ledger,
    root: PathBuf,
    // The proof that this process owns the workspace, for as long as this
    // value lives.
    _lease: &'a WorkspaceLease,
}

impl<'a> BrokerAccounts<'a> {
    /// The accounts of the leased workspace, whose vault this is.
    ///
    /// # Errors
    ///
    /// [`BrokerAccountsError::Unavailable`] if the vault is another
    /// workspace's or its ledger does not hold together.
    pub fn open(vault: &'a Vault, lease: &'a WorkspaceLease) -> Result<Self> {
        let root = lease.workspace().root().to_path_buf();
        require(
            vault.path() == root.join(VAULT_FILE),
            BrokerAccountsError::Unavailable,
        )?;
        let ledger = vault.transact(false, true, |connection| -> Result<Ledger> {
            let ledger = Ledger::open(vault, connection, vault.incarnation())?;
            ledger.validate(connection, false)?;
            Ok(ledger)
        })?;
        Ok(Self {
            vault,
            ledger,
            root,
            _lease: lease,
        })
    }

    /// Puts the workspace's accounts under the ledger, or finishes doing so.
    /// From then on the vault takes no other writes.
    ///
    /// # Errors
    ///
    /// [`BrokerAccountsError::Workspace`] if the settings are not current,
    /// or do not match an enrolment already begun or made.
    pub fn enrol(&self) -> Result<Witness> {
        self.enrol_held(&mut Held::open(&self.root)?)
    }

    /// The settings, checked against the ledger.
    ///
    /// # Errors
    ///
    /// [`BrokerAccountsError::Workspace`] if they do not match, or the
    /// workspace is not enrolled.
    pub fn settings(&self) -> Result<Settings> {
        let held = Held::open(&self.root)?;
        self.coherent(held.settings())?;
        Ok(held.settings().clone())
    }

    /// Records a request and claims the ledger for it, or answers the
    /// operation this same request already made.
    ///
    /// # Errors
    ///
    /// [`BrokerAccountsError::Contract`] for a request that is not
    /// well-formed, [`VaultError::Stale`] or
    /// [`BrokerAccountsError::Workspace`] if a revision in it is not the
    /// current one, and [`BrokerAccountsError::Conflict`] if its id was used
    /// for something else, another operation is in progress, or the account
    /// is not in a state for it.
    pub fn admit(&self, request: &Request) -> Result<Operation> {
        request.check()?;
        let mac = self.ledger.request_mac(request)?;
        let same = |row: Row| {
            require(row.request_mac == mac, CONFLICT)?;
            Ok(row.operation)
        };
        if let Some(row) =
            self.read(|connection| self.ledger.find(connection, &request.operation_id))?
        {
            return same(row);
        }
        contracts::ensure(request.kind == Kind::Connect || request.data_roles.is_empty())?;
        let operation = Operation::admitted(request);
        operation.check_room()?;

        let held = Held::open(&self.root)?;
        let settings = held.settings();
        self.coherent(settings)?;
        require(
            *settings.revision() == request.expected_workspace
                && *settings.brokers_revision() == request.expected_brokers,
            INCOHERENT,
        )?;
        self.write(|connection| {
            let (mut head, last) = self.head(connection)?;
            if let Some(row) = self.ledger.find(connection, &request.operation_id)? {
                return same(row);
            }
            require(
                head.claim.is_none()
                    && head.operations < MAX_OPERATIONS
                    && last.epoch < GENERATION_MAX
                    && request.expected_workspace.generation < GENERATION_MAX
                    && request.operation_id != head.intent.operation_id
                    && request.expected_workspace.instance_id == last.workspace_instance
                    && request.expected_workspace.generation >= last.commit_workspace.generation
                    && request.expected_brokers == last.commit_brokers,
                CONFLICT,
            )?;
            let unknown = self
                .ledger
                .latest(connection, &request.selector)?
                .is_some_and(|latest| latest.stage == Stage::AuthenticationUnknown);
            // Only a fresh sign-in settles an unknown one: a reconnect, or for
            // an account the vault never came to hold, connecting it again.
            let fresh = matches!(request.kind, Kind::Reconnect | Kind::Connect);
            require(fresh || !unknown, CONFLICT)?;
            self.unchanged(connection, request)?;
            self.provenance(connection, request, settings)?;
            not_taken(connection, &request.selector)?;
            let private = contracts::object([("request", request.value())]);
            self.ledger.save(
                connection,
                &Row {
                    operation: operation.clone(),
                    request_mac: mac.clone(),
                    private: Some(self.vault.encrypt(&private)?),
                    plan: None,
                },
            )?;
            head.claim = Some(request.operation_id.clone());
            head.operations += 1;
            self.ledger.write_head(connection, &head)?;
            Ok(operation.clone())
        })
    }

    /// One operation.
    ///
    /// # Errors
    ///
    /// [`BrokerAccountsError::Conflict`] if the ledger has none by that id.
    pub fn operation(&self, operation_id: &str) -> Result<Operation> {
        self.read(|connection| Ok(self.row(connection, operation_id)?.operation))
    }

    /// The operation in progress, or finished and not released yet.
    ///
    /// # Errors
    ///
    /// As for any read of the ledger.
    pub fn active(&self) -> Result<Option<Operation>> {
        self.read(|connection| {
            let claim = self.ledger.head(connection)?.and_then(|head| head.claim);
            claim
                .map(|claim| Ok(self.row(connection, &claim)?.operation))
                .transpose()
        })
    }

    /// How the last sign-in on an account ended, for showing.
    ///
    /// # Errors
    ///
    /// As for any read of the ledger.
    pub fn sign_in_outcome(&self, selector: &BrokerSelector) -> Result<Option<SignInOutcome>> {
        let latest = self.read(|connection| self.ledger.latest(connection, selector))?;
        Ok(latest.and_then(|latest| {
            let reason = latest.receipt.and_then(|receipt| receipt.reason);
            match latest.stage {
                Stage::AuthenticationUnknown => Some(SignInOutcome::Unconfirmed),
                Stage::Rejected if reason.as_deref() == Some("authentication_rejected") => {
                    Some(SignInOutcome::Rejected)
                }
                _ => None,
            }
        }))
    }

    /// Notes that the broker is about to be asked to sign in. Call it before
    /// the first request to the broker.
    ///
    /// # Errors
    ///
    /// [`BrokerAccountsError::Conflict`] unless the operation was only just
    /// admitted and is not a removal.
    pub fn start_sign_in(&self, operation_id: &str) -> Result<()> {
        self.write(|connection| {
            let (mut row, _) = self.claimed(connection, operation_id)?;
            let operation = &mut row.operation;
            require(
                operation.stage == Stage::Admitted
                    && operation.abandoned.is_none()
                    && operation.request.kind != Kind::Remove,
                CONFLICT,
            )?;
            operation.stage = Stage::AuthenticationStarted;
            self.ledger.save(connection, &row)
        })
    }

    /// Keeps the change to make: what the sign-in gave, or `None` for a
    /// removal.
    ///
    /// # Errors
    ///
    /// [`BrokerAccountsError::Conflict`] unless a sign-in was started, or the
    /// operation is a removal just admitted.
    pub fn plan(&self, operation_id: &str, signed_in: Option<SignedIn<'_>>) -> Result<()> {
        let plan = Plan {
            credentials: signed_in.map(|signed_in| signed_in.credentials.clone()),
            read_only: signed_in.map(|signed_in| signed_in.read_only),
        };
        plan.text()?;
        let held = Held::open(&self.root)?;
        let settings = held.settings();
        self.coherent(settings)?;
        self.write(|connection| {
            let (mut row, last) = self.claimed(connection, operation_id)?;
            let operation = &mut row.operation;
            let request = &operation.request;
            let ready = if request.kind == Kind::Remove {
                Stage::Admitted
            } else {
                Stage::AuthenticationStarted
            };
            let before = settings.digest()?;
            require(
                operation.stage == ready
                    && operation.abandoned.is_none()
                    && plan.fits(request.kind)
                    && before == last.after_digest,
                CONFLICT,
            )?;
            let after = settings::digest(&patch(request, &plan).apply(settings.value())?)?;
            operation.digests = Some((before, after));
            operation.stage = Stage::PlanReady;
            row.plan = Some(self.vault.encrypt(&plan.value())?);
            self.ledger.save(connection, &row)
        })
    }

    /// Makes the planned change: the settings first, then the vault. Asking
    /// again answers the same receipt.
    ///
    /// # Errors
    ///
    /// [`BrokerAccountsError::Workspace`] if the settings or the account
    /// changed since. The settings are written at most once: after an error,
    /// [`recover`](Self::recover) tells what became of it.
    pub fn commit(&self, operation_id: &str) -> Result<Receipt> {
        let witness = self.latched(Some(operation_id), |held| self.decide(held, operation_id))?;
        self.apply(operation_id, &witness)
    }

    /// Ends an operation that did not change anything, because the broker
    /// refused the sign-in (`authentication_rejected`) or for another reason.
    ///
    /// # Errors
    ///
    /// [`BrokerAccountsError::Conflict`] if writing the settings was tried,
    /// or it ended another way.
    pub fn reject(&self, operation_id: &str, reason: &str) -> Result<Receipt> {
        self.settle(operation_id, Stage::Rejected, reason)
    }

    /// Gives an operation up. If its change is in the settings already it is
    /// finished instead; if the broker was being asked, its outcome stays
    /// unknown.
    ///
    /// # Errors
    ///
    /// [`BrokerAccountsError::Workspace`] when it cannot be told whether the
    /// settings hold the change.
    pub fn abandon(&self, operation_id: &str, reason: &str) -> Result<Receipt> {
        contracts::ensure(is_reason(reason))?;
        self.latched(Some(operation_id), |held| {
            let operation = self.operation(operation_id)?;
            if let Some(receipt) = operation.receipt {
                if operation.stage == Stage::Committed
                    && operation.abandoned.is_none()
                    && self
                        .active()?
                        .is_some_and(|active| active.request.operation_id == operation_id)
                {
                    self.give_up(operation_id, true, reason)?;
                }
                return Ok(receipt);
            }
            let marker = held.settings().witness()?;
            check_settings(held.settings(), &marker)?;
            if marker.operation_id == operation_id {
                let witness = self.decide(held, operation_id)?;
                self.give_up(operation_id, true, reason)?;
                return self.apply(operation_id, &witness);
            }
            require(!operation.workspace_attempted, INCOHERENT)?;
            self.coherent(held.settings())?;
            self.give_up(operation_id, false, reason)?;
            if operation.stage == Stage::AuthenticationStarted {
                self.settle_unknown(operation_id)
            } else {
                self.settle(operation_id, Stage::Rejected, reason)
            }
        })
    }

    /// After a restart: finishes an enrolment, or brings the operation in
    /// progress to where it can be told what happened. Answers its receipt,
    /// or `None` when there is none or it can go on as it is.
    ///
    /// # Errors
    ///
    /// [`BrokerAccountsError::Workspace`] when the settings and the vault do
    /// not match and neither can be put right from the other.
    pub fn recover(&self) -> Result<Option<Receipt>> {
        self.latched(None, |held| {
            let Some(last) = self.last()? else {
                self.enrol_held(held)?;
                return Ok(None);
            };
            let Some(operation) = self.active()? else {
                return self.check_released(held.settings(), &last).map(|()| None);
            };
            if operation.receipt.is_some() {
                self.coherent(held.settings())?;
                return Ok(operation.receipt);
            }
            let marker = held.settings().witness()?;
            self.guard(held.settings(), &operation, &marker, &last)?;
            let id = &operation.request.operation_id;
            if operation.stage != Stage::PlanReady || marker == last {
                self.coherent(held.settings())?;
                self.read(|connection| self.unchanged(connection, &operation.request))?;
                if operation.stage == Stage::AuthenticationStarted {
                    return self.settle_unknown(id).map(Some);
                }
                if operation.abandoned.is_some() {
                    return self
                        .settle(id, Stage::Rejected, "operation_abandoned")
                        .map(Some);
                }
                if operation.stage == Stage::Admitted {
                    return Ok(None);
                }
            }
            let witness = self.decide(held, id)?;
            self.apply(id, &witness).map(Some)
        })
    }

    /// Lets the next operation in, once this one is done or refused and
    /// nothing of it is still running.
    ///
    /// # Errors
    ///
    /// [`BrokerAccountsError::Conflict`] for one that is not over, or whose
    /// outcome is unknown.
    pub fn release(&self, operation_id: &str) -> Result<()> {
        self.let_go(operation_id, &[Stage::Committed, Stage::Rejected])
    }

    /// Lets the next operation in after a sign-in whose outcome is unknown.
    /// Its account still takes only a fresh sign-in.
    ///
    /// # Errors
    ///
    /// [`BrokerAccountsError::Conflict`] unless that is how it ended.
    pub fn release_unconfirmed(&self, operation_id: &str) -> Result<()> {
        self.let_go(operation_id, &[Stage::AuthenticationUnknown])
    }

    /// Writes the events of finished operations to the audit log, each one
    /// once, and answers how many. One the log refuses stays waiting.
    ///
    /// # Errors
    ///
    /// The first refusal.
    pub fn deliver_audit(&self, chain: &AuditChain) -> Result<usize> {
        let pending = self.read(|connection| self.ledger.pending(connection))?;
        for event in &pending {
            let (event_id, body) = &event.event;
            let Ok(Value::Object(mut fields)) = pyjson::parse(body) else {
                return Err(BrokerAccountsError::Unavailable);
            };
            fields.retain(|(name, _)| name != "event_id");
            chain.append_once(AUDIT_EVENT, event_id, fields)?;
            self.write(|connection| self.ledger.delivered(connection, event))?;
        }
        Ok(pending.len())
    }

    // Transactions. Each checks the whole ledger before and after.

    fn transact<T>(&self, write: bool, work: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        self.vault.transact(write, true, |connection| {
            self.ledger.validate(connection, false)?;
            let value = work(connection)?;
            self.ledger.validate(connection, false)?;
            Ok(value)
        })
    }

    fn read<T>(&self, work: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        self.transact(false, work)
    }

    fn write<T>(&self, work: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        self.transact(true, work)
    }

    /// The head and its last change, of an enrolled workspace.
    fn head(&self, connection: &Connection) -> Result<(Head, Witness)> {
        let head = self.ledger.head(connection)?.ok_or(CONFLICT)?;
        let last = head.witness.clone().ok_or(CONFLICT)?;
        Ok((head, last))
    }

    fn last(&self) -> Result<Option<Witness>> {
        self.read(|connection| Ok(self.ledger.head(connection)?.and_then(|head| head.witness)))
    }

    fn row(&self, connection: &Connection, operation_id: &str) -> Result<Row> {
        self.ledger.find(connection, operation_id)?.ok_or(CONFLICT)
    }

    /// The operation in progress, which must be this one, and the last change.
    fn claimed(&self, connection: &Connection, operation_id: &str) -> Result<(Row, Witness)> {
        let row = self.row(connection, operation_id)?;
        let (head, last) = self.head(connection)?;
        require(head.claim.as_deref() == Some(operation_id), CONFLICT)?;
        Ok((row, last))
    }

    /// The account is still at the version the request saw.
    fn unchanged(&self, connection: &Connection, request: &Request) -> Result<()> {
        self.vault
            .expect(connection, &request.selector, &request.expected_credential)?;
        Ok(self.vault.check_bump(connection, &request.selector)?)
    }

    /// A new account must be new. Another must have credentials this app
    /// made; ones from before workspaces had an identity can only be adopted
    /// by a fresh sign-in, or removed.
    fn provenance(
        &self,
        connection: &Connection,
        request: &Request,
        settings: &Settings,
    ) -> Result<()> {
        let state = self.vault.state(connection, &request.selector)?;
        let holds = match request.kind {
            Kind::Connect => !state.present,
            _ if !state.present || !state.credential_present => false,
            _ if state.origin.as_deref() == Some(MANAGED) => true,
            Kind::Rotate => false,
            Kind::Reconnect | Kind::Remove => {
                state.origin.as_deref() == Some(LEGACY)
                    && (request.kind == Kind::Remove || request.credentials.is_some())
                    && settings.registers(&request.selector)
            }
        };
        require(holds, CONFLICT)
    }

    // The settings against the ledger.

    /// Runs `work` on the locked settings. If it fails after an operation's
    /// one try at writing them, that operation is marked, so that nothing is
    /// built on it until recovery has told what happened.
    fn latched<T>(
        &self,
        operation_id: Option<&str>,
        work: impl FnOnce(&mut Held) -> Result<T>,
    ) -> Result<T> {
        let done = Held::open(&self.root).and_then(|mut held| work(&mut held));
        if done.is_err() {
            let operation = match operation_id {
                Some(id) => self.operation(id).map(Some),
                None => self.active(),
            };
            if let Ok(Some(operation)) = operation {
                // The first failure is the one to report.
                let _ = self.mark_conflicted(&operation);
            }
        }
        done
    }

    fn mark_conflicted(&self, operation: &Operation) -> Result<()> {
        if !operation.workspace_attempted || operation.workspace_conflicted {
            return Ok(());
        }
        self.write(|connection| {
            let mut row = self.row(connection, &operation.request.operation_id)?;
            row.operation.workspace_conflicted = true;
            self.ledger.save(connection, &row)
        })
    }

    /// Both files hold the same last change, and the settings are as it left
    /// them.
    fn coherent(&self, settings: &Settings) -> Result<Witness> {
        let marker = settings.witness()?;
        require(self.last()?.as_ref() == Some(&marker), INCOHERENT)?;
        check_settings(settings, &marker)?;
        Ok(marker)
    }

    /// [`Self::coherent`] with nothing in progress. If it does not hold, the
    /// last operation is marked.
    fn check_released(&self, settings: &Settings, last: &Witness) -> Result<()> {
        // Settings whose mark cannot be read say nothing about it.
        let marker = settings.witness()?;
        let checked =
            require(marker == *last, INCOHERENT).and_then(|()| check_settings(settings, last));
        if checked.is_err() && last.epoch > 0 {
            self.mark_conflicted(&self.operation(&last.operation_id)?)?;
        }
        checked
    }

    /// Ends an operation whose ground was changed by something else. One
    /// whose own mark is in the settings is left for recovery to finish.
    fn guard(
        &self,
        settings: &Settings,
        operation: &Operation,
        marker: &Witness,
        last: &Witness,
    ) -> Result<()> {
        let request = &operation.request;
        if operation.receipt.is_some()
            || operation
                .abandoned
                .as_ref()
                .is_some_and(|given_up| given_up.committed)
            || marker.operation_id == request.operation_id
        {
            return Ok(());
        }
        let credential =
            self.read(|connection| Ok(self.vault.state(connection, &request.selector)?.version))?;
        if marker == last
            && check_settings(settings, last).is_ok()
            && settings.revision().generation >= request.expected_workspace.generation
            && *settings.brokers_revision() == request.expected_brokers
            && credential == request.expected_credential
        {
            return Ok(());
        }
        if operation.workspace_attempted {
            self.mark_conflicted(operation)?;
        } else {
            self.settle(
                &request.operation_id,
                Stage::Blocked,
                "foreign_account_authority",
            )?;
        }
        Err(INCOHERENT)
    }

    fn enrol_held(&self, held: &mut Held) -> Result<Witness> {
        if self.last()?.is_some() {
            return self.coherent(held.settings());
        }
        let settings = held.settings();
        let digest = settings.digest()?;
        let intent = self.write(|connection| {
            if let Some(head) = self.ledger.head(connection)? {
                return Ok(head.intent);
            }
            require(!settings.is_marked(), INCOHERENT)?;
            let intent = Intent {
                workspace_instance: settings.revision().instance_id.clone(),
                vault_incarnation: self.vault.incarnation().to_owned(),
                operation_id: new_uuid(),
                expected_workspace: settings.revision().clone(),
                expected_brokers: settings.brokers_revision().clone(),
                before_digest: digest.clone(),
            };
            connection.execute(
                "UPDATE credential_vault_metadata SET account_enrolled=1 WHERE singleton=1",
                [],
            )?;
            self.ledger
                .write_head(connection, &Head::new(intent.clone()))?;
            Ok(intent)
        })?;
        require(
            settings.revision().instance_id == intent.workspace_instance
                && settings.revision().generation >= intent.expected_workspace.generation
                && *settings.brokers_revision() == intent.expected_brokers
                && digest == intent.before_digest,
            INCOHERENT,
        )?;
        let first = |settings: &Settings| Witness {
            workspace_instance: intent.workspace_instance.clone(),
            vault_incarnation: intent.vault_incarnation.clone(),
            operation_id: intent.operation_id.clone(),
            epoch: 0,
            before_digest: intent.before_digest.clone(),
            after_digest: intent.before_digest.clone(),
            commit_workspace: settings.revision().clone(),
            commit_brokers: settings.brokers_revision().clone(),
        };
        let witness = if settings.is_marked() {
            let witness = settings.witness()?;
            check_settings(settings, &witness)?;
            // The settings may have moved on since, in other places.
            let expected = Witness {
                commit_workspace: witness.commit_workspace.clone(),
                ..first(settings)
            };
            require(
                witness == expected
                    && witness.commit_workspace.generation > intent.expected_workspace.generation,
                INCOHERENT,
            )?;
            held.sync()?;
            witness
        } else {
            let same = settings.value().clone();
            held.commit(same, first)?
        };
        self.write(|connection| {
            let mut head = self.ledger.head(connection)?.ok_or(CONFLICT)?;
            require(
                head.intent == intent && head.witness.as_ref().is_none_or(|held| *held == witness),
                CONFLICT,
            )?;
            head.witness = Some(witness.clone());
            self.ledger.write_head(connection, &head)
        })?;
        Ok(witness)
    }

    /// Writes the settings for a planned operation, or finds that they were
    /// written already.
    fn decide(&self, held: &mut Held, operation_id: &str) -> Result<Witness> {
        let (row, last) = self.read(|connection| {
            let row = self.row(connection, operation_id)?;
            Ok((row, self.head(connection)?.1))
        })?;
        let operation = &row.operation;
        let settings = held.settings();
        let marker = settings.witness()?;
        self.guard(settings, operation, &marker, &last)?;
        check_settings(settings, &marker)?;
        if operation.stage == Stage::Committed {
            self.coherent(settings)?;
            return operation.witness.clone().ok_or(INCOHERENT);
        }
        let (request, plan) = self.ledger.material(self.vault, &row)?;
        let (Some(plan), Some((before, after))) = (plan, &operation.digests) else {
            return Err(INCOHERENT);
        };
        if marker != last {
            require(follows(&marker, &last, operation), INCOHERENT)?;
            held.sync()?;
            return Ok(marker);
        }
        let changed = patch(&request, &plan).apply(settings.value())?;
        require(
            operation.abandoned.is_none()
                && !operation.workspace_attempted
                && request.expected_workspace.instance_id == settings.revision().instance_id
                && request.expected_workspace.generation <= settings.revision().generation
                && request.expected_brokers == *settings.brokers_revision()
                && *before == marker.after_digest
                && *after == settings::digest(&changed)?,
            INCOHERENT,
        )?;
        self.write(|connection| {
            let (mut row, _) = self.claimed(connection, operation_id)?;
            self.unchanged(connection, &request)?;
            require(
                row.operation.stage == Stage::PlanReady
                    && row.operation.abandoned.is_none()
                    && !row.operation.workspace_attempted,
                CONFLICT,
            )?;
            row.operation.workspace_attempted = true;
            self.ledger.save(connection, &row)
        })?;
        held.commit(changed, |settings| Witness {
            workspace_instance: marker.workspace_instance.clone(),
            vault_incarnation: marker.vault_incarnation.clone(),
            operation_id: operation_id.to_owned(),
            epoch: marker.epoch + 1,
            before_digest: before.clone(),
            after_digest: after.clone(),
            commit_workspace: settings.revision().clone(),
            commit_brokers: settings.brokers_revision().clone(),
        })
    }

    /// Makes the vault's half of a change the settings hold.
    fn apply(&self, operation_id: &str, witness: &Witness) -> Result<Receipt> {
        let applied = self.write(|connection| {
            let mut row = self.row(connection, operation_id)?;
            if row.operation.stage == Stage::Committed {
                require(row.operation.witness.as_ref() == Some(witness), CONFLICT)?;
                return row.operation.receipt.ok_or(CONFLICT);
            }
            let (mut head, last) = self.head(connection)?;
            let operation = &row.operation;
            require(
                head.claim.as_deref() == Some(operation_id)
                    && operation.stage == Stage::PlanReady
                    && operation.workspace_attempted
                    && operation
                        .abandoned
                        .as_ref()
                        .is_none_or(|given_up| given_up.committed)
                    && follows(witness, &last, operation),
                CONFLICT,
            )?;
            let (request, plan) = self.ledger.material(self.vault, &row)?;
            let plan = plan.ok_or(BrokerAccountsError::Unavailable)?;
            self.unchanged(connection, &request)?;
            let credential = self.change(connection, &request, &plan)?;
            let receipt = Receipt {
                operation_id: operation_id.to_owned(),
                selector: request.selector,
                kind: request.kind,
                state: Stage::Committed,
                reason: None,
                committed: Some(Committed {
                    credential,
                    workspace: witness.commit_workspace.clone(),
                    brokers: witness.commit_brokers.clone(),
                }),
            };
            row.operation.stage = Stage::Committed;
            row.operation.witness = Some(witness.clone());
            row.operation.receipt = Some(receipt.clone());
            (row.private, row.plan) = (None, None);
            self.ledger.save(connection, &row)?;
            head.witness = Some(witness.clone());
            self.ledger.write_head(connection, &head)?;
            Ok(receipt)
        });
        // A commit can be on the disk although reporting it failed.
        applied.or_else(|error| match self.operation(operation_id) {
            Ok(operation) if operation.witness.as_ref() == Some(witness) => {
                operation.receipt.ok_or(error)
            }
            _ => Err(error),
        })
    }

    fn change(
        &self,
        connection: &Connection,
        request: &Request,
        plan: &Plan,
    ) -> Result<crate::vault::CredentialVersion> {
        let selector = &request.selector;
        let key = [selector.adapter_id(), selector.account_id()];
        let Some(credentials) = &plan.credentials else {
            return Ok(self.vault.clear(connection, selector, true, true)?);
        };
        self.vault.put(
            connection,
            selector,
            selector.adapter_id(),
            &request.label,
            credentials,
        )?;
        if plan.read_only == Some(true) {
            connection.execute(
                "UPDATE accounts SET is_primary=0 WHERE adapter_id=? AND account_id=?",
                key,
            )?;
        }
        if request.kind == Kind::Reconnect && request.credentials.is_some() {
            connection.execute(
                "UPDATE credential_selector_versions SET origin='managed'
                 WHERE adapter_id=? AND account_id=? AND origin='legacy_pre_workspace_authority'",
                key,
            )?;
        }
        Ok(self.vault.bump(connection, selector)?)
    }

    // Endings.

    fn give_up(&self, operation_id: &str, committed: bool, reason: &str) -> Result<()> {
        let given_up = Abandoned {
            committed,
            reason: reason.to_owned(),
        };
        self.write(|connection| {
            let (mut row, _) = self.claimed(connection, operation_id)?;
            if let Some(held) = &row.operation.abandoned {
                return require(*held == given_up, CONFLICT);
            }
            require(row.operation.workspace_attempted == committed, CONFLICT)?;
            row.operation.abandoned = Some(given_up);
            self.ledger.save(connection, &row)
        })
    }

    fn settle_unknown(&self, operation_id: &str) -> Result<Receipt> {
        self.settle(
            operation_id,
            Stage::AuthenticationUnknown,
            "authentication_outcome_unknown",
        )
    }

    fn settle(&self, operation_id: &str, state: Stage, reason: &str) -> Result<Receipt> {
        contracts::ensure(is_reason(reason))?;
        self.write(|connection| {
            let mut row = self.row(connection, operation_id)?;
            if let Some(receipt) = row.operation.receipt {
                require(
                    receipt.state == state && receipt.reason.as_deref() == Some(reason),
                    CONFLICT,
                )?;
                return Ok(receipt);
            }
            self.claimed(connection, operation_id)?;
            let operation = &mut row.operation;
            require(
                !operation.workspace_attempted
                    && (state != Stage::AuthenticationUnknown
                        || operation.stage == Stage::AuthenticationStarted),
                CONFLICT,
            )?;
            let receipt = Receipt {
                operation_id: operation_id.to_owned(),
                selector: operation.request.selector.clone(),
                kind: operation.request.kind,
                state,
                reason: Some(reason.to_owned()),
                committed: None,
            };
            operation.stage = state;
            operation.receipt = Some(receipt.clone());
            (row.private, row.plan) = (None, None);
            self.ledger.save(connection, &row)?;
            Ok(receipt)
        })
    }

    fn let_go(&self, operation_id: &str, from: &[Stage]) -> Result<()> {
        self.write(|connection| {
            let row = self.row(connection, operation_id)?;
            require(from.contains(&row.operation.stage), CONFLICT)?;
            let (mut head, _) = self.head(connection)?;
            match head.claim.take() {
                None => Ok(()),
                Some(claim) if claim == operation_id => self.ledger.write_head(connection, &head),
                Some(_) => Err(CONFLICT),
            }
        })
    }
}

/// The settings are as `witness` left their broker section.
fn check_settings(settings: &Settings, witness: &Witness) -> Result<()> {
    require(
        settings.revision().instance_id == witness.workspace_instance
            && settings.revision().generation >= witness.commit_workspace.generation
            && *settings.brokers_revision() == witness.commit_brokers
            && settings.digest()? == witness.after_digest,
        INCOHERENT,
    )
}

/// Whether `witness` is this operation's change, made right after `last`.
fn follows(witness: &Witness, last: &Witness, operation: &Operation) -> bool {
    let moved = i64::from(witness.before_digest != witness.after_digest);
    let digests = operation
        .digests
        .as_ref()
        .map(|(before, after)| (before.as_str(), after.as_str()));
    witness.operation_id == operation.request.operation_id
        && last.epoch.checked_add(1) == Some(witness.epoch)
        && witness.workspace_instance == last.workspace_instance
        && witness.vault_incarnation == last.vault_incarnation
        && witness.before_digest == last.after_digest
        && digests == Some((&*witness.before_digest, &*witness.after_digest))
        && witness.commit_workspace.generation > operation.request.expected_workspace.generation
        && last.commit_brokers.generation.checked_add(moved)
            == Some(witness.commit_brokers.generation)
}

fn patch<'a>(request: &'a Request, plan: &Plan) -> Patch<'a> {
    Patch {
        kind: request.kind,
        selector: &request.selector,
        data_roles: &request.data_roles,
        read_only: plan.read_only == Some(true),
    }
}
