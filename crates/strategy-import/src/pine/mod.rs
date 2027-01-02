//! TradingView's Pine Script, versions 1 to 6.
//!
//! PineWASM's parser reads the script. This turns what it read into a
//! [`StrategyFile`]: inputs become settings, values worked out from prices
//! become calculations, `var`s become remembered values and the rest becomes
//! rules. The user's own functions are written out where they are called.

mod calls;
mod dates;
mod inputs;
mod kept;
mod larger;
mod lists;
mod live;
mod loops;
pub(crate) mod names;
mod orders;
pub(crate) mod steps;
pub(crate) mod value;
mod words;

use std::collections::{HashMap, HashSet};

use flinttrade_core::Decimal;
use flinttrade_strategy::StrategyFile;
use flinttrade_strategy::file::{
    Action, Calculation, CandleSize, Expr, FillTime, Larger, Loss, PricePath, Problem, Reversal,
    SettingKind, Step,
};
use flinttrade_strategy::words::Kind;
use pinewasm_span::{SourceFile, SourceId, Span};
use pinewasm_syntax::ast::{EnumDecl, FuncDef, Item, Program, Stmt, TypeDecl};

use self::live::Live;
use self::value::Val;
use crate::report::Marks;
use crate::{Import, Mark, Options};

/// Why a line can't be converted, in plain words.
type Refusal = String;
type Read<T> = Result<T, Refusal>;

/// The most times an import is read again after its file did not check.
const ROUNDS: usize = 200;
/// The most parts the values of one script may have together, so functions
/// written out inside functions can't grow without end.
const MOST_PARTS: usize = 200_000;

/// Converts a Pine script.
///
/// The answer always has a report. It has a strategy when the text is a
/// strategy that places orders, and that strategy always passes
/// [`StrategyFile::check`].
#[must_use]
pub fn convert(source: &str, options: &Options) -> Import {
    let nothing = |note: &str| Import {
        strategy: None,
        report: Marks::new(source).report(vec![note.to_owned()], false),
        start_money: None,
    };
    let parsed = pinewasm_parse::parse(source);
    let text = SourceFile::new(SourceId(0), "import", source);
    if let Some(error) = parsed.diagnostics.iter().find(|d| d.is_error()) {
        let mut marks = Marks::new(source);
        let line = error.primary_span().map_or(1, |span| {
            usize::try_from(text.line_col(span.start).line).unwrap_or(1)
        });
        let reason = [format!("Pine could not be read here: {}", error.message)];
        marks.set(line, line, 1, Mark::NotConverted, &reason, |_| false);
        let note = format!("This script could not be read: line {line} has a mistake.");
        return Import {
            strategy: None,
            report: marks.report(vec![note], false),
            start_money: None,
        };
    }
    let program = &parsed.program;
    if program
        .items
        .iter()
        .any(|i| matches!(i, Item::Indicator(_)))
    {
        return nothing(
            "This is an indicator, not a strategy: it places no orders. Import the strategy that uses it.",
        );
    }
    if !program.items.iter().any(|i| matches!(i, Item::Strategy(_))) {
        return nothing("This is not a Pine strategy: it has no strategy(...) line.");
    }
    // A value of the wrong kind or a name used the wrong way only shows when
    // the finished file is checked. The line it came from is then refused,
    // and the script is read again without it.
    let mut refused = HashMap::new();
    let mut fixed = HashSet::new();
    let mut nobody = HashSet::new();
    for _ in 0..ROUNDS {
        let mut reader = Reader::new(source, &text, program, options, &refused, &fixed, &nobody);
        let rules = reader.program(program);
        // A loop is written out for the settings as they are, so those stop
        // being settings.
        let more = std::mem::take(&mut reader.counts);
        if !more.is_subset(&fixed) {
            fixed.extend(more);
            continue;
        }
        // Only known once every line was read.
        let mut entries = Some(HashSet::new());
        note_entries(&rules.steps, &mut entries);
        let asked = std::mem::take(&mut reader.asked);
        if let Some(entries) = entries {
            let before = nobody.len();
            let unknown = asked.into_iter().filter(|id| !entries.contains(id));
            let unknown: HashSet<_> = unknown.chain(nobody.iter().cloned()).collect();
            if unknown.len() > before {
                nobody = unknown;
                continue;
            }
        }
        let has_orders = has_orders(&rules.steps);
        let origins = rules.origins;
        reader.file.rules = rules.steps;
        reader.drop_unused();
        let Err(problems) = reader.file.check() else {
            if !has_orders {
                return nothing("This strategy places no orders.");
            }
            return Import {
                strategy: Some(reader.file),
                report: reader.marks.report(reader.whole, true),
                start_money: Some(reader.start_money),
            };
        };
        let lines: Vec<_> = problems
            .iter()
            .filter_map(|problem| {
                let line = reader.line_of_problem(problem, &origins)?;
                Some((line, problem.message.clone()))
            })
            .collect();
        let before = refused.len();
        for (line, message) in lines {
            refused.entry(line).or_insert(message);
        }
        if refused.len() == before {
            break;
        }
    }
    nothing("This script could not be turned into a strategy FlintTrade can hold.")
}

fn has_orders(steps: &[Step]) -> bool {
    steps.iter().any(|step| match &step.action {
        Action::Enter(_) | Action::NotConverted { .. } => true,
        Action::If {
            then,
            otherwise_if,
            otherwise,
            ..
        } => {
            has_orders(then)
                || has_orders(otherwise)
                || otherwise_if.iter().any(|branch| has_orders(&branch.then))
        }
        Action::Repeat { body, .. } => has_orders(body),
        _ => false,
    })
}

/// Collects the names of entries, or nothing at all once a line was not
/// converted, which may have been one.
fn note_entries(steps: &[Step], found: &mut Option<HashSet<String>>) {
    for step in steps {
        match &step.action {
            Action::NotConverted { .. } => *found = None,
            Action::Enter(entry) => {
                if let (Some(found), Some(id)) = (found.as_mut(), &entry.id) {
                    found.insert(id.clone());
                }
            }
            Action::If {
                then,
                otherwise_if,
                otherwise,
                ..
            } => {
                note_entries(then, found);
                for branch in otherwise_if {
                    note_entries(&branch.then, found);
                }
                note_entries(otherwise, found);
            }
            Action::Repeat { body, .. } => note_entries(body, found),
            _ => {}
        }
    }
}

/// Where a step came from.
#[derive(Debug, Clone)]
struct Origin {
    line: usize,
    /// The steps inside it: what `do` holds, then each `otherwise_if`, then
    /// `otherwise`.
    blocks: Vec<Vec<Origin>>,
}

/// Steps, and where each came from.
#[derive(Debug, Default)]
struct Block {
    steps: Vec<Step>,
    origins: Vec<Origin>,
}

impl Block {
    fn push(&mut self, line: usize, step: impl Into<Step>) {
        self.push_with(line, step.into(), Vec::new());
    }

    fn push_with(&mut self, line: usize, step: Step, blocks: Vec<Vec<Origin>>) {
        self.steps.push(step);
        self.origins.push(Origin { line, blocks });
    }

    /// Puts other steps in front of the one at `index`.
    fn put_before(&mut self, index: usize, block: Self) {
        self.steps.splice(index..index, block.steps);
        self.origins.splice(index..index, block.origins);
    }

    fn cut(&mut self, len: usize) {
        self.steps.truncate(len);
        self.origins.truncate(len);
    }
}

/// What a value of the file depends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Setting,
    Prices,
    Rules,
}

/// What a name of the script stands for.
#[derive(Debug, Clone)]
enum Bound {
    Value(Val),
    /// A value the rules change, by its name in the file.
    Changing(String),
    /// Lost with a line that was not converted.
    Lost,
    /// An object from a list whose order changed since.
    Gone,
}

struct Reader<'a> {
    options: &'a Options,
    version: u32,
    text: &'a SourceFile,
    lines: Vec<&'a str>,
    functions: HashMap<String, &'a FuncDef>,
    /// Functions of one name that differ in what they take.
    twice: HashSet<String>,
    enums: HashMap<String, &'a EnumDecl>,
    types: HashMap<String, &'a TypeDecl>,
    live: Live,
    refused: &'a HashMap<usize, Refusal>,
    /// Settings that stay as they are, because a loop counts with them.
    stays: &'a HashSet<String>,
    /// Names of entries no line sends.
    nobody: &'a HashSet<String>,
    /// Names of entries that lines close, cancel or give exits.
    asked: HashSet<String>,
    /// Settings a loop was found to count with.
    counts: HashSet<String>,
    /// Names given a new value somewhere with `:=`.
    reassigned: HashSet<String>,
    /// Those only ever changed on lines every candle reaches, and never read
    /// on an earlier candle.
    steady: HashSet<String>,

    file: StrategyFile,
    /// The kind of every named value in the file, and what it depends on.
    known: HashMap<String, (Kind, Place)>,
    /// The line each setting, calculation and remembered value came from.
    named_at: HashMap<String, usize>,
    /// Calculations the script has no name for.
    helpers: HashSet<String>,
    /// Settings that chose between two ways of which only one was converted.
    spent: HashSet<String>,
    marks: Marks,
    whole: Vec<String>,
    start_money: Decimal,
    default_size: orders::SizeUnit,
    default_quantity: Expr,
    /// The exit that already belongs to an entry, by the entry's name.
    exits: HashMap<Option<String>, Vec<orders::OwnExit>>,

    /// Names in reach, innermost last. Only the first and those from `base`
    /// on can be seen: a function does not see its caller's.
    scopes: Vec<HashMap<String, Bound>>,
    base: usize,
    /// Differences found in the statement being read.
    notes: Vec<String>,
    /// The line being read.
    line: usize,
    /// How many questions stand before this part of the script is reached.
    conditions: u32,
    /// Functions being written out.
    calls: u32,
    parts: usize,
    /// Why a function that places orders could not be written out.
    broken: Option<Refusal>,
    /// The name and comment for a setting made by the value being read.
    naming: Option<(String, Option<String>)>,
    /// Steps that must run before the statement being read, from functions
    /// that keep values.
    before: Block,
    /// `conditions` where the statement being read stands.
    standing: u32,
    /// Loops being written out turn by turn.
    turns: u32,
    /// Whether the script lets entries buy, and sell.
    allowed: [Expr; 2],
    /// The most units the script lets itself hold.
    most_held: Option<Expr>,
    /// What `strategy.order` adds up to on a candle.
    net: Option<orders::Net>,
    /// Whether an entry was read already.
    entered: bool,

    /// The name for a list made by the value being read.
    list_name: Option<String>,
    /// How many lists there were before the statement being read.
    lists_before: usize,
    /// Lists and kept values the statement being read has read so far.
    reads: HashSet<String>,
    /// The same of the statements that called the function being read.
    pending: HashSet<String>,
    /// The lists being gone through.
    walked: Vec<lists::ListOf>,
    /// Whether the loop is left right after the statement being read.
    leaves_next: bool,
    /// How many scopes lay outside each loop being read.
    loops: Vec<usize>,
    /// Values of the file that hold a part of an object.
    slots: HashSet<String>,
    /// The remembered answer to whether the rules ran before.
    started: Option<String>,
    /// How many questions about settings stand before this part.
    ways: u32,
}

impl<'a> Reader<'a> {
    fn new(
        source: &'a str,
        text: &'a SourceFile,
        program: &'a Program,
        options: &'a Options,
        refused: &'a HashMap<usize, Refusal>,
        stays: &'a HashSet<String>,
        nobody: &'a HashSet<String>,
    ) -> Self {
        let mut functions = HashMap::new();
        let mut twice = HashSet::new();
        let mut enums = HashMap::new();
        let mut types = HashMap::new();
        let mut statements = Vec::new();
        let mut reassigned = HashSet::new();
        for item in &program.items {
            match item {
                Item::FuncDef(function) => {
                    let name = function.name.name.clone();
                    if functions.insert(name.clone(), function).is_some() {
                        twice.insert(name);
                    }
                    note_reassigned(&function.body, &mut reassigned);
                }
                Item::EnumDef(kinds) => {
                    enums.insert(kinds.name.name.clone(), kinds);
                }
                Item::TypeDef(own) => {
                    types.insert(own.name.name.clone(), own);
                }
                Item::Stmt(statement) => {
                    statements.push(statement);
                    note_reassigned(std::slice::from_ref(statement), &mut reassigned);
                }
                _ => {}
            }
        }
        let mut inside = HashSet::new();
        let mut steady = HashSet::new();
        for statement in &statements {
            match statement {
                Stmt::Reassign { name, .. } => {
                    steady.insert(name.name.clone());
                }
                statement => note_reassigned(std::slice::from_ref(*statement), &mut inside),
            }
        }
        for function in functions.values() {
            note_reassigned(&function.body, &mut inside);
        }
        steady.retain(|name| !inside.contains(name) && !is_looked_back(source, name));
        let live = Live::new(&statements, &functions, &types);
        let mut file = StrategyFile::new("Imported strategy", options.candle);
        file.prices.holding = flinttrade_strategy::file::Holding::Overnight;
        file.test.path = PricePath::NearestFirst;
        file.test.fill = FillTime::NextOpen;
        file.test.tick = options.tick;
        file.test.reversal = Reversal::WhenPlaced;
        Self {
            options,
            // A script without a version line is version 1.
            version: program.version.map_or(1, |v| v.version),
            text,
            lines: source.lines().collect(),
            functions,
            twice,
            enums,
            types,
            live,
            refused,
            stays,
            nobody,
            asked: HashSet::new(),
            counts: HashSet::new(),
            reassigned,
            steady,
            file,
            known: HashMap::new(),
            named_at: HashMap::new(),
            helpers: HashSet::new(),
            spent: HashSet::new(),
            marks: Marks::new(source),
            whole: Vec::new(),
            start_money: Decimal::from(1_000_000),
            default_size: orders::SizeUnit::Units,
            default_quantity: value::num(1.0),
            exits: HashMap::new(),
            scopes: vec![HashMap::new()],
            base: 0,
            notes: Vec::new(),
            line: 0,
            conditions: 0,
            calls: 0,
            parts: 0,
            broken: None,
            naming: None,
            before: Block::default(),
            standing: 0,
            turns: 0,
            allowed: [Expr::Truth(true), Expr::Truth(true)],
            most_held: None,
            net: None,
            entered: false,
            list_name: None,
            lists_before: 0,
            reads: HashSet::new(),
            pending: HashSet::new(),
            walked: Vec::new(),
            leaves_next: false,
            loops: Vec::new(),
            slots: HashSet::new(),
            started: None,
            ways: 0,
        }
    }

    fn program(&mut self, program: &'a Program) -> Block {
        let mut rules = Block::default();
        for item in &program.items {
            let (first, last) = self.lines_of(item.span());
            self.line = first;
            let mark = match item {
                Item::Strategy(declaration) => {
                    self.file.comment = self.comment(first, last);
                    match self.declaration(declaration) {
                        Ok(()) => self.mark_now(),
                        Err(reason) => {
                            self.fail(&mut rules, 0, first, last, &reason);
                            self.notes = vec![reason];
                            Mark::NotConverted
                        }
                    }
                }
                Item::Stmt(statement) => {
                    self.statement(statement, &mut rules, 1);
                    continue;
                }
                Item::FuncDef(function) => {
                    let name = &function.name.name;
                    let is_method = function.receiver.is_some() && self.live.has_method(name);
                    if self.live.has(name) || is_method || self.live.ordering.contains(name) {
                        Mark::Converted
                    } else {
                        self.unused()
                    }
                }
                Item::EnumDef(kinds) if self.live.has(&kinds.name.name) => Mark::Converted,
                Item::TypeDef(own) if self.live.has(&own.name.name) => Mark::Converted,
                // Pine's own calculations are read by the same first word as a
                // library's; one that is not Pine's own is refused where it
                // is used.
                Item::Import(import)
                    if self.live.has(&import.alias.name)
                        && !matches!(import.alias.name.as_str(), "ta" | "math") =>
                {
                    let reason = "it uses a library, and only the script itself was imported";
                    self.notes = vec![reason.to_owned()];
                    Mark::NotConverted
                }
                _ => self.unused(),
            };
            let reasons = std::mem::take(&mut self.notes);
            self.mark(first, last, 1, mark, &reasons);
        }
        self.send_net(&mut rules);
        if let Some(started) = self.started.clone() {
            let set = Action::Set {
                name: started,
                value: Expr::Truth(true),
            };
            rules.push(self.line, set);
        }
        rules
    }

    /// The mark of a part no order depends on.
    fn unused(&mut self) -> Mark {
        self.notes = vec!["no order depends on it".to_owned()];
        Mark::LeftOut
    }

    /// The mark of what was just converted.
    fn mark_now(&self) -> Mark {
        if self.notes.is_empty() {
            Mark::Converted
        } else {
            Mark::Changed
        }
    }

    fn mark(&mut self, first: usize, last: usize, depth: u32, mark: Mark, reasons: &[String]) {
        let is_blank = |line: &str| {
            let line = line.trim();
            line.is_empty() || line.starts_with("//")
        };
        self.marks.set(first, last, depth, mark, reasons, is_blank);
    }

    /// Notes a difference between Pine and FlintTrade on this line.
    fn note(&mut self, difference: impl Into<String>) {
        let difference = difference.into();
        if !self.notes.contains(&difference) {
            self.notes.push(difference);
        }
    }

    /// Leaves a line that was not converted in the rules after `kept` steps.
    fn fail(&mut self, out: &mut Block, kept: usize, first: usize, last: usize, reason: &str) {
        out.cut(kept);
        let lines = first.max(1) - 1..last.min(self.lines.len());
        let parts: Vec<&str> = self.lines[lines].iter().map(|line| line.trim()).collect();
        out.push(
            first,
            Action::NotConverted {
                source: shown(&parts.join(" ")),
                reason: shown(reason),
            },
        );
    }

    /// The first and last line of a part of the script.
    fn lines_of(&self, span: Span) -> (usize, usize) {
        let line = |at: u32| usize::try_from(self.text.line_col(at).line).unwrap_or(1);
        // A block's span may take in the line break after it.
        let source = &self.text.text;
        let from = usize::try_from(span.start).unwrap_or(0);
        let to = usize::try_from(span.end).unwrap_or(0).min(source.len());
        let inside = source.get(from..to).unwrap_or("").trim_end().len();
        let first = line(span.start);
        let last = line(u32::try_from(from + inside.saturating_sub(1)).unwrap_or(span.start));
        (first, last.max(first))
    }

    /// The user's comments right above a part and at the end of its line.
    fn comment(&self, first: usize, last: usize) -> Option<String> {
        let mut found = Vec::new();
        for line in self.lines[..first.saturating_sub(1)].iter().rev() {
            let Some(comment) = line.trim().strip_prefix("//") else {
                break;
            };
            if comment.starts_with('@') {
                break;
            }
            found.push(comment.trim());
        }
        found.reverse();
        if first == last {
            found.extend(self.lines.get(first - 1).and_then(|line| end_comment(line)));
        }
        let text: Vec<String> = found
            .into_iter()
            .map(|line| line.chars().filter(|c| !c.is_control()).collect::<String>())
            .filter(|line| !line.is_empty())
            .collect();
        (!text.is_empty()).then(|| text.join("\n"))
    }

    /// A name for the file that nothing has yet.
    fn fresh(&self, wanted: &str) -> String {
        let plain = names::plain(wanted);
        if !self.known.contains_key(&plain) {
            return plain;
        }
        (2_u32..)
            .map(|n| format!("{}_{n}", plain.trim_end_matches('_')))
            .find(|name| !self.known.contains_key(name))
            .unwrap_or(plain)
    }

    fn remember_name(&mut self, name: &str, kind: Kind, place: Place) {
        self.known.insert(name.to_owned(), (kind, place));
        self.named_at.insert(name.to_owned(), self.line);
    }

    /// Adds a calculation and gives back its name in the file.
    fn calculation(&mut self, wanted: &str, value: Expr, comment: Option<String>) -> String {
        let name = self.fresh(wanted);
        self.remember_name(&name, self.kind(&value), Place::Prices);
        self.file.calculations.push(Calculation {
            name: name.clone(),
            comment,
            larger: None,
            value,
        });
        name
    }

    /// Names a part of a longer value, so it is written once.
    fn helper(&mut self, wanted: &str, value: Expr) -> Expr {
        if matches!(value, Expr::Name(_)) || !self.is_prices(&value) {
            return value;
        }
        let mut known = self.file.calculations.iter();
        if let Some(same) = known.find(|c| c.larger.is_none() && c.value == value) {
            return value::name(&same.name);
        }
        let name = self.calculation(wanted, value, None);
        self.helpers.insert(name.clone());
        Expr::Name(name)
    }

    /// Names a value on larger candles, which always needs one.
    fn larger_helper(&mut self, larger: Larger, value: Expr) -> Expr {
        let mut known = self.file.calculations.iter();
        if let Some(same) = known.find(|c| c.larger.as_ref() == Some(&larger) && c.value == value) {
            return value::name(&same.name);
        }
        let wanted = match larger.candle {
            CandleSize::Day => "daily".to_owned(),
            CandleSize::Week => "weekly".to_owned(),
            CandleSize::Months(1) => "monthly".to_owned(),
            CandleSize::Months(months) => format!("on_{months}_months"),
            CandleSize::Minutes(minutes) => format!("on_{minutes}m"),
        };
        let wanted = match &larger.of {
            None => wanted,
            Some(of) if larger.candle == self.options.candle => crate::symbols::short(of),
            Some(of) => format!("{}_{wanted}", crate::symbols::short(of)),
        };
        let name = self.calculation(&wanted, value, None);
        if let Some(made) = self.file.calculations.last_mut() {
            made.larger = Some(larger);
        }
        self.helpers.insert(name.clone());
        Expr::Name(name)
    }

    /// Gives a helper made by the statement being read the statement's own
    /// name and comment.
    fn rename_helper(&mut self, from: &str, wanted: &str, comment: Option<String>) -> Option<Expr> {
        if self.named_at.get(from) != Some(&self.line) || !self.helpers.contains(from) {
            return None;
        }
        let mut read = false;
        for calculation in &self.file.calculations {
            value::each(&calculation.value, &mut |part| {
                read |= matches!(part, Expr::Name(name) if name == from);
            });
        }
        if read {
            return None;
        }
        let name = if names::plain(wanted) == from {
            from.to_owned()
        } else {
            self.fresh(wanted)
        };
        let at = self.file.calculations.iter().position(|c| c.name == from)?;
        self.file.calculations[at].larger.as_ref()?;
        self.file.calculations[at].name.clone_from(&name);
        self.file.calculations[at].comment = comment;
        self.helpers.remove(from);
        let (kind, place) = self.known.remove(from)?;
        self.named_at.remove(from);
        self.remember_name(&name, kind, place);
        Some(Expr::Name(name))
    }

    /// Drops helpers and settings that only a part that was not converted used.
    fn drop_unused(&mut self) {
        let mut used = HashSet::new();
        let mut see = |expr: &Expr| {
            value::each(expr, &mut |part| {
                if let Expr::Name(name) = part {
                    used.insert(name.clone());
                }
            });
        };
        steps::each_expr(&self.file.rules, &mut see);
        let exits = &self.file.exits;
        for loss in [&exits.day_loss, &exits.drawdown].into_iter().flatten() {
            let (Loss::Money(most) | Loss::Percent(most)) = loss;
            see(most);
        }
        let counts = exits.orders_per_day.iter().chain(&exits.losing_days);
        counts.for_each(&mut see);
        // A calculation only reads those above it.
        let mut kept = Vec::new();
        for calculation in std::mem::take(&mut self.file.calculations)
            .into_iter()
            .rev()
        {
            if !self.helpers.contains(&calculation.name) || used.contains(&calculation.name) {
                value::each(&calculation.value, &mut |part| {
                    if let Expr::Name(name) = part {
                        used.insert(name.clone());
                    }
                });
                kept.push(calculation);
            }
        }
        kept.reverse();
        self.file.calculations = kept;
        for remembered in &self.file.remembered {
            value::each(&remembered.start, &mut |part| {
                if let Expr::Name(name) = part {
                    used.insert(name.clone());
                }
            });
        }
        let spent = &self.spent;
        self.file
            .settings
            .retain(|setting| !spent.contains(&setting.name) || used.contains(&setting.name));
    }

    /// The line of the script a problem in the file came from.
    fn line_of_problem(&self, problem: &Problem, origins: &[Origin]) -> Option<usize> {
        let mut parts = problem.place.split('/').skip(1);
        let section = parts.next()?;
        let index: Option<usize> = parts.next().and_then(|part| part.parse().ok());
        let name = match section {
            "settings" => &self.file.settings.get(index?)?.name,
            "calculations" => &self.file.calculations.get(index?)?.name,
            "remembered" => &self.file.remembered.get(index?)?.name,
            "lists" => &self.file.lists.get(index?)?.name,
            "rules" => {
                let mut origin = origins.get(index?)?;
                while let Some(part) = parts.next() {
                    let block = match part {
                        "do" => 0,
                        "otherwise" => origin.blocks.len().saturating_sub(1),
                        "otherwise_if" => {
                            let Some(branch) = parts.next().and_then(|p| p.parse::<usize>().ok())
                            else {
                                break;
                            };
                            if parts.next() != Some("do") {
                                break;
                            }
                            branch + 1
                        }
                        _ => continue,
                    };
                    let next = parts.next().and_then(|part| part.parse::<usize>().ok());
                    match next.and_then(|index| origin.blocks.get(block)?.get(index)) {
                        Some(inner) => origin = inner,
                        None => break,
                    }
                }
                return Some(origin.line);
            }
            // The file's own fields come from the strategy line.
            _ => return self.named_at.get("strategy").copied(),
        };
        self.named_at.get(name).copied()
    }

    /// What kind of value an expression gives.
    fn kind(&self, expr: &Expr) -> Kind {
        use flinttrade_strategy::words::{ACCOUNT_WORDS, CANDLE_WORDS, find_call};
        match expr {
            Expr::Number(_) | Expr::Minus(_) | Expr::Math { .. } => Kind::Number,
            Expr::Truth(_) | Expr::Not(_) | Expr::Compare { .. } => Kind::Truth,
            Expr::All(_) | Expr::Any(_) => Kind::Truth,
            Expr::Text(_) => Kind::Text,
            Expr::Clock(_) => Kind::Clock,
            Expr::Missing => Kind::Unknown,
            Expr::Past { of, .. } => self.kind(of),
            Expr::Choose {
                then, otherwise, ..
            } => match self.kind(then) {
                Kind::Unknown => self.kind(otherwise),
                kind => kind,
            },
            Expr::Name(name) => self.known.get(name).map_or_else(
                || {
                    let mut words = CANDLE_WORDS.iter().chain(ACCOUNT_WORDS);
                    words
                        .find(|word| word.name == name)
                        .map_or(Kind::Unknown, |word| word.kind)
                },
                |(kind, _)| *kind,
            ),
            Expr::Call { name, inputs } => match find_call(name).map(|word| word.gives) {
                Some(Kind::Unknown) | None => inputs
                    .first()
                    .map_or(Kind::Unknown, |input| self.kind(input)),
                Some(kind) => kind,
            },
        }
    }

    /// Whether every name in an expression passes `test`.
    fn names_all(&self, expr: &Expr, test: &dyn Fn(&str) -> bool) -> bool {
        let mut all = true;
        value::each(expr, &mut |part| {
            if let Expr::Name(name) = part {
                all &= test(name);
            }
        });
        all
    }

    /// Whether it comes from prices and settings alone.
    fn is_prices(&self, expr: &Expr) -> bool {
        use flinttrade_strategy::words::ACCOUNT_WORDS;
        self.names_all(expr, &|name| match self.known.get(name) {
            Some((_, place)) => *place != Place::Rules,
            None => ACCOUNT_WORDS.iter().all(|word| word.name != name),
        })
    }

    /// Whether it stays the same on every candle.
    fn is_fixed(&self, expr: &Expr) -> bool {
        const ONE_CANDLE: &[&str] = &[
            "abs",
            "sign",
            "min",
            "max",
            "sqrt",
            "log",
            "exp",
            "power",
            "atan",
            "acos",
            "asin",
            "tan",
            "cos",
            "sin",
            "floor",
            "ceil",
            "round",
            "is_missing",
            "or_else",
        ];
        let mut fixed = true;
        value::each(expr, &mut |part| match part {
            Expr::Past { .. } => fixed = false,
            Expr::Call { name, .. } => fixed &= ONE_CANDLE.contains(&name.as_str()),
            _ => {}
        });
        fixed
            && self.names_all(expr, &|name| {
                matches!(self.known.get(name), Some((_, Place::Setting)))
            })
    }

    /// The word a choice setting holds, or a plain word.
    fn fixed_text(&mut self, expr: &Expr) -> Option<String> {
        match expr {
            Expr::Text(text) => Some(text.clone()),
            Expr::Name(name) => {
                let setting = self.file.settings.iter().find(|s| s.name == *name)?;
                let SettingKind::Choice { value, .. } = &setting.kind else {
                    return None;
                };
                let value = value.clone();
                self.note(format!("this keeps {value:?} when {name} is changed"));
                Some(value)
            }
            _ => None,
        }
    }
}

fn note_reassigned(statements: &[Stmt], names: &mut HashSet<String>) {
    for statement in statements {
        statement.for_each_reassigned_name(&mut |name| {
            names.insert(name.name.clone());
        });
    }
}

/// Whether a script may read a name's value on an earlier candle.
fn is_looked_back(source: &str, name: &str) -> bool {
    source.match_indices(name).any(|(at, _)| {
        let before = source[..at].chars().next_back();
        let after = source[at + name.len()..].trim_start();
        after.starts_with('[') && !before.is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

/// Text that can be kept in the file: one line, not too long.
fn shown(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(500)
        .collect()
}

/// The comment at the end of a line of code.
fn end_comment(line: &str) -> Option<&str> {
    let mut quote = None;
    let mut before = ' ';
    for (at, c) in line.char_indices() {
        match quote {
            Some(open) if c == open && before != '\\' => quote = None,
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '/' && before == '/' => return Some(line[at + 1..].trim()),
            _ => {}
        }
        before = if before == '\\' { ' ' } else { c };
    }
    None
}
