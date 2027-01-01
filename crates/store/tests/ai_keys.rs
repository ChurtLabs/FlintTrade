//! The keys at AI providers.

use std::path::Path;

use flinttrade_store::account::keep_vault_password;
use flinttrade_store::ai_keys::{AI_KEYS_FILE, AiKeyError, AiKeys};

const KEY: &str = "sk-pretend-0123456789";

fn with_vault(root: &Path) -> AiKeys {
    keep_vault_password(root, "a long enough pretend password").expect("password");
    AiKeys::new(root)
}

fn edit(root: &Path, change: impl Fn(&str) -> String) {
    let path = root.join(AI_KEYS_FILE);
    let text = std::fs::read_to_string(&path).expect("read");
    let changed = change(&text);
    assert_ne!(changed, text);
    std::fs::write(path, changed).expect("write");
}

#[test]
fn a_key_is_kept_encrypted_and_comes_back() {
    let dir = tempfile::tempdir().expect("dir");
    let keys = with_vault(dir.path());
    assert!(keys.connected().expect("none").is_empty());
    keys.keep("open_ai", None, Some(KEY)).expect("kept");
    keys.keep("own_server", Some("http://127.0.0.1:1/v1"), None)
        .expect("kept");
    let text = std::fs::read_to_string(dir.path().join(AI_KEYS_FILE)).expect("file");
    assert!(!text.contains("pretend"), "{text}");

    let keys = AiKeys::new(dir.path());
    assert_eq!(keys.key("open_ai").expect("key").as_deref(), Some(KEY));
    assert_eq!(keys.key("own_server").expect("none"), None);
    let connected = keys.connected().expect("connected");
    assert!(connected["open_ai"].has_key && !connected["own_server"].has_key);

    assert!(keys.forget("open_ai").expect("forgotten"));
    assert!(!keys.forget("open_ai").expect("forgotten"));
    assert_eq!(keys.key("open_ai").expect("none"), None);
}

#[test]
fn a_key_needs_the_vaults_password() {
    let dir = tempfile::tempdir().expect("dir");
    let keys = AiKeys::new(dir.path());
    let refused = keys.keep("open_ai", None, Some(KEY));
    assert!(matches!(refused, Err(AiKeyError::NoVault)));
    assert!(!dir.path().join(AI_KEYS_FILE).exists());
}

#[test]
fn a_key_does_not_open_for_another_address_or_provider() {
    let dir = tempfile::tempdir().expect("dir");
    let keys = with_vault(dir.path());
    keys.keep("other", Some("https://a.example/v1"), Some(KEY))
        .expect("kept");
    edit(dir.path(), |text| text.replace("a.example", "b.example"));
    assert!(matches!(keys.key("other"), Err(AiKeyError::Unopened)));
    edit(dir.path(), |text| {
        text.replace("b.example", "a.example")
            .replace("other", "grok")
    });
    assert!(matches!(keys.key("grok"), Err(AiKeyError::Unopened)));
}

#[test]
fn a_broken_file_is_not_written_over() {
    let dir = tempfile::tempdir().expect("dir");
    let keys = with_vault(dir.path());
    std::fs::create_dir_all(dir.path().join("secrets")).expect("folder");
    std::fs::write(dir.path().join(AI_KEYS_FILE), "{").expect("write");
    let refused = keys.keep("open_ai", None, Some(KEY));
    assert!(matches!(refused, Err(AiKeyError::Unreadable)));
    let text = std::fs::read_to_string(dir.path().join(AI_KEYS_FILE)).expect("file");
    assert_eq!(text, "{");
}

#[cfg(unix)]
#[test]
fn only_the_user_can_read_the_file() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = tempfile::tempdir().expect("dir");
    let keys = with_vault(dir.path());
    keys.keep("open_ai", None, Some(KEY)).expect("kept");
    let file = std::fs::metadata(dir.path().join(AI_KEYS_FILE)).expect("file");
    assert_eq!(file.permissions().mode() & 0o077, 0);
}
