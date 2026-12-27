//! What the ledger records, and the one spelling of each: the values
//! `flinttrade_core.account_lifecycle_contracts` and
//! `flinttrade_core.broker_account_audit` define.
//!
//! Every record is canonical JSON: sorted keys, no spaces, UTF-8, at most
//! 64 KiB. [`read`] takes a text only if writing what it read gives the same
//! text back, so an unknown, missing or repeated key, another number
//! spelling or a changed order is refused.

use sha2::{Digest as _, Sha256};

use super::{BrokerAccountsError, Result};
use crate::pyjson::{self, Style, Value};
use crate::vault::identity::{is_canonical_uuid, is_canonical_uuid4};
use crate::vault::{BrokerSelector, CredentialVersion, GENERATION_MAX};

const MAX_BYTES: usize = 65_536;
/// The market data a new account may be made the source of.
pub const DATA_ROLES: [&str; 5] = [
    "ticks",
    "historical",
    "option_chains",
    "quote",
    "global_indices",
];

const CANONICAL: Style = Style {
    ensure_ascii: false,
    sort_keys: true,
    ..Style::COMPACT
};

const INVALID: BrokerAccountsError = BrokerAccountsError::Contract;

pub(super) fn ensure(holds: bool) -> Result<()> {
    if holds { Ok(()) } else { Err(INVALID) }
}

/// The canonical text of a value.
pub(super) fn canonical(value: &Value) -> Result<String> {
    ensure(no_repeats(value))?;
    let text = pyjson::dumps(value, CANONICAL);
    ensure(text.len() <= MAX_BYTES)?;
    Ok(text)
}

fn no_repeats(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().all(no_repeats),
        Value::Object(entries) => {
            let mut keys: Vec<&str> = entries.iter().map(|(key, _)| key.as_str()).collect();
            keys.sort_unstable();
            keys.windows(2).all(|pair| pair[0] != pair[1])
                && entries.iter().all(|(_, item)| no_repeats(item))
        }
        Value::Float(number) => number.is_finite(),
        _ => true,
    }
}

/// A record with one canonical spelling.
pub(super) trait Record: Sized {
    fn value(&self) -> Value;
    fn from(value: &Value) -> Result<Self>;

    fn text(&self) -> Result<String> {
        canonical(&self.value())
    }
}

/// Reads a record from its canonical text.
pub(super) fn read<T: Record>(text: &str) -> Result<T> {
    ensure(text.len() <= MAX_BYTES)?;
    let record = T::from(&pyjson::parse(text).map_err(|_| INVALID)?)?;
    ensure(record.text()? == text)?;
    Ok(record)
}

pub(super) fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Object(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

pub(super) fn text(value: &str) -> Value {
    Value::Str(value.to_owned())
}

pub(super) fn optional<T>(value: Option<T>, write: impl FnOnce(T) -> Value) -> Value {
    value.map_or(Value::Null, write)
}

pub(super) fn field<'a>(value: &'a Value, key: &str) -> Result<&'a Value> {
    value.get(key).ok_or(INVALID)
}

fn text_of(value: &Value, key: &str) -> Result<String> {
    Ok(field(value, key)?.as_str().ok_or(INVALID)?.to_owned())
}

fn int_of(value: &Value, key: &str) -> Result<i64> {
    field(value, key)?.as_i64().ok_or(INVALID)
}

fn bool_of(value: &Value, key: &str) -> Result<bool> {
    match field(value, key)? {
        Value::Bool(flag) => Ok(*flag),
        _ => Err(INVALID),
    }
}

pub(super) fn maybe<T>(
    value: &Value,
    key: &str,
    read: impl FnOnce(&Value) -> Result<T>,
) -> Result<Option<T>> {
    match field(value, key)? {
        Value::Null => Ok(None),
        held => read(held).map(Some),
    }
}

fn some_text(value: &Value) -> Result<String> {
    value.as_str().map(str::to_owned).ok_or(INVALID)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// SHA-256 over a named domain and a text, in hex.
pub(super) fn sha256(domain: &str, body: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(domain.as_bytes());
    hash.update([0]);
    hash.update(body.as_bytes());
    hex(&hash.finalize())
}

pub(super) fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) fn is_reason(value: &str) -> bool {
    value.len() <= 64
        && value.starts_with(|first: char| first.is_ascii_lowercase())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// What an operation does to an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Adds an account the vault does not hold.
    Connect,
    /// Signs an account in again.
    Reconnect,
    /// Replaces the credentials a session is renewed with.
    Rotate,
    /// Removes an account.
    Remove,
}

impl Kind {
    const ALL: [Kind; 4] = [Kind::Connect, Kind::Reconnect, Kind::Rotate, Kind::Remove];

    /// The code it is recorded under.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Kind::Connect => "connect",
            Kind::Reconnect => "reconnect",
            Kind::Rotate => "rotate",
            Kind::Remove => "remove",
        }
    }
}

/// How far an operation got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Recorded; nothing was sent to the broker.
    Admitted,
    /// The broker may have been asked to sign in.
    AuthenticationStarted,
    /// Signed in, and the change to make is recorded.
    PlanReady,
    /// Done.
    Committed,
    /// Refused or given up, with nothing changed.
    Rejected,
    /// It stopped while signing in, so nobody knows whether the broker did.
    AuthenticationUnknown,
    /// Stopped by a change made elsewhere.
    Blocked,
}

impl Stage {
    const ALL: [Stage; 7] = [
        Stage::Admitted,
        Stage::AuthenticationStarted,
        Stage::PlanReady,
        Stage::Committed,
        Stage::Rejected,
        Stage::AuthenticationUnknown,
        Stage::Blocked,
    ];
    pub(super) const TERMINAL: [Stage; 4] = [
        Stage::Committed,
        Stage::Rejected,
        Stage::AuthenticationUnknown,
        Stage::Blocked,
    ];

    /// The code it is recorded under.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Stage::Admitted => "admitted",
            Stage::AuthenticationStarted => "authentication_started",
            Stage::PlanReady => "plan_ready",
            Stage::Committed => "committed",
            Stage::Rejected => "rejected",
            Stage::AuthenticationUnknown => "authentication_unknown",
            Stage::Blocked => "blocked",
        }
    }

    /// Whether the operation is over.
    #[must_use]
    pub fn is_terminal(self) -> bool {
        Stage::TERMINAL.contains(&self)
    }
}

fn kind_of(value: &Value) -> Result<Kind> {
    let code = text_of(value, "kind")?;
    Kind::ALL
        .into_iter()
        .find(|kind| kind.code() == code)
        .ok_or(INVALID)
}

fn stage_of(value: &Value, key: &str) -> Result<Stage> {
    let code = text_of(value, key)?;
    Stage::ALL
        .into_iter()
        .find(|stage| stage.code() == code)
        .ok_or(INVALID)
}

/// One revision of the settings, or of their broker section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    /// The workspace's identity.
    pub instance_id: String,
    /// The revision's number, from 1.
    pub generation: i64,
}

impl Record for Revision {
    fn value(&self) -> Value {
        object([
            ("instance_id", text(&self.instance_id)),
            ("generation", Value::int(self.generation)),
        ])
    }

    fn from(value: &Value) -> Result<Self> {
        let revision = Self {
            instance_id: text_of(value, "instance_id")?,
            generation: int_of(value, "generation")?,
        };
        ensure(is_canonical_uuid(&revision.instance_id) && revision.generation >= 1)?;
        Ok(revision)
    }
}

fn selector_value(selector: &BrokerSelector) -> Value {
    object([
        ("adapter_id", text(selector.adapter_id())),
        ("account_id", text(selector.account_id())),
    ])
}

fn selector_of(value: &Value) -> Result<BrokerSelector> {
    let value = field(value, "selector")?;
    BrokerSelector::new(
        &text_of(value, "adapter_id")?,
        &text_of(value, "account_id")?,
    )
    .map_err(|_| INVALID)
}

fn version_value(version: &CredentialVersion) -> Value {
    object([
        ("vault_incarnation", text(&version.vault_incarnation)),
        ("generation", Value::int(version.generation)),
    ])
}

fn version_of(value: &Value, selector: &BrokerSelector) -> Result<CredentialVersion> {
    let version = CredentialVersion {
        selector: selector.clone(),
        vault_incarnation: text_of(value, "vault_incarnation")?,
        generation: int_of(value, "generation")?,
    };
    ensure(
        is_canonical_uuid4(&version.vault_incarnation)
            && (0..=GENERATION_MAX).contains(&version.generation),
    )?;
    Ok(version)
}

/// Who asked for a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    /// The operator.
    pub actor: String,
    /// The session it was asked in: `session:` and a SHA-256 in hex.
    pub session_binding: String,
}

/// One change to one account, as it was asked for.
#[derive(Clone, PartialEq)]
pub struct Request {
    /// The operation's identity, a version-4 UUID the caller chose. Asking
    /// again with the same one gives the same operation.
    pub operation_id: String,
    /// What to do.
    pub kind: Kind,
    /// To which account.
    pub selector: BrokerSelector,
    /// For whom.
    pub actor: Actor,
    /// The settings' revision the caller saw.
    pub expected_workspace: Revision,
    /// The broker section's revision the caller saw.
    pub expected_brokers: Revision,
    /// The account's version in the vault the caller saw.
    pub expected_credential: CredentialVersion,
    /// The label to show, at most 256 characters.
    pub label: String,
    /// The credentials given, or `None` to use the ones held.
    pub credentials: Option<Value>,
    /// The market data to take from a new account ([`DATA_ROLES`]).
    pub data_roles: Vec<String>,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Request")
            .field("operation_id", &self.operation_id)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl Request {
    /// What is kept in the open: the request without its credentials.
    pub(super) fn identity(&self) -> Value {
        object([
            ("operation_id", text(&self.operation_id)),
            ("kind", text(self.kind.code())),
            ("selector", selector_value(&self.selector)),
            (
                "actor",
                object([
                    ("actor", text(&self.actor.actor)),
                    ("session_binding", text(&self.actor.session_binding)),
                ]),
            ),
            ("expected_workspace", self.expected_workspace.value()),
            ("expected_broker_workspace", self.expected_brokers.value()),
            (
                "expected_credential",
                version_value(&self.expected_credential),
            ),
            ("broker", text(self.selector.adapter_id())),
            ("label", text(&self.label)),
            (
                "data_roles",
                Value::Array(self.data_roles.iter().map(|role| text(role)).collect()),
            ),
        ])
    }

    pub(super) fn from_identity(value: &Value, credentials: Option<Value>) -> Result<Self> {
        let selector = selector_of(value)?;
        let actor = field(value, "actor")?;
        let Value::Array(roles) = field(value, "data_roles")? else {
            return Err(INVALID);
        };
        let request = Self {
            operation_id: text_of(value, "operation_id")?,
            kind: kind_of(value)?,
            actor: Actor {
                actor: text_of(actor, "actor")?,
                session_binding: text_of(actor, "session_binding")?,
            },
            expected_workspace: Record::from(field(value, "expected_workspace")?)?,
            expected_brokers: Record::from(field(value, "expected_broker_workspace")?)?,
            expected_credential: version_of(field(value, "expected_credential")?, &selector)?,
            label: text_of(value, "label")?,
            credentials,
            data_roles: roles.iter().map(some_text).collect::<Result<_>>()?,
            selector,
        };
        request.check()?;
        Ok(request)
    }

    /// Whether every part is what it should be.
    pub(super) fn check(&self) -> Result<()> {
        let mut roles = self.data_roles.clone();
        roles.sort_unstable();
        roles.dedup();
        let session = self.actor.session_binding.strip_prefix("session:");
        ensure(
            is_canonical_uuid4(&self.operation_id)
                && (1..=256).contains(&self.actor.actor.len())
                && self
                    .actor
                    .actor
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_.:@-".contains(&byte))
                && session.is_some_and(is_digest)
                && is_canonical_uuid(&self.expected_workspace.instance_id)
                && self.expected_workspace.generation >= 1
                && self.expected_brokers.generation >= 1
                && self.expected_workspace.instance_id == self.expected_brokers.instance_id
                && self.expected_credential.selector == self.selector
                && is_canonical_uuid4(&self.expected_credential.vault_incarnation)
                && self.expected_credential.generation >= 0
                && self.label.chars().count() <= 256
                && roles.len() == self.data_roles.len()
                && roles.iter().all(|role| DATA_ROLES.contains(&role.as_str()))
                && matches!(self.credentials, None | Some(Value::Object(_)))
                && (self.kind != Kind::Remove
                    || (self.credentials.is_none() && self.data_roles.is_empty())),
        )?;
        self.text().map(drop)
    }
}

impl Record for Request {
    fn value(&self) -> Value {
        let mut value = self.identity();
        value.set(
            "credentials",
            self.credentials.clone().unwrap_or(Value::Null),
        );
        value
    }

    fn from(value: &Value) -> Result<Self> {
        let credentials = maybe(value, "credentials", |held| Ok(held.clone()))?;
        Self::from_identity(value, credentials)
    }
}

/// The settings' own record of the last change to its broker accounts. The
/// vault holds the same one, so either file alone shows whether the other
/// kept up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Witness {
    /// The workspace's identity.
    pub workspace_instance: String,
    /// The vault's identity.
    pub vault_incarnation: String,
    /// The operation that made the change.
    pub operation_id: String,
    /// How many changes there have been.
    pub epoch: i64,
    /// The broker section's digest before it.
    pub before_digest: String,
    /// And after it.
    pub after_digest: String,
    /// The settings' revision it was written in.
    pub commit_workspace: Revision,
    /// The broker section's revision then.
    pub commit_brokers: Revision,
}

impl Record for Witness {
    fn value(&self) -> Value {
        object([
            ("schema", Value::int(1)),
            ("workspace_instance", text(&self.workspace_instance)),
            ("vault_incarnation", text(&self.vault_incarnation)),
            ("operation_id", text(&self.operation_id)),
            ("epoch", Value::int(self.epoch)),
            ("before_digest", text(&self.before_digest)),
            ("after_digest", text(&self.after_digest)),
            ("commit_workspace", self.commit_workspace.value()),
            ("commit_broker_workspace", self.commit_brokers.value()),
        ])
    }

    fn from(value: &Value) -> Result<Self> {
        let witness = Self {
            workspace_instance: text_of(value, "workspace_instance")?,
            vault_incarnation: text_of(value, "vault_incarnation")?,
            operation_id: text_of(value, "operation_id")?,
            epoch: int_of(value, "epoch")?,
            before_digest: text_of(value, "before_digest")?,
            after_digest: text_of(value, "after_digest")?,
            commit_workspace: Record::from(field(value, "commit_workspace")?)?,
            commit_brokers: Record::from(field(value, "commit_broker_workspace")?)?,
        };
        ensure(
            is_canonical_uuid4(&witness.vault_incarnation)
                && is_canonical_uuid4(&witness.operation_id)
                && is_digest(&witness.before_digest)
                && is_digest(&witness.after_digest)
                && witness.epoch >= 0
                && witness.workspace_instance == witness.commit_workspace.instance_id
                && witness.workspace_instance == witness.commit_brokers.instance_id
                && (witness.epoch != 0 || witness.before_digest == witness.after_digest),
        )?;
        // The settings hold it inside a larger file, so its keys are checked
        // here rather than by its text.
        ensure(canonical(value)? == witness.text()?)?;
        Ok(witness)
    }
}

/// What enrolment set out to do, kept so that a restart finishes the same one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Intent {
    pub(super) workspace_instance: String,
    pub(super) vault_incarnation: String,
    pub(super) operation_id: String,
    pub(super) expected_workspace: Revision,
    pub(super) expected_brokers: Revision,
    pub(super) before_digest: String,
}

impl Record for Intent {
    fn value(&self) -> Value {
        object([
            ("workspace_instance", text(&self.workspace_instance)),
            ("vault_incarnation", text(&self.vault_incarnation)),
            ("operation_id", text(&self.operation_id)),
            ("before_digest", text(&self.before_digest)),
            ("expected_workspace", self.expected_workspace.value()),
            ("expected_broker_workspace", self.expected_brokers.value()),
        ])
    }

    fn from(value: &Value) -> Result<Self> {
        let intent = Self {
            workspace_instance: text_of(value, "workspace_instance")?,
            vault_incarnation: text_of(value, "vault_incarnation")?,
            operation_id: text_of(value, "operation_id")?,
            expected_workspace: Record::from(field(value, "expected_workspace")?)?,
            expected_brokers: Record::from(field(value, "expected_broker_workspace")?)?,
            before_digest: text_of(value, "before_digest")?,
        };
        ensure(
            is_canonical_uuid4(&intent.vault_incarnation)
                && is_canonical_uuid4(&intent.operation_id)
                && is_digest(&intent.before_digest)
                && intent.workspace_instance == intent.expected_workspace.instance_id
                && intent.workspace_instance == intent.expected_brokers.instance_id,
        )?;
        Ok(intent)
    }
}

/// How an operation ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    /// The operation.
    pub operation_id: String,
    /// The account.
    pub selector: BrokerSelector,
    /// What was asked.
    pub kind: Kind,
    /// Where it ended.
    pub state: Stage,
    /// Why, when it was not done.
    pub reason: Option<String>,
    /// What changed, when it was.
    pub committed: Option<Committed>,
}

/// The versions a finished change left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Committed {
    /// The account's version in the vault.
    pub credential: CredentialVersion,
    /// The settings' revision.
    pub workspace: Revision,
    /// The broker section's revision.
    pub brokers: Revision,
}

impl Record for Receipt {
    fn value(&self) -> Value {
        let done = self.committed.as_ref();
        object([
            ("operation_id", text(&self.operation_id)),
            ("selector", selector_value(&self.selector)),
            ("kind", text(self.kind.code())),
            ("state", text(self.state.code())),
            ("reason", optional(self.reason.as_deref(), text)),
            (
                "credential_version",
                optional(done, |done| version_value(&done.credential)),
            ),
            (
                "commit_workspace",
                optional(done, |done| done.workspace.value()),
            ),
            (
                "commit_broker_workspace",
                optional(done, |done| done.brokers.value()),
            ),
        ])
    }

    fn from(value: &Value) -> Result<Self> {
        let selector = selector_of(value)?;
        let credential = maybe(value, "credential_version", |held| {
            version_of(held, &selector)
        })?;
        let workspace: Option<Revision> = maybe(value, "commit_workspace", Record::from)?;
        let brokers: Option<Revision> = maybe(value, "commit_broker_workspace", Record::from)?;
        let committed = match (credential, workspace, brokers) {
            (Some(credential), Some(workspace), Some(brokers)) => {
                ensure(credential.generation >= 1 && workspace.instance_id == brokers.instance_id)?;
                Some(Committed {
                    credential,
                    workspace,
                    brokers,
                })
            }
            (None, None, None) => None,
            _ => return Err(INVALID),
        };
        let receipt = Self {
            operation_id: text_of(value, "operation_id")?,
            kind: kind_of(value)?,
            state: stage_of(value, "state")?,
            reason: maybe(value, "reason", some_text)?,
            committed,
            selector,
        };
        ensure(
            is_canonical_uuid4(&receipt.operation_id)
                && receipt.state.is_terminal()
                && receipt.reason.as_deref().is_none_or(is_reason)
                && (receipt.state == Stage::Committed) == receipt.committed.is_some(),
        )?;
        Ok(receipt)
    }
}

/// An operation given up, and whether its change had been made by then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Abandoned {
    /// Whether the settings already held the change.
    pub committed: bool,
    /// Why.
    pub reason: String,
}

/// One operation in the ledger. It holds no credentials.
#[derive(Debug, Clone, PartialEq)]
pub struct Operation {
    /// The request, without the credentials it came with.
    pub request: Request,
    /// How far it got.
    pub stage: Stage,
    /// The settings' record of its change.
    pub witness: Option<Witness>,
    /// How it ended.
    pub receipt: Option<Receipt>,
    /// Whether it was given up.
    pub abandoned: Option<Abandoned>,
    /// The broker section's digest before and after the change it plans.
    pub digests: Option<(String, String)>,
    /// Whether writing the settings was tried. It is tried only once.
    pub workspace_attempted: bool,
    /// Whether the settings and the vault were then found to disagree.
    pub workspace_conflicted: bool,
}

impl Operation {
    pub(super) fn admitted(request: &Request) -> Self {
        let mut request = request.clone();
        request.credentials = None;
        Self {
            request,
            stage: Stage::Admitted,
            witness: None,
            receipt: None,
            abandoned: None,
            digests: None,
            workspace_attempted: false,
            workspace_conflicted: false,
        }
    }

    /// Refuses a request whose record could outgrow the limit later, before
    /// the broker is asked anything.
    pub(super) fn check_room(&self) -> Result<()> {
        let top = |instance: &str| Revision {
            instance_id: instance.to_owned(),
            generation: GENERATION_MAX,
        };
        let request = &self.request;
        let workspace = top(&request.expected_workspace.instance_id);
        for state in Stage::TERMINAL {
            let done = state == Stage::Committed;
            let mut credential = request.expected_credential.clone();
            credential.generation = GENERATION_MAX;
            let widest = Self {
                stage: state,
                witness: done.then(|| Witness {
                    workspace_instance: workspace.instance_id.clone(),
                    vault_incarnation: credential.vault_incarnation.clone(),
                    operation_id: request.operation_id.clone(),
                    epoch: GENERATION_MAX,
                    before_digest: "0".repeat(64),
                    after_digest: "f".repeat(64),
                    commit_workspace: workspace.clone(),
                    commit_brokers: workspace.clone(),
                }),
                receipt: Some(Receipt {
                    operation_id: request.operation_id.clone(),
                    selector: request.selector.clone(),
                    kind: request.kind,
                    state,
                    reason: (!done).then(|| "r".repeat(64)),
                    committed: done.then(|| Committed {
                        credential: credential.clone(),
                        workspace: workspace.clone(),
                        brokers: workspace.clone(),
                    }),
                }),
                abandoned: Some(Abandoned {
                    committed: false,
                    reason: "r".repeat(64),
                }),
                digests: Some(("0".repeat(64), "f".repeat(64))),
                ..self.clone()
            };
            // `true` is shorter than the `false` counted for `abandoned`.
            canonical(&widest.value()).map(drop)?;
        }
        Ok(())
    }
}

impl Record for Operation {
    fn value(&self) -> Value {
        let given_up = self.abandoned.as_ref();
        let digests = self.digests.as_ref();
        object([
            ("identity", self.request.identity()),
            ("stage", text(self.stage.code())),
            ("witness", optional(self.witness.as_ref(), Record::value)),
            ("receipt", optional(self.receipt.as_ref(), Record::value)),
            ("abandoned", Value::Bool(given_up.is_some())),
            (
                "abandonment_committed",
                Value::Bool(given_up.is_some_and(|given_up| given_up.committed)),
            ),
            (
                "abandonment_reason",
                optional(given_up, |given_up| text(&given_up.reason)),
            ),
            (
                "before_digest",
                optional(digests, |(before, _)| text(before)),
            ),
            ("after_digest", optional(digests, |(_, after)| text(after))),
            ("workspace_attempted", Value::Bool(self.workspace_attempted)),
            (
                "workspace_conflicted",
                Value::Bool(self.workspace_conflicted),
            ),
        ])
    }

    fn from(value: &Value) -> Result<Self> {
        let abandoned = match (
            bool_of(value, "abandoned")?,
            bool_of(value, "abandonment_committed")?,
            maybe(value, "abandonment_reason", some_text)?,
        ) {
            (false, false, None) => None,
            (true, committed, Some(reason)) if is_reason(&reason) => {
                Some(Abandoned { committed, reason })
            }
            _ => return Err(INVALID),
        };
        let digests = match (
            maybe(value, "before_digest", some_text)?,
            maybe(value, "after_digest", some_text)?,
        ) {
            (None, None) => None,
            (Some(before), Some(after)) if is_digest(&before) && is_digest(&after) => {
                Some((before, after))
            }
            _ => return Err(INVALID),
        };
        let operation = Self {
            request: Request::from_identity(field(value, "identity")?, None)?,
            stage: stage_of(value, "stage")?,
            witness: maybe(value, "witness", Record::from)?,
            receipt: maybe(value, "receipt", Record::from)?,
            abandoned,
            digests,
            workspace_attempted: bool_of(value, "workspace_attempted")?,
            workspace_conflicted: bool_of(value, "workspace_conflicted")?,
        };
        let request = &operation.request;
        let attempted = operation.workspace_attempted;
        let committed = operation.stage == Stage::Committed;
        ensure(
            (attempted || !operation.workspace_conflicted)
                && (!attempted
                    || ((committed || operation.stage == Stage::PlanReady)
                        && operation.digests.is_some()))
                && (attempted || !committed)
                && (attempted
                    || !operation
                        .abandoned
                        .as_ref()
                        .is_some_and(|given_up| given_up.committed))
                && operation
                    .witness
                    .as_ref()
                    .is_none_or(|witness| witness.operation_id == request.operation_id)
                && operation.stage.is_terminal() == operation.receipt.is_some()
                && operation.receipt.as_ref().is_none_or(|receipt| {
                    receipt.operation_id == request.operation_id
                        && receipt.selector == request.selector
                        && receipt.kind == request.kind
                        && receipt.state == operation.stage
                }),
        )?;
        Ok(operation)
    }
}

/// The change an operation plans, kept encrypted.
pub(super) struct Plan {
    /// The credentials a session is renewed with; `None` for a removal.
    pub(super) credentials: Option<Value>,
    /// Whether the session can only read; `None` for a removal.
    pub(super) read_only: Option<bool>,
}

impl Record for Plan {
    fn value(&self) -> Value {
        object([
            (
                "replay_credentials",
                self.credentials.clone().unwrap_or(Value::Null),
            ),
            ("read_only", optional(self.read_only, Value::Bool)),
        ])
    }

    fn from(value: &Value) -> Result<Self> {
        let plan = Self {
            credentials: maybe(value, "replay_credentials", |held| Ok(held.clone()))?,
            read_only: maybe(value, "read_only", |held| match held {
                Value::Bool(flag) => Ok(*flag),
                _ => Err(INVALID),
            })?,
        };
        ensure(canonical(value)? == plan.text()?)?;
        Ok(plan)
    }
}

impl Plan {
    /// Whether it is a plan for this kind of operation.
    pub(super) fn fits(&self, kind: Kind) -> bool {
        match (&self.credentials, self.read_only) {
            (None, None) => kind == Kind::Remove,
            (Some(Value::Object(_)), Some(_)) => kind != Kind::Remove,
            _ => false,
        }
    }
}
