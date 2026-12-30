//! GitHub's proof of where an installer was built.
//!
//! GitHub signs, with a certificate that lives for minutes, a statement that
//! holds the installer's SHA-256, and records it in Sigstore's public log. The
//! certificate names the repository, the workflow file and the tag. So a file
//! swapped on the release page, a build from a fork, another workflow's build
//! and an older version under a newer name are all refused.

use std::path::Path;
use std::time::Duration;

use sigstore_trust_root::{SIGSTORE_PRODUCTION_TRUSTED_ROOT, TrustedRoot, TufConfig};
use sigstore_types::{Bundle, Sha256Hash};
use sigstore_verify::{VerificationPolicy, Verifier};

const GITHUB: &str = "https://token.actions.githubusercontent.com";
/// How long the trusted keys may take to refresh.
const REFRESH: Duration = Duration::from_secs(20);

/// An installer without a proof that holds.
#[derive(Debug, thiserror::Error)]
pub enum ProofError {
    /// The signature, the log entry or the installer's hash does not hold.
    #[error("the installer's proof does not hold: {0}")]
    NotProved(String),
    /// Proved, but built somewhere else.
    #[error("the installer was not built by FlintTrade's release: its {0} is wrong")]
    Elsewhere(&'static str),
}

/// Where a genuine installer is built.
#[derive(Debug, Clone, Copy)]
pub struct Source<'a> {
    /// GitHub's number for the repository, which outlives a rename.
    pub repository: u64,
    /// The workflow file, from the repository's top folder.
    pub workflow: &'a str,
    /// The full ref it ran on, such as `refs/tags/v0.2.0`.
    pub git_ref: &'a str,
}

/// The keys to trust: the current ones, or if they cannot be fetched, those
/// this version was built with. Both are signed by Sigstore.
///
/// # Errors
///
/// When even the built-in keys cannot be read.
pub async fn trusted_keys(cache: &Path) -> Result<TrustedRoot, ProofError> {
    let config = TufConfig::production().with_cache_dir(cache.to_path_buf());
    if let Ok(Ok(root)) = tokio::time::timeout(REFRESH, TrustedRoot::from_tuf(config)).await {
        return Ok(root);
    }
    built_in_keys()
}

/// The keys this version was built with.
///
/// # Errors
///
/// When they cannot be read.
pub fn built_in_keys() -> Result<TrustedRoot, ProofError> {
    TrustedRoot::from_json(SIGSTORE_PRODUCTION_TRUSTED_ROOT).map_err(not_proved)
}

/// Check that `bundle` proves the file with this SHA-256 was built by
/// `source`.
///
/// # Errors
///
/// When it does not.
pub fn check(
    keys: &TrustedRoot,
    bundle: &str,
    sha256: &str,
    source: Source<'_>,
) -> Result<(), ProofError> {
    let bundle = Bundle::from_json(bundle).map_err(not_proved)?;
    let digest = Sha256Hash::from_hex(sha256).map_err(not_proved)?;
    // Any workflow on GitHub for now; which one is settled below, from the
    // same verified certificate.
    let policy = VerificationPolicy::any_identity().require_issuer(GITHUB);
    let verified = Verifier::new(keys)
        .and_then(|verifier| verifier.verify(digest, &bundle, &policy))
        .map_err(not_proved)?;
    if !(verified.certificate_verified() && verified.sct_verified() && verified.tlog_verified()) {
        return Err(ProofError::NotProved("a check was left out".to_owned()));
    }
    let claims = &verified
        .certificate()
        .ok_or_else(|| ProofError::NotProved("it has no certificate".to_owned()))?
        .ci_claims;

    let is = |claim: &Option<String>, wanted: &str| claim.as_deref() == Some(wanted);
    let repository = source.repository.to_string();
    if !is(&claims.source_repository_identifier, &repository) {
        return Err(ProofError::Elsewhere("repository"));
    }
    if !is(&claims.source_repository_ref, source.git_ref) {
        return Err(ProofError::Elsewhere("version"));
    }
    if !is(&claims.runner_environment, "github-hosted") {
        return Err(ProofError::Elsewhere("build machine"));
    }
    // `https://github.com/<owner>/<name>/<workflow>@<ref>`, for the workflow
    // that signed and the one that ran. The owner and name follow a rename, so
    // they are taken from the claim whose number was just checked.
    let wanted = claims
        .source_repository_uri
        .as_deref()
        .map(|uri| format!("{uri}/{}@{}", source.workflow, source.git_ref))
        .ok_or(ProofError::Elsewhere("repository"))?;
    if !is(&claims.build_signer_uri, &wanted) || !is(&claims.build_config_uri, &wanted) {
        return Err(ProofError::Elsewhere("workflow"));
    }
    Ok(())
}

#[expect(clippy::needless_pass_by_value, reason = "passed to map_err")]
fn not_proved(error: impl ToString) -> ProofError {
    ProofError::NotProved(error.to_string())
}
