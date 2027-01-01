//! The user's own documents and the lessons, searched on this computer.
//!
//! A document is text the user picked. It is kept in [`FOLDER`] in the
//! workspace, one file each, and searched by its words alone, so a search
//! needs no AI and sends nothing anywhere. What an AI is asked about the
//! passages found is the desk's to show first.

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use flinttrade_core::ist::IstDateTime;
use flinttrade_store::agent_runs::stamp;
use flinttrade_store::files::{create_private_folders, remove_if_there, save_whole};
use flinttrade_view::helper::{
    AiDocument, AiDocuments, AiPassage, LONGEST_DOCUMENT, MOST_DOCUMENTS, MOST_PASSAGES,
};
use http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{Refusal, bad, text};

/// The documents' folder, in the workspace.
pub const FOLDER: &str = "ai-documents";
/// About how long a passage is, in characters.
const PASSAGE: usize = 900;
/// How much more the user's own words count than a lesson's.
const OWN: f64 = 2.0;
/// The longest name kept, in characters.
const LONGEST_NAME: usize = 120;
/// The most words of a question that are looked for.
const MOST_WORDS: usize = 40;

/// One document's file.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Kept {
    name: String,
    added: String,
    text: String,
}

/// A piece of a document, as it is shown and as it is searched.
struct Passage {
    name: Arc<str>,
    lesson: bool,
    text: String,
    /// How often each word stands in it.
    words: HashMap<String, f64>,
    length: f64,
}

/// Every passage, and in how many of them each word is.
#[derive(Default)]
struct Index {
    passages: Vec<Passage>,
    spread: HashMap<String, f64>,
    average: f64,
}

/// The documents of one workspace.
pub(super) struct Documents {
    folder: PathBuf,
    /// Made at the first search, and again after a change.
    index: Mutex<Option<Arc<Index>>>,
}

/// Words that say nothing about what a text is about.
const COMMON: &[&str] = &[
    "a", "about", "an", "and", "are", "as", "at", "be", "by", "can", "do", "does", "for", "from",
    "how", "i", "if", "in", "is", "it", "its", "me", "my", "of", "on", "or", "should", "so",
    "that", "the", "their", "then", "there", "this", "to", "was", "what", "when", "where", "which",
    "who", "why", "will", "with", "you", "your",
];

/// The words of `text` as they are compared: lower case, and a plural as its
/// singular.
fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .filter(|word| !COMMON.contains(&word.as_str()))
        .map(|word| {
            let plural = word.len() > 3 && word.ends_with('s') && !word.ends_with("ss");
            if plural {
                word[..word.len() - 1].to_owned()
            } else {
                word
            }
        })
}

/// `text` in passages of whole lines, each about [`PASSAGE`] long. A heading
/// goes with what follows it.
fn pieces(text: &str) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut piece = String::new();
    let mut close = |piece: &mut String| {
        let whole = piece.trim();
        if !whole.is_empty() {
            pieces.push(whole.to_owned());
        }
        piece.clear();
    };
    for line in text.lines() {
        let mut line = line.trim_end();
        let full = piece.chars().count() + line.chars().count() > PASSAGE;
        if full || (line.starts_with('#') && piece.chars().count() > PASSAGE / 3) {
            close(&mut piece);
        }
        // A line longer than a passage is cut between words where it has any.
        while line.chars().count() > PASSAGE {
            let end = line
                .char_indices()
                .nth(PASSAGE)
                .map_or(line.len(), |(i, _)| i);
            let cut = line[..end].rfind(' ').filter(|cut| *cut > 0).unwrap_or(end);
            let (now, rest) = line.split_at(cut);
            piece.push_str(now);
            close(&mut piece);
            line = rest.trim_start();
        }
        piece.push_str(line);
        piece.push('\n');
    }
    close(&mut piece);
    pieces
}

impl Index {
    fn add(&mut self, name: &str, lesson: bool, text: &str) {
        let name: Arc<str> = name.into();
        for piece in pieces(text) {
            let mut counts = HashMap::new();
            let mut length = 0.0;
            // The name counts too: it often says what the text is about.
            for word in words(&name).chain(words(&piece)) {
                *counts.entry(word).or_insert(0.0) += 1.0;
                length += 1.0;
            }
            for word in counts.keys() {
                *self.spread.entry(word.clone()).or_insert(0.0) += 1.0;
            }
            self.average += length;
            self.passages.push(Passage {
                name: Arc::clone(&name),
                lesson,
                text: piece,
                words: counts,
                length,
            });
        }
    }

    /// Ready to search: until here `average` is the sum.
    fn done(mut self) -> Self {
        // At most some tens of thousands of passages.
        #[expect(clippy::cast_precision_loss, reason = "a small count")]
        let count = self.passages.len().max(1) as f64;
        self.average = (self.average / count).max(1.0);
        self
    }

    /// The passages that fit `question` best, by Okapi BM25: a rare word
    /// counts more than a common one, and a short passage more than a long
    /// one.
    fn best(&self, question: &str) -> Vec<AiPassage> {
        let asked: HashSet<String> = words(question).take(MOST_WORDS).collect();
        #[expect(clippy::cast_precision_loss, reason = "a small count")]
        let count = self.passages.len() as f64;
        let mut found: Vec<(f64, &Passage)> = self
            .passages
            .iter()
            .filter_map(|passage| {
                let score: f64 = asked
                    .iter()
                    .filter_map(|word| {
                        let here = passage.words.get(word)?;
                        let spread = self.spread.get(word)?;
                        let rare = ((count - spread + 0.5) / (spread + 0.5)).ln_1p();
                        let long = 0.25 + 0.75 * passage.length / self.average;
                        Some(rare * here * 2.2 / (here + 1.2 * long))
                    })
                    .sum();
                let score = if passage.lesson { score } else { score * OWN };
                (score > 0.0).then_some((score, passage))
            })
            .collect();
        found.sort_by(|(a, _), (b, _)| b.total_cmp(a));
        found
            .into_iter()
            .take(MOST_PASSAGES)
            .map(|(_, passage)| AiPassage {
                name: passage.name.to_string(),
                lesson: passage.lesson,
                text: passage.text.clone(),
            })
            .collect()
    }
}

fn broken() -> Refusal {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        "FlintTrade couldn't read or save its copy of your documents. Nothing else was changed."
            .to_owned(),
    )
}

/// Whether `id` names a document's file and nothing else.
fn plain(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())
}

impl Documents {
    pub(super) fn new(root: &Path) -> Self {
        Self {
            folder: root.join(FOLDER),
            index: Mutex::new(None),
        }
    }

    /// Every document's number and contents, oldest first. One that can't be
    /// read is left out.
    fn all(&self) -> Result<Vec<(u64, Kept)>, Refusal> {
        let folder = match std::fs::read_dir(&self.folder) {
            Ok(folder) => folder,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => return Err(broken()),
        };
        let mut all: Vec<(u64, Kept)> = folder
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                let id = path.file_name()?.to_str()?.strip_suffix(".json")?;
                let kept = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
                Some((id.parse().ok()?, kept))
            })
            .collect();
        all.sort_by_key(|(id, _)| *id);
        Ok(all)
    }

    fn told(all: &[(u64, Kept)]) -> AiDocuments {
        AiDocuments {
            documents: all
                .iter()
                .map(|(id, kept)| AiDocument {
                    id: id.to_string(),
                    name: kept.name.clone(),
                    added: kept.added.clone(),
                    characters: kept.text.chars().count() as u64,
                })
                .collect(),
        }
    }

    pub(super) fn list(&self) -> Result<AiDocuments, Refusal> {
        Ok(Self::told(&self.all()?))
    }

    fn forget_index(&self) {
        *self.index.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Keeps a copy of the text in `body`.
    pub(super) fn add(
        &self,
        body: &Map<String, Value>,
        now: IstDateTime,
    ) -> Result<AiDocuments, Refusal> {
        let name = text(body, "name").ok_or_else(|| bad("The document needs a name."))?;
        let name: String = name
            .chars()
            .filter(|c| !c.is_control())
            .take(LONGEST_NAME)
            .collect();
        let words = text(body, "text").ok_or_else(|| bad("This document has no text in it."))?;
        if words.len() > LONGEST_DOCUMENT {
            return Err(bad(
                "This document is too long. Split it, and add each part.",
            ));
        }
        let mut all = self.all()?;
        // The same name again is a newer copy of the same document.
        let same = all.iter().position(|(_, kept)| kept.name == name);
        if same.is_none() && all.len() >= MOST_DOCUMENTS {
            return Err((
                StatusCode::CONFLICT,
                format!("FlintTrade keeps up to {MOST_DOCUMENTS} documents. Remove one first."),
            ));
        }
        let kept = Kept {
            name,
            added: stamp(now),
            text: words.to_owned(),
        };
        let id = same.map_or_else(
            || all.last().map_or(1, |(last, _)| last + 1),
            |at| all[at].0,
        );
        let bytes = serde_json::to_vec(&kept).map_err(|_| broken())?;
        create_private_folders(&self.folder)
            .and_then(|()| save_whole(&self.folder.join(format!("{id}.json")), &bytes))
            .map_err(|_| broken())?;
        match same {
            Some(at) => all[at].1 = kept,
            None => all.push((id, kept)),
        }
        self.forget_index();
        Ok(Self::told(&all))
    }

    /// Removes FlintTrade's copy; the file it came from stays.
    pub(super) fn remove(&self, body: &Map<String, Value>) -> Result<AiDocuments, Refusal> {
        let id = text(body, "id").filter(|id| plain(id));
        let id = id.ok_or_else(|| bad("Name the document."))?;
        remove_if_there(&self.folder.join(format!("{id}.json"))).map_err(|_| broken())?;
        self.forget_index();
        self.list()
    }

    /// What in the documents and the lessons fits the `question` in `body`.
    pub(super) fn search(&self, body: &Map<String, Value>) -> Result<Vec<AiPassage>, Refusal> {
        let question = text(body, "question").ok_or_else(|| bad("Type what to look for."))?;
        let mut index = self.index.lock().unwrap_or_else(PoisonError::into_inner);
        if index.is_none() {
            let mut made = Index::default();
            for (_, kept) in self.all()? {
                made.add(&kept.name, false, &kept.text);
            }
            // Built into the app, and every file is read by the tests.
            for lesson in flinttrade_learn::lessons().unwrap_or_default() {
                made.add(lesson.title, true, lesson.body);
            }
            *index = Some(Arc::new(made.done()));
        }
        let made = index.clone().unwrap_or_default();
        drop(index);
        Ok(made.best(question))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_cut_at_lines_and_headings_and_nothing_is_lost() {
        let long = "word ".repeat(600);
        let text = format!("# One\nFirst.\n{long}\n# Two\n{}\nLast.", "x".repeat(2_000));
        let pieces = pieces(&text);
        assert!(pieces.iter().all(|one| one.chars().count() <= PASSAGE + 1));
        let letters = |text: &str| {
            text.chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
        };
        assert_eq!(letters(&pieces.concat()), letters(&text));
        assert!(super::pieces(" \n\n").is_empty());
    }

    #[test]
    fn the_passage_with_the_rare_words_comes_first() {
        let mut index = Index::default();
        index.add(
            "Rules",
            false,
            "I trade only after the open. I stop after two losses.",
        );
        index.add(
            "Diary",
            false,
            "I trade shares. I trade options. I trade futures.",
        );
        index.add("Straddles", true, "A straddle buys a call and a put.");
        let index = index.done();
        let found = index.best("When do I stop trading after a loss?");
        assert_eq!(found[0].name, "Rules");
        assert!(!found[0].lesson);
        // What the user wrote comes before a lesson that says the same.
        let mut both = Index::default();
        both.add("Lesson", true, "On expiry day, close options early.");
        both.add("Mine", false, "On expiry day, close options early.");
        both.add("Other", true, "Shares can be pledged.");
        assert_eq!(both.done().best("expiry day")[0].name, "Mine");
        // A plural finds its singular, and a name counts.
        assert_eq!(index.best("straddles")[0].name, "Straddles");
        assert!(index.best("the of and").is_empty());
        assert!(index.best("bitcoin").is_empty());
    }

    #[test]
    fn only_a_number_names_a_file() {
        for wrong in ["", "../1", "1.json", "a", "1/2", "123456789012345678901"] {
            assert!(!plain(wrong), "{wrong}");
        }
        assert!(plain("12"));
    }
}
