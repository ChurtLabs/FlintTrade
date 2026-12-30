//! What the Learn window shows: `flinttrade-learn`'s lessons, their text
//! taken apart into paragraphs, lists and tables, and the trading words.
//!
//! The lessons are plain Markdown with only those parts. Nothing here draws
//! or reads a file: the text is built into the app.

pub use flinttrade_learn::{Lesson, TraderKind, Word};

use flinttrade_view::words::learn as w;

/// A part of a lesson's text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Para {
    /// A paragraph.
    Text(String),
    /// A line of a list: its mark (`•`, `1.`) and its words.
    Item(String, String),
    /// A table: its headings, then its rows.
    Grid(Vec<String>, Vec<Vec<String>>),
}

/// Something a lesson's facts come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// Its name.
    pub name: String,
    /// Its page, when it is on the web; the others are FlintTrade's own
    /// documents.
    pub page: Option<String>,
}

/// Every lesson, in order. Empty only if the built-in text cannot be read,
/// which the lessons' own tests rule out.
#[must_use]
pub fn lessons() -> &'static [Lesson] {
    flinttrade_learn::lessons().unwrap_or_default()
}

/// The lessons for `kind`, or every one.
#[must_use]
pub fn lessons_for(kind: Option<TraderKind>) -> Vec<&'static Lesson> {
    kind.map_or_else(
        || lessons().iter().collect(),
        |kind| flinttrade_learn::lessons_for(kind).unwrap_or_default(),
    )
}

/// The trading words whose name or meaning has `asked` in it; all of them
/// when nothing is asked.
#[must_use]
pub fn words(asked: &str) -> Vec<&'static Word> {
    let asked = asked.trim().to_lowercase();
    let mut found: Vec<&Word> = flinttrade_learn::words()
        .iter()
        .filter(|w| {
            w.word.to_lowercase().contains(&asked) || w.meaning.to_lowercase().contains(&asked)
        })
        .collect();
    if !asked.is_empty() {
        // A word itself before those that only mention it.
        found.sort_by_key(|w| !w.word.to_lowercase().contains(&asked));
    }
    found
}

/// What `kind` is called in the window.
#[must_use]
pub const fn kind_name(kind: TraderKind) -> &'static str {
    match kind {
        TraderKind::Learner => w::LEARNER,
        TraderKind::Scalper => w::SCALPER,
        TraderKind::IntradayShares => w::INTRADAY_SHARES,
        TraderKind::OptionBuyer => w::OPTION_BUYER,
        TraderKind::OptionSeller => w::OPTION_SELLER,
        TraderKind::Holder => w::HOLDER,
        TraderKind::Overnight => w::OVERNIGHT,
        TraderKind::Swing => w::SWING,
        TraderKind::Rebalancer => w::REBALANCER,
        TraderKind::Mtf => w::MTF,
        TraderKind::Futures => w::FUTURES,
        TraderKind::Arbitrage => w::ARBITRAGE,
        TraderKind::ResultsNews => w::RESULTS_NEWS,
        TraderKind::IpoCorporateActions => w::IPO_EVENTS,
        TraderKind::CommodityCurrency => w::COMMODITY_CURRENCY,
        TraderKind::Algo => w::ALGO,
        TraderKind::Crypto => w::CRYPTO,
    }
}

/// `1.` and the words after it, for a line of a numbered list.
fn numbered(line: &str) -> Option<(&str, &str)> {
    let (number, words) = line.split_once(". ")?;
    (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())).then_some((number, words))
}

fn cells(line: &str) -> Vec<String> {
    line.trim_matches('|')
        .split('|')
        .map(|cell| cell.trim().to_owned())
        .collect()
}

/// `text` as its parts, top to bottom.
#[must_use]
pub fn paras(text: &str) -> Vec<Para> {
    let mut out: Vec<Para> = Vec::new();
    // Whether the line before belongs with this one.
    let mut open = false;
    for line in text.lines().map(str::trim) {
        if line.is_empty() {
            open = false;
            continue;
        }
        if line.starts_with('|') {
            match out.last_mut().filter(|_| open) {
                Some(Para::Grid(_, rows)) => {
                    if !line.starts_with("|-") {
                        rows.push(cells(line));
                    }
                }
                _ => out.push(Para::Grid(cells(line), Vec::new())),
            }
        } else if let Some(words) = line.strip_prefix("- ") {
            out.push(Para::Item("\u{2022}".to_owned(), words.to_owned()));
        } else if let Some((number, words)) = numbered(line) {
            out.push(Para::Item(format!("{number}."), words.to_owned()));
        } else {
            match out.last_mut().filter(|_| open) {
                Some(Para::Text(before) | Para::Item(_, before)) => {
                    before.push(' ');
                    before.push_str(line);
                }
                _ => out.push(Para::Text(line.to_owned())),
            }
        }
        open = true;
    }
    out
}

/// What `lesson`'s facts come from.
#[must_use]
pub fn sources(lesson: &Lesson) -> Vec<Source> {
    lesson
        .sources
        .lines()
        .filter_map(|line| {
            let (name, rest) = line.trim().strip_prefix("- [")?.split_once("](")?;
            let page = rest.strip_suffix(')')?;
            Some(Source {
                name: name.to_owned(),
                page: page.starts_with("https://").then(|| page.to_owned()),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn a_lessons_text_comes_apart_into_its_parts() {
        let text = "One line\nand its end.\n\n- A mark\n- Another\n\n1. First\n2. Then\n\n\
            | A | B |\n|---|---|\n| 1 | 2 |\n";
        let item = |mark: &str, words: &str| Para::Item(mark.into(), words.into());
        assert_eq!(
            paras(text),
            [
                Para::Text("One line and its end.".into()),
                item("\u{2022}", "A mark"),
                item("\u{2022}", "Another"),
                item("1.", "First"),
                item("2.", "Then"),
                Para::Grid(
                    vec!["A".into(), "B".into()],
                    vec![vec!["1".into(), "2".into()]]
                ),
            ]
        );
    }

    #[::core::prelude::v1::test]
    fn no_lesson_shows_its_markdown() {
        assert!(lessons().len() >= 29);
        for lesson in lessons() {
            let mut shown: Vec<String> = Vec::new();
            for para in paras(lesson.body).into_iter().chain(paras(lesson.task)) {
                match para {
                    Para::Text(words) | Para::Item(_, words) => shown.push(words),
                    Para::Grid(head, rows) => {
                        assert!(!rows.is_empty(), "{}", lesson.id);
                        assert!(rows.iter().all(|r| r.len() == head.len()), "{}", lesson.id);
                        shown.extend(rows.into_iter().flatten());
                    }
                }
            }
            for words in shown {
                for mark in ["**", "`", "](", "##", "|", "<"] {
                    assert!(!words.contains(mark), "{}: {words}", lesson.id);
                }
            }
            // Every source line is one the window can show.
            assert_eq!(
                sources(lesson).len(),
                lesson
                    .sources
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .count(),
                "{}",
                lesson.id
            );
        }
    }

    #[::core::prelude::v1::test]
    fn every_kind_of_trader_has_a_name_and_lessons() {
        let mut names: Vec<&str> = TraderKind::ALL.into_iter().map(kind_name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), TraderKind::ALL.len());
        for kind in TraderKind::ALL {
            assert!(!lessons_for(Some(kind)).is_empty(), "{kind:?}");
        }
        assert_eq!(lessons_for(None).len(), lessons().len());
    }

    #[::core::prelude::v1::test]
    fn a_word_is_found_by_its_name_first_then_its_meaning() {
        assert_eq!(words(" ").len(), flinttrade_learn::words().len());
        let found = words("mtf");
        assert_eq!(found.first().map(|w| w.word), Some("MTF"));
        assert!(words("no such word at all").is_empty());
    }
}
