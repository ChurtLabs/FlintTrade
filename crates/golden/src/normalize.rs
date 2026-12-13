//! Makes two responses comparable: masks values that change on every run
//! (times, ids, durations) and applies the per-route rules in `golden.toml`.

use std::path::Path;
use std::sync::LazyLock;

use anyhow::{Context, Result};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value};

static DATETIME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}(:\d{2}(\.\d+)?)?(Z|[+-]\d{2}:?\d{2})?")
        .expect("valid datetime regex")
});
static DATE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b\d{4}-\d{2}-\d{2}\b").expect("valid date regex"));
static UUID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b")
        .expect("valid uuid regex")
});
static HEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b[0-9a-f]{24,}\b").expect("valid hex regex"));

/// Masks run-specific parts of a string.
pub fn mask_text(text: &str) -> String {
    let text = DATETIME.replace_all(text, "<datetime>");
    let text = DATE.replace_all(&text, "<date>");
    let text = UUID.replace_all(&text, "<uuid>");
    HEX.replace_all(&text, "<hex>").into_owned()
}

/// Keys whose numbers are clocks or durations.
fn is_volatile_number_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    key.ends_with("_at")
        || key.ends_with("_ms")
        || key.ends_with("_ts")
        || matches!(
            key.as_str(),
            "timestamp" | "ts" | "time" | "uptime" | "now" | "elapsed"
        )
        || key.starts_with("duration")
        || key.starts_with("latency")
}

/// Masks run-specific values throughout a JSON document.
pub fn mask_json(value: &Value) -> Value {
    mask_under(value, None)
}

fn mask_under(value: &Value, key: Option<&str>) -> Value {
    match value {
        Value::String(text) => Value::String(mask_text(text)),
        Value::Number(_) if key.is_some_and(is_volatile_number_key) => {
            Value::String("<number>".into())
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(|item| mask_under(item, key)).collect())
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, item)| (mask_text(k), mask_under(item, Some(k))))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// The shape of a value: its types and keys, without its data.
pub fn shape(value: &Value) -> Value {
    match value {
        Value::Null => Value::String("<null>".into()),
        Value::Bool(_) => Value::String("<bool>".into()),
        Value::Number(_) => Value::String("<number>".into()),
        Value::String(_) => Value::String("<string>".into()),
        Value::Array(items) => {
            let mut shapes: Vec<Value> = Vec::new();
            for item in items {
                let item_shape = shape(item);
                if !shapes.contains(&item_shape) {
                    shapes.push(item_shape);
                }
            }
            Value::Array(shapes)
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| (mask_text(key), shape(item)))
                .collect::<Map<_, _>>(),
        ),
    }
}

/// One rule in `golden.toml`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// `METHOD /path` with `*` matching any run of characters; `*` alone
    /// matches every route.
    pub route: String,
    /// Paths to drop before comparing.
    #[serde(default)]
    pub ignore: Vec<String>,
    /// Paths compared by shape only (live prices, counts).
    #[serde(default)]
    pub shape: Vec<String>,
    /// Skip this route entirely.
    #[serde(default)]
    pub skip: bool,
}

/// The rules file.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    #[serde(default, rename = "rule")]
    pub rules: Vec<Rule>,
}

impl Rules {
    /// Reads `golden.toml`.
    pub fn load(path: &Path) -> Result<Self> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }

    /// The rules that apply to a request.
    pub fn matching<'a>(&'a self, method: &str, path: &str) -> impl Iterator<Item = &'a Rule> {
        let route = format!("{method} {}", path.split('?').next().unwrap_or(path));
        self.rules
            .iter()
            .filter(move |rule| glob_matches(&rule.route, &route))
    }

    /// True when a rule says to skip the route.
    pub fn skips(&self, method: &str, path: &str) -> bool {
        self.matching(method, path).any(|rule| rule.skip)
    }

    /// Masks a body and applies the matching rules.
    pub fn normalize(&self, method: &str, path: &str, value: &Value) -> Value {
        let mut value = mask_json(value);
        for rule in self.matching(method, path) {
            for pattern in &rule.ignore {
                edit_paths(&mut value, &split_path(pattern), &mut |_| None);
            }
            for pattern in &rule.shape {
                edit_paths(&mut value, &split_path(pattern), &mut |found| {
                    Some(shape(found))
                });
            }
        }
        value
    }
}

fn glob_matches(pattern: &str, text: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    let regex = format!(
        "^{}$",
        pattern
            .split('*')
            .map(regex::escape)
            .collect::<Vec<_>>()
            .join(".*")
    );
    Regex::new(&regex).is_ok_and(|regex| regex.is_match(text))
}

fn split_path(pattern: &str) -> Vec<&str> {
    pattern.split('.').filter(|part| !part.is_empty()).collect()
}

/// Calls `edit` on every value at `pattern`; `None` removes it.
/// A segment is a key, an array index, `*` (any one key or index) or `**`
/// (any depth, including none).
fn edit_paths(value: &mut Value, pattern: &[&str], edit: &mut dyn FnMut(&Value) -> Option<Value>) {
    let Some((head, rest)) = pattern.split_first() else {
        return;
    };
    if *head == "**" {
        edit_paths(value, rest, edit);
        match value {
            Value::Object(map) => map
                .values_mut()
                .for_each(|item| edit_paths(item, pattern, edit)),
            Value::Array(items) => items
                .iter_mut()
                .for_each(|item| edit_paths(item, pattern, edit)),
            _ => {}
        }
        return;
    }
    match value {
        Value::Object(map) => {
            let keys: Vec<String> = map
                .keys()
                .filter(|key| *head == "*" || key.as_str() == *head)
                .cloned()
                .collect();
            for key in keys {
                if rest.is_empty() {
                    let replacement = map.get(&key).and_then(&mut *edit);
                    match replacement {
                        Some(new) => {
                            map.insert(key, new);
                        }
                        None => {
                            map.remove(&key);
                        }
                    }
                } else if let Some(item) = map.get_mut(&key) {
                    edit_paths(item, rest, edit);
                }
            }
        }
        Value::Array(items) => {
            let indices: Vec<usize> = if *head == "*" {
                (0..items.len()).collect()
            } else {
                head.parse()
                    .ok()
                    .filter(|index| *index < items.len())
                    .into_iter()
                    .collect()
            };
            if rest.is_empty() {
                let mut kept = Vec::with_capacity(items.len());
                for (index, item) in items.drain(..).enumerate() {
                    if indices.contains(&index) {
                        if let Some(new) = edit(&item) {
                            kept.push(new);
                        }
                    } else {
                        kept.push(item);
                    }
                }
                *items = kept;
            } else {
                for index in indices {
                    edit_paths(&mut items[index], rest, edit);
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn run_specific_values_are_masked() {
        let masked = mask_json(&json!({
            "updated_at": 1_765_600_000,
            "when": "2026-12-13T09:15:00+05:30",
            "day": "2026-12-13",
            "id": "0b9e1f3c-7d2a-4f7e-9c1d-2a3b4c5d6e7f",
            "digest": "a3f5c9e0b1d2e3f4a5b6c7d8e9f0a1b2",
            "price": 101.5,
        }));
        assert_eq!(
            masked,
            json!({
                "updated_at": "<number>",
                "when": "<datetime>",
                "day": "<date>",
                "id": "<uuid>",
                "digest": "<hex>",
                "price": 101.5,
            })
        );
    }

    #[test]
    fn rules_drop_and_shape_paths() {
        let rules: Rules = toml::from_str(
            r#"
            [[rule]]
            route = "GET /api/v1/quotes*"
            ignore = ["meta.cache"]
            shape = ["data.*.ltp", "**.depth"]
            "#,
        )
        .unwrap();
        let value = json!({
            "meta": {"cache": "hit", "source": "example"},
            "data": [
                {"symbol": "NIFTY", "ltp": 24001.5, "book": {"depth": [1, 2]}},
                {"symbol": "BANKNIFTY", "ltp": 51000}
            ]
        });
        assert_eq!(
            rules.normalize("GET", "/api/v1/quotes?symbols=NIFTY", &value),
            json!({
                "meta": {"source": "example"},
                "data": [
                    {"symbol": "NIFTY", "ltp": "<number>", "book": {"depth": ["<number>"]}},
                    {"symbol": "BANKNIFTY", "ltp": "<number>"}
                ]
            })
        );
        assert_eq!(
            rules.normalize("GET", "/api/other", &value)["meta"]["cache"],
            "hit"
        );
    }

    #[test]
    fn shapes_merge_array_items() {
        assert_eq!(
            shape(&json!([{"a": 1}, {"a": 2}, {"a": "x"}])),
            json!([{"a": "<number>"}, {"a": "<string>"}])
        );
    }
}
