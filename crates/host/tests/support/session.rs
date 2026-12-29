//! A workspace with an operator, and sessions for it.
#![allow(dead_code, reason = "each test file uses a part")]

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, KeyInit as _, Mac as _};
use serde_json::{Value, json};
use sha2::Sha256;

use super::random_secret;

/// The engine's session secret for this test run, fresh each run so no key
/// is written into the tests.
pub fn secret() -> &'static str {
    static SECRET: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SECRET.get_or_init(random_secret)
}

/// A workspace with the session secret and one signed-in operator.
pub fn signed_in_workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("dir");
    std::fs::write(dir.path().join("jwt_secret"), secret()).expect("secret");
    rusqlite::Connection::open(dir.path().join("auth_state.sqlite"))
        .expect("state")
        .execute_batch(
            "CREATE TABLE revoked_jtis (jti TEXT PRIMARY KEY, exp REAL NOT NULL);
             INSERT INTO revoked_jtis VALUES ('revoked', 1.0);",
        )
        .expect("state schema");
    rusqlite::Connection::open(dir.path().join("auth.db"))
        .expect("account")
        .execute_batch(
            "CREATE TABLE account (id INTEGER PRIMARY KEY, password_changed_at REAL);
             INSERT INTO account VALUES (1, 0);
             CREATE TABLE account_session (id INTEGER PRIMARY KEY, operator_id TEXT NOT NULL, epoch INTEGER NOT NULL);
             INSERT INTO account_session VALUES (1, 'op-1', 1);",
        )
        .expect("account schema");
    dir
}

pub fn mint(claims: &Value, secret: &str) -> String {
    let header = URL_SAFE_NO_PAD.encode(json!({"alg": "HS256", "typ": "JWT"}).to_string());
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("key");
    mac.update(format!("{header}.{payload}").as_bytes());
    let signature = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    format!("{header}.{payload}.{signature}")
}

pub fn session(mode: &str, unlocked: bool, jti: &str) -> String {
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    mint(
        &json!({
            "sub": "owner", "iat": now - 10, "exp": now + 3600, "type": "session",
            "jti": jti, "mode": mode, "live_mode_unlocked": unlocked,
            "oid": "op-1", "epoch": 1,
        }),
        secret(),
    )
}
