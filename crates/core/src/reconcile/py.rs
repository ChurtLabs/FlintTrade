//! The Python operations the reconciliation rules repeat, over plain JSON
//! values (rows arrive as the adapters' normalised reads, which are JSON):
//! `str()`, truth, `float()`, `"%g"`, `json.dumps` with sorted keys and
//! `.strip().upper()`.

use std::fmt::Write as _;

use serde_json::Value;

use crate::brokers::reads::pyvalue::{float_repr, parse_float, py_strip};
use crate::safety::gate::canonical::push_string;
use crate::schedule::pytext::repr_str;

/// Whether a JSON number is a Python `int` (no point or exponent in its text).
pub(crate) fn is_int(value: &Value) -> bool {
    value.as_i64().is_some() || value.as_u64().is_some()
}

/// The decimal text of a Python `int` held as a JSON number.
fn int_text(value: &Value) -> Option<String> {
    value
        .as_i64()
        .map(|i| i.to_string())
        .or_else(|| value.as_u64().map(|u| u.to_string()))
}

/// Python's truth value of a JSON value.
pub(crate) fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(_) => {
            if is_int(value) {
                value.as_i64().is_none_or(|i| i != 0)
            } else {
                value.as_f64().is_some_and(|f| f != 0.0)
            }
        }
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// Python's `str(value)`. A list or dict is written as Python's `repr`, with
/// a dict's keys in sorted order (register: `reconcile-text-containers`).
pub(crate) fn py_str(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        _ => py_repr(value),
    }
}

/// Python's `repr(value)`.
pub(crate) fn py_repr(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(_) => {
            int_text(value).unwrap_or_else(|| float_repr(value.as_f64().unwrap_or(f64::NAN)))
        }
        Value::String(text) => repr_str(text),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(py_repr).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(key, item)| format!("{}: {}", repr_str(key), py_repr(item)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

/// Python's `str()` of a value after the gateway's evidence freeze: a list is
/// a tuple and a dict a read-only `mappingproxy` with sorted keys, whose
/// `str()` is its dict's and whose `repr()` names it.
pub(crate) fn frozen_str(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Object(map) => format!("{{{}}}", frozen_items(map)),
        _ => frozen_repr(value),
    }
}

fn frozen_items(map: &serde_json::Map<String, Value>) -> String {
    let parts: Vec<String> = map
        .iter()
        .map(|(key, item)| format!("{}: {}", repr_str(key), frozen_repr(item)))
        .collect();
    parts.join(", ")
}

fn frozen_repr(value: &Value) -> String {
    match value {
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(frozen_repr).collect();
            if parts.len() == 1 {
                format!("({},)", parts[0])
            } else {
                format!("({})", parts.join(", "))
            }
        }
        Value::Object(map) => format!("mappingproxy({{{}}})", frozen_items(map)),
        _ => py_repr(value),
    }
}

/// `str(value or "")` of a frozen value, with an absent value read as `None`.
pub(crate) fn frozen_text_or_empty(value: Option<&Value>) -> String {
    match value {
        Some(value) if truthy(value) => frozen_str(value),
        _ => String::new(),
    }
}

/// `str(value or "")`, with an absent value read as `None`.
pub(crate) fn text_or_empty(value: Option<&Value>) -> String {
    match value {
        Some(value) if truthy(value) => py_str(value),
        _ => String::new(),
    }
}

/// `str(value or "").strip().upper()`.
pub(crate) fn norm(value: Option<&Value>) -> String {
    py_strip(&text_or_empty(value)).to_uppercase()
}

/// Python's `float(value)`; `None` where it raises `TypeError` or
/// `ValueError`.
pub(crate) fn py_float(value: &Value) -> Option<f64> {
    match value {
        Value::Bool(flag) => Some(f64::from(u8::from(*flag))),
        // `as` rounds to the nearest double, ties to even, as Python does.
        Value::Number(number) => number
            .as_i64()
            .map(|i| i as f64)
            .or_else(|| number.as_u64().map(|u| u as f64))
            .or_else(|| number.as_f64()),
        Value::String(text) => parse_float(text),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

/// Python's `f"{value:g}"`: six significant digits, fixed notation for
/// exponents from -4 to 5, trailing zeros dropped, exact ties to even.
pub(crate) fn format_g(value: f64) -> String {
    if value.is_nan() {
        return "nan".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    if value == 0.0 {
        return if value.is_sign_negative() { "-0" } else { "0" }.to_owned();
    }
    let sci = format!("{value:.5e}");
    let (mantissa, exponent) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    if (-4..6).contains(&exponent) {
        let places = usize::try_from(5 - exponent).unwrap_or(0);
        strip_zeros(&format!("{value:.places$}"))
    } else {
        let mark = if exponent < 0 { '-' } else { '+' };
        format!(
            "{}e{mark}{:02}",
            strip_zeros(mantissa),
            exponent.unsigned_abs()
        )
    }
}

fn strip_zeros(text: &str) -> String {
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text.to_owned()
    }
}

/// `json.dumps(value, sort_keys=True, ensure_ascii=ascii)` with Python's
/// default separators (`", "` and `": "`).
pub(crate) fn dumps(value: &Value, ascii: bool) -> String {
    let mut out = String::new();
    write_json(&mut out, value, ascii);
    out
}

fn write_json(out: &mut String, value: &Value, ascii: bool) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => match int_text(value) {
            Some(text) => out.push_str(&text),
            None => {
                let f = number.as_f64().unwrap_or(f64::NAN);
                let _ = write!(out, "{}", json_float(f));
            }
        },
        Value::String(text) => push_string(out, text, ascii),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                write_json(out, item, ascii);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (index, (key, item)) in map.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                push_string(out, key, ascii);
                out.push_str(": ");
                write_json(out, item, ascii);
            }
            out.push('}');
        }
    }
}

/// A float as Python's `json` writes it: its `repr`, with `NaN` and
/// `Infinity` for the values JSON lacks.
fn json_float(f: f64) -> String {
    if f.is_nan() {
        "NaN".to_owned()
    } else if f.is_infinite() {
        if f > 0.0 { "Infinity" } else { "-Infinity" }.to_owned()
    } else {
        float_repr(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn general_format_matches_python() {
        for (value, text) in [
            (75.0, "75"),
            (2.5, "2.5"),
            (1_234_565.0, "1.23456e+06"),
            (1_234_575.0, "1.23458e+06"),
            (999_999.5, "1e+06"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (123_456.0, "123456"),
            (100_000.4, "100000"),
            (1e20, "1e+20"),
            (-3.25, "-3.25"),
            (0.0, "0"),
        ] {
            assert_eq!(format_g(value), text, "{value}");
        }
    }

    #[test]
    fn text_follows_python_str() {
        assert_eq!(text_or_empty(Some(&json!(0))), "");
        assert_eq!(text_or_empty(Some(&json!(false))), "");
        assert_eq!(text_or_empty(Some(&json!(true))), "True");
        assert_eq!(text_or_empty(Some(&json!(1.5))), "1.5");
        assert_eq!(text_or_empty(Some(&json!([1, "a"]))), "[1, 'a']");
        assert_eq!(text_or_empty(Some(&json!({"k": "v"}))), "{'k': 'v'}");
        assert_eq!(norm(Some(&json!("  ab "))), "AB");
    }

    #[test]
    fn dumps_sorts_keys_with_spaces() {
        let value = json!({"b": [1, 2.0, null], "a": "é"});
        assert_eq!(
            dumps(&value, true),
            r#"{"a": "\u00e9", "b": [1, 2.0, null]}"#
        );
        assert_eq!(
            dumps(&value, false),
            "{\"a\": \"é\", \"b\": [1, 2.0, null]}"
        );
    }
}
