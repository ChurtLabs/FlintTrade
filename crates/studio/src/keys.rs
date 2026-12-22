//! Studio's API keys as FlintTrade manages them: listing, narrowing and
//! revoking keys, and checking what a key can reach.
//!
//! FlintTrade works with two keys (coverage notes, part 3):
//!
//! - the **full key** the user makes in Studio's own Settings > API and
//!   pastes into the desk. It reaches settings, training, model loading and
//!   the readings of the computer. FlintTrade checks it on
//!   `GET /api/system`, which needs a key that is not inference-only, and
//!   never on `GET /api/health`, which takes a bad key without a word and
//!   only answers less ([`check_full_key`]).
//! - the **order key**, `FlintTrade orders`, which FlintTrade makes itself
//!   with the full key as an inference-only key
//!   ([`crate::api::ApiKeyCreate::for_orders`]). It reaches `/v1/systemone`
//!   with the configured model, chat and the model lists, and nothing that
//!   loads, trains or changes a setting. FlintTrade checks it on
//!   `GET /version`, which an inference-only key reaches
//!   ([`check_order_key`]).
//!
//! Studio's rules, at [`crate::pin::UNSLOTH_COMMIT`] (`routes/auth.py`,
//! `models/auth.py`, `auth/storage.py`):
//!
//! - a key's id is a whole number; the list never shows a key's text, only
//!   its first 8 hex characters; revoked keys stay listed, inactive;
//! - `PATCH /api/auth/api-keys/{id}` renames a key (1 to 128 characters,
//!   trimmed) or switches its access, never its text; an empty change or a
//!   `null` is refused with 422, an unknown or revoked id with 404, and the
//!   name `Coding agents (unsloth start)` is reserved (403);
//! - `DELETE /api/auth/api-keys/{id}` revokes at once and answers
//!   `{"detail": "API key revoked"}`; revoking a key does not revoke the
//!   keys it made;
//! - an inference-only key cannot list, make, change or revoke keys.
//!
//! FlintTrade's own rules on top: it only ever narrows a key (a change to
//! full access is never built), and it revokes only its own order keys
//! ([`stale_order_keys`]), never a key the user made.

use serde::{Deserialize, Serialize};

use crate::api::{ApiKeyInfo, KeyAccess, RESERVED_KEY_NAME};
use crate::error::{Cause, StudioError};

/// The name FlintTrade gives the order path's key, so the user can find
/// and revoke it in Studio.
pub const ORDER_KEY_NAME: &str = "FlintTrade orders";

/// The longest key name Studio takes in a change.
pub const MAX_NAME: usize = 128;

/// Whether `id` is a key id Studio could have made: 1 to 19 digits.
#[must_use]
pub fn is_key_id(id: &str) -> bool {
    (1..=19).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit())
}

/// `GET /api/auth/api-keys`: the account's keys, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ApiKeyList {
    /// The keys, revoked ones included, never their text.
    pub api_keys: Vec<ApiKeyInfo>,
}

impl ApiKeyList {
    /// The key with `id`, if listed.
    #[must_use]
    pub fn find(&self, id: &str) -> Option<&ApiKeyInfo> {
        self.api_keys.iter().find(|k| k.id == id)
    }
}

/// `PATCH /api/auth/api-keys/{id}`: a new name, a narrower access, or
/// both. Fields left `None` are not sent.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct ApiKeyUpdate {
    /// The new name, 1 to [`MAX_NAME`] characters once trimmed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The new access; FlintTrade sends only [`KeyAccess::Inference`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access: Option<KeyAccess>,
}

impl ApiKeyUpdate {
    /// Narrows a key to inference only.
    #[must_use]
    pub const fn narrow() -> Self {
        Self {
            name: None,
            access: Some(KeyAccess::Inference),
        }
    }

    /// Whether Studio would take the change and FlintTrade may send it: at
    /// least one field, a name Studio takes and not the reserved one, and
    /// never a widening to full access.
    #[must_use]
    pub fn is_sendable(&self) -> bool {
        let name_ok = self.name.as_deref().is_none_or(|name| {
            let trimmed = name.trim();
            !trimmed.is_empty()
                && trimmed.chars().count() <= MAX_NAME
                && trimmed != RESERVED_KEY_NAME
        });
        let access_ok = self
            .access
            .is_none_or(|access| access == KeyAccess::Inference);
        (self.name.is_some() || self.access.is_some()) && name_ok && access_ok
    }
}

/// `DELETE /api/auth/api-keys/{id}`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Revoked {
    /// `API key revoked`.
    pub detail: String,
}

/// The order keys FlintTrade made before and still active, which it
/// revokes once a new one works: every active key named
/// [`ORDER_KEY_NAME`] that is inference-only and is not `keep`. A key the
/// user made, a full key and the desktop's own key are never in the list,
/// whatever their name.
#[must_use]
pub fn stale_order_keys(list: &ApiKeyList, keep: Option<&str>) -> Vec<String> {
    list.api_keys
        .iter()
        .filter(|k| {
            k.is_active
                && k.name == ORDER_KEY_NAME
                && k.access == KeyAccess::Inference
                && k.purpose.is_none()
                && Some(k.id.as_str()) != keep
        })
        .map(|k| k.id.clone())
        .collect()
}

/// What a key reached, from one answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCheck {
    /// The key works for this route.
    Works,
    /// The key is inference-only and the route needs a full key.
    InferenceOnly,
    /// Studio refused the key: wrong, revoked or expired. Ask for a new one.
    Refused,
    /// The example's placeholder key was pasted, not a real one.
    Placeholder,
    /// Studio answered something else; the key was not judged.
    Unsure,
}

impl KeyCheck {
    /// Reads an answer to a route that needs a key.
    #[must_use]
    pub fn read(status: u16, body: &[u8]) -> Self {
        if (200..300).contains(&status) {
            return Self::Works;
        }
        match StudioError::read(status, body).cause() {
            Cause::BadKey => Self::Refused,
            Cause::PlaceholderKey => Self::Placeholder,
            Cause::InferenceOnlyKey => Self::InferenceOnly,
            _ => Self::Unsure,
        }
    }
}

/// Reads `GET /api/system`'s answer as a check of the user's full key.
/// Studio refuses a bad key there with 401 and an inference-only key with
/// 403; `/api/health` would take both.
#[must_use]
pub fn check_full_key(status: u16, body: &[u8]) -> KeyCheck {
    KeyCheck::read(status, body)
}

/// Reads `GET /version`'s answer as a check of the order key: an
/// inference-only key reaches it, a bad one gets 401.
#[must_use]
pub fn check_order_key(status: u16, body: &[u8]) -> KeyCheck {
    match KeyCheck::read(status, body) {
        // `/version` is on the inference-only list: a 403 here is not about
        // the key's kind.
        KeyCheck::InferenceOnly => KeyCheck::Unsure,
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_ids_are_digits() {
        assert!(is_key_id("41"));
        assert!(!is_key_id(""));
        assert!(!is_key_id("4/1"));
        assert!(!is_key_id("key-41"));
        assert!(!is_key_id(&"9".repeat(20)));
    }

    #[test]
    fn a_change_never_widens_a_key() {
        assert!(ApiKeyUpdate::narrow().is_sendable());
        assert!(!ApiKeyUpdate::default().is_sendable());
        let widen = ApiKeyUpdate {
            name: None,
            access: Some(KeyAccess::Full),
        };
        assert!(!widen.is_sendable());
        for bad in ["", "   ", RESERVED_KEY_NAME] {
            let rename = ApiKeyUpdate {
                name: Some(bad.to_owned()),
                access: None,
            };
            assert!(!rename.is_sendable(), "{bad:?}");
        }
        let long = ApiKeyUpdate {
            name: Some("n".repeat(MAX_NAME + 1)),
            access: None,
        };
        assert!(!long.is_sendable());
        let rename = ApiKeyUpdate {
            name: Some("FlintTrade orders (old)".to_owned()),
            access: None,
        };
        assert!(rename.is_sendable());
        assert_eq!(
            serde_json::to_string(&ApiKeyUpdate::narrow()).unwrap(),
            r#"{"access":"inference"}"#
        );
    }
}
