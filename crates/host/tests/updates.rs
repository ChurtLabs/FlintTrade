//! The update routes in the host: who may use them, and what they say before
//! anything is downloaded.

mod support;

use std::net::SocketAddr;

use flinttrade_host::signin::SignInRoutes;
use flinttrade_host::updates::UpdateRoutes;
use flinttrade_host::{Host, bind_loopback};
use flinttrade_store::Workspace;
use serde_json::{Value, json};
use support::random_secret;
use tokio::sync::watch;

struct Computer {
    addr: SocketAddr,
    bearer: String,
    _dir: tempfile::TempDir,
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
            .with_updates(UpdateRoutes::new(
                &workspace,
                flinttrade_host::updates::start_rules(&workspace),
                flinttrade_host::updates::safety_notices(&workspace),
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
            _dir: dir,
            _shutdown: shutdown,
        }
    }

    async fn ask(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let headers = [("Authorization", self.bearer.as_str())];
        support::send(self.addr, method, path, &headers, body).await
    }
}

#[tokio::test]
async fn only_a_signed_in_user_may_look_or_install() {
    let computer = Computer::new().await;
    for (method, path) in [
        ("GET", "/v1/updates"),
        ("POST", "/v1/updates/install"),
        ("POST", "/v1/updates/go-back"),
    ] {
        let (status, _) = support::send(computer.addr, method, path, &[], &json!({})).await;
        assert_eq!(status, 401, "{method} {path}");
    }
}

#[tokio::test]
async fn it_says_where_things_stand_and_asks_before_it_installs() {
    let computer = Computer::new().await;
    let (status, body) = computer.ask("GET", "/v1/updates", &json!({})).await;
    assert_eq!(status, 200, "{body}");
    // This test was built from source.
    assert_eq!(body["data"]["can_update"], false);
    assert_eq!(body["data"]["looks_by_itself"], true);
    assert_eq!(body["data"]["waiting_for_close"], false);
    assert!(
        body["data"]["rules"]["in_use"].as_u64() >= Some(1),
        "{body}"
    );
    assert_eq!(body["data"]["rules"]["from_next_start"], Value::Null);
    assert_eq!(body["data"]["safety_notices"], json!([]));

    let off = json!({"look": false});
    let (_, body) = computer.ask("POST", "/v1/updates/settings", &off).await;
    assert_eq!(body["data"]["looks_by_itself"], false);

    let (status, body) = computer
        .ask("POST", "/v1/updates/install", &json!({}))
        .await;
    assert_eq!(status, 409, "{body}");
    assert!(body.to_string().contains("open positions"), "{body}");
    let anyway = json!({"anyway": true});
    let (status, body) = computer.ask("POST", "/v1/updates/install", &anyway).await;
    assert_eq!(status, 409, "{body}");
    assert!(body.to_string().contains("not been downloaded"), "{body}");
    let (_, body) = computer.ask("POST", "/v1/updates/go-back", &anyway).await;
    assert!(body.to_string().contains("no version to go back"), "{body}");
}
