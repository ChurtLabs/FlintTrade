//! Studio's API keys.
//!
//! Studio mints keys that start `sk-unsloth-` and are sent as
//! `Authorization: Bearer <key>`. A key is minted with one of two scopes:
//! `inference`, which reaches chat and the model list, or `full`, which also
//! reaches loading models and training. FlintTrade keeps one key of each and
//! uses the narrower one wherever it will do, so the Assistant's key can never
//! start or stop a training run.
//!
//! An [`ApiKey`] never prints: its `Debug` says only its scope, it has no
//! `Display`, no `Serialize` and no way to read it back but [`ApiKey::bearer`],
//! and its text is overwritten when it is dropped.

use std::fmt;

/// What every Studio key starts with.
pub const KEY_PREFIX: &str = "sk-unsloth-";

/// Which routes a key may reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Access {
    /// Chat, the model list and the inference status.
    Inference,
    /// Everything: also loading and unloading models, and training.
    Full,
}

impl Access {
    /// The scope's name in Studio's `POST /api/auth/api-keys` request.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Inference => "inference",
            Self::Full => "full",
        }
    }

    /// Whether a key of this scope may make a request that needs `needed`.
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

/// One Studio API key and its scope.
pub struct ApiKey {
    text: String,
    access: Access,
}

impl ApiKey {
    /// Takes a key Studio minted with scope `access`.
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

    /// The key's scope.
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
        assert_eq!(Access::Inference.code(), "inference");
        assert_eq!(Access::Full.code(), "full");
    }
}
