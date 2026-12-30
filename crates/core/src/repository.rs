//! Where FlintTrade's repository is, read from the one definition that the
//! Python and web code use too.

use std::sync::LazyLock;

use serde::Deserialize;

const DEFINITION: &str = include_str!("../../../packages/core/design-system/src/repository.json");

#[derive(Deserialize)]
struct Definition {
    name: String,
    id: u64,
    canonical_owner: String,
}

static REPOSITORY: LazyLock<Definition> = LazyLock::new(|| {
    serde_json::from_str(DEFINITION).expect("repository.json is checked by this module's test")
});

/// GitHub's number for the repository, which outlives a rename.
#[must_use]
pub fn id() -> u64 {
    REPOSITORY.id
}

/// The repository's `<owner>/<name>` on GitHub.
#[must_use]
pub fn slug() -> String {
    format!("{}/{}", REPOSITORY.canonical_owner, REPOSITORY.name)
}

/// The repository's page on GitHub, with no slash at the end.
#[must_use]
pub fn url() -> String {
    format!("https://github.com/{}", slug())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_definition_can_be_read() {
        assert!(id() > 0);
        let slug = slug();
        let (owner, name) = slug.split_once('/').expect("a slash");
        assert!(!owner.is_empty() && !name.is_empty() && !name.contains('/'));
        assert_eq!(url(), format!("https://github.com/{slug}"));
    }
}
