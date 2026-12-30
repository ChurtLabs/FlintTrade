//! Keys and passwords left in a script.

/// Words in a name that say its value is private.
const PRIVATE: [&str; 12] = [
    "apikey", "api_key", "secret", "password", "passwd", "token", "login", "account", "webhook",
    "chatid", "chat_id", "bearer",
];
/// What stands where one was.
const HIDDEN: &str = "hidden";
/// The shortest run of letters and digits that is taken for a key wherever
/// it stands in quotes.
const KEY_LENGTH: usize = 20;

/// Takes what looks like a key, a password or an account number out of
/// `text`. Answers what is left and the lines it changed, counted from 1.
///
/// It goes by names such as `ApiKey` and by the look of the text, so it can
/// miss one.
#[must_use]
pub fn hide(text: &str) -> (String, Vec<usize>) {
    let mut changed = Vec::new();
    let lines: Vec<String> = text
        .lines()
        .enumerate()
        .map(|(index, line)| {
            let clean = hide_in(line);
            if clean != line {
                changed.push(index + 1);
            }
            clean
        })
        .collect();
    (lines.join("\n"), changed)
}

fn hide_in(line: &str) -> String {
    let lower = line.to_lowercase();
    let is_private = PRIVATE.iter().any(|word| lower.contains(word));
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = quote_in(rest) {
        let quote = &rest[at..=at];
        let after = &rest[at + 1..];
        let length = after.find(quote);
        out.push_str(&plain(&rest[..at], is_private));
        let inside = &after[..length.unwrap_or(after.len())];
        out.push_str(quote);
        if is_private && !inside.is_empty() {
            out.push_str(HIDDEN);
        } else {
            out.push_str(&without_keys(inside));
        }
        let Some(length) = length else {
            return out;
        };
        out.push_str(quote);
        rest = &after[length + 1..];
    }
    out.push_str(&plain(rest, is_private));
    out
}

/// Where the first quote is that isn't an apostrophe.
fn quote_in(text: &str) -> Option<usize> {
    let mut before = ' ';
    for (at, c) in text.char_indices() {
        if c == '"' || (c == '\'' && !before.is_alphanumeric()) {
            return Some(at);
        }
        before = c;
    }
    None
}

/// Code outside quotes, where only an account number can stand.
fn plain(code: &str, is_private: bool) -> String {
    if !is_private {
        return code.to_owned();
    }
    by_word(code, |word| {
        word.len() >= 5 && word.bytes().all(|b| b.is_ascii_digit())
    })
}

fn without_keys(text: &str) -> String {
    by_word(text, |word| {
        word.len() >= KEY_LENGTH
            && word.bytes().any(|b| b.is_ascii_digit())
            && word.bytes().any(|b| b.is_ascii_alphabetic())
            && !is_contract(word)
    })
}

/// Whether it is written as an exchange's contract is, such as
/// `BANKNIFTY29DEC2652000CE`.
fn is_contract(word: &str) -> bool {
    ["CE", "PE", "FUT"].iter().any(|end| word.ends_with(end))
        && word
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// `text` with every word for which `is_key` holds hidden.
fn by_word(text: &str, is_key: fn(&str) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    let ends = |c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
    for piece in text.split_inclusive(ends) {
        let word = piece.trim_end_matches(ends);
        out.push_str(if is_key(word) { HIDDEN } else { word });
        out.push_str(&piece[word.len()..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::hide;

    #[test]
    fn private_values_are_hidden_and_the_rest_stays() {
        for (line, left) in [
            (r#"api_key = "abc""#, r#"api_key = "hidden""#),
            (
                "if (AccountNumber() != 80412233) return;",
                "if (AccountNumber() != hidden) return;",
            ),
            (
                r#"url = "https://x.test/bot77:AAG9x-1234567890abcdefgh/send";"#,
                r#"url = "https://x.test/bot77:hidden/send";"#,
            ),
            (
                r#"buy(100000, "BANKNIFTY29DEC2652000CE")"#,
                r#"buy(100000, "BANKNIFTY29DEC2652000CE")"#,
            ),
            (
                "Risk 2% of the account's money.",
                "Risk 2% of the account's money.",
            ),
            ("it's 20 points", "it's 20 points"),
            ("password = 'päss", "password = 'hidden"),
        ] {
            assert_eq!(hide(line).0, left);
            assert_eq!(hide(line).1.is_empty(), line == left);
        }
    }
}
