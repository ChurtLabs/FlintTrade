//! Newer order rules and charges, without a new version of FlintTrade.
//!
//! When a change to the tables is merged, a workflow of the repository packs
//! them into one numbered file and GitHub signs where it was made.
//! [`RuleUpdates::look`] fetches that file and keeps it if its proof holds,
//! its number is higher than that of the tables in use, and this version can
//! use every table in it. [`RuleUpdates::start`] checks all of that again and
//! uses it from the next start, so the rules never change under an open order.
//! When anything is wrong the built-in tables stay.

use std::path::PathBuf;
use std::time::Duration;

use flinttrade_core::orders::rule_files::{Published, RuleFiles, built_in_number};
use flinttrade_core::repository;
use flinttrade_store::Workspace;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use time::OffsetDateTime;

use crate::helper;
use crate::proof::{self, Source};
use crate::state;
use crate::updates::{EVERY, MOST_TEXT, client, make_dir, read_all};

/// The branch the workflow puts the newest set on.
const BRANCH: &str = "rule-files";
const PACK: &str = "rules.json";
const PROOF: &str = "rules.sigstore.json";

/// The only place a set may come from.
fn made_by() -> Source<'static> {
    Source {
        repository: repository::id(),
        workflow: ".github/workflows/rule-files.yml",
        git_ref: "refs/heads/main",
    }
}

/// Newer rules and charges could not be fetched or used.
#[derive(Debug, thiserror::Error)]
pub enum RulesError {
    /// GitHub could not be reached, or answered with something else.
    #[error("the newer rules and charges could not be fetched: {0}")]
    Fetch(String),
    /// Not made by FlintTrade's repository, or changed since.
    #[error("the newer rules and charges are not proved to be FlintTrade's")]
    NotProved,
    /// This version does not understand them.
    #[error("the newer rules and charges need a newer FlintTrade: {0}")]
    NeedsNewerVersion(String),
    /// Something read a table first.
    #[error("the rules and charges were already in use")]
    TooLate,
    /// A file could not be written.
    #[error("{0}")]
    Files(#[from] std::io::Error),
}

type Result<T> = std::result::Result<T, RulesError>;

/// What the updates folder holds.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Saved {
    /// When GitHub was last asked.
    #[serde(with = "time::serde::rfc3339::option")]
    seen: Option<OffsetDateTime>,
    pack: String,
    proof: String,
    /// The number of a set that needs a newer FlintTrade.
    too_new: Option<u32>,
}

/// Which rules and charges there are, for the screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Standing {
    /// The set in use.
    pub in_use: u32,
    /// The set that is used from the next start.
    pub from_next_start: Option<u32>,
    /// Whether newer rules and charges wait for a newer FlintTrade.
    pub needs_newer_version: bool,
}

/// The order rules and charges of one workspace's FlintTrade.
#[derive(Debug, Clone)]
pub struct RuleUpdates {
    dir: PathBuf,
    in_use: u32,
}

impl RuleUpdates {
    /// Uses the newest tables there are: the saved ones if they are newer than
    /// the built-in ones and still hold, else the built-in ones. Call it once,
    /// before anything reads a rule or a charge. The error, if any, is why
    /// saved tables were passed over.
    #[must_use]
    pub fn start(workspace: &Workspace) -> (Self, Option<RulesError>) {
        let dir = workspace.updates_dir();
        let built_in = built_in_number().unwrap_or_default();
        let saved: Option<Saved> = state::read(&dir, state::RULES);
        let (in_use, passed_over) = match saved
            .filter(|saved| !saved.pack.is_empty())
            .map(|saved| usable(&saved.pack, &saved.proof, proved))
        {
            Some(Ok((number, files))) if number > built_in => match files.use_from_now() {
                Ok(()) => (number, None),
                Err(_) => (built_in, Some(RulesError::TooLate)),
            },
            Some(Err(error)) => (built_in, Some(error)),
            _ => (built_in, None),
        };
        (Self { dir, in_use }, passed_over)
    }

    /// Whether it is a day since GitHub was last asked.
    #[must_use]
    pub fn is_due(&self, now: OffsetDateTime) -> bool {
        self.saved()
            .seen
            .is_none_or(|seen| now - seen >= EVERY || seen > now)
    }

    /// Asks GitHub for a newer set and keeps it for the next start.
    ///
    /// # Errors
    ///
    /// When it cannot be fetched or used. What was saved stays.
    pub async fn look(&self) -> Result<()> {
        let fetched = match fetch(PROOF).await? {
            Some(proof) => fetch(PACK).await?.map(|pack| (pack, proof)),
            None => None,
        };
        let (saved, refused) = self.take(fetched, proved, OffsetDateTime::now_utc());
        make_dir(&self.dir)?;
        state::write(&self.dir, state::RULES, &saved)?;
        refused.map_or(Ok(()), Err)
    }

    /// What to save after GitHub answered, and why its set was not taken.
    fn take(
        &self,
        fetched: Option<(String, String)>,
        proved: Proved,
        now: OffsetDateTime,
    ) -> (Saved, Option<RulesError>) {
        let mut saved = self.saved();
        let Some((pack, proof)) = fetched else {
            // Nothing is published yet.
            saved.seen = Some(now);
            return (saved, None);
        };
        match usable(&pack, &proof, proved) {
            Ok((number, _)) => {
                saved.seen = Some(now);
                saved.too_new = None;
                if number > self.newest(&saved, proved) {
                    saved.pack = pack;
                    saved.proof = proof;
                }
                (saved, None)
            }
            Err(error) => {
                if matches!(error, RulesError::NeedsNewerVersion(_)) {
                    saved.seen = Some(now);
                    saved.too_new = Some(number_of(&pack));
                }
                // A set that is not proved may be two files from either side
                // of a change: ask again soon.
                (saved, Some(error))
            }
        }
    }

    /// Which rules and charges there are.
    #[must_use]
    pub fn standing(&self) -> Standing {
        self.standing_with(proved)
    }

    fn standing_with(&self, proved: Proved) -> Standing {
        let saved = self.saved();
        let newest = self.newest(&saved, proved);
        Standing {
            in_use: self.in_use,
            from_next_start: (newest > self.in_use).then_some(newest),
            needs_newer_version: saved.too_new.is_some_and(|number| number > newest),
        }
    }

    /// The highest number of the set in use and the saved one.
    fn newest(&self, saved: &Saved, proved: Proved) -> u32 {
        usable(&saved.pack, &saved.proof, proved)
            .map_or(self.in_use, |(number, _)| number.max(self.in_use))
    }

    fn saved(&self) -> Saved {
        state::read(&self.dir, state::RULES).unwrap_or_default()
    }
}

/// Whether the second text proves the first.
type Proved = fn(&str, &str) -> bool;

/// The keys are the ones this version was built with, at the start as well as
/// after a download, so that a set is never kept that the next start refuses.
fn proved(pack: &str, bundle: &str) -> bool {
    let mut hasher = Sha256::new();
    hasher.update(pack);
    proof::built_in_keys()
        .and_then(|keys| proof::check(&keys, bundle, &helper::hex(hasher), made_by()))
        .is_ok()
}

fn usable(pack: &str, bundle: &str, proved: Proved) -> Result<(u32, RuleFiles)> {
    // Before anything in it is read.
    if !proved(pack, bundle) {
        return Err(RulesError::NotProved);
    }
    let needs_newer = |error: String| RulesError::NeedsNewerVersion(error);
    let published: Published =
        serde_json::from_str(pack).map_err(|error| needs_newer(error.to_string()))?;
    let files = RuleFiles::new(published.files).map_err(|error| needs_newer(error.to_string()))?;
    Ok((published.number, files))
}

/// The number of a proved set, whatever else is in it.
fn number_of(pack: &str) -> u32 {
    #[derive(Deserialize)]
    struct Number {
        number: u32,
    }
    serde_json::from_str::<Number>(pack).map_or(u32::MAX, |set| set.number)
}

/// One published file, or `None` when nothing is published.
async fn fetch(name: &str) -> Result<Option<String>> {
    let failed = |error: String| RulesError::Fetch(error);
    let answer = client(Duration::from_secs(60))
        .map_err(|error| failed(error.to_string()))?
        .get(format!(
            "https://raw.githubusercontent.com/{}/{BRANCH}/{name}",
            repository::slug()
        ))
        .send()
        .await
        .map_err(|error| failed(error.to_string()))?;
    if answer.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let answer = answer
        .error_for_status()
        .map_err(|error| failed(error.to_string()))?;
    let mut body = Vec::new();
    read_all(answer, MOST_TEXT, |part| {
        body.extend_from_slice(part);
        Ok(())
    })
    .await
    .map_err(|error| failed(error.to_string()))?;
    String::from_utf8(body)
        .map(Some)
        .map_err(|error| failed(error.to_string()))
}

#[cfg(test)]
mod tests {
    use flinttrade_core::orders::rule_files::{NAMES, built_in};
    use serde_json::json;
    use time::macros::datetime;

    use super::*;

    const NOW: OffsetDateTime = datetime!(2026-12-29 12:00 UTC);
    const YES: Proved = |_, _| true;

    fn set(number: u32) -> (String, String) {
        let files: serde_json::Map<_, _> = NAMES
            .iter()
            .map(|name| ((*name).to_owned(), json!(built_in(name))))
            .collect();
        let pack = json!({"number": number, "files": files}).to_string();
        (pack, "proof".to_owned())
    }

    fn rules(dir: &tempfile::TempDir) -> RuleUpdates {
        RuleUpdates {
            dir: dir.path().to_path_buf(),
            in_use: 5,
        }
    }

    fn keep(rules: &RuleUpdates, saved: &Saved) {
        state::write(&rules.dir, state::RULES, saved).expect("write");
    }

    #[test]
    fn a_newer_set_waits_for_the_next_start() {
        let dir = tempfile::tempdir().expect("folder");
        let rules = rules(&dir);
        assert!(rules.is_due(NOW));
        let (saved, refused) = rules.take(Some(set(6)), YES, NOW);
        assert!(refused.is_none());
        keep(&rules, &saved);
        assert!(!rules.is_due(NOW + Duration::from_secs(3600)));
        assert!(rules.is_due(NOW + EVERY));
        let standing = rules.standing_with(YES);
        assert_eq!((standing.in_use, standing.from_next_start), (5, Some(6)));
        // An older one, with a proof that still holds, does not replace it.
        let (saved, _) = rules.take(Some(set(4)), YES, NOW);
        assert_eq!(number_of(&saved.pack), 6);
    }

    #[test]
    fn a_set_no_newer_than_the_one_in_use_is_not_kept() {
        let dir = tempfile::tempdir().expect("folder");
        for number in [4, 5] {
            let (saved, refused) = rules(&dir).take(Some(set(number)), YES, NOW);
            assert!(refused.is_none() && saved.pack.is_empty());
            assert_eq!(saved.seen, Some(NOW));
        }
    }

    #[test]
    fn a_set_without_a_proof_is_not_kept_and_is_asked_for_again() {
        let dir = tempfile::tempdir().expect("folder");
        let rules = rules(&dir);
        let (saved, refused) = rules.take(Some(set(6)), proved, NOW);
        assert!(matches!(refused, Some(RulesError::NotProved)));
        assert!(saved.pack.is_empty() && saved.seen.is_none());
        // A real proof of another repository's file is none either.
        let other = include_str!("../tests/fixtures/github-proof.sigstore.json");
        assert!(!proved(&set(6).0, other));
        // Changed on this computer after it was saved.
        let (saved, _) = rules.take(Some(set(6)), YES, NOW);
        keep(&rules, &saved);
        assert_eq!(rules.standing().from_next_start, None);
    }

    #[test]
    fn a_set_this_version_cannot_use_asks_for_a_newer_version() {
        let dir = tempfile::tempdir().expect("folder");
        let rules = rules(&dir);
        let (saved, _) = rules.take(Some(set(6)), YES, NOW);
        keep(&rules, &saved);
        let strange = json!({"number": 7, "files": {}}).to_string();
        let (saved, refused) = rules.take(Some((strange, String::new())), YES, NOW);
        assert!(matches!(refused, Some(RulesError::NeedsNewerVersion(_))));
        keep(&rules, &saved);
        let standing = rules.standing_with(YES);
        assert_eq!(standing.from_next_start, Some(6));
        assert!(standing.needs_newer_version);
    }

    #[test]
    fn nothing_published_yet_is_no_error() {
        let dir = tempfile::tempdir().expect("folder");
        let (saved, refused) = rules(&dir).take(None, YES, NOW);
        assert!(refused.is_none() && saved.pack.is_empty());
        assert_eq!(saved.seen, Some(NOW));
    }

    #[test]
    fn a_first_start_uses_the_built_in_tables() {
        let dir = tempfile::tempdir().expect("folder");
        let workspace = Workspace::at(dir.path()).expect("workspace");
        let (rules, passed_over) = RuleUpdates::start(&workspace);
        assert!(passed_over.is_none());
        assert_eq!(Some(rules.standing().in_use), built_in_number().ok());
    }
}
