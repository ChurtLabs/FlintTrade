//! The user's strategies over the engine's routes: saved, listed, changed
//! version by version, removed and brought back.

mod support;

use flinttrade_engine::{Engine, Response};
use flinttrade_strategy::StrategyFile;
use flinttrade_strategy::file::CandleSize;
use http::{Method, StatusCode};
use serde_json::{Value, json};
use support::*;

const FILES: &str = "/api/v1/strategy-files";

fn saving() -> (tempfile::TempDir, Engine) {
    let dir = tempfile::tempdir().expect("dir");
    let (engine, _world) = engine_saving(&dir.path().join("strategies.db"));
    (dir, engine)
}

fn ask(engine: &Engine, method: Method, path: &str, body: &Value) -> Response {
    engine.handle(&request(method, path, Some(&practice_token()), &[], body))
}

fn get(engine: &Engine, path: &str) -> Response {
    ask(engine, Method::GET, path, &Value::Null)
}

fn strategy(name: &str) -> Value {
    serde_json::to_value(StrategyFile::new(name, CandleSize::Minutes(15))).expect("json")
}

fn origin() -> Value {
    json!({
        "platform": "pine",
        "source": "//@version=6\nstrategy(\"Cross\")\n",
        "report": {"lines": [], "notes": [], "is_strategy": true},
    })
}

fn add(engine: &Engine, name: &str) -> i64 {
    let answer = ask(
        engine,
        Method::POST,
        FILES,
        &json!({"strategy": strategy(name)}),
    );
    assert_eq!(answer.status, StatusCode::CREATED, "{:?}", answer.body);
    answer.body["data"]["id"].as_i64().expect("id")
}

#[test]
fn an_import_is_saved_and_its_first_version_stays() {
    let (_dir, engine) = saving();
    let body = json!({"strategy": strategy("Cross"), "origin": origin()});
    let saved = ask(&engine, Method::POST, FILES, &body);
    assert_eq!(saved.status, StatusCode::CREATED, "{:?}", saved.body);
    assert_eq!(saved.body["data"], json!({"id": 1, "version": 1}));

    let change = json!({"after": 1, "strategy": strategy("Cross, mine")});
    let changed = ask(&engine, Method::PUT, &format!("{FILES}/1"), &change);
    assert_eq!(changed.status, StatusCode::OK, "{:?}", changed.body);
    assert_eq!(changed.body["data"], json!({"id": 1, "version": 2}));

    let now = get(&engine, &format!("{FILES}/1")).body["data"].clone();
    assert_eq!(now["version"], 2);
    assert_eq!(now["strategy"], strategy("Cross, mine"));
    let first = get(&engine, &format!("{FILES}/1/versions/1")).body["data"].clone();
    assert_eq!(first["version"], 1);
    assert_eq!(first["strategy"], strategy("Cross"));
    let versions = get(&engine, &format!("{FILES}/1/versions")).body["data"].clone();
    assert_eq!(versions["versions"][0]["number"], 2);
    assert_eq!(versions["versions"][1]["number"], 1);
    let original = get(&engine, &format!("{FILES}/1/origin"));
    assert_eq!(original.body["data"]["origin"], origin());

    let list = get(&engine, FILES).body["data"]["strategies"].clone();
    assert_eq!(list.as_array().expect("list").len(), 1);
    assert_eq!(list[0]["name"], "Cross, mine");
    assert_eq!(list[0]["latest"], 2);
    assert_eq!(list[0]["platform"], "pine");
}

#[test]
fn a_change_on_an_older_version_is_refused_with_the_latest() {
    let (_dir, engine) = saving();
    let id = add(&engine, "A");
    let path = format!("{FILES}/{id}");
    let change = |name| json!({"after": 1, "strategy": strategy(name)});
    ask(&engine, Method::PUT, &path, &change("B"));
    let refused = ask(&engine, Method::PUT, &path, &change("C"));
    assert_eq!(refused.status, StatusCode::CONFLICT);
    assert_eq!(refused.code(), "strategy_changed");
    assert_eq!(refused.body["latest"], 2);
    assert_eq!(get(&engine, &path).body["data"]["strategy"]["name"], "B");
}

#[test]
fn a_removed_strategy_is_brought_back() {
    let (_dir, engine) = saving();
    let id = add(&engine, "A");
    let path = format!("{FILES}/{id}");
    let removed = ask(&engine, Method::DELETE, &path, &Value::Null);
    assert_eq!(removed.status, StatusCode::OK, "{:?}", removed.body);
    assert_eq!(get(&engine, &path).code(), "strategy_not_found");
    assert_eq!(get(&engine, FILES).body["data"]["strategies"], json!([]));
    let gone = get(&engine, &format!("{FILES}/removed"));
    assert_eq!(gone.body["data"]["strategies"][0]["id"], id);
    let back = ask(
        &engine,
        Method::POST,
        &format!("{path}/restore"),
        &Value::Null,
    );
    assert_eq!(back.status, StatusCode::OK, "{:?}", back.body);
    assert_eq!(get(&engine, &path).status, StatusCode::OK);
}

#[test]
fn a_strategy_with_mistakes_names_each() {
    let (_dir, engine) = saving();
    let mut wrong = strategy("A");
    wrong["prices"]["candle"] = json!("0m");
    for body in [
        json!({"strategy": wrong}),
        json!({"strategy": "text"}),
        json!({}),
    ] {
        let refused = ask(&engine, Method::POST, FILES, &body);
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(refused.code(), "strategy_mistakes", "{body}");
        let problems = refused.body["problems"].as_array().expect("problems");
        assert!(problems[0]["message"].is_string(), "{body}");
    }
    let half = json!({"strategy": strategy("A"), "origin": {"platform": "pine"}});
    let refused = ask(&engine, Method::POST, FILES, &half);
    assert_eq!(refused.code(), "bad_origin");
    let no_after = json!({"strategy": strategy("B")});
    let id = add(&engine, "A");
    let refused = ask(&engine, Method::PUT, &format!("{FILES}/{id}"), &no_after);
    assert_eq!(refused.code(), "bad_version");
    assert_eq!(
        get(&engine, FILES).body["data"]["strategies"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
}

#[test]
fn only_someone_signed_in_sees_or_changes_them() {
    let (_dir, engine) = saving();
    add(&engine, "A");
    for (method, path) in [
        (Method::GET, FILES.to_owned()),
        (Method::POST, FILES.to_owned()),
        (Method::GET, format!("{FILES}/removed")),
        (Method::GET, format!("{FILES}/1")),
        (Method::PUT, format!("{FILES}/1")),
        (Method::DELETE, format!("{FILES}/1")),
        (Method::GET, format!("{FILES}/1/versions")),
        (Method::GET, format!("{FILES}/1/versions/1")),
        (Method::GET, format!("{FILES}/1/origin")),
        (Method::POST, format!("{FILES}/1/restore")),
    ] {
        assert!(Engine::routes(&method, &path), "{method} {path}");
        assert!(Engine::serves(&path), "{path}");
        let body = json!({"after": 1, "strategy": strategy("B")});
        let answer = engine.handle(&request(method.clone(), &path, None, &[], &body));
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{method} {path}");
    }
    assert_eq!(get(&engine, &format!("{FILES}/1")).status, StatusCode::OK);
}

#[test]
fn other_paths_and_methods_are_not_the_routes() {
    let (_dir, engine) = saving();
    for path in ["/api/v1/strategy-filesystem", "/api/v1/strategies"] {
        assert!(!Engine::routes(&Method::GET, path), "{path}");
        assert!(!Engine::serves(path), "{path}");
    }
    for path in ["x", "0", "-1", "1/versions/x", "1/other", "1/origin/2", ""] {
        let answer = get(&engine, &format!("{FILES}/{path}"));
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{path}");
    }
    let answer = ask(&engine, Method::PUT, FILES, &json!({}));
    assert_eq!(answer.status, StatusCode::METHOD_NOT_ALLOWED);
}

#[test]
fn an_engine_without_a_workspace_says_so() {
    let (engine, _world) = engine();
    let answer = get(&engine, FILES);
    assert_eq!(answer.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(answer.code(), "strategies_unavailable");
}
