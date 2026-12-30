//! Takes what could name a person or open an account out of the user's note.
//!
//! It can't know a name, so the user is asked to read the text before it goes.

/// The longest note kept, in characters.
pub const LONGEST: usize = 1000;

/// A run of letters this long, or longer, is a key and not a word.
const LONG_WORD: usize = 24;

/// Words after which the next word is the secret itself.
const SECRET_NAMES: &[&str] = &[
    "password",
    "passcode",
    "passphrase",
    "pin",
    "otp",
    "totp",
    "secret",
    "token",
    "key",
    "apikey",
];

/// Joining words that can stand between a secret's name and the secret.
const JOINING: &[&str] = &["is", "was", "=", ":", "-"];

/// `note` without numbers, emails, links, file paths and keys. Each leaves a
/// word in brackets, so the user can see that something was taken out.
#[must_use]
pub fn clean(note: &str) -> String {
    let short: String = note.trim().chars().take(LONGEST).collect();
    let lines: Vec<String> = short.lines().map(clean_line).collect();
    lines.join("\n").trim().to_owned()
}

fn clean_line(line: &str) -> String {
    let mut words: Vec<&str> = Vec::new();
    // Set by "my password is", so the next word goes whatever it is.
    let mut secret_next = false;
    for word in line.split(|c: char| c.is_whitespace() || is_hidden(c)) {
        let lower = word.to_lowercase();
        let joining = JOINING.contains(&lower.as_str());
        if word.is_empty() {
            continue;
        }
        if secret_next {
            words.push(if joining { word } else { "[removed]" });
            secret_next = joining;
        } else if joining {
            secret_next = words
                .last()
                .is_some_and(|before| ends_with_secret_name(before));
            words.push(word);
        } else if let Some((name, value)) = lower.split_once([':', '='])
            && ends_with_secret_name(name)
        {
            // `token=abc`, or `password:` with the password after it.
            secret_next = value.is_empty();
            words.push(if secret_next { word } else { "[removed]" });
        } else {
            words.push(replaced(word).unwrap_or(word));
        }
    }
    words.join(" ")
}

fn ends_with_secret_name(word: &str) -> bool {
    word.to_lowercase()
        .rsplit(|c: char| !c.is_alphanumeric())
        .find(|part| !part.is_empty())
        .is_some_and(|last| SECRET_NAMES.contains(&last))
}

/// What stands in `word`'s place, if it can't stay.
fn replaced(word: &str) -> Option<&'static str> {
    if word.contains('@') {
        Some("[email]")
    } else if word.contains("://") || word.to_lowercase().starts_with("www.") {
        Some("[link]")
    } else if word.contains('\\') || word.starts_with(['/', '~']) || word.matches('/').count() > 1 {
        Some("[path]")
    } else if word.chars().any(char::is_numeric) {
        // Account numbers, amounts, phone numbers, and symbols such as
        // NIFTY26JAN25000CE.
        Some("[number]")
    } else if word
        .split(|c: char| !(c.is_ascii_alphabetic() || c == '_' || c == '-' || c == '+' || c == '='))
        .any(|part| part.len() >= LONG_WORD)
    {
        Some("[key]")
    } else {
        None
    }
}

/// Characters that show nothing, or turn the text's direction around.
fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_could_name_a_person_or_open_an_account_is_taken_out() {
        let cases = [
            (
                "The chart froze when I zoomed in.",
                "The chart froze when I zoomed in.",
            ),
            (
                "my client id AB1234 is stuck",
                "my client id [number] is stuck",
            ),
            (
                "lost ₹12,500.50 on NIFTY26JAN25000CE",
                "lost [number] on [number]",
            ),
            (
                "call me on +91 98765 43210",
                "call me on [number] [number] [number]",
            ),
            ("खाता १२३४५६", "खाता [number]"),
            (
                "write to asha@example.com please",
                "write to [email] please",
            ),
            ("see https://example.com/x?token=abc", "see [link]"),
            (
                "in /home/asha/flint and C:\\Users\\asha",
                "in [path] and [path]",
            ),
            ("my password is hunter", "my password is [removed]"),
            ("PIN: abcd and token=xyz", "PIN: [removed] and [removed]"),
            ("password = open sesame", "password = [removed] sesame"),
            ("press the key twice", "press the key twice"),
            ("eyJhbGciOiJIUzIQiLCJhbGciOiJ", "[key]"),
            ("one\u{202e}two\u{200b}three", "one two three"),
            ("first line\n\nsecond line", "first line\n\nsecond line"),
        ];
        for (note, expected) in cases {
            assert_eq!(clean(note), expected, "{note}");
        }
    }

    #[test]
    fn cleaning_twice_changes_nothing_more_and_a_long_note_is_cut() {
        let once = clean("token=abc, AB1234 and asha@example.com");
        assert_eq!(clean(&once), once);
        assert_eq!(clean(&"word ".repeat(1000)).chars().count(), LONGEST - 1);
    }
}
