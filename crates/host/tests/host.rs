//! What the host answers with no parts at all, and where it listens.

mod support;

use flinttrade_host::{Host, bind_loopback};
use serde_json::json;
use tokio::sync::watch;

#[tokio::test]
async fn what_no_part_serves_is_said_to_be_missing() {
    let listener = bind_loopback("127.0.0.1:0".parse().expect("addr"))
        .await
        .expect("listen");
    let addr = listener.local_addr().expect("addr");
    let (_stop, stopped) = watch::channel(false);
    tokio::spawn(Host::new().serve(listener, stopped));

    let none = json!({});
    let (status, body) = support::send(addr, "GET", "/healthz", &[], &none).await;
    assert_eq!((status, body), (200, json!({"status": "ok"})));
    for (method, path) in [("GET", "/"), ("POST", "/healthz"), ("GET", "/api/v1/else")] {
        let (status, body) = support::send(addr, method, path, &[], &none).await;
        assert_eq!(status, 503, "{method} {path}");
        assert_eq!(body["status"], "error", "{method} {path}");
    }
}

#[tokio::test]
async fn refuses_to_listen_beyond_loopback() {
    let error = bind_loopback("0.0.0.0:0".parse().expect("addr")).await;
    assert!(error.is_err());
}
