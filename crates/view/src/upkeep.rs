//! What the engine says about looking after FlintTrade itself: its encrypted
//! backups, new versions of it, problem reports, and deleting it all. The
//! engine keeps them for the desk on this computer only.

use flinttrade_core::ist::IstDateTime;
use serde::Deserialize;

/// Where the backups stand ([`crate::engine::route::BACKUPS`]).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BackupStanding {
    /// What the user chose; `None` before a passphrase was chosen.
    pub set_up: Option<BackupChoices>,
    /// Why the settings or the list cannot be read, in words.
    pub error: Option<String>,
    /// The backups in the folder, newest first.
    pub backups: Vec<Backup>,
    /// How making the last one went.
    pub last_try: Option<BackupTry>,
    /// The one that goes in when FlintTrade next starts.
    pub waiting_restore: Option<WaitingRestore>,
    /// How the last restore went.
    pub last_restore: Option<LastRestore>,
}

/// The user's choices about backups.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BackupChoices {
    /// Where they go; `None` is a folder in the workspace.
    pub folder: Option<String>,
    /// How many daily ones are kept.
    pub keep_daily: u16,
    /// Downloaded prices go in too.
    pub include_prices: bool,
}

/// One backup.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Backup {
    /// Its file.
    pub path: String,
    /// When it was made.
    pub created_utc: IstDateTime,
    /// Why.
    pub reason: BackupReason,
    /// Its size in bytes.
    pub size: u64,
}

/// Why a backup was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupReason {
    /// The day's own.
    Daily,
    /// Before a new version was installed.
    BeforeUpdate,
    /// The user asked.
    Asked,
    /// One this desk does not know.
    #[serde(other)]
    Other,
}

/// How making the last backup went.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BackupTry {
    /// When.
    pub at_utc: IstDateTime,
    /// What went wrong, in words.
    pub error: Option<String>,
    /// What should be in it and is not.
    #[serde(default)]
    pub missing: Vec<LeftOut>,
}

/// Something a backup does not hold.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LeftOut {
    /// The file or folder.
    pub path: String,
    /// Why, in words.
    pub why: String,
}

/// A backup that was opened and checked, and goes in at the next start.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct WaitingRestore {
    /// Its file.
    pub path: String,
    /// The version that made it.
    pub version: String,
    /// When it was made.
    pub created_utc: IstDateTime,
    /// How many files it holds.
    pub files: u64,
}

/// How the last restore went.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LastRestore {
    /// When.
    pub at_utc: IstDateTime,
    /// What went wrong, in words. Nothing was changed then.
    pub error: Option<String>,
    /// How many files were put back.
    #[serde(default)]
    pub restored: u64,
    /// Where the files it replaced are.
    pub replaced_dir: Option<String>,
    /// What became of the broker accounts.
    pub accounts: Option<RestoredAccounts>,
}

/// What a restore did with the broker accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoredAccounts {
    /// This computer's own stayed as they were.
    Kept,
    /// Each broker is to be connected again.
    ToConnect,
}

/// Where new versions stand ([`crate::engine::route::UPDATES`]).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct UpdateStanding {
    /// The version that runs.
    pub version: String,
    /// `false` when it was built from source and cannot update itself.
    pub can_update: bool,
    /// Whether it looks for new versions once a day.
    pub looks_by_itself: bool,
    /// The newer version that was seen.
    pub found: Option<FoundVersion>,
    /// The version that is downloaded, proved and ready to install.
    pub ready: Option<String>,
    /// The version the user can go back to.
    pub before: Option<String>,
    /// Going back puts the workspace's older files in place too.
    pub going_back_needs_older_files: bool,
    /// How the last installation ended.
    pub last: Option<LastUpdate>,
    /// An installation waits for FlintTrade to close.
    pub waiting_for_close: bool,
    /// The rule and charge tables, from an engine that gives them.
    #[serde(default)]
    pub rules: Option<RuleTables>,
    /// Warnings about this version, from an engine that gives them.
    #[serde(default)]
    pub safety_notices: Vec<SafetyNotice>,
}

/// A warning about some versions of FlintTrade, from its makers.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SafetyNotice {
    /// Its name.
    pub id: String,
    /// What to read.
    pub text: String,
}

impl UpdateStanding {
    /// Whether the version the user can go back to is the newer one: they
    /// went back already, and would return to it.
    #[must_use]
    pub fn before_is_newer(&self) -> bool {
        self.before
            .as_deref()
            .and_then(numbers)
            .zip(numbers(&self.version))
            .is_some_and(|(before, now)| before > now)
    }
}

/// `1.2.3` as numbers that compare. A version before its release, such as
/// `1.2.3-beta`, comes before `1.2.3`; two of those are not told apart.
fn numbers(version: &str) -> Option<([u64; 3], bool)> {
    let version = version.split('+').next()?;
    let (number, released) = version
        .split_once('-')
        .map_or((version, true), |(number, _)| (number, false));
    let mut parts = number.split('.').map(|part| part.parse().ok());
    let three = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some((three, released))
}

/// A newer version.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FoundVersion {
    /// Its number.
    pub version: String,
    /// Its page, with what changed.
    pub page: String,
    /// The installer's size in bytes.
    pub size: u64,
}

/// How an installation ended.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LastUpdate {
    /// The version that was wanted.
    pub wanted: String,
    /// The version that ran before.
    pub from: String,
    /// How it ended.
    pub outcome: UpdateOutcome,
    /// What went wrong, in words.
    pub why: Option<String>,
    /// What the user should know although it worked.
    pub note: Option<String>,
}

/// How an installation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateOutcome {
    /// The wanted version runs.
    Done,
    /// It did not start; the one before runs again, with its files.
    PutBack,
    /// Nothing was changed.
    Unchanged,
    /// Neither could be started.
    NeedsHelp,
}

/// The tables of exchange rules and charges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct RuleTables {
    /// The number of the set in use.
    pub in_use: u32,
    /// The set the next start uses.
    pub from_next_start: Option<u32>,
    /// A newer set needs a newer FlintTrade.
    pub needs_newer_version: bool,
}

/// This computer's internet address beside the ones registered with each
/// broker ([`crate::engine::route::ADDRESS`]).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AddressStanding {
    /// The address found, for some minutes after the user asked.
    pub current: Option<String>,
    /// Every broker FlintTrade knows.
    pub brokers: Vec<BrokerAddress>,
}

/// What is registered with one broker, as the user typed it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct BrokerAddress {
    /// Its code, for a change.
    pub broker: String,
    /// Its name.
    pub name: String,
    /// The address and the spare.
    pub registered: Vec<String>,
    /// How they compare.
    pub state: AddressState,
}

/// Whether a broker expects this computer's address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddressState {
    /// It does.
    Same,
    /// It doesn't, by what was typed.
    Different,
    /// This computer's address was not asked for lately.
    NotChecked,
    /// Nothing was typed.
    #[serde(other)]
    NotTold,
}

/// What "Delete everything" comes to ([`crate::engine::route::ERASE`]).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct EraseStanding {
    /// The folders that go.
    pub goes: Vec<Goes>,
    /// Folders the user chose, for backups or prices, that stay.
    pub stays: Vec<String>,
    /// Backups go too, as they are in the workspace.
    pub backups_go: bool,
    /// Why it cannot be done here, in words.
    pub error: Option<String>,
    /// It begins when FlintTrade closes.
    pub waiting_for_close: bool,
}

/// A folder that is deleted.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Goes {
    /// What it is.
    pub what: Erased,
    /// Where it is.
    pub path: String,
    /// What it holds, in bytes.
    pub size: u64,
}

/// What a folder that is deleted holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Erased {
    /// Keys, accounts, records, prices and strategies.
    Workspace,
    /// The desk's layouts and look.
    Desk,
    /// The logs.
    Logs,
    /// One this desk does not know.
    #[serde(other)]
    Other,
}

/// Where problem reports stand ([`crate::engine::route::REPORTS`]).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ReportStanding {
    /// When they go.
    pub choice: ReportChoice,
    /// Whether reports can be sent from the app at all yet.
    pub can_send: bool,
    /// Those that wait for the user.
    pub waiting: Vec<ProblemReport>,
    /// Those that were sent.
    pub sent: Vec<ProblemReport>,
}

/// When reports go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportChoice {
    /// The user reads each and decides.
    Ask,
    /// Crash reports go without asking.
    Send,
    /// None is made.
    Never,
}

impl ReportChoice {
    /// Every choice, in the order they are offered.
    pub const ALL: [Self; 3] = [Self::Ask, Self::Send, Self::Never];

    /// Its name in a request.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Send => "send",
            Self::Never => "never",
        }
    }
}

/// One report.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ProblemReport {
    /// Its random number.
    pub number: String,
    /// All it holds: exactly what is sent.
    pub text: String,
    /// GitHub's form for a new issue, filled in with it.
    pub github_issue: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backup_standing_reads_before_and_after_it_is_set_up() {
        let new: BackupStanding = serde_json::from_str(
            r#"{"set_up":null,"error":null,"backups":[],"last_try":null,"waiting_restore":null,"last_restore":null}"#,
        )
        .expect("reads");
        assert_eq!(new.set_up, None);
        let used: BackupStanding = serde_json::from_str(
            r#"{"set_up":{"folder":null,"keep_daily":14,"include_prices":false},"error":null,
            "backups":[{"path":"/w/a.ftbackup","created_utc":"2026-12-29T04:30:00Z","reason":"before_update","size":10}],
            "last_try":{"at_utc":"2026-12-29T04:30:00Z","reason":"daily","path":null,"error":"no room","missing":[{"path":"x","why":"busy"}]},
            "waiting_restore":{"path":"/w/a.ftbackup","version":"0.1.0","created_utc":"2026-12-29T04:30:00Z","files":3},
            "last_restore":{"at_utc":"2026-12-29T04:30:00Z","path":"/w/a","error":null,"restored":3,"kept":[],"replaced_dir":null,"accounts":"to_connect"}}"#,
        )
        .expect("reads");
        assert_eq!(used.backups[0].reason, BackupReason::BeforeUpdate);
        assert_eq!(
            used.last_restore.and_then(|r| r.accounts),
            Some(RestoredAccounts::ToConnect)
        );
    }

    #[test]
    fn an_update_standing_reads_with_and_without_the_rule_tables() {
        let text = |rules: &str| {
            format!(
                r#"{{"version":"0.1.0","can_update":true,"looks_by_itself":true,
                "found":{{"version":"0.2.0","page":"https://github.com/x","size":5,"seen":1}},
                "ready":null,"before":null,"going_back_needs_older_files":false,"warnings":["A."],
                "last":{{"wanted":"0.1.0","from":"0.0.9","outcome":"put_back","why":"x","note":null}},
                "waiting_for_close":false{rules}}}"#
            )
        };
        let old: UpdateStanding = serde_json::from_str(&text("")).expect("reads");
        assert_eq!(old.rules, None);
        assert_eq!(old.last.map(|l| l.outcome), Some(UpdateOutcome::PutBack));
        let new: UpdateStanding = serde_json::from_str(&text(
            r#","rules":{"in_use":2,"from_next_start":3,"needs_newer_version":false}"#,
        ))
        .expect("reads");
        assert_eq!(new.rules.and_then(|r| r.from_next_start), Some(3));
    }

    #[test]
    fn a_choice_reads_as_it_is_sent() {
        for choice in ReportChoice::ALL {
            let read: ReportChoice =
                serde_json::from_str(&format!("\"{}\"", choice.key())).expect("reads");
            assert_eq!(read, choice);
        }
    }
}
