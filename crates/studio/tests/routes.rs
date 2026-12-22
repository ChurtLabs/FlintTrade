//! Every Unsloth Studio route at the pin is either built by the client or
//! listed with the reason it is not (`routes.json`, from the pinned source).

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_studio::client::Route;
use flinttrade_studio::pin::{STUDIO_RELEASE, UNSLOTH_COMMIT};
use serde_json::Value;

fn list() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/routes.json");
    serde_json::from_str(&std::fs::read_to_string(path).expect("routes.json")).expect("JSON")
}

/// A path with every `{name}` written as `{}`, so the client's `{id}`
/// meets Studio's `{key_id}`.
fn shape(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut inside = false;
    for c in path.chars() {
        match c {
            '{' => {
                inside = true;
                out.push_str("{}");
            }
            '}' => inside = false,
            _ if inside => {}
            _ => out.push(c),
        }
    }
    out
}

fn text<'a>(route: &'a Value, field: &str) -> &'a str {
    route[field]
        .as_str()
        .unwrap_or_else(|| panic!("{field} in {route}"))
}

/// Where Studio serves the route: its path, or `served_at` for a path the
/// source names by a variable (`{app.openapi_url}`).
fn served(route: &Value) -> &str {
    route
        .get("served_at")
        .and_then(Value::as_str)
        .unwrap_or_else(|| text(route, "path"))
}

#[test]
fn the_list_is_for_the_pinned_commit() {
    let list = list();
    assert_eq!(list["unsloth_commit"], UNSLOTH_COMMIT);
    assert_eq!(list["studio_release"], STUDIO_RELEASE);
}

#[test]
fn every_route_has_a_client_method_or_a_reason() {
    let list = list();
    let reasons: BTreeSet<&str> = list["reasons"]
        .as_array()
        .expect("reasons")
        .iter()
        .map(|r| r.as_str().expect("a reason"))
        .collect();
    let routes = list["routes"].as_array().expect("routes");
    let mut seen = BTreeSet::new();
    let mut shapes = BTreeMap::new();
    for route in routes {
        let key = (text(route, "method"), text(route, "path"));
        assert!(seen.insert(key), "listed twice: {key:?}");
        shapes.insert((key.0, shape(served(route))), route);
    }
    let client: BTreeSet<(String, String)> = Route::ALL
        .iter()
        .map(|r| (r.method().as_str().to_owned(), shape(r.path())))
        .collect();
    for route in routes {
        let (method, path) = (text(route, "method"), text(route, "path"));
        let built = client.contains(&(method.to_owned(), shape(served(route))));
        match (&route["client"], route.get("why_not")) {
            (Value::Bool(true), None) => assert!(built, "no client method for {method} {path}"),
            (Value::Null, Some(Value::String(why))) => {
                assert!(!built, "{method} {path} is built: mark it client");
                assert!(
                    !why.starts_with("planned"),
                    "{method} {path}: every coverage PR is done, so nothing is planned"
                );
                if let Some(target) = why.strip_prefix("alias: ") {
                    let (m, p) = target.split_once(' ').expect("alias: METHOD path");
                    let other = shapes
                        .get(&(m, shape(p)))
                        .unwrap_or_else(|| panic!("{method} {path}: no {target}"));
                    assert!(
                        other
                            .get("why_not")
                            .is_none_or(|w| !w.as_str().unwrap_or_default().starts_with("alias"))
                    );
                } else {
                    assert!(reasons.contains(why.as_str()), "{method} {path}: {why}");
                }
            }
            _ => panic!("{method} {path} needs \"client\": true or a \"why_not\""),
        }
    }
    // And every route the client builds is on the list.
    for (method, path) in &client {
        assert!(
            shapes.contains_key(&(method.as_str(), path.clone())),
            "{method} {path} is not one of Studio's routes"
        );
    }
}

#[test]
fn no_pr_leaves_anything_planned() {
    for route in list()["routes"].as_array().expect("routes") {
        let pr = route["pr"].as_u64().expect("pr");
        assert!((1..=7).contains(&pr), "{route}");
        let why = route.get("why_not").and_then(Value::as_str).unwrap_or("");
        assert!(!why.starts_with("planned"), "{route}");
    }
}

#[test]
fn only_a_path_named_by_a_variable_has_another_address() {
    for route in list()["routes"].as_array().expect("routes") {
        if let Some(at) = route.get("served_at") {
            assert!(text(route, "path").starts_with("{app."), "{route}");
            assert!(at.as_str().is_some_and(|at| at.starts_with('/')), "{route}");
        }
    }
}

#[test]
fn a_reason_is_only_given_where_it_holds() {
    for route in list()["routes"].as_array().expect("routes") {
        let auth = text(route, "auth");
        match route.get("why_not").and_then(Value::as_str) {
            Some("needs Unsloth's window") => assert_eq!(auth, "UI session only", "{route}"),
            Some("Unsloth's desktop app only") => assert_eq!(auth, "desktop only", "{route}"),
            Some("needs a folder grant signed by Unsloth's desktop app") => {
                assert!(auth.contains("desktop-signed folder grant"), "{route}");
            }
            Some("deletes every saved chat whatever ids are sent; chats are deleted by id") => {
                assert_eq!(
                    (text(route, "method"), text(route, "path")),
                    ("DELETE", "/api/chat"),
                    "{route}"
                );
            }
            Some(
                "a file or page for the browser, opened only by Studio's own pages or a sign-in provider",
            ) => {
                assert_eq!(text(route, "method"), "GET", "{route}");
                assert!(matches!(auth, "none" | "signed link/ticket"), "{route}");
            }
            Some("for a 3D editor's plugin, paired from Unsloth's window") => {
                assert!(
                    text(route, "path").starts_with("/api/editor-preview/"),
                    "{route}"
                );
                assert_eq!(auth, "signed link/ticket", "{route}");
            }
            Some("stops Studio for every app and account, the decision model included") => {
                assert_eq!(
                    (text(route, "method"), text(route, "path")),
                    ("POST", "/api/shutdown"),
                    "{route}"
                );
            }
            Some("AMD NPU only") => assert!(
                text(route, "path").starts_with("/api/npu/") || auth.contains("NPU"),
                "{route}"
            ),
            _ => {}
        }
        // A route only Studio's own window may use is never in the client.
        if auth == "UI session only" {
            assert!(route["client"].is_null(), "{route}");
        }
    }
}

#[test]
fn the_counts_are_what_the_report_says() {
    let list = list();
    let routes = list["routes"].as_array().expect("routes");
    let count = |f: &dyn Fn(&Value) -> bool| routes.iter().filter(|r| f(r)).count();
    let client = count(&|r| r["client"] == true);
    let planned = count(&|r| {
        r.get("why_not")
            .and_then(Value::as_str)
            .is_some_and(|w| w.starts_with("planned"))
    });
    assert_eq!(routes.len(), 944);
    assert_eq!(client, Route::ALL.len());
    assert_eq!(client, 712);
    assert_eq!(routes.len() - client - planned, 232);
    assert_eq!(planned, 0);
    let alias = count(&|r| {
        r.get("why_not")
            .and_then(Value::as_str)
            .is_some_and(|w| w.starts_with("alias: "))
    });
    assert_eq!(alias, 74);
    assert_eq!(routes.len() - client - alias, 158, "routes with a reason");
}
