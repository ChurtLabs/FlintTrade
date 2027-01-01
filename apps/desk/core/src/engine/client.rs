//! The typed client: what the desk asks the engine, and what each answer
//! means for the System panel, the Journal, the Brokers and Data sections,
//! the Automation and Evaluation windows, the engine's Practice agent, and
//! the one order the desk sends ([`Client::place_order`]).
//!
//! Every call is one blocking request on the background executor. The
//! answers are the shapes in [`flinttrade_view::engine`]; the HTTP status
//! decides the state (not running, signed out, not allowed), never the
//! engine's English message.

use flinttrade_core::codes::Mode;
use flinttrade_core::ist::IstDateTime;
use flinttrade_strategy::StrategyFile;
use flinttrade_view::agent::{AgentEvent, AgentRun, AgentStart, AgentState};
use flinttrade_view::arbitrage::ArbitrageTable;
use flinttrade_view::basket_margin::BasketMargin;
use flinttrade_view::brief::{BriefQuestion, KeptBrief};
use flinttrade_view::broker_charges::BrokerCharges;
use flinttrade_view::broker_held::{AccountChanges, ApprovalPage};
use flinttrade_view::broker_sign_in::Problem;
use flinttrade_view::brokers::masked_id;
use flinttrade_view::company::{
    Companies, CompanyEvents, CompanyResults, DeliveryDays, Every, Owners,
};
use flinttrade_view::crypto::CryptoTable;
use flinttrade_view::crypto_options::OptionTable;
use flinttrade_view::dates::{Calendar, Ipo, IpoList, Stage};
use flinttrade_view::engine::{
    AccountChanged, AccountFunds, AccountHolding, AccountList, AccountOrder, AccountPosition,
    AccountRefusal, AccountStatusPage, ActionLogPage, Adoption, AdoptionPage, Ai, AiPermissionPage,
    Alive, Answer, AuditDay, AuthStatus, AutomationNotices, BrokerCatalogue, BrokerPage, DailyNote,
    DatasetCatalogue, DayReport, DecisionLink, Experiment, ExperimentPage, FundedShares, Health,
    JobList, JournalPage, KillSwitchPage, Latency, LiveQualification, ModelFilePage, MtfLoans,
    NOT_IN_THIS_VERSION, OperatorStatus, OrderLimitsPage, Overnight, OvernightReports,
    OvernightSettings, Ping, PracticeFundsAnswer, PracticeOrders, PracticePositions,
    PriceCommodities, PriceHistory, PriceInstruments, PriceShares, RateLimits, ReadingRefused,
    Recorder, Refusal, RetrainingPage, RunnerList, ScanAlertList, ScheduleList, ScriptDownload,
    SignedIn, StoreSummary, StrategyFiles, StrategyList, StrategyLog, StrategyRun, StrategyRuns,
    StrategySaved, StrategyTest, StrategyVersions, TestRefusal, TickStatus, Traded, Trial,
    VaultAccount, VaultAccounts, route,
};
use flinttrade_view::evaluation;
use flinttrade_view::flow::{self, FlowRead};
use flinttrade_view::group_stops::GroupStops;
use flinttrade_view::live_orders::{Brackets, KeptExits, UnclearOrders};
use flinttrade_view::market::{Funds, MarketNow, News};
use flinttrade_view::option_test::OptionResult;
use flinttrade_view::past::{ExpiredContracts, ExpiredDays};
use flinttrade_view::position_exits::PositionExits;
use flinttrade_view::price_alerts::{AlertChange, PriceAlertList};
use flinttrade_view::ready::ReadyStrategies;
use flinttrade_view::scanner::{ScanAsk, ScanList};
use flinttrade_view::strategy_record::StrategyRecord;
use serde::Deserialize;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde_json::Value;
use time::Date;
use zeroize::Zeroizing;

use super::http::{self, Address, Failure, Limits, Method, Request, Response};
use super::stream::{self, EventStream, Opened, StreamLimits};
use crate::automate;
use crate::cancel_order::{self, Cancel, CancelAnswer};
use crate::crypto::CryptoOrder;
use crate::group_stops::GroupChange;
use crate::kept_stops::{self, CancelKept, KeptAccount, KeptCheck, Leave, LeaveAnswer};
use crate::live_check::{Checked, LiveCheck, Word};
use crate::loss_exit::{self, Told, Turn};
use crate::option_test::OptionTest;
use crate::past_prices::Past;
use crate::practice_order::{self, Answer as OrderAnswer, Roll, Ticket};
use crate::selling::{Selling, ToApprove, page_address};

/// The session the engine gave the desk: the same kind the React terminal
/// holds. Kept in memory only and wiped when dropped. Its `Debug` leaves
/// the session out, so it cannot reach a log line by accident.
pub struct Session {
    pub(super) bearer: Zeroizing<String>,
    /// The account's name, as the engine gave it.
    pub username: Option<String>,
    /// When the engine stops taking it (08:00 IST the next morning).
    pub expires: Option<IstDateTime>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("username", &self.username)
            .field("expires", &self.expires)
            .finish_non_exhaustive()
    }
}

impl Session {
    /// Whether the engine has stopped taking it by `now`.
    #[must_use]
    pub fn expired(&self, now: IstDateTime) -> bool {
        self.expires.is_some_and(|expires| now >= expires)
    }

    #[cfg(test)]
    pub fn for_tests(bearer: &str) -> Self {
        Self {
            bearer: Zeroizing::new(bearer.to_owned()),
            username: None,
            expires: None,
        }
    }
}

/// Why a read failed as a whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkError {
    /// Nothing answered at the address, or the host answered that the
    /// engine behind it is down.
    NotRunning,
    /// The engine no longer takes the session.
    SessionEnded,
    /// The engine answered in a way the desk cannot read. The detail is for
    /// the log and never holds the answer's body.
    Unreadable(String),
}

/// One part of the panel: read, or refused for this session.
#[derive(Debug, Clone, PartialEq)]
pub enum Part<T> {
    /// What the engine sent.
    Read(T),
    /// The session may not read it (403).
    NotAllowed,
    /// The engine has not opened it (503).
    NotOpen,
}

impl<T> Part<T> {
    /// What was read, if it was.
    #[must_use]
    pub const fn read(&self) -> Option<&T> {
        match self {
            Self::Read(value) => Some(value),
            Self::NotAllowed | Self::NotOpen => None,
        }
    }
}

/// A read the engine passes on to a broker account.
#[derive(Debug, Clone, PartialEq)]
pub enum BrokerRead<T> {
    /// The answer.
    Read(T),
    /// The session may not read it, or the account's ACL does not list the
    /// operator (403).
    NotAllowed,
    /// The account is signed out or another broker's, the broker refused
    /// (409), or the engine has not opened its accounts (503).
    Unavailable,
}

/// A read of an instrument's past candles.
#[derive(Debug, Clone, PartialEq)]
pub enum PastRead {
    /// The answer.
    Read(PriceHistory),
    /// The source of the prices is busy or did not answer.
    Later,
    /// The source does not know the instrument or wants a sign-in (404,
    /// 409), or this engine or session has no such read.
    Never,
}

/// A read of what is known of a share's company.
#[derive(Debug, Clone, PartialEq)]
pub enum CompanyRead<T> {
    /// The answer.
    Read(T),
    /// The source has none for this share (404).
    None,
    /// The source wants an Upstox account that is signed in (409).
    SignIn,
    /// The source is busy or did not answer.
    Later,
    /// This engine or session has no such read.
    Never,
}

/// A read of something a broker gives to an account of its own.
#[derive(Debug, Clone, PartialEq)]
pub enum BrokerTold<T> {
    /// The answer.
    Read(T),
    /// The broker has none of it.
    None,
    /// The account, or any that could be asked with, is not signed in.
    SignIn,
    /// The broker refused an account that is signed in: its plan leaves this
    /// out.
    Plan,
    /// The broker is busy or did not answer.
    Later,
    /// This engine or session has no such read.
    Never,
}

/// A read of NSE's shares ranked by their live prices.
#[derive(Debug, Clone, PartialEq)]
pub enum ScanRead {
    /// The list.
    Read(ScanList),
    /// The engine is still working out a usual day's volume: ask again.
    Preparing,
    /// The prices want an Upstox account that is signed in (409).
    SignIn,
    /// The source is busy or did not answer.
    Later,
    /// This engine or session has no such read.
    Never,
}

/// A sign-in to a broker the person asked for.
pub struct SignInAsk<'a> {
    /// The account.
    pub id: &'a AccountId,
    /// The name to show, or empty.
    pub label: &'a str,
    /// The engine does not have this account yet.
    pub fresh: bool,
    /// What was typed, by the names the engine gave the boxes. Empty: use
    /// what the engine keeps.
    pub given: &'a [(String, Zeroizing<Vec<u8>>)],
}

// What was typed never reaches a log.
impl std::fmt::Debug for SignInAsk<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignInAsk")
            .field("adapter", &self.id.adapter)
            .field("fresh", &self.fresh)
            .finish_non_exhaustive()
    }
}

impl SignInAsk<'_> {
    /// The open body, with whose account it is when `named`, and room for
    /// all of it, so that it never moves and leaves a copy.
    fn start(&self, named: bool) -> Zeroizing<Vec<u8>> {
        let typed: usize = self
            .given
            .iter()
            .map(|(name, value)| 6 * (name.len() + value.len()) + 8)
            .sum();
        let whose = [
            ("adapter_id", self.id.adapter.as_str()),
            ("account_id", self.id.account.as_str()),
            ("label", self.label),
        ];
        let names: usize = whose.iter().map(|(n, v)| 6 * (n.len() + v.len()) + 8).sum();
        let mut body = Zeroizing::new(Vec::with_capacity(typed + names + 32));
        body.push(b'{');
        if named {
            for (i, (name, value)) in whose
                .iter()
                .filter(|(name, value)| *name != "label" || !value.is_empty())
                .enumerate()
            {
                if i > 0 {
                    body.push(b',');
                }
                http::json_string(&mut body, name.as_bytes());
                body.push(b':');
                http::json_string(&mut body, value.as_bytes());
            }
        }
        body
    }
}

/// What came of a change to a broker account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountChange<T> {
    /// Done.
    Done(T),
    /// Not done, and why.
    Refused(Problem),
}

/// A fresh number for one change to a broker account, a version-4 UUID.
///
/// `None` when the operating system gives no randomness.
#[must_use]
pub fn new_change() -> Option<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).ok()?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let mut text = String::with_capacity(36);
    for (i, byte) in bytes.iter().enumerate() {
        if matches!(i, 4 | 6 | 8 | 10) {
            text.push('-');
        }
        let _ = std::fmt::Write::write_fmt(&mut text, format_args!("{byte:02x}"));
    }
    Some(text)
}

/// Why the engine did not change a broker account. Only its code is read:
/// its own words can quote a broker.
fn refusal_of<T>(answer: &Response, what: &str) -> Result<AccountChange<T>, LinkError> {
    let refusal = serde_json::from_slice::<AccountRefusal>(&answer.body).ok();
    let problem = refusal.as_ref().map_or(Problem::Unknown, Problem::of);
    match answer.status {
        401 => Err(LinkError::SessionEnded),
        502 | 504 if problem == Problem::Unknown => Err(LinkError::NotRunning),
        403 if problem == Problem::Unknown => Ok(AccountChange::Refused(Problem::NotAllowed)),
        400..=599 => Ok(AccountChange::Refused(problem)),
        status => Err(unexpected(what, status)),
    }
}

/// The session in a sign-in's or a setup step's answer, or why it cannot be
/// read, for the log.
pub(super) fn session_of(answer: &Response) -> Result<Session, String> {
    let signed_in: Answer<SignedIn> =
        serde_json::from_slice(&answer.body).map_err(|e| json_error("sign-in answer", &e))?;
    let SignedIn {
        token,
        username,
        expires_at,
        ..
    } = signed_in.data;
    Ok(Session {
        bearer: Zeroizing::new(token),
        username,
        expires: flinttrade_view::system::engine_time(&expires_at),
    })
}

/// Why a step of setup was refused. The engine's words are read for a 400
/// only: they name the box that is wrong.
fn setup_refusal(answer: &Response, what: &str) -> SetupError {
    match answer.status {
        400 => SetupError::Refused(
            serde_json::from_slice::<Refusal>(&answer.body)
                .ok()
                .and_then(|r| r.message),
        ),
        401 => SetupError::Wrong,
        429 => SetupError::TooManyTries,
        502..=504 => SetupError::NotRunning,
        status => SetupError::Failed(format!("{what} answered {status}")),
    }
}

/// The receipt of a change, `done` when it says so.
fn changed_of(
    answer: &Response,
    done: impl FnOnce(&AccountChanged) -> bool,
) -> Result<AccountChange<()>, LinkError> {
    if !matches!(answer.status, 200..=202) {
        return refusal_of(answer, "broker account");
    }
    let changed: AccountChanged = read(answer, "broker account")?;
    Ok(if done(&changed) {
        AccountChange::Done(())
    } else if changed.receipt.state == "rejected" {
        AccountChange::Refused(Problem::Refused)
    } else {
        AccountChange::Refused(Problem::Unconfirmed)
    })
}

/// One reading of a broker account, or why there is none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held<T> {
    /// What the broker gave.
    Read(T),
    /// The broker's sign-in has ended.
    SignInNeeded,
    /// The broker has switched this read off for a while.
    Closed,
    /// The engine cannot read this from the broker.
    Unsupported,
    /// The desk's session may not read accounts (403).
    NotAllowed,
    /// No answer came that could be shown.
    NoAnswer,
}

impl<T> Held<T> {
    /// What was read, if it was.
    #[must_use]
    pub const fn read(&self) -> Option<&T> {
        match self {
            Self::Read(value) => Some(value),
            _ => None,
        }
    }

    /// The same, with what was read made into something else.
    fn map<U>(self, make: impl FnOnce(T) -> U) -> Held<U> {
        match self {
            Self::Read(value) => Held::Read(make(value)),
            Self::SignInNeeded => Held::SignInNeeded,
            Self::Closed => Held::Closed,
            Self::Unsupported => Held::Unsupported,
            Self::NotAllowed => Held::NotAllowed,
            Self::NoAnswer => Held::NoAnswer,
        }
    }
}

/// A broker account by the ids the engine knows it by. The account's id is
/// the client's code at the broker: a screen shows it masked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountId {
    /// The broker: `upstox`.
    pub adapter: String,
    /// The account.
    pub account: String,
}

/// What one broker account holds.
#[derive(Debug, Clone, PartialEq)]
pub struct AccountHeld {
    /// Whose it is.
    pub id: AccountId,
    /// Its money for trading.
    pub funds: Held<AccountFunds>,
    /// Its holdings.
    pub holdings: Held<AccountList<AccountHolding>>,
    /// Its positions.
    pub positions: Held<AccountList<AccountPosition>>,
    /// What the broker has lent on its margin-funded shares; `None` when it
    /// has none.
    pub loans: Option<Held<MtfLoans>>,
}

/// The positions and today's orders of the account Live orders go to.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveBook {
    /// Whose they are.
    pub id: AccountId,
    /// Its positions.
    pub positions: Held<AccountList<AccountPosition>>,
    /// Its orders of the day.
    pub orders: Held<AccountList<AccountOrder>>,
    /// When it was asked for, IST.
    pub read_at: IstDateTime,
}

/// The broker accounts and what one of them holds, read in one go. Each
/// part is a read; none places, changes or cancels an order.
#[derive(Debug, Clone, PartialEq)]
pub struct PortfolioSnapshot {
    /// The brokers, for their names.
    pub catalogue: Part<BrokerCatalogue>,
    /// The accounts in the credential vault.
    pub accounts: Part<VaultAccounts>,
    /// What the shown one holds; `None` with no account signed in to read.
    pub held: Option<AccountHeld>,
    /// When the desk read it.
    pub read_at: IstDateTime,
}

/// The account to show of `accounts`: `picked` while it is still there,
/// else the primary one, else the first signed in, else the first.
#[must_use]
pub fn account_shown<'a>(
    accounts: &'a VaultAccounts,
    picked: Option<&AccountId>,
) -> Option<&'a VaultAccount> {
    let list = &accounts.accounts;
    picked
        .and_then(|id| {
            list.iter()
                .find(|a| a.adapter_id == id.adapter && a.account_id == id.account)
        })
        .or_else(|| list.iter().find(|a| a.is_primary))
        .or_else(|| list.iter().find(|a| a.has_session == Some(true)))
        .or_else(|| list.first())
}

/// A read of one record by its exact id.
#[derive(Debug, Clone, PartialEq)]
pub enum Lookup<T> {
    /// The record.
    Found(T),
    /// The engine holds no record with that id (400 or 404).
    Unknown,
    /// The session may not read it (403).
    NotAllowed,
    /// The engine is not keeping these records just now (503).
    NotOpen,
}

/// A read of a list or a check the engine keeps.
#[derive(Debug, Clone, PartialEq)]
pub enum Listed<T> {
    /// The answer.
    Found(T),
    /// The session may not read it (403).
    NotAllowed,
    /// The engine is not keeping it just now (503, or its services are
    /// closing).
    NotOpen,
}

/// The parts of FlintTrade this install does not have, so the desk does not
/// offer them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Missing {
    /// Uploaded strategies, scheduled jobs and scan alerts.
    pub automation: bool,
    /// Model runs, adoptions and retraining.
    pub evaluation: bool,
    /// The Practice agent.
    pub agent: bool,
}

/// Everything the Evaluation window lists, each part read on its own: the
/// first page of model runs and of adoptions, the retraining attempts, the
/// saved models' files and the Live qualification record.
#[derive(Debug, Clone, PartialEq)]
pub struct EvaluationLists {
    /// The newest model runs.
    pub runs: Listed<ExperimentPage>,
    /// The newest adoptions.
    pub adoptions: Listed<AdoptionPage>,
    /// The newest signal retraining attempts, at most
    /// [`route::EVALUATION_MOST`].
    pub retraining: Listed<RetrainingPage>,
    /// The saved models, at most [`route::EVALUATION_MOST`].
    pub model_files: Listed<ModelFilePage>,
    /// The Live qualification record the engine holds.
    pub live_qualification: Listed<LiveQualification>,
}

/// One model run with the trials the desk read of it.
#[derive(Debug, Clone, PartialEq)]
pub struct RunReading {
    /// The run.
    pub run: Experiment,
    /// The trials read, in the run's order; at most
    /// [`evaluation::MOST_TRIALS`].
    pub trials: Vec<Trial>,
    /// How many of those trials the engine would not give.
    pub unread: usize,
}

/// Why a sign-in failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignInError {
    /// Nothing answered.
    NotRunning,
    /// The password or the authenticator code is wrong (401).
    Wrong,
    /// Sign-in is locked after too many wrong passwords (423).
    Locked,
    /// The engine's own limit: five tries a minute (429).
    TooManyTries,
    /// Start-up is paused in the engine (409).
    Paused,
    /// Anything else.
    Failed(String),
}

/// The account setup makes. The desk keeps none of it.
pub struct NewAccount<'a> {
    /// Its name.
    pub username: &'a str,
    /// Where a password reset goes.
    pub email: &'a str,
    /// Its password.
    pub password: &'a [u8],
    /// Its six digits.
    pub pin: &'a [u8],
}

/// Why a step of setup failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupError {
    /// Nothing answered.
    NotRunning,
    /// There is an account already (409).
    Exists,
    /// The password or the authenticator code is wrong (401).
    Wrong,
    /// The engine's own limit (429).
    TooManyTries,
    /// The engine would not take what was typed (400), with its reason in
    /// words when it gave one.
    Refused(Option<String>),
    /// Anything else, for the log.
    Failed(String),
}

/// Everything the System panel shows, read in one go.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// The engine's health. Always readable with a session.
    pub health: Health,
    /// Order latency by broker.
    pub latency: Part<Latency>,
    /// The newest action log entries.
    pub actions: Part<ActionLogPage>,
    /// Today's order and safety audit.
    pub audit: Part<AuditDay>,
    /// When the desk read it.
    pub read_at: IstDateTime,
}

/// Everything the Brokers section shows, read in one go. Each part is a
/// read the React terminal's broker screens make; none carries a
/// credential, a session or a secret.
#[derive(Debug, Clone, PartialEq)]
pub struct BrokerSnapshot {
    /// The brokers FlintTrade knows and which are open for sign-in.
    pub catalogue: Part<BrokerCatalogue>,
    /// The accounts in the credential vault. Not open when the vault is
    /// closed.
    pub accounts: Part<VaultAccounts>,
    /// Each account's sign-in state.
    pub status: Part<AccountStatusPage>,
    /// The API rate limits in force, by broker.
    pub limits: Part<RateLimits>,
    /// When the desk read it.
    pub read_at: IstDateTime,
}

/// Everything the Data section shows, read in one go. Each part is a read
/// the React terminal's data screens make; none downloads, records or
/// deletes anything.
#[derive(Debug, Clone, PartialEq)]
pub struct DataSnapshot {
    /// The engine's health, for its stores and disk.
    pub health: Health,
    /// Tick capture: its state, counts and symbols.
    pub ticks: Part<TickStatus>,
    /// The price recorder. `None` when this engine has none.
    pub recorder: Option<Part<Recorder>>,
    /// The local price store, by bar length.
    pub store: Part<StoreSummary>,
    /// The recorded datasets and the native feeds.
    pub datasets: Part<DatasetCatalogue>,
    /// When the desk read it.
    pub read_at: IstDateTime,
}

/// Everything the Automation window lists, read in one go. An engine with
/// Python has uploaded strategies and runners; one without has the strategy
/// schedules and the notices instead.
#[derive(Debug, Clone, PartialEq)]
pub struct AutomationSnapshot {
    /// The uploaded strategies and their processes. Not open when the
    /// engine runs no strategy runner.
    pub strategies: Option<Part<StrategyList>>,
    /// The strategies running inside the engine.
    pub runners: Option<Part<RunnerList>>,
    /// The strategies on a schedule.
    pub schedules: Option<Part<ScheduleList>>,
    /// What automation told.
    pub notices: Option<Part<AutomationNotices>>,
    /// The scheduled jobs.
    pub jobs: Part<JobList>,
    /// The scan alerts. Not open when their store is not.
    pub alerts: Part<ScanAlertList>,
    /// When the desk read it.
    pub read_at: IstDateTime,
}

/// The Practice account, read in one go. Each part is a read the React
/// terminal makes in Practice; none places, changes or cancels an order.
#[derive(Debug, Clone, PartialEq)]
pub struct PracticeSnapshot {
    /// Capital, margin and realised P&L.
    pub funds: Part<PracticeFundsAnswer>,
    /// The open positions.
    pub positions: Part<PracticePositions>,
    /// Today's orders.
    pub orders: Part<PracticeOrders>,
    /// The stops for groups of positions.
    pub groups: Part<GroupStops>,
    /// Where positions close by themselves.
    pub exits: Part<PositionExits>,
    /// When the desk read it.
    pub read_at: IstDateTime,
}

/// What came of a change to the order limits.
pub type LimitsChange = Change<OrderLimitsPage>;

/// What came of a change made with the PIN.
#[derive(Debug, Clone, PartialEq)]
pub enum Change<T> {
    /// Saved: what is in force now.
    Saved(T),
    /// Refused, with the engine's reason in words when it gave one; nothing
    /// was changed.
    Refused(Option<String>),
}

/// What the engine answered to a press of the kill switch, or to turning it
/// off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KillAnswer {
    /// Done, with the engine's words on what came of it.
    Done(Option<String>),
    /// Refused, with the engine's reason in words when it gave one; nothing
    /// was changed.
    Refused(Option<String>),
}

/// What the engine answered to starting or stopping its Practice agent.
#[derive(Debug, Clone, PartialEq)]
pub enum AgentAnswer {
    /// It does so now; how the agent stands.
    Taken(Box<AgentState>),
    /// Refused, with the engine's reason when it gave one; nothing was
    /// started or stopped.
    Refused(Option<String>),
    /// It was asked and no answer the desk can read came back: whether it
    /// did is not known.
    Unknown,
}

/// What the engine answered about its backups, its updates or its reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Local<T> {
    /// Where they stand now.
    Told(T),
    /// Refused, with the engine's words and its code when it has one.
    Refused {
        /// A stable code: `update_needs_a_yes`.
        code: Option<String>,
        /// Why, in the engine's words.
        why: String,
    },
    /// This engine has no such path.
    NotThere,
}

impl<T> Local<T> {
    /// What was told, made into something else.
    pub fn map<U>(self, into: impl FnOnce(T) -> U) -> Local<U> {
        match self {
            Self::Told(told) => Local::Told(into(told)),
            Self::Refused { code, why } => Local::Refused { code, why },
            Self::NotThere => Local::NotThere,
        }
    }
}

/// What a question about a Live account's orders came to.
enum LiveTold<T> {
    Told(T),
    /// The session is not a Live one, or the engine keeps no such list.
    NotLive,
    /// Not answered, and why in words.
    Refused(String),
}

/// The body that names one account.
fn account_ask(id: &AccountId) -> Vec<u8> {
    let ask = serde_json::json!({"broker": id.adapter, "account_id": id.account});
    ask.to_string().into_bytes()
}

/// The engine's words once an order is settled.
#[derive(Deserialize)]
struct Settled {
    message: String,
}

/// A refusal with words, and maybe a code.
#[derive(Deserialize)]
struct WordedRefusal {
    #[serde(default)]
    code: Option<String>,
    message: String,
}

/// What the engine answered about a test of a strategy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tested<T> {
    /// What was asked for.
    Told(T),
    /// Refused, and why.
    Refused(TestRefusal),
    /// This engine tests no strategies: it has no such path.
    NotThere,
}

/// What the engine answered about the user's saved strategies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kept<T> {
    /// Done, with what it gave.
    Done(T),
    /// Refused, with the engine's reason when it gave one; nothing was
    /// changed.
    Refused(Option<String>),
    /// This engine keeps no strategies: it has no such path.
    NotKept,
    /// It was asked to change something and no answer the desk can read came
    /// back: whether it did is not known.
    Unknown,
}

impl<T> Kept<T> {
    /// The same answer without what it gave.
    fn done(self) -> Kept<()> {
        match self {
            Self::Done(_) => Kept::Done(()),
            Self::Refused(why) => Kept::Refused(why),
            Self::NotKept => Kept::NotKept,
            Self::Unknown => Kept::Unknown,
        }
    }
}

/// A saved strategy, opened.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct OpenedStrategy {
    /// Its number.
    pub id: i64,
    /// The version it is.
    pub version: i64,
    /// The strategy as that version has it.
    pub strategy: StrategyFile,
}

/// What became of a change to a saved strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrategyChange {
    /// It is saved as this version.
    Saved(StrategySaved),
    /// Nothing was saved: this newer version was saved in the meantime.
    Newer(i64),
}

/// The refusal of a change made on an older version.
#[derive(Deserialize)]
struct NewerVersion {
    code: String,
    latest: i64,
}

/// The client for one engine address.
#[derive(Debug, Clone, Copy)]
pub struct Client {
    pub(super) address: Address,
    limits: Limits,
}

impl Client {
    /// A client with the desk's limits.
    #[must_use]
    pub const fn new(address: Address) -> Self {
        Self {
            address,
            limits: Limits::DESK,
        }
    }

    /// A client with other limits, for tests.
    #[cfg(test)]
    pub const fn with_limits(address: Address, limits: Limits) -> Self {
        Self { address, limits }
    }

    fn get(&self, path: &str, bearer: Option<&str>) -> Result<Response, Failure> {
        http::send(
            self.address,
            &Request {
                method: Method::Get,
                path,
                bearer,
                json: None,
                content_type: None,
                mode: None,
                once: None,
            },
            self.limits,
        )
    }

    /// Whether the engine is up and whether an account is set up. Public:
    /// needs no session.
    pub fn status(&self) -> Result<AuthStatus, LinkError> {
        let alive = self.get(route::ALIVE, None).map_err(link_failure)?;
        match alive.status {
            200 => {
                let _: Alive = read(&alive, "alive")?;
            }
            502..=504 => return Err(LinkError::NotRunning),
            status => return Err(unexpected("alive", status)),
        }
        let answer = self.get(route::AUTH_STATUS, None).map_err(link_failure)?;
        match answer.status {
            200 => read::<Answer<AuthStatus>>(&answer, "auth status").map(|a| a.data),
            502..=504 => Err(LinkError::NotRunning),
            status => Err(unexpected("auth status", status)),
        }
    }

    /// Signs in with the account password, and the authenticator code when
    /// one is set up: the same request the React terminal makes. Neither is
    /// kept: the body is built in a buffer wiped when dropped.
    pub fn sign_in(&self, password: &[u8], code: Option<&[u8]>) -> Result<Session, SignInError> {
        let mut body = Zeroizing::new(Vec::with_capacity(password.len() + 64));
        body.extend_from_slice(b"{\"password\":");
        http::json_string(&mut body, password);
        if let Some(code) = code {
            body.extend_from_slice(b",\"totp_code\":");
            http::json_string(&mut body, code);
        }
        body.push(b'}');
        let answer = http::send(
            self.address,
            &Request {
                method: Method::Post,
                path: route::SIGN_IN,
                bearer: None,
                json: Some(&body),
                content_type: None,
                mode: None,
                once: None,
            },
            self.limits,
        )
        .map_err(|failure| match failure {
            Failure::NotRunning => SignInError::NotRunning,
            other => SignInError::Failed(format!("{other:?}")),
        })?;
        match answer.status {
            200 => session_of(&answer).map_err(SignInError::Failed),
            401 => Err(SignInError::Wrong),
            409 => Err(SignInError::Paused),
            423 => Err(SignInError::Locked),
            429 => Err(SignInError::TooManyTries),
            502..=504 => Err(SignInError::NotRunning),
            status => Err(SignInError::Failed(format!("sign-in answered {status}"))),
        }
    }

    /// Makes the operator's account. Nothing in `account` is kept: the body
    /// is built in a buffer wiped when dropped. The session it answers with
    /// is for [`Self::finish_setup`].
    pub fn set_up(&self, account: &NewAccount<'_>) -> Result<Session, SetupError> {
        let mut body = Zeroizing::new(Vec::with_capacity(1024));
        for (start, value) in [
            (&b"{\"username\":"[..], account.username.as_bytes()),
            (b",\"email\":", account.email.as_bytes()),
            (b",\"password\":", account.password),
            (b",\"pin\":", account.pin),
        ] {
            body.extend_from_slice(start);
            http::json_string(&mut body, value);
        }
        body.push(b'}');
        let answer = self.setup_post(route::SETUP, None, &body)?;
        match answer.status {
            200 | 201 => session_of(&answer).map_err(SetupError::Failed),
            409 => Err(SetupError::Exists),
            _ => Err(setup_refusal(&answer, "setup")),
        }
    }

    /// Carries on an unfinished setup with the account's password.
    pub fn resume_setup(
        &self,
        password: &[u8],
        code: Option<&[u8]>,
    ) -> Result<Session, SetupError> {
        let mut body = Zeroizing::new(Vec::with_capacity(password.len() * 2 + 64));
        body.extend_from_slice(b"{\"password\":");
        http::json_string(&mut body, password);
        if let Some(code) = code {
            body.extend_from_slice(b",\"totp_code\":");
            http::json_string(&mut body, code);
        }
        body.push(b'}');
        let answer = self.setup_post(route::SETUP_RESUME, None, &body)?;
        match answer.status {
            200 => session_of(&answer).map_err(SetupError::Failed),
            _ => Err(setup_refusal(&answer, "setup resume")),
        }
    }

    /// Finishes setup: opens the credential vault when it is shut, with a
    /// secret made here at random that nobody has to keep, then marks setup
    /// finished. Safe to do again.
    pub fn finish_setup(&self, session: &Session) -> Result<(), SetupError> {
        let status = self.status().map_err(|error| match error {
            LinkError::NotRunning => SetupError::NotRunning,
            other => SetupError::Failed(format!("{other:?}")),
        })?;
        if status.setup_finished == Some(true) {
            return Ok(());
        }
        let bearer = Some(session.bearer.as_str());
        if status.vault_open == Some(false) {
            let mut bytes = Zeroizing::new([0_u8; 32]);
            getrandom::fill(bytes.as_mut_slice())
                .map_err(|e| SetupError::Failed(format!("no random bytes: {e}")))?;
            let mut body = Zeroizing::new(Vec::with_capacity(96));
            body.extend_from_slice(b"{\"master_password\":\"");
            for byte in bytes.iter() {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                body.push(HEX[usize::from(byte >> 4)]);
                body.push(HEX[usize::from(byte & 0xf)]);
            }
            body.extend_from_slice(b"\"}");
            let answer = self.setup_post(route::SETUP_VAULT, bearer, &body)?;
            if answer.status != 200 {
                return Err(setup_refusal(&answer, "setup vault"));
            }
        }
        let answer = self.setup_post(route::SETUP_COMPLETE, bearer, b"{}")?;
        match answer.status {
            200 => Ok(()),
            _ => Err(setup_refusal(&answer, "setup complete")),
        }
    }

    /// The one way setup's four requests are sent.
    fn setup_post(
        &self,
        path: &str,
        bearer: Option<&str>,
        body: &[u8],
    ) -> Result<Response, SetupError> {
        http::send(
            self.address,
            &Request {
                method: Method::Post,
                path,
                bearer,
                json: Some(body),
                content_type: None,
                mode: None,
                once: None,
            },
            self.broker_limits(),
        )
        .map_err(|failure| match failure {
            Failure::NotRunning => SetupError::NotRunning,
            other => SetupError::Failed(format!("{other:?}")),
        })
    }

    /// Retires the session in the engine. Best effort: the desk forgets the
    /// session whatever this answers.
    pub fn sign_out(&self, session: &Session) -> Result<(), LinkError> {
        let answer = http::send(
            self.address,
            &Request {
                method: Method::Post,
                path: route::SIGN_OUT,
                bearer: Some(session.bearer.as_str()),
                json: None,
                content_type: None,
                mode: None,
                once: None,
            },
            self.limits,
        )
        .map_err(link_failure)?;
        match answer.status {
            200 => Ok(()),
            401 => Err(LinkError::SessionEnded),
            502..=504 => Err(LinkError::NotRunning),
            status => Err(unexpected("sign-out", status)),
        }
    }

    /// The engine's health. A degraded engine answers 503 with the same
    /// body, so both are read.
    pub fn health(&self, session: &Session) -> Result<Health, LinkError> {
        let answer = self
            .get(route::HEALTH, Some(session.bearer.as_str()))
            .map_err(link_failure)?;
        match answer.status {
            200 | 503 => read(&answer, "health"),
            401 => Err(LinkError::SessionEnded),
            502 | 504 => Err(LinkError::NotRunning),
            status => Err(unexpected("health", status)),
        }
    }

    fn part<T: DeserializeOwned>(
        &self,
        path: &str,
        what: &'static str,
        session: &Session,
    ) -> Result<Part<T>, LinkError> {
        let answer = self
            .get(path, Some(session.bearer.as_str()))
            .map_err(link_failure)?;
        part_of(&answer, what)
    }

    /// Order latency by broker.
    pub fn latency(&self, session: &Session) -> Result<Part<Latency>, LinkError> {
        self.part(route::LATENCY, "latency", session)
    }

    /// The newest action log entries.
    pub fn actions(&self, session: &Session) -> Result<Part<ActionLogPage>, LinkError> {
        self.part(route::ACTION_LOG, "action log", session)
    }

    /// Today's order and safety audit.
    pub fn order_audit(&self, session: &Session) -> Result<Part<AuditDay>, LinkError> {
        self.part(route::ORDER_AUDIT, "order audit", session)
    }

    /// The fills journalled over the IST days `start` to `end`, for one
    /// strategy when given. The route answers 200 with an error status when
    /// its store is not open; that reads as [`Part::NotOpen`], as a 503 does.
    pub fn journal(
        &self,
        session: &Session,
        kind: Traded,
        start: Date,
        end: Date,
        strategy: Option<&str>,
    ) -> Result<Part<JournalPage>, LinkError> {
        let path = route::journal_fills(kind, start, end, strategy);
        let answer = self
            .get(&path, Some(session.bearer.as_str()))
            .map_err(link_failure)?;
        if answer.status == 200 && !succeeded(&answer) {
            return Ok(Part::NotOpen);
        }
        // An engine too old to keep these answers with the other kind.
        Ok(match part_of::<JournalPage>(&answer, "journal")? {
            Part::Read(page) if !page.is_of(kind) => Part::NotOpen,
            part => part,
        })
    }

    /// The note for one IST day; empty when none was saved.
    pub fn note(&self, session: &Session, day: Date) -> Result<Part<DailyNote>, LinkError> {
        self.part(&route::journal_note(day), "journal note", session)
    }

    /// Saves the note for one IST day; empty text removes it. Not an order.
    pub fn save_note(
        &self,
        session: &Session,
        day: Date,
        content: &str,
    ) -> Result<Part<DailyNote>, LinkError> {
        let mut body = Vec::with_capacity(content.len() + 16);
        body.extend_from_slice(b"{\"content\":");
        http::json_string(&mut body, content.as_bytes());
        body.push(b'}');
        let path = route::journal_note(day);
        let answer = http::send(
            self.address,
            &Request {
                method: Method::Put,
                path: &path,
                bearer: Some(session.bearer.as_str()),
                json: Some(&body),
                content_type: None,
                mode: None,
                once: None,
            },
            self.limits,
        )
        .map_err(link_failure)?;
        part_of(&answer, "journal note")
    }

    /// FlintTrade's order limits. `None` when the engine keeps none: its
    /// order routes are the old ones, which have no such path.
    /// [`Part::NotOpen`] when it keeps them and can't read them now.
    pub fn order_limits(
        &self,
        session: &Session,
    ) -> Result<Option<Part<OrderLimitsPage>>, LinkError> {
        let answer = self
            .get(route::ORDER_LIMITS, Some(session.bearer.as_str()))
            .map_err(link_failure)?;
        if matches!(answer.status, 404 | 405) {
            return Ok(None);
        }
        part_of(&answer, "order limits").map(Some)
    }

    /// The kill switch. `None` when the engine keeps one of its own that a
    /// Practice session has no part in: its order routes are the old ones,
    /// which have no such read.
    pub fn kill_switch(
        &self,
        session: &Session,
    ) -> Result<Option<Part<KillSwitchPage>>, LinkError> {
        let answer = self
            .get(route::KILL_SWITCH, Some(session.bearer.as_str()))
            .map_err(link_failure)?;
        if matches!(answer.status, 404 | 405) {
            return Ok(None);
        }
        part_of(&answer, "kill switch").map(Some)
    }

    /// How the decision model stands for AI's orders. `None` when this
    /// engine or this session has no such connection.
    pub fn decision_link(&self, session: &Session) -> Result<Option<DecisionLink>, LinkError> {
        let answer = self
            .get(route::DECISION_STUDIO, Some(session.bearer.as_str()))
            .map_err(link_failure)?;
        if matches!(answer.status, 404 | 405) {
            return Ok(None);
        }
        Ok(match part_of(&answer, "decision model")? {
            Part::Read(link) => Some(link),
            Part::NotAllowed | Part::NotOpen => None,
        })
    }

    /// Hands the engine Studio's `address`, the `model`'s exact name and
    /// `created_key`: Studio's own answer to making the inference-only order
    /// key, passed on as it came. With `folder`, the engine checks the
    /// model's files there. `None` when the engine did not take it.
    pub fn hand_over_studio(
        &self,
        session: &Session,
        address: &str,
        model: &str,
        folder: Option<&str>,
        created_key: &[u8],
    ) -> Result<Option<DecisionLink>, LinkError> {
        // Room for all of it at once, so no copy of the key is left behind.
        let mut body = Zeroizing::new(Vec::with_capacity(
            created_key.len() + 6 * (address.len() + model.len() + folder.map_or(0, str::len)) + 64,
        ));
        body.extend_from_slice(b"{\"address\":");
        http::json_string(&mut body, address.as_bytes());
        body.extend_from_slice(b",\"model\":");
        http::json_string(&mut body, model.as_bytes());
        if let Some(folder) = folder {
            body.extend_from_slice(b",\"folder\":");
            http::json_string(&mut body, folder.as_bytes());
        }
        body.extend_from_slice(b",\"created_key\":");
        body.extend_from_slice(created_key);
        body.push(b'}');
        self.change_studio(session, Method::Put, &body)
    }

    /// Takes the decision model's connection back from the engine.
    pub fn take_back_studio(&self, session: &Session) -> Result<Option<DecisionLink>, LinkError> {
        self.change_studio(session, Method::Delete, b"{}")
    }

    fn change_studio(
        &self,
        session: &Session,
        method: Method,
        body: &[u8],
    ) -> Result<Option<DecisionLink>, LinkError> {
        let answer =
            self.send_within(session, method, route::DECISION_STUDIO, body, self.limits)?;
        if (400..500).contains(&answer.status) && answer.status != 401 {
            return Ok(None);
        }
        Ok(match part_of(&answer, "decision model")? {
            Part::Read(link) => Some(link),
            Part::NotAllowed | Part::NotOpen => None,
        })
    }

    /// Presses the kill switch: stops new orders and, when `close`, closes
    /// everything. Pressing it twice does no harm.
    pub fn press_kill_switch(
        &self,
        session: &Session,
        close: bool,
    ) -> Result<KillAnswer, LinkError> {
        let body: &[u8] = if close {
            b"{\"action\":\"close\",\"reason\":\"Pressed on the desk\"}"
        } else {
            b"{\"action\":\"stop\",\"reason\":\"Pressed on the desk\"}"
        };
        let limits = if close && self.limits == Limits::DESK {
            Limits::CLOSING
        } else {
            self.limits
        };
        self.kill_switch_change(session, Method::Post, body, limits)
    }

    /// Turns the kill switch off, once the engine has checked the account's
    /// `pin`, or the Live session when Live accounts were closed with it.
    /// `left_open`: the person was told that something may still be open in
    /// Live, and turns it off all the same. The PIN is not kept: the body is built in a buffer wiped when
    /// dropped.
    pub fn turn_off_kill_switch(
        &self,
        session: &Session,
        pin: &[u8],
        left_open: bool,
    ) -> Result<KillAnswer, LinkError> {
        const LEFT_OPEN: &[u8] =
            b",\"confirm_incomplete\":true,\"confirmation\":\"RESET WITH OPEN EXPOSURE\"";
        // Room for the whole body, so that it never moves and leaves a copy.
        let room = 6 * pin.len() + LEFT_OPEN.len() + 16;
        let mut body = Zeroizing::new(Vec::with_capacity(room));
        body.extend_from_slice(b"{\"pin\":");
        http::json_string(&mut body, pin);
        if left_open {
            body.extend_from_slice(LEFT_OPEN);
        }
        body.push(b'}');
        self.kill_switch_change(session, Method::Delete, &body, self.limits)
    }

    fn kill_switch_change(
        &self,
        session: &Session,
        method: Method,
        body: &[u8],
        limits: Limits,
    ) -> Result<KillAnswer, LinkError> {
        let answer = http::send(
            self.address,
            &Request {
                method,
                path: route::KILL_SWITCH,
                bearer: Some(session.bearer.as_str()),
                json: Some(body),
                content_type: None,
                mode: None,
                once: None,
            },
            limits,
        )
        .map_err(link_failure)?;
        let words = serde_json::from_slice::<Refusal>(&answer.body).ok();
        match answer.status {
            200 | 207 => Ok(KillAnswer::Done(words.and_then(|w| w.message))),
            401 if words.as_ref().and_then(|w| w.code.as_deref()) != Some("pin_wrong") => {
                Err(LinkError::SessionEnded)
            }
            400 | 401 | 403 | 404 | 405 | 409 | 429 | 503 => {
                Ok(KillAnswer::Refused(words.and_then(|w| w.message)))
            }
            502 | 504 => Err(LinkError::NotRunning),
            status => Err(unexpected("kill switch", status)),
        }
    }

    /// Changes the limits named in `changes`, once the engine has checked
    /// the account's `pin`. The PIN is not kept: the body is built in a
    /// buffer wiped when dropped. Not an order.
    pub fn change_order_limits(
        &self,
        session: &Session,
        pin: &[u8],
        changes: &[(String, String)],
    ) -> Result<LimitsChange, LinkError> {
        // Room for the whole body, so that it never moves and leaves a copy.
        let room: usize = changes
            .iter()
            .map(|(n, v)| 6 * (n.len() + v.len()) + 8)
            .sum();
        let mut body = Zeroizing::new(Vec::with_capacity(6 * pin.len() + room + 32));
        body.extend_from_slice(b"{\"pin\":");
        http::json_string(&mut body, pin);
        body.extend_from_slice(b",\"limits\":{");
        for (i, (name, value)) in changes.iter().enumerate() {
            if i > 0 {
                body.push(b',');
            }
            http::json_string(&mut body, name.as_bytes());
            body.push(b':');
            http::json_string(&mut body, value.as_bytes());
        }
        body.extend_from_slice(b"}}");
        self.change_limits(session, route::ORDER_LIMITS, &body)
    }

    /// Pauses new Live orders on `account`, or with the account's `pin` lets
    /// them in again. The PIN is not kept. Not an order.
    pub fn pause_account(
        &self,
        session: &Session,
        account: &str,
        pin: Option<&[u8]>,
    ) -> Result<LimitsChange, LinkError> {
        let room = 6 * (account.len() + pin.map_or(0, <[u8]>::len)) + 48;
        let mut body = Zeroizing::new(Vec::with_capacity(room));
        body.extend_from_slice(b"{\"account\":");
        http::json_string(&mut body, account.as_bytes());
        match pin {
            None => body.extend_from_slice(b",\"paused\":true}"),
            Some(pin) => {
                body.extend_from_slice(b",\"paused\":false,\"pin\":");
                http::json_string(&mut body, pin);
                body.push(b'}');
            }
        }
        self.change_limits(session, route::ACCOUNT_PAUSES, &body)
    }

    fn change_limits(
        &self,
        session: &Session,
        path: &str,
        body: &[u8],
    ) -> Result<LimitsChange, LinkError> {
        let answer = http::send(
            self.address,
            &Request {
                method: Method::Put,
                path,
                bearer: Some(session.bearer.as_str()),
                json: Some(body),
                content_type: None,
                mode: None,
                once: None,
            },
            self.limits,
        )
        .map_err(link_failure)?;
        change_of(&answer, "order limits")
    }

    /// AI's Live permission. `None` when the engine has no such thing: its
    /// order routes are the old ones.
    pub fn ai_permission(
        &self,
        session: &Session,
    ) -> Result<Option<Part<AiPermissionPage>>, LinkError> {
        let answer = self
            .get(route::AI_PERMISSION, Some(session.bearer.as_str()))
            .map_err(link_failure)?;
        if matches!(answer.status, 404 | 405) {
            return Ok(None);
        }
        part_of(&answer, "AI permission").map(Some)
    }

    /// Lets `ai` trade Live on `account_id` at `broker` up to and including
    /// `until`, in place of any other permission, once the engine has checked
    /// the account's `pin`. The PIN is not kept: the body is built in a
    /// buffer wiped when dropped.
    pub fn give_ai_permission(
        &self,
        session: &Session,
        pin: &[u8],
        ai: Ai,
        (broker, account_id): (&str, &str),
        until: time::Date,
    ) -> Result<Change<AiPermissionPage>, LinkError> {
        let until = route::iso_date(until);
        let rest = [
            ("ai", ai.code()),
            ("broker", broker),
            ("account_id", account_id),
            ("until", &until),
        ];
        // Room for the whole body, so that it never moves and leaves a copy.
        let room: usize = rest.iter().map(|(n, v)| 6 * (n.len() + v.len()) + 8).sum();
        let mut body = Zeroizing::new(Vec::with_capacity(6 * pin.len() + room + 32));
        body.extend_from_slice(b"{\"pin\":");
        http::json_string(&mut body, pin);
        for (name, value) in rest {
            body.push(b',');
            http::json_string(&mut body, name.as_bytes());
            body.push(b':');
            http::json_string(&mut body, value.as_bytes());
        }
        body.push(b'}');
        self.ai_permission_change(session, Method::Put, &body)
    }

    /// Ends the AI permission at once.
    pub fn end_ai_permission(
        &self,
        session: &Session,
    ) -> Result<Change<AiPermissionPage>, LinkError> {
        self.ai_permission_change(session, Method::Delete, b"{}")
    }

    fn ai_permission_change(
        &self,
        session: &Session,
        method: Method,
        body: &[u8],
    ) -> Result<Change<AiPermissionPage>, LinkError> {
        let answer = http::send(
            self.address,
            &Request {
                method,
                path: route::AI_PERMISSION,
                bearer: Some(session.bearer.as_str()),
                json: Some(body),
                content_type: None,
                mode: None,
                once: None,
            },
            self.limits,
        )
        .map_err(link_failure)?;
        change_of(&answer, "AI permission")
    }

    /// Where the engine's Practice agent is, in a Practice session.
    pub fn agent(&self, session: &Session) -> Result<Part<AgentState>, LinkError> {
        self.part(route::AGENT_STATUS, "agent", session)
    }

    /// The agent's last runs, newest first.
    pub fn agent_runs(&self, session: &Session) -> Result<Part<Vec<AgentRun>>, LinkError> {
        self.part(route::AGENT_RUNS, "agent runs", session)
    }

    /// The entries of `run`'s record after place `after`, oldest first; at
    /// most [`route::AGENT_EVENTS_PAGE`].
    pub fn agent_events(
        &self,
        session: &Session,
        run: &str,
        after: u64,
    ) -> Result<Part<Vec<AgentEvent>>, LinkError> {
        self.part(&route::agent_events(run, after), "agent record", session)
    }

    /// Starts the engine's Practice agent with what `start` says it may do.
    /// From then on the engine places Practice orders by itself.
    ///
    /// # Errors
    ///
    /// [`LinkError::NotRunning`] when nothing answered, so nothing was
    /// started, and [`LinkError::SessionEnded`] when the engine no longer
    /// takes the session.
    pub fn start_agent(
        &self,
        session: &Session,
        start: &AgentStart,
    ) -> Result<AgentAnswer, LinkError> {
        let body = serde_json::to_vec(start)
            .map_err(|e| LinkError::Unreadable(json_error("agent start", &e)))?;
        self.agent_press(session, route::AGENT_START, &body)
    }

    /// Stops the engine's Practice agent; it closes what it holds first.
    ///
    /// # Errors
    ///
    /// As [`Self::start_agent`].
    pub fn stop_agent(&self, session: &Session) -> Result<AgentAnswer, LinkError> {
        self.agent_press(session, route::AGENT_STOP, b"{\"square_off\":true}")
    }

    /// Asks the agent for `path`, marked Practice, once.
    fn agent_press(
        &self,
        session: &Session,
        path: &str,
        body: &[u8],
    ) -> Result<AgentAnswer, LinkError> {
        let sent = http::send(
            self.address,
            &Request {
                method: Method::Post,
                path,
                bearer: Some(session.bearer.as_str()),
                json: Some(body),
                content_type: None,
                mode: Some(Mode::Practice),
                once: None,
            },
            self.broker_limits(),
        );
        let answer = match sent {
            Ok(answer) => answer,
            Err(Failure::NotRunning) => return Err(LinkError::NotRunning),
            // It went out; whether the engine did it is not known.
            Err(_) => return Ok(AgentAnswer::Unknown),
        };
        match answer.status {
            200 | 202 => Ok(read::<Answer<AgentState>>(&answer, "agent")
                .map_or(AgentAnswer::Unknown, |a| {
                    AgentAnswer::Taken(Box::new(a.data))
                })),
            401 => Err(LinkError::SessionEnded),
            400 | 403 | 404 | 405 | 409 | 429 | 503 => Ok(AgentAnswer::Refused(
                serde_json::from_slice::<Refusal>(&answer.body)
                    .ok()
                    .and_then(|r| r.message),
            )),
            _ => Ok(AgentAnswer::Unknown),
        }
    }

    /// The user's saved strategies, the one saved last first.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn strategy_files(&self, session: &Session) -> Result<Kept<StrategyFiles>, LinkError> {
        let answer = self
            .get(route::STRATEGY_FILES, Some(session.bearer.as_str()))
            .map_err(link_failure)?;
        if answer.status == 200 {
            return read::<Answer<StrategyFiles>>(&answer, "saved strategies")
                .map(|a| Kept::Done(a.data));
        }
        kept_refusal(&answer)
    }

    fn strategy_read<T: DeserializeOwned>(
        &self,
        session: &Session,
        path: &str,
    ) -> Result<Kept<T>, LinkError> {
        let answer = self
            .get(path, Some(session.bearer.as_str()))
            .map_err(link_failure)?;
        if answer.status == 200 {
            return read::<Answer<T>>(&answer, "saved strategy").map(|a| Kept::Done(a.data));
        }
        kept_refusal(&answer)
    }

    /// Strategy `id`: version `number`, or the latest.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn strategy_file(
        &self,
        session: &Session,
        id: i64,
        number: Option<i64>,
    ) -> Result<Kept<OpenedStrategy>, LinkError> {
        let path = number.map_or_else(
            || route::strategy_file(id),
            |number| route::strategy_version(id, number),
        );
        self.strategy_read(session, &path)
    }

    /// The versions of strategy `id`, the newest first.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn strategy_versions(
        &self,
        session: &Session,
        id: i64,
    ) -> Result<Kept<StrategyVersions>, LinkError> {
        self.strategy_read(session, &route::strategy_versions(id))
    }

    /// Asks for a change to the saved strategies, once.
    fn strategy_change<T: DeserializeOwned>(
        &self,
        session: &Session,
        method: Method,
        path: &str,
        body: &[u8],
    ) -> Result<Kept<T>, LinkError> {
        let answer = match self.account_send(session, method, path, body, None) {
            Ok(answer) => answer,
            Err(LinkError::NotRunning) => return Err(LinkError::NotRunning),
            Err(_) => return Ok(Kept::Unknown),
        };
        if matches!(answer.status, 200 | 201) {
            return Ok(read::<Answer<T>>(&answer, "saved strategy")
                .map_or(Kept::Unknown, |a| Kept::Done(a.data)));
        }
        kept_refusal(&answer)
    }

    /// Saves a new strategy: `body` is [`crate::import_view::Reading::save_as`]'s.
    /// Saving never starts it.
    ///
    /// # Errors
    ///
    /// [`LinkError::NotRunning`] when nothing answered, so nothing was
    /// saved, and [`LinkError::SessionEnded`] when the engine no longer takes
    /// the session. A request that went out with no answer the desk can read
    /// is [`Kept::Unknown`], never an error.
    pub fn save_strategy(
        &self,
        session: &Session,
        body: &[u8],
    ) -> Result<Kept<StrategySaved>, LinkError> {
        self.strategy_change(session, Method::Post, route::STRATEGY_FILES, body)
    }

    /// Saves `strategy` as the version of strategy `id` after version
    /// `after`, once. Saving never starts it, and every older version is
    /// kept.
    ///
    /// # Errors
    ///
    /// As [`Self::save_strategy`].
    pub fn change_strategy(
        &self,
        session: &Session,
        id: i64,
        after: i64,
        strategy: &StrategyFile,
    ) -> Result<Kept<StrategyChange>, LinkError> {
        let path = route::strategy_file(id);
        let body = serde_json::json!({ "after": after, "strategy": strategy }).to_string();
        let answer = match self.account_send(session, Method::Put, &path, body.as_bytes(), None) {
            Ok(answer) => answer,
            Err(LinkError::NotRunning) => return Err(LinkError::NotRunning),
            Err(_) => return Ok(Kept::Unknown),
        };
        if answer.status == 200 {
            return Ok(read::<Answer<StrategySaved>>(&answer, "saved strategy")
                .map_or(Kept::Unknown, |a| Kept::Done(StrategyChange::Saved(a.data))));
        }
        if let Ok(newer) = serde_json::from_slice::<NewerVersion>(&answer.body)
            && answer.status == 409
            && newer.code == "strategy_changed"
        {
            return Ok(Kept::Done(StrategyChange::Newer(newer.latest)));
        }
        kept_refusal(&answer)
    }

    /// Asks `path` of the engine's backups, updates or reports: a read, or
    /// with `body` an act. An act can take minutes (a large backup, a
    /// download), so it is given them. None reaches an order.
    ///
    /// # Errors
    ///
    /// As every read's. When the answer to an act was lost, whether it was
    /// done is not known.
    pub fn local<T: DeserializeOwned>(
        &self,
        session: &Session,
        path: &str,
        body: Option<&[u8]>,
    ) -> Result<Local<T>, LinkError> {
        let answer = self.local_send(session, path, body)?;
        let refusal = serde_json::from_slice::<WordedRefusal>(&answer.body);
        // A wrong PIN is not the session's end.
        let wrong_pin = matches!(&refusal, Ok(r) if r.code.as_deref() == Some("pin_wrong"));
        match answer.status {
            200 => read::<Answer<T>>(&answer, path).map(|a| Local::Told(a.data)),
            401 if !wrong_pin => Err(LinkError::SessionEnded),
            status => match refusal {
                // The words of a path that is not there, from any engine.
                Ok(refusal)
                    if status != 404 || !refusal.message.eq_ignore_ascii_case("not found") =>
                {
                    Ok(Local::Refused {
                        code: refusal.code,
                        why: refusal.message,
                    })
                }
                _ if matches!(status, 404 | 405) => Ok(Local::NotThere),
                _ if matches!(status, 502 | 504) => Err(LinkError::NotRunning),
                _ => Err(unexpected(path, status)),
            },
        }
    }

    /// Sends [`Self::local`]'s request.
    fn local_send(
        &self,
        session: &Session,
        path: &str,
        body: Option<&[u8]>,
    ) -> Result<Response, LinkError> {
        let limits = if self.limits == Limits::DESK && body.is_some() {
            Limits::LONG
        } else {
            self.limits
        };
        http::send(
            self.address,
            &Request {
                method: body.map_or(Method::Get, |_| Method::Post),
                path,
                bearer: Some(session.bearer.as_str()),
                json: body,
                content_type: None,
                mode: None,
                once: None,
            },
            limits,
        )
        .map_err(link_failure)
    }

    /// Every signed-in account's Live orders that need the person: those with
    /// no clear answer, and the stops and targets not done yet. Each part is
    /// read on its own, so one that fails hides nothing of the rest.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn live_check(&self, session: &Session) -> Result<LiveCheck, LinkError> {
        let mut all = Vec::new();
        for (id, name) in self.trading_accounts(session)? {
            let ask = account_ask(&id);
            let mut missing = None;
            let UnclearOrders {
                unclear,
                loss_close,
            } = match self.live_ask::<UnclearOrders>(session, route::UNCLEAR_ORDERS, &ask)? {
                LiveTold::Told(read) => read,
                LiveTold::NotLive => return Ok(LiveCheck::NotLive),
                LiveTold::Refused(why) => {
                    missing = Some(why);
                    UnclearOrders::default()
                }
            };
            let brackets = match self.live_ask::<Brackets>(session, route::BRACKETS, &ask)? {
                LiveTold::Told(read) => read.brackets,
                LiveTold::NotLive => return Ok(LiveCheck::NotLive),
                LiveTold::Refused(why) => {
                    missing = missing.or(Some(why));
                    Vec::new()
                }
            };
            all.push(Checked {
                id,
                name,
                unclear,
                brackets,
                loss_close,
                missing,
            });
        }
        Ok(LiveCheck::Accounts(all))
    }

    /// The accounts signed in that take orders, with what the person calls
    /// each.
    fn trading_accounts(&self, session: &Session) -> Result<Vec<(AccountId, String)>, LinkError> {
        let accounts = self.broker_accounts(session)?;
        let Some(list) = accounts.read() else {
            return Ok(Vec::new());
        };
        let catalogue = self.broker_catalogue(session)?;
        let trading = list
            .accounts
            .iter()
            .filter(|a| a.has_session == Some(true) && a.read_only != Some(true));
        Ok(trading
            .map(|account| {
                let id = AccountId {
                    adapter: account.adapter_id.clone(),
                    account: account.account_id.clone(),
                };
                let broker = catalogue
                    .read()
                    .and_then(|c| c.brokers.iter().find(|b| b.adapter_id == id.adapter))
                    .map_or(id.adapter.as_str(), |b| b.display_name.as_str());
                let name = account
                    .label
                    .clone()
                    .filter(|label| !label.trim().is_empty() && *label != id.adapter)
                    .unwrap_or_else(|| format!("{broker} {}", masked_id(&id.account)));
                (id, name)
            })
            .collect())
    }

    /// What the broker keeps for days for every signed-in account, and which
    /// stop each open position has. The engine asks the broker each time.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn kept_exits(&self, session: &Session) -> Result<KeptCheck, LinkError> {
        let mut all = Vec::new();
        for (id, name) in self.trading_accounts(session)? {
            let ask = account_ask(&id);
            let read = match self.live_ask::<KeptExits>(session, route::KEPT_EXITS, &ask)? {
                LiveTold::Told(read) => Ok(read),
                LiveTold::NotLive => return Ok(KeptCheck::NotLive),
                LiveTold::Refused(why) => Err(why),
            };
            let loss_exit = self.loss_exit(session, &id)?;
            all.push(KeptAccount {
                id,
                name,
                read,
                loss_exit,
            });
        }
        Ok(KeptCheck::Accounts(all))
    }

    /// How the broker's own daily loss exit on `account` stands. A failure
    /// is said beside it: the stops matter more.
    fn loss_exit(&self, session: &Session, account: &AccountId) -> Result<Told, LinkError> {
        let ask = loss_exit::body(account, None);
        match self.account_send(session, Method::Post, route::LOSS_EXIT, &ask, None) {
            Ok(answer) => {
                loss_exit::read_answer(answer.status, &answer.body).ok_or(LinkError::SessionEnded)
            }
            Err(_) => Ok(Told::Refused(
                flinttrade_view::words::loss_exit::FAILED.to_owned(),
            )),
        }
    }

    /// Turns the broker's own daily loss exit on or off, once. `None` when
    /// the answer was lost.
    ///
    /// # Errors
    ///
    /// As [`Self::place_order`]'s: nothing was changed.
    pub fn turn_loss_exit(
        &self,
        session: &Session,
        turn: &Turn,
    ) -> Result<Option<Told>, LinkError> {
        let body = loss_exit::body(&turn.account, Some(turn.on));
        let Some(answer) = self.kept_send(session, route::LOSS_EXIT, &body)? else {
            return Ok(None);
        };
        loss_exit::read_answer(answer.status, &answer.body)
            .map(Some)
            .ok_or(LinkError::SessionEnded)
    }

    /// Asks the engine to leave a stop or target with the broker, once.
    ///
    /// # Errors
    ///
    /// As [`Self::place_order`]'s: nothing was sent.
    pub fn leave_exit(&self, session: &Session, leave: &Leave) -> Result<LeaveAnswer, LinkError> {
        let answer = self.kept_send(session, route::KEPT_EXIT, &leave.body())?;
        let Some(answer) = answer else {
            return Ok(LeaveAnswer::Unknown);
        };
        kept_stops::read_answer(leave, answer.status, &answer.body).ok_or(LinkError::SessionEnded)
    }

    /// Asks the engine to cancel a stop or target the broker keeps, once.
    ///
    /// # Errors
    ///
    /// As [`Self::place_order`]'s: nothing was cancelled.
    pub fn cancel_kept(
        &self,
        session: &Session,
        cancel: &CancelKept,
    ) -> Result<CancelAnswer, LinkError> {
        let answer = self.kept_send(session, route::KEPT_EXIT_CANCEL, &cancel.body())?;
        let Some(answer) = answer else {
            return Ok(CancelAnswer::Unknown);
        };
        cancel_order::read_answer(answer.status, &answer.body).ok_or(LinkError::SessionEnded)
    }

    /// Sends one write about what the broker keeps, marked Live. `None` when it went
    /// out and its answer was lost.
    fn kept_send(
        &self,
        session: &Session,
        path: &str,
        body: &[u8],
    ) -> Result<Option<Response>, LinkError> {
        let sent = http::send(
            self.address,
            &Request {
                method: Method::Post,
                path,
                bearer: Some(session.bearer.as_str()),
                json: Some(body),
                content_type: None,
                mode: Some(Mode::Live),
                once: None,
            },
            self.broker_limits(),
        );
        match sent {
            Ok(answer) => Ok(Some(answer)),
            Err(Failure::NotRunning) => Err(LinkError::NotRunning),
            Err(_) => Ok(None),
        }
    }

    /// Tells the engine what became of an order the broker gave no clear
    /// answer to, on the person's word. Sends nothing to the broker but a
    /// read. The answer is the engine's words, or why it changed nothing;
    /// `None` when its answer was lost.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn settle_order(
        &self,
        session: &Session,
        word: &Word,
    ) -> Result<Option<Result<String, String>>, LinkError> {
        match self.live_ask::<Settled>(session, route::SETTLE_ORDER, &word.body()) {
            Ok(LiveTold::Told(settled)) => Ok(Some(Ok(settled.message))),
            Ok(LiveTold::Refused(why)) => Ok(Some(Err(why))),
            Ok(LiveTold::NotLive) => Ok(Some(Err(
                flinttrade_view::words::live_orders::NOT_LIVE.to_owned()
            ))),
            Err(LinkError::Unreadable(_)) => Ok(None),
            Err(why) => Err(why),
        }
    }

    /// Asks `path` about a Live account's orders.
    fn live_ask<T: DeserializeOwned>(
        &self,
        session: &Session,
        path: &str,
        body: &[u8],
    ) -> Result<LiveTold<T>, LinkError> {
        let answer = self.account_send(session, Method::Post, path, body, None)?;
        let refusal = || serde_json::from_slice::<WordedRefusal>(&answer.body).ok();
        match answer.status {
            200 => read::<T>(&answer, path).map(LiveTold::Told),
            401 => Err(LinkError::SessionEnded),
            // No Live session, or an engine that keeps no such list.
            403..=405 => Ok(LiveTold::NotLive),
            409 if refusal().and_then(|r| r.code).as_deref() == Some("live_only") => {
                Ok(LiveTold::NotLive)
            }
            _ => Ok(LiveTold::Refused(refusal().map_or_else(
                || flinttrade_view::words::live_orders::NOT_READ.to_owned(),
                |r| r.message,
            ))),
        }
    }

    /// Asks `path` of the strategy tests: `body` is sent with a post.
    fn strategy_test_ask<T: DeserializeOwned>(
        &self,
        session: &Session,
        method: Method,
        path: &str,
        body: &[u8],
    ) -> Result<Tested<T>, LinkError> {
        let answer = if method == Method::Get {
            self.get(path, Some(session.bearer.as_str()))
                .map_err(link_failure)?
        } else {
            self.account_send(session, method, path, body, None)?
        };
        tested_of(&answer, "strategy test")
    }

    /// Today's morning brief, or `None` when none was kept.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn brief(&self, session: &Session) -> Result<Tested<Option<KeptBrief>>, LinkError> {
        let answer = self
            .get(route::BRIEF, Some(session.bearer.as_str()))
            .map_err(link_failure)?;
        tested_of(&answer, "brief")
    }

    /// Writes the brief's question for these NSE `shares`. The engine reads
    /// the day's files and news for it; no model is asked.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn brief_question(
        &self,
        session: &Session,
        shares: &[String],
    ) -> Result<Tested<BriefQuestion>, LinkError> {
        let body = serde_json::json!({ "shares": shares }).to_string();
        let limits = self.files_limits();
        let answer = self.send_within(
            session,
            Method::Post,
            route::BRIEF_QUESTION,
            body.as_bytes(),
            limits,
        )?;
        tested_of(&answer, "brief question")
    }

    /// Hands back what `model` answered to `question`, to be checked and
    /// kept. It reaches no order.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn brief_answer(
        &self,
        session: &Session,
        question: &str,
        model: &str,
        text: &str,
    ) -> Result<Tested<KeptBrief>, LinkError> {
        let body = serde_json::json!({ "question": question, "model": model, "text": text });
        let answer = self.send_within(
            session,
            Method::Post,
            route::BRIEF_ANSWER,
            body.to_string().as_bytes(),
            self.broker_limits(),
        )?;
        tested_of(&answer, "brief answer")
    }

    /// The strategies at work on the Practice account, and those that were.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn strategy_runs(&self, session: &Session) -> Result<Tested<StrategyRuns>, LinkError> {
        self.strategy_test_ask(session, Method::Get, route::STRATEGY_RUNS, b"")
    }

    /// One of them, with its orders.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn strategy_run(
        &self,
        session: &Session,
        id: u64,
    ) -> Result<Tested<StrategyRun>, LinkError> {
        self.strategy_test_ask(session, Method::Get, &route::strategy_run(id), b"")
    }

    /// Starts the saved strategy `body` names on the Practice account, once
    /// ([`crate::strategy_run::Asked::body`]). The engine has no way from
    /// there to a Live account.
    ///
    /// # Errors
    ///
    /// [`LinkError::NotRunning`] when nothing answered, so nothing was
    /// started. After any other, it may be at work: only the list says so.
    pub fn start_strategy_run(
        &self,
        session: &Session,
        body: &[u8],
    ) -> Result<Tested<StrategyRun>, LinkError> {
        self.strategy_run_press(session, route::STRATEGY_RUNS, body)
    }

    /// Stops one at work. With `close`, what it holds is closed first.
    ///
    /// # Errors
    ///
    /// As [`Self::start_strategy_run`].
    pub fn stop_strategy_run(
        &self,
        session: &Session,
        id: u64,
        close: bool,
    ) -> Result<Tested<StrategyRun>, LinkError> {
        let body = serde_json::json!({ "close": close }).to_string();
        self.strategy_run_press(session, &route::strategy_run_stop(id), body.as_bytes())
    }

    /// Asks a strategy at work for `path`, marked Practice, once. A stop
    /// waits for the order on its way.
    fn strategy_run_press(
        &self,
        session: &Session,
        path: &str,
        body: &[u8],
    ) -> Result<Tested<StrategyRun>, LinkError> {
        let answer = http::send(
            self.address,
            &Request {
                method: Method::Post,
                path,
                bearer: Some(session.bearer.as_str()),
                json: Some(body),
                content_type: None,
                mode: Some(Mode::Practice),
                once: None,
            },
            self.broker_limits(),
        )
        .map_err(link_failure)?;
        tested_of(&answer, "strategy run")
    }

    /// Starts the test `body` describes
    /// ([`crate::strategy_test::Asked::body`]). It reaches no order.
    ///
    /// # Errors
    ///
    /// As every read's. When the answer was lost, a test may run; the next
    /// start is then refused as one is running.
    pub fn start_strategy_test(
        &self,
        session: &Session,
        body: &[u8],
    ) -> Result<Tested<StrategyTest>, LinkError> {
        self.strategy_test_ask(session, Method::Post, route::STRATEGY_TESTS, body)
    }

    /// Starts a test of an option strategy, or of the wheel, that `body`
    /// describes ([`crate::option_test::Asked::body`]). It reaches no order.
    ///
    /// # Errors
    ///
    /// As [`Self::start_strategy_test`].
    pub fn start_option_test(
        &self,
        session: &Session,
        kind: OptionTest,
        body: &[u8],
    ) -> Result<Tested<StrategyTest<OptionResult>>, LinkError> {
        let path = match kind {
            OptionTest::Legs => route::OPTION_TESTS,
            OptionTest::Wheel => route::WHEEL_TESTS,
        };
        self.strategy_test_ask(session, Method::Post, path, body)
    }

    /// The ready strategies, each with what came of its test.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn ready_strategies(
        &self,
        session: &Session,
    ) -> Result<Tested<ReadyStrategies>, LinkError> {
        self.strategy_test_ask(session, Method::Get, route::READY_STRATEGIES, b"")
    }

    /// What saved strategy `id` has done on the Practice account so far.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn strategy_record(
        &self,
        session: &Session,
        id: i64,
    ) -> Result<Tested<StrategyRecord>, LinkError> {
        self.strategy_test_ask(session, Method::Get, &route::strategy_record(id), b"")
    }

    /// Test `id`, with its result once it is done.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn strategy_test<R: DeserializeOwned>(
        &self,
        session: &Session,
        id: u64,
    ) -> Result<Tested<StrategyTest<R>>, LinkError> {
        self.strategy_test_ask(session, Method::Get, &route::strategy_test(id), b"")
    }

    /// Stops test `id`, of either kind. What it says of the test is left
    /// unread: the page that follows it hears of its end.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn stop_strategy_test(
        &self,
        session: &Session,
        id: u64,
    ) -> Result<Tested<StrategyTest<IgnoredAny>>, LinkError> {
        self.strategy_test_ask(session, Method::Delete, &route::strategy_test(id), b"{}")
    }

    /// The download that testing a script needs: where it is or, with
    /// `fetch`, the same after asking the engine to get it.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn script_download(
        &self,
        session: &Session,
        fetch: bool,
    ) -> Result<Tested<ScriptDownload>, LinkError> {
        let method = if fetch { Method::Post } else { Method::Get };
        self.strategy_test_ask(session, method, route::STRATEGY_TESTS_PYTHON, b"{}")
    }

    /// The overnight run: its settings, what it does and its newest report.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn overnight(&self, session: &Session) -> Result<Tested<Overnight>, LinkError> {
        self.strategy_test_ask(session, Method::Get, route::OVERNIGHT, b"")
    }

    /// Every overnight report kept, the newest first.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn overnight_reports(
        &self,
        session: &Session,
    ) -> Result<Tested<OvernightReports>, LinkError> {
        self.strategy_test_ask(session, Method::Get, route::OVERNIGHT_REPORTS, b"")
    }

    /// Replaces the overnight run's settings. It reaches no order, and
    /// changes no strategy.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn set_overnight(
        &self,
        session: &Session,
        settings: &OvernightSettings,
    ) -> Result<Tested<Overnight>, LinkError> {
        let body = serde_json::json!(settings).to_string();
        self.strategy_test_ask(session, Method::Put, route::OVERNIGHT, body.as_bytes())
    }

    /// Ends tonight's run, once the test under way is done.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn stop_overnight(&self, session: &Session) -> Result<Tested<Overnight>, LinkError> {
        self.strategy_test_ask(session, Method::Post, route::OVERNIGHT_STOP, b"{}")
    }

    /// Takes strategy `id` off the list. It can be brought back.
    ///
    /// # Errors
    ///
    /// As [`Self::save_strategy`].
    pub fn remove_strategy(&self, session: &Session, id: i64) -> Result<Kept<()>, LinkError> {
        let path = route::strategy_file(id);
        self.strategy_change::<IgnoredAny>(session, Method::Delete, &path, b"{}")
            .map(Kept::done)
    }

    /// Brings strategy `id` back to the list.
    ///
    /// # Errors
    ///
    /// As [`Self::save_strategy`].
    pub fn restore_strategy(&self, session: &Session, id: i64) -> Result<Kept<()>, LinkError> {
        let path = route::strategy_restore(id);
        self.strategy_change::<IgnoredAny>(session, Method::Post, &path, b"{}")
            .map(Kept::done)
    }

    /// Sends one Practice order to the engine's one place route. The only
    /// order this link sends. Like the agent's start and stop it carries
    /// `X-FlintTrade-Mode: practice`, so the engine refuses it unless the
    /// session's signed claim is Practice. A Live session is refused there
    /// before anything is placed.
    ///
    /// # Errors
    ///
    /// [`LinkError::NotRunning`] when nothing answered, so nothing was
    /// sent, and [`LinkError::SessionEnded`] when the engine no longer takes
    /// the session, so nothing was placed. A request that went out with no
    /// answer the desk can read is [`OrderAnswer::Unknown`], never an error.
    pub fn place_order(
        &self,
        session: &Session,
        ticket: &Ticket,
    ) -> Result<OrderAnswer, LinkError> {
        self.send_order(session, ticket.mode(), ticket.route(), &ticket.body())
    }

    /// Asks the engine to place a crypto future in Practice, once.
    ///
    /// # Errors
    ///
    /// As [`Self::place_order`]'s: nothing was sent.
    pub fn place_crypto(
        &self,
        session: &Session,
        order: &CryptoOrder,
    ) -> Result<OrderAnswer, LinkError> {
        self.send_order(
            session,
            Mode::Practice,
            practice_order::ROUTE,
            &order.body(),
        )
    }

    fn send_order(
        &self,
        session: &Session,
        mode: Mode,
        path: &str,
        body: &[u8],
    ) -> Result<OrderAnswer, LinkError> {
        let sent = http::send(
            self.address,
            &Request {
                method: Method::Post,
                path,
                bearer: Some(session.bearer.as_str()),
                json: Some(body),
                content_type: None,
                mode: Some(mode),
                once: None,
            },
            self.broker_limits(),
        );
        let answer = match sent {
            Ok(answer) => answer,
            Err(Failure::NotRunning) => return Err(LinkError::NotRunning),
            // It went out; whether the engine placed it is not known.
            Err(_) => return Ok(OrderAnswer::Unknown),
        };
        practice_order::read_answer(mode, answer.status, &answer.body)
            .ok_or(LinkError::SessionEnded)
    }

    /// Sends a share's order and its future's to the engine as one, marked
    /// Practice: it places both or neither.
    ///
    /// # Errors
    ///
    /// As [`Self::place_order`]'s: nothing was placed.
    pub fn place_pair(
        &self,
        session: &Session,
        tickets: &[Ticket; 2],
    ) -> Result<[OrderAnswer; 2], LinkError> {
        self.place_both(
            session,
            route::ORDER_PAIR,
            &practice_order::pair_body(tickets),
        )
    }

    /// Asks the engine to move a Practice position to a later expiry: it
    /// closes the one and opens the other, or does neither.
    ///
    /// # Errors
    ///
    /// As [`Self::place_order`]'s: nothing was placed.
    pub fn roll(&self, session: &Session, roll: &Roll) -> Result<[OrderAnswer; 2], LinkError> {
        self.place_both(session, route::ORDER_ROLL, &roll.body())
    }

    /// Sends `body`, two Practice orders that go as one, to `path`.
    fn place_both(
        &self,
        session: &Session,
        path: &str,
        body: &[u8],
    ) -> Result<[OrderAnswer; 2], LinkError> {
        let sent = http::send(
            self.address,
            &Request {
                method: Method::Post,
                path,
                bearer: Some(session.bearer.as_str()),
                json: Some(body),
                content_type: None,
                mode: Some(Mode::Practice),
                once: None,
            },
            self.broker_limits(),
        );
        let answer = match sent {
            Ok(answer) => answer,
            Err(Failure::NotRunning) => return Err(LinkError::NotRunning),
            // It went out; whether the engine placed them is not known.
            Err(_) => return Ok([OrderAnswer::Unknown, OrderAnswer::Unknown]),
        };
        practice_order::read_pair(answer.status, &answer.body).ok_or(LinkError::SessionEnded)
    }

    /// Asks the engine to cancel one order, once.
    ///
    /// # Errors
    ///
    /// As [`Self::place_order`]'s: nothing was cancelled.
    pub fn cancel_order(
        &self,
        session: &Session,
        cancel: &Cancel,
    ) -> Result<CancelAnswer, LinkError> {
        let body = cancel.body();
        let sent = http::send(
            self.address,
            &Request {
                method: Method::Post,
                path: route::ORDER_CANCEL,
                bearer: Some(session.bearer.as_str()),
                json: Some(&body),
                content_type: None,
                mode: Some(cancel.mode()),
                once: None,
            },
            self.broker_limits(),
        );
        let answer = match sent {
            Ok(answer) => answer,
            Err(Failure::NotRunning) => return Err(LinkError::NotRunning),
            // It went out; whether the order is cancelled is not known.
            Err(_) => return Ok(CancelAnswer::Unknown),
        };
        cancel_order::read_answer(answer.status, &answer.body).ok_or(LinkError::SessionEnded)
    }

    /// The brokers FlintTrade knows.
    pub fn broker_catalogue(&self, session: &Session) -> Result<Part<BrokerCatalogue>, LinkError> {
        self.part(route::BROKER_CATALOGUE, "broker catalogue", session)
    }

    /// The accounts in the credential vault.
    pub fn broker_accounts(&self, session: &Session) -> Result<Part<VaultAccounts>, LinkError> {
        self.part(route::BROKER_ACCOUNTS, "broker accounts", session)
    }

    /// `underlying`'s instruments for live prices (the index, its nearest
    /// future, its nearest option expiry's contracts, or those of the
    /// `expiry` named) by FlintTrade's ids,
    /// through one broker account. The engine asks the broker, so this
    /// waits longer than other reads.
    pub fn price_instruments(
        &self,
        session: &Session,
        adapter: &str,
        account: &str,
        underlying: &str,
        expiry: Option<time::Date>,
    ) -> Result<BrokerRead<PriceInstruments>, LinkError> {
        let path = expiry.map_or_else(
            || route::price_instruments(adapter, account, underlying),
            |day| route::price_instruments_on(adapter, account, underlying, day),
        );
        let answer = self.broker_get(&path, session)?;
        broker_read_of(&answer, "price instruments")
    }

    /// The listed shares named, each `EXCHANGE:SYMBOL`, by FlintTrade's ids.
    pub fn price_shares(
        &self,
        session: &Session,
        shares: &[String],
    ) -> Result<BrokerRead<PriceShares>, LinkError> {
        let answer = self.broker_get(&route::price_shares(shares), session)?;
        broker_read_of(&answer, "price shares")
    }

    /// `instrument`'s past candles (FlintTrade's id), `interval` long (`1m`
    /// or `1d`), both days included.
    pub fn price_history(
        &self,
        session: &Session,
        instrument: &str,
        interval: &str,
        from: time::Date,
        to: time::Date,
    ) -> Result<PastRead, LinkError> {
        let path = route::price_history(instrument, interval, from, to);
        let answer = self.broker_get(&path, session)?;
        match answer.status {
            200 => read::<Answer<PriceHistory>>(&answer, "price history")
                .map(|a| PastRead::Read(a.data)),
            401 => Err(LinkError::SessionEnded),
            429 | 500 | 502 | 503 | 504 => Ok(PastRead::Later),
            400 | 403 | 404 | 405 | 409 => Ok(PastRead::Never),
            status => Err(unexpected("price history", status)),
        }
    }

    /// A coin's or an expired contract's past candles, `interval` long
    /// (`1m` or `1d`), both days included.
    pub fn past_candles(
        &self,
        session: &Session,
        of: &Past,
        interval: &str,
        from: Date,
        to: Date,
    ) -> Result<BrokerTold<PriceHistory>, LinkError> {
        let path = match of {
            Past::Coin(_) => route::price_history(&of.id(), interval, from, to),
            Past::Expired(name) => route::expired_history(name, interval, from, to),
        };
        told_of(&self.files_get(&path, session)?, "past candles")
    }

    /// The days the contracts on `underlying` (`NFO:NIFTY`) expired on.
    pub fn expired_days(
        &self,
        session: &Session,
        underlying: &str,
    ) -> Result<BrokerTold<ExpiredDays>, LinkError> {
        let path = route::price_expired(underlying, None);
        told_of(&self.files_get(&path, session)?, "expired days")
    }

    /// The contracts on `underlying` that expired on `expiry`.
    pub fn expired_contracts(
        &self,
        session: &Session,
        underlying: &str,
        expiry: Date,
    ) -> Result<BrokerTold<ExpiredContracts>, LinkError> {
        let path = route::price_expired(underlying, Some(expiry));
        told_of(&self.files_get(&path, session)?, "expired contracts")
    }

    /// What the broker of one account says it charged, both days included.
    pub fn broker_charges(
        &self,
        session: &Session,
        (adapter, account): (&str, &str),
        (start, end): (Date, Date),
    ) -> Result<BrokerTold<BrokerCharges>, LinkError> {
        let path = route::journal_charges(adapter, account, start, end);
        told_of(&self.files_get(&path, session)?, "broker charges")
    }

    /// The results of the company of `share` (`NSE:RELIANCE`), a period
    /// `every` quarter or year.
    pub fn price_results(
        &self,
        session: &Session,
        share: &str,
        every: Every,
    ) -> Result<CompanyRead<CompanyResults>, LinkError> {
        let answer = self.broker_get(&route::price_results(share, every), session)?;
        company_read_of(&answer, "price results")
    }

    /// Who owns the company of `share` (`NSE:RELIANCE`), by quarter.
    pub fn price_holders(
        &self,
        session: &Session,
        share: &str,
    ) -> Result<CompanyRead<Owners>, LinkError> {
        let answer = self.broker_get(&route::price_holders(share), session)?;
        company_read_of(&answer, "owners")
    }

    /// How the whole market stands. The first ask of a day can take some
    /// seconds.
    pub fn price_market(&self, session: &Session) -> Result<CompanyRead<MarketNow>, LinkError> {
        let answer = self.files_get(route::PRICE_MARKET, session)?;
        company_read_of(&answer, "market")
    }

    /// What the funds did, and who holds the open futures and options.
    pub fn price_funds(&self, session: &Session) -> Result<CompanyRead<Funds>, LinkError> {
        let answer = self.files_get(route::PRICE_FUNDS, session)?;
        company_read_of(&answer, "funds")
    }

    /// News of NSE's `symbols`, at most [`route::NEWS_SHARES`].
    pub fn price_news(
        &self,
        session: &Session,
        symbols: &[String],
    ) -> Result<CompanyRead<News>, LinkError> {
        let answer = self.broker_get(&route::price_news(symbols), session)?;
        company_read_of(&answer, "news")
    }

    /// What NSE told of the company of its `symbol`, both days included. A
    /// first ask can take most of a minute.
    pub fn price_events(
        &self,
        session: &Session,
        symbol: &str,
        from: Date,
        to: Date,
    ) -> Result<CompanyRead<CompanyEvents>, LinkError> {
        let answer = self.files_get(&route::price_events(symbol, from, to), session)?;
        company_read_of(&answer, "price events")
    }

    /// What is coming for every company, both days included. As slow as
    /// [`Self::price_events`].
    pub fn price_calendar(
        &self,
        session: &Session,
        from: Date,
        to: Date,
    ) -> Result<CompanyRead<Calendar>, LinkError> {
        let answer = self.files_get(&route::price_calendar(from, to), session)?;
        company_read_of(&answer, "calendar")
    }

    /// How large each company on NSE is and its sector.
    pub fn price_companies(&self, session: &Session) -> Result<CompanyRead<Companies>, LinkError> {
        let answer = self.files_get(route::PRICE_COMPANIES, session)?;
        company_read_of(&answer, "companies")
    }

    /// The contracts MCX lists that FlintTrade knows the size of.
    pub fn price_commodities(
        &self,
        session: &Session,
    ) -> Result<CompanyRead<PriceCommodities>, LinkError> {
        let answer = self.files_get(route::PRICE_COMMODITIES, session)?;
        company_read_of(&answer, "commodities")
    }

    /// NSE's currency futures.
    pub fn price_currencies(
        &self,
        session: &Session,
    ) -> Result<CompanyRead<PriceCommodities>, LinkError> {
        let answer = self.files_get(route::PRICE_CURRENCIES, session)?;
        company_read_of(&answer, "currencies")
    }

    /// Delta Exchange's perpetual futures, with the funding of `on`.
    pub fn price_crypto(
        &self,
        session: &Session,
        on: Option<&str>,
    ) -> Result<CompanyRead<CryptoTable>, LinkError> {
        let answer = self.files_get(&route::price_crypto(on), session)?;
        company_read_of(&answer, "crypto")
    }

    /// The options on `coin` that expire on `expiry`; the first coin's
    /// nearest where they are not named.
    pub fn price_crypto_options(
        &self,
        session: &Session,
        coin: Option<&str>,
        expiry: Option<time::Date>,
    ) -> Result<CompanyRead<OptionTable>, LinkError> {
        let answer = self.files_get(&route::price_crypto_options(coin, expiry), session)?;
        company_read_of(&answer, "crypto")
    }

    /// The price alerts, the newest first.
    ///
    /// # Errors
    ///
    /// [`LinkError`] when the session ended or the engine did not answer.
    pub fn price_alerts(
        &self,
        session: &Session,
    ) -> Result<CompanyRead<PriceAlertList>, LinkError> {
        let answer = self.files_get(route::PRICE_ALERTS, session)?;
        company_read_of(&answer, "price alerts")
    }

    /// Sets or removes a price alert, once; answers with the list then.
    ///
    /// # Errors
    ///
    /// [`LinkError`] when the session ended or nothing answered. The change
    /// may have been made: only the list says so.
    pub fn change_price_alert(
        &self,
        session: &Session,
        change: &AlertChange,
    ) -> Result<Kept<PriceAlertList>, LinkError> {
        let path = match change {
            AlertChange::Add { .. } => route::PRICE_ALERTS,
            AlertChange::Remove(_) => route::PRICE_ALERT_REMOVE,
        };
        let body = change.body().to_string();
        let limits = self.files_limits();
        let answer = self.send_within(session, Method::Post, path, body.as_bytes(), limits)?;
        if answer.status == 200 {
            return read::<Answer<PriceAlertList>>(&answer, "price alerts")
                .map(|answer| Kept::Done(answer.data));
        }
        kept_refusal(&answer)
    }

    /// What was bought and sold at each price of `instrument` today: one
    /// `part` of it, by price in stretches of `every` minutes.
    pub fn price_flow(
        &self,
        session: &Session,
        instrument: &str,
        part: flow::Part,
        every: u8,
    ) -> Result<CompanyRead<FlowRead>, LinkError> {
        let answer = self.files_get(&route::price_flow(instrument, part, every), session)?;
        company_read_of(&answer, "order flow")
    }

    /// What each share's future stands above it, at what `account` pays, for
    /// the futures that expire on `expiry` or the nearest ones.
    pub fn price_arbitrage(
        &self,
        session: &Session,
        account: &str,
        expiry: Option<Date>,
    ) -> Result<CompanyRead<ArbitrageTable>, LinkError> {
        let answer = self.files_get(&route::price_arbitrage(account, expiry), session)?;
        company_read_of(&answer, "arbitrage")
    }

    /// The IPOs at `stage`.
    pub fn price_ipos(
        &self,
        session: &Session,
        stage: Stage,
    ) -> Result<CompanyRead<IpoList>, LinkError> {
        let answer = self.files_get(&route::price_ipos(stage), session)?;
        company_read_of(&answer, "IPOs")
    }

    /// One IPO with its dates.
    pub fn price_ipo(&self, session: &Session, id: &str) -> Result<CompanyRead<Ipo>, LinkError> {
        let answer = self.files_get(&route::price_ipo(id), session)?;
        company_read_of(&answer, "IPO")
    }

    /// How much of NSE's `symbol`'s trading was delivered, both days
    /// included. As slow as [`Self::price_events`].
    pub fn price_delivery(
        &self,
        session: &Session,
        symbol: &str,
        from: Date,
        to: Date,
    ) -> Result<CompanyRead<DeliveryDays>, LinkError> {
        let answer = self.files_get(&route::price_delivery(symbol, from, to), session)?;
        company_read_of(&answer, "price delivery")
    }

    /// NSE's shares as `ask` ranks them. The first ask of a day can take
    /// some seconds.
    pub fn price_scan(&self, session: &Session, ask: &ScanAsk) -> Result<ScanRead, LinkError> {
        let answer = self.files_get(&route::price_scan(ask), session)?;
        match answer.status {
            200 => read::<Answer<ScanList>>(&answer, "scan").map(|a| ScanRead::Read(a.data)),
            401 => Err(LinkError::SessionEnded),
            409 => Ok(ScanRead::SignIn),
            503 if serde_json::from_slice::<AccountRefusal>(&answer.body)
                .ok()
                .and_then(|refusal| refusal.error)
                .is_some_and(|code| code == "scan_preparing") =>
            {
                Ok(ScanRead::Preparing)
            }
            429 | 500 | 502 | 503 | 504 => Ok(ScanRead::Later),
            400 | 403 | 404 | 405 => Ok(ScanRead::Never),
            status => Err(unexpected("scan", status)),
        }
    }

    /// The listed shares whose code or company `text` finds, best first.
    pub fn find_shares(
        &self,
        session: &Session,
        text: &str,
    ) -> Result<BrokerRead<PriceShares>, LinkError> {
        let answer = self.broker_get(&route::find_shares(text), session)?;
        broker_read_of(&answer, "price shares")
    }

    /// Opens the engine's live price stream for `instruments` (FlintTrade's
    /// ids) through one broker account: each at the last price, those of
    /// `greeks` with their Greeks and those of `depth` with five levels
    /// (both naming instruments of `instruments`). The engine runs the
    /// broker's feed itself; the desk reads only the common price model.
    pub fn price_stream(
        &self,
        session: &Session,
        adapter: &str,
        account: &str,
        instruments: &[&str],
        greeks: &[&str],
        depth: &[&str],
    ) -> Result<BrokerRead<EventStream>, LinkError> {
        let path = route::price_stream_detailed(adapter, account, instruments, greeks, depth);
        let limits = if self.limits == Limits::DESK {
            StreamLimits::DESK
        } else {
            StreamLimits {
                open: self.limits,
                idle: self.limits.total,
            }
        };
        match stream::open(self.address, &path, session.bearer.as_str(), limits)
            .map_err(link_failure)?
        {
            Opened::Stream(events) => Ok(BrokerRead::Read(events)),
            Opened::Refused(answer) => match answer.status {
                400 | 409 | 503 => Ok(BrokerRead::Unavailable),
                401 => Err(LinkError::SessionEnded),
                403 => Ok(BrokerRead::NotAllowed),
                502 | 504 => Err(LinkError::NotRunning),
                status => Err(unexpected("price stream", status)),
            },
        }
    }

    /// A GET the engine passes on to a broker, with [`Limits::BROKER`] unless
    /// the client was made with other limits for a test.
    fn broker_get(&self, path: &str, session: &Session) -> Result<Response, LinkError> {
        self.get_within(path, session, self.broker_limits())
    }

    /// A read the engine may first have to download files for.
    fn files_get(&self, path: &str, session: &Session) -> Result<Response, LinkError> {
        self.get_within(path, session, self.files_limits())
    }

    /// [`Limits::FILES`] unless the client was made with other limits for a
    /// test.
    fn files_limits(&self) -> Limits {
        if self.limits == Limits::DESK {
            Limits::FILES
        } else {
            self.limits
        }
    }

    /// Sends `body` with `method`, within `limits`.
    fn send_within(
        &self,
        session: &Session,
        method: Method,
        path: &str,
        body: &[u8],
        limits: Limits,
    ) -> Result<Response, LinkError> {
        http::send(
            self.address,
            &Request {
                method,
                path,
                bearer: Some(session.bearer.as_str()),
                json: Some(body),
                content_type: None,
                mode: None,
                once: None,
            },
            limits,
        )
        .map_err(link_failure)
    }

    fn get_within(
        &self,
        path: &str,
        session: &Session,
        limits: Limits,
    ) -> Result<Response, LinkError> {
        http::send(
            self.address,
            &Request {
                method: Method::Get,
                path,
                bearer: Some(session.bearer.as_str()),
                json: None,
                content_type: None,
                mode: None,
                once: None,
            },
            limits,
        )
        .map_err(link_failure)
    }

    /// [`Limits::BROKER`], for what the engine answers only after others
    /// have: a broker, the decision model or the price stream.
    pub(super) fn broker_limits(&self) -> Limits {
        if self.limits == Limits::DESK {
            Limits::BROKER
        } else {
            self.limits
        }
    }

    /// Each account's sign-in state.
    pub fn account_status(&self, session: &Session) -> Result<Part<AccountStatusPage>, LinkError> {
        self.part(route::ACCOUNT_STATUS, "account status", session)
    }

    /// The API rate limits in force. This route answers a bare document,
    /// not the usual `data` envelope.
    pub fn rate_limits(&self, session: &Session) -> Result<Part<RateLimits>, LinkError> {
        let answer = self
            .get(route::RATE_LIMITS, Some(session.bearer.as_str()))
            .map_err(link_failure)?;
        match answer.status {
            200 if succeeded(&answer) => read(&answer, "rate limits").map(Part::Read),
            200 | 503 => Ok(Part::NotOpen),
            401 => Err(LinkError::SessionEnded),
            403 => Ok(Part::NotAllowed),
            502 | 504 => Err(LinkError::NotRunning),
            status => Err(unexpected("rate limits", status)),
        }
    }

    /// Everything the Brokers section shows: four reads, nothing written.
    /// Stops at the first failure that ends the link.
    pub fn brokers(
        &self,
        session: &Session,
        now: IstDateTime,
    ) -> Result<BrokerSnapshot, LinkError> {
        Ok(BrokerSnapshot {
            catalogue: self.broker_catalogue(session)?,
            accounts: self.broker_accounts(session)?,
            status: self.account_status(session)?,
            limits: self.rate_limits(session)?,
            read_at: now,
        })
    }

    /// What one broker account holds, one read of `what` (`funds`,
    /// `holdings`, `positions`). The engine asks the broker.
    fn held<T: DeserializeOwned>(
        &self,
        session: &Session,
        id: &AccountId,
        what: &'static str,
    ) -> Result<Held<T>, LinkError> {
        let path = route::account_reading(&id.adapter, &id.account, what);
        held_of(&self.broker_get(&path, session)?, what)
    }

    /// What the broker would block for `orders` placed together. It places
    /// nothing; the engine asks the broker.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn basket_margin(
        &self,
        session: &Session,
        id: &AccountId,
        orders: &[serde_json::Value],
    ) -> Result<Held<BasketMargin>, LinkError> {
        let what = route::BASKET_MARGIN;
        let path = route::account_reading(&id.adapter, &id.account, what);
        let body = serde_json::json!({"orders": orders}).to_string();
        held_of(
            &self.local_send(session, &path, Some(body.as_bytes()))?,
            what,
        )
    }

    /// Which shares of the account may be sold, and what it holds. The
    /// engine asks the broker.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn selling(&self, session: &Session, id: &AccountId) -> Result<Selling, LinkError> {
        Ok(Selling {
            approval: self.held(session, id, route::SELL_APPROVAL)?,
            holdings: self.held(session, id, "holdings")?,
        })
    }

    /// Has the depository send the person their TPIN, which goes to them
    /// alone.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn send_pin(&self, session: &Session, id: &AccountId) -> Result<Held<()>, LinkError> {
        let what = route::SELL_APPROVAL_PIN;
        let path = route::account_reading(&id.adapter, &id.account, what);
        let answer = self.local_send(session, &path, Some(b"{}"))?;
        held_of::<IgnoredAny>(&answer, what).map(|sent| sent.map(|_| ()))
    }

    /// The address of the page to approve selling `shares` on, to open in
    /// the person's browser; `None` when it is not one to open. Nothing is
    /// sold by it.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn approval_page(
        &self,
        session: &Session,
        id: &AccountId,
        shares: &[ToApprove],
    ) -> Result<Held<Option<String>>, LinkError> {
        let what = route::SELL_APPROVAL_PAGE;
        let path = route::account_reading(&id.adapter, &id.account, what);
        let body = serde_json::json!({"shares": shares}).to_string();
        let answer = self.local_send(session, &path, Some(body.as_bytes()))?;
        let page = held_of::<ApprovalPage>(&answer, what)?;
        Ok(page.map(|page| page_address(&page.url, &self.address.url())))
    }

    /// What changed on each account while the engine was not looking; `None`
    /// from an engine that does not say.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn account_changes(&self, session: &Session) -> Result<Option<AccountChanges>, LinkError> {
        let what = route::ACCOUNT_CHANGES;
        let answer = held_of::<AccountChanges>(&self.broker_get(what, session)?, what)?;
        Ok(answer.read().cloned())
    }

    /// The positions and today's orders of the account `id`. Two reads,
    /// nothing written; the engine asks the broker.
    pub fn live_book(
        &self,
        session: &Session,
        id: &AccountId,
        now: IstDateTime,
    ) -> Result<LiveBook, LinkError> {
        Ok(LiveBook {
            id: id.clone(),
            positions: self.held(session, id, "positions")?,
            orders: self.held(session, id, "orders")?,
            read_at: now,
        })
    }

    /// Asks for the broker's own sign-in page for the account in `ask`. What
    /// was typed goes to the engine on this computer in a buffer wiped when
    /// dropped; with nothing typed the engine uses the keys it keeps.
    pub fn broker_page(
        &self,
        session: &Session,
        ask: &SignInAsk<'_>,
    ) -> Result<AccountChange<String>, LinkError> {
        let mut body = ask.start(true);
        for (name, value) in ask.given {
            body.push(b',');
            http::json_string(&mut body, name.as_bytes());
            body.push(b':');
            http::json_string(&mut body, value);
        }
        body.push(b'}');
        let answer = self.account_send(session, Method::Post, route::BROKER_PAGE, &body, None)?;
        if answer.status != 200 {
            return refusal_of(&answer, "broker page");
        }
        let page: Answer<BrokerPage> = read(&answer, "broker page")?;
        Ok(AccountChange::Done(page.data.auth_url))
    }

    /// Signs the account in `ask` in at once, with what was typed or, for an
    /// account the engine has, with the keys it keeps. `once` is the change's
    /// own number ([`new_change`]): sent again, the engine answers with what
    /// came of it and does nothing twice.
    pub fn sign_in_account(
        &self,
        session: &Session,
        ask: &SignInAsk<'_>,
        once: &str,
    ) -> Result<AccountChange<()>, LinkError> {
        let mut body = ask.start(ask.fresh);
        if !ask.given.is_empty() {
            if ask.fresh {
                body.push(b',');
            }
            body.extend_from_slice(b"\"credentials\":{");
            for (i, (name, value)) in ask.given.iter().enumerate() {
                if i > 0 {
                    body.push(b',');
                }
                http::json_string(&mut body, name.as_bytes());
                body.push(b':');
                http::json_string(&mut body, value);
            }
            body.push(b'}');
        }
        body.push(b'}');
        let path = if ask.fresh {
            route::BROKER_ACCOUNTS.to_owned()
        } else {
            route::account_reading(&ask.id.adapter, &ask.id.account, "login")
        };
        let answer = self.account_send(session, Method::Post, &path, &body, Some(once))?;
        changed_of(&answer, |changed| {
            changed.runtime_status == "session_present"
        })
    }

    /// Removes the account from FlintTrade: its keys and its session.
    /// Nothing changes at the broker.
    pub fn remove_account(
        &self,
        session: &Session,
        id: &AccountId,
        once: &str,
    ) -> Result<AccountChange<()>, LinkError> {
        let path = route::broker_account(&id.adapter, &id.account);
        let answer = self.account_send(session, Method::Delete, &path, b"{}", Some(once))?;
        changed_of(&answer, |changed| changed.receipt.state == "committed")
    }

    fn account_send(
        &self,
        session: &Session,
        method: Method,
        path: &str,
        body: &[u8],
        once: Option<&str>,
    ) -> Result<Response, LinkError> {
        http::send(
            self.address,
            &Request {
                method,
                path,
                bearer: Some(session.bearer.as_str()),
                json: Some(body),
                content_type: None,
                mode: None,
                once,
            },
            self.broker_limits(),
        )
        .map_err(link_failure)
    }

    /// The accounts, then what the one shown holds ([`account_shown`]) when
    /// it is signed in. Nothing is written.
    pub fn portfolio(
        &self,
        session: &Session,
        picked: Option<&AccountId>,
        now: IstDateTime,
    ) -> Result<PortfolioSnapshot, LinkError> {
        self.portfolio_of(session, picked, now, false)
    }

    /// [`Self::portfolio`] with what the broker has lent on shares, for the
    /// Portfolio widget. The engine asks the broker once for each such
    /// share, so nothing else reads it.
    pub fn portfolio_and_loans(
        &self,
        session: &Session,
        picked: Option<&AccountId>,
        now: IstDateTime,
    ) -> Result<PortfolioSnapshot, LinkError> {
        self.portfolio_of(session, picked, now, true)
    }

    /// The shares the broker of `id` lends money to buy. The engine holds
    /// the list, so it asks nobody.
    pub fn funded_shares(
        &self,
        session: &Session,
        id: &AccountId,
    ) -> Result<Held<FundedShares>, LinkError> {
        self.held(session, id, route::FUNDED_SHARES)
    }

    fn portfolio_of(
        &self,
        session: &Session,
        picked: Option<&AccountId>,
        now: IstDateTime,
        loans: bool,
    ) -> Result<PortfolioSnapshot, LinkError> {
        let catalogue = self.broker_catalogue(session)?;
        let accounts = self.broker_accounts(session)?;
        let shown = accounts
            .read()
            .and_then(|list| account_shown(list, picked))
            .filter(|a| a.has_session == Some(true))
            .map(|a| AccountId {
                adapter: a.adapter_id.clone(),
                account: a.account_id.clone(),
            });
        let held = match shown {
            Some(id) => {
                let funds = self.held(session, &id, "funds")?;
                let holdings = self.held(session, &id, "holdings")?;
                let positions: Held<AccountList<AccountPosition>> =
                    self.held(session, &id, "positions")?;
                let funded = loans
                    && positions
                        .read()
                        .is_some_and(|list| list.rows.iter().any(AccountPosition::is_funded));
                let loans = if funded {
                    Some(self.held(session, &id, route::MTF_LOANS)?)
                } else {
                    None
                };
                Some(AccountHeld {
                    id,
                    funds,
                    holdings,
                    positions,
                    loans,
                })
            }
            None => None,
        };
        Ok(PortfolioSnapshot {
            catalogue,
            accounts,
            held,
            read_at: now,
        })
    }

    /// Tick capture's state, counts and symbols.
    pub fn tick_status(&self, session: &Session) -> Result<Part<TickStatus>, LinkError> {
        self.part(route::TICK_STATUS, "tick status", session)
    }

    /// The local price store, by bar length. The route answers 500 when the
    /// store cannot be read; that reads as [`Part::NotOpen`], as a 503 does.
    pub fn store_summary(&self, session: &Session) -> Result<Part<StoreSummary>, LinkError> {
        let answer = self
            .get(route::STORE_SUMMARY, Some(session.bearer.as_str()))
            .map_err(link_failure)?;
        if answer.status == 500 {
            return Ok(Part::NotOpen);
        }
        part_of(&answer, "price store")
    }

    /// The recorded datasets and the native feeds.
    pub fn datasets(&self, session: &Session) -> Result<Part<DatasetCatalogue>, LinkError> {
        self.part(route::DATASETS, "datasets", session)
    }

    /// The price recorder. `None` when this engine has none.
    pub fn recorder(&self, session: &Session) -> Result<Option<Part<Recorder>>, LinkError> {
        let answer = self
            .get(route::RECORDER, Some(session.bearer.as_str()))
            .map_err(link_failure)?;
        if matches!(answer.status, 404 | 405) {
            return Ok(None);
        }
        part_of(&answer, "price recorder").map(Some)
    }

    /// Turns the price recorder on or off, or gives it `limit` bytes; the
    /// one not given stays. A limit under what is kept deletes the oldest
    /// days.
    pub fn set_recorder(
        &self,
        session: &Session,
        enabled: Option<bool>,
        limit: Option<u64>,
    ) -> Result<Part<Recorder>, LinkError> {
        let mut body = serde_json::Map::new();
        if let Some(enabled) = enabled {
            body.insert("enabled".to_owned(), enabled.into());
        }
        if let Some(limit) = limit {
            body.insert("limit_bytes".to_owned(), limit.into());
        }
        let body = serde_json::Value::Object(body).to_string();
        let answer = http::send(
            self.address,
            &Request {
                method: Method::Put,
                path: route::RECORDER,
                bearer: Some(session.bearer.as_str()),
                json: Some(body.as_bytes()),
                content_type: None,
                mode: None,
                once: None,
            },
            self.limits,
        )
        .map_err(link_failure)?;
        part_of(&answer, "price recorder")
    }

    /// Everything the Data section shows: five reads, nothing written.
    /// Stops at the first failure that ends the link.
    pub fn data(&self, session: &Session, now: IstDateTime) -> Result<DataSnapshot, LinkError> {
        Ok(DataSnapshot {
            health: self.health(session)?,
            ticks: self.tick_status(session)?,
            recorder: self.recorder(session)?,
            store: self.store_summary(session)?,
            datasets: self.datasets(session)?,
            read_at: now,
        })
    }

    /// The strategies the operator uploaded, with their processes.
    pub fn strategies(&self, session: &Session) -> Result<Part<StrategyList>, LinkError> {
        self.part(route::STRATEGIES, "strategies", session)
    }

    /// The last lines of one uploaded strategy's log; `None` when the
    /// engine no longer holds the strategy (404).
    pub fn strategy_log(
        &self,
        session: &Session,
        strategy_id: &str,
    ) -> Result<Option<Part<StrategyLog>>, LinkError> {
        let answer = self
            .get(
                &route::strategy_log(strategy_id),
                Some(session.bearer.as_str()),
            )
            .map_err(link_failure)?;
        if answer.status == 404 {
            return Ok(None);
        }
        part_of(&answer, "strategy log").map(Some)
    }

    /// Which parts this install does not have. One that does not answer, or
    /// answers anything else, counts as there.
    pub fn missing(&self, session: &Session) -> Missing {
        let absent = |path: &str| {
            self.get(path, Some(session.bearer.as_str()))
                .is_ok_and(|answer| not_in_this_version(&answer))
        };
        Missing {
            automation: absent(route::SCHEDULED_JOBS),
            evaluation: absent(&route::page(route::ADOPTIONS, 1, 0)),
            agent: absent(route::AGENT_STATUS),
        }
    }

    /// The strategies running inside the engine.
    pub fn strategy_runners(&self, session: &Session) -> Result<Part<RunnerList>, LinkError> {
        self.part(route::STRATEGY_RUNNERS, "strategy runners", session)
    }

    /// The scheduled jobs.
    pub fn scheduled_jobs(&self, session: &Session) -> Result<Part<JobList>, LinkError> {
        self.part(route::SCHEDULED_JOBS, "scheduled jobs", session)
    }

    /// The scan alerts.
    pub fn scan_alerts(&self, session: &Session) -> Result<Part<ScanAlertList>, LinkError> {
        self.part(route::SCAN_ALERTS, "scan alerts", session)
    }

    /// One page of an IST day's order and safety audit, from `offset`.
    pub fn audit_page(
        &self,
        session: &Session,
        day: Date,
        offset: u64,
    ) -> Result<Part<AuditDay>, LinkError> {
        self.part(&route::audit_page(day, offset), "order audit", session)
    }

    /// A part that not every engine has; `None` where this one does not.
    fn part_if_there<T: DeserializeOwned>(
        &self,
        path: &str,
        what: &'static str,
        session: &Session,
    ) -> Result<Option<Part<T>>, LinkError> {
        let answer = self
            .get(path, Some(session.bearer.as_str()))
            .map_err(link_failure)?;
        if matches!(answer.status, 404 | 405) || not_in_this_version(&answer) {
            return Ok(None);
        }
        part_of(&answer, what).map(Some)
    }

    /// The strategies on a schedule, and what automation told.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn schedules(&self, session: &Session) -> Result<Option<Part<ScheduleList>>, LinkError> {
        self.part_if_there(route::SCHEDULES, "strategy schedules", session)
    }

    /// What automation told, the newest first.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn automation_notices(
        &self,
        session: &Session,
    ) -> Result<Option<Part<AutomationNotices>>, LinkError> {
        self.part_if_there(route::AUTOMATION_NOTICES, "automation notices", session)
    }

    /// How `day` went.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn day_report(
        &self,
        session: &Session,
        day: Date,
    ) -> Result<Option<Part<DayReport>>, LinkError> {
        self.part_if_there(&route::day_report(day), "day report", session)
    }

    /// Changes a scan alert, a schedule or a job, once. It reaches no order.
    ///
    /// # Errors
    ///
    /// [`LinkError::NotRunning`] when nothing answered, so nothing was
    /// changed. After any other, it may have been: only the list says so.
    pub fn automate(
        &self,
        session: &Session,
        change: &automate::Change,
    ) -> Result<Kept<()>, LinkError> {
        use automate::Change;
        let none = Value::Null;
        let (alerts, schedules) = (route::SCAN_ALERTS, route::SCHEDULES);
        let switch = |on: &bool| if *on { "enable" } else { "disable" };
        let (method, path, body) = match change {
            Change::AddAlert(body) => (Method::Post, alerts.to_owned(), body),
            Change::Alert(id, body) => (Method::Put, format!("{alerts}/{id}"), body),
            Change::AlertOn(id, on) => {
                let path = format!("{alerts}/{id}/{}", switch(on));
                (Method::Post, path, &none)
            }
            Change::RemoveAlert(id) => (Method::Delete, format!("{alerts}/{id}"), &none),
            Change::AddSchedule(body) => (Method::Post, schedules.to_owned(), body),
            Change::Schedule(id, body) => (Method::Put, format!("{schedules}/{id}"), body),
            Change::ScheduleOn(id, on) => {
                let path = format!("{schedules}/{id}/{}", switch(on));
                (Method::Post, path, &none)
            }
            Change::RemoveSchedule(id) => (Method::Delete, format!("{schedules}/{id}"), &none),
            Change::JobOn(name, on) => {
                let act = if *on { "resume" } else { "pause" };
                let path = format!("{}/{name}/{act}", route::SCHEDULED_JOBS);
                (Method::Post, path, &none)
            }
        };
        let body = if body.is_null() {
            "{}".to_owned()
        } else {
            body.to_string()
        };
        // A schedule's change waits for the one that is being started.
        let limits = self.broker_limits();
        let answer = self.send_within(session, method, &path, body.as_bytes(), limits)?;
        if matches!(answer.status, 200 | 201 | 204) {
            return Ok(Kept::Done(()));
        }
        // One removed meanwhile is told in the engine's words; a path it
        // does not have is not.
        if answer.status == 404 && !path.ends_with(alerts) && !path.ends_with(schedules) {
            let refusal = serde_json::from_slice::<Refusal>(&answer.body).ok();
            let words = refusal.and_then(|r| r.message);
            return Ok(words.map_or(Kept::NotKept, |words| Kept::Refused(Some(words))));
        }
        kept_refusal(&answer)
    }

    /// Everything the Automation window lists: reads, nothing written.
    /// Stops at the first failure that ends the link.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn automation(
        &self,
        session: &Session,
        now: IstDateTime,
    ) -> Result<AutomationSnapshot, LinkError> {
        let strategies = self.part_if_there(route::STRATEGIES, "strategies", session)?;
        let python = strategies.is_some();
        Ok(AutomationSnapshot {
            strategies,
            runners: python.then(|| self.strategy_runners(session)).transpose()?,
            jobs: self.scheduled_jobs(session)?,
            alerts: self.scan_alerts(session)?,
            schedules: if python {
                None
            } else {
                self.schedules(session)?
            },
            notices: if python {
                None
            } else {
                self.automation_notices(session)?
            },
            read_at: now,
        })
    }

    /// The session's own status: the mode its signed claim carries, the
    /// Live unlock and the engine's kill switch. Only a 200 is an answer;
    /// anything else ends the read, so an unreadable status never reads as
    /// Practice.
    pub fn operator_status(&self, session: &Session) -> Result<OperatorStatus, LinkError> {
        let answer = self
            .get(route::OPERATOR_STATUS, Some(session.bearer.as_str()))
            .map_err(link_failure)?;
        match answer.status {
            200 => read::<Answer<OperatorStatus>>(&answer, "operator status").map(|a| a.data),
            401 => Err(LinkError::SessionEnded),
            502 | 504 => Err(LinkError::NotRunning),
            status => Err(unexpected("operator status", status)),
        }
    }

    /// Sets one stop for a group of Practice positions, sets its amounts
    /// again, or takes it off, once.
    ///
    /// # Errors
    ///
    /// [`LinkError::NotRunning`] when nothing answered, so nothing was
    /// changed. After any other, it may have been: only the list says so.
    pub fn change_group_stop(
        &self,
        session: &Session,
        change: &GroupChange,
    ) -> Result<Kept<()>, LinkError> {
        self.practice_change(session, route::GROUP_STOPS, change)
    }

    /// Sets where a Practice position closes by itself, sets it again, or
    /// takes it off, once.
    ///
    /// # Errors
    ///
    /// As [`Self::change_group_stop`]'s.
    pub fn change_position_exit(
        &self,
        session: &Session,
        change: &GroupChange,
    ) -> Result<Kept<()>, LinkError> {
        self.practice_change(session, route::POSITION_EXITS, change)
    }

    /// One `change` to the list kept at `list`, in Practice alone.
    fn practice_change(
        &self,
        session: &Session,
        list: &str,
        change: &GroupChange,
    ) -> Result<Kept<()>, LinkError> {
        let (method, path, body) = match change {
            GroupChange::Set(body) => (Method::Post, list.to_owned(), body),
            GroupChange::Amounts(id, body) => (Method::Put, format!("{list}/{id}"), body),
            GroupChange::Remove(id) => (Method::Delete, format!("{list}/{id}"), &Value::Null),
        };
        let body = body.to_string();
        let answer = http::send(
            self.address,
            &Request {
                method,
                path: &path,
                bearer: Some(session.bearer.as_str()),
                json: Some(body.as_bytes()),
                content_type: None,
                mode: Some(Mode::Practice),
                once: None,
            },
            self.broker_limits(),
        )
        .map_err(link_failure)?;
        if matches!(answer.status, 200 | 201) {
            return Ok(Kept::Done(()));
        }
        kept_refusal(&answer)
    }

    /// The Practice account: its reads of the engine's sandbox, nothing
    /// written. Stops at the first failure that ends the link.
    pub fn practice(
        &self,
        session: &Session,
        now: IstDateTime,
    ) -> Result<PracticeSnapshot, LinkError> {
        Ok(PracticeSnapshot {
            funds: self.part(route::PRACTICE_FUNDS, "practice funds", session)?,
            positions: self.part(route::PRACTICE_POSITIONS, "practice positions", session)?,
            orders: self.part(route::PRACTICE_ORDERS, "practice orders", session)?,
            groups: optional(self.part(route::GROUP_STOPS, "group stops", session))?,
            exits: optional(self.part(route::POSITION_EXITS, "position exits", session))?,
            read_at: now,
        })
    }

    /// The engine's liveness with the decision model's state and whether a
    /// Live qualification record exists. Public, but sent with the session
    /// like every other read. Only a 200 is an answer.
    pub fn ping(&self, session: &Session) -> Result<Ping, LinkError> {
        let answer = self
            .get(route::PING, Some(session.bearer.as_str()))
            .map_err(link_failure)?;
        match answer.status {
            200 => read(&answer, "ping"),
            401 => Err(LinkError::SessionEnded),
            502 | 504 => Err(LinkError::NotRunning),
            status => Err(unexpected("ping", status)),
        }
    }

    fn lookup<T: DeserializeOwned>(
        &self,
        path: &str,
        what: &'static str,
        session: &Session,
    ) -> Result<Lookup<T>, LinkError> {
        let answer = self
            .get(path, Some(session.bearer.as_str()))
            .map_err(link_failure)?;
        lookup_of(&answer, what)
    }

    /// One model run, by its exact id.
    pub fn experiment(&self, session: &Session, id: &str) -> Result<Lookup<Experiment>, LinkError> {
        self.lookup(&route::experiment(id), "model run", session)
    }

    /// One trial of a model run, by its exact id.
    pub fn trial(&self, session: &Session, id: &str) -> Result<Lookup<Trial>, LinkError> {
        self.lookup(&route::trial(id), "trial", session)
    }

    /// One adoption, by its exact id.
    pub fn adoption(&self, session: &Session, id: &str) -> Result<Lookup<Adoption>, LinkError> {
        self.lookup(&route::adoption(id), "adoption", session)
    }

    fn listed<T: DeserializeOwned>(
        &self,
        path: &str,
        what: &'static str,
        session: &Session,
    ) -> Result<Listed<T>, LinkError> {
        let answer = self
            .get(path, Some(session.bearer.as_str()))
            .map_err(link_failure)?;
        listed_of(&answer, what)
    }

    /// One page of model runs, newest first, from `offset`.
    pub fn experiments(
        &self,
        session: &Session,
        offset: u64,
    ) -> Result<Listed<ExperimentPage>, LinkError> {
        let path = route::page(route::EXPERIMENTS, route::EVALUATION_PAGE, offset);
        self.listed(&path, "model runs", session)
    }

    /// One page of adoptions, newest first, from `offset`.
    pub fn adoptions(
        &self,
        session: &Session,
        offset: u64,
    ) -> Result<Listed<AdoptionPage>, LinkError> {
        let path = route::page(route::ADOPTIONS, route::EVALUATION_PAGE, offset);
        self.listed(&path, "adoptions", session)
    }

    /// The newest signal retraining attempts the engine holds.
    pub fn retraining(&self, session: &Session) -> Result<Listed<RetrainingPage>, LinkError> {
        let path = route::page(route::RETRAINING, route::EVALUATION_MOST, 0);
        self.listed(&path, "retraining", session)
    }

    /// The saved models and whether their ONNX copies and manifests are
    /// ready.
    pub fn model_files(&self, session: &Session) -> Result<Listed<ModelFilePage>, LinkError> {
        let path = route::page(route::MODEL_FILES, route::EVALUATION_MOST, 0);
        self.listed(&path, "model files", session)
    }

    /// The Live qualification record the engine holds.
    pub fn live_qualification(
        &self,
        session: &Session,
    ) -> Result<Listed<LiveQualification>, LinkError> {
        self.listed(route::LIVE_QUALIFICATION, "Live qualification", session)
    }

    /// Everything the Evaluation window lists: reads only. Stops at the
    /// first failure that ends the link; a part the session may not read,
    /// or the engine is not keeping, is said as such.
    pub fn evaluation_lists(&self, session: &Session) -> Result<EvaluationLists, LinkError> {
        Ok(EvaluationLists {
            runs: self.experiments(session, 0)?,
            adoptions: self.adoptions(session, 0)?,
            retraining: self.retraining(session)?,
            model_files: self.model_files(session)?,
            live_qualification: self.live_qualification(session)?,
        })
    }

    /// A model run and its first [`evaluation::MOST_TRIALS`] trials: reads
    /// only. Stops at the first failure that ends the link.
    pub fn run(&self, session: &Session, id: &str) -> Result<Lookup<RunReading>, LinkError> {
        let run = match self.experiment(session, id)? {
            Lookup::Found(run) => run,
            Lookup::Unknown => return Ok(Lookup::Unknown),
            Lookup::NotAllowed => return Ok(Lookup::NotAllowed),
            Lookup::NotOpen => return Ok(Lookup::NotOpen),
        };
        let mut trials = Vec::new();
        let mut unread = 0;
        for trial_id in evaluation::trials_to_read(&run) {
            match self.trial(session, trial_id)? {
                Lookup::Found(trial) => trials.push(trial),
                Lookup::Unknown | Lookup::NotAllowed | Lookup::NotOpen => unread += 1,
            }
        }
        Ok(Lookup::Found(RunReading {
            run,
            trials,
            unread,
        }))
    }

    /// Everything the System panel shows. Stops at the first failure that
    /// ends the link (not running, session ended); a part the session may
    /// not read is shown as such.
    pub fn snapshot(&self, session: &Session, now: IstDateTime) -> Result<Snapshot, LinkError> {
        Ok(Snapshot {
            health: self.health(session)?,
            latency: self.latency(session)?,
            actions: self.actions(session)?,
            audit: self.order_audit(session)?,
            read_at: now,
        })
    }
}

/// What an answer to a change made with the PIN means.
fn change_of<T: DeserializeOwned>(
    answer: &Response,
    what: &'static str,
) -> Result<Change<T>, LinkError> {
    let refusal = || serde_json::from_slice::<Refusal>(&answer.body).ok();
    match answer.status {
        200 => read::<Answer<T>>(answer, what).map(|a| Change::Saved(a.data)),
        // A wrong PIN and an ended session share a status; the code tells
        // them apart.
        401 if refusal().and_then(|r| r.code).as_deref() != Some("pin_wrong") => {
            Err(LinkError::SessionEnded)
        }
        400 | 401 | 403 | 404 | 405 | 409 | 429 | 503 => {
            Ok(Change::Refused(refusal().and_then(|r| r.message)))
        }
        502 | 504 => Err(LinkError::NotRunning),
        status => Err(unexpected(what, status)),
    }
}

/// A part an engine may not know of: one that can't tell of it still tells
/// of the rest.
fn optional<T>(part: Result<Part<T>, LinkError>) -> Result<Part<T>, LinkError> {
    match part {
        Err(LinkError::Unreadable(_)) => Ok(Part::NotOpen),
        told => told,
    }
}

/// What an answer that did not do what was asked of the saved strategies
/// means. A missing strategy carries a code; a missing path does not.
fn kept_refusal<T>(answer: &Response) -> Result<Kept<T>, LinkError> {
    let refusal = serde_json::from_slice::<Refusal>(&answer.body).ok();
    let coded = refusal.as_ref().is_some_and(|r| r.code.is_some());
    match answer.status {
        401 => Err(LinkError::SessionEnded),
        404 | 405 if !coded => Ok(Kept::NotKept),
        502 | 504 => Err(LinkError::NotRunning),
        400..=499 | 503 => Ok(Kept::Refused(refusal.and_then(|r| r.message))),
        _ => Ok(Kept::Unknown),
    }
}

/// Whether the host says that this install has no such part.
fn not_in_this_version(answer: &Response) -> bool {
    answer.status == 503
        && serde_json::from_slice::<Refusal>(&answer.body)
            .is_ok_and(|r| r.message.as_deref() == Some(NOT_IN_THIS_VERSION))
}

/// What an answer to a read of one part means.
fn part_of<T: DeserializeOwned>(
    answer: &Response,
    what: &'static str,
) -> Result<Part<T>, LinkError> {
    match answer.status {
        200 => read::<Answer<T>>(answer, what).map(|a| Part::Read(a.data)),
        401 => Err(LinkError::SessionEnded),
        403 => Ok(Part::NotAllowed),
        503 => Ok(Part::NotOpen),
        502 | 504 => Err(LinkError::NotRunning),
        status => Err(unexpected(what, status)),
    }
}

/// What an answer to a read the engine passes on to a broker means.
fn broker_read_of<T: DeserializeOwned>(
    answer: &Response,
    what: &'static str,
) -> Result<BrokerRead<T>, LinkError> {
    match answer.status {
        200 => read::<Answer<T>>(answer, what).map(|a| BrokerRead::Read(a.data)),
        400 | 409 | 503 => Ok(BrokerRead::Unavailable),
        401 => Err(LinkError::SessionEnded),
        403 => Ok(BrokerRead::NotAllowed),
        502 | 504 => Err(LinkError::NotRunning),
        status => Err(unexpected(what, status)),
    }
}

/// An answer with data, or the engine's coded refusal.
fn tested_of<T: DeserializeOwned>(answer: &Response, what: &str) -> Result<Tested<T>, LinkError> {
    match answer.status {
        200 | 202 => read::<Answer<T>>(answer, what).map(|a| Tested::Told(a.data)),
        401 => Err(LinkError::SessionEnded),
        502 | 504 => Err(LinkError::NotRunning),
        status => match serde_json::from_slice::<TestRefusal>(&answer.body) {
            // Codes have no spaces: words come from an engine that does not
            // know the path.
            Ok(refusal) if !refusal.error.contains(' ') => Ok(Tested::Refused(refusal)),
            _ if matches!(status, 404 | 405) => Ok(Tested::NotThere),
            _ => Err(unexpected(what, status)),
        },
    }
}

/// What an answer to a read of a share's company means.
fn company_read_of<T: DeserializeOwned>(
    answer: &Response,
    what: &'static str,
) -> Result<CompanyRead<T>, LinkError> {
    match answer.status {
        200 => read::<Answer<T>>(answer, what).map(|a| CompanyRead::Read(a.data)),
        401 => Err(LinkError::SessionEnded),
        404 if serde_json::from_slice::<AccountRefusal>(&answer.body)
            .ok()
            .and_then(|refusal| refusal.error)
            .is_some_and(|code| code.starts_with("no_")) =>
        {
            Ok(CompanyRead::None)
        }
        409 => Ok(CompanyRead::SignIn),
        429 | 500 | 502 | 503 | 504 => Ok(CompanyRead::Later),
        400 | 403 | 404 | 405 => Ok(CompanyRead::Never),
        status => Err(unexpected(what, status)),
    }
}

/// The code an answer refuses with, if it gives one.
fn refusal_code(answer: &Response) -> Option<String> {
    serde_json::from_slice::<AccountRefusal>(&answer.body)
        .ok()?
        .error
}

/// What an answer to a read of a broker's data means.
fn told_of<T: DeserializeOwned>(
    answer: &Response,
    what: &'static str,
) -> Result<BrokerTold<T>, LinkError> {
    Ok(match answer.status {
        200 => BrokerTold::Read(read::<Answer<T>>(answer, what)?.data),
        401 => return Err(LinkError::SessionEnded),
        404 if refusal_code(answer).is_some_and(|code| code.starts_with("no_")) => BrokerTold::None,
        409 if refusal_code(answer).is_some_and(|code| code.ends_with("_plan_needed")) => {
            BrokerTold::Plan
        }
        409 => BrokerTold::SignIn,
        429 | 500 | 502 | 503 | 504 => BrokerTold::Later,
        400 | 403 | 404 | 405 => BrokerTold::Never,
        status => return Err(unexpected(what, status)),
    })
}

/// What an answer to a read of a broker account means.
fn held_of<T: DeserializeOwned>(
    answer: &Response,
    what: &'static str,
) -> Result<Held<T>, LinkError> {
    match answer.status {
        200 => read::<Answer<T>>(answer, what).map(|a| Held::Read(a.data)),
        401 => Err(LinkError::SessionEnded),
        403 => Ok(Held::NotAllowed),
        // An engine that does not read this broker has no such path.
        404 | 405 => Ok(Held::Unsupported),
        409 => {
            let reason = serde_json::from_slice::<ReadingRefused>(&answer.body)
                .ok()
                .and_then(|r| r.reason);
            Ok(match reason.as_deref() {
                Some("sign_in_needed") => Held::SignInNeeded,
                Some("maintenance") => Held::Closed,
                Some("unsupported") => Held::Unsupported,
                _ => Held::NoAnswer,
            })
        }
        502..=504 => Ok(Held::NoAnswer),
        status => Err(unexpected(what, status)),
    }
}

/// What an answer to a read of one record by its id means.
fn lookup_of<T: DeserializeOwned>(
    answer: &Response,
    what: &'static str,
) -> Result<Lookup<T>, LinkError> {
    match answer.status {
        200 => read::<Answer<T>>(answer, what).map(|a| Lookup::Found(a.data)),
        400 | 404 => Ok(Lookup::Unknown),
        401 => Err(LinkError::SessionEnded),
        403 => Ok(Lookup::NotAllowed),
        503 => Ok(Lookup::NotOpen),
        502 | 504 => Err(LinkError::NotRunning),
        status => Err(unexpected(what, status)),
    }
}

/// What an answer to a read of a list or a check means. A 403 because the
/// engine's model services are closing is not open, not refused.
fn listed_of<T: DeserializeOwned>(
    answer: &Response,
    what: &'static str,
) -> Result<Listed<T>, LinkError> {
    match answer.status {
        200 => read::<Answer<T>>(answer, what).map(|a| Listed::Found(a.data)),
        401 => Err(LinkError::SessionEnded),
        403 => {
            let closing = serde_json::from_slice::<Refusal>(&answer.body)
                .is_ok_and(|r| r.code.as_deref() == Some("model_services_closed"));
            Ok(if closing {
                Listed::NotOpen
            } else {
                Listed::NotAllowed
            })
        }
        503 => Ok(Listed::NotOpen),
        502 | 504 => Err(LinkError::NotRunning),
        status => Err(unexpected(what, status)),
    }
}

/// Whether a 200 answer says success. Only the status field is looked at.
fn succeeded(answer: &Response) -> bool {
    #[derive(serde::Deserialize)]
    struct Status {
        status: String,
    }
    serde_json::from_slice::<Status>(&answer.body).is_ok_and(|s| s.status == "success")
}

fn link_failure(failure: Failure) -> LinkError {
    match failure {
        Failure::NotRunning => LinkError::NotRunning,
        Failure::TimedOut => LinkError::Unreadable("the engine did not answer in time".into()),
        Failure::Broken(what) => LinkError::Unreadable(format!("broken answer ({what})")),
        Failure::TooLarge => LinkError::Unreadable("answer too large".into()),
        Failure::Secure => LinkError::Unreadable("secure connection failed".into()),
    }
}

fn unexpected(what: &str, status: u16) -> LinkError {
    LinkError::Unreadable(format!("{what} answered {status}"))
}

fn read<T: DeserializeOwned>(answer: &Response, what: &str) -> Result<T, LinkError> {
    serde_json::from_slice(&answer.body).map_err(|e| LinkError::Unreadable(json_error(what, &e)))
}

/// A JSON error for the log: its kind and place only. serde's own message
/// can quote the answer, and a sign-in answer holds the session.
fn json_error(what: &str, error: &serde_json::Error) -> String {
    format!(
        "{what}: unreadable JSON ({:?} at line {}, column {})",
        error.classify(),
        error.line(),
        error.column()
    )
}
