//! What became of each line of an import.

use serde::{Deserialize, Serialize};

/// What became of a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mark {
    /// Empty, or only a comment.
    Blank,
    /// It has no effect on orders: drawing, alerts and what only they use.
    LeftOut,
    /// It does the same here.
    Converted,
    /// It is converted, with a difference its reasons name.
    Changed,
    /// It affects orders and could not be converted.
    NotConverted,
}

/// A line of the original.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Line {
    /// Counts from 1.
    pub number: usize,
    /// The line as it was.
    pub source: String,
    /// What became of it.
    pub mark: Mark,
    /// Why, in plain words.
    pub reasons: Vec<String>,
}

/// What became of the whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    /// Every line of the original, in order.
    pub lines: Vec<Line>,
    /// What concerns the whole strategy, or why there is none.
    pub notes: Vec<String>,
    /// Whether there is a strategy at all.
    pub is_strategy: bool,
    /// Whether an AI wrote it, so that its marks are only what the AI says.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub is_draft: bool,
    /// Whether it is a script that places its own orders, and can be tested
    /// as it is. Its lines have no marks then.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub runs_as_is: bool,
}

impl Report {
    /// Whether the strategy may be started: there is one, and no line that
    /// affects orders is missing from it.
    #[must_use]
    pub fn can_start(&self) -> bool {
        self.is_strategy && self.count(Mark::NotConverted) == 0
    }

    /// How many lines have this mark.
    #[must_use]
    pub fn count(&self, mark: Mark) -> usize {
        self.lines.iter().filter(|line| line.mark == mark).count()
    }
}

/// The marks while an import is read. A statement marks all its lines, then
/// the statements inside it mark theirs over it.
#[derive(Debug, Clone)]
pub struct Marks {
    lines: Vec<Line>,
    /// How deeply nested the statement was that marked each line; 0 for none.
    depths: Vec<u32>,
    /// Whether a statement of that line alone could not be converted.
    lost: Vec<bool>,
}

impl Marks {
    /// The unmarked lines of `source`.
    pub fn new(source: &str) -> Self {
        let lines: Vec<Line> = source
            .lines()
            .enumerate()
            .map(|(index, source)| Line {
                number: index + 1,
                source: source.to_owned(),
                mark: Mark::Blank,
                reasons: Vec::new(),
            })
            .collect();
        Self {
            depths: vec![0; lines.len()],
            lost: vec![false; lines.len()],
            lines,
        }
    }

    /// Marks lines `first` to `last`, counted from 1. Blank lines and lines
    /// that only have a comment, as `is_blank` tells, stay as they are.
    pub fn set(
        &mut self,
        first: usize,
        last: usize,
        depth: u32,
        mark: Mark,
        reasons: &[String],
        is_blank: fn(&str) -> bool,
    ) {
        for index in first.max(1) - 1..last.min(self.lines.len()) {
            let line = &mut self.lines[index];
            let is_lost = mark == Mark::NotConverted && first == last;
            if is_blank(&line.source) || self.depths[index] > depth && !is_lost {
                continue;
            }
            // Of two statements on one line, the worse mark counts.
            if self.depths[index] < depth && !self.lost[index] {
                line.reasons.clear();
                line.mark = mark;
            }
            line.mark = line.mark.max(mark);
            for reason in reasons {
                if !line.reasons.contains(reason) {
                    line.reasons.push(reason.clone());
                }
            }
            self.lost[index] |= is_lost;
            self.depths[index] = self.depths[index].max(depth);
        }
    }

    /// The finished report.
    pub fn report(self, notes: Vec<String>, is_strategy: bool) -> Report {
        Report {
            lines: self.lines,
            notes,
            is_strategy,
            is_draft: false,
            runs_as_is: false,
        }
    }
}
