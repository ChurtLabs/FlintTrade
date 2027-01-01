//! "Delete everything" in the host: who may ask, what it says first, and the
//! helper that does it.

mod support;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Command;

use flinttrade_host::erase::EraseRoutes;
use flinttrade_host::signin::SignInRoutes;
use flinttrade_host::{Host, bind_loopback};
use flinttrade_store::erase::{Everything, What};
use flinttrade_store::{Workspace, WorkspaceLease};
use serde_json::{Value, json};
use support::random_secret;
use tokio::sync::watch;

const PIN: &str = "482913";

/// Leaves a mark where the helper would have started.
fn mark(root: &Path) -> std::io::Result<()> {
    std::fs::write(root.join("started"), "")
}

struct Computer {
    addr: SocketAddr,
    bearer: String,
    dir: tempfile::TempDir,
    _shutdown: watch::Sender<bool>,
}

impl Computer {
    async fn new() -> Self {
        let dir = tempfile::tempdir().expect("dir");
        let root = dir.path().join("workspace");
        std::fs::create_dir(&root).expect("workspace");
        std::fs::write(root.join("workspace.json"), "{}").expect("settings");
        std::fs::create_dir(dir.path().join("desk")).expect("desk");
        let workspace = Workspace::at(&root).expect("workspace");
        let everything = Everything::with(&workspace, vec![(What::Desk, dir.path().join("desk"))]);
        let listener = bind_loopback("127.0.0.1:0".parse().expect("addr"))
            .await
            .expect("listen");
        let addr = listener.local_addr().expect("addr");
        let host = Host::alone(None)
            .with_sign_in(SignInRoutes::open(&root).expect("sign-in"))
            .with_erase(EraseRoutes::with(&workspace, everything, mark));
        let (shutdown, receiver) = watch::channel(false);
        tokio::spawn(host.serve(listener, receiver));
        let account = json!({
            "username": "owner", "email": "owner@example.invalid",
            "password": random_secret(), "pin": PIN,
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

    fn started(&self) -> bool {
        self.dir.path().join("workspace/started").exists()
    }
}

#[tokio::test]
async fn it_takes_a_session_the_pin_and_a_yes() {
    let computer = Computer::new().await;
    let yes = json!({"pin": PIN, "sure": true});
    let (status, _) = support::send(computer.addr, "POST", "/v1/erase/start", &[], &yes).await;
    assert_eq!(status, 401);
    for (body, expected) in [
        (json!({"pin": PIN}), 400),
        (json!({"pin": PIN, "sure": false}), 400),
        (json!({"sure": true}), 400),
        (json!({"pin": "111111", "sure": true}), 401),
    ] {
        let (status, _) = computer.ask("POST", "/v1/erase/start", &body).await;
        assert_eq!(status, expected, "{body}");
    }
    let (status, body) = computer.ask("GET", "/v1/erase", &json!({})).await;
    assert_eq!(status, 200);
    let goes = body["data"]["goes"].as_array().expect("list");
    assert_eq!(goes.len(), 2);
    assert_eq!(goes[0]["what"], "workspace");
    assert_eq!(goes[1]["what"], "desk");
    assert_eq!(body["data"]["stays"], json!([]));
    assert_eq!(body["data"]["waiting_for_close"], false);
    assert!(!computer.started());

    let (status, body) = computer.ask("POST", "/v1/erase/start", &yes).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["data"]["waiting_for_close"], true);
    assert!(computer.started());
}

/// A home folder with everything FlintTrade keeps there.
fn home() -> (tempfile::TempDir, PathBuf, Vec<PathBuf>) {
    let dir = tempfile::tempdir().expect("home");
    let home = dir.path().canonicalize().expect("home");
    let workspace = home.join("workspace");
    let (desk, logs) = if cfg!(target_os = "macos") {
        (
            home.join("Library/Application Support/FlintTrade"),
            home.join("Library/Logs/FlintTrade"),
        )
    } else {
        (
            home.join("config/FlintTrade"),
            home.join("state/FlintTrade/logs"),
        )
    };
    for folder in [&workspace, &desk, &logs] {
        std::fs::create_dir_all(folder).expect("folder");
        std::fs::write(folder.join("file"), "x").expect("file");
    }
    std::fs::write(workspace.join("workspace.json"), "{}").expect("settings");
    std::fs::write(home.join("letter.txt"), "mine").expect("file");
    (dir, home, vec![workspace, desk, logs])
}

fn helper(home: &Path, workspace: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_flinttrade-host"));
    command
        .arg("--erase-everything")
        .arg(workspace)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("APPDATA", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("LOCALAPPDATA", home.join("state"));
    command
}

#[test]
fn the_helper_waits_for_flinttrade_and_then_deletes_it_all() {
    let (_dir, home, folders) = home();
    let workspace = Workspace::at(&folders[0]).expect("workspace");
    let running = WorkspaceLease::acquire(&workspace).expect("lease");
    let mut helper = helper(&home, &folders[0]).spawn().expect("starts");
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert!(helper.try_wait().expect("running").is_none());
    assert!(folders.iter().all(|folder| folder.join("file").is_file()));
    drop(running);
    assert!(helper.wait().expect("ends").success());
    for folder in &folders {
        assert!(!folder.exists(), "{}", folder.display());
    }
    assert!(home.join("letter.txt").is_file());
    let left = std::fs::read_dir(&home).expect("home").filter(|entry| {
        let name = entry.as_ref().expect("entry").file_name();
        name.to_string_lossy().contains("lock") || name.to_string_lossy().contains("delete")
    });
    assert_eq!(left.count(), 0);
}

#[test]
fn the_helper_leaves_a_note_when_it_could_not() {
    let (_dir, home, folders) = home();
    std::fs::remove_file(folders[0].join("workspace.json")).expect("removed");
    let ended = helper(&home, &folders[0]).status().expect("starts");
    assert!(!ended.success());
    assert!(folders.iter().all(|folder| folder.join("file").is_file()));
    let note = home.join("FlintTrade could not delete everything.txt");
    let note = std::fs::read_to_string(note).expect("note");
    assert!(note.contains(&*folders[0].to_string_lossy()), "{note}");
}
