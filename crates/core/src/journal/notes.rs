//! Daily notes (one note per IST trading day) and the journal routes' small
//! query readings.

use super::isotime;
use crate::brokers::reads::pyvalue::is_py_space;

/// The most characters a daily note holds.
pub const MAX_NOTE_CHARS: usize = 100_000;

/// How many characters a note listing previews.
pub const PREVIEW_CHARS: usize = 120;

/// Whether `text` is a real calendar date written as ASCII `YYYY-MM-DD`.
#[must_use]
pub fn valid_date(text: &str) -> bool {
    let bytes = text.as_bytes();
    let shape = bytes.len() == 10
        && bytes.iter().enumerate().all(|(i, b)| match i {
            4 | 7 => *b == b'-',
            _ => b.is_ascii_digit(),
        });
    shape && isotime::fromisoformat(text).is_some()
}

/// Whether a note's text is within [`MAX_NOTE_CHARS`] characters.
#[must_use]
pub fn content_fits(content: &str) -> bool {
    content.chars().count() <= MAX_NOTE_CHARS
}

/// A note's word count, as Python's `len(content.split())`.
#[must_use]
pub fn word_count(content: &str) -> usize {
    content.split(is_py_space).filter(|w| !w.is_empty()).count()
}

/// A note's first [`PREVIEW_CHARS`] characters.
#[must_use]
pub fn preview(content: &str) -> &str {
    match content.char_indices().nth(PREVIEW_CHARS) {
        Some((end, _)) => &content[..end],
        None => content,
    }
}

/// A route's int query argument: `default` when absent, else Python's
/// `int(text)` held between `lo` and `hi`; `None` where `int()` refuses it.
#[must_use]
pub fn query_int(raw: Option<&str>, default: i64, lo: i64, hi: i64) -> Option<i64> {
    let Some(raw) = raw else {
        return Some(default);
    };
    let text = super::pytext::int(&serde_json::Value::String(raw.to_owned())).ok()?;
    let value = text.parse::<i64>().unwrap_or(if text.starts_with('-') {
        i64::MIN
    } else {
        i64::MAX
    });
    Some(value.clamp(lo, hi))
}

/// The `tags` query argument: comma-separated, each stripped, empty ones dropped.
#[must_use]
pub fn query_tags(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|t| t.trim_matches(is_py_space))
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Whether a flag query argument is on: `1`, `true` or `yes`, stripped,
/// in any case.
#[must_use]
pub fn query_flag(raw: Option<&str>) -> bool {
    let text = raw
        .unwrap_or_default()
        .trim_matches(is_py_space)
        .to_lowercase();
    matches!(text.as_str(), "1" | "true" | "yes")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_read_as_python() {
        assert!(valid_date("2024-02-29"));
        assert!(!valid_date("2026-02-29"));
        assert!(!valid_date("2026-04-07\n"));
        assert_eq!(word_count("  spaced\tout\nlines  "), 3);
        assert_eq!(word_count("\u{1c}file\u{1d}sep"), 2);
        assert_eq!(preview(&"\u{e9}".repeat(125)).chars().count(), 120);
        assert_eq!(query_int(Some("5000"), 100, 1, 1000), Some(1000));
        assert_eq!(query_int(Some("1.5"), 100, 1, 1000), None);
        assert_eq!(query_int(None, 100, 1, 1000), Some(100));
        assert!(query_flag(Some(" YES ")));
    }
}
