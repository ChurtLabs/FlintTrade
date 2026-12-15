//! An entry's tags as the journal stores them: a JSON array of text.

use serde_json::Value;

/// The stored `tags` column read back: the JSON it holds (which the entry
/// model then checks is a list of text), or, for text that is not JSON,
/// its comma-separated parts, stripped, without empty ones. `None` or empty
/// text reads as no tags.
#[must_use]
pub fn read_stored(stored: Option<&str>) -> Value {
    let Some(text) = stored.filter(|text| !text.is_empty()) else {
        return Value::Array(Vec::new());
    };
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        return value;
    }
    Value::Array(
        text.split(',')
            .map(|part| part.trim_matches(crate::brokers::reads::pyvalue::is_py_space))
            .filter(|part| !part.is_empty())
            .map(|part| Value::String(part.to_owned()))
            .collect(),
    )
}

/// Python's `json.dumps(tags)`: ASCII only, `", "` between items.
#[must_use]
pub fn write_stored(tags: &[String]) -> String {
    let mut out = String::from("[");
    for (i, tag) in tags.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        json_ascii(tag, &mut out);
    }
    out.push(']');
    out
}

/// A JSON string as Python's `json.dumps` writes it with `ensure_ascii`.
pub(crate) fn json_ascii(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if c.is_ascii() && u32::from(c) >= 0x20 => out.push(c),
            c => {
                let mut units = [0_u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04x}"));
                }
            }
        }
    }
    out.push('"');
}

/// The tags a list filter asks for: each once, in order, without empty ones.
#[must_use]
pub fn wanted(tags: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tag in tags {
        if !tag.is_empty() && !out.contains(tag) {
            out.push(tag.clone());
        }
    }
    out
}

/// The distinct non-empty tags an entry indexes.
#[must_use]
pub fn indexed(tags: &[String]) -> Vec<String> {
    wanted(tags)
}

#[cfg(test)]
fn round_trip(tags: &[String]) -> Value {
    read_stored(Some(&write_stored(tags)))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn stored_tags_read_and_write_as_python() {
        assert_eq!(read_stored(Some(" a , ,b ")), json!(["a", "b"]));
        assert_eq!(read_stored(Some("[")), json!(["["]));
        assert_eq!(read_stored(None), json!([]));
        assert_eq!(
            write_stored(&["h\u{e9}llo".to_owned(), "\u{1f600}".to_owned()]),
            "[\"h\\u00e9llo\", \"\\ud83d\\ude00\"]"
        );
        let tags = vec!["a".to_owned(), "\"q\"".to_owned()];
        assert_eq!(round_trip(&tags), json!(["a", "\"q\""]));
    }
}
