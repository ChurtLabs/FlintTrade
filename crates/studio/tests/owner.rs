//! Contract tests for owning the Studio: the desktop sign-in and FlintTrade's
//! keys, against the fixtures written from the pinned Unsloth source (see
//! `fixtures/README.md`).

use flinttrade_studio::client::read;
use flinttrade_studio::client::{AnswerError, Method, Route};
use flinttrade_studio::key::Access;
use flinttrade_studio::launch::StudioAddress;
use flinttrade_studio::owner::{
    DesktopSecret, KEY_DAYS, KeyList, MintFailed, Revoked, SignIn, create_key, desktop_login,
    list_keys, read_created_key, read_sign_in, revoke_key, stale_keys,
};
use serde_json::{Value, json};

fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn address() -> StudioAddress {
    StudioAddress::local(5120).unwrap()
}

fn secret() -> DesktopSecret {
    DesktopSecret::from_file(format!("desktop-{}\n", "Zx_9-".repeat(12) + "abcd")).unwrap()
}

fn header<'a>(headers: &'a [(&'static str, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v.as_str())
}

fn session() -> flinttrade_studio::owner::Session {
    match read_sign_in(200, &fixture("desktop_login.json")).unwrap() {
        SignIn::Signed(session) => session,
        SignIn::AccountsInUse => panic!("one account"),
    }
}

#[test]
fn the_desktop_sign_in_sends_the_secret_and_keeps_only_the_session() {
    let request = desktop_login(address(), &secret());
    assert_eq!(request.route, Route::DesktopLogin);
    assert_eq!(request.method, Method::Post);
    assert_eq!(request.url, "http://127.0.0.1:5120/api/auth/desktop-login");
    assert_eq!(header(&request.headers, "Authorization"), None);
    let sent: Value = serde_json::from_slice(request.body.as_deref().unwrap()).unwrap();
    assert_eq!(
        sent,
        json!({ "secret": format!("desktop-{}", "Zx_9-".repeat(12) + "abcd") })
    );
    assert!(
        !format!("{request:?}").contains("Zx_9-"),
        "Debug shows the secret"
    );

    let session = session();
    assert_eq!(format!("{session:?}"), "Session(..)");
    assert!(matches!(
        read_sign_in(200, &fixture("desktop_login_accounts.json")).unwrap(),
        SignIn::AccountsInUse
    ));
    assert_eq!(
        read_sign_in(401, &fixture("error_desktop.json")).unwrap_err(),
        AnswerError::Unauthorized
    );
    assert!(matches!(
        read_sign_in(200, br#"{"access_token":"a b","token_type":"bearer"}"#),
        Err(AnswerError::Unreadable(_))
    ));
    assert!(matches!(
        read_sign_in(200, br#"{"access_token":"abc","token_type":"mac"}"#),
        Err(AnswerError::Unreadable(_))
    ));
}

#[test]
fn keys_are_listed_and_only_ours_revoked() {
    let session = session();
    let request = list_keys(address(), &session);
    assert_eq!(request.method, Method::Get);
    assert_eq!(request.url, "http://127.0.0.1:5120/api/auth/api-keys");
    assert_eq!(
        header(&request.headers, "Authorization"),
        Some("Bearer fixture-header.fixture-claims.fixture-session_01")
    );
    assert!(!format!("{request:?}").contains("fixture-session"));

    let list: KeyList = read(200, &fixture("api_keys.json")).unwrap();
    assert_eq!(list.api_keys.len(), 4);
    assert_eq!(stale_keys(&list), [7, 8]);

    let revoke = revoke_key(address(), &session, 7);
    assert_eq!(revoke.route, Route::RevokeApiKey);
    assert_eq!(revoke.method, Method::Delete);
    assert_eq!(revoke.url, "http://127.0.0.1:5120/api/auth/api-keys/7");
    assert_eq!(revoke.body, None);
    let revoked: Revoked = read(200, &fixture("api_key_revoked.json")).unwrap();
    assert_eq!(revoked.detail, "API key revoked");
    assert!(matches!(
        read::<KeyList>(403, &fixture("error_keys_forbidden.json")),
        Err(AnswerError::Forbidden)
    ));
}

#[test]
fn a_key_is_minted_under_its_name_for_a_day() {
    let session = session();
    let request = create_key(address(), &session, Access::Full);
    assert_eq!(request.method, Method::Post);
    assert_eq!(request.url, "http://127.0.0.1:5120/api/auth/api-keys");
    let sent: Value = serde_json::from_slice(request.body.as_deref().unwrap()).unwrap();
    assert_eq!(
        sent,
        json!({ "name": "flinttrade-engine", "expires_in_days": KEY_DAYS })
    );

    let (key, info) =
        read_created_key(200, &fixture("api_key_created.json"), Access::Full).unwrap();
    assert_eq!(key.access(), Access::Full);
    assert_eq!(key.bearer(), "Bearer sk-unsloth-fixturekey01_ab-CD");
    assert_eq!(info.id, 9);
    assert_eq!(
        read_created_key(200, &fixture("api_key_created.json"), Access::Inference).unwrap_err(),
        MintFailed::WrongName("flinttrade-engine".to_owned())
    );
    assert!(matches!(
        read_created_key(401, &fixture("error_unauthorized.json"), Access::Full),
        Err(MintFailed::Answer(AnswerError::Unauthorized))
    ));
}
