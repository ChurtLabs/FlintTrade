//! The Unsloth commits FlintTrade installs.
//!
//! FlintTrade installs one exact Unsloth commit and the unsloth-zoo commit
//! that went with it, never a branch, so every install runs the routes this
//! crate's types were written from. Moving the pin is a reviewed change:
//! update these constants, re-check the fixtures in `tests/fixtures` against
//! the new source and update `UNSLOTH_PIN` in the Python training jobs in
//! the same change (a test compares them).

/// Where Unsloth's source is fetched from.
pub const UNSLOTH_REPO: &str = "https://github.com/unslothai/unsloth.git";

/// The pinned Unsloth commit: release 2026.10.2, committed 8 Oct 2026.
pub const UNSLOTH_COMMIT: &str = "3e7898659344873423a9a09438c80d51bc056655";

/// The Unsloth release at [`UNSLOTH_COMMIT`].
pub const UNSLOTH_VERSION: &str = "2026.10.2";

/// The unsloth-zoo commit installed with it: the last one on unsloth-zoo's
/// main before [`UNSLOTH_COMMIT`]. The pinned installer takes it through
/// `UNSLOTH_ZOO_REF`; without that it would install unsloth-zoo's main.
pub const UNSLOTH_ZOO_COMMIT: &str = "c43ec61ab74872a82fd4ba1565877de82d4c7128";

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
        assert!(is_commit_id(UNSLOTH_ZOO_COMMIT));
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
