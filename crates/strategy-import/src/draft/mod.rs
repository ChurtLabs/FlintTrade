//! Drafts by an AI, for platforms with no reader here.
//!
//! This only writes the question and checks the answer. The caller sends the
//! question to the model the user chose and shows the user what leaves the
//! computer. The model gets no tools: all it can do is answer with a
//! strategy in FlintTrade's own code and say what became of each line.
//!
//! What it says is not trusted. The code has to pass the same checks as any
//! other strategy. A line it says nothing of, or an order it leaves out,
//! stays in the strategy as not converted, so the strategy can't be started.
//! None of this shows that the draft is right: only a comparison of trades
//! can, and [`Report::is_draft`] says so wherever the import goes.

mod guide;
mod source;

use std::collections::BTreeMap;

use flinttrade_strategy::StrategyFile;
use flinttrade_strategy::code;
use flinttrade_strategy::file::{Action, CandleSize, Problem, Step};
use serde::Deserialize;
use serde_json::{Value, json};

pub use source::Source;

use crate::secrets::hide;
use crate::{Import, Line, Mark, Options, Report};

/// How often one draft may ask the model, the first time included.
pub const MOST_ASKS: usize = 3;
/// The longest original, in bytes. More would not fit most models.
pub const MOST_BYTES: usize = 200_000;
/// The longest answer read, in bytes.
const MOST_ANSWER: usize = 1_000_000;
/// The most of the model's own notes kept, and of each, the characters.
const MOST_NOTES: usize = 10;
const MOST_TEXT: usize = 300;
/// The most mistakes told to the model at once.
const MOST_MISTAKES: usize = 20;

/// Why there is nothing to ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftError {
    /// The original is empty.
    Empty,
    /// It is longer than [`MOST_BYTES`].
    TooLong,
}

/// One turn of the talk with the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Turn {
    /// Whether the model said it.
    pub by_model: bool,
    /// What was said.
    pub text: String,
}

/// What to send to the model. Its answer must be JSON that fits `schema`.
#[derive(Debug, Clone, PartialEq)]
pub struct Question {
    /// A short name for the schema.
    pub name: &'static str,
    /// What it is told to do: FlintTrade's own words only.
    pub system: String,
    /// The talk so far. The original is only ever in here, as data.
    pub turns: Vec<Turn>,
    /// The JSON schema of the answer.
    pub schema: Value,
}

/// What an answer led to.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// The import, or an import without a strategy when the model's last
    /// answer was still no use.
    Done(Box<Import>),
    /// The answer had mistakes: ask this next.
    AskAgain(Box<Question>),
}

/// A strategy being rewritten by an AI.
#[derive(Debug, Clone)]
pub struct Draft {
    from: Source,
    options: Options,
    /// The original without its keys.
    text: String,
    hidden: Vec<usize>,
    turns: Vec<Turn>,
    asked: usize,
}

/// The answer as the model writes it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    code: String,
    lines: Vec<Told>,
    notes: Vec<String>,
}

/// What it says of some lines.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Told {
    first: usize,
    last: usize,
    mark: Mark,
    reason: String,
}

impl Draft {
    /// Prepares `text` from the platform `from`. Keys and passwords found in
    /// it are taken out first.
    ///
    /// # Errors
    ///
    /// [`DraftError`] when it is empty or too long.
    pub fn new(text: &str, from: Source, options: &Options) -> Result<Self, DraftError> {
        if text.trim().is_empty() {
            return Err(DraftError::Empty);
        }
        if text.len() > MOST_BYTES {
            return Err(DraftError::TooLong);
        }
        let (text, hidden) = hide(text);
        let numbered: Vec<String> = text
            .lines()
            .enumerate()
            .map(|(index, line)| format!("{}: {line}", index + 1))
            .collect();
        let first = json!({
            "from": from.name(),
            "candle": options.candle.to_string(),
            "lines": numbered,
        });
        Ok(Self {
            from,
            options: options.clone(),
            text,
            hidden,
            turns: vec![Turn {
                by_model: false,
                text: first.to_string(),
            }],
            asked: 1,
        })
    }

    /// The original without its keys: what the model sees, and what may be
    /// kept.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Where the original comes from.
    #[must_use]
    pub const fn source(&self) -> Source {
        self.from
    }

    /// The candle the draft trades on, whatever the original says.
    #[must_use]
    pub const fn candle(&self) -> CandleSize {
        self.options.candle
    }

    /// The lines something was taken out of, counted from 1.
    #[must_use]
    pub fn hidden(&self) -> &[usize] {
        &self.hidden
    }

    /// What to ask the model now.
    #[must_use]
    pub fn question(&self) -> Question {
        Question {
            name: "strategy_draft",
            system: guide::system(),
            turns: self.turns.clone(),
            schema: guide::schema(),
        }
    }

    /// Reads the model's answer to the last question. After [`MOST_ASKS`] it
    /// is always [`Reply::Done`].
    pub fn read(&mut self, answer: &str) -> Reply {
        let mut mistakes = Vec::new();
        let read = self.check(answer, &mut mistakes);
        if !mistakes.is_empty() && self.asked < MOST_ASKS {
            self.asked += 1;
            let list: Vec<_> = mistakes.iter().take(MOST_MISTAKES).collect();
            self.turns.push(Turn {
                by_model: true,
                text: answer.chars().take(MOST_BYTES).collect(),
            });
            self.turns.push(Turn {
                by_model: false,
                text: json!({
                    "mistakes": list,
                    "do": "Give the whole answer again with these put right.",
                })
                .to_string(),
            });
            return Reply::AskAgain(Box::new(self.question()));
        }
        let (strategy, lines, mut notes) = match read {
            Some((strategy, lines, told)) => {
                let mut notes = vec![DRAFT_NOTE.to_owned()];
                let told = told.iter().map(|note| plain(note));
                let told = told.filter(|note| !note.is_empty()).take(MOST_NOTES);
                notes.extend(told.map(|note| format!("The AI adds: {note}")));
                (Some(strategy), lines, notes)
            }
            None => {
                let why = mistakes.first().map(|why| plain(why)).unwrap_or_default();
                let note = format!("The AI's answer could not be used: {why}");
                let lines = self.marked(&BTreeMap::new()).0;
                (None, lines, vec![note])
            }
        };
        if !self.hidden.is_empty() {
            notes.push(format!(
                "What looked like a key, password or account number was taken out of {} before the AI saw it.",
                line_list(&self.hidden),
            ));
        }
        Reply::Done(Box::new(Import {
            report: Report {
                lines,
                notes,
                is_strategy: strategy.is_some(),
                is_draft: true,
                runs_as_is: false,
            },
            strategy,
            start_money: None,
        }))
    }

    /// Checks an answer and lists its mistakes. Answers the strategy with its
    /// lines and the model's notes when there is one that can be kept.
    fn check(
        &self,
        answer: &str,
        mistakes: &mut Vec<String>,
    ) -> Option<(StrategyFile, Vec<Line>, Vec<String>)> {
        let answer = match read_answer(answer) {
            Ok(answer) => answer,
            Err(why) => {
                mistakes.push(why);
                return None;
            }
        };
        let strategy = self.strategy(&answer.code, mistakes);
        let count = self.text.lines().count();
        let mut told: BTreeMap<usize, (Mark, Vec<String>)> = BTreeMap::new();
        for part in &answer.lines {
            if part.first == 0 || part.last > count || part.first > part.last {
                mistakes.push(format!(
                    "There are no lines {} to {}: the lines are 1 to {count}.",
                    part.first, part.last,
                ));
                continue;
            }
            for number in part.first..=part.last {
                let line = told.entry(number).or_insert((Mark::Blank, Vec::new()));
                if part.mark > line.0 {
                    *line = (part.mark, Vec::new());
                }
                let reason = plain(&part.reason);
                if part.mark == line.0 && !reason.is_empty() && !line.1.contains(&reason) {
                    line.1.push(reason);
                }
            }
        }
        let (lines, wrong) = self.marked(&told);
        mistakes.extend(wrong);
        let mut strategy = strategy?;
        strategy.rules.extend(left(&lines));
        if let Err(problems) = strategy.check() {
            mistakes.extend(problems.iter().map(words));
            return None;
        }
        Some((strategy, lines, answer.notes))
    }

    /// The strategy in the model's code, if it can be kept.
    fn strategy(&self, text: &str, mistakes: &mut Vec<String>) -> Option<StrategyFile> {
        let mut strategy = match code::read(text) {
            Ok(strategy) => strategy,
            Err(problems) => {
                mistakes.extend(problems.iter().map(words));
                return None;
            }
        };
        // The person chose these, not the model.
        strategy.prices.candle = self.options.candle;
        strategy.prices.instrument = None;
        strategy.test.tick = self.options.tick;
        if any(&strategy.rules, |action| {
            matches!(action, Action::NotConverted { .. })
        }) {
            mistakes.push(
                "Don't write not_converted in the code. Give the line that mark instead."
                    .to_owned(),
            );
            return None;
        }
        if !any(&strategy.rules, |action| matches!(action, Action::Enter(_))) {
            mistakes.push("The code never buys or sells.".to_owned());
            return None;
        }
        Some(strategy)
    }

    /// Every line of the original with its mark from `told`, and what is
    /// wrong with those marks.
    fn marked(&self, told: &BTreeMap<usize, (Mark, Vec<String>)>) -> (Vec<Line>, Vec<String>) {
        let blank = self.from.blank_lines(&self.text);
        let mut lines = Vec::new();
        let (mut unsaid, mut dropped) = (Vec::new(), Vec::new());
        for (index, source) in self.text.lines().enumerate() {
            let number = index + 1;
            let mark = told.get(&number).filter(|(mark, _)| *mark != Mark::Blank);
            let (mark, reasons) = match mark {
                _ if blank[index] => (Mark::Blank, Vec::new()),
                None => {
                    unsaid.push(number);
                    let why = "the AI did not say what became of this line";
                    (Mark::NotConverted, vec![why.to_owned()])
                }
                Some((Mark::LeftOut, _)) if self.from.orders(source) => {
                    dropped.push(number);
                    let why = "this line sends or changes an order, and the AI left it out";
                    (Mark::NotConverted, vec![why.to_owned()])
                }
                Some((mark @ (Mark::Changed | Mark::NotConverted), why)) if why.is_empty() => {
                    (*mark, vec!["the AI gave no reason".to_owned()])
                }
                Some((mark, why)) => (*mark, why.clone()),
            };
            lines.push(Line {
                number,
                source: source.to_owned(),
                mark,
                reasons,
            });
        }
        let mut wrong = Vec::new();
        if !unsaid.is_empty() {
            wrong.push(format!("Nothing is said of {}.", line_list(&unsaid)));
        }
        if !dropped.is_empty() {
            wrong.push(format!(
                "An order can't be left out: convert {} or mark it not_converted.",
                line_list(&dropped),
            ));
        }
        (lines, wrong)
    }
}

/// What every draft says first.
const DRAFT_NOTE: &str = "An AI wrote this draft, and its marks are what the AI says of its own work. It can be wrong where every line looks right. Compare its trades with the original's before you rely on it.";

fn read_answer(text: &str) -> Result<Answer, String> {
    if text.len() > MOST_ANSWER {
        return Err("The answer is too long.".to_owned());
    }
    // Some models put their JSON in a fence.
    let json = match (text.find('{'), text.rfind('}')) {
        (Some(from), Some(to)) if from < to => &text[from..=to],
        _ => return Err("The answer is not JSON.".to_owned()),
    };
    serde_json::from_str(json)
        .map_err(|error| format!("The answer is not the JSON asked for: {error}"))
}

/// A step for each run of lines that was not converted, which keeps the
/// strategy from running.
fn left(lines: &[Line]) -> Vec<Step> {
    let mut steps: Vec<(usize, String, String)> = Vec::new();
    for line in lines.iter().filter(|line| line.mark == Mark::NotConverted) {
        let why = line.reasons.join("; ");
        match steps.last_mut() {
            Some((last, source, reason)) if *last + 1 == line.number && *reason == why => {
                *last = line.number;
                source.push(' ');
                source.push_str(line.source.trim());
            }
            _ => steps.push((line.number, line.source.trim().to_owned(), why)),
        }
    }
    steps
        .into_iter()
        .map(|(_, source, reason)| Step {
            comment: None,
            action: Action::NotConverted {
                source: plain(&source),
                reason: plain(&reason),
            },
        })
        .collect()
}

/// Whether `test` holds for any action in `steps`, at any depth.
fn any(steps: &[Step], test: fn(&Action) -> bool) -> bool {
    steps.iter().any(|step| {
        test(&step.action)
            || match &step.action {
                Action::If {
                    then,
                    otherwise_if,
                    otherwise,
                    ..
                } => {
                    any(then, test)
                        || any(otherwise, test)
                        || otherwise_if.iter().any(|branch| any(&branch.then, test))
                }
                Action::Repeat { body, .. } => any(body, test),
                _ => false,
            }
    })
}

fn words(problem: &Problem) -> String {
    format!("The code, {}: {}", problem.place, problem.message)
}

/// One line of text, not too long.
fn plain(text: &str) -> String {
    let text = text.trim().chars();
    text.map(|c| if c.is_control() { ' ' } else { c })
        .take(MOST_TEXT)
        .collect()
}

/// `line 3`, or `lines 3, 7 to 9`.
fn line_list(numbers: &[usize]) -> String {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for &number in numbers {
        match runs.last_mut() {
            Some((_, last)) if *last + 1 == number => *last = number,
            _ => runs.push((number, number)),
        }
    }
    let shown: Vec<String> = runs
        .iter()
        .map(|&(first, last)| match last - first {
            0 => first.to_string(),
            _ => format!("{first} to {last}"),
        })
        .collect();
    let one = numbers.len() == 1;
    format!(
        "{} {}",
        if one { "line" } else { "lines" },
        shown.join(", ")
    )
}
