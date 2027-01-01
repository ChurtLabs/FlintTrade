//! Small files that FlintTrade's repository publishes on a branch of their
//! own, each beside GitHub's proof of the workflow that made it.

use std::time::Duration;

use flinttrade_core::repository;
use reqwest::StatusCode;
use sha2::{Digest as _, Sha256};

use crate::helper;
use crate::proof::{self, Source};
use crate::updates::{MOST_TEXT, client, read_all};

/// Whether `bundle` proves that `workflow`, run on main, made `text`.
///
/// The keys are the ones this version was built with, at the start as well as
/// after a download, so that a file is never kept that the next start refuses.
pub(crate) fn proved(text: &str, bundle: &str, workflow: &str) -> bool {
    let made_by = Source {
        repository: repository::id(),
        workflow,
        git_ref: "refs/heads/main",
    };
    let mut hasher = Sha256::new();
    hasher.update(text);
    proof::built_in_keys()
        .and_then(|keys| proof::check(&keys, bundle, &helper::hex(hasher), made_by))
        .is_ok()
}

/// One published file, or `None` when nothing is published.
pub(crate) async fn fetch(branch: &str, name: &str) -> Result<Option<String>, String> {
    let answer = client(Duration::from_secs(60))
        .map_err(|error| error.to_string())?
        .get(format!(
            "https://raw.githubusercontent.com/{}/{branch}/{name}",
            repository::slug()
        ))
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if answer.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let answer = answer
        .error_for_status()
        .map_err(|error| error.to_string())?;
    let mut body = Vec::new();
    read_all(answer, MOST_TEXT, |part| {
        body.extend_from_slice(part);
        Ok(())
    })
    .await
    .map_err(|error| error.to_string())?;
    String::from_utf8(body)
        .map(Some)
        .map_err(|error| error.to_string())
}
