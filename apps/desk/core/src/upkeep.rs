//! Looking after FlintTrade itself from the desk: what is posted to the
//! engine's backup, update, report, address and erase routes, and how its answers read.

use flinttrade_view::engine::route;
use flinttrade_view::upkeep::{
    AddressStanding, BackupStanding, EraseStanding, ReportStanding, UpdateStanding,
};
use zeroize::Zeroizing;

use crate::engine::client::{Client, LinkError, Local, Session};
use crate::engine::http;

/// The shortest backup passphrase the engine takes, in characters.
pub const SHORTEST_PASSPHRASE: usize = 12;

/// Which of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// The encrypted backups.
    Backup,
    /// New versions.
    Updates,
    /// Problem reports.
    Reports,
    /// This computer's internet address.
    Address,
    /// Deleting it all.
    Erase,
}

/// Where one of them stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// The backups.
    Backup(BackupStanding),
    /// New versions.
    Updates(UpdateStanding),
    /// Problem reports.
    Reports(ReportStanding),
    /// This computer's internet address.
    Address(AddressStanding),
    /// Deleting it all.
    Erase(EraseStanding),
}

/// An act that changes something: the last part of its path, and its body.
pub struct Act {
    /// `make`, `restore`, `look`.
    pub name: &'static str,
    /// Its JSON ([`body`]), wiped when dropped.
    pub body: Zeroizing<Vec<u8>>,
}

impl Part {
    const fn path(self) -> &'static str {
        match self {
            Self::Backup => route::BACKUPS,
            Self::Updates => route::UPDATES,
            Self::Reports => route::REPORTS,
            Self::Address => route::ADDRESS,
            Self::Erase => route::ERASE,
        }
    }

    /// Does `act`, or with none only reads, and says where this stands then.
    ///
    /// # Errors
    ///
    /// As every read's.
    pub fn ask(
        self,
        client: &Client,
        session: &Session,
        act: Option<&Act>,
    ) -> Result<Local<Standing>, LinkError> {
        let path = act.map_or_else(
            || self.path().to_owned(),
            |act| format!("{}/{}", self.path(), act.name),
        );
        let body = act.map(|act| act.body.as_slice());
        Ok(match self {
            Self::Backup => client.local(session, &path, body)?.map(Standing::Backup),
            Self::Updates => client.local(session, &path, body)?.map(Standing::Updates),
            Self::Reports => client.local(session, &path, body)?.map(Standing::Reports),
            Self::Address => client.local(session, &path, body)?.map(Standing::Address),
            Self::Erase => client.local(session, &path, body)?.map(Standing::Erase),
        })
    }
}

/// A value in a body.
#[derive(Clone, Copy)]
pub enum Value<'a> {
    /// Words.
    Text(&'a str),
    /// What was typed into a masked box, in UTF-8.
    Secret(&'a [u8]),
    /// A whole number.
    Number(u16),
    /// Yes or no.
    Flag(bool),
    /// Several words.
    List(&'a [&'a str]),
}

/// The JSON object of `fields`. Its room is set aside once, so it never
/// moves and leaves a copy of a secret behind.
#[must_use]
pub fn body(fields: &[(&str, Value<'_>)]) -> Zeroizing<Vec<u8>> {
    let room: usize = fields
        .iter()
        .map(|(name, value)| {
            let value = match value {
                Value::Text(text) => text.len(),
                Value::Secret(typed) => typed.len(),
                Value::Number(_) | Value::Flag(_) => 1,
                Value::List(texts) => texts.iter().map(|text| text.len() + 1).sum(),
            };
            6 * (name.len() + value) + 8
        })
        .sum();
    let mut out = Zeroizing::new(Vec::with_capacity(room + 2));
    out.push(b'{');
    for (i, (name, value)) in fields.iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        http::json_string(&mut out, name.as_bytes());
        out.push(b':');
        match value {
            Value::Text(text) => http::json_string(&mut out, text.as_bytes()),
            Value::Secret(typed) => http::json_string(&mut out, typed),
            Value::Number(n) => out.extend_from_slice(n.to_string().as_bytes()),
            Value::Flag(yes) => out.extend_from_slice(if *yes { b"true" } else { b"false" }),
            Value::List(texts) => {
                out.push(b'[');
                for (i, text) in texts.iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    http::json_string(&mut out, text.as_bytes());
                }
                out.push(b']');
            }
        }
    }
    out.push(b'}');
    out
}

/// The engine's `words` as a sentence: a capital first and a full stop last.
#[must_use]
pub fn sentence(words: &str) -> String {
    let words = words.trim();
    let mut letters = words.chars();
    let mut out: String = letters
        .next()
        .into_iter()
        .flat_map(char::to_uppercase)
        .chain(letters)
        .collect();
    if !out.is_empty() && !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

/// How many daily backups `typed` asks for.
#[must_use]
pub fn keep(typed: &str) -> Option<u16> {
    typed.trim().parse().ok().filter(|n| (1..=999).contains(n))
}

/// Whether `address` is a page of GitHub's, the only site these pages open.
#[must_use]
pub fn is_github(address: &str) -> bool {
    address.starts_with("https://github.com/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_is_json_whatever_is_typed_and_never_grows() {
        let typed = "a\"b\\c\u{1}\u{20b9}".repeat(20);
        let out = body(&[
            ("passphrase", Value::Secret(typed.as_bytes())),
            ("folder", Value::Text("C:\\backups")),
            ("keep_daily", Value::Number(65_535)),
            ("include_prices", Value::Flag(false)),
            ("addresses", Value::List(&["203.0.113.4", "a\"b"])),
            ("none", Value::List(&[])),
        ]);
        let read: serde_json::Value = serde_json::from_slice(&out).expect("json");
        assert_eq!(read["passphrase"], typed.as_str());
        assert_eq!(read["folder"], "C:\\backups");
        assert_eq!(read["keep_daily"], 65_535);
        assert_eq!(read["include_prices"], false);
        assert_eq!(read["addresses"][1], "a\"b");
        assert_eq!(read["none"], serde_json::json!([]));
        assert_eq!(&*body(&[]), b"{}");
        // As much room as was set aside at first.
        let worst = "\u{1}".repeat(100);
        let out = body(&[("p", Value::Secret(worst.as_bytes()))]);
        assert_eq!(out.capacity(), 6 * 101 + 10);
    }

    #[test]
    fn the_engines_words_read_as_a_sentence() {
        assert_eq!(
            sentence("that passphrase does not open this backup"),
            "That passphrase does not open this backup."
        );
        assert_eq!(sentence("Already one."), "Already one.");
        assert_eq!(sentence(" "), "");
    }

    #[test]
    fn a_number_of_backups_is_from_1_to_999() {
        assert_eq!(keep(" 14 "), Some(14));
        for bad in ["0", "1000", "-1", "two", ""] {
            assert_eq!(keep(bad), None, "{bad}");
        }
    }

    #[test]
    fn only_github_is_opened() {
        assert!(is_github("https://github.com/example/project/releases"));
        assert!(!is_github("https://github.com.example.org/"));
        assert!(!is_github("file:///etc/passwd"));
    }
}
