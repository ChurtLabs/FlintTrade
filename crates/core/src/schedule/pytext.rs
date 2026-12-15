//! The few Python text operations the schedule rules repeat: `repr()` of a
//! `str`, `int()` of a `str`, and the matching the `re` patterns of
//! APScheduler's cron fields do (`\d`, `\w` and `IGNORECASE` letters).

use crate::brokers::reads::pyvalue::{decimal_digit, is_printable, py_strip};

/// Python's `repr()` of a `str`: single quotes unless the text holds a single
/// quote and no double quote, with backslash escapes for the quote, the
/// backslash and characters Python does not print.
pub(crate) fn repr_str(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    let mut buffer = [0_u8; 4];
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if is_printable(c.encode_utf8(&mut buffer)) => out.push(c),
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
    out
}

/// Python's `int()` of a `str`: surrounding whitespace, an optional sign and
/// Unicode decimal digits with single underscores between them. `None` where
/// Python raises `ValueError`; values past `i128` saturate.
pub(crate) fn parse_int(text: &str) -> Option<i128> {
    let text = py_strip(text);
    let (negative, digits) = match text.chars().next() {
        Some('-') => (true, &text[1..]),
        Some('+') => (false, &text[1..]),
        _ => (false, text),
    };
    if digits.is_empty() {
        return None;
    }
    let mut value: i128 = 0;
    let mut previous_digit = false;
    let mut chars = digits.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '_' {
            if !previous_digit || chars.peek().and_then(|&n| decimal_digit(n)).is_none() {
                return None;
            }
            previous_digit = false;
            continue;
        }
        let digit = decimal_digit(c)?;
        value = value.saturating_mul(10).saturating_add(i128::from(digit));
        previous_digit = true;
    }
    Some(if negative { -value } else { value })
}

/// `\d` in a `str` pattern: a Unicode decimal digit (category Nd).
pub(crate) fn is_re_digit(c: char) -> bool {
    decimal_digit(c).is_some()
}

/// `\w` in a `str` pattern: a letter, a digit or numeric character, or `_`.
pub(crate) fn is_re_word(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

/// Whether `c` matches the lower-case ASCII letter `letter` under
/// `re.IGNORECASE`, which also folds U+017F to `s`, U+212A to `k`, and
/// U+0130 and U+0131 to `i`.
pub(crate) fn letter_matches(c: char, letter: char) -> bool {
    c.to_ascii_lowercase() == letter
        || matches!(
            (letter, c),
            ('s', '\u{17f}') | ('k', '\u{212a}') | ('i', '\u{130}' | '\u{131}')
        )
}

/// `[a-z]` under `re.IGNORECASE`.
pub(crate) fn is_re_letter(c: char) -> bool {
    c.is_ascii_alphabetic() || matches!(c, '\u{17f}' | '\u{212a}' | '\u{130}' | '\u{131}')
}

/// The decimal value of a run of `\d` characters, as Python's `int()` reads
/// it: the canonical digits (no leading zeros) and the value, saturated.
pub(crate) fn digits_value(digits: &str) -> (String, i64) {
    let mut canonical = String::new();
    let mut value: i64 = 0;
    for c in digits.chars() {
        let digit = decimal_digit(c).unwrap_or(0);
        if !(canonical.is_empty() && digit == 0) {
            canonical.push(char::from(b'0' + digit));
        }
        value = value.saturating_mul(10).saturating_add(i64::from(digit));
    }
    if canonical.is_empty() {
        canonical.push('0');
    }
    (canonical, value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repr_matches_python() {
        assert_eq!(repr_str("1-5"), "'1-5'");
        assert_eq!(repr_str("it's"), "\"it's\"");
        assert_eq!(repr_str("'\""), "'\\'\"'");
        assert_eq!(repr_str("a\nb\u{7f}"), "'a\\nb\\x7f'");
        assert_eq!(repr_str("\u{663}"), "'\u{663}'");
    }

    #[test]
    fn int_matches_python() {
        assert_eq!(parse_int(" +1 "), Some(1));
        assert_eq!(parse_int("1_0"), Some(10));
        assert_eq!(parse_int("\u{663}"), Some(3));
        assert_eq!(parse_int("-07"), Some(-7));
        for bad in ["", "-", "_1", "1_", "1__0", "1.0", "x", "+-1"] {
            assert_eq!(parse_int(bad), None, "{bad:?}");
        }
    }
}
