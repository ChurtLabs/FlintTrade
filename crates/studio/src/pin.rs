//! The Unsloth commit FlintTrade's Studio client is written for.
//!
//! FlintTrade does not install Studio: the user installs and runs it with
//! Studio's own installer. The routes and answers in [`crate::api`] and
//! [`crate::client`] were written from one exact Unsloth commit, and the
//! contract tests check them against fixtures from that commit's source.
//! The desk shows this release so the user can tell whether their Studio is
//! the one FlintTrade was checked against. Moving the pin is a reviewed
//! change: update these constants, re-check the fixtures in `tests/fixtures`
//! against the new source and update `UNSLOTH_PIN` in the Python training
//! jobs in the same change (a test compares them).

/// The pinned Unsloth commit: release 2026.10.2, committed 8 Oct 2026.
pub const UNSLOTH_COMMIT: &str = "3e7898659344873423a9a09438c80d51bc056655";

/// The Unsloth release at [`UNSLOTH_COMMIT`].
pub const UNSLOTH_VERSION: &str = "2026.10.2";

/// Whether `text` is a full 40-character lowercase commit id.
#[must_use]
pub fn is_commit_id(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pins_are_full_commit_ids() {
        assert!(is_commit_id(UNSLOTH_COMMIT));
        assert!(!is_commit_id("main"));
        assert!(!is_commit_id("3E7898659344873423A9A09438C80D51BC056655"));
        assert!(!is_commit_id(&UNSLOTH_COMMIT[..39]));
    }

    #[test]
    fn the_python_training_jobs_use_the_same_commit() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packages/core/core/src/flinttrade_core/training_jobs.py"
        );
        let source = std::fs::read_to_string(path).expect("training_jobs.py is in the repository");
        let wanted = format!("UNSLOTH_PIN = \"{UNSLOTH_COMMIT}\"");
        assert!(
            source.contains(&wanted),
            "UNSLOTH_PIN in training_jobs.py differs from pin::UNSLOTH_COMMIT"
        );
    }
}
