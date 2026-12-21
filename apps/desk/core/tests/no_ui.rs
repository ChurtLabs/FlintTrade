//! No UI toolkit reaches the desk's core. The core is the desk's logic for
//! every screen it will have, GPUI Kit's today and NSH's later, so neither
//! GPUI (Zed's or GPUI Fast), GPUI Kit nor any NSH crate may be one of its
//! dependencies, directly or through another crate.
//!
//! The check walks the desk's lock from this crate. The lock lists every
//! dependency for every platform and feature the workspace uses, so this is
//! stricter than one build: a UI crate behind any platform or feature fails
//! it too.

use std::collections::{BTreeMap, BTreeSet};

const CORE: &str = "flinttrade-desk-core";

/// Whether `name` is a UI toolkit crate, or one of the desk's own crates
/// built on one.
fn is_ui(name: &str) -> bool {
    name == "gpui"
        || name.starts_with("gpui-")
        || name.starts_with("gpui_")
        || name == "nsh"
        || name.starts_with("nsh-")
        || name.starts_with("nsh_")
        || name == "flinttrade-ui"
        || name == "flinttrade-screens"
        || name == "flinttrade-desk"
}

/// One package in the lock: its name, version and dependencies as the lock
/// writes them (`name`, or `name version` where the name is not unique).
struct Package {
    name: String,
    version: String,
    dependencies: Vec<String>,
}

fn read_lock() -> Vec<Package> {
    let lock = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../Cargo.lock"))
        .expect("read apps/desk/Cargo.lock");
    let mut packages = Vec::new();
    let mut current: Option<Package> = None;
    let mut in_dependencies = false;
    for line in lock.lines() {
        if line == "[[package]]" {
            packages.extend(current.take());
            current = Some(Package {
                name: String::new(),
                version: String::new(),
                dependencies: Vec::new(),
            });
            in_dependencies = false;
            continue;
        }
        let Some(package) = current.as_mut() else {
            continue;
        };
        if in_dependencies {
            if line == "]" {
                in_dependencies = false;
            } else if let Some(entry) = line.trim().strip_prefix('"') {
                let entry = entry.trim_end_matches(',').trim_end_matches('"');
                package.dependencies.push(entry.to_owned());
            }
        } else if let Some(n) = line.strip_prefix("name = \"") {
            package.name = n.trim_end_matches('"').to_owned();
        } else if let Some(v) = line.strip_prefix("version = \"") {
            package.version = v.trim_end_matches('"').to_owned();
        } else if line == "dependencies = [" {
            in_dependencies = true;
        }
    }
    packages.extend(current);
    packages
}

/// Every package `root` reaches in the lock, itself included, as
/// `name version`.
fn reached(packages: &[Package], root: &str) -> BTreeSet<String> {
    let mut by_name: BTreeMap<&str, Vec<&Package>> = BTreeMap::new();
    for p in packages {
        by_name.entry(p.name.as_str()).or_default().push(p);
    }
    let find = |entry: &str| -> &Package {
        let mut parts = entry.split(' ');
        let name = parts.next().unwrap_or_default();
        let version = parts.next();
        let candidates = by_name
            .get(name)
            .unwrap_or_else(|| panic!("{entry} is not in the lock"));
        match version {
            Some(v) => candidates
                .iter()
                .find(|p| p.version == v)
                .unwrap_or_else(|| panic!("{entry} is not in the lock")),
            None => {
                assert_eq!(candidates.len(), 1, "{entry} is ambiguous in the lock");
                candidates[0]
            }
        }
    };
    let mut seen = BTreeSet::new();
    let mut queue = vec![find(root)];
    while let Some(p) = queue.pop() {
        if seen.insert(format!("{} {}", p.name, p.version)) {
            queue.extend(p.dependencies.iter().map(|d| find(d)));
        }
    }
    seen
}

#[test]
fn no_ui_toolkit_reaches_the_core() {
    let packages = read_lock();
    let reached = reached(&packages, CORE);
    assert!(
        reached.iter().any(|p| p.starts_with("flinttrade-core ")),
        "the walk found the core's own dependencies: {reached:?}"
    );
    let ui: Vec<&String> = reached
        .iter()
        .filter(|p| is_ui(p.split(' ').next().unwrap_or_default()))
        .collect();
    assert!(ui.is_empty(), "UI crates reach {CORE}: {ui:?}");
}

#[test]
fn the_check_sees_the_ui_where_it_is() {
    // The desk itself does depend on GPUI Kit, GPUI Fast and NSH: the walk
    // must find them there, or it would pass the core for the wrong reason.
    let packages = read_lock();
    let desk = reached(&packages, "flinttrade-desk");
    for name in ["gpui-kit", "gpui-fast", "nsh-core", CORE] {
        assert!(
            desk.iter().any(|p| p.split(' ').next() == Some(name)),
            "{name} not found under the desk"
        );
    }
}
