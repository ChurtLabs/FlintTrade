//! The host's program, run as the user's computer runs it.

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use serde_json::{Value, json};

fn start(home: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_flinttrade-host"))
        .args(["--listen", "127.0.0.1:0", "--stop-with-stdin"])
        .env_clear()
        .env("HOME", home)
        .env("APPDATA", home)
        .env(
            "SystemRoot",
            std::env::var_os("SystemRoot").unwrap_or_default(),
        )
        // Never this computer's own keychain.
        .env("FLINTTRADE_SYSTEM_KEYCHAIN", "off")
        .env("FLINTTRADE_WORKSPACE_DIR", home.join("flinttrade"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start")
}

/// Where `host` listens, once it does.
fn ready(host: &mut Child) -> String {
    BufReader::new(host.stdout.take().expect("stdout"))
        .lines()
        .map(|line| line.expect("line"))
        .find_map(|line| {
            line.strip_prefix("FLINTTRADE_HOST_READY listen=")
                .map(str::to_owned)
        })
        .expect("ready before the end")
}

fn ask(address: &str, line: &str, body: &str) -> (u16, String) {
    ask_as(address, line, "", body)
}

/// The same with a session, and the answer's JSON.
fn told(address: &str, session: &str, line: &str, body: &Value) -> (u16, Value) {
    let (status, answer) = ask_as(address, line, session, &body.to_string());
    let text = answer.split_once("\r\n\r\n").expect("a body").1;
    let json = text.find('{').zip(text.rfind('}'));
    let json = json.map_or("null", |(from, to)| &text[from..=to]);
    (status, serde_json::from_str(json).expect("JSON"))
}

fn ask_as(address: &str, line: &str, session: &str, body: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(address).expect("connect");
    write!(
        stream,
        "{line} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {session}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .expect("send");
    let mut answer = String::new();
    stream.read_to_string(&mut answer).expect("answer");
    let status = answer
        .split(' ')
        .nth(1)
        .and_then(|code| code.parse().ok())
        .expect("status");
    (status, answer)
}

#[test]
fn it_starts_on_a_new_computer_and_says_what_is_not_there_yet() {
    let home = tempfile::tempdir().expect("tempdir");
    let mut host = start(home.path());
    let address = ready(&mut host);

    let (status, answer) = ask(&address, "GET /healthz", "");
    assert_eq!(status, 200, "{answer}");
    let (status, answer) = ask(&address, "GET /v1/auth/status", "");
    assert_eq!(status, 200, "{answer}");
    assert!(answer.contains("\"is_setup\":false"), "{answer}");
    let (status, answer) = ask(&address, "GET /api/v1/positions", "");
    assert_eq!(status, 503, "{answer}");
    assert!(answer.contains("not in this version yet"), "{answer}");
    // The broker accounts want a session.
    let upstox = r#"{"adapter_id":"upstox","account_id":"main"}"#;
    let (status, answer) = ask(&address, "POST /api/v1/native/oauth/start", upstox);
    assert_eq!(status, 401, "{answer}");
    // So are the orders.
    let (status, answer) = ask(&address, "POST /api/v1/orders/place", "{}");
    assert_eq!(status, 401, "{answer}");
    let (status, answer) = ask(&address, "GET /v1/sandbox/funds", "");
    assert_eq!(status, 401, "{answer}");

    // One FlintTrade to a workspace.
    let second = start(home.path()).wait_with_output().expect("second");
    assert!(!second.status.success());

    host.kill().expect("stop");
    host.wait().expect("ended");
    // Stopped like that, it still leaves a workspace the next one opens.
    let mut again = start(home.path());
    let ready = BufReader::new(again.stdout.take().expect("stdout"))
        .lines()
        .map_while(Result::ok)
        .any(|line| line.starts_with("FLINTTRADE_HOST_READY"));
    assert!(ready);
    // The desk is gone: so is the host, in order.
    drop(again.stdin.take());
    assert!(again.wait().expect("ended").success());
}

#[test]
fn practice_limits_and_the_kill_switch_work_and_are_audited() {
    let home = tempfile::tempdir().expect("tempdir");
    let mut host = start(home.path());
    let address = ready(&mut host);
    let password = format!("{:x}-Aa!{}", std::process::id(), address);
    let owner = json!({"username": "owner", "email": "owner@example.invalid",
        "password": password, "pin": "483920"});
    let (status, made) = told(&address, "", "POST /v1/auth/setup", &owner);
    assert_eq!(status, 201, "{made}");
    let session = made["data"]["token"].as_str().expect("a token").to_owned();
    let as_owner = |line: &str, body: &Value| told(&address, &session, line, body);

    let (status, limits) = as_owner("GET /api/v1/safety/limits", &Value::Null);
    assert_eq!(status, 200, "{limits}");
    let (status, funds) = as_owner("GET /v1/sandbox/funds", &Value::Null);
    assert_eq!(status, 200, "{funds}");
    let (status, money) = as_owner(
        "POST /v1/sandbox/config",
        &json!({"starting_capital": "250000"}),
    );
    assert_eq!(status, 200, "{money}");
    assert_eq!(money["data"]["current"], "250000", "{money}");
    // Checked here: no broker is connected, so there is no price for it.
    let order = json!({"symbol": "RELIANCE", "exchange": "NSE", "action": "BUY",
        "quantity": 1, "product": "MIS", "order_type": "MARKET"});
    let (_, answer) = as_owner("POST /api/v1/orders/place", &order);
    let words = answer["message"].as_str().expect("words");
    assert!(!words.contains("not in this version yet"), "{answer}");

    let (status, pressed) = as_owner(
        "POST /api/v1/safety/kill-switch",
        &json!({"action": "close"}),
    );
    assert_eq!(status, 200, "{pressed}");
    let pin = json!({"pin": "483920"});
    let (status, off) = as_owner("DELETE /api/v1/safety/kill-switch", &pin);
    assert_eq!(status, 200, "{off}");

    // Both changes are in the audit log, which never holds the session.
    let (status, log) = as_owner("GET /v1/audit/events?limit=10", &Value::Null);
    assert_eq!(status, 200, "{log}");
    let text = log.to_string();
    for event in ["KILL_SWITCH_ACTIVATED", "KILL_SWITCH_RESET"] {
        assert!(text.contains(event), "{event}: {text}");
    }
    assert!(!text.contains(&session), "no session in the audit");

    // A change of mode ends the session it was asked with.
    let back = json!({"mode": "practice"});
    let (status, body) = as_owner("POST /v1/auth/mode", &back);
    assert_eq!(status, 200, "{body}");
    let (ended, _) = as_owner("GET /v1/sandbox/funds", &Value::Null);
    assert_eq!(ended, 401);

    host.kill().expect("stop");
    host.wait().expect("ended");
}

#[test]
fn a_strategy_is_saved_and_asked_to_start() {
    let home = tempfile::tempdir().expect("tempdir");
    let mut host = start(home.path());
    let address = ready(&mut host);
    let password = format!("{:x}-Aa!{}", std::process::id(), address);
    let owner = json!({"username": "owner", "email": "owner@example.invalid",
        "password": password, "pin": "483920"});
    let (status, made) = told(&address, "", "POST /v1/auth/setup", &owner);
    assert_eq!(status, 201, "{made}");
    let session = made["data"]["token"].as_str().expect("a token").to_owned();
    let as_owner = |line: &str, body: &Value| told(&address, &session, line, body);

    let rules = "strategy(\"Up\", candle=\"5m\", holding=\"overnight\")\n\ndef on_candle():\n    if close > open:\n        buy(units=1)\n";
    let strategy = flinttrade_strategy::code::read(rules).expect("the strategy");
    let (status, saved) = as_owner(
        "POST /api/v1/strategy-files",
        &json!({"strategy": strategy}),
    );
    assert_eq!(status, 201, "{saved}");
    let id = &saved["data"]["id"];

    let (status, runs) = as_owner("GET /api/v1/strategy-runs", &Value::Null);
    assert_eq!((status, &runs["data"]["runs"]), (200, &json!([])), "{runs}");
    // The strategy is found and read. No broker is connected, so there is no
    // price for the share, nor a name while the day's lists are not there.
    let start = json!({"id": id, "exchange": "NSE", "symbol": "RELIANCE"});
    let (status, answer) = as_owner("POST /api/v1/strategy-runs", &start);
    assert!(
        [(404, "contract_unknown"), (409, "prices_unavailable")]
            .contains(&(status, answer["error"].as_str().expect("a code"))),
        "{status} {answer}"
    );

    host.kill().expect("stop");
    host.wait().expect("ended");
}

#[test]
fn a_new_user_finishes_setup_and_can_start_on_a_broker() {
    let home = tempfile::tempdir().expect("tempdir");
    let mut host = start(home.path());
    let address = ready(&mut host);

    let new = r#"{"username":"owner","email":"owner@example.invalid","password":"A-long-enough-one-7","pin":""}"#;
    let (status, answer) = ask(&address, "POST /v1/auth/setup", new);
    assert_eq!(status, 201, "{answer}");
    let (_, rest) = answer.split_once("\"token\":\"").expect("a session");
    let session = rest.split('"').next().expect("a session");

    let (status, answer) = ask_as(&address, "POST /v1/auth/setup/complete", session, "{}");
    assert_eq!(status, 409, "{answer}");
    let vault = r#"{"master_password":"0123456789abcdef0123456789abcdef"}"#;
    let (status, answer) = ask_as(&address, "POST /v1/auth/setup/vault", session, vault);
    assert_eq!(status, 200, "{answer}");
    let (status, answer) = ask_as(&address, "POST /v1/auth/setup/complete", session, "{}");
    assert_eq!(status, 200, "{answer}");

    // No broker account could be kept without the settings.
    assert!(home.path().join("flinttrade/workspace.json").is_file());
    let (status, answer) = ask_as(&address, "GET /api/v1/native/accounts", session, "");
    assert_eq!(status, 200, "{answer}");

    // The desk reads these two before Practice can be chosen.
    let (status, answer) = ask(&address, "GET /api/v1/operator/status", "");
    assert_eq!(status, 401, "{answer}");
    let (status, answer) = ask_as(&address, "GET /api/v1/operator/status", session, "");
    assert_eq!(status, 200, "{answer}");
    assert!(
        answer.contains(r#""kill_switch":{"active":false"#),
        "{answer}"
    );
    // No model is connected, so an order from an AI would be refused.
    assert!(
        answer.contains(
            r#""decision_model":{"live_qualified":false,"reason_code":"not_connected","status":"down"}"#
        ),
        "{answer}"
    );
    let (_, answer) = ask_as(&address, "GET /api/v1/health", session, "");
    assert!(answer.contains(r#""vantage":"core""#), "{answer}");

    // The journal and the safety log are there, and empty.
    let (status, answer) = ask(&address, "GET /api/v1/trades/journal", "");
    assert_eq!(status, 401, "{answer}");
    let (status, answer) = ask_as(&address, "GET /api/v1/trades/journal", session, "");
    assert_eq!(status, 200, "{answer}");
    assert!(answer.contains(r#""trades":[]"#), "{answer}");
    let (status, answer) = ask_as(&address, "GET /v1/audit/events?limit=10", session, "");
    assert_eq!(status, 200, "{answer}");
    assert!(answer.contains(r#""logs":[]"#), "{answer}");
    let note = "/api/v1/journal/notes/2026-12-30";
    let (status, answer) = ask_as(
        &address,
        &format!("PUT {note}"),
        session,
        r#"{"content":"First day."}"#,
    );
    assert_eq!(status, 200, "{answer}");
    let (_, answer) = ask_as(&address, &format!("GET {note}"), session, "");
    assert!(answer.contains(r#""content":"First day.""#), "{answer}");

    // Automation is there, with its own jobs and nothing else.
    let (status, answer) = ask_as(&address, "GET /api/v1/cron/jobs", session, "");
    assert_eq!(status, 200, "{answer}");
    assert!(answer.contains(r#""post_market_analysis""#), "{answer}");
    let (status, answer) = ask_as(&address, "GET /api/v1/automation/schedules", session, "");
    assert_eq!(status, 200, "{answer}");
    assert!(answer.contains(r#""schedules":[]"#), "{answer}");

    // The broker accounts open the vault with it, without a restart.
    let account = r#"{"adapter_id":"upstox","account_id":"main","label":"Main","api_key":"some-key","api_secret":"some-secret"}"#;
    let (status, answer) = ask_as(
        &address,
        "POST /api/v1/native/oauth/start",
        session,
        account,
    );
    assert_eq!(status, 200, "{answer}");
    assert!(answer.contains("\"auth_url\":\"https://"), "{answer}");

    drop(host.stdin.take());
    assert!(host.wait().expect("ended").success());
}
