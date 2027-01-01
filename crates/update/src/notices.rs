//! Safety notices: a warning that reaches installed copies of FlintTrade
//! without a new version, such as "version 0.2.1 counts lots wrongly, update
//! before you trade".
//!
//! They are one numbered file, `crates/update/data/safety-notices.json`. When
//! a change to it is merged, a workflow publishes it and GitHub signs where
//! it was made, as for the rules and charges ([`crate::rules`]). A notice
//! counts from the moment it arrives, and is gone when a later file leaves it
//! out. A file without its proof, or older than the one kept, changes
//! nothing.
//!
//! A notice may also hold new Live orders at the brokers it names. It can
//! never hold an order that closes or reduces a position, or a cancel: the
//! engine asks only about the others.

use std::path::PathBuf;
use std::sync::{Arc, PoisonError, RwLock};

use flinttrade_core::brokers::Broker;
use flinttrade_store::Workspace;
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::published;
use crate::state;
use crate::updates::make_dir;

/// The branch the workflow puts the newest file on.
const BRANCH: &str = "safety-notices";
const FILE: &str = "safety-notices.json";
const PROOF: &str = "safety-notices.sigstore.json";
/// The only workflow that may make it.
const WORKFLOW: &str = ".github/workflows/safety-notices.yml";
/// The most characters of a notice's words.
const MOST_WORDS: usize = 600;

/// Safety notices that could not be fetched or used.
#[derive(Debug, thiserror::Error)]
pub enum NoticesError {
    /// GitHub could not be reached, or answered with something else.
    #[error("the safety notices could not be fetched: {0}")]
    Fetch(String),
    /// Not made by FlintTrade's repository, changed since, or not readable.
    #[error("the safety notices are not proved to be FlintTrade's")]
    NotProved,
    /// The file could not be written.
    #[error("{0}")]
    Files(#[from] std::io::Error),
}

/// One notice, for some versions of FlintTrade.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    /// Its name, which never comes back for another notice.
    pub id: String,
    /// What the user reads.
    pub text: String,
    /// The first version it is for; from the start when left out.
    #[serde(default, skip_serializing)]
    from: Option<Version>,
    /// The first version it is no longer for; for all when left out.
    #[serde(default, skip_serializing)]
    below: Option<Version>,
    /// The codes of the brokers at which new Live orders wait.
    #[serde(default, skip_serializing)]
    holds_live: Vec<String>,
}

impl Notice {
    fn is_for(&self, version: &Version) -> bool {
        self.from.as_ref().is_none_or(|from| version >= from)
            && self.below.as_ref().is_none_or(|below| version < below)
            && self.text.chars().count() <= MOST_WORDS
    }

    /// The same, with what it holds said after its words.
    fn telling(mut self) -> Self {
        let brokers: Vec<_> = self.holds_live.iter().filter_map(|b| named(b)).collect();
        if !brokers.is_empty() {
            self.text = format!(
                "{} New Live orders at {} are on hold until FlintTrade lifts this. You can still \
                 close positions and cancel orders.",
                self.text.trim_end(),
                brokers.join(" and ")
            );
        }
        self
    }
}

/// A broker's name; `None` for a code this version does not know.
fn named(code: &str) -> Option<&'static str> {
    Some(match Broker::from_code(code)? {
        Broker::Dhan => "Dhan",
        Broker::Upstox => "Upstox",
        Broker::KotakNeo => "Kotak Neo",
        Broker::IndMoney => "INDmoney",
        Broker::Delta => "Delta Exchange",
        Broker::Groww => "Groww",
        Broker::Zerodha => "Zerodha",
        Broker::TradeSmart => "TradeSmart",
    })
}

#[derive(Debug, Deserialize)]
struct File {
    number: u32,
    notices: Vec<Notice>,
}

/// What the updates folder holds.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Saved {
    file: String,
    proof: String,
}

/// Whether the second text proves the first.
type Proved = fn(&str, &str) -> bool;

fn proved(text: &str, bundle: &str) -> bool {
    published::proved(text, bundle, WORKFLOW)
}

/// The file, if it is proved and can be read.
fn read(saved: &Saved, proved: Proved) -> Option<File> {
    // Before anything in it is read.
    proved(&saved.file, &saved.proof)
        .then(|| serde_json::from_str(&saved.file).ok())
        .flatten()
}

/// The safety notices for the version that runs. Clones share them.
#[derive(Debug, Clone)]
pub struct SafetyNotices {
    dir: PathBuf,
    version: Option<Version>,
    now: Arc<RwLock<(u32, Vec<Notice>)>>,
}

impl SafetyNotices {
    /// The ones that `workspace` keeps, for `version`.
    #[must_use]
    pub fn open(workspace: &Workspace, version: &str) -> Self {
        Self::open_with(workspace.updates_dir(), version, proved)
    }

    fn open_with(dir: PathBuf, version: &str, proved: Proved) -> Self {
        let this = Self {
            version: Version::parse(version).ok(),
            now: Arc::default(),
            dir,
        };
        if let Some(file) = state::read(&this.dir, state::NOTICES)
            .as_ref()
            .and_then(|saved| read(saved, proved))
        {
            this.take(file);
        }
        this
    }

    /// Those for this version, as the file lists them.
    #[must_use]
    pub fn here(&self) -> Vec<Notice> {
        self.now
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .1
            .clone()
    }

    /// The words of the notice that holds new Live orders at `broker` (its
    /// code), if one does.
    #[must_use]
    pub fn holds_live(&self, broker: &str) -> Option<String> {
        let now = self.now.read().unwrap_or_else(PoisonError::into_inner);
        let holds = |notice: &&Notice| notice.holds_live.iter().any(|code| code == broker);
        now.1.iter().find(holds).map(|notice| notice.text.clone())
    }

    /// Asks GitHub for a later file, and uses it at once.
    ///
    /// # Errors
    ///
    /// When it cannot be fetched, proved or kept. What was there stays.
    pub async fn look(&self) -> Result<(), NoticesError> {
        let Some(proof) = published::fetch(BRANCH, PROOF)
            .await
            .map_err(NoticesError::Fetch)?
        else {
            return Ok(());
        };
        let Some(file) = published::fetch(BRANCH, FILE)
            .await
            .map_err(NoticesError::Fetch)?
        else {
            return Ok(());
        };
        self.keep(&Saved { file, proof }, proved)
    }

    fn keep(&self, fetched: &Saved, proved: Proved) -> Result<(), NoticesError> {
        let file = read(fetched, proved).ok_or(NoticesError::NotProved)?;
        if file.number <= self.number() {
            return Ok(());
        }
        // In use even when the folder cannot be written.
        self.take(file);
        make_dir(&self.dir)?;
        Ok(state::write(&self.dir, state::NOTICES, fetched)?)
    }

    fn number(&self) -> u32 {
        self.now.read().unwrap_or_else(PoisonError::into_inner).0
    }

    fn take(&self, file: File) {
        let here = file
            .notices
            .into_iter()
            .filter(|notice| self.version.as_ref().is_some_and(|now| notice.is_for(now)))
            .map(Notice::telling)
            .collect();
        *self.now.write().unwrap_or_else(PoisonError::into_inner) = (file.number, here);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const YES: Proved = |_, _| true;
    const NO: Proved = |_, _| false;

    fn saved(number: u32, notices: &serde_json::Value) -> Saved {
        Saved {
            file: json!({"number": number, "notices": notices}).to_string(),
            proof: "proof".to_owned(),
        }
    }

    fn ids(notices: &SafetyNotices) -> Vec<String> {
        notices.here().into_iter().map(|notice| notice.id).collect()
    }

    #[test]
    fn a_notice_is_for_the_versions_it_names() {
        let dir = tempfile::tempdir().expect("folder");
        let file = saved(
            2,
            &json!([
                {"id": "all", "text": "Everyone."},
                {"id": "older", "text": "Before.", "below": "0.2.0"},
                {"id": "some", "text": "Some.", "from": "0.2.0", "below": "0.2.2"},
                {"id": "later", "text": "Later.", "from": "0.3.0"},
                {"id": "long", "text": "x".repeat(MOST_WORDS + 1)},
            ]),
        );
        for (version, wanted) in [
            ("0.1.9", vec!["all", "older"]),
            ("0.2.0", vec!["all", "some"]),
            ("0.2.2", vec!["all"]),
            ("0.3.1", vec!["all", "later"]),
        ] {
            let notices = SafetyNotices::open_with(dir.path().join(version), version, YES);
            notices.keep(&file, YES).expect("kept");
            assert_eq!(ids(&notices), wanted, "{version}");
        }
    }

    #[test]
    fn it_counts_at_once_and_after_a_restart_until_a_later_file_leaves_it_out() {
        let dir = tempfile::tempdir().expect("folder");
        let open = |proved| SafetyNotices::open_with(dir.path().to_path_buf(), "0.2.0", proved);
        let one = saved(2, &json!([{"id": "one", "text": "Careful."}]));
        let notices = open(YES);
        let elsewhere = notices.clone();
        assert!(ids(&notices).is_empty());
        notices.keep(&one, YES).expect("kept");
        assert_eq!(ids(&elsewhere), ["one"]);
        assert_eq!(ids(&open(YES)), ["one"]);
        // Changed on this computer after it was saved.
        assert!(ids(&open(NO)).is_empty());
        // An older file, with a proof that still holds, takes nothing away.
        notices.keep(&saved(1, &json!([])), YES).expect("older");
        assert_eq!(ids(&notices), ["one"]);
        notices.keep(&saved(3, &json!([])), YES).expect("later");
        assert!(ids(&notices).is_empty() && ids(&open(YES)).is_empty());
    }

    #[test]
    fn a_notice_holds_new_live_orders_at_the_brokers_it_names_until_it_is_lifted() {
        let dir = tempfile::tempdir().expect("folder");
        let open = |proved| SafetyNotices::open_with(dir.path().to_path_buf(), "0.2.0", proved);
        let notices = open(YES);
        let file = saved(
            2,
            &json!([
                {"id": "warns", "text": "Careful."},
                {"id": "older", "text": "Before.", "below": "0.2.0", "holds_live": ["dhan"]},
                {"id": "lots", "text": "Lots are wrong.", "holds_live": ["upstox", "kotakneo"]},
            ]),
        );
        assert_eq!(notices.holds_live("upstox"), None);
        notices.keep(&file, YES).expect("kept");
        let told = "Lots are wrong. New Live orders at Upstox and Kotak Neo are on hold until \
                    FlintTrade lifts this. You can still close positions and cancel orders.";
        for there in [&notices, &open(YES)] {
            for broker in ["upstox", "kotakneo"] {
                assert_eq!(there.holds_live(broker).as_deref(), Some(told));
            }
            for broker in ["dhan", "zerodha", ""] {
                assert_eq!(there.holds_live(broker), None, "{broker}");
            }
            assert_eq!(there.here()[0].text, "Careful.");
            assert_eq!(there.here()[1].text, told);
        }
        // Not proved: nothing is held.
        assert_eq!(open(NO).holds_live("upstox"), None);
        notices.keep(&saved(3, &json!([])), YES).expect("lifted");
        assert_eq!(notices.holds_live("upstox"), None);
    }

    #[test]
    fn a_file_without_a_proof_changes_nothing() {
        let dir = tempfile::tempdir().expect("folder");
        let notices = SafetyNotices::open_with(dir.path().to_path_buf(), "0.2.0", proved);
        let false_one = saved(9, &json!([{"id": "false", "text": "Sell everything."}]));
        let refused = notices.keep(&false_one, proved);
        assert!(matches!(refused, Err(NoticesError::NotProved)));
        assert!(ids(&notices).is_empty() && !dir.path().join(state::NOTICES).exists());
    }

    /// The file that is published from here on must be one this can read.
    #[test]
    fn the_repositorys_own_file_is_well_made() {
        let text = include_str!("../data/safety-notices.json");
        let file: File = serde_json::from_str(text).expect("a file this reads");
        assert!(file.number > 0);
        let raw: serde_json::Value = serde_json::from_str(text).expect("JSON");
        let mut seen = std::collections::BTreeSet::new();
        for (notice, raw) in file
            .notices
            .iter()
            .zip(raw["notices"].as_array().expect("a list"))
        {
            assert!(seen.insert(&notice.id), "{} is there twice", notice.id);
            let words = notice.text.chars().count();
            assert!((1..=MOST_WORDS).contains(&words), "{}", notice.id);
            for name in raw.as_object().expect("an object").keys() {
                assert!(["id", "text", "from", "below", "holds_live"].contains(&name.as_str()));
            }
            for broker in &notice.holds_live {
                assert!(named(broker).is_some(), "{broker} is not a broker's code");
            }
        }
    }
}
