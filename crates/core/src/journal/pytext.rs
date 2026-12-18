//! Python's `str()`, `repr()`, `float()` and `int()` of a tagged JSON value,
//! as the journal's Python read its records.

use serde_json::Value;

use super::Raise;
use crate::brokers::reads::pyvalue::{
    self, Dict, IntText, Py, decimal_digit, float_repr, is_printable, is_py_space, view,
};

/// Whether Python's `str.split()` and `str.strip()` treat `c` as
/// whitespace.
#[must_use]
pub fn is_space(c: char) -> bool {
    is_py_space(c)
}

/// Python's truth value (`bool(value)`), as `x or default` tests it. A
/// foreign object's own `__bool__` cannot run here, so it counts as true.
#[must_use]
pub fn truth(value: &Value) -> bool {
    pyvalue::truth(value)
}

/// `row.get(key)` for a text key.
///
/// # Errors
///
/// [`Raise::Attribute`] when `row` is not a dict, as `get` on another object
/// raised.
pub fn get<'a>(row: &'a Value, key: &str) -> Result<Option<&'a Value>, Raise> {
    match view(row) {
        Py::Dict(dict) => Ok(dict.get(key)),
        _ => Err(Raise::Attribute),
    }
}

/// Python's `str(value)`.
///
/// # Errors
///
/// [`Raise::ObjectText`] for an object only Python can write (one of a
/// caller's own classes, text with an unpaired surrogate, an int too long to
/// write), inside a list or dict too.
pub fn text(value: &Value) -> Result<String, Raise> {
    match view(value) {
        Py::Str(s) => Ok(s.to_owned()),
        _ => repr(value),
    }
}

/// Python's `repr(value)`.
///
/// # Errors
///
/// As [`text`].
pub fn repr(value: &Value) -> Result<String, Raise> {
    let mut out = String::new();
    write_repr(value, &mut out)?;
    Ok(out)
}

fn write_repr(value: &Value, out: &mut String) -> Result<(), Raise> {
    match view(value) {
        Py::None => out.push_str("None"),
        Py::Bool(true) => out.push_str("True"),
        Py::Bool(false) => out.push_str("False"),
        Py::Int(Some(int), _) => out.push_str(&int.text()),
        Py::Float(f) => out.push_str(&float_repr(f)),
        Py::Str(s) => str_repr(s, out),
        Py::List => {
            out.push('[');
            for (i, item) in value.as_array().into_iter().flatten().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_repr(item, out)?;
            }
            out.push(']');
        }
        Py::Dict(dict) => {
            out.push('{');
            let pairs: Vec<(Value, &Value)> = match dict {
                Dict::Plain(map) => map
                    .iter()
                    .map(|(k, v)| (Value::String(unescape_key(k)), v))
                    .collect(),
                Dict::Items(items) => items
                    .iter()
                    .filter_map(|pair| {
                        let kv = pair.as_array()?;
                        Some((kv.first()?.clone(), kv.get(1)?))
                    })
                    .collect(),
            };
            for (i, (key, item)) in pairs.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_repr(key, out)?;
                out.push_str(": ");
                write_repr(item, out)?;
            }
            out.push('}');
        }
        Py::Int(None, _) | Py::BadStr | Py::Foreign => return Err(Raise::ObjectText),
    }
    Ok(())
}

/// A plain dict key as Python has it: a key spelt `$py$...` crosses with one
/// more `$`.
fn unescape_key(key: &str) -> String {
    match key.strip_prefix(pyvalue::TAG) {
        Some(rest) if !rest.is_empty() && rest.bytes().all(|b| b == b'$') => {
            key[..key.len() - 1].to_owned()
        }
        _ => key.to_owned(),
    }
}

/// Python's `repr(str)`: single quotes unless the text holds a single quote
/// and no double quote, with backslash escapes for what is not printable.
fn str_repr(s: &str, out: &mut String) {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if u32::from(c) < 0x20 || u32::from(c) == 0x7f => {
                out.push_str(&format!("\\x{:02x}", u32::from(c)));
            }
            c if c.is_ascii() => out.push(c),
            c if is_printable(c.encode_utf8(&mut [0; 4])) => out.push(c),
            c => {
                let code = u32::from(c);
                if code < 0x100 {
                    out.push_str(&format!("\\x{code:02x}"));
                } else if code < 0x1_0000 {
                    out.push_str(&format!("\\u{code:04x}"));
                } else {
                    out.push_str(&format!("\\U{code:08x}"));
                }
            }
        }
    }
    out.push(quote);
}

/// Python's `float(value)`.
///
/// # Errors
///
/// [`Raise::Type`] for `None`, a list, a dict or another object,
/// [`Raise::Value`] for text that is not a number, [`Raise::Overflow`] for
/// an int past the float range.
pub fn float(value: &Value) -> Result<f64, Raise> {
    match pyvalue::py_float(value) {
        Ok(Some((f, _))) => Ok(f),
        Ok(None) => match view(value) {
            Py::Str(_) => Err(Raise::Value),
            _ => Err(Raise::Type),
        },
        Err(_) => Err(Raise::Overflow),
    }
}

/// Python's `int(value)` as decimal text (`-` for a negative).
///
/// # Errors
///
/// [`Raise::Type`] for `None`, a list, a dict or another object,
/// [`Raise::Value`] for text that is not a whole number or a NaN float,
/// [`Raise::Overflow`] for an infinite float.
pub fn int(value: &Value) -> Result<String, Raise> {
    match view(value) {
        Py::Bool(b) => Ok(if b { "1" } else { "0" }.to_owned()),
        Py::Int(Some(int), _) => Ok(int.text().into_owned()),
        Py::Int(None, _) => Err(Raise::ObjectText),
        Py::Float(f) => {
            if f.is_nan() {
                Err(Raise::Value)
            } else if f.is_infinite() {
                Err(Raise::Overflow)
            } else {
                let whole = format!("{:.0}", f.trunc());
                Ok(if whole == "-0" { "0".to_owned() } else { whole })
            }
        }
        Py::Str(s) => int_text(s).ok_or(Raise::Value),
        Py::None | Py::BadStr | Py::List | Py::Dict(_) | Py::Foreign => Err(Raise::Type),
    }
}

/// Python's `int(text)` in base 10: whitespace around, an optional sign,
/// decimal digits of any script with single underscores between them, at
/// most 4300 digits.
fn int_text(text: &str) -> Option<String> {
    let body = text.trim_matches(is_py_space);
    let (negative, digits) = match body.chars().next() {
        Some('-') => (true, &body[1..]),
        Some('+') => (false, &body[1..]),
        _ => (false, body),
    };
    let mut out = String::with_capacity(digits.len());
    let mut prev_digit = false;
    let mut prev_underscore = false;
    for c in digits.chars() {
        if c == '_' {
            if !prev_digit {
                return None;
            }
            prev_digit = false;
            prev_underscore = true;
        } else {
            out.push(char::from(b'0' + decimal_digit(c)?));
            prev_digit = true;
            prev_underscore = false;
        }
    }
    if out.is_empty() || prev_underscore || out.len() > 4300 {
        return None;
    }
    let trimmed = out.trim_start_matches('0');
    let magnitude = if trimmed.is_empty() { "0" } else { trimmed };
    Some(if negative && magnitude != "0" {
        format!("-{magnitude}")
    } else {
        magnitude.to_owned()
    })
}

/// Whether an int's decimal text is zero.
pub fn int_is_zero(text: &str) -> bool {
    text == "0"
}

/// The value of `value` when it is an int (a bool counts), as decimal text.
pub fn int_value(value: &Value) -> Option<String> {
    match view(value) {
        Py::Bool(b) => Some(if b { "1" } else { "0" }.to_owned()),
        Py::Int(Some(IntText::Small(v)), _) => Some(v.to_string()),
        Py::Int(Some(IntText::Big(t)), _) => Some(t.to_owned()),
        _ => None,
    }
}

/// Python's `str.upper()`.
pub fn upper(text: &str) -> String {
    text.to_uppercase()
}

/// Python's `str.lower()`.
pub fn lower(text: &str) -> String {
    text.to_lowercase()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn repr_matches_python() {
        assert_eq!(
            repr(&json!(["a", 1, null, true, 1.5])).unwrap(),
            "['a', 1, None, True, 1.5]"
        );
        assert_eq!(repr(&json!({"a": "it's"})).unwrap(), "{'a': \"it's\"}");
        assert_eq!(
            repr(&json!("tab\t\u{1}\u{a0}é")).unwrap(),
            "'tab\\t\\x01\\xa0é'"
        );
        assert_eq!(text(&json!("plain")).unwrap(), "plain");
    }

    #[test]
    fn int_reads_as_python() {
        assert_eq!(int(&json!(" 1_000 ")).unwrap(), "1000");
        assert_eq!(int(&json!("+7")).unwrap(), "7");
        assert_eq!(int(&json!("-0")).unwrap(), "0");
        assert_eq!(int(&json!(-5.9)).unwrap(), "-5");
        assert_eq!(int(&json!("5.0")), Err(Raise::Value));
        assert_eq!(int(&json!("1__0")), Err(Raise::Value));
        assert_eq!(int(&json!(null)), Err(Raise::Type));
        assert_eq!(int(&json!("\u{665}")).unwrap(), "5");
    }
}
