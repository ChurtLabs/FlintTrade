-- auth.db: the one account, its session epoch, backup codes and sign-in tries.
CREATE TABLE IF NOT EXISTS account (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    username TEXT NOT NULL,
    email TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    pin_hash TEXT NOT NULL,
    totp_secret_encrypted BLOB NOT NULL,
    totp_salt BLOB NOT NULL,
    totp_enabled INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    password_changed_at REAL NOT NULL DEFAULT 0,
    setup_finished INTEGER NOT NULL DEFAULT 0,
    setup_vault_presecured INTEGER
);
CREATE TABLE IF NOT EXISTS account_session (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    operator_id TEXT NOT NULL,
    epoch INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS backup_codes (
    code_hash TEXT PRIMARY KEY,
    used INTEGER DEFAULT 0
);
CREATE TABLE IF NOT EXISTS login_attempts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    timestamp REAL NOT NULL,
    success INTEGER NOT NULL
);
