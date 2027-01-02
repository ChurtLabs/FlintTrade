//! What each workspace file is to a backup.

use crate::workspace::PYTHON_BOX_DIR;

/// How a backup, and a restore, treat a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// The user's own: backed up, and put back by a restore.
    Own,
    /// A key, a password, or something that only opens with one. Never in a
    /// backup, and never touched by a restore.
    Key,
    /// Prices and contract lists, which can be downloaded again. In a backup
    /// only when the user asks.
    Prices,
    /// A record that protects money: the stop button, the day's loss, the
    /// orders sent. Backed up, but a restore keeps this computer's own, since
    /// an older one could forget a stop or a loss. The number is its place in
    /// [`SAFETY`].
    Safety(usize),
    /// Working files that mean nothing on their own.
    Scratch,
}

/// The safety records. A name ending in `/` is everything in that folder.
pub(super) const SAFETY: &[&str] = &[
    "emergency_intents.sqlite",
    "order_limits.sqlite",
    "live_attempts.sqlite",
    "archive/audit/",
];

const KEY_FOLDERS: &[&str] = &["secrets", "remote"];
/// Databases that hold credentials, or what only the keys beside them open.
/// Their markers and leftovers (`.auth.db.authority`, `auth.db.bak`) too.
const KEY_DATABASES: &[&str] = &["credentials.db", "auth.db", "auth_state.sqlite"];
/// Parts of a name that say a file is a key.
const KEY_WORDS: &[&str] = &[
    "secret",
    "password",
    "pepper",
    "credential",
    "private_key",
    "install_key",
    "api_key",
    "token",
];
const KEY_ENDINGS: &[&str] = &[".env", ".key", ".pem", "_key", "_salt"];
/// Folders of the user's own files, whose names mean nothing here.
const USER_FOLDERS: &[&str] = &["strategies"];

/// What is downloaded or recorded.
const PRICE_FOLDERS: &[&str] = &["contracts", "recordings", "candles", "archive"];

/// What the file at `path` (relative, `/` between parts) is.
pub(super) fn kind(path: &str) -> Kind {
    let lower = path.to_ascii_lowercase();
    let mut parts: Vec<&str> = lower.split('/').collect();
    let name = parts.pop().unwrap_or_default();
    let top = parts.first().copied().unwrap_or_default();
    if KEY_FOLDERS.contains(&top) {
        return Kind::Key;
    }
    if let Some(record) = SAFETY
        .iter()
        .position(|record| lower == *record || (record.ends_with('/') && lower.starts_with(record)))
    {
        return Kind::Safety(record);
    }
    let bare = name.trim_start_matches('.');
    if !USER_FOLDERS.contains(&top)
        && (KEY_DATABASES.iter().any(|db| bare.starts_with(db))
            || KEY_WORDS.iter().any(|word| name.contains(word))
            || KEY_ENDINGS.iter().any(|ending| name.ends_with(ending)))
    {
        return Kind::Key;
    }
    if top == PYTHON_BOX_DIR
        || name.ends_with(".tmp")
        || name.ends_with(".partial")
        || name.ends_with(".restoring")
    {
        return Kind::Scratch;
    }
    if PRICE_FOLDERS.contains(&top) {
        return Kind::Prices;
    }
    Kind::Own
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_never_the_users_own() {
        for path in [
            "credentials.db",
            "master_password",
            "jwt_secret",
            "api_key_pepper",
            "safety_gate_secret",
            "auth.db",
            ".auth_state.sqlite.authority",
            ".env",
            "secrets/llm",
            "remote/devices.json",
            ".jwt_secret.abc.tmp",
        ] {
            assert_eq!(kind(path), Kind::Key, "{path}");
        }
    }

    #[test]
    fn prices_and_the_users_files_are_told_apart() {
        for path in [
            "contracts/upstox.db",
            "archive/2025/ticks.parquet",
            "recordings/2026-12-29/ticks.duckdb",
            "candles/candles.duckdb",
        ] {
            assert_eq!(kind(path), Kind::Prices, "{path}");
        }
        for path in [
            "workspace.json",
            "journal.sqlite",
            "broker_trades.sqlite",
            "strategies.db",
            "backtest_tries.db",
            "strategy_record.db",
            "fund_days.db",
            "strategies/token_bucket.py",
            "sandbox/state.sqlite",
            "calendars/nse-2027.json",
            "recorder.json",
        ] {
            assert_eq!(kind(path), Kind::Own, "{path}");
        }
    }

    #[test]
    fn safety_records_are_told_apart() {
        assert!(matches!(kind("emergency_intents.sqlite"), Kind::Safety(_)));
        assert!(matches!(kind("live_attempts.sqlite"), Kind::Safety(_)));
        assert!(matches!(
            kind("archive/audit/audit_2026-12-28.jsonl"),
            Kind::Safety(_)
        ));
    }
}
