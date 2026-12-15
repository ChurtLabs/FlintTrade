//! A Python value as the gateway sends it: tagged JSON (see the module above).
//!
//! [`view`] reads a [`Value`] as the Python type it stands for, and the
//! helpers here give the Python text operations the reads use: `str.strip`,
//! `str.isspace`, `str.isprintable`, `str.isdigit`, `repr(float)` and the
//! Unicode decimal digits `Decimal()` reads.

use std::borrow::Cow;

use serde_json::{Map, Value};

use super::ReadError;
use super::unicode::{NOT_PRINTABLE, PY_DIGITS};

/// The key that marks a tag object.
pub(crate) const TAG: &str = "$py";

/// The Python type a tagged JSON value stands for.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Py<'a> {
    None,
    Bool(bool),
    /// An int; `None` for one whose decimal text Python refuses to write,
    /// with its tag's `id`.
    Int(Option<IntText<'a>>, &'a Value),
    Float(f64),
    Str(&'a str),
    /// Text with an unpaired surrogate: a `str` whose characters Rust cannot read.
    BadStr,
    List,
    Dict(Dict<'a>),
    /// Any other object: never equal to, or an instance of, a built-in type.
    Foreign,
}

/// An int's decimal text.
#[derive(Debug, Clone, Copy)]
pub(crate) enum IntText<'a> {
    Small(i128),
    Big(&'a str),
}

impl IntText<'_> {
    pub(crate) fn text(self) -> Cow<'static, str> {
        match self {
            Self::Small(value) => Cow::Owned(value.to_string()),
            Self::Big(text) => Cow::Owned(text.to_owned()),
        }
    }
}

/// A Python dict: a JSON object (keys are text) or a tagged list of pairs.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Dict<'a> {
    Plain(&'a Map<String, Value>),
    Items(&'a [Value]),
}

/// A real key spelt `$py` and any number of `$` crosses with one more `$`.
fn escaped(key: &str) -> Cow<'_, str> {
    match key.strip_prefix(TAG) {
        Some(rest) if rest.bytes().all(|b| b == b'$') => Cow::Owned(format!("{key}$")),
        _ => Cow::Borrowed(key),
    }
}

impl<'a> Dict<'a> {
    /// `d.get(key)` for a text key; `None` when the key is absent.
    pub(crate) fn get(self, key: &str) -> Option<&'a Value> {
        match self {
            Self::Plain(map) => map.get(escaped(key).as_ref()),
            Self::Items(items) => items.iter().find_map(|pair| match pair.as_array() {
                Some(kv) if kv.len() == 2 && kv[0].as_str() == Some(key) => Some(&kv[1]),
                _ => None,
            }),
        }
    }

    /// `key in d`.
    pub(crate) fn contains(self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// Whether every key is a `str`.
    pub(crate) fn text_keys(self) -> bool {
        match self {
            Self::Plain(_) => true,
            Self::Items(items) => items.iter().all(|pair| {
                pair.as_array()
                    .and_then(|kv| kv.first())
                    .is_some_and(|key| matches!(view(key), Py::Str(_) | Py::BadStr))
            }),
        }
    }

    /// Every value, in order.
    fn values(self) -> Vec<&'a Value> {
        match self {
            Self::Plain(map) => map.values().collect(),
            Self::Items(items) => items
                .iter()
                .filter_map(|pair| pair.as_array().and_then(|kv| kv.get(1)))
                .collect(),
        }
    }
}

/// The Python type `value` stands for.
pub(crate) fn view(value: &Value) -> Py<'_> {
    match value {
        Value::Null => Py::None,
        Value::Bool(b) => Py::Bool(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Py::Int(Some(IntText::Small(i128::from(i))), value)
            } else if let Some(u) = n.as_u64() {
                Py::Int(Some(IntText::Small(i128::from(u))), value)
            } else {
                Py::Float(n.as_f64().unwrap_or(f64::NAN))
            }
        }
        Value::String(s) => Py::Str(s),
        Value::Array(_) => Py::List,
        Value::Object(map) => match map.get(TAG) {
            None => Py::Dict(Dict::Plain(map)),
            Some(tag) => tagged(map, tag.as_str().unwrap_or_default(), value),
        },
    }
}

fn tagged<'a>(map: &'a Map<String, Value>, tag: &str, value: &'a Value) -> Py<'a> {
    match tag {
        "float" => match map.get("value").and_then(Value::as_str) {
            Some("nan") => Py::Float(f64::NAN),
            Some("inf") => Py::Float(f64::INFINITY),
            Some("-inf") => Py::Float(f64::NEG_INFINITY),
            _ => Py::Foreign,
        },
        "int" => match map.get("value").and_then(Value::as_str) {
            Some(text) => Py::Int(Some(IntText::Big(text)), value),
            None => Py::Int(None, value),
        },
        "str" => Py::BadStr,
        "dict" => match map.get("items").and_then(Value::as_array) {
            Some(items) => Py::Dict(Dict::Items(items)),
            None => Py::Foreign,
        },
        _ => Py::Foreign,
    }
}

/// A float as a tagged JSON value.
pub(crate) fn float_value(f: f64) -> Value {
    if f.is_finite() {
        return serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number);
    }
    let name = if f.is_nan() {
        "nan"
    } else if f > 0.0 {
        "inf"
    } else {
        "-inf"
    };
    let mut map = Map::new();
    map.insert(TAG.to_owned(), Value::from("float"));
    map.insert("value".to_owned(), Value::from(name));
    Value::Object(map)
}

/// `{"$py": "str_of", "value": value}`: Python's `str()` of a value left to Python.
pub(crate) fn str_of(value: &Value) -> Value {
    let mut map = Map::new();
    map.insert(TAG.to_owned(), Value::from("str_of"));
    map.insert("value".to_owned(), value.clone());
    Value::Object(map)
}

/// An int as a tagged JSON value: a JSON number inside 64 bits, else an
/// `int` tag with its digits.
pub(crate) fn int_value(text: &str) -> Value {
    if let Ok(small) = text.parse::<i64>() {
        return Value::from(small);
    }
    if let Ok(small) = text.parse::<u64>() {
        return Value::from(small);
    }
    let mut map = Map::new();
    map.insert(TAG.to_owned(), Value::from("int"));
    map.insert("value".to_owned(), Value::from(text));
    Value::Object(map)
}

/// The `int_text_limit` error for an int tag without digits: its `id`.
pub(crate) fn int_text_error(tag: &Value) -> ReadError {
    ReadError::IntText(tag.get("id").cloned().unwrap_or(Value::Null))
}

/// The first int inside a list or dict (keys included) whose decimal text
/// Python refuses to write, which makes `str()` of the container raise.
fn long_int_inside(value: &Value) -> Option<&Value> {
    match view(value) {
        Py::Int(None, tag) => Some(tag),
        Py::List => value.as_array()?.iter().find_map(long_int_inside),
        Py::Dict(Dict::Plain(map)) => map.values().find_map(long_int_inside),
        Py::Dict(Dict::Items(items)) => items
            .iter()
            .filter_map(Value::as_array)
            .flatten()
            .find_map(long_int_inside),
        _ => None,
    }
}

/// Python's `str(value)`: the text itself for a `str` (the very object, so
/// text Rust cannot read is copied as it came), Python's text for `None`, a
/// bool, an int or a float, and a `str_of` tag that the Python side writes
/// for a list, a dict or a foreign object.
///
/// # Errors
///
/// [`ReadError::IntText`] where Python's `str()` refuses an int too long to
/// write, on its own or inside a list or dict.
pub(crate) fn py_str(value: &Value) -> Result<Value, ReadError> {
    Ok(match view(value) {
        Py::None => Value::from("None"),
        Py::Bool(true) => Value::from("True"),
        Py::Bool(false) => Value::from("False"),
        Py::Int(Some(int), _) => Value::String(int.text().into_owned()),
        Py::Int(None, tag) => return Err(int_text_error(tag)),
        Py::Float(f) => Value::String(float_repr(f)),
        Py::Str(_) | Py::BadStr => value.clone(),
        Py::List | Py::Dict(_) => match long_int_inside(value) {
            Some(tag) => return Err(int_text_error(tag)),
            None => str_of(value),
        },
        Py::Foreign => str_of(value),
    })
}

/// Python's truth value (`bool(value)`). A foreign object's own `__bool__`
/// cannot run here, so it counts as true.
pub(crate) fn truth(value: &Value) -> bool {
    match view(value) {
        Py::None => false,
        Py::Bool(b) => b,
        Py::Int(Some(IntText::Small(small)), _) => small != 0,
        Py::Int(..) | Py::BadStr | Py::Foreign => true,
        Py::Float(f) => f != 0.0,
        Py::Str(s) => !s.is_empty(),
        Py::List => value.as_array().is_some_and(|items| !items.is_empty()),
        Py::Dict(Dict::Plain(map)) => !map.is_empty(),
        Py::Dict(Dict::Items(items)) => !items.is_empty(),
    }
}

/// Python's `float(text)` for a `str`; `None` where it raises `ValueError`.
///
/// As CPython reads it: other whitespace becomes a space and other decimal
/// digits their ASCII digit (any other character fails), an underscore is
/// allowed only between digits, ASCII whitespace is stripped at both ends,
/// then an optional sign and `inf`, `infinity`, `nan` (any case) or a decimal
/// with an optional exponent. Too large is infinite, too small zero.
pub(crate) fn parse_float(text: &str) -> Option<f64> {
    let mut ascii = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii() {
            ascii.push(c);
        } else if is_py_space(c) {
            ascii.push(' ');
        } else {
            ascii.push(char::from(b'0' + decimal_digit(c)?));
        }
    }
    if ascii.contains('_') {
        let mut kept = String::with_capacity(ascii.len());
        let mut prev = '\0';
        for c in ascii.chars() {
            if c == '_' {
                if !prev.is_ascii_digit() {
                    return None;
                }
            } else {
                if prev == '_' && !c.is_ascii_digit() {
                    return None;
                }
                kept.push(c);
            }
            prev = c;
        }
        if prev == '_' {
            return None;
        }
        ascii = kept;
    }
    let body =
        ascii.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\u{b}' | '\u{c}' | '\r'));
    let (negative, unsigned) = match body.as_bytes().first() {
        Some(b'-') => (true, &body[1..]),
        Some(b'+') => (false, &body[1..]),
        _ => (false, body),
    };
    let lower = unsigned.to_ascii_lowercase();
    let magnitude = if lower == "inf" || lower == "infinity" {
        f64::INFINITY
    } else if lower == "nan" {
        f64::NAN
    } else {
        if !float_grammar(unsigned.as_bytes()) {
            return None;
        }
        unsigned.parse::<f64>().ok()?
    };
    Some(if negative { -magnitude } else { magnitude })
}

/// Digits, an optional point and digits (one digit at least), and an
/// optional exponent with digits.
fn float_grammar(text: &[u8]) -> bool {
    let mut i = 0;
    let mut digits = 0;
    while i < text.len() && text[i].is_ascii_digit() {
        i += 1;
        digits += 1;
    }
    if i < text.len() && text[i] == b'.' {
        i += 1;
        while i < text.len() && text[i].is_ascii_digit() {
            i += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return false;
    }
    if i < text.len() && (text[i] == b'e' || text[i] == b'E') {
        i += 1;
        if i < text.len() && (text[i] == b'+' || text[i] == b'-') {
            i += 1;
        }
        let start = i;
        while i < text.len() && text[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    i == text.len()
}

/// Python's `float(value)` where `TypeError` and `ValueError` give a default:
/// `Ok(None)` for those, else the float and the Python object it is (the
/// very object for a float).
///
/// A foreign object is read as one `float()` refuses, since its own
/// `__float__` cannot run here.
///
/// # Errors
///
/// [`ReadError::FloatOverflow`] for an int past the float range, which
/// Python's `float()` refuses with `OverflowError`.
pub(crate) fn py_float(value: &Value) -> Result<Option<(f64, Value)>, ReadError> {
    let number = match view(value) {
        Py::Float(f) => return Ok(Some((f, value.clone()))),
        Py::Bool(b) => f64::from(u8::from(b)),
        // An i128 cast rounds to the nearest double, ties to even, as Python does.
        Py::Int(Some(IntText::Small(small)), _) => small as f64,
        Py::Int(Some(IntText::Big(text)), _) => {
            let rounded = text.parse::<f64>().unwrap_or(f64::INFINITY);
            if rounded.is_infinite() {
                let mut detail = Map::new();
                detail.insert("int".to_owned(), Value::from(text));
                return Err(ReadError::FloatOverflow(Value::Object(detail)));
            }
            rounded
        }
        Py::Int(None, tag) => {
            let mut detail = Map::new();
            detail.insert(
                "id".to_owned(),
                tag.get("id").cloned().unwrap_or(Value::Null),
            );
            return Err(ReadError::FloatOverflow(Value::Object(detail)));
        }
        Py::Str(text) => match parse_float(text) {
            Some(f) => f,
            None => return Ok(None),
        },
        Py::None | Py::BadStr | Py::List | Py::Dict(_) | Py::Foreign => return Ok(None),
    };
    Ok(Some((number, float_value(number))))
}

/// Whether the exact JSON-evidence copy accepts `value`: `None`, `str`,
/// `bool`, `int`, finite `float`, and lists and text-keyed dicts of those,
/// with at most 64 containers on a branch (`ancestors` counts those above).
pub(crate) fn json_evidence(value: &Value, ancestors: usize) -> bool {
    match view(value) {
        Py::None | Py::Bool(_) | Py::Int(..) | Py::Str(_) | Py::BadStr => true,
        Py::Float(f) => f.is_finite(),
        Py::List => {
            ancestors < 64
                && value.as_array().is_some_and(|items| {
                    items.iter().all(|item| json_evidence(item, ancestors + 1))
                })
        }
        Py::Dict(dict) => {
            ancestors < 64
                && dict.text_keys()
                && dict
                    .values()
                    .into_iter()
                    .all(|item| json_evidence(item, ancestors + 1))
        }
        Py::Foreign => false,
    }
}

/// Python's `str.isspace` for one character.
pub(crate) fn is_py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Whether `c` falls in one of `table`'s inclusive ranges.
fn in_ranges(table: &[(u32, u32)], c: char) -> bool {
    let code = u32::from(c);
    table
        .binary_search_by(|&(start, end)| {
            if end < code {
                std::cmp::Ordering::Less
            } else if start > code {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// Python's `str.isprintable()` (true for empty text).
pub(crate) fn is_printable(text: &str) -> bool {
    !text.chars().any(|c| in_ranges(NOT_PRINTABLE, c))
}

/// Python's `str.isdigit` for one character.
pub(crate) fn is_py_digit(c: char) -> bool {
    in_ranges(PY_DIGITS, c)
}

/// Python's `str.strip()`.
pub(crate) fn py_strip(text: &str) -> &str {
    text.trim_matches(is_py_space)
}

/// `not text.strip()`.
pub(crate) fn is_blank(text: &str) -> bool {
    py_strip(text).is_empty()
}

/// The first code point of each run of ten Unicode decimal digits (category
/// Nd), as Python 3.14's Unicode 16.0 database lists them.
const DIGIT_ZEROS: &[u32] = &[
    0x30, 0x660, 0x6f0, 0x7c0, 0x966, 0x9e6, 0xa66, 0xae6, 0xb66, 0xbe6, 0xc66, 0xce6, 0xd66,
    0xde6, 0xe50, 0xed0, 0xf20, 0x1040, 0x1090, 0x17e0, 0x1810, 0x1946, 0x19d0, 0x1a80, 0x1a90,
    0x1b50, 0x1bb0, 0x1c40, 0x1c50, 0xa620, 0xa8d0, 0xa900, 0xa9d0, 0xa9f0, 0xaa50, 0xabf0, 0xff10,
    0x104a0, 0x10d30, 0x10d40, 0x11066, 0x110f0, 0x11136, 0x111d0, 0x112f0, 0x11450, 0x114d0,
    0x11650, 0x116c0, 0x116d0, 0x116da, 0x11730, 0x118e0, 0x11950, 0x11bf0, 0x11c50, 0x11d50,
    0x11da0, 0x11f50, 0x16130, 0x16a60, 0x16ac0, 0x16b50, 0x16d70, 0x1ccf0, 0x1d7ce, 0x1d7d8,
    0x1d7e2, 0x1d7ec, 0x1d7f6, 0x1e140, 0x1e2f0, 0x1e4f0, 0x1e5f1, 0x1e950, 0x1fbf0,
];

/// The value of a Unicode decimal digit, as `Decimal()` reads it.
pub(crate) fn decimal_digit(c: char) -> Option<u8> {
    let code = u32::from(c);
    DIGIT_ZEROS
        .iter()
        .find(|&&zero| (zero..zero + 10).contains(&code))
        .and_then(|&zero| u8::try_from(code - zero).ok())
}

/// Python's `repr(float)` (also its `str`): the shortest text that reads
/// back as the same double, fixed between 1e-4 and 1e16, else `1e+16`.
pub(crate) fn float_repr(f: f64) -> String {
    if f.is_nan() {
        return "nan".to_owned();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    let sci = format!("{f:e}");
    let (mantissa, exponent) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exponent: i64 = exponent.parse().unwrap_or(0);
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", mantissa),
    };
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let count = i64::try_from(digits.len()).unwrap_or(i64::MAX);
    let point = exponent + 1;
    let body = if -4 < point && point <= 16 {
        if point <= 0 {
            format!(
                "0.{}{digits}",
                "0".repeat(usize::try_from(-point).unwrap_or(0))
            )
        } else if point >= count {
            format!(
                "{digits}{}.0",
                "0".repeat(usize::try_from(point - count).unwrap_or(0))
            )
        } else {
            let split = usize::try_from(point).unwrap_or(0);
            format!("{}.{}", &digits[..split], &digits[split..])
        }
    } else {
        let (first, rest) = digits.split_at(1);
        let fraction = if rest.is_empty() {
            String::new()
        } else {
            format!(".{rest}")
        };
        let mark = if exponent < 0 { '-' } else { '+' };
        format!("{first}{fraction}e{mark}{:02}", exponent.unsigned_abs())
    };
    format!("{sign}{body}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_print_as_python_repr() {
        for (f, text) in [
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (1.0, "1.0"),
            (120.5, "120.5"),
            (1e16, "1e+16"),
            (1e15, "1000000000000000.0"),
            (1.5e-5, "1.5e-05"),
            (0.0001, "0.0001"),
            (0.1, "0.1"),
            (1e300, "1e+300"),
            (-2.5e-300, "-2.5e-300"),
            (123_456_789.123, "123456789.123"),
        ] {
            assert_eq!(float_repr(f), text);
        }
    }

    #[test]
    fn python_printable_and_digit_tests() {
        assert!(is_printable(""));
        assert!(is_printable("A b\u{0924}\u{00e9}"));
        for text in [
            "\u{7}",
            "\u{a0}",
            "\u{ad}",
            "\u{2028}",
            "\u{3000}",
            "\u{e000}",
            "\u{378}",
            "\u{10ffff}",
        ] {
            assert!(!is_printable(text), "{text:?}");
        }
        assert!(is_py_digit('7') && is_py_digit('\u{b2}') && is_py_digit('\u{0662}'));
        assert!(!is_py_digit('x') && !is_py_digit('\u{2155}') && !is_py_digit('\u{4e00}'));
    }

    #[test]
    fn python_whitespace_and_digits() {
        assert_eq!(py_strip("\u{1c} 7\u{3000}"), "7");
        assert!(is_blank("\u{1f}\t"));
        assert_eq!(decimal_digit('\u{0667}'), Some(7));
        assert_eq!(decimal_digit('\u{ff19}'), Some(9));
        assert_eq!(decimal_digit('x'), None);
        assert_eq!(decimal_digit('\u{2155}'), None);
    }
}
