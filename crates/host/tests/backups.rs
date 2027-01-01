//! The backup routes in the host: set up, make, check, and a restore that goes
//! in at the next start.

mod support;

use std::net::SocketAddr;

use flinttrade_host::backups::BackupRoutes;
use flinttrade_host::signin::SignInRoutes;
use flinttrade_host::{Host, bind_loopback};
use flinttrade_store::Workspace;
use flinttrade_store::backup::Backups;
use serde_json::{Value, json};
use support::random_secret;
use tokio::sync::watch;

struct Computer {
    addr: SocketAddr,
    bearer: String,
    dir: tempfile::TempDir,
    _shutdown: watch::Sender<bool>,
}

impl Computer {
    async fn new() -> Self {
        let dir = tempfile::tempdir().expect("dir");
        let workspace = Workspace::at(dir.path()).expect("workspace");
        let listener = bind_loopback("127.0.0.1:0".parse().expect("addr"))
            .await
            .expect("listen");
        let addr = listener.local_addr().expect("addr");
        let host = Host::alone(None)
            .with_sign_in(SignInRoutes::open(dir.path()).expect("sign-in"))
            .with_backups(BackupRoutes::with(
                &workspace,
                Backups::new(&workspace, None),
            ));
        let (shutdown, receiver) = watch::channel(false);
        tokio::spawn(host.serve(listener, receiver));
        let account = json!({
            "username": "owner", "email": "owner@example.invalid",
            "password": random_secret(), "pin": "",
        });
        let (status, made) = support::send(addr, "POST", "/v1/auth/setup", &[], &account).await;
        assert_eq!(status, 201, "{made}");
        let token = made["data"]["token"].as_str().expect("token");
        Self {
            addr,
            bearer: format!("Bearer {token}"),
            dir,
            _shutdown: shutdown,
        }
    }

    async fn ask(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let headers = [("Authorization", self.bearer.as_str())];
        support::send(self.addr, method, path, &headers, body).await
    }
}

const PASSPHRASE: &str = "monsoon ledger 2026";

#[tokio::test]
async fn only_a_signed_in_user_may_see_or_make_backups() {
    let computer = Computer::new().await;
    for (method, path) in [
        ("GET", "/v1/backups"),
        ("POST", "/v1/backups/setup"),
        ("POST", "/v1/backups/restore"),
    ] {
        let (status, _) = support::send(computer.addr, method, path, &[], &json!({})).await;
        assert_eq!(status, 401, "{method} {path}");
    }
}

#[tokio::test]
async fn a_backup_is_set_up_made_checked_and_restored_at_the_next_start() {
    let computer = Computer::new().await;
    let notes = computer.dir.path().join("notes.txt");
    std::fs::write(&notes, "before").expect("notes");
    let (status, body) = computer.ask("GET", "/v1/backups", &json!({})).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["data"]["set_up"], Value::Null);
    let (status, _) = computer.ask("POST", "/v1/backups/make", &json!({})).await;
    assert_eq!(status, 409);

    let (status, _) = computer
        .ask("POST", "/v1/backups/setup", &json!({"passphrase": "short"}))
        .await;
    assert_eq!(status, 400);
    let choices = json!({"passphrase": PASSPHRASE, "keep_daily": 7});
    let (status, body) = computer.ask("POST", "/v1/backups/setup", &choices).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["data"]["set_up"]["keep_daily"], 7);
    assert!(!body.to_string().contains(PASSPHRASE), "{body}");

    let (_, body) = computer.ask("POST", "/v1/backups/make", &json!({})).await;
    let file = body["data"]["backups"][0]["path"].clone();
    let wrong = json!({"path": file, "passphrase": "another one entirely"});
    let (status, body) = computer.ask("POST", "/v1/backups/check", &wrong).await;
    // Not 401, which means signed out.
    assert_eq!(status, 400, "{body}");
    let right = json!({"path": file, "passphrase": PASSPHRASE});
    let (status, _) = computer.ask("POST", "/v1/backups/check", &right).await;
    assert_eq!(status, 200);

    std::fs::write(&notes, "after").expect("notes");
    let (_, body) = computer.ask("POST", "/v1/backups/restore", &right).await;
    assert_eq!(body["data"]["waiting_restore"]["path"], file, "{body}");
    assert_eq!(std::fs::read_to_string(&notes).expect("notes"), "after");

    let workspace = Workspace::at(computer.dir.path()).expect("workspace");
    assert!(workspace.restore_waits());
    // As the desk has it done, before it opens any of the files itself.
    let ended = std::process::Command::new(env!("CARGO_BIN_EXE_flinttrade-host"))
        .arg("--finish-restore")
        .env("FLINTTRADE_WORKSPACE_DIR", computer.dir.path())
        .env("HOME", computer.dir.path())
        .env("XDG_CONFIG_HOME", computer.dir.path().join("config"))
        .status()
        .expect("run");
    assert!(ended.success() && !workspace.restore_waits());
    let last = Backups::new(&workspace, None).last_restore();
    assert_eq!(last.expect("restored").error, None);
    assert_eq!(std::fs::read_to_string(&notes).expect("notes"), "before");
    let (status, body) = computer.ask("GET", "/v1/backups", &json!({})).await;
    assert_eq!(status, 200, "still signed in: {body}");
    assert_eq!(body["data"]["waiting_restore"], Value::Null);
    assert_eq!(body["data"]["last_restore"]["accounts"], "to_connect");
}
