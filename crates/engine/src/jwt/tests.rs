use std::sync::Mutex;

use base64::engine::general_purpose::URL_SAFE;
use serde_json::{Value, json};

use super::*;

/// The secret the PyJWT vector below was minted with. It is test data, not
/// a key: the vector proves Rust reads PyJWT's tokens byte for byte.
const PYJWT_SECRET: &str = "kQ2-vector-secret_for_tests_only";

/// The secret every other test signs with, fresh each run.
fn secret() -> &'static str {
    static SECRET: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SECRET.get_or_init(random_secret)
}

/// A fresh secret for this test run, so no key is written into the tests.
fn random_secret() -> String {
    use std::hash::{BuildHasher, Hasher};
    (0..4)
        .map(|_| {
            format!(
                "{:016x}",
                std::collections::hash_map::RandomState::new()
                    .build_hasher()
                    .finish()
            )
        })
        .collect()
}
const NOW: f64 = 1_800_000_000.5;

/// Minted by PyJWT 2.15.1 with `jwt.encode(claims, PYJWT_SECRET, algorithm="HS256")`.
const PYJWT_TOKEN: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJvcGVyYXRvciIsImlhdCI6MTcwMDAwMDAwMCwiZXhwIjo0MTAyNDQ0ODAwLCJ0eXBlIjoic2Vzc2lvbiIsImp0aSI6ImFiYzEyMyIsImxpdmVfbW9kZV91bmxvY2tlZCI6ZmFsc2UsIm1vZGUiOiJwcmFjdGljZSIsInNjb3BlcyI6WyJvcmRlcnMud3JpdGUiXSwib2lkIjoib3AtMSIsImVwb2NoIjozfQ.24HMiLxIDWmMpz95-W5mwCjJwkYnQdDDb4vEhZ-ubVk";

struct Fixed(Option<&'static str>);

impl SecretSource for Fixed {
    fn secret(&self) -> Option<Secret> {
        self.0.and_then(Secret::new)
    }
}

#[derive(Default)]
struct Ledger {
    revoked: Vec<String>,
    unreadable: bool,
    password_changed_at: f64,
    binding: Option<(String, i64)>,
    asked: Mutex<Vec<String>>,
}

impl SessionLedger for Ledger {
    fn jti_revoked(&self, jti: &str) -> Option<bool> {
        self.asked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(jti.to_owned());
        (!self.unreadable).then(|| self.revoked.iter().any(|r| r == jti))
    }

    fn password_changed_at(&self) -> Option<f64> {
        (!self.unreadable).then_some(self.password_changed_at)
    }

    fn session_binding(&self) -> Option<Option<(String, i64)>> {
        (!self.unreadable).then(|| self.binding.clone())
    }
}

fn bound() -> Ledger {
    Ledger {
        binding: Some(("op-1".to_owned(), 3)),
        ..Ledger::default()
    }
}

fn verifier(ledger: Ledger) -> JwtVerifier {
    JwtVerifier::with_clock(
        Box::new(Fixed(Some(secret()))),
        Box::new(ledger),
        Box::new(|| NOW),
    )
}

fn claims() -> Value {
    json!({
        "sub": "operator",
        "iat": 1_700_000_000,
        "exp": 4_102_444_800_u64,
        "type": "session",
        "jti": "abc123",
        "live_mode_unlocked": false,
        "mode": "practice",
        "oid": "op-1",
        "epoch": 3,
    })
}

fn mint_with(header: &Value, claims: &Value, secret: &str) -> String {
    let header = URL_SAFE_NO_PAD.encode(header.to_string());
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("key");
    mac.update(format!("{header}.{payload}").as_bytes());
    let signature = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    format!("{header}.{payload}.{signature}")
}

fn mint(claims: &Value) -> String {
    mint_with(&json!({"alg": "HS256", "typ": "JWT"}), claims, secret())
}

fn with(change: impl FnOnce(&mut serde_json::Map<String, Value>)) -> String {
    let mut claims = claims();
    change(claims.as_object_mut().expect("object"));
    mint(&claims)
}

#[test]
fn a_token_pyjwt_minted_reads_with_its_claims() {
    let pyjwt = JwtVerifier::with_clock(
        Box::new(Fixed(Some(PYJWT_SECRET))),
        Box::new(bound()),
        Box::new(|| NOW),
    );
    let claims = pyjwt.check(PYJWT_TOKEN).expect("valid");
    assert_eq!(claims["mode"], "practice");
    assert_eq!(claims["sub"], "operator");
    assert_eq!(claims["scopes"], json!(["orders.write"]));
}

#[test]
fn only_hs256_with_the_workspace_secret_is_read() {
    let verifier = verifier(bound());
    for alg in ["none", "HS384", "HS512", "RS256", "hs256", ""] {
        let token = mint_with(&json!({"alg": alg}), &claims(), secret());
        assert_eq!(verifier.check(&token), Err(JwtRefusal::Algorithm), "{alg}");
    }
    let unsigned = format!(
        "{}.{}.",
        URL_SAFE_NO_PAD.encode(json!({"alg": "none"}).to_string()),
        URL_SAFE_NO_PAD.encode(claims().to_string())
    );
    assert_eq!(verifier.check(&unsigned), Err(JwtRefusal::Malformed));
    let other_key = mint_with(&json!({"alg": "HS256"}), &claims(), &random_secret());
    assert_eq!(verifier.check(&other_key), Err(JwtRefusal::Signature));
    let no_alg = mint_with(&json!({"typ": "JWT"}), &claims(), secret());
    assert_eq!(verifier.check(&no_alg), Err(JwtRefusal::Algorithm));
}

#[test]
fn a_changed_claim_breaks_the_signature() {
    let token = mint(&claims());
    let mut parts: Vec<&str> = token.split('.').collect();
    let mut changed = claims();
    changed["mode"] = json!("live");
    changed["live_mode_unlocked"] = json!(true);
    let forged = URL_SAFE_NO_PAD.encode(changed.to_string());
    parts[1] = &forged;
    assert_eq!(
        verifier(bound()).check(&parts.join(".")),
        Err(JwtRefusal::Signature)
    );
}

#[test]
fn anything_unreadable_is_refused() {
    let verifier = verifier(bound());
    let token = mint(&claims());
    let padded = {
        let mut parts: Vec<String> = token.split('.').map(str::to_owned).collect();
        parts[1] = URL_SAFE.encode(claims().to_string());
        parts.join(".")
    };
    let cases = [
        String::new(),
        "abc".to_owned(),
        "a.b".to_owned(),
        format!("{token}.extra"),
        token.replace('.', ".."),
        format!("{token}é"),
        "x".repeat(MOST_TOKEN_BYTES + 1),
        padded,
    ];
    for case in &cases {
        assert!(verifier.check(case).is_err(), "{case:?}");
    }
    let not_object = mint_with(&json!({"alg": "HS256"}), &json!(["mode", "live"]), secret());
    assert_eq!(verifier.check(&not_object), Err(JwtRefusal::Claims));
    for header in [
        json!({"alg": "HS256", "crit": ["b64"]}),
        json!({"alg": "HS256", "b64": false}),
        json!({"alg": "HS256", "kid": 7}),
    ] {
        let token = mint_with(&header, &claims(), secret());
        assert_eq!(verifier.check(&token), Err(JwtRefusal::Header), "{header}");
    }
}

#[test]
fn the_time_claims_are_read_as_pyjwt_reads_them_and_required() {
    let verifier = verifier(bound());
    // exp must be later than now: exp <= now is expired, as in PyJWT.
    assert_eq!(
        verifier.check(&with(|c| {
            c.insert("exp".into(), json!(1_800_000_000));
        })),
        Err(JwtRefusal::Expired)
    );
    assert!(
        verifier
            .check(&with(|c| {
                c.insert("exp".into(), json!(1_800_000_001));
            }))
            .is_ok()
    );
    for name in ["exp", "iat", "jti"] {
        let token = with(|c| {
            c.remove(name);
        });
        assert!(verifier.check(&token).is_err(), "{name} is required");
    }
    for (name, value) in [("iat", json!(1_800_000_001)), ("nbf", json!(1_800_000_001))] {
        let token = with(|c| {
            c.insert(name.into(), value);
        });
        assert_eq!(
            verifier.check(&token),
            Err(JwtRefusal::NotYetValid),
            "{name}"
        );
    }
    for (name, value) in [
        ("exp", json!("4102444800")),
        ("iat", json!(true)),
        ("nbf", json!(null)),
        ("sub", json!(5)),
        ("jti", json!(9)),
        ("jti", json!("")),
    ] {
        let token = with(|c| {
            c.insert(name.into(), value.clone());
        });
        assert_eq!(
            verifier.check(&token),
            Err(JwtRefusal::Claims),
            "{name} {value}"
        );
    }
    // A fractional time is truncated toward zero, as Python's int does.
    assert_eq!(
        verifier.check(&with(|c| {
            c.insert("exp".into(), json!(1_800_000_000.9));
        })),
        Err(JwtRefusal::Expired)
    );
}

#[test]
fn an_audience_and_a_reset_token_are_refused() {
    let verifier = verifier(bound());
    for aud in [json!("flinttrade"), json!(null), json!([])] {
        let token = with(|c| {
            c.insert("aud".into(), aud.clone());
        });
        assert_eq!(verifier.check(&token), Err(JwtRefusal::Audience), "{aud}");
    }
    let reset = with(|c| {
        c.insert("type".into(), json!("reset"));
    });
    assert_eq!(verifier.check(&reset), Err(JwtRefusal::NotSession));
}

#[test]
fn a_revoked_jti_is_refused() {
    let ledger = Ledger {
        revoked: vec!["abc123".to_owned()],
        ..bound()
    };
    assert_eq!(
        verifier(ledger).check(&mint(&claims())),
        Err(JwtRefusal::Revoked)
    );
}

#[test]
fn a_token_from_before_the_last_password_change_is_refused() {
    // Issued at 1_700_000_000: two seconds of skew are allowed.
    let within = Ledger {
        password_changed_at: 1_700_000_002.0,
        ..bound()
    };
    assert!(verifier(within).check(&mint(&claims())).is_ok());
    let after = Ledger {
        password_changed_at: 1_700_000_002.5,
        ..bound()
    };
    assert_eq!(
        verifier(after).check(&mint(&claims())),
        Err(JwtRefusal::PasswordChanged)
    );
}

#[test]
fn a_token_must_name_the_current_operator_and_epoch() {
    let verifier = verifier(bound());
    for (name, value) in [
        ("oid", json!("op-2")),
        ("oid", json!(null)),
        ("epoch", json!(2)),
        ("epoch", json!(3.0)),
        ("epoch", json!("3")),
        ("epoch", json!(true)),
    ] {
        let token = with(|c| {
            c.insert(name.into(), value.clone());
        });
        assert_eq!(
            verifier.check(&token),
            Err(JwtRefusal::Unbound),
            "{name} {value}"
        );
    }
    let unbound = with(|c| {
        c.remove("oid");
        c.remove("epoch");
    });
    assert_eq!(verifier.check(&unbound), Err(JwtRefusal::Unbound));
    // Before the first account exists there is nothing to bind to.
    let before_account = super::JwtVerifier::with_clock(
        Box::new(Fixed(Some(secret()))),
        Box::new(Ledger::default()),
        Box::new(|| NOW),
    );
    assert!(before_account.check(&unbound).is_ok());
}

#[test]
fn no_secret_or_an_unreadable_ledger_refuses_every_token() {
    let token = mint(&claims());
    let no_secret =
        JwtVerifier::with_clock(Box::new(Fixed(None)), Box::new(bound()), Box::new(|| NOW));
    assert_eq!(no_secret.check(&token), Err(JwtRefusal::NoSecret));
    let blank = JwtVerifier::with_clock(
        Box::new(Fixed(Some("  \n"))),
        Box::new(bound()),
        Box::new(|| NOW),
    );
    assert_eq!(blank.check(&token), Err(JwtRefusal::NoSecret));
    let unreadable = Ledger {
        unreadable: true,
        ..bound()
    };
    assert_eq!(
        verifier(unreadable).check(&token),
        Err(JwtRefusal::LedgerUnavailable)
    );
    let nothing = JwtVerifier::with_clock(
        Box::new(Fixed(Some(secret()))),
        Box::new(NoLedger),
        Box::new(|| NOW),
    );
    assert_eq!(nothing.check(&token), Err(JwtRefusal::LedgerUnavailable));
}

struct Shared(std::sync::Arc<Ledger>);

impl SessionLedger for Shared {
    fn jti_revoked(&self, jti: &str) -> Option<bool> {
        self.0.jti_revoked(jti)
    }

    fn password_changed_at(&self) -> Option<f64> {
        self.0.password_changed_at()
    }

    fn session_binding(&self) -> Option<Option<(String, i64)>> {
        self.0.session_binding()
    }
}

#[test]
fn the_ledger_is_asked_only_after_the_signature_holds() {
    let ledger = std::sync::Arc::new(bound());
    let verifier = JwtVerifier::with_clock(
        Box::new(Fixed(Some(secret()))),
        Box::new(Shared(std::sync::Arc::clone(&ledger))),
        Box::new(|| NOW),
    );
    let forged = mint_with(&json!({"alg": "HS256"}), &claims(), &random_secret());
    assert!(verifier.check(&forged).is_err());
    let expired = with(|c| {
        c.insert("exp".into(), json!(1));
    });
    assert!(verifier.check(&expired).is_err());
    assert!(ledger.asked.lock().expect("lock").is_empty());
    assert!(verifier.check(&mint(&claims())).is_ok());
    assert_eq!(
        *ledger.asked.lock().expect("lock"),
        vec!["abc123".to_owned()]
    );
}

#[test]
fn the_workspace_secret_is_read_trimmed_from_its_file_and_kept() {
    let dir = tempfile::tempdir().expect("dir");
    let source = WorkspaceSecret::new(dir.path());
    assert!(source.secret().is_none(), "no file yet");
    std::fs::write(dir.path().join(SECRET_FILE), format!("  {}\n", secret())).expect("write");
    assert_eq!(source.secret(), Secret::new(secret()));
    std::fs::remove_file(dir.path().join(SECRET_FILE)).expect("remove");
    assert_eq!(source.secret(), Secret::new(secret()), "kept once read");
    assert_eq!(format!("{:?}", Secret::new(secret())), "Some(Secret(..))");
}
