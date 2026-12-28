//! JSON read and written the way Python's `json` module does.
//!
//! The vault and other stores keep JSON text that Python's `json.dumps` wrote,
//! and some of it is compared byte for byte or hashed. This module reads JSON
//! into values that keep what Python keeps (object key order, integers apart
//! from floats, integers of any size) and writes it back with Python's
//! separators, escapes and float spellings, so text written here is the text
//! Python would write for the same value.
//!
//! What Python reads but [`parse`] refuses: `NaN` and the infinities, lone
//! UTF-16 surrogates in `\u` escapes, and floats too large to be finite. None
//! of these can reach the stores, which Python writes with `allow_nan=False`.
//! The audit log is written without that, so [`parse_any_float`] reads its
//! lines with `NaN` and the infinities kept.

use std::fmt::Write as _;

/// One JSON value, as Python's `json.loads` would hold it.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// `null`, Python's `None`.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// An integer of any size, as canonical decimal text (`-0` reads as `0`).
    Int(String),
    /// A float; finite unless [`parse_any_float`] read it.
    Float(f64),
    /// A string.
    Str(String),
    /// An array.
    Array(Vec<Value>),
    /// An object, in the order Python keeps: first appearance of each key,
    /// with the last value given for it.
    Object(Vec<(String, Value)>),
}

impl Value {
    /// The value under `key` if this is an object holding it.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Object(entries) => entries
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    /// The value under `key` to change, if this is an object holding it.
    pub(crate) fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        match self {
            Value::Object(entries) => entries
                .iter_mut()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    /// Sets `key` in an object, keeping its place if it is there already.
    pub(crate) fn set(&mut self, key: &str, value: Value) {
        if let Some(held) = self.get_mut(key) {
            *held = value;
        } else if let Value::Object(entries) = self {
            entries.push((key.to_owned(), value));
        }
    }

    /// The string inside, if this is a string.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(text) => Some(text),
            _ => None,
        }
    }

    /// The integer inside, if this is an integer that fits an `i64`.
    #[must_use]
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(text) => text.parse().ok(),
            _ => None,
        }
    }

    /// An integer value.
    #[must_use]
    pub fn int(value: i64) -> Value {
        Value::Int(value.to_string())
    }
}

/// Why JSON text could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("json_invalid")]
pub struct JsonError;

/// How to write JSON: Python's `json.dumps` options.
#[derive(Debug, Clone, Copy)]
pub struct Style {
    /// The separator between items, `", "` by default and `","` when compact.
    pub item: &'static str,
    /// The separator between a key and its value, `": "` or `":"`.
    pub key: &'static str,
    /// Escape every character outside printable ASCII, as `ensure_ascii=True`.
    pub ensure_ascii: bool,
    /// Sort object keys by code point, as `sort_keys=True`.
    pub sort_keys: bool,
}

impl Style {
    /// `json.dumps(value)`.
    pub const DEFAULT: Style = Style {
        item: ", ",
        key: ": ",
        ensure_ascii: true,
        sort_keys: false,
    };
    /// `json.dumps(value, separators=(",", ":"))`.
    pub const COMPACT: Style = Style {
        item: ",",
        key: ":",
        ensure_ascii: true,
        sort_keys: false,
    };
}

/// Read JSON text as Python's `json.loads` does.
///
/// # Errors
///
/// [`JsonError`] for anything Python would refuse, and for the few values
/// listed in the module notes.
pub fn parse(text: &str) -> Result<Value, JsonError> {
    read(text, false)
}

/// The same, keeping `NaN`, `Infinity` and `-Infinity` as Python does.
///
/// # Errors
///
/// [`JsonError`] for anything Python would refuse, and for lone surrogates.
pub fn parse_any_float(text: &str) -> Result<Value, JsonError> {
    read(text, true)
}

fn read(text: &str, any_float: bool) -> Result<Value, JsonError> {
    let mut reader = Reader {
        bytes: text.as_bytes(),
        at: 0,
        depth: 0,
        any_float,
    };
    reader.space();
    let value = reader.value()?;
    reader.space();
    if reader.at != reader.bytes.len() {
        return Err(JsonError);
    }
    Ok(value)
}

/// Write a value as Python's `json.dumps` would with these options.
#[must_use]
pub fn dumps(value: &Value, style: Style) -> String {
    let mut out = String::new();
    write_value(&mut out, value, style);
    out
}

/// Write a value as `json.dumps(value, indent=2, sort_keys=True)` would.
#[must_use]
pub fn dumps_indented(value: &Value) -> String {
    let mut out = String::new();
    write_indented(&mut out, value, 0);
    out
}

const MAX_DEPTH: usize = 512;

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    depth: usize,
    any_float: bool,
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn literal(&mut self, word: &[u8]) -> Result<(), JsonError> {
        if self.bytes[self.at..].starts_with(word) {
            self.at += word.len();
            Ok(())
        } else {
            Err(JsonError)
        }
    }

    fn value(&mut self) -> Result<Value, JsonError> {
        match self.peek().ok_or(JsonError)? {
            b'n' => self.literal(b"null").map(|()| Value::Null),
            b't' => self.literal(b"true").map(|()| Value::Bool(true)),
            b'f' => self.literal(b"false").map(|()| Value::Bool(false)),
            b'"' => self.string().map(Value::Str),
            b'[' => self.array(),
            b'{' => self.object(),
            b'N' if self.any_float => self.literal(b"NaN").map(|()| Value::Float(f64::NAN)),
            b'I' if self.any_float => self
                .literal(b"Infinity")
                .map(|()| Value::Float(f64::INFINITY)),
            b'-' if self.any_float && self.bytes[self.at..].starts_with(b"-I") => self
                .literal(b"-Infinity")
                .map(|()| Value::Float(f64::NEG_INFINITY)),
            b'-' | b'0'..=b'9' => self.number(),
            _ => Err(JsonError),
        }
    }

    fn nest(&mut self) -> Result<(), JsonError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            Err(JsonError)
        } else {
            Ok(())
        }
    }

    fn array(&mut self) -> Result<Value, JsonError> {
        self.nest()?;
        self.at += 1;
        let mut items = Vec::new();
        self.space();
        if self.peek() == Some(b']') {
            self.at += 1;
            self.depth -= 1;
            return Ok(Value::Array(items));
        }
        loop {
            self.space();
            items.push(self.value()?);
            self.space();
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(b']') => {
                    self.at += 1;
                    self.depth -= 1;
                    return Ok(Value::Array(items));
                }
                _ => return Err(JsonError),
            }
        }
    }

    fn object(&mut self) -> Result<Value, JsonError> {
        self.nest()?;
        self.at += 1;
        let mut entries: Vec<(String, Value)> = Vec::new();
        self.space();
        if self.peek() == Some(b'}') {
            self.at += 1;
            self.depth -= 1;
            return Ok(Value::Object(entries));
        }
        loop {
            self.space();
            if self.peek() != Some(b'"') {
                return Err(JsonError);
            }
            let key = self.string()?;
            self.space();
            if self.peek() != Some(b':') {
                return Err(JsonError);
            }
            self.at += 1;
            self.space();
            let value = self.value()?;
            // A Python dict keeps a repeated key where it first appeared,
            // holding the last value given for it.
            match entries.iter_mut().find(|(name, _)| *name == key) {
                Some(entry) => entry.1 = value,
                None => entries.push((key, value)),
            }
            self.space();
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(b'}') => {
                    self.at += 1;
                    self.depth -= 1;
                    return Ok(Value::Object(entries));
                }
                _ => return Err(JsonError),
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, JsonError> {
        let digits = self.bytes.get(self.at..self.at + 4).ok_or(JsonError)?;
        if !digits.iter().all(u8::is_ascii_hexdigit) {
            return Err(JsonError);
        }
        self.at += 4;
        let text = std::str::from_utf8(digits).map_err(|_| JsonError)?;
        u32::from_str_radix(text, 16).map_err(|_| JsonError)
    }

    fn string(&mut self) -> Result<String, JsonError> {
        self.at += 1;
        let mut out = String::new();
        loop {
            let start = self.at;
            while let Some(byte) = self.peek() {
                if byte == b'"' || byte == b'\\' || byte < 0x20 {
                    break;
                }
                self.at += 1;
            }
            out.push_str(std::str::from_utf8(&self.bytes[start..self.at]).map_err(|_| JsonError)?);
            match self.peek().ok_or(JsonError)? {
                b'"' => {
                    self.at += 1;
                    return Ok(out);
                }
                b'\\' => {
                    self.at += 1;
                    let escape = self.peek().ok_or(JsonError)?;
                    self.at += 1;
                    match escape {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let first = self.hex4()?;
                            let code = if (0xD800..0xDC00).contains(&first) {
                                if !self.bytes[self.at..].starts_with(b"\\u") {
                                    return Err(JsonError);
                                }
                                self.at += 2;
                                let second = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&second) {
                                    return Err(JsonError);
                                }
                                0x10000 + ((first - 0xD800) << 10) + (second - 0xDC00)
                            } else {
                                first
                            };
                            out.push(char::from_u32(code).ok_or(JsonError)?);
                        }
                        _ => return Err(JsonError),
                    }
                }
                // Python's strict reader refuses raw control characters.
                _ => return Err(JsonError),
            }
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.at;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.at += 1;
        }
        self.at - start
    }

    fn number(&mut self) -> Result<Value, JsonError> {
        let start = self.at;
        if self.peek() == Some(b'-') {
            self.at += 1;
        }
        let int_start = self.at;
        let count = self.digits();
        if count == 0 || (count > 1 && self.bytes[int_start] == b'0') {
            // Python reads "01" as 0 followed by junk; either way it fails.
            return Err(JsonError);
        }
        let mut float = false;
        if self.peek() == Some(b'.') {
            self.at += 1;
            if self.digits() == 0 {
                return Err(JsonError);
            }
            float = true;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.at += 1;
            }
            if self.digits() == 0 {
                return Err(JsonError);
            }
            float = true;
        }
        let text = std::str::from_utf8(&self.bytes[start..self.at]).map_err(|_| JsonError)?;
        if float {
            let value: f64 = text.parse().map_err(|_| JsonError)?;
            if value.is_finite() || self.any_float {
                Ok(Value::Float(value))
            } else {
                Err(JsonError)
            }
        } else if text == "-0" {
            Ok(Value::Int("0".to_owned()))
        } else {
            Ok(Value::Int(text.to_owned()))
        }
    }
}

fn write_value(out: &mut String, value: &Value, style: Style) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Int(text) => out.push_str(text),
        Value::Float(number) => out.push_str(&float_repr(*number)),
        Value::Str(text) => write_string(out, text, style.ensure_ascii),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push_str(style.item);
                }
                write_value(out, item, style);
            }
            out.push(']');
        }
        Value::Object(entries) => {
            let mut ordered: Vec<&(String, Value)> = entries.iter().collect();
            if style.sort_keys {
                // Python sorts str keys by code point, which is UTF-8 byte order.
                ordered.sort_by(|left, right| left.0.cmp(&right.0));
            }
            out.push('{');
            for (index, (key, item)) in ordered.into_iter().enumerate() {
                if index > 0 {
                    out.push_str(style.item);
                }
                write_string(out, key, style.ensure_ascii);
                out.push_str(style.key);
                write_value(out, item, style);
            }
            out.push('}');
        }
    }
}

fn write_indented(out: &mut String, value: &Value, level: usize) {
    let line = |out: &mut String, level: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n("  ", level));
    };
    match value {
        Value::Array(items) if !items.is_empty() => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                line(out, level + 1);
                write_indented(out, item, level + 1);
            }
            line(out, level);
            out.push(']');
        }
        Value::Object(entries) if !entries.is_empty() => {
            let mut ordered: Vec<&(String, Value)> = entries.iter().collect();
            ordered.sort_by(|left, right| left.0.cmp(&right.0));
            out.push('{');
            for (index, (key, item)) in ordered.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                line(out, level + 1);
                write_string(out, key, true);
                out.push_str(": ");
                write_indented(out, item, level + 1);
            }
            line(out, level);
            out.push('}');
        }
        _ => write_value(out, value, Style::DEFAULT),
    }
}

fn write_string(out: &mut String, text: &str, ensure_ascii: bool) {
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(character),
            _ if (character as u32) < 0x20 || ensure_ascii => {
                let mut units = [0_u16; 2];
                for unit in character.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
            _ => out.push(character),
        }
    }
    out.push('"');
}

/// Python's `repr` of a finite float: the shortest digits that read back
/// to the same float, in fixed notation from 1e-4 up to 1e16 and in
/// exponent notation outside it. The others are spelt as `json.dumps` spells
/// them: `NaN`, `Infinity` and `-Infinity`.
#[must_use]
pub fn float_repr(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    // Rust's `{:e}` gives the same shortest round-trip digits as Python.
    let shortest = format!("{value:e}");
    let (mantissa, exponent) = shortest.split_once('e').unwrap_or((&shortest, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let (negative, mantissa) = match mantissa.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, mantissa),
    };
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let point = exponent + 1;
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    if value == 0.0 {
        out.push_str("0.0");
        return out;
    }
    let count = i32::try_from(digits.len()).unwrap_or(i32::MAX);
    if point <= -4 || point > 16 {
        let mut chars = digits.chars();
        out.extend(chars.next());
        let rest: String = chars.collect();
        if !rest.is_empty() {
            out.push('.');
            out.push_str(&rest);
        }
        let sign = if exponent < 0 { '-' } else { '+' };
        let _ = write!(out, "e{sign}{:02}", exponent.unsigned_abs());
    } else if point <= 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', point.unsigned_abs() as usize));
        out.push_str(&digits);
    } else if point >= count {
        out.push_str(&digits);
        out.extend(std::iter::repeat_n('0', (point - count) as usize));
        out.push_str(".0");
    } else {
        let split = point as usize;
        out.push_str(&digits[..split]);
        out.push('.');
        out.push_str(&digits[split..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_are_spelt_as_python_spells_them() {
        let cases = [
            (1.0, "1.0"),
            (-0.0, "-0.0"),
            (0.1, "0.1"),
            (1e-5, "1e-05"),
            (0.0001, "0.0001"),
            (1e16, "1e+16"),
            (1e15, "1000000000000000.0"),
            (123.456, "123.456"),
            (1.5e300, "1.5e+300"),
            (2.5e-7, "2.5e-07"),
            (12345678901234567.0, "1.2345678901234568e+16"),
        ];
        for (value, expected) in cases {
            assert_eq!(float_repr(value), expected, "{value}");
        }
    }

    #[test]
    fn text_round_trips_with_python_separators_and_escapes() {
        let value =
            parse(r#"{"b": 1, "a": [1.0, -0, "é\u00e9😀", null, true], "b": 2}"#).expect("reads");
        assert_eq!(
            dumps(&value, Style::DEFAULT),
            r#"{"b": 2, "a": [1.0, 0, "\u00e9\u00e9\ud83d\ude00", null, true]}"#
        );
        let sorted = Style {
            sort_keys: true,
            ensure_ascii: false,
            ..Style::COMPACT
        };
        assert_eq!(
            dumps(&value, sorted),
            r#"{"a":[1.0,0,"éé😀",null,true],"b":2}"#
        );
        assert_eq!(
            dumps(&parse("\"\\u007f\\u0001\"").expect("reads"), Style::DEFAULT),
            "\"\\u007f\\u0001\""
        );
        assert_eq!(
            dumps(
                &parse("123456789012345678901234567890").expect("reads"),
                Style::DEFAULT
            ),
            "123456789012345678901234567890"
        );
    }

    #[test]
    fn indented_text_is_laid_out_as_python_lays_it_out() {
        let value = parse(r#"{"b":[1,{"z":[],"a":{}}],"a":"é"}"#).expect("reads");
        assert_eq!(
            dumps_indented(&value),
            "{\n  \"a\": \"\\u00e9\",\n  \"b\": [\n    1,\n    {\n      \"a\": {},\n      \"z\": []\n    }\n  ]\n}"
        );
    }

    #[test]
    fn what_cannot_be_kept_is_refused() {
        for text in [
            "NaN",
            "1e400",
            "\"\\ud800\"",
            "01",
            "[1,]",
            "{\"a\" 1}",
            "\"\t\"",
            "1 2",
        ] {
            assert_eq!(parse(text), Err(JsonError), "{text}");
        }
    }

    #[test]
    fn the_audit_logs_floats_are_all_kept() {
        let text = "[NaN, Infinity, -Infinity, -1.5]";
        let value = parse_any_float(text).expect("reads");
        assert_eq!(dumps(&value, Style::DEFAULT), text);
        assert_eq!(parse(text), Err(JsonError));
    }
}
