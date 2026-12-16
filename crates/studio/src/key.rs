//! Studio's API keys.
//!
//! Studio mints keys that start `sk-unsloth-` and are sent as
//! `Authorization: Bearer <key>`. At the pinned commit a Studio key carries
//! no scope: Studio does not limit a key to chat. FlintTrade still keeps two
//! keys with separate roles, minted under separate names so either can be
//! revoked alone: the Assistant's key, which the client lets reach only
//! health, the model list, chat and the inference status, and the engine's
//! key, which also loads and unloads models and trains. The split is
//! FlintTrade's own guard, enforced in [`crate::client`], so the Assistant's
//! code path can never build a training or loading request; it is not a
//! limit Studio enforces.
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
    /// The name the key is minted under in Studio (`POST /api/auth/api-keys`
    /// takes a name and an optional expiry), so Studio's key list shows which
    /// is which and either can be revoked alone.
    #[must_use]
    pub const fn key_name(self) -> &'static str {
        match self {
            Self::Inference => "flinttrade-assistant",
            Self::Full => "flinttrade-engine",
        }
    }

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
    /// Takes a key Studio minted, for the role `access`.
    ///
    /// # Errors
    ///
    /// [`KeyRefused`] when the text is not a Studio key.
    pub fn new(text: String, access: Access) -> Result<Self, KeyRefused> {
        let Some(rest) = text.strip_prefix(KEY_PREFIX) else {
            return Err(KeyRefused::NotAStudioKey);
        };
        let tidy = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
        if rest.is_empty() || !rest.bytes().all(tidy) {
            return Err(KeyRefused::Malformed);
        }
        Ok(Self { text, access })
    }

    /// The key's role.
    #[must_use]
    pub const fn access(&self) -> Access {
        self.access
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
        assert_eq!(Access::Inference.key_name(), "flinttrade-assistant");
        assert_eq!(Access::Full.key_name(), "flinttrade-engine");
    }
}
