//! The account and the sign-in state against the files today's Python wrote
//! (`scripts/record_store_fixtures/workspace.py`), and from an empty folder.

mod common;

use std::fs;
use std::path::Path;

use flinttrade_store::account::{
    ACCOUNT_FILE, BACKUP_CODES, LOCKOUT_SECONDS, MOST_FAILURES, NewAccount,
};
use flinttrade_store::auth_state::AUTH_STATE_FILE;
use flinttrade_store::{AccountError, AccountStore, AuthState, AuthStateError, Database};
use rusqlite::Connection;

/// The PIN the recorder gave the sample account.
const PIN: &str = "482604";
/// Long after the recorded tries.
const NOW: f64 = 1_900_000_000.0;

/// A password nobody has used before.
fn made_up() -> String {
    let mut bytes = [0_u8; 12];
    getrandom::fill(&mut bytes).expect("random");
    data_encoding::HEXLOWER.encode(&bytes)
}

fn new_account(password: &str) -> NewAccount<'_> {
    NewAccount {
        username: "owner",
        email: "owner@example.invalid",
        password,
        pin: "135790",
    }
}

fn sql(root: &Path, file: &str, statements: &str) {
    Connection::open(root.join(file))
        .expect("open")
        .execute_batch(statements)
        .expect("sql");
}

/// The code the account's authenticator shows at `now`, found by trying: the
/// store never gives the secret out, except in the QR code's address.
fn secret(store: &AccountStore) -> String {
    let uri = store.provisioning_uri().expect("read").expect("opened");
    let (_, rest) = uri.split_once("secret=").expect("a secret");
    rest.split('&').next().expect("a secret").to_owned()
}

fn code(secret: &str, now: f64) -> String {
    use hmac::{Hmac, KeyInit as _, Mac as _};
    let key = data_encoding::BASE32_NOPAD
        .decode(secret.as_bytes())
        .expect("base32");
    let mut mac = Hmac::<sha1::Sha1>::new_from_slice(&key).expect("key");
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    mac.update(&(now as u64 / 30).to_be_bytes());
    let tag = mac.finalize().into_bytes();
    let at = usize::from(tag[19] & 15);
    let word = u32::from_be_bytes([tag[at] & 0x7f, tag[at + 1], tag[at + 2], tag[at + 3]]);
    format!("{:06}", word % 1_000_000)
}

#[test]
fn an_account_python_made_signs_in_here() {
    let sample = common::sample();
    let store = AccountStore::open(&sample.root).expect("open");
    let standing = store.standing(NOW).expect("standing");
    assert!(standing.is_setup && standing.has_pin);
    assert!(!standing.is_locked && !standing.totp_enabled && !standing.two_operators);
    let profile = store.profile().expect("read").expect("an account");
    assert_eq!(profile.username, "fixture-operator");
    assert_eq!(profile.created_at, "2026-12-14T08:22:46.101207+00:00");
    let binding = store.session_binding().expect("read").expect("bound");
    assert_eq!(binding.1, 1);

    assert_eq!(
        store.provisioning_uri().expect("read"),
        None,
        "no password yet"
    );
    assert!(!store.verify_password(&made_up(), NOW).expect("verify"));
    assert!(
        store
            .verify_password(&common::recorded_password(), NOW)
            .expect("verify")
    );
    assert!(store.verify_pin(PIN, NOW).expect("verify"));
    assert!(!store.verify_pin("482605", NOW).expect("verify"));

    // The Fernet token Python wrote opened: a code from its secret counts.
    let secret = secret(&store);
    assert_eq!(secret.len(), 32);
    let right = code(&secret, NOW);
    assert!(store.confirm_authenticator(&right, NOW).expect("confirm"));
    assert!(store.standing(NOW).expect("standing").totp_enabled);

    // Opening and using it left Python's schema exactly as it was.
    drop(store);
    let file = Database::open(&sample.lease, ACCOUNT_FILE).expect("unchanged");
    assert!(file.differences().expect("differences").is_empty());
}

#[test]
fn a_new_file_has_exactly_pythons_schema() {
    let sample = common::sample();
    for name in [
        ACCOUNT_FILE,
        AUTH_STATE_FILE,
        ".auth_state.sqlite.authority",
    ] {
        fs::remove_file(sample.root.join(name)).expect("remove");
    }
    let store = AccountStore::open(&sample.root).expect("open");
    AuthState::open(&sample.root).expect("open");
    for name in [ACCOUNT_FILE, AUTH_STATE_FILE] {
        Database::open(&sample.lease, name).expect(name);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(sample.root.join(name))
                .expect("meta")
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "{name} is private");
        }
    }
    assert!(!store.standing(NOW).expect("standing").is_setup);
    assert_eq!(store.session_binding().expect("read"), None);
}

#[test]
fn an_account_is_made_once_and_its_details_are_checked() {
    let dir = tempfile::tempdir().expect("dir");
    let store = AccountStore::open(dir.path()).expect("open");
    let password = made_up();
    let new = new_account(&password);
    assert!(matches!(
        store.create(new_account(&password[..7]), NOW),
        Err(AccountError::WeakPassword)
    ));
    assert!(matches!(
        store.create(NewAccount { pin: "12", ..new }, NOW),
        Err(AccountError::BadPin)
    ));
    assert!(!store.standing(NOW).expect("standing").is_setup);

    let codes = store.create(new, NOW).expect("create");
    assert_eq!(codes.len(), BACKUP_CODES);
    assert!(matches!(store.create(new, NOW), Err(AccountError::Exists)));

    // A backup code works once.
    assert!(!store.spend_backup_code("00000000").expect("spend"));
    assert!(store.spend_backup_code(&codes[3]).expect("spend"));
    assert!(!store.spend_backup_code(&codes[3]).expect("spend"));

    let standing = store.standing(NOW).expect("standing");
    assert!(standing.is_setup && !standing.setup_finished);
    assert_eq!(standing.vault_presecured, None);
    store.record_vault_presecured(false).expect("record");
    store.record_vault_presecured(true).expect("record");
    store.finish_setup().expect("finish");
    let standing = store.standing(NOW).expect("standing");
    assert_eq!(standing.vault_presecured, Some(false), "the first answer");
    assert!(standing.setup_finished);
}

#[test]
fn two_requests_at_once_make_one_account() {
    let dir = tempfile::tempdir().expect("dir");
    let store = AccountStore::open(dir.path()).expect("open");
    let password = made_up();
    let new = new_account(&password);
    let made = std::thread::scope(|scope| {
        let tries: Vec<_> = (0..3)
            .map(|_| scope.spawn(|| store.create(new, NOW).is_ok()))
            .collect();
        tries
            .into_iter()
            .map(|one| one.join().expect("join"))
            .filter(|made| *made)
            .count()
    });
    assert_eq!(made, 1);
}

#[test]
fn five_failures_lock_the_account_and_time_opens_it() {
    let dir = tempfile::tempdir().expect("dir");
    let store = AccountStore::open(dir.path()).expect("open");
    let password = made_up();
    let new = new_account(&password);
    store.create(new, NOW).expect("create");
    assert!(!store.verify_password(&made_up(), NOW).expect("verify"));
    assert!(!store.verify_pin("000000", NOW).expect("verify"));
    for _ in 2..MOST_FAILURES {
        assert!(!store.standing(NOW).expect("standing").is_locked);
        store.record_failure(NOW).expect("record");
    }
    assert!(store.standing(NOW).expect("standing").is_locked);
    assert!(!store.verify_password(&password, NOW).expect("verify"));
    assert!(!store.verify_pin(new.pin, NOW).expect("verify"));
    let later = NOW + LOCKOUT_SECONDS;
    assert!(store.verify_password(&password, later).expect("verify"));
}

#[test]
fn replacing_the_authenticator_ends_the_old_one() {
    let dir = tempfile::tempdir().expect("dir");
    let store = AccountStore::open(dir.path()).expect("open");
    let password = made_up();
    let new = new_account(&password);
    let old_codes = store.create(new, NOW).expect("create");
    let old = secret(&store);
    assert!(
        store
            .confirm_authenticator(&code(&old, NOW), NOW)
            .expect("ok")
    );

    // Another process that signed in before the change holds the old secret.
    let other = AccountStore::open(dir.path()).expect("open");
    assert!(other.verify_password(&password, NOW).expect("verify"));
    assert!(other.verify_code(&code(&old, NOW), NOW).expect("verify"));

    assert_eq!(
        store
            .replace_authenticator(&made_up(), NOW)
            .expect("replace"),
        None
    );
    let codes = store
        .replace_authenticator(&password, NOW)
        .expect("replace")
        .expect("codes");
    assert_eq!(codes.len(), BACKUP_CODES);
    assert!(!store.standing(NOW).expect("standing").totp_enabled);
    assert_ne!(secret(&store), old);
    assert!(!other.verify_code(&code(&old, NOW), NOW).expect("verify"));
    assert!(!store.spend_backup_code(&old_codes[0]).expect("spend"));
}

#[test]
fn wiping_ends_every_session_and_a_new_operator_gets_a_new_id() {
    let dir = tempfile::tempdir().expect("dir");
    let store = AccountStore::open(dir.path()).expect("open");
    let password = made_up();
    let new = new_account(&password);
    store.create(new, NOW).expect("create");
    let (first, epoch) = store.session_binding().expect("read").expect("bound");
    store.wipe().expect("wipe");
    assert_eq!(
        store.session_binding().expect("read"),
        Some((first.clone(), epoch + 1))
    );
    assert_eq!(store.profile().expect("read"), None);
    assert!(!store.verify_password(&password, NOW).expect("verify"));
    store.create(new, NOW).expect("create");
    let (second, later) = store.session_binding().expect("read").expect("bound");
    assert_ne!(first, second);
    assert_eq!(later, epoch + 2);
}

#[test]
fn an_older_file_is_brought_up_to_date() {
    let dir = tempfile::tempdir().expect("dir");
    sql(
        dir.path(),
        ACCOUNT_FILE,
        "CREATE TABLE account (id INTEGER PRIMARY KEY, username TEXT NOT NULL, email TEXT NOT NULL,
           password_hash TEXT NOT NULL, pin_hash TEXT NOT NULL,
           totp_secret_encrypted BLOB NOT NULL, totp_salt BLOB NOT NULL, created_at TEXT NOT NULL);
         INSERT INTO account VALUES (1, 'a', 'b', 'c', '', x'00', x'00', 'then');",
    );
    let store = AccountStore::open(dir.path()).expect("open");
    let standing = store.standing(NOW).expect("standing");
    assert!(standing.totp_enabled && standing.setup_finished);
    let bound = store.session_binding().expect("read").expect("bound");
    let again = AccountStore::open(dir.path()).expect("open again");
    assert_eq!(again.session_binding().expect("read"), Some(bound));
    assert!(
        store.verify_password(&made_up(), NOW).is_err(),
        "'c' is no hash"
    );
}

#[test]
fn two_operators_pause_the_update_and_lose_nothing() {
    let dir = tempfile::tempdir().expect("dir");
    sql(
        dir.path(),
        ACCOUNT_FILE,
        "CREATE TABLE account (id INTEGER PRIMARY KEY, username TEXT, email TEXT,
           password_hash TEXT, pin_hash TEXT NOT NULL, totp_secret_encrypted BLOB,
           totp_salt BLOB, created_at TEXT);
         INSERT INTO account VALUES (1, 'a', 'b', 'c', '', x'00', x'00', 'then'),
                                    (2, 'd', 'e', 'f', '', x'00', x'00', 'then');",
    );
    let store = AccountStore::open(dir.path()).expect("open");
    assert!(store.standing(NOW).expect("standing").two_operators);
}

#[test]
fn a_session_ends_once_and_stays_ended() {
    let sample = common::sample();
    let state = AuthState::open(&sample.root).expect("open");
    assert!(!state.session_ended("one").expect("read"));
    assert!(state.end_session("one", NOW + 60.0, NOW).expect("end"));
    assert!(!state.end_session("one", NOW + 60.0, NOW).expect("again"));
    assert!(state.session_ended("one").expect("read"));
    // Past its own end it is forgotten: the token no longer counts anyway.
    assert!(
        state
            .end_session("two", NOW + 99.0, NOW + 60.0)
            .expect("end")
    );
    assert!(!state.session_ended("one").expect("read"));
}

#[test]
fn a_budget_slides_and_a_refused_call_costs_nothing() {
    let dir = tempfile::tempdir().expect("dir");
    let state = AuthState::open(dir.path()).expect("open");
    let ask = |at: f64| state.admit("login", "127.0.0.1", 2, 60, at).expect("admit");
    assert!(ask(NOW) && ask(NOW + 30.0));
    assert!(!ask(NOW + 59.0));
    assert!(ask(NOW + 60.0), "the first is a minute old");
    assert!(!ask(NOW + 61.0));
    assert!(
        state
            .admit("login", "::1", 2, 60, NOW)
            .expect("another peer")
    );
    assert!(
        state
            .admit("pin", "127.0.0.1", 2, 60, NOW)
            .expect("another route")
    );
}

#[test]
fn a_lost_or_older_sign_in_state_is_never_started_empty() {
    let dir = tempfile::tempdir().expect("dir");
    let state = AuthState::open(dir.path()).expect("open");
    fs::remove_file(dir.path().join(AUTH_STATE_FILE)).expect("remove");
    assert!(matches!(
        state.session_ended("x"),
        Err(AuthStateError::Lost)
    ));
    assert!(matches!(
        AuthState::open(dir.path()),
        Err(AuthStateError::Lost)
    ));
    assert!(!dir.path().join(AUTH_STATE_FILE).exists());

    let dir = tempfile::tempdir().expect("dir");
    fs::write(dir.path().join("auth_state.duckdb"), b"old").expect("write");
    assert!(matches!(
        AuthState::open(dir.path()),
        Err(AuthStateError::Legacy(_))
    ));

    let dir = tempfile::tempdir().expect("dir");
    let state = AuthState::open(dir.path()).expect("open");
    fs::write(dir.path().join(".auth_state.sqlite.authority"), b"x").expect("write");
    assert!(matches!(
        state.session_ended("x"),
        Err(AuthStateError::Unusable)
    ));
}

#[test]
fn a_new_password_needs_the_old_one_and_ends_every_session() {
    let dir = tempfile::tempdir().expect("dir");
    let store = AccountStore::open(dir.path()).expect("open");
    let (old, new) = (made_up(), made_up());
    store.create(new_account(&old), NOW).expect("create");
    let held = secret(&store);
    let (who, epoch) = store.session_binding().expect("read").expect("bound");

    assert!(!store.change_password(&new, &new, NOW).expect("wrong"));
    assert!(matches!(
        store.change_password(&old, &new[..7], NOW),
        Err(AccountError::WeakPassword)
    ));
    assert!(store.verify_password(&old, NOW).expect("unchanged"));

    assert!(store.change_password(&old, &new, NOW).expect("change"));
    assert!(!store.verify_password(&old, NOW).expect("old"));
    assert_eq!(
        store.session_binding().expect("read"),
        Some((who, epoch + 1))
    );

    // The authenticator's secret is kept, and the new password opens it
    // after a restart.
    let again = AccountStore::open(dir.path()).expect("open");
    assert!(again.verify_password(&new, NOW).expect("new"));
    assert_eq!(secret(&again), held);
    assert!(again.verify_pin("135790", NOW).expect("the PIN stays"));
}
