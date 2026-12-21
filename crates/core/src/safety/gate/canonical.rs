//! The canonical JSON a gated write is hashed over, and the text the gate
//! signs.
//!
//! The engine hashes an order with `json.dumps(data, sort_keys=True,
//! separators=(",", ":"))`: keys sorted, no spaces, and every character
//! outside printable ASCII written as a `\uXXXX` escape (UTF-16, so a
//! character past the Basic Multilingual Plane is a surrogate pair). The
//! signed tuple is written the same way but with `ensure_ascii=False`, so
//! only quotes, backslashes and control characters are escaped there. Both
//! are reproduced here byte for byte.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use sha2::{Digest, Sha256};

/// One value in a gated write's payload: the JSON shapes the engine's
/// payloads hold.
///
/// Money and prices travel as text, as the engine's `Order` model holds
/// them; there is no float, so no value's hash depends on how a float is
/// printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    /// `null` (Python's `None`).
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// A whole number.
    Int(i128),
    /// Text.
    Text(String),
    /// A list, in order.
    List(Vec<Value>),
    /// A mapping; its keys are written sorted.
    Map(BTreeMap<String, Value>),
}

impl Value {
    fn write(&self, out: &mut String) {
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(true) => out.push_str("true"),
            Self::Bool(false) => out.push_str("false"),
            Self::Int(number) => {
                let _ = write!(out, "{number}");
            }
            Self::Text(text) => push_string(out, text, true),
            Self::List(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    item.write(out);
                }
                out.push(']');
            }
            Self::Map(fields) => write_map(out, fields),
        }
    }
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Self::Text(text.to_owned())
    }
}

impl From<String> for Value {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

impl From<bool> for Value {
    fn from(flag: bool) -> Self {
        Self::Bool(flag)
    }
}

impl<T: Into<Self>> From<Option<T>> for Value {
    fn from(value: Option<T>) -> Self {
        value.map_or(Self::Null, Into::into)
    }
}

/// The whole of what a gated write carries to the broker: the fields of an
/// order, or of an extended write verb's payload.
///
/// The gate signs the SHA-256 of its canonical JSON, so the payload checked
/// at the broker must be this same payload, field for field.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Payload(BTreeMap<String, Value>);

impl Payload {
    /// A payload with these fields.
    #[must_use]
    pub const fn new(fields: BTreeMap<String, Value>) -> Self {
        Self(fields)
    }

    /// The fields.
    #[must_use]
    pub const fn fields(&self) -> &BTreeMap<String, Value> {
        &self.0
    }

    /// One field.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }

    /// The canonical JSON the order hash is taken over: keys sorted, no
    /// spaces, ASCII only.
    #[must_use]
    pub fn canonical_json(&self) -> String {
        let mut out = String::new();
        write_map(&mut out, &self.0);
        out
    }

    /// The order hash: the lower-case hex SHA-256 of
    /// [`canonical_json`](Self::canonical_json).
    #[must_use]
    pub fn order_hash(&self) -> String {
        hex(&Sha256::digest(self.canonical_json().as_bytes()))
    }
}

fn write_map(out: &mut String, fields: &BTreeMap<String, Value>) {
    // A `BTreeMap<String, _>` orders keys by their UTF-8 bytes, which is
    // the order of their code points: the order Python's `sorted` gives.
    out.push('{');
    for (index, (key, value)) in fields.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        push_string(out, key, true);
        out.push(':');
        value.write(out);
    }
    out.push('}');
}

/// Writes `text` as a JSON string the way Python's `json` module does:
/// with `ascii`, as `ensure_ascii=True` (every character outside space to
/// `~` escaped); without, as `ensure_ascii=False` (only quotes, backslashes
/// and characters below U+0020).
pub(crate) fn push_string(out: &mut String, text: &str, ascii: bool) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if u32::from(c) < 0x20 || (ascii && !(' '..='~').contains(&c)) => {
                let mut units = [0_u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Lower-case hex, as Python's `hexdigest()` writes it.
pub(crate) fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn string(text: &str, ascii: bool) -> String {
        let mut out = String::new();
        push_string(&mut out, text, ascii);
        out
    }

    #[test]
    fn escapes_as_python_json_does() {
        assert_eq!(string("a\"b\\c", true), r#""a\"b\\c""#);
        assert_eq!(string("\n\r\t\u{8}\u{c}", false), r#""\n\r\t\b\f""#);
        assert_eq!(string("\u{0}\u{1f}", false), r#""\u0000\u001f""#);
        assert_eq!(string("\u{7f}", true), r#""\u007f""#);
        assert_eq!(string("\u{7f}", false), "\"\u{7f}\"");
        assert_eq!(string("é\u{20ac}", true), r#""\u00e9\u20ac""#);
        assert_eq!(string("é\u{20ac}", false), "\"é\u{20ac}\"");
        assert_eq!(string("\u{1f680}", true), r#""\ud83d\ude80""#);
    }

    #[test]
    fn maps_are_sorted_and_compact() {
        let mut nested = BTreeMap::new();
        nested.insert("z".to_owned(), Value::Int(-3));
        nested.insert("a".to_owned(), Value::Null);
        let mut fields = BTreeMap::new();
        fields.insert("ü".to_owned(), Value::Bool(true));
        fields.insert("b".to_owned(), Value::Map(nested));
        fields.insert(
            "a".to_owned(),
            Value::List(vec![Value::Text("x".into()), Value::Bool(false)]),
        );
        assert_eq!(
            Payload::new(fields).canonical_json(),
            r#"{"a":["x",false],"b":{"a":null,"z":-3},"\u00fc":true}"#
        );
    }
}
