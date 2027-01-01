//! Reads AmiBroker formulas (AFL).
//!
//! [`convert`] follows the formula's values to `Buy`, `Sell`, `Short` and
//! `Cover`, and turns those with the stops, prices and sizes into rules that
//! trade as AmiBroker's regular test does. A line that only draws is left
//! out; a line the orders depend on and that can't be read keeps the strategy
//! from starting.

mod eval;
mod library;
mod loops;
mod syntax;
mod trades;

use std::collections::HashSet;

use flinttrade_strategy::code;
use flinttrade_strategy::file::{Action, CandleSize, Expr, Level, Size, Step};

use self::eval::Reader;
use crate::pine::value::each;
use crate::report::Marks;
use crate::{Import, Mark, Options};

type Read<T> = Result<T, String>;

const UNCHECKED: &str = "This was read from AmiBroker's guide, and AmiBroker itself has not been run beside it. Compare its trades with AmiBroker's own list before you rely on it; the first candles, while averages still start, can differ.";
const LATCH: &str = "AmiBroker does not say what ExRem and Flip do when both their signals come on one candle; here the second one counts.";

/// Converts an AmiBroker formula.
///
/// The answer always has a report. The strategy, when there is one, always
/// passes [`StrategyFile::check`](flinttrade_strategy::StrategyFile::check).
#[must_use]
pub fn convert(source: &str, options: &Options) -> Import {
    let nothing = |marks: Marks, note: String| Import {
        strategy: None,
        report: marks.report(vec![note], false),
        start_money: None,
    };
    let (statements, count) = match syntax::read(source) {
        Ok(found) => found,
        Err(problem) => {
            return nothing(
                Marks::new(source),
                format!("This formula can't be read: {problem}."),
            );
        }
    };
    let mut reader = Reader::new(options.candle, count);
    reader.file.test.tick = options.tick;
    reader.run(&statements);
    if !reader.has_trades() {
        return nothing(
            marks(source, &reader, false),
            "This formula has no Buy or Short, so there is nothing to trade. It draws, or looks for shares.".to_owned(),
        );
    }
    let mut notes = Vec::new();
    let start_money = reader.trades(&mut notes);
    if options.candle != CandleSize::Day {
        notes.push("Times are read as the times candles open, which is how AmiBroker marks them unless its settings say otherwise.".to_owned());
        if !reads_time(&reader) {
            notes.pop();
        }
    }

    let lines: Vec<&str> = source.lines().collect();
    let mut told: Vec<Step> = Vec::new();
    let mut seen = HashSet::new();
    for fate in &reader.fates {
        if let Some(reason) = fate.refused.as_ref().filter(|_| fate.is_used)
            && seen.insert(fate.first)
        {
            let line = lines.get(fate.first.max(1) - 1).copied().unwrap_or("");
            told.push(
                Action::NotConverted {
                    source: line.trim().to_owned(),
                    reason: reason.clone(),
                }
                .into(),
            );
        }
    }
    drop_unread(&mut reader);
    told.append(&mut reader.file.rules);
    reader.file.rules = told;
    if code::write(&reader.file).contains("or_else(candles_since(") {
        notes.push(LATCH.to_owned());
    }
    notes.push(UNCHECKED.to_owned());
    let marks = marks(source, &reader, true);
    if let Err(problems) = reader.file.check() {
        let problem = problems.first().map(ToString::to_string);
        return nothing(
            marks,
            format!(
                "This formula could not be turned into a strategy: {}",
                problem.unwrap_or_default()
            ),
        );
    }
    Import {
        strategy: Some(reader.file),
        report: marks.report(notes, true),
        start_money,
    }
}

fn is_blank(line: &str) -> bool {
    let line = line.trim_matches(|c: char| c.is_whitespace() || matches!(c, '{' | '}' | ';'));
    line.is_empty()
        || line.eq_ignore_ascii_case("else")
        || line.starts_with("//")
        || line.starts_with("/*") && line.find("*/").is_none_or(|end| end + 2 == line.len())
}

fn marks(source: &str, reader: &Reader<'_>, trades: bool) -> Marks {
    let mut marks = Marks::new(source);
    for fate in reader.fates.iter().filter(|fate| fate.first > 0) {
        let (mark, reasons) = match &fate.refused {
            _ if !fate.is_used || !trades => (Mark::LeftOut, Vec::new()),
            Some(reason) => (Mark::NotConverted, vec![reason.clone()]),
            None if fate.changed.is_empty() => (Mark::Converted, Vec::new()),
            None => (Mark::Changed, fate.changed.clone()),
        };
        marks.set(fate.first, fate.last, fate.depth, mark, &reasons, is_blank);
    }
    marks
}

fn reads_time(reader: &Reader<'_>) -> bool {
    let mut names = HashSet::new();
    for own in &reader.file.calculations {
        note(&own.value, &mut names);
    }
    in_rules(&reader.file.rules, &mut names);
    ["time", "hour", "minute"]
        .iter()
        .any(|own| names.contains(*own))
}

fn note(expr: &Expr, names: &mut HashSet<String>) {
    each(expr, &mut |part| {
        if let Expr::Name(own) = part {
            names.insert(own.clone());
        }
    });
}

fn in_rules(steps: &[Step], names: &mut HashSet<String>) {
    for step in steps {
        match &step.action {
            Action::If {
                when,
                then,
                otherwise_if,
                otherwise,
            } => {
                note(when, names);
                in_rules(then, names);
                for branch in otherwise_if {
                    note(&branch.when, names);
                    in_rules(&branch.then, names);
                }
                in_rules(otherwise, names);
            }
            Action::Enter(entry) => {
                let (Size::Units(size)
                | Size::Money(size)
                | Size::EquityPercent(size)
                | Size::Lots(size)) = &entry.size;
                note(size, names);
                let own = &entry.protection;
                let trail = own.trail.as_ref().map(|trail| &trail.by);
                for level in [own.stop.as_ref(), own.target.as_ref(), trail]
                    .into_iter()
                    .flatten()
                {
                    let (Level::Points(level) | Level::Percent(level) | Level::Price(level)) =
                        level;
                    note(level, names);
                }
            }
            _ => {}
        }
    }
}

/// Leaves out the calculations and settings that no order reads.
fn drop_unread(reader: &mut Reader<'_>) {
    let mut names = HashSet::new();
    in_rules(&reader.file.rules, &mut names);
    let mut steps = std::mem::take(&mut reader.steps);
    loops::drop_unread(&mut steps, &mut names, &note);
    reader.file.rules.splice(0..0, steps);
    reader
        .file
        .remembered
        .retain(|own| names.contains(&own.name));
    // A calculation reads only what stands above it.
    for own in reader.file.calculations.iter().rev() {
        if names.contains(&own.name) {
            note(&own.value, &mut names);
        }
    }
    reader
        .file
        .calculations
        .retain(|own| names.contains(&own.name));
    reader.file.settings.retain(|own| names.contains(&own.name));
}
