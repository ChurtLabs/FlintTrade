//! The report routes in the host: the choice, a report shown before it goes,
//! and what is sent.

mod support;

use std::net::SocketAddr;

use flinttrade_host::reports::{ReportRoutes, Sender};
use flinttrade_host::signin::SignInRoutes;
use flinttrade_host::{Host, bind_loopback};
use flinttrade_report::{App, Choice, Facts, Reports};
use flinttrade_store::Workspace;
use serde_json::{Value, json};
use support::random_secret;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};

struct Computer {
    addr: SocketAddr,
    bearer: String,
    reports: Reports,
    sender: Sender,
    _dir: tempfile::TempDir,
    _shutdown: watch::Sender<bool>,
}

impl Computer {
    async fn new(receiver: Option<&str>) -> Self {
        let dir = tempfile::tempdir().expect("dir");
        let workspace = Workspace::at(dir.path()).expect("workspace");
        let reports = Reports::at(dir.path().join("logs/problem-reports"));
        let sender = Sender::new(reports.clone(), receiver);
        let listener = bind_loopback("127.0.0.1:0".parse().expect("addr"))
            .await
            .expect("listen");
        let addr = listener.local_addr().expect("addr");
        let host = Host::alone(None)
            .with_sign_in(SignInRoutes::open(dir.path()).expect("sign-in"))
            .with_reports(ReportRoutes::new(&workspace, sender.clone()));
        let (shutdown, stopped) = watch::channel(false);
        tokio::spawn(host.serve(listener, stopped));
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
            reports,
            sender,
            _dir: dir,
            _shutdown: shutdown,
        }
    }

    async fn ask(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let headers = [("Authorization", self.bearer.as_str())];
        support::send(self.addr, method, path, &headers, body).await
    }

    fn crash(&self) -> String {
        let facts = Facts {
            crash: Some(App::Engine),
            ..Facts::default()
        };
        let report = self.reports.crashed(facts).expect("kept").expect("new");
        report.number
    }
}

/// A stand-in for the receiving page. It answers each request with `answer`
/// and hands over the whole request as it came.
async fn receiving_page(answer: &'static str) -> (String, mpsc::UnboundedReceiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("listen");
    let address = format!("http://{}/report", listener.local_addr().expect("addr"));
    let (got, requests) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut request = Vec::new();
            let mut part = [0_u8; 4096];
            loop {
                let read = stream.read(&mut part).await.expect("read");
                request.extend_from_slice(&part[..read]);
                let text = String::from_utf8_lossy(&request).into_owned();
                let whole = text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                    head.to_lowercase().lines().any(|line| {
                        line.strip_prefix("content-length: ")
                            .is_some_and(|length| length.parse() == Ok(body.len()))
                    })
                });
                if whole || read == 0 {
                    let _ = got.send(text);
                    break;
                }
            }
            let head =
                format!("HTTP/1.1 {answer}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            stream.write_all(head.as_bytes()).await.expect("answer");
        }
    });
    (address, requests)
}

#[tokio::test]
async fn only_a_signed_in_user_may_see_or_send_reports() {
    let computer = Computer::new(None).await;
    for (method, path) in [
        ("GET", "/v1/reports"),
        ("POST", "/v1/reports/settings"),
        ("POST", "/v1/reports/send"),
    ] {
        let (status, _) = support::send(computer.addr, method, path, &[], &json!({})).await;
        assert_eq!(status, 401, "{method} {path}");
    }
}

#[tokio::test]
async fn what_is_sent_is_the_text_the_user_saw_and_nothing_else() {
    let (address, mut requests) = receiving_page("204 No Content").await;
    let computer = Computer::new(Some(&address)).await;
    let (_, body) = computer.ask("GET", "/v1/reports", &json!({})).await;
    assert_eq!(body["data"]["choice"], "ask");
    assert_eq!(body["data"]["chosen"], false);
    assert_eq!(body["data"]["can_send"], true);

    let problem = json!({
        "screen": "order", "broker": "upstox", "broker_code": "UDAPI100050",
        "mode": "practice", "note": "client AB1234 can't place", "account": "AB1234",
    });
    let (status, body) = computer.ask("POST", "/v1/reports/write", &problem).await;
    assert_eq!(status, 200, "{body}");
    assert!(!body.to_string().contains("AB1234"), "{body}");
    let written = &body["data"]["written"];
    assert_eq!(body["data"]["waiting"][0], *written);
    assert!(
        requests.try_recv().is_err(),
        "nothing goes before the user says so"
    );

    let number = json!({"number": written["number"]});
    let (status, body) = computer.ask("POST", "/v1/reports/send", &number).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["data"]["waiting"], json!([]));
    assert_eq!(body["data"]["sent"][0]["number"], written["number"]);
    let request = requests.recv().await.expect("request");
    let (head, sent) = request.split_once("\r\n\r\n").expect("head");
    assert_eq!(Some(sent), written["text"].as_str());
    let mut names: Vec<_> = head
        .lines()
        .skip(1)
        .filter_map(|line| Some(line.split_once(':')?.0.to_lowercase()))
        .collect();
    names.sort_unstable();
    // Nothing that names the program, the system or the user.
    let expected = [
        "accept",
        "accept-encoding",
        "content-length",
        "content-type",
        "host",
    ];
    assert!(
        names.iter().all(|name| expected.contains(&name.as_str())),
        "{names:?}"
    );

    let (_, _) = computer.ask("POST", "/v1/reports/send", &number).await;
    assert!(requests.try_recv().is_err(), "it goes once");
}

#[tokio::test]
async fn a_report_that_did_not_go_stays() {
    let (address, _requests) = receiving_page("500 Internal Server Error").await;
    for (receiver, status) in [(None, 409), (Some(address.as_str()), 502)] {
        let computer = Computer::new(receiver).await;
        let number = json!({"number": computer.crash()});
        let (got, body) = computer.ask("POST", "/v1/reports/send", &number).await;
        assert_eq!(got, status, "{body}");
        let (_, body) = computer.ask("GET", "/v1/reports", &json!({})).await;
        assert_eq!(body["data"]["waiting"][0]["number"], number["number"]);
        let (got, _) = computer.ask("POST", "/v1/reports/delete", &number).await;
        assert_eq!(got, 200);
        let (got, _) = computer.ask("POST", "/v1/reports/delete", &number).await;
        assert_eq!(got, 404);
    }
}

#[tokio::test]
async fn crash_reports_go_by_themselves_only_when_the_user_chose_that() {
    let (address, mut requests) = receiving_page("204 No Content").await;
    let computer = Computer::new(Some(&address)).await;
    let crash = computer.crash();
    let written = computer.reports.write(Facts::default(), "it froze");
    let written = written.expect("written").number;
    computer.sender.send_waiting().await;
    assert!(requests.try_recv().is_err(), "ask is how it starts");

    let choice = json!({"choice": "send"});
    let (status, _) = computer.ask("POST", "/v1/reports/settings", &choice).await;
    assert_eq!(status, 200);
    computer.sender.send_waiting().await;
    assert!(requests.recv().await.expect("sent").contains(&crash));
    let waiting = computer.reports.waiting();
    assert_eq!(waiting.len(), 1, "the user's own words wait for the user");
    assert_eq!(waiting[0].number, written);

    computer.crash();
    let (_, body) = computer
        .ask("POST", "/v1/reports/settings", &json!({"choice": "never"}))
        .await;
    let waiting = body["data"]["waiting"].as_array().expect("waiting");
    assert_eq!(waiting.len(), 1, "only the crash is deleted");
    assert_eq!(waiting[0]["number"], written);
    assert_eq!(computer.reports.settings().choice, Choice::Never);
    let bad = json!({"choice": "sometimes"});
    let (status, _) = computer.ask("POST", "/v1/reports/settings", &bad).await;
    assert_eq!(status, 400);
}

#[tokio::test]
async fn a_name_that_is_not_on_the_list_is_refused() {
    let computer = Computer::new(None).await;
    for problem in [
        json!({"screen": "asha"}),
        json!({"broker": 7}),
        json!({"mode": "AB1234"}),
    ] {
        let (status, _) = computer.ask("POST", "/v1/reports/write", &problem).await;
        assert_eq!(status, 400, "{problem}");
    }
    assert!(computer.reports.waiting().is_empty());
}
