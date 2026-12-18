//! The Unsloth commits FlintTrade installs.
//!
//! FlintTrade installs one exact Unsloth commit and the unsloth-zoo commit
//! that went with it, never a branch, so every install runs the routes this
//! crate's types were written from. Moving the pin is a reviewed change:
//! update these constants, re-check the fixtures in `tests/fixtures` against
//! the new source and update `UNSLOTH_PIN` in the Python training jobs in
//! the same change (a test compares them).
//!
//! The Python packages are pinned too, by FlintTrade's own hashed lock in
//! `crates/studio/locks` (see [`crate::lock`]): the lock's date and the uv it
//! was compiled with are here, and a test checks that every lock file says
//! the same. Moving any pin here means compiling the locks again
//! (`crates/studio/locks/README.md`).

/// Where Unsloth's source is fetched from.
pub const UNSLOTH_REPO: &str = "https://github.com/unslothai/unsloth.git";

/// The pinned Unsloth commit: release 2026.10.2, committed 8 Oct 2026.
pub const UNSLOTH_COMMIT: &str = "3e7898659344873423a9a09438c80d51bc056655";

/// The Unsloth release at [`UNSLOTH_COMMIT`].
pub const UNSLOTH_VERSION: &str = "2026.10.2";

/// The unsloth-zoo commit, as a literal, so [`UNSLOTH_ZOO_REQUIREMENT`] can
/// be built from it at compile time.
macro_rules! zoo_commit {
    () => {
        "c43ec61ab74872a82fd4ba1565877de82d4c7128"
    };
}

/// The unsloth-zoo commit installed with it: the last one on unsloth-zoo's
/// main before [`UNSLOTH_COMMIT`]. The pinned `install.sh` takes it through
/// `UNSLOTH_ZOO_REF`; without that it would install unsloth-zoo's main. The
/// pinned `install.ps1` does not read `UNSLOTH_ZOO_REF`, so on Windows the
/// plan steers it with [`UNSLOTH_ZOO_REQUIREMENT`] as a uv override and then
/// installs this commit itself (see [`crate::install`]).
pub const UNSLOTH_ZOO_COMMIT: &str = zoo_commit!();
pub(crate) use zoo_commit;

/// [`UNSLOTH_ZOO_REQUIREMENT`], as a literal for `concat!`.
macro_rules! zoo_requirement {
    () => {
        concat!(
            "unsloth-zoo @ git+https://github.com/unslothai/unsloth-zoo@",
            $crate::pin::zoo_commit!()
        )
    };
}
pub(crate) use zoo_requirement;

/// unsloth-zoo at [`UNSLOTH_ZOO_COMMIT`], as a requirement: the same git URL
/// the pinned installers overlay, with the commit after `@`.
pub const UNSLOTH_ZOO_REQUIREMENT: &str = zoo_requirement!();

/// The Diffusers main commit the pinned installer puts over the Diffusers
/// release (`studio/backend/requirements/diffusers-main.txt` at
/// [`UNSLOTH_COMMIT`]). It is the one Diffusers the lock check accepts.
pub const DIFFUSERS_MAIN_COMMIT: &str = "80c7ed262aeffbeb43ef13ae04baeb9b84515a69";

/// The cutoff the locks were compiled at: no file uploaded to PyPI after it
/// is in a lock. The install runs the pinned installer with
/// `UV_EXCLUDE_NEWER` set to it, so the installer resolves to the lock's
/// versions too.
pub const STUDIO_LOCK_EXCLUDE_NEWER: &str = "2026-12-15T00:00:00Z";

/// The uv the locks were compiled with: the one the pinned installer
/// downloads (`UV_PINNED_VERSION` in its `install.sh`).
pub const STUDIO_LOCK_UV_VERSION: &str = "0.12.1";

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
        assert!(is_commit_id(DIFFUSERS_MAIN_COMMIT));
        assert!(!is_commit_id("main"));
        assert!(!is_commit_id("3E7898659344873423A9A09438C80D51BC056655"));
        assert!(!is_commit_id(&UNSLOTH_COMMIT[..39]));
    }

    #[test]
    fn the_zoo_requirement_names_the_pinned_commit() {
        assert_eq!(
            UNSLOTH_ZOO_REQUIREMENT,
            format!(
                "unsloth-zoo @ git+https://github.com/unslothai/unsloth-zoo@{UNSLOTH_ZOO_COMMIT}"
            )
        );
    }

    #[test]
    fn the_lock_date_is_a_utc_midnight_and_the_uv_an_exact_version() {
        let date = STUDIO_LOCK_EXCLUDE_NEWER;
        assert_eq!(date.len(), 20, "{date}");
        assert!(date.ends_with("T00:00:00Z"), "{date}");
        let day: Vec<&str> = date[..10].split('-').collect();
        assert_eq!(day.len(), 3);
        assert!(day.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit())));
        let (month, mday): (u32, u32) = (day[1].parse().unwrap(), day[2].parse().unwrap());
        assert!((1..=12).contains(&month) && (1..=31).contains(&mday));
        // The lock is newer than the pinned release.
        assert!(date > "2026-10-08", "{date}");
        let parts: Vec<&str> = STUDIO_LOCK_UV_VERSION.split('.').collect();
        assert_eq!(parts.len(), 3);
        assert!(
            parts
                .iter()
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        );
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
