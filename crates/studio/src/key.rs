//! Studio's API keys.
//!
//! The user makes a key in Studio's own interface and types it into
//! FlintTrade. Studio's keys start `sk-unsloth-` and are sent as
//! `Authorization: Bearer <key>`. At the pinned commit a Studio key carries
//! no scope: Studio does not limit a key to chat, so the one key the user
//! gives reaches everything their Studio account can do.
//!
//! FlintTrade still gives each of its own code paths a role: the
//! Assistant's, which the client lets reach only health, the model list,
//! chat and the inference status, and the engine's, which also loads and
//! unloads models and trains. The desk holds the user's one key under both
//! roles ([`ApiKey::for_access`]) and hands the Assistant only the first, so
//! the Assistant's code path can never build a training or loading request.
//! That is FlintTrade's own guard, enforced in [`crate::client`]; it is not
//! a limit Studio enforces.
//!
//! An [`ApiKey`] never prints: its `Debug` says only its role, it has no
//! `Display`, no `Serialize` and no way to read it back but [`ApiKey::bearer`],
//! and its text is overwritten when it is dropped.

use std::fmt;

/// What every Studio key starts with.
pub const KEY_PREFIX: &str = "sk-unsloth-";

/// Which routes FlintTrade lets a key reach (FlintTrade's rule, not
/// Studio's).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Access {
    /// The Assistant's key: health, the model list, chat and the inference
    /// status.
    Inference,
    /// The engine's key: also loading and unloading models, and training.
    Full,
}

impl Access {
    /// Whether a key with this role may make a request that needs `needed`.
    #[must_use]
    pub const fn allows(self, needed: Self) -> bool {
        matches!(
            (self, needed),
            (Self::Full, _) | (Self::Inference, Self::Inference)
        )
    }
}

/// Why a key's text was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyRefused {
    /// It does not start with `sk-unsloth-`.
    NotAStudioKey,
    /// Nothing follows the prefix, or the rest is not letters, digits, `-`
    /// and `_` (anything else could not go in a header safely).
    Malformed,
}

/// One Studio API key and its role.
pub struct ApiKey {
    text: String,
    access: Access,
}

impl ApiKey {
    /// Takes a key made in Studio, for the role `access`.
    ///
    /// # Errors
    ///
    /// [`KeyRefused`] when the text is not a Studio key. The refused text
    /// is wiped before this returns.
    pub fn new(text: String, access: Access) -> Result<Self, KeyRefused> {
        let tidy = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
        let refused = match text.strip_prefix(KEY_PREFIX) {
            None => Some(KeyRefused::NotAStudioKey),
            Some(rest) if rest.is_empty() || !rest.bytes().all(tidy) => Some(KeyRefused::Malformed),
            Some(_) => None,
        };
        // Held as a key from here, so a refused text is wiped on drop too.
        let key = Self { text, access };
        refused.map_or(Ok(key), Err)
    }

    /// The key's role.
    #[must_use]
    pub const fn access(&self) -> Access {
        self.access
    }

    /// The same key under the role `access`: the desk holds the user's one
    /// key once for the Assistant and once for the engine. The copy is wiped
    /// when dropped too.
    #[must_use]
    pub fn for_access(&self, access: Access) -> Self {
        Self {
            text: self.text.clone(),
            access,
        }
    }

    /// The `Authorization` header's value. The caller sends it and drops it;
    /// it is never written to a log.
    #[must_use]
    pub fn bearer(&self) -> String {
        format!("Bearer {}", self.text)
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiKey")
            .field("access", &self.access)
            .finish_non_exhaustive()
    }
}

impl Drop for ApiKey {
    fn drop(&mut self) {
        let mut bytes = std::mem::take(&mut self.text).into_bytes();
        bytes.fill(0);
        std::hint::black_box(&bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_never_prints() {
        let key = ApiKey::new("sk-unsloth-abc123_XYZ-9".to_owned(), Access::Inference).unwrap();
        let shown = format!("{key:?}");
        assert!(!shown.contains("abc123"), "Debug shows the key");
        assert!(shown.contains("Inference"));
        assert_eq!(key.bearer(), "Bearer sk-unsloth-abc123_XYZ-9");
    }

    #[test]
    fn only_studio_keys_are_taken() {
        assert_eq!(
            ApiKey::new("sk-other-abc".to_owned(), Access::Full).unwrap_err(),
            KeyRefused::NotAStudioKey
        );
        for bad in [
            "sk-unsloth-",
            "sk-unsloth-a b",
            "sk-unsloth-a\r\nX: y",
            "sk-unsloth-é",
        ] {
            assert_eq!(
                ApiKey::new(bad.to_owned(), Access::Full).unwrap_err(),
                KeyRefused::Malformed,
                "{bad:?}"
            );
        }
    }

    #[test]
    fn an_inference_key_reaches_only_inference_routes() {
        assert!(Access::Inference.allows(Access::Inference));
        assert!(!Access::Inference.allows(Access::Full));
        assert!(Access::Full.allows(Access::Inference));
        assert!(Access::Full.allows(Access::Full));
    }

    #[test]
    fn one_key_is_held_under_both_roles() {
        let typed = ApiKey::new("sk-unsloth-typed01".to_owned(), Access::Full).unwrap();
        let assistant = typed.for_access(Access::Inference);
        assert_eq!(assistant.access(), Access::Inference);
        assert_eq!(assistant.bearer(), typed.bearer());
        assert!(!format!("{assistant:?}").contains("typed01"));
    }
}
