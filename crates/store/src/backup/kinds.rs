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
    /// an older one could forget a stop or a loss. The number says which
    /// records belong together.
    Safety(usize),
    /// Working files that mean nothing on their own.
    Scratch,
}

/// Safety records that only make sense together. A name ending in `/` is
/// everything in that folder.
pub(super) const SAFETY: &[&[&str]] = &[
    &["emergency_intents.sqlite"],
    &["daily_pnl_state.sqlite"],
    &["order_limits.sqlite"],
    &["live_attempts.sqlite"],
    &[
        "order-lifecycle.sqlite3",
        "order_exposure_reservations.sqlite",
    ],
    &["safety_shadow.sqlite"],
    &[
        "protection.sqlite",
        "protection.sqlite.authority.json",
        "protection.registry",
    ],
    &[
        "execution-sessions/",
        ".execution-owner-execution-sessions.json",
    ],
    &["archive/audit/"],
];

const KEY_FOLDERS: &[&str] = &["secrets", "service-connections-state", "remote"];
/// Databases that hold credentials, or what only the keys beside them open.
/// Their markers and leftovers (`.auth.db.authority`, `auth.db.bak`) too.
const KEY_DATABASES: &[&str] = &[
    "credentials.db",
    "credentials.duckdb",
    "ditto_credentials.db",
    "webhook_secrets.db",
    "auth.db",
    "auth_state.sqlite",
    "auth_state.duckdb",
    "totp_auth.duckdb",
];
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
const USER_FOLDERS: &[&str] = &["strategies", "plugins", "flows", "skills", "knowledge"];

const PRICE_FILES: &[&str] = &[
    "ticks.duckdb",
    "screener_cache.duckdb",
    "qty_freeze.duckdb",
    "data/flint.duckdb",
    "data/historify_queue.db",
];
const PRICE_FOLDERS: &[&str] = &[
    "contracts",
    "ticks",
    "tick_data",
    "questdb_data",
    "recordings",
    "candles",
];

/// What the file at `path` (relative, `/` between parts) is.
pub(super) fn kind(path: &str) -> Kind {
    let lower = path.to_ascii_lowercase();
    let mut parts: Vec<&str> = lower.split('/').collect();
    let name = parts.pop().unwrap_or_default();
    let top = parts.first().copied().unwrap_or_default();
    if KEY_FOLDERS.contains(&top) {
        return Kind::Key;
    }
    if let Some(group) = SAFETY.iter().position(|group| {
        group.iter().any(|member| {
            if member.ends_with('/') {
                lower.starts_with(member)
            } else {
                belongs(&lower, member)
            }
        })
    }) {
        return Kind::Safety(group);
    }
    let bare = name.trim_start_matches('.');
    if !USER_FOLDERS.contains(&top)
        && (KEY_DATABASES.iter().any(|db| bare.starts_with(db))
            || KEY_WORDS.iter().any(|word| name.contains(word))
            || KEY_ENDINGS.iter().any(|ending| name.ends_with(ending)))
    {
        return Kind::Key;
    }
    // Older settings, kept from before keys had files of their own.
    if name.starts_with("workspace.") && name.ends_with(".bak.json") {
        return Kind::Key;
    }
    if top == PYTHON_BOX_DIR
        || name.ends_with(".tmp")
        || name.ends_with(".partial")
        || name.ends_with(".restoring")
    {
        return Kind::Scratch;
    }
    if PRICE_FILES.iter().any(|file| belongs(&lower, file))
        || PRICE_FOLDERS.contains(&top)
        || top == "archive"
        || lower.starts_with("data/bhavcopy/")
        || parts
            .get(..2)
            .is_some_and(|two| two[0] == "data" && PRICE_FOLDERS.contains(&two[1]))
    {
        return Kind::Prices;
    }
    Kind::Own
}

/// `path` is `file`, or DuckDB's log beside it.
fn belongs(path: &str, file: &str) -> bool {
    path.strip_prefix(file)
        .is_some_and(|rest| rest.is_empty() || rest == ".wal")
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
            "totp_install_key",
            "totp_auth.duckdb",
            "totp_auth.duckdb.wal",
            "auth.db",
            ".auth_state.sqlite.authority",
            ".webhook_secrets.db.authority",
            "webhook_secrets.db",
            "log_ref_salt",
            ".env",
            "secrets/llm",
            "service-connections-state/bindings/a.json",
            "remote/devices.json",
            "workspace.brokers.bak.json",
            ".jwt_secret.abc.tmp",
        ] {
            assert_eq!(kind(path), Kind::Key, "{path}");
        }
    }

    #[test]
    fn prices_and_the_users_files_are_told_apart() {
        for path in [
            "ticks.duckdb",
            "ticks.duckdb.wal",
            "contracts/upstox.db",
            "data/flint.duckdb",
            "data/bhavcopy/fo/20261228.csv",
            "data/ticks/a.parquet",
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
            "journal_screenshots/a.png",
            "strategies/token_bucket.py",
            "action_center.duckdb",
            "data/expiry_tracker.duckdb",
            "sandbox/state.sqlite",
            "calendars/nse-2027.json",
            "recorder.json",
        ] {
            assert_eq!(kind(path), Kind::Own, "{path}");
        }
    }

    #[test]
    fn safety_records_are_grouped() {
        assert!(matches!(kind("emergency_intents.sqlite"), Kind::Safety(_)));
        assert!(matches!(kind("live_attempts.sqlite"), Kind::Safety(_)));
        assert!(matches!(
            kind("archive/audit/audit_2026-12-28.jsonl"),
            Kind::Safety(_)
        ));
        assert_eq!(
            kind("order-lifecycle.sqlite3"),
            kind("order_exposure_reservations.sqlite")
        );
        assert_eq!(
            kind("execution-sessions/run-1/state.sqlite"),
            kind(".execution-owner-execution-sessions.json")
        );
    }
}
