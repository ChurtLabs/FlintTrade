//! The broker accounts signed in here: the sign-in flow, what the vault
//! keeps of it, and the sessions held in memory.
//!
//! Every change goes through the account ledger
//! ([`flinttrade_store::broker_accounts`]), so a stop half way is told from
//! a refusal. A browser sign-in is kept in memory only until the broker
//! sends the person back; the ledger is claimed then, not while a page is
//! open. A session is read from the vault again after a restart, while it
//! still has time left.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use flinttrade_brokers::signin::{Given, Secret, SignInError, Step, Way};
use flinttrade_brokers::{AccessToken, BrokerAccount, BrokerSession};
use flinttrade_core::brokers::Broker;
use flinttrade_store::WorkspaceLease;
use flinttrade_store::account::vault_password;
use flinttrade_store::audit_chain::AuditChain;
use flinttrade_store::broker_accounts::{
    Actor, BrokerAccounts, BrokerAccountsError, Kind, Receipt, Request, SignedIn,
};
use flinttrade_store::pyjson;
use flinttrade_store::vault::{BrokerSelector, Vault};
use serde_json::{Map, Value, json};
use time::OffsetDateTime;

use super::names::Names;
use super::seen::{self, Comparisons};
use crate::link::AccountRef;
use crate::prices::hub::Clock;

/// How long a person has to finish on the broker's page.
const PAGE_OPEN: Duration = Duration::from_secs(600);
/// The way in by a page of the broker's.
pub const PAGE: &str = "browser";
/// Stands for whichever of the broker's other ways was filled in.
pub const AT_ONCE: &str = "";
/// The most sign-ins waiting on a broker's page at once.
const MOST_WAITING: usize = 16;

/// Why an account change or read was not done, by a stable code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The vault has no password yet, or could not be opened.
    VaultClosed,
    /// Something in the request is missing or malformed.
    Invalid,
    /// Another change is in progress, or the account changed meanwhile.
    Busy,
    /// No such account here.
    NotFound,
    /// Nothing kept can sign in again: the person has to.
    FreshSignInNeeded,
    /// The page was open too long, was used already, or is not one of ours.
    PageExpired,
    /// The person came back without agreeing.
    Cancelled,
    /// The broker said no.
    BrokerRefused,
    /// No answer came, so the broker may have signed the person in.
    OutcomeUnknown,
    /// The broker signed in a different user from the account's.
    WrongUser,
    /// Another account here is the same user at the same broker.
    AlreadyConnected,
    /// An account at another broker has this name: a name is one account's.
    NameTaken,
    /// It could not be kept in the vault.
    NotSaved,
}

impl Refused {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::VaultClosed => "account_setup_vault_closed",
            Self::Invalid => "account_setup_invalid",
            Self::Busy => "account_setup_conflict",
            Self::NotFound => "account_not_found",
            Self::FreshSignInNeeded => "account_fresh_sign_in_needed",
            Self::PageExpired => "account_sign_in_expired",
            Self::Cancelled => "account_sign_in_cancelled",
            Self::BrokerRefused => "account_sign_in_refused",
            Self::OutcomeUnknown => "account_sign_in_unconfirmed",
            Self::WrongUser => "account_wrong_user",
            Self::AlreadyConnected => "account_already_connected",
            Self::NameTaken => "account_name_taken",
            Self::NotSaved => "account_not_saved",
        }
    }
}

/// Whether no other broker's account is called `selector`'s name. The vault
/// refuses a second one.
fn name_is_free(vault: &Vault, selector: &BrokerSelector) -> Result<(), Refused> {
    let accounts = vault.accounts().map_err(|_| Refused::NotSaved)?;
    let taken = accounts.iter().any(|account| {
        account.selector.account_id() == selector.account_id()
            && account.selector.adapter_id() != selector.adapter_id()
    });
    if taken {
        Err(Refused::NameTaken)
    } else {
        Ok(())
    }
}

impl From<BrokerAccountsError> for Refused {
    fn from(error: BrokerAccountsError) -> Self {
        match error {
            BrokerAccountsError::Contract => Self::Invalid,
            BrokerAccountsError::Conflict | BrokerAccountsError::Workspace => Self::Busy,
            _ => Self::NotSaved,
        }
    }
}

impl From<SignInError> for Refused {
    fn from(error: SignInError) -> Self {
        match error {
            SignInError::UnknownWay
            | SignInError::Missing(_)
            | SignInError::BadToken
            | SignInError::Expired => Self::Invalid,
            SignInError::Cancelled => Self::Cancelled,
            SignInError::Refused { .. } => Self::BrokerRefused,
            SignInError::Unknown => Self::OutcomeUnknown,
        }
    }
}

/// A sign-in somebody asked for.
pub struct Ask {
    /// Its id, a version-4 UUID; also what a repeat is known by.
    pub operation_id: String,
    /// The account.
    pub account: AccountRef,
    /// What to call it.
    pub label: String,
    /// Who asked, and in which session.
    pub actor: Actor,
    /// The way in: a [`Way::code`], or [`AT_ONCE`].
    pub way: String,
    /// What they gave for it. Empty means what the vault holds.
    pub given: Given,
    /// Whether they said the session is only to read with.
    pub read_only: bool,
}

impl fmt::Debug for Ask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ask")
            .field("way", &self.way)
            .finish_non_exhaustive()
    }
}

/// A page to open, and the word that ties the way back to it.
#[derive(Debug)]
pub struct Page {
    /// The broker's page.
    pub url: String,
    /// The word.
    pub state: String,
}

struct Waiting {
    ask: Ask,
    since: Instant,
}

/// The accounts of one workspace whose brokers are signed in to here.
pub struct Accounts {
    lease: Arc<WorkspaceLease>,
    brokers: Vec<Arc<dyn BrokerAccount>>,
    redirect: String,
    clock: Arc<dyn Clock>,
    names: Names,
    vault: Mutex<Option<Arc<Vault>>>,
    waiting: Mutex<HashMap<String, Waiting>>,
    sessions: RwLock<BTreeMap<AccountRef, Arc<BrokerSession>>>,
    /// What the first look at each account gave.
    pub(super) comparisons: Comparisons,
    /// Held for the whole of a change, so two never cross.
    changing: tokio::sync::Mutex<()>,
}

impl fmt::Debug for Accounts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Accounts").finish_non_exhaustive()
    }
}

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn random<const N: usize>() -> Result<[u8; N], Refused> {
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes).map_err(|_| Refused::NotSaved)?;
    Ok(bytes)
}

/// A fresh operation id.
///
/// # Errors
///
/// When the operating system gives no randomness.
pub fn new_operation_id() -> Result<String, Refused> {
    let mut bytes = random::<16>()?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

fn selector(account: &AccountRef) -> Result<BrokerSelector, Refused> {
    BrokerSelector::new(&account.adapter, &account.account).map_err(|_| Refused::Invalid)
}

/// What the vault keeps of a sign-in: what was given and is good again, and
/// the session. A code or password good for one sign-in is left out.
fn kept(ask: &Ask, once: &[&str], session: &BrokerSession) -> Value {
    let mut kept: Map<String, Value> = ask
        .given
        .iter()
        .filter(|(name, _)| !once.contains(&name.as_str()))
        .map(|(name, value)| (name.clone(), json!(value.expose().trim())))
        .collect();
    kept.insert("access_token".into(), json!(session.token.expose_secret()));
    kept.insert("user_id".into(), json!(session.user_id));
    kept.insert(
        "expires_at".into(),
        json!(session.expires_at.unix_timestamp()),
    );
    kept.insert("read_only".into(), json!(session.read_only));
    kept.insert("way".into(), json!(ask.way));
    Value::Object(kept)
}

fn to_vault(value: &Value) -> Result<pyjson::Value, Refused> {
    pyjson::parse(&value.to_string()).map_err(|_| Refused::Invalid)
}

/// What the vault holds for `account`, or nothing.
fn held(vault: &Vault, account: &BrokerSelector) -> Option<pyjson::Value> {
    vault.credentials(account).ok()
}

fn held_text(held: &pyjson::Value, name: &str) -> Option<String> {
    held.get(name)
        .and_then(pyjson::Value::as_str)
        .filter(|text| !text.is_empty())
        .map(ToOwned::to_owned)
}

/// An account the vault holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    /// The broker, and the account's id there.
    pub place: AccountRef,
    /// The name the person gave it.
    pub label: String,
    /// Whether it is marked primary.
    pub is_primary: bool,
}

/// Whether `way` asks for `name`, and it was filled in.
fn asks_for(way: &Way, name: &str, value: &Secret) -> bool {
    way.fields.iter().any(|field| field.name == name) && !value.expose().trim().is_empty()
}

/// Which of the ways without a page of the broker's a sign-in goes by: the
/// one everything was given for. With nothing given it is the one the
/// account last went by, or else a pasted token.
fn way_at_once<'a>(
    ways: &'a [Way],
    given: &Given,
    held: Option<&pyjson::Value>,
) -> Option<&'a Way> {
    let ways = || ways.iter().filter(|way| way.code != PAGE);
    let filled = |way: &&Way| {
        given
            .iter()
            .filter(|(name, value)| asks_for(way, name, value))
            .count()
    };
    if ways().any(|way| filled(&way) > 0) {
        // Half a set of keys is a mistake, not a wish for the old ones.
        return ways().find(|way| filled(way) == way.fields.len());
    }
    let last = held.and_then(|held| held_text(held, "way"));
    ways()
        .find(|way| Some(way.code) == last.as_deref())
        .or_else(|| ways().find(|way| way.code == "token"))
}

/// The session the vault's credentials hold, when they hold a whole one.
/// Ones an older FlintTrade kept have no user or end, and give none.
fn restored(held: &pyjson::Value) -> Option<BrokerSession> {
    Some(BrokerSession {
        user_id: held_text(held, "user_id")?,
        token: AccessToken::new(held_text(held, "access_token")?),
        // Anything but a plain "no" counts as read-only.
        read_only: !matches!(held.get("read_only"), Some(pyjson::Value::Bool(false))),
        expires_at: OffsetDateTime::from_unix_timestamp(held.get("expires_at")?.as_i64()?).ok()?,
    })
}

impl Accounts {
    /// Accounts at `brokers` in the leased workspace. The brokers send
    /// people back to `redirect`, and call each contract as `names` says.
    #[must_use]
    pub fn new(
        lease: Arc<WorkspaceLease>,
        brokers: Vec<Arc<dyn BrokerAccount>>,
        redirect: String,
        clock: Arc<dyn Clock>,
        names: Names,
    ) -> Self {
        Self {
            lease,
            brokers,
            redirect,
            clock,
            names,
            vault: Mutex::new(None),
            waiting: Mutex::new(HashMap::new()),
            sessions: RwLock::new(BTreeMap::new()),
            comparisons: Comparisons::default(),
            changing: tokio::sync::Mutex::new(()),
        }
    }

    /// The broker with this adapter id, when it is signed in to here.
    #[must_use]
    pub fn broker(&self, adapter: &str) -> Option<&Arc<dyn BrokerAccount>> {
        self.brokers
            .iter()
            .find(|broker| broker.broker().code() == adapter)
    }

    /// What each broker calls a contract, shared with whoever loads it.
    #[must_use]
    pub const fn names(&self) -> &Names {
        &self.names
    }

    /// The brokers signed in to here.
    #[must_use]
    pub fn brokers(&self) -> &[Arc<dyn BrokerAccount>] {
        &self.brokers
    }

    /// Where the brokers send people back to.
    #[must_use]
    pub fn redirect(&self) -> &str {
        &self.redirect
    }

    fn now(&self) -> OffsetDateTime {
        self.clock.now().as_offset()
    }

    /// The vault, opened on first use: until Setup there is no password for
    /// it. Opening it brings back the sessions it keeps. It blocks.
    fn open_vault(&self) -> Result<Arc<Vault>, Refused> {
        let mut slot = locked(&self.vault);
        if let Some(vault) = slot.as_ref() {
            return Ok(Arc::clone(vault));
        }
        let password = vault_password(self.lease.workspace().root()).ok_or(Refused::VaultClosed)?;
        let (vault, _) = Vault::open(&self.lease, &password).map_err(|_| Refused::VaultClosed)?;
        let vault = Arc::new(vault);
        self.restore(&vault);
        *slot = Some(Arc::clone(&vault));
        Ok(vault)
    }

    fn restore(&self, vault: &Vault) {
        let now = self.now();
        let mut sessions = self
            .sessions
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        for account in vault.accounts().unwrap_or_default() {
            let place = AccountRef {
                adapter: account.selector.adapter_id().to_owned(),
                account: account.selector.account_id().to_owned(),
            };
            if self.broker(&place.adapter).is_none() {
                continue;
            }
            let session = held(vault, &account.selector).as_ref().and_then(restored);
            if let Some(session) = session.filter(|session| session.expires_at > now) {
                sessions.insert(place, Arc::new(session));
            }
        }
    }

    /// Brings back the sessions the vault keeps, if it can be opened: the
    /// first thing after a restart that asks for a session.
    pub async fn wake(self: &Arc<Self>) {
        let this = Arc::clone(self);
        let _ = blocking(move || this.open_vault().map(|_| ())).await;
    }

    /// The accounts the vault holds at the brokers signed in to here, oldest
    /// first; none when it cannot be read.
    pub async fn held(self: &Arc<Self>) -> Vec<Held> {
        self.read_held().await.unwrap_or_default()
    }

    /// The accounts the vault holds at the brokers signed in to here, oldest
    /// first.
    ///
    /// # Errors
    /// [`Refused::VaultClosed`] when the vault cannot be read, or Setup has
    /// not made it yet.
    pub async fn read_held(self: &Arc<Self>) -> Result<Vec<Held>, Refused> {
        let this = Arc::clone(self);
        blocking(move || {
            let accounts = this.open_vault()?.accounts();
            let accounts = accounts.map_err(|_| Refused::VaultClosed)?;
            let ours = accounts.into_iter().filter_map(|account| {
                let place = AccountRef {
                    adapter: account.selector.adapter_id().to_owned(),
                    account: account.selector.account_id().to_owned(),
                };
                this.broker(&place.adapter).is_some().then_some(Held {
                    place,
                    label: account.label,
                    is_primary: account.is_primary,
                })
            });
            Ok(ours.collect())
        })
        .await
    }

    /// Every account the vault holds, at any broker; `None` when it cannot be
    /// read.
    pub async fn everywhere(self: &Arc<Self>) -> Option<Vec<AccountRef>> {
        let this = Arc::clone(self);
        let read = blocking(move || {
            let accounts = this.open_vault()?.accounts();
            let accounts = accounts.map_err(|_| Refused::VaultClosed)?;
            let place = accounts.into_iter().map(|account| AccountRef {
                adapter: account.selector.adapter_id().to_owned(),
                account: account.selector.account_id().to_owned(),
            });
            Ok(place.collect())
        });
        read.await.ok()
    }

    /// Whether an account at `broker` is held.
    pub async fn any_at(self: &Arc<Self>, broker: Broker) -> bool {
        let held = self.held().await;
        held.iter().any(|held| held.place.adapter == broker.code())
    }

    /// The account's session, while it lasts. [`wake`](Self::wake) first.
    #[must_use]
    pub fn session(&self, account: &AccountRef) -> Option<Arc<BrokerSession>> {
        let now = self.now();
        self.sessions
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(account)
            .filter(|session| session.expires_at > now)
            .map(Arc::clone)
    }

    /// Every account's session that still lasts. [`wake`](Self::wake) first.
    #[must_use]
    pub fn signed_in(&self) -> Vec<(AccountRef, Arc<BrokerSession>)> {
        let now = self.now();
        self.sessions
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(_, session)| session.expires_at > now)
            .map(|(account, session)| (account.clone(), Arc::clone(session)))
            .collect()
    }

    /// A session at `broker`, whichever account's.
    pub async fn session_at(self: &Arc<Self>, broker: Broker) -> Option<Arc<BrokerSession>> {
        let held = self.held().await;
        held.iter()
            .filter(|held| held.place.adapter == broker.code())
            .find_map(|held| self.session(&held.place))
    }

    /// Forgets a session the broker no longer takes, unless a newer one has
    /// taken its place.
    pub fn ended(&self, account: &AccountRef, session: &Arc<BrokerSession>) {
        let mut sessions = self
            .sessions
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if sessions
            .get(account)
            .is_some_and(|held| Arc::ptr_eq(held, session))
        {
            sessions.remove(account);
        }
    }

    /// Fills in what was left out of `ask` from what the vault holds. It
    /// blocks.
    fn fill(&self, ask: &mut Ask) -> Result<(), Refused> {
        let broker = self.broker(&ask.account.adapter).ok_or(Refused::Invalid)?;
        let vault = self.open_vault()?;
        // Said before the person goes to the broker, not after.
        name_is_free(&vault, &selector(&ask.account)?)?;
        let held = held(&vault, &selector(&ask.account)?);
        let way = if ask.way == AT_ONCE {
            way_at_once(broker.ways(), &ask.given, held.as_ref())
        } else {
            broker.ways().iter().find(|way| way.code == ask.way)
        }
        .ok_or(Refused::Invalid)?;
        way.code.clone_into(&mut ask.way);
        // Only what the way asks for is kept or sent.
        ask.given.retain(|name, value| asks_for(way, name, value));
        if ask.given.len() == way.fields.len() {
            return Ok(());
        }
        if !ask.given.is_empty() {
            // Half a set of keys is a mistake, not a wish for the old ones.
            return Err(Refused::Invalid);
        }
        let held = held.ok_or(Refused::NotFound)?;
        // One kept as read-only stays so.
        ask.read_only |= restored(&held).is_none_or(|session| session.read_only);
        for field in way.fields {
            let value = held_text(&held, field.name).ok_or(Refused::FreshSignInNeeded)?;
            ask.given.insert(field.name.to_owned(), Secret::new(value));
        }
        Ok(())
    }

    /// Starts signing in on the broker's own page.
    ///
    /// # Errors
    ///
    /// [`Refused`] when something is missing, or too many pages are open.
    pub async fn open_page(self: Arc<Self>, mut ask: Ask) -> Result<Page, Refused> {
        let this = Arc::clone(&self);
        let ask = blocking(move || {
            selector(&ask.account)?;
            // Before the person goes anywhere: there must be a vault to keep it.
            this.open_vault()?;
            this.fill(&mut ask)?;
            Ok(ask)
        })
        .await?;
        let state = URL_SAFE_NO_PAD.encode(random::<32>()?);
        let broker = self.broker(&ask.account.adapter).ok_or(Refused::Invalid)?;
        let step = broker
            .begin(&ask.way, &ask.given, &self.redirect, &state, self.now())
            .await?;
        // A way that is done at once has no page, and goes through `sign_in`.
        let Step::Open { url } = step else {
            return Err(Refused::Invalid);
        };
        let mut waiting = locked(&self.waiting);
        waiting
            .retain(|_, page| page.since.elapsed() < PAGE_OPEN && page.ask.account != ask.account);
        if waiting.len() >= MOST_WAITING {
            return Err(Refused::Busy);
        }
        waiting.insert(
            state.clone(),
            Waiting {
                ask,
                since: Instant::now(),
            },
        );
        Ok(Page { url, state })
    }

    /// Finishes a sign-in with the query the broker sent the person back
    /// with. Each page is good for one way back.
    ///
    /// # Errors
    ///
    /// [`Refused`], after the ledger has what happened.
    pub async fn come_back(
        self: Arc<Self>,
        returned: Vec<(String, String)>,
    ) -> Result<Receipt, Refused> {
        let state = returned
            .iter()
            .find(|(name, _)| name == "state")
            .map(|(_, state)| state.clone());
        let page = {
            let mut waiting = locked(&self.waiting);
            state
                .or_else(|| self.newest_without_state(&waiting))
                .and_then(|state| waiting.remove(&state))
        };
        let page = page
            .filter(|page| page.since.elapsed() < PAGE_OPEN)
            .ok_or(Refused::PageExpired)?;
        self.change(page.ask, Some(returned)).await
    }

    /// The page a way back without a `state` answers: the last one opened at
    /// a broker that cannot bring it back. The code it brings is good only
    /// with the key and secret given for that page, which the broker checks.
    fn newest_without_state(&self, waiting: &HashMap<String, Waiting>) -> Option<String> {
        waiting
            .iter()
            .filter(|(_, page)| {
                self.broker(&page.ask.account.adapter)
                    .is_some_and(|broker| !broker.returns_state())
            })
            .max_by_key(|(_, page)| page.since)
            .map(|(state, _)| state.clone())
    }

    /// Signs in at once with what was given or, when nothing was, with what
    /// the vault holds.
    ///
    /// # Errors
    ///
    /// [`Refused`], after the ledger has what happened.
    pub async fn sign_in(self: Arc<Self>, mut ask: Ask) -> Result<Receipt, Refused> {
        let this = Arc::clone(&self);
        let ask = blocking(move || {
            this.fill(&mut ask)?;
            Ok(ask)
        })
        .await?;
        self.change(ask, None).await
    }

    /// One whole sign-in. It runs on a task of its own, so a caller that
    /// goes away cannot leave it half done.
    async fn change(
        self: Arc<Self>,
        ask: Ask,
        returned: Option<Vec<(String, String)>>,
    ) -> Result<Receipt, Refused> {
        tokio::spawn(async move {
            let _one = self.changing.lock().await;
            let ask = Arc::new(ask);
            let (this, asked) = (Arc::clone(&self), Arc::clone(&ask));
            if let Some(done) = blocking(move || this.admit(&asked)).await? {
                return Ok(done);
            }
            let outcome = self.ask_broker(&ask, returned.as_deref()).await;
            let this = Arc::clone(&self);
            blocking(move || this.settle(&ask, outcome)).await
        })
        .await
        .map_err(|_| Refused::NotSaved)?
    }

    async fn ask_broker(
        &self,
        ask: &Ask,
        returned: Option<&[(String, String)]>,
    ) -> Result<BrokerSession, SignInError> {
        let broker = self
            .broker(&ask.account.adapter)
            .ok_or(SignInError::UnknownWay)?;
        let (way, given, now) = (&ask.way, &ask.given, self.now());
        match returned {
            Some(returned) => {
                broker
                    .finish(way, given, &self.redirect, returned, now)
                    .await
            }
            None => match broker.begin(way, given, &self.redirect, "", now).await? {
                Step::Done(session) => Ok(session),
                Step::Open { .. } => Err(SignInError::UnknownWay),
            },
        }
    }

    /// The ledger of this workspace, under it from the first use on.
    fn ledger<'a>(&'a self, vault: &'a Vault) -> Result<BrokerAccounts<'a>, Refused> {
        let ledger = BrokerAccounts::open(vault, &self.lease)?;
        if !vault.account_enrolled().map_err(|_| Refused::NotSaved)? {
            ledger.enrol()?;
        }
        Ok(ledger)
    }

    fn request(
        &self,
        vault: &Vault,
        ledger: &BrokerAccounts<'_>,
        kind: Kind,
        ask: &Ask,
        credentials: Option<pyjson::Value>,
    ) -> Result<Request, Refused> {
        let selector = selector(&ask.account)?;
        let settings = ledger.settings()?;
        let state = vault
            .selector_state(&selector)
            .map_err(|_| Refused::NotSaved)?;
        Ok(Request {
            operation_id: ask.operation_id.clone(),
            kind,
            selector,
            actor: ask.actor.clone(),
            expected_workspace: settings.revision().clone(),
            expected_brokers: settings.brokers_revision().clone(),
            expected_credential: state.version,
            label: ask.label.clone(),
            credentials,
            data_roles: Vec::new(),
        })
    }

    /// The receipt of the change this same request already made, when it is a
    /// repeat: its answer was lost on the way.
    fn repeated(ledger: &BrokerAccounts<'_>, ask: &Ask) -> Result<Option<Receipt>, Refused> {
        let Ok(operation) = ledger.operation(&ask.operation_id) else {
            return Ok(None);
        };
        let same = operation.request.selector == selector(&ask.account)?
            && operation.request.actor == ask.actor;
        operation
            .receipt
            .filter(|_| same)
            .map(Some)
            .ok_or(Refused::Busy)
    }

    /// Claims the ledger for `ask` and notes that the broker is being asked.
    /// A repeat is answered with its receipt instead.
    fn admit(&self, ask: &Ask) -> Result<Option<Receipt>, Refused> {
        let vault = self.open_vault()?;
        let ledger = self.ledger(&vault)?;
        self.clear_leftover(&ledger)?;
        if let Some(done) = Self::repeated(&ledger, ask)? {
            return Ok(Some(done));
        }
        name_is_free(&vault, &selector(&ask.account)?)?;
        let known = vault
            .account(&selector(&ask.account)?)
            .map_err(|_| Refused::NotSaved)?
            .is_some();
        let kind = if known {
            Kind::Reconnect
        } else {
            Kind::Connect
        };
        let given: Map<String, Value> = ask
            .given
            .iter()
            .map(|(name, value)| (name.clone(), json!(value.expose())))
            .collect();
        let given = to_vault(&Value::Object(given))?;
        let request = self.request(&vault, &ledger, kind, ask, Some(given))?;
        ledger.admit(&request)?;
        ledger.start_sign_in(&ask.operation_id)?;
        Ok(None)
    }

    /// Writes down what the broker answered, and holds the session. A change
    /// that cannot be written down is given up, so the next one can start.
    fn settle(
        &self,
        ask: &Ask,
        outcome: Result<BrokerSession, SignInError>,
    ) -> Result<Receipt, Refused> {
        let vault = self.open_vault()?;
        let ledger = self.ledger(&vault)?;
        let settled = self.write_down(&vault, &ledger, ask, outcome);
        if settled.is_err() {
            self.give_up(&ledger, &ask.operation_id);
        }
        settled
    }

    /// Finishes a change to one of these brokers' accounts that a stop left
    /// half way. Only one runs at a time, so any still open is a leftover.
    /// Flask's own are left to Flask.
    fn clear_leftover(&self, ledger: &BrokerAccounts<'_>) -> Result<(), Refused> {
        let Some(open) = ledger.active()? else {
            return Ok(());
        };
        if self.broker(open.request.selector.adapter_id()).is_none() {
            return Err(Refused::Busy);
        }
        let id = &open.request.operation_id;
        if ledger.recover()?.is_none() {
            ledger.abandon(id, "interrupted")?;
        }
        if ledger.release(id).is_err() {
            ledger.release_unconfirmed(id)?;
        }
        self.report(ledger);
        Ok(())
    }

    /// Lets go of a change that failed part way. One already let go of is
    /// left as it is.
    fn give_up(&self, ledger: &BrokerAccounts<'_>, id: &str) {
        let active = ledger.active().ok().flatten();
        if active.is_some_and(|active| active.request.operation_id == id) {
            let _ = ledger.abandon(id, "not_saved");
            let _ = ledger.release(id);
            let _ = ledger.release_unconfirmed(id);
            self.report(ledger);
        }
    }

    fn write_down(
        &self,
        vault: &Vault,
        ledger: &BrokerAccounts<'_>,
        ask: &Ask,
        outcome: Result<BrokerSession, SignInError>,
    ) -> Result<Receipt, Refused> {
        let id = &ask.operation_id;
        let end = |refused: Refused, reason: &str| {
            ledger.reject(id, reason)?;
            ledger.release(id)?;
            self.report(ledger);
            Err(refused)
        };
        let session = match outcome {
            Ok(mut session) => {
                session.read_only |= ask.read_only;
                session
            }
            Err(error) if error.is_refusal() => {
                let reason = match error {
                    SignInError::Refused { .. } => "authentication_rejected",
                    _ => error.code(),
                };
                return end(error.into(), reason);
            }
            Err(error) => {
                ledger.abandon(id, error.code())?;
                ledger.release_unconfirmed(id)?;
                self.report(ledger);
                return Err(error.into());
            }
        };
        if let Some((refused, reason)) = self.wrong_user(vault, ask, &session)? {
            return end(refused, reason);
        }
        let once: Vec<&str> = self
            .broker(&ask.account.adapter)
            .into_iter()
            .flat_map(|broker| broker.ways())
            .flat_map(|way| way.fields)
            .filter(|field| field.once)
            .map(|field| field.name)
            .collect();
        let credentials = to_vault(&kept(ask, &once, &session))?;
        ledger.plan(
            id,
            Some(SignedIn {
                credentials: &credentials,
                read_only: session.read_only,
            }),
        )?;
        let receipt = ledger.commit(id)?;
        self.sessions
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(ask.account.clone(), Arc::new(session));
        ledger.release(id)?;
        self.report(ledger);
        Ok(receipt)
    }

    /// An account stays one person's: a sign-in as somebody else would put
    /// their positions and orders under its name.
    fn wrong_user(
        &self,
        vault: &Vault,
        ask: &Ask,
        session: &BrokerSession,
    ) -> Result<Option<(Refused, &'static str)>, Refused> {
        let this = selector(&ask.account)?;
        for account in vault.accounts().map_err(|_| Refused::NotSaved)? {
            if account.selector.adapter_id() != this.adapter_id() {
                continue;
            }
            let user = held(vault, &account.selector)
                .as_ref()
                .and_then(|held| held_text(held, "user_id"));
            let same = user.as_deref() == Some(session.user_id.as_str());
            if account.selector == this && user.is_some() && !same {
                return Ok(Some((Refused::WrongUser, "wrong_user")));
            }
            if account.selector != this && same {
                return Ok(Some((Refused::AlreadyConnected, "already_connected")));
            }
        }
        Ok(None)
    }

    /// Hands finished changes to the audit log. One it refuses waits for the
    /// next time.
    fn report(&self, ledger: &BrokerAccounts<'_>) {
        if let Ok(chain) = AuditChain::for_workspace(self.lease.workspace().root()) {
            let _ = ledger.deliver_audit(&chain);
        }
    }

    /// Takes the account out of the vault and forgets its session. `ask`
    /// needs no way in and nothing given.
    ///
    /// # Errors
    ///
    /// [`Refused`] when there is no such account or it could not be removed.
    pub async fn remove(self: Arc<Self>, ask: Ask) -> Result<Receipt, Refused> {
        tokio::spawn(async move {
            let _one = self.changing.lock().await;
            let this = Arc::clone(&self);
            blocking(move || {
                let vault = this.open_vault()?;
                let ledger = this.ledger(&vault)?;
                this.clear_leftover(&ledger)?;
                if let Some(done) = Self::repeated(&ledger, &ask)? {
                    return Ok(done);
                }
                let account = vault
                    .account(&selector(&ask.account)?)
                    .map_err(|_| Refused::NotSaved)?
                    .ok_or(Refused::NotFound)?;
                let ask = Ask {
                    label: account.label,
                    ..ask
                };
                let id = &ask.operation_id;
                ledger.admit(&this.request(&vault, &ledger, Kind::Remove, &ask, None)?)?;
                let done = ledger.plan(id, None).and_then(|()| ledger.commit(id));
                if done.is_err() {
                    this.give_up(&ledger, id);
                }
                let receipt = done?;
                this.sessions
                    .write()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&ask.account);
                if let Err(error) = seen::forget(this.lease.workspace().root(), &ask.account) {
                    eprintln!(
                        "flinttrade-host: what a removed account held is still kept: {error}"
                    );
                }
                ledger.release(id)?;
                this.report(&ledger);
                Ok(receipt)
            })
            .await
        })
        .await
        .map_err(|_| Refused::NotSaved)?
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Refused> + Send + 'static,
) -> Result<T, Refused> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| Refused::NotSaved)?
}
