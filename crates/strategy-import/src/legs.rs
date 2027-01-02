//! What the files of option platforms have in common: a list of options to
//! buy and sell, each with its strike, its expiry and its exits.

use flinttrade_strategy::StrategyFile;
use flinttrade_strategy::file::{
    Action, CandleSize, Entry, Expiry, Holding, OptionPick, Protection, Right, Side, Size, Step,
};
use serde_json::Value;

use crate::pine::value::{equal, name, num};
use crate::report::{Line, Report};
use crate::{Import, Mark};

pub type Read<T> = Result<T, String>;

pub const UNKNOWN: &str = "it isn't known here, so its effect on the orders can't be told";

/// An option to trade.
pub struct Leg {
    pub right: Right,
    /// Strikes out of the money; below zero is in the money.
    pub strikes: i32,
    pub expiry: Expiry,
    pub side: Side,
    pub lots: f64,
    pub protection: Protection,
}

impl Leg {
    /// `sell ATM CE`.
    pub fn name(&self) -> String {
        let strike = match self.strikes {
            0 => "ATM".to_owned(),
            out @ 1.. => format!("OTM{out}"),
            within => format!("ITM{}", -within),
        };
        let right = match self.right {
            Right::Call => "CE",
            Right::Put => "PE",
        };
        format!("{} {strike} {right}", self.side.code())
    }

    fn entry(self, id: String) -> Step {
        Action::Enter(Box::new(Entry {
            side: self.side,
            size: Size::Lots(num(self.lots)),
            limit: None,
            trigger: None,
            id: Some(id),
            group: None,
            option: Some(OptionPick {
                right: self.right,
                strikes: num(f64::from(self.strikes)),
                expiry: self.expiry,
            }),
            protection: self.protection,
        }))
        .into()
    }
}

/// The report's lines and the strategy's steps while a file is read.
pub struct Writer {
    pub file: StrategyFile,
    pub lines: Vec<Line>,
    pub notes: Vec<String>,
    /// What to do with no position, and with one.
    pub enter: Vec<Step>,
    pub hold: Vec<Step>,
    names: Vec<String>,
}

impl Writer {
    pub fn new(name: &str) -> Self {
        // Both platforms look at their rules all the time.
        let mut file = StrategyFile::new(name, CandleSize::Minutes(1));
        file.prices.holding = Holding::Overnight;
        Self {
            file,
            lines: Vec::new(),
            notes: Vec::new(),
            enter: Vec::new(),
            hold: Vec::new(),
            names: Vec::new(),
        }
    }

    /// Adds a line to the report and gives its place.
    pub fn line(&mut self, source: &str) -> usize {
        self.lines.push(Line {
            number: self.lines.len() + 1,
            source: source.to_owned(),
            mark: Mark::Converted,
            reasons: Vec::new(),
        });
        self.lines.len() - 1
    }

    pub fn changed(&mut self, at: usize, reason: &str) {
        let line = &mut self.lines[at];
        line.mark = line.mark.max(Mark::Changed);
        if !line.reasons.iter().any(|known| known == reason) {
            line.reasons.push(reason.to_owned());
        }
    }

    /// Marks a line that can't be converted, and gives the step that keeps
    /// the strategy from starting without it.
    pub fn refused(&mut self, at: usize, reason: &str) -> Step {
        let line = &mut self.lines[at];
        line.mark = Mark::NotConverted;
        line.reasons = vec![reason.to_owned()];
        Action::NotConverted {
            source: line.source.clone(),
            reason: reason.to_owned(),
        }
        .into()
    }

    /// Names every setting that isn't known here and says something.
    pub fn unknown(&mut self, of: &str, object: &serde_json::Map<String, Value>, known: &[&str]) {
        for (key, value) in object {
            if known.contains(&key.as_str()) || key.starts_with('_') || is_empty(value) {
                continue;
            }
            let at = self.line(&format!("{of}{key}: {}", shown(value)));
            let step = self.refused(at, UNKNOWN);
            self.enter.push(step);
        }
    }

    /// The step that trades a leg, under a name that no other leg has.
    pub fn leg(&mut self, leg: Leg) -> Step {
        let wanted = leg.name();
        let own = std::iter::once(wanted.clone())
            .chain((2..).map(|count| format!("{wanted} {count}")))
            .find(|own| !self.names.contains(own))
            .unwrap_or_default();
        self.names.push(own.clone());
        leg.entry(own)
    }

    /// The strategy, or why there is none.
    pub fn finish(mut self) -> Import {
        if self.names.is_empty() {
            return nothing(
                "There is no option to buy or sell in this file that can be read.",
                self.lines,
            );
        }
        self.file.rules.push(
            Action::If {
                when: equal(name("position"), num(0.0)),
                then: self.enter,
                otherwise_if: Vec::new(),
                otherwise: self.hold,
            }
            .into(),
        );
        if let Err(problems) = self.file.check() {
            let problem = problems.first().map(ToString::to_string);
            return nothing(
                &format!(
                    "This file could not be turned into a strategy: {}",
                    problem.unwrap_or_default()
                ),
                self.lines,
            );
        }
        Import {
            strategy: Some(self.file),
            report: Report {
                lines: self.lines,
                notes: self.notes,
                is_strategy: true,
                is_draft: false,
                runs_as_is: false,
            },
            start_money: None,
        }
    }
}

pub fn nothing(note: &str, lines: Vec<Line>) -> Import {
    Import {
        strategy: None,
        report: Report {
            lines,
            notes: vec![note.to_owned()],
            is_strategy: false,
            is_draft: false,
            runs_as_is: false,
        },
        start_money: None,
    }
}

/// Whether a setting says nothing.
fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Bool(is_on) => !is_on,
        Value::Number(number) => number.as_f64() == Some(0.0),
        Value::String(text) => {
            matches!(
                text.trim().to_ascii_lowercase().as_str(),
                "" | "no" | "none" | "0" | "false"
            )
        }
        Value::Array(parts) => parts.iter().all(is_empty),
        Value::Object(parts) => parts.values().all(is_empty),
    }
}

/// A setting as the report shows it, cut short.
fn shown(value: &Value) -> String {
    let text = match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    match text.char_indices().nth(120) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text,
    }
}

/// A text under `key`, without the space around it.
pub fn word<'a>(object: &'a serde_json::Map<String, Value>, key: &str) -> Option<&'a str> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}
