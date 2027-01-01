//! The sign-in routes on a real workspace folder: each status and message is
//! the Python route's, and where Rust is stricter the test says so.

use std::path::Path;
use std::sync::{Arc, Mutex};

use flinttrade_core::risk_notice::DATE;
use flinttrade_engine::jwt::{JwtRefusal, JwtVerifier, WorkspaceSecret};
use flinttrade_engine::ledger::WorkspaceLedger;
use flinttrade_engine::risk_notice;
use flinttrade_engine::signin::SignIn;
use flinttrade_engine::{Request, Response};
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use serde_json::{Map, Value, json};

/// 27 Dec 2026, 12:00 UTC; sessions made then end at 02:30 UTC next day.
const NOON: f64 = 1_798_372_800.0;
const SESSION_END: i64 = 1_798_425_000;

struct Desk {
    dir: tempfile::TempDir,
    signin: SignIn,
    now: Arc<Mutex<f64>>,
    /// Made up for this run, so no password is written here.
    password: String,
    pin: String,
}

fn random_digits(count: usize) -> String {
    use std::hash::{BuildHasher as _, Hasher as _};
    let number = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish();
    let digits = format!("{number:020}");
    digits[digits.len() - count..].to_owned()
}

fn open(root: &Path, now: &Arc<Mutex<f64>>) -> SignIn {
    let clock = Arc::clone(now);
    SignIn::with_clock(root, Arc::new(move || *clock.lock().expect("clock"))).expect("open")
}

impl Desk {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("dir");
        let now = Arc::new(Mutex::new(NOON));
        Self {
            signin: open(dir.path(), &now),
            dir,
            now,
            password: format!("pass-{}", random_digits(12)),
            pin: random_digits(6),
        }
    }

    /// The desk with an account, and the session Setup runs on.
    fn with_account() -> (Self, Value) {
        let desk = Self::new();
        let made = desk.create();
        assert_eq!(made.status, StatusCode::CREATED, "{:?}", made.body);
        let data = made.body["data"].clone();
        (desk, data)
    }

    /// The desk with a confirmed authenticator, its secret and the session.
    fn enrolled() -> (Self, String, String) {
        let (desk, data) = Self::with_account();
        let secret = secret(&data["totp_uri"]);
        let token = token(&data);
        let confirmed = desk.post(
            "totp/enable",
            Some(&token),
            &json!({"totp_code": desk.code(&secret)}),
        );
        assert_eq!(confirmed.status, StatusCode::OK, "{:?}", confirmed.body);
        (desk, secret, token)
    }

    fn create(&self) -> Response {
        self.post(
            "setup",
            None,
            &json!({"username": " owner ", "email": "owner@example.invalid", "password": self.password, "pin": self.pin}),
        )
    }

    fn login(&self, code: Option<&str>) -> Response {
        self.post(
            "login",
            None,
            &json!({"password": self.password, "totp_code": code}),
        )
    }

    /// Lets time pass, past the per-minute budgets.
    fn wait(&self, seconds: f64) {
        *self.now.lock().expect("clock") += seconds;
    }

    fn code(&self, secret: &str) -> String {
        use hmac::{Hmac, KeyInit as _, Mac as _};
        let key = data_encoding::BASE32_NOPAD
            .decode(secret.as_bytes())
            .expect("base32");
        let mut mac = Hmac::<sha1::Sha1>::new_from_slice(&key).expect("key");
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        mac.update(&(*self.now.lock().expect("clock") as u64 / 30).to_be_bytes());
        let tag = mac.finalize().into_bytes();
        let at = usize::from(tag[19] & 15);
        let word = u32::from_be_bytes([tag[at] & 0x7f, tag[at + 1], tag[at + 2], tag[at + 3]]);
        format!("{:06}", word % 1_000_000)
    }

    fn wrong_code(&self, secret: &str) -> String {
        let code: u32 = self.code(secret).parse().expect("digits");
        // Codes 30 seconds either side count too; stepping off by half the
        // range misses all three but for one chance in a million.
        format!("{:06}", (code + 500_000) % 1_000_000)
    }

    fn post(&self, route: &str, token: Option<&str>, body: &Value) -> Response {
        let mut headers = vec![("content-type", "application/json".to_owned())];
        if let Some(token) = token {
            headers.push(("authorization", format!("Bearer {token}")));
        }
        self.send(Method::POST, route, &headers, body.to_string().into_bytes())
    }

    fn send(
        &self,
        method: Method,
        route: &str,
        headers: &[(&'static str, String)],
        body: Vec<u8>,
    ) -> Response {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            map.insert(
                HeaderName::from_static(name),
                HeaderValue::from_str(value).expect("header"),
            );
        }
        self.signin.handle(&Request::new(
            method,
            &format!("/v1/auth/{route}"),
            map,
            body,
            "127.0.0.1",
        ))
    }

    fn status(&self) -> Value {
        let answer = self.send(Method::GET, "status", &[], Vec::new());
        assert_eq!(answer.status, StatusCode::OK);
        answer.body["data"].clone()
    }

    /// What the order routes make of a token.
    fn check(&self, token: &str) -> Result<Map<String, Value>, JwtRefusal> {
        let clock = Arc::clone(&self.now);
        JwtVerifier::with_clock(
            Box::new(WorkspaceSecret::new(self.dir.path())),
            Box::new(WorkspaceLedger::new(self.dir.path())),
            Box::new(move || *clock.lock().expect("clock")),
        )
        .check(token)
    }

    fn open_vault(&self) {
        std::fs::write(self.dir.path().join("master_password"), &self.password).expect("vault");
    }
}

fn token(data: &Value) -> String {
    data["token"].as_str().expect("a token").to_owned()
}

fn secret(uri: &Value) -> String {
    let uri = uri.as_str().expect("a uri");
    let (_, rest) = uri.split_once("secret=").expect("a secret");
    rest.split('&').next().expect("a secret").to_owned()
}

fn refused(answer: &Response, status: StatusCode, message: &str) {
    assert_eq!(answer.status, status, "{:?}", answer.body);
    assert_eq!(answer.message(), message);
    assert_eq!(answer.body["status"], "error");
}

#[test]
fn the_first_run_goes_from_nothing_to_finished() {
    let desk = Desk::new();
    assert_eq!(
        desk.status(),
        json!({
            "is_setup": false, "is_locked": false, "has_pin": false, "totp_enabled": false,
            "vault_open": false, "setup_finished": false, "vault_presecured": null,
            "migration_blocked": null,
        })
    );
    refused(
        &desk.post("setup", None, &json!({"username": "owner"})),
        StatusCode::BAD_REQUEST,
        "Required fields: username, email, password.",
    );

    let made = desk.create();
    assert_eq!(made.status, StatusCode::CREATED);
    let data = &made.body["data"];
    assert_eq!(data["mode"], "practice");
    assert_eq!(data["expires_at"], "2026-12-28T02:30:00+00:00");
    assert_eq!(data["backup_codes"].as_array().expect("codes").len(), 8);
    let session = token(data);
    let claims = desk.check(&session).expect("good on the order routes");
    assert_eq!(claims["sub"], "owner", "trimmed");
    assert_eq!(claims["mode"], "practice");
    assert_eq!(claims["live_mode_unlocked"], false);
    assert_eq!(claims["exp"], SESSION_END);
    assert_eq!(claims["setup_session"], true);
    assert_eq!(claims["scopes"].as_array().expect("scopes").len(), 15);

    let again = desk.create();
    refused(
        &again,
        StatusCode::CONFLICT,
        "Request conflicts with the current state",
    );
    assert_eq!(again.code(), "operator_exists");

    refused(
        &desk.post("setup/complete", Some(&session), &json!({})),
        StatusCode::CONFLICT,
        "Open the vault before finishing setup.",
    );
    desk.open_vault();
    let finished = desk.post("setup/complete", Some(&session), &json!({}));
    assert_eq!(finished.body["data"], json!({"setup_finished": true}));
    let status = desk.status();
    assert_eq!(status["vault_open"], true);
    assert_eq!(status["vault_presecured"], false, "as it was at the start");
    assert_eq!(status["setup_finished"], true);

    refused(
        &desk.post("setup/resume", None, &json!({"password": desk.password})),
        StatusCode::CONFLICT,
        "Setup is already complete. Sign in.",
    );
}

#[test]
fn setup_goes_on_after_a_reload_with_the_password() {
    let (desk, data) = Desk::with_account();
    refused(
        &desk.post("setup/resume", None, &json!({"password": "wrong"})),
        StatusCode::UNAUTHORIZED,
        "Invalid credentials.",
    );
    // The next day's session would end later; the one presented is kept.
    let resumed = desk.post(
        "setup/resume",
        Some(&token(&data)),
        &json!({"password": desk.password}),
    );
    assert_eq!(resumed.status, StatusCode::OK);
    let claims = desk
        .check(&token(&resumed.body["data"]))
        .expect("a session");
    assert_eq!(claims["setup_session"], true);
    assert_eq!(claims["exp"], SESSION_END);
}

#[test]
fn signing_in_makes_a_practice_session() {
    let (desk, _) = Desk::with_account();
    let answer = desk.login(None);
    assert_eq!(answer.status, StatusCode::OK);
    let data = &answer.body["data"];
    assert_eq!(data["username"], "owner");
    assert_eq!(data["mode"], "practice");
    let claims = desk.check(&token(data)).expect("a session");
    assert!(!claims.contains_key("setup_session"));
    assert_eq!(claims["live_mode_unlocked"], false);
}

#[test]
fn wrong_passwords_and_wrong_codes_lock_the_account() {
    let (desk, secret, session) = Desk::enrolled();
    refused(
        &desk.login(None),
        StatusCode::UNAUTHORIZED,
        "Invalid TOTP code.",
    );
    assert_eq!(
        desk.login(Some(&desk.code(&secret))).status,
        StatusCode::OK,
        "asking for the code was no failure"
    );
    desk.wait(61.0);
    // Stricter than the Python: codes count too.
    for _ in 0..3 {
        refused(
            &desk.login(Some(&desk.wrong_code(&secret))),
            StatusCode::UNAUTHORIZED,
            "Invalid TOTP code.",
        );
    }
    desk.wait(61.0);
    for _ in 0..2 {
        refused(
            &desk.post("login", None, &json!({"password": "wrong"})),
            StatusCode::UNAUTHORIZED,
            "Invalid credentials.",
        );
    }
    refused(
        &desk.login(Some(&desk.code(&secret))),
        StatusCode::LOCKED,
        "Account locked after too many failed attempts. Reset via email.",
    );
    assert_eq!(desk.status()["is_locked"], true);
    refused(
        &desk.post(
            "totp/enable",
            Some(&session),
            &json!({"totp_code": desk.code(&secret)}),
        ),
        StatusCode::LOCKED,
        "Account locked after too many failed attempts. Try again later.",
    );
    desk.wait(901.0);
    assert_eq!(desk.login(Some(&desk.code(&secret))).status, StatusCode::OK);
}

#[test]
fn a_backup_code_signs_in_once() {
    let (desk, data) = Desk::with_account();
    let secret = secret(&data["totp_uri"]);
    let on = desk.post(
        "totp/enable",
        Some(&token(&data)),
        &json!({"totp_code": desk.code(&secret)}),
    );
    assert_eq!(on.body["data"], json!({"totp_enabled": true}));
    let backup = data["backup_codes"][3].as_str().expect("a code");
    assert_eq!(desk.login(Some(backup)).status, StatusCode::OK);
    refused(
        &desk.login(Some(backup)),
        StatusCode::UNAUTHORIZED,
        "Invalid TOTP code.",
    );
}

#[test]
fn live_needs_the_pin_and_an_authenticator() {
    let (desk, data) = Desk::with_account();
    let session = token(&data);
    refused(
        &desk.post("live", Some(&session), &json!({"pin": "x"})),
        StatusCode::UNAUTHORIZED,
        "Invalid PIN.",
    );
    let unenrolled = desk.post("live", Some(&session), &json!({"pin": desk.pin}));
    assert_eq!(unenrolled.status, StatusCode::FORBIDDEN);
    assert_eq!(unenrolled.code(), "totp_required");
    assert!(desk.check(&session).is_ok(), "a refusal ends nothing");

    let code = desk.code(&secret(&data["totp_uri"]));
    desk.post("totp/enable", Some(&session), &json!({"totp_code": code}));
    let live = desk.post("live", Some(&session), &json!({"pin": desk.pin}));
    assert_eq!(live.status, StatusCode::OK, "{:?}", live.body);
    assert_eq!(live.body["data"]["mode"], "live");
    assert_eq!(live.body["data"]["live_mode_unlocked"], true);
    let armed = token(&live.body["data"]);
    let claims = desk.check(&armed).expect("a session");
    assert_eq!(claims["live_mode_unlocked"], true);
    assert_eq!(claims["exp"], SESSION_END, "the end is kept");
    assert!(!claims.contains_key("setup_session"));
    assert_eq!(desk.check(&session), Err(JwtRefusal::Revoked));

    // The PIN alone keeps Live as it is, and Practice as it is.
    let same = desk.post(
        "pin",
        Some(&armed),
        &json!({"pin": desk.pin, "mode": "practice"}),
    );
    assert_eq!(same.body["data"]["mode"], "live");
    let armed = token(&same.body["data"]);

    let wrong = desk.post("mode", Some(&armed), &json!({"mode": "live"}));
    assert_eq!(wrong.status, StatusCode::BAD_REQUEST);
    let back = desk.post("mode", Some(&armed), &json!({"mode": " Practice "}));
    assert_eq!(back.body["data"]["mode"], "practice");
    assert_eq!(back.body["data"]["live_mode_unlocked"], false);
    assert_eq!(desk.check(&armed), Err(JwtRefusal::Revoked));
    let practice = token(&back.body["data"]);
    let same = desk.post(
        "pin",
        Some(&practice),
        &json!({"pin": desk.pin, "mode": "live"}),
    );
    assert_eq!(same.body["data"]["mode"], "practice");
    assert_eq!(same.body["data"]["live_mode_unlocked"], false);
}

#[test]
fn the_first_live_needs_the_risk_notice_as_it_reads_now() {
    let (mut desk, data) = Desk::with_account();
    let mut session = token(&data);
    let code = desk.code(&secret(&data["totp_uri"]));
    desk.post("totp/enable", Some(&session), &json!({"totp_code": code}));
    desk.signin = open(desk.dir.path(), &desk.now).asking_risk_notice();
    let live = |session: &str, extra: Value| {
        let mut body = json!({"pin": desk.pin});
        for (key, value) in extra.as_object().expect("object") {
            body[key] = value.clone();
        }
        desk.post("live", Some(session), &body)
    };
    // Not accepted, other words accepted, or nothing said of the undertaking.
    for extra in [
        json!({}),
        json!({"risk_notice": "2020-01-01", "undertaking_signed": true}),
        json!({"risk_notice": DATE}),
    ] {
        let answer = live(&session, extra.clone());
        assert_eq!(answer.status, StatusCode::CONFLICT, "{extra}");
        assert_eq!(answer.code(), "risk_notice_needed");
        desk.wait(60.0);
    }
    // A wrong PIN accepts nothing.
    let wrong = json!({"pin": "x", "risk_notice": DATE, "undertaking_signed": true});
    assert_eq!(live(&session, wrong).status, StatusCode::UNAUTHORIZED);
    assert!(!risk_notice::accepted(desk.dir.path()));

    let accepted = live(
        &session,
        json!({"risk_notice": DATE, "undertaking_signed": false}),
    );
    assert_eq!(accepted.status, StatusCode::OK, "{:?}", accepted.body);
    assert!(risk_notice::accepted(desk.dir.path()));
    session = token(&accepted.body["data"]);
    // Once is enough, until the words change.
    desk.wait(60.0);
    let again = live(&session, json!({}));
    assert_eq!(again.status, StatusCode::OK, "{:?}", again.body);
    session = token(&again.body["data"]);
    let file = desk.dir.path().join("risk-notice.json");
    let old = std::fs::read_to_string(&file).expect("kept");
    std::fs::write(&file, old.replace(DATE, "2020-01-01")).expect("write");
    desk.wait(60.0);
    assert_eq!(live(&session, json!({})).code(), "risk_notice_needed");
}

#[test]
fn the_mode_changes_only_from_a_screen() {
    let (desk, data) = Desk::with_account();
    for route in ["mode", "live"] {
        // More calls than the budget allows: a refused one spends nothing.
        for _ in 0..12 {
            let answer = desk.send(
                Method::POST,
                route,
                &[
                    ("content-type", "application/json".to_owned()),
                    ("authorization", format!("Bearer {}", token(&data))),
                    ("x-api-key", "k".to_owned()),
                ],
                json!({"mode": "practice", "pin": desk.pin})
                    .to_string()
                    .into_bytes(),
            );
            assert_eq!(answer.code(), "mode_switch_screen_only", "{route}");
        }
    }
    assert!(desk.check(&token(&data)).is_ok());
}

#[test]
fn one_session_is_replaced_once() {
    let (desk, data) = Desk::with_account();
    let session = token(&data);
    let made = std::thread::scope(|scope| {
        let tries: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| desk.post("mode", Some(&session), &json!({"mode": "practice"})))
            })
            .collect();
        tries
            .into_iter()
            .map(|one| one.join().expect("answered").status)
            .filter(|status| *status == StatusCode::OK)
            .count()
    });
    assert_eq!(made, 1);
}

#[test]
fn the_pin_is_set_with_the_password_over_a_session() {
    let desk = Desk::new();
    let made = desk.post(
        "setup",
        None,
        &json!({"username": "owner", "email": "owner@example.invalid", "password": desk.password}),
    );
    let session = token(&made.body["data"]);
    let unset = desk.post("pin", Some(&session), &json!({"pin": desk.pin}));
    assert_eq!(unset.status, StatusCode::CONFLICT);
    assert_eq!(unset.code(), "pin_not_set");

    let set = |password: &str, pin: &str| {
        desk.post(
            "pin/set",
            Some(&session),
            &json!({"password": password, "pin": pin}),
        )
    };
    refused(
        &desk.post("pin/set", None, &json!({})),
        StatusCode::UNAUTHORIZED,
        "Setting a PIN requires an active session. Sign in with password and TOTP first.",
    );
    refused(
        &set(&desk.password, "12345"),
        StatusCode::BAD_REQUEST,
        "PIN must be exactly 6 digits.",
    );
    refused(
        &set("wrong", &desk.pin),
        StatusCode::UNAUTHORIZED,
        "Invalid password.",
    );
    assert_eq!(set(&desk.password, &desk.pin).status, StatusCode::OK);
    assert_eq!(desk.status()["has_pin"], true);
    assert_eq!(
        desk.post("pin", Some(&session), &json!({"pin": desk.pin}))
            .status,
        StatusCode::OK
    );
}

#[test]
fn after_a_restart_the_authenticator_asks_for_a_new_sign_in() {
    let (mut desk, data) = Desk::with_account();
    let code = json!({"totp_code": desk.code(&secret(&data["totp_uri"]))});
    desk.signin = open(desk.dir.path(), &desk.now);
    let answer = desk.post("totp/enable", Some(&token(&data)), &code);
    assert_eq!(answer.status, StatusCode::CONFLICT);
    assert_eq!(answer.code(), "password_required");
    let session = token(&desk.login(None).body["data"]);
    assert_eq!(
        desk.post("totp/enable", Some(&session), &code).status,
        StatusCode::OK
    );
}

#[test]
fn the_setup_session_wipes_its_own_account_and_no_other() {
    let (desk, data) = Desk::with_account();
    refused(
        &desk.post("setup/reset", None, &json!({"password": desk.password})),
        StatusCode::UNAUTHORIZED,
        "Sign in to reset this account. You'll need your password.",
    );
    let daily = token(&desk.login(None).body["data"]);
    refused(
        &desk.post("setup/reset", Some(&daily), &json!({})),
        StatusCode::UNAUTHORIZED,
        "A setup session is required.",
    );
    let setup = token(&data);
    assert_eq!(
        desk.post("setup/reset", Some(&setup), &json!({})).status,
        StatusCode::OK
    );
    assert_eq!(desk.status()["is_setup"], false);
    assert_eq!(desk.check(&daily), Err(JwtRefusal::Unbound));
    assert_eq!(desk.create().status, StatusCode::CREATED);
    assert_eq!(desk.check(&setup), Err(JwtRefusal::Unbound));
}

#[test]
fn an_enrolled_account_is_recovered_only_with_everything() {
    let (desk, secret, session) = Desk::enrolled();
    let signed_out = desk.post("setup/regenerate-2fa", None, &json!({}));
    assert_eq!(signed_out.status, StatusCode::FORBIDDEN);
    assert_eq!(signed_out.body["authenticator_enrolled"], true);
    refused(
        &desk.post(
            "setup/reset",
            Some(&session),
            &json!({"password": desk.password}),
        ),
        StatusCode::FORBIDDEN,
        "Account recovery requires your password and the current authenticator code.",
    );
    refused(
        &desk.post(
            "setup/reset",
            Some(&session),
            &json!({"password": desk.password, "totp_code": desk.wrong_code(&secret)}),
        ),
        StatusCode::FORBIDDEN,
        "Invalid authenticator code.",
    );
    let all = json!({"password": desk.password, "totp_code": desk.code(&secret)});
    let fresh = desk.post("setup/regenerate-2fa", Some(&session), &all);
    assert_eq!(fresh.status, StatusCode::OK, "{:?}", fresh.body);
    assert_ne!(self::secret(&fresh.body["data"]["totp_uri"]), secret);
    assert_eq!(
        desk.status()["totp_enabled"],
        false,
        "to be confirmed again"
    );
}

#[test]
fn signing_out_ends_the_session_and_can_be_repeated() {
    let (desk, data) = Desk::with_account();
    let session = token(&data);
    refused(
        &desk.post("logout", None, &json!({})),
        StatusCode::UNAUTHORIZED,
        "A full session is required for logout.",
    );
    let conflicting = desk.send(
        Method::POST,
        "logout",
        &[
            ("authorization", format!("Bearer {session}")),
            ("cookie", "a=b; flinttrade_session=other".to_owned()),
        ],
        Vec::new(),
    );
    assert_eq!(conflicting.status, StatusCode::UNAUTHORIZED);
    assert!(desk.check(&session).is_ok());
    for _ in 0..2 {
        assert_eq!(
            desk.post("logout", Some(&session), &json!({})).status,
            StatusCode::OK
        );
    }
    assert_eq!(desk.check(&session), Err(JwtRefusal::Revoked));
}

#[test]
fn budgets_are_kept_and_a_form_is_refused() {
    let (desk, _) = Desk::with_account();
    for _ in 0..5 {
        desk.post("login", None, &json!({}));
    }
    refused(
        &desk.login(None),
        StatusCode::TOO_MANY_REQUESTS,
        "Too many requests. Please try again later.",
    );
    let form = desk.send(
        Method::POST,
        "logout",
        &[("content-type", "text/plain".to_owned())],
        b"{}".to_vec(),
    );
    refused(
        &form,
        StatusCode::UNSUPPORTED_MEDIA_TYPE,
        "Content-Type must be application/json",
    );
}

#[test]
fn a_state_that_cannot_be_read_admits_nobody() {
    let (desk, _) = Desk::with_account();
    std::fs::remove_file(desk.dir.path().join("auth_state.sqlite")).expect("remove");
    assert_eq!(desk.login(None).status, StatusCode::TOO_MANY_REQUESTS);
}

#[cfg(unix)]
#[test]
fn the_secret_is_made_once_and_private() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().expect("dir");
    let root = dir.path().join("workspace");
    let file = root.join("jwt_secret");
    flinttrade_engine::jwt::ensure_secret(&root).expect("made");
    let first = std::fs::read_to_string(&file).expect("read");
    assert_eq!(first.len(), 86, "64 bytes, as the Python makes them");
    let mode = |path: &Path| {
        let metadata = std::fs::metadata(path).expect("metadata");
        metadata.permissions().mode() & 0o777
    };
    assert_eq!((mode(&root), mode(&file)), (0o700, 0o600));
    flinttrade_engine::jwt::ensure_secret(&root).expect("kept");
    assert_eq!(std::fs::read_to_string(&file).expect("read"), first);
}

#[test]
fn setup_keeps_the_vaults_password_once() {
    let (desk, data) = Desk::with_account();
    let session = token(&data);
    let file = desk.dir.path().join("master_password");
    let first = json!({"master_password": "0123456789abcdef"});

    refused(
        &desk.post("setup/vault", None, &first),
        StatusCode::UNAUTHORIZED,
        "A setup session is required.",
    );
    let daily = desk.post("login", None, &json!({"password": desk.password}));
    refused(
        &desk.post("setup/vault", Some(&token(&daily.body["data"])), &first),
        StatusCode::UNAUTHORIZED,
        "A setup session is required.",
    );
    for unfit in ["", "seven77", " 0123456789", &"x".repeat(4097)] {
        refused(
            &desk.post(
                "setup/vault",
                Some(&session),
                &json!({"master_password": unfit}),
            ),
            StatusCode::BAD_REQUEST,
            "Enter a master password of at least 8 characters.",
        );
        *desk.now.lock().expect("clock") += 61.0;
    }
    assert!(!file.exists());

    let kept = desk.post("setup/vault", Some(&session), &first);
    assert_eq!(
        kept.body["data"],
        json!({"opened": true, "already_present": false})
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&file).expect("file").permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "the user's own");
    }

    let other = json!({"master_password": "another-password"});
    let again = desk.post("setup/vault", Some(&session), &other);
    assert_eq!(again.body["data"]["already_present"], true);
    assert_eq!(
        std::fs::read_to_string(&file).expect("file"),
        "0123456789abcdef"
    );

    // One that is there but can't be read is never written over.
    std::fs::write(&file, [0xff_u8; 12]).expect("spoil");
    refused(
        &desk.post("setup/vault", Some(&session), &other),
        StatusCode::INTERNAL_SERVER_ERROR,
        "The vault could not be opened.",
    );
    assert_eq!(std::fs::read(&file).expect("file"), [0xff_u8; 12]);
}

#[test]
fn the_password_changes_with_the_old_one_and_ends_the_other_sessions() {
    let (mut desk, secret, here) = Desk::enrolled();
    let elsewhere = token(&desk.login(Some(&desk.code(&secret))).body["data"]);
    let (old, new) = (desk.password.clone(), format!("pass-{}", random_digits(12)));
    let change = |token: Option<&str>, old: &str, code: bool, new: &str| {
        // Past the budgets of a minute.
        desk.wait(61.0);
        let code = if code {
            desk.code(&secret)
        } else {
            String::new()
        };
        let body = json!({"password": old, "totp_code": code, "new_password": new});
        desk.post("password", token, &body)
    };
    let held = Some(here.as_str());
    let signed_out = change(None, &old, true, &new);
    assert_eq!(signed_out.status, StatusCode::UNAUTHORIZED);
    let without_code = change(held, &old, false, &new);
    assert_eq!(without_code.status, StatusCode::FORBIDDEN);
    refused(
        &change(held, "wrong", true, &new),
        StatusCode::UNAUTHORIZED,
        "Invalid password.",
    );
    refused(
        &change(held, &old, true, "short"),
        StatusCode::BAD_REQUEST,
        "The new password needs at least 8 characters.",
    );
    assert!(desk.check(&here).is_ok(), "nothing changed yet");

    let changed = change(held, &old, true, &new);
    assert_eq!(changed.status, StatusCode::OK, "{:?}", changed.body);
    assert_eq!(changed.body["data"]["mode"], "practice");
    assert!(desk.check(&token(&changed.body["data"])).is_ok());
    assert!(desk.check(&here).is_err());
    assert!(desk.check(&elsewhere).is_err());

    desk.wait(61.0);
    let with_old = desk.login(Some(&desk.code(&secret)));
    assert_eq!(with_old.status, StatusCode::UNAUTHORIZED);
    desk.password = new;
    let with_new = desk.login(Some(&desk.code(&secret)));
    assert_eq!(with_new.status, StatusCode::OK, "{:?}", with_new.body);
}

#[test]
fn a_backup_code_gives_whoever_lost_the_phone_a_new_authenticator() {
    let (desk, data) = Desk::with_account();
    let first = secret(&data["totp_uri"]);
    let session = token(&data);
    let on = |code: String| desk.post("totp/enable", Some(&session), &json!({"totp_code": code}));
    assert_eq!(on(desk.code(&first)).status, StatusCode::OK);
    let backup = data["backup_codes"][3].as_str().expect("a code");
    let replace = |password: &str| {
        desk.post(
            "setup/regenerate-2fa",
            Some(&session),
            &json!({"password": password, "totp_code": backup}),
        )
    };
    assert_eq!(replace("wrong").status, StatusCode::UNAUTHORIZED);
    let made = replace(&desk.password);
    assert_eq!(made.status, StatusCode::OK, "{:?}", made.body);
    let second = secret(&made.body["data"]["totp_uri"]);
    assert_eq!(on(desk.code(&second)).status, StatusCode::OK);
    assert_eq!(
        replace(&desk.password).status,
        StatusCode::FORBIDDEN,
        "used, and gone with the first"
    );
}
