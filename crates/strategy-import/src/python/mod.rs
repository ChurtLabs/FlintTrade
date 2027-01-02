//! Reads Python strategies written for Backtrader, backtesting.py, vectorbt
//! and pandas.
//!
//! The script is read, never run. [`convert`] follows what the strategy's
//! `next` would do on a candle and writes it down as the steps of a candle's
//! close: its indicators become calculations, its parameters settings, and the
//! values it keeps on `self` remembered values. Its own functions are written
//! out where they are called.
//!
//! What an order means depends on the position, which these libraries keep as
//! one net number. The reading is therefore repeated until it knows every
//! position the strategy can hold.
//!
//! vectorbt and pandas scripts have no `next`: they make columns of signals or
//! positions, and `tables` writes down what those make of a candle. A script
//! with a loop of its own over the candles is read by `candles`.

mod candles;
mod eval;
mod indicators;
mod library;
mod notebook;
mod orders;
mod signals;
mod steps;
mod tables;
pub(crate) mod value;

use std::collections::{HashMap, HashSet};

use flinttrade_core::Decimal;
use flinttrade_strategy::StrategyFile;
use flinttrade_strategy::file::{
    Action, Calculation, EmaStart, Expr, Holding, Remembered, Setting, SettingKind, Step,
};
use flinttrade_strategy::words::Kind;
use ruff_python_ast as py;
use ruff_python_ast::visitor::{Visitor, walk_stmt};
use ruff_python_ast::{Stmt, StmtClassDef, StmtFunctionDef};
use ruff_text_size::{Ranged, TextRange, TextSize};

use self::orders::{Amount, Case, Pos};
use self::steps::{State, assigned, own_name};
use self::value::{Fill, Kinds, Read, Val, ago, all, not, now, plain};
use crate::pine::names;
use crate::pine::steps::each_expr;
use crate::pine::value::{call, name, num};
use crate::report::{Marks, Report};
use crate::{Import, Mark, Options};

/// The most times a script is read to learn its positions.
const WALKS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Library {
    Backtrader,
    Backtesting,
    Vectorbt,
    Pandas,
}

/// Which part of the script is being read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The script itself, outside the strategy.
    Module,
    /// What the strategy does before the first candle.
    Start,
    /// What it does on every candle.
    Rules,
}

/// What one reading of a script tells the next.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Learnt {
    /// What the rules keep on `self` that is a date.
    dates: Vec<String>,
    /// They change the stop or the target of an open trade.
    levels: [bool; 2],
    /// They add to an open position.
    adds: bool,
    /// They send a stop or a target for an open position.
    protects: bool,
    /// Some order takes less than all the money, or borrows some.
    parts: bool,
}

/// Converts a Python strategy, from a script or a Jupyter notebook.
///
/// The answer always has a report. It has a strategy when the script defines
/// one, and that strategy always passes [`StrategyFile::check`]. A script
/// that places its own orders has none, but [`Report::runs_as_is`].
#[must_use]
pub fn convert(source: &str, options: &Options) -> Import {
    let import = converted(source, options);
    let runs_as_is = import.strategy.is_none()
        && trades_through_openalgo(source)
        && ruff_python_parser::parse_module(source).is_ok();
    if !runs_as_is {
        return import;
    }
    // What the reader made of its lines says nothing of such a script.
    let report = Marks::new(source).report(Vec::new(), false);
    Import {
        report: Report {
            runs_as_is,
            ..report
        },
        ..import
    }
}

fn converted(source: &str, options: &Options) -> Import {
    let nothing = |marks: Marks, note: String| Import {
        strategy: None,
        report: marks.report(vec![note], false),
        start_money: None,
    };
    let notebook = notebook::script(source);
    let source = notebook.as_deref().unwrap_or(source);
    if notebook.is_some() && source.trim().is_empty() {
        return nothing(
            Marks::new(source),
            "This notebook has no code in it.".to_owned(),
        );
    }
    let parsed = match ruff_python_parser::parse_module(source) {
        Ok(parsed) => parsed,
        Err(problem) => {
            let at = usize::from(problem.location.start());
            let line = source[..at.min(source.len())].matches('\n').count() + 1;
            return nothing(
                Marks::new(source),
                format!(
                    "This is not a Python script that can be read: line {line}: {}.",
                    problem.error
                ),
            );
        }
    };
    let script = parsed.syntax();
    let mut reach = vec![Pos::Flat];
    let mut lost = HashMap::new();
    let mut learnt = Learnt::default();
    for _ in 0..WALKS {
        let mut reader = Reader::new(source, options, reach.clone(), lost.clone());
        reader.learnt = learnt.clone();
        reader.found = learnt.clone();
        if let Err(note) = reader.whole(&script.body) {
            return nothing(reader.marks, note);
        }
        if reader.reached != reach || reader.lost != lost || reader.found != learnt {
            // What was lost for want of what is learnt now is read again.
            if reader.found == learnt {
                lost = reader.lost;
            }
            learnt = reader.found;
            reach = reader.reached;
            continue;
        }
        reader.finish();
        if let Err(problems) = reader.file.check() {
            let problem = problems
                .first()
                .map(ToString::to_string)
                .unwrap_or_default();
            return nothing(
                reader.marks,
                format!("This script could not be turned into a strategy: {problem}"),
            );
        }
        let report: Report = reader.marks.report(reader.notes, true);
        return Import {
            strategy: Some(reader.file),
            report,
            start_money: reader.start_money,
        };
    }
    nothing(
        Marks::new(source),
        "This script could not be turned into a strategy: its positions can't be told.".to_owned(),
    )
}

/// Whether `source` places its orders itself, through OpenAlgo's library.
/// It can be tested as it is.
fn trades_through_openalgo(source: &str) -> bool {
    let code = || source.lines().map(str::trim_start);
    let imports = |line: &str| {
        ["from openalgo ", "from openalgo.", "import openalgo"]
            .iter()
            .any(|start| line.starts_with(start))
    };
    let places = |line: &str| {
        !line.starts_with('#')
            && [
                ".placeorder(",
                ".placesmartorder(",
                ".basketorder(",
                ".splitorder(",
            ]
            .iter()
            .any(|call| line.contains(call))
    };
    code().any(imports) && code().any(places)
}

fn is_blank(line: &str) -> bool {
    let line = line.trim();
    line.is_empty() || line.starts_with('#')
}

/// Text that can be kept in the file: one line, not too long.
fn shown(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(300)
        .collect()
}

pub struct Reader<'a> {
    source: &'a str,
    /// Where each line starts.
    starts: Vec<usize>,
    library: Library,
    phase: Phase,
    globals: HashMap<String, Val<'a>>,
    classes: HashMap<&'a str, &'a StmtClassDef>,
    /// The strategy the script runs, and the parameters it runs it with.
    chosen: Option<String>,
    overrides: Vec<(String, Val<'a>)>,
    /// The nearest function of each name.
    methods: HashMap<&'a str, &'a StmtFunctionDef>,
    /// Every function of each name, nearest class first, with its class.
    chains: HashMap<&'a str, Vec<(usize, &'a StmtFunctionDef)>>,
    /// The class of the function being read, the innermost last.
    ranks: Vec<usize>,
    /// The library's own strategies the class is made from, nearest first.
    made_from: Vec<String>,
    /// Columns the script adds to its prices.
    columns: HashMap<String, Val<'a>>,
    has_prices: bool,
    /// The signals a library's own strategy trades by, and where they are set.
    signals: Vec<(String, Val<'a>, TextRange)>,
    /// Signals given to Backtrader itself, still to be made.
    #[allow(clippy::type_complexity)]
    makers: Vec<(
        String,
        Val<'a>,
        Vec<Val<'a>>,
        Vec<(String, Val<'a>)>,
        TextRange,
    )>,
    /// What a script does with whole columns of prices.
    plans: Vec<tables::Plan<'a>>,
    /// The variable of a loop over the candles that holds the position.
    holds: Option<candles::Holds<'a>>,
    /// Names such a loop keeps from candle to candle.
    in_loop: HashSet<String>,
    /// Names of the script that are given a value more than once.
    given_twice: HashSet<&'a str>,
    /// The first candle with a value, for each average that fades.
    starts_at: Vec<Expr>,
    /// Entries and exits made to take turns, with what they were before.
    cleaned: Vec<([Expr; 2], [Expr; 2])>,
    /// OpenAlgo's `exrem`: what it gives, its signal and the other one.
    first_only: Vec<(Expr, Expr, Expr)>,
    /// Why the rules being written can't be.
    problem: Option<String>,
    /// How far behind a library's own trailing stop follows.
    trail: Option<(Expr, TextRange)>,
    atr: Option<Expr>,
    learnt: Learnt,
    found: Learnt,
    /// The names in the file of an open trade's stop and target.
    levels: [Option<String>; 2],
    /// The parts of the account it goes to, by side.
    shares: Vec<(flinttrade_strategy::file::Side, Expr)>,
    /// The statement being read.
    at: TextRange,
    file: StrategyFile,
    marks: Marks,
    notes: Vec<String>,
    kinds: Kinds,
    /// The settings that are numbers.
    settings: HashMap<String, f64>,
    params: HashMap<String, Val<'a>>,
    /// The line each parameter is on, and its setting.
    placed: Vec<(TextSize, String)>,
    /// The name in the file of each value the rules keep on `self`.
    remembered: HashMap<String, String>,
    /// Names the rules give a value for one candle.
    locals: Vec<String>,
    state: State<'a>,
    out: Vec<Step>,
    /// Every position known before this walk, and every one it found.
    reach: Vec<Pos>,
    reached: Vec<Pos>,
    /// Kept values that could not be read, and why.
    lost: HashMap<String, String>,
    /// Everything that must have a value before the first `next`.
    warm: Vec<Expr>,
    ema_start: Option<EmaStart>,
    hint: Option<String>,
    sizer: Amount,
    sizer_problem: Option<String>,
    is_exclusive: bool,
    start_money: Option<Decimal>,
    /// About the statement being read.
    reasons: Vec<String>,
    is_changed: bool,
    is_kept: bool,
    depth: usize,
    work: usize,
    steps: usize,
}

impl<'a> Reader<'a> {
    fn new(
        source: &'a str,
        options: &Options,
        reach: Vec<Pos>,
        lost: HashMap<String, String>,
    ) -> Self {
        let mut starts = vec![0];
        starts.extend(source.match_indices('\n').map(|(at, _)| at + 1));
        let mut marks = Marks::new(source);
        marks.set(1, starts.len(), 0, Mark::LeftOut, &[], is_blank);
        Self {
            source,
            starts,
            library: Library::Backtrader,
            phase: Phase::Module,
            globals: HashMap::new(),
            classes: HashMap::new(),
            chosen: None,
            overrides: Vec::new(),
            methods: HashMap::new(),
            chains: HashMap::new(),
            ranks: Vec::new(),
            made_from: Vec::new(),
            columns: HashMap::new(),
            has_prices: false,
            signals: Vec::new(),
            makers: Vec::new(),
            plans: Vec::new(),
            holds: None,
            in_loop: HashSet::new(),
            given_twice: HashSet::new(),
            starts_at: Vec::new(),
            cleaned: Vec::new(),
            first_only: Vec::new(),
            problem: None,
            trail: None,
            atr: None,
            learnt: Learnt::default(),
            found: Learnt::default(),
            levels: [None, None],
            shares: Vec::new(),
            at: TextRange::default(),
            file: StrategyFile::new("Strategy", options.candle),
            marks,
            notes: Vec::new(),
            kinds: Kinds::new(),
            settings: HashMap::new(),
            params: HashMap::new(),
            placed: Vec::new(),
            remembered: HashMap::new(),
            locals: Vec::new(),
            state: State {
                frames: vec![HashMap::new()],
                me: HashMap::new(),
                cases: Vec::new(),
                has_sent: false,
                returned: None,
            },
            out: Vec::new(),
            reached: reach.clone(),
            reach,
            lost,
            warm: Vec::new(),
            ema_start: None,
            hint: None,
            sizer: Amount::Units(num(1.0)),
            sizer_problem: None,
            is_exclusive: false,
            start_money: Some(Decimal::from(10_000)),
            reasons: Vec::new(),
            is_changed: false,
            is_kept: false,
            depth: 0,
            work: 0,
            steps: 0,
        }
    }

    /// The name in the file of an open trade's stop (`sl`) or target (`tp`),
    /// and a note to keep it when there is none yet.
    pub fn level(&mut self, own: &str) -> Option<String> {
        let at = usize::from(own == "tp");
        self.found.levels[at] = true;
        if !self.learnt.levels[at] {
            return None;
        }
        if self.levels[at].is_none() {
            let fresh = self.fresh(if at == 0 {
                "stop_price"
            } else {
                "target_price"
            });
            self.kinds.insert(fresh.clone(), Kind::Number);
            self.file.remembered.push(Remembered {
                name: fresh.clone(),
                comment: None,
                start: Expr::Missing,
            });
            self.levels[at] = Some(fresh);
        }
        self.levels[at].clone()
    }

    pub fn is_backtrader(&self) -> bool {
        self.library == Library::Backtrader
    }

    /// The line a place is on, counted from 1.
    fn line_at(&self, at: TextSize) -> usize {
        let at = usize::from(at);
        self.starts.partition_point(|start| *start <= at)
    }

    /// How far in the line of a place is written.
    fn depth_at(&self, at: TextSize) -> u32 {
        let line = &self.source[self.starts[self.line_at(at) - 1]..];
        let indent = line.chars().take_while(|c| *c == ' ' || *c == '\t').count();
        u32::try_from(indent + 1).unwrap_or(u32::MAX)
    }

    fn fresh(&self, base: &str) -> String {
        let is_free =
            |own: &str| !self.kinds.contains_key(own) && !flinttrade_strategy::words::is_taken(own);
        if is_free(base) {
            return base.to_owned();
        }
        let base = base.trim_end_matches('_');
        let more = (2..).map(|count| format!("{base}_{count}"));
        std::iter::once(format!("{base}_value"))
            .chain(more)
            .find(|own| is_free(own))
            .unwrap_or_default()
    }

    /// A calculation of this value, or the one there is.
    pub fn calculation(&mut self, base: &str, value: Expr) -> Expr {
        if matches!(value, Expr::Name(_)) || plain(&value).is_some() {
            return value;
        }
        if let Some(known) = self.file.calculations.iter().find(|own| own.value == value) {
            return name(&known.name);
        }
        let own = self.fresh(&names::plain(base.trim_start_matches('_')));
        self.kinds.insert(own.clone(), self.kind(&value));
        self.file.calculations.push(Calculation {
            name: own.clone(),
            comment: None,
            larger: None,
            value,
        });
        Expr::Name(own)
    }

    /// A value with the calculations it reads put in their place.
    pub fn written_out(&self, expr: &Expr) -> Expr {
        let written = crate::pine::value::rewrite(expr, &mut |part| {
            let known = match part {
                Expr::Name(own) => self
                    .file
                    .calculations
                    .iter()
                    .find(|known| known.name == *own),
                _ => None,
            };
            Ok(known.map(|known| self.written_out(&known.value)))
        });
        written.unwrap_or_else(|_| expr.clone())
    }

    /// Notes a value the library waits for before it starts the rules.
    pub fn needed(&mut self, expr: Expr) {
        if self.phase == Phase::Start && !self.warm.contains(&expr) {
            self.warm.push(expr);
        }
    }

    /// Reads the whole script.
    fn whole(&mut self, script: &'a [Stmt]) -> Result<(), String> {
        self.globals
            .insert("__name__".to_owned(), Val::Text("__main__".to_owned()));
        for statement in script {
            match statement {
                Stmt::FunctionDef(own) => {
                    let function = Val::Function(own, false);
                    self.globals.insert(own.name.as_str().to_owned(), function);
                }
                Stmt::ClassDef(own) => {
                    self.classes.insert(own.name.as_str(), own);
                    let class = Val::Path(format!("class:{}", own.name));
                    self.globals.insert(own.name.as_str().to_owned(), class);
                }
                _ => {}
            }
        }
        // The names of the libraries, wherever they are asked for.
        for statement in script {
            self.import(statement);
        }
        let mut inner = Imports(Vec::new());
        inner.visit_body(script);
        for statement in inner.0 {
            self.import(statement);
        }
        let strategies: Vec<(&'a str, Library)> = script
            .iter()
            .filter_map(|statement| match statement {
                Stmt::ClassDef(own) => self
                    .strategy(own, 0)
                    .map(|library| (own.name.as_str(), library)),
                _ => None,
            })
            .collect();
        let is_by_signals = strategies.is_empty() && self.source.contains(".add_signal(");
        let nothing = ("", Library::Backtrader);
        let Some(last) = strategies.last().or(is_by_signals.then_some(&nothing)) else {
            return self.by_columns(script);
        };
        self.library = last.1;
        let main: Vec<&'a Stmt> = script
            .iter()
            .filter(|own| !matches!(own, Stmt::FunctionDef(_) | Stmt::ClassDef(_)))
            .collect();
        self.run(&main);
        self.out.clear();
        let chosen = strategies
            .iter()
            .find(|(own, _)| self.chosen.as_deref() == Some(own))
            .unwrap_or(last);
        self.library = chosen.1;
        self.file.prices.holding = Holding::Overnight;
        let family = match self.classes.get(chosen.0).copied() {
            Some(class) => {
                chosen.0.clone_into(&mut self.file.name);
                self.family(class)
            }
            None => Vec::new(),
        };
        self.strategy_class(&family);
        if strategies.len() > 1 {
            let own = chosen.0;
            self.notes.push(format!("The script has {} strategies, and this is {own}. Import it again without the others to read another one.", strategies.len()));
        }
        Ok(())
    }

    /// Reads a script that works on whole columns of prices.
    fn by_columns(&mut self, script: &'a [Stmt]) -> Result<(), String> {
        let uses = |library: &str| {
            self.globals.values().any(
                |val| matches!(val, Val::Path(path) if path.split('.').next() == Some(library)),
            )
        };
        self.library = if uses("vectorbt") {
            Library::Vectorbt
        } else if uses("pandas") {
            Library::Pandas
        } else {
            return Err("There is no strategy in this script that can be read. FlintTrade reads Backtrader, backtesting.py, vectorbt and pandas scripts.".to_owned());
        };
        self.file.prices.holding = Holding::Overnight;
        let mut seen = HashSet::new();
        for statement in script {
            assigned(statement, &mut |target, _| {
                if let py::Expr::Name(own) = target
                    && !seen.insert(own.id.as_str())
                {
                    self.given_twice.insert(own.id.as_str());
                }
            });
        }
        let main: Vec<&'a Stmt> = script
            .iter()
            .filter(|own| !matches!(own, Stmt::FunctionDef(_) | Stmt::ClassDef(_)))
            .collect();
        self.run(&main);
        if self.plans.is_empty() && self.library == Library::Vectorbt {
            self.uncalled(script);
        }
        self.column_rules()
    }

    /// Runs the function that holds the test, when the script leaves that to
    /// another program.
    fn uncalled(&mut self, script: &'a [Stmt]) {
        const TEST: &str = ".from_signals(";
        let holders: Vec<(Option<&'a StmtClassDef>, &'a StmtFunctionDef)> = script
            .iter()
            .flat_map(|statement| match statement {
                Stmt::FunctionDef(own) => vec![(None, own)],
                Stmt::ClassDef(class) => functions(&class.body)
                    .map(|own| (Some(class), own))
                    .collect(),
                _ => Vec::new(),
            })
            .collect();
        let source = self.source;
        let text = |own: &StmtFunctionDef| &source[own.range()];
        let Some(mut found) = holders.iter().rev().find(|own| text(own.1).contains(TEST)) else {
            return;
        };
        // One that is handed its signals is called by the one that finds them.
        for _ in 0..holders.len() {
            let is_ready =
                missing(found.1, found.0.is_some()).all(|own| self.handed(own).is_some());
            let call = format!("{}(", found.1.name);
            let caller = holders
                .iter()
                .rev()
                .find(|own| own.1.range() != found.1.range() && text(own.1).contains(&call));
            match caller {
                Some(caller) if !is_ready => found = caller,
                _ => break,
            }
        }
        let (class, function) = *found;
        if let Some(class) = class {
            self.methods = functions(&class.body)
                .map(|own| (own.name.as_str(), own))
                .collect();
            if let Some(start) = self.methods.get("__init__").copied()
                && start.range() != function.range()
            {
                self.hand_over(start, true);
            }
        }
        self.hand_over(function, class.is_some());
        if !self.plans.is_empty() {
            self.notes.push(format!(
                "The script leaves it to another program to call {}. It was read as if that gave it the prices.",
                function.name
            ));
        }
    }

    /// Calls a function with FlintTrade's prices.
    fn hand_over(&mut self, function: &'a StmtFunctionDef, is_method: bool) {
        let named = missing(function, is_method)
            .map(|own| {
                let name = own.name.as_str().to_owned();
                let val = self.handed(own).unwrap_or_else(|| {
                    Val::Unknown(format!("the script never says what {name} is"))
                });
                (name, val)
            })
            .collect();
        // What can't be read in it is marked where it stands.
        let _ = self.run_function(function, is_method, Vec::new(), named);
    }

    /// The prices that a parameter stands for, by its name and its kind.
    fn handed(&self, own: &py::Parameter) -> Option<Val<'a>> {
        const TABLES: &[&str] = &[
            "df",
            "data",
            "ohlc",
            "ohlcv",
            "bars",
            "candles",
            "history",
            "hist",
            "dataframe",
        ];
        let given = own.name.as_str();
        let word = given.to_ascii_lowercase();
        let kind = own
            .annotation
            .as_ref()
            .map_or("", |own| &self.source[own.range()]);
        let is_table = kind.ends_with("DataFrame")
            || word.split('_').any(|part| TABLES.contains(&part))
            || [
                format!("{given}["),
                format!("{given}.close"),
                format!("{given}.Close"),
            ]
            .iter()
            .any(|use_| self.source.contains(use_.as_str()))
                && word.starts_with("price");
        let line = word
            .split('_')
            .find_map(|part| eval::field(part.strip_suffix('s').unwrap_or(part)));
        if let Some(line) = line {
            return Some(Val::Line(line));
        }
        if is_table {
            return Some(Val::Data);
        }
        word.starts_with("price").then(|| Val::Line(name("close")))
    }

    /// Names a library's words the way the script does.
    fn import(&mut self, statement: &'a Stmt) {
        match statement {
            Stmt::Import(own) => {
                for alias in &own.names {
                    let path = alias.name.as_str();
                    let (own, path) = match &alias.asname {
                        Some(own) => (own.as_str(), path),
                        None => {
                            let first = path.split('.').next().unwrap_or(path);
                            (first, first)
                        }
                    };
                    let path = path.replace("vectorbtpro", "vectorbt");
                    self.globals.insert(own.to_owned(), Val::Path(path));
                }
            }
            Stmt::ImportFrom(own) => {
                let from = own.module.as_ref().map_or("", |module| module.as_str());
                for alias in &own.names {
                    let own = alias.asname.as_ref().unwrap_or(&alias.name).as_str();
                    let path = format!("{from}.{}", alias.name);
                    self.globals.insert(own.to_owned(), Val::Path(path));
                }
            }
            _ => {}
        }
    }

    /// The library whose strategy a class is made from.
    fn strategy(&self, class: &'a StmtClassDef, depth: usize) -> Option<Library> {
        self.bases(class).into_iter().find_map(|base| {
            if let Some(own) = base.strip_prefix("class:") {
                let class = self.classes.get(own).filter(|_| depth < 10)?;
                return self.strategy(class, depth + 1);
            }
            match base.as_str() {
                "backtrader.Strategy"
                | "backtrader.strategy.Strategy"
                | "backtrader.SignalStrategy" => Some(Library::Backtrader),
                "backtesting.Strategy"
                | "backtesting.backtesting.Strategy"
                | "backtesting.lib.SignalStrategy"
                | "backtesting.lib.TrailingStrategy" => Some(Library::Backtesting),
                _ => None,
            }
        })
    }

    fn bases(&self, class: &'a StmtClassDef) -> Vec<String> {
        fn path(reader: &Reader<'_>, expr: &py::Expr) -> Option<String> {
            match expr {
                py::Expr::Name(own) => match reader.globals.get(own.id.as_str())? {
                    Val::Path(path) => Some(path.clone()),
                    _ => None,
                },
                py::Expr::Attribute(own) => {
                    Some(format!("{}.{}", path(reader, &own.value)?, own.attr))
                }
                _ => None,
            }
        }
        let given = class.arguments.iter().flat_map(|given| &given.args);
        given.filter_map(|base| path(self, base)).collect()
    }

    /// The class and those it is made from, nearest first.
    fn family(&self, class: &'a StmtClassDef) -> Vec<&'a StmtClassDef> {
        let mut family = vec![class];
        let mut at = 0;
        while let Some(class) = family.get(at).copied() {
            for base in self.bases(class) {
                if let Some(base) = base
                    .strip_prefix("class:")
                    .and_then(|own| self.classes.get(own))
                    && !family.iter().any(|known| known.name == base.name)
                {
                    family.push(base);
                }
            }
            at += 1;
        }
        family
    }

    /// Notes the functions of a class and those it is made from.
    fn functions(&mut self, family: &[&'a StmtClassDef]) {
        for (rank, class) in family.iter().enumerate() {
            let line = self.line_at(class.name.start());
            let depth = self.depth_at(class.start());
            self.marks
                .set(line, line, depth, Mark::Converted, &[], is_blank);
            for statement in &class.body {
                if let Stmt::FunctionDef(own) = statement {
                    let known = own.name.as_str();
                    self.methods.entry(known).or_insert(own);
                    self.chains.entry(known).or_default().push((rank, own));
                }
            }
            for base in self.bases(class) {
                if !base.starts_with("class:") && !self.made_from.contains(&base) {
                    self.made_from.push(base);
                }
            }
        }
    }

    fn strategy_class(&mut self, family: &[&'a StmtClassDef]) {
        self.functions(family);
        // The nearest class has the last word.
        for class in family.iter().rev() {
            for statement in &class.body {
                self.class_statement(statement);
            }
        }
        self.phase = Phase::Start;
        self.state.frames = vec![HashMap::new()];
        for own in ["__init__", "init", "start"] {
            if let Some(function) = self.methods.get(own).copied() {
                self.follow(function);
            }
        }
        for (kind, maker, args, named, at) in std::mem::take(&mut self.makers) {
            let made = self.call(maker, args, named).unwrap_or_else(Val::Unknown);
            self.add_signal(&kind, made, at);
        }
        self.out.clear();
        self.keepers();
        self.fills();
        for (own, reason) in &self.lost {
            self.state
                .me
                .insert(own.clone(), Val::Unknown(reason.clone()));
        }
        self.phase = Phase::Rules;
        self.state.cases = self
            .reach
            .iter()
            .map(|pos| Case {
                start: pos.clone(),
                after: Some(pos.clone()),
            })
            .collect();
        self.unread_calls();
        if let Some(function) = self.methods.get("notify_order").copied()
            && self.sends(&function.body.iter().collect::<Vec<_>>())
        {
            self.on_fill(function);
        }
        if self.is_backtrader() {
            self.backtrader_signals();
        }
        match self.methods.get("next").copied() {
            Some(function) => {
                if let Some(problem) = self.sizer_problem.clone() {
                    self.refuse(function.name.range(), &problem);
                }
                self.follow(function);
            }
            None if self.signals.is_empty() && self.trail.is_none() => self
                .notes
                .push("The strategy has no next, so it never orders.".to_owned()),
            None => self.library_next(),
        }
        for own in self.learnt.dates.clone() {
            if self.state.me.get(&own) != Some(&Val::Date) {
                let reason = "it keeps a date, but not on every new day";
                self.lost.insert(own, reason.to_owned());
            }
        }
        self.file.rules = std::mem::take(&mut self.out);
    }

    /// Refuses what the library would call itself and nothing here reads.
    fn unread_calls(&mut self) {
        const CALLED: &[&str] = &[
            "prenext",
            "nextstart",
            "next_open",
            "nextstart_open",
            "prenext_open",
            "notify_trade",
            "notify_data",
            "notify_timer",
            "notify_store",
            "notify_cashvalue",
            "notify_fund",
        ];
        if !self.is_backtrader() {
            return;
        }
        for own in CALLED {
            let Some(function) = self.methods.get(own).copied() else {
                continue;
            };
            let body: Vec<&'a Stmt> = function.body.iter().collect();
            let is_next = matches!(*own, "prenext" | "nextstart")
                && body
                    .iter()
                    .all(|own| self.source[own.range()].trim() == "self.next()" || is_text(own));
            if !is_next && self.sends(&body) {
                let reason = format!("it orders from {own}, which isn't read yet");
                self.refuse(function.name.range(), &reason);
            }
        }
    }

    /// Orders sent as soon as another has filled.
    fn on_fill(&mut self, function: &'a StmtFunctionDef) {
        let at = function.name.range();
        // Nothing else it is told about an order may send another.
        let mut others = vec![
            Fill::Exit(flinttrade_strategy::file::Side::Buy),
            Fill::Exit(flinttrade_strategy::file::Side::Sell),
        ];
        let status = value::STATUSES.iter().filter(|own| **own != "Completed");
        others.extend(status.map(|own| Fill::Other(own)));
        for fill in others {
            let steps = self.quiet(|reader| {
                reader.state.cases = match fill {
                    Fill::Exit(_) => vec![Case {
                        start: Pos::Flat,
                        after: Some(Pos::Flat),
                    }],
                    _ => reader.state.cases.clone(),
                };
                let order = vec![Val::Filled(fill)];
                if let Err(reason) = reader.run_function(function, true, order, Vec::new()) {
                    reader.refuse(at, &reason);
                }
            });
            if steps::orders(&steps) {
                let what = match fill {
                    Fill::Exit(_) => "an order that closes the position has filled".to_owned(),
                    Fill::Other(status) => format!("an order is {}", status.to_lowercase()),
                    Fill::Entry => String::new(),
                };
                self.refuse(
                    at,
                    &format!("it sends an order when {what}, which isn't read yet"),
                );
                return;
            }
        }
        if self.learnt.adds {
            self.refuse(
                at,
                "it sends an order after every fill, and the position can grow by several",
            );
            return;
        }
        let before = self.state.me.clone();
        let when = all([
            not(value::is_flat()),
            crate::pine::value::equal(name("candles_in_trade"), num(0.0)),
        ]);
        let comment = Some("An entry has filled.".to_owned());
        self.fork(
            when,
            comment,
            &mut |reader| {
                let order = vec![Val::Filled(Fill::Entry)];
                if let Err(reason) = reader.run_function(function, true, order, Vec::new()) {
                    reader.refuse(at, &reason);
                }
            },
            &mut |_| {},
        );
        // What lasts is known without it.
        let kept = self.remembered.clone();
        for (own, val) in before {
            if !kept.contains_key(&own) {
                self.state.me.insert(own, val);
            }
        }
        let known = |own: &String| kept.contains_key(own);
        self.state.me.retain(|own, val| {
            known(own) || !matches!(val, Val::Unknown(reason) if reason == steps::GONE)
        });
        let line = self.line_at(at.start());
        let depth = self.depth_at(function.start());
        self.marks
            .set(line, line, depth, Mark::Converted, &[], is_blank);
    }

    /// Reads something for what it would do, and forgets it.
    fn quiet(&mut self, work: impl FnOnce(&mut Self)) -> Vec<Step> {
        let marks = self.marks.clone();
        let state = self.state.clone();
        let names = (self.kinds.clone(), self.locals.clone());
        let known = (self.reached.clone(), self.lost.clone(), self.found.clone());
        let open_entries = self.file.exits.open_entries;
        let out = std::mem::take(&mut self.out);
        work(self);
        let steps = std::mem::replace(&mut self.out, out);
        self.marks = marks;
        self.state = state;
        (self.kinds, self.locals) = names;
        (self.reached, self.lost, self.found) = known;
        self.file.exits.open_entries = open_entries;
        steps
    }

    /// Reads a function the library itself calls.
    fn follow(&mut self, function: &'a StmtFunctionDef) {
        if let Err(reason) = self.run_function(function, true, Vec::new(), Vec::new()) {
            self.refuse(function.name.range(), &reason);
        }
        let line = self.line_at(function.name.start());
        let depth = self.depth_at(function.start());
        self.marks
            .set(line, line, depth, Mark::Converted, &[], is_blank);
    }

    /// A parameter, or a value every instance has.
    fn class_statement(&mut self, statement: &'a Stmt) {
        let (target, value) = match statement {
            Stmt::Assign(own) => match own.targets.as_slice() {
                [target] => (target, &*own.value),
                _ => return,
            },
            Stmt::AnnAssign(own) => match &own.value {
                Some(value) => (&*own.target, &**value),
                None => return,
            },
            _ => return,
        };
        if let (py::Expr::Tuple(names), py::Expr::Tuple(given)) = (target, value)
            && !self.is_backtrader()
            && names.elts.len() == given.elts.len()
        {
            for (own, value) in names.elts.iter().zip(&given.elts) {
                if let py::Expr::Name(own) = own {
                    self.parameter(own.id.as_str(), value, statement.start());
                }
            }
            return;
        }
        let py::Expr::Name(own) = target else {
            return;
        };
        let line = (
            self.line_at(statement.start()),
            self.line_at(statement.end()),
        );
        let depth = self.depth_at(statement.start());
        if self.is_backtrader() && own.id.as_str() == "params" {
            self.marks
                .set(line.0, line.1, depth, Mark::Converted, &[], is_blank);
            for (own, value, at) in pairs(value) {
                self.parameter(own, value, at);
            }
        } else if self.is_backtrader() {
            let val = self.eval_kept(value);
            self.state.me.insert(own.id.as_str().to_owned(), val);
            self.marks
                .set(line.0, line.1, depth, Mark::Converted, &[], is_blank);
        } else {
            self.parameter(own.id.as_str(), value, statement.start());
        }
    }

    fn parameter(&mut self, own: &str, value: &'a py::Expr, at: TextSize) {
        let mut val = self.eval_kept(value);
        let mut range = None;
        let given = self.overrides.iter().rev().find(|(name, _)| name == own);
        match given.map(|(_, val)| val.clone()) {
            // Values to try, not one to use.
            Some(Val::Tuple(parts)) => {
                let numbers: Option<Vec<f64>> = parts
                    .iter()
                    .map(|part| self.number(part).ok().and_then(|part| plain(&part)))
                    .collect();
                range = numbers.filter(|all| all.len() > 1);
            }
            Some(Val::Unknown(_)) | None => {}
            Some(given) => val = given,
        }
        // A default stays when it is read again for a class made from it.
        if let Some(known) = self.params.remove(own)
            && let Val::Expr(Expr::Name(known)) = known
        {
            self.file.settings.retain(|setting| setting.name != known);
            self.kinds.remove(&known);
            self.placed.retain(|(_, setting)| *setting != known);
        }
        #[allow(clippy::cast_possible_truncation)] // checked to be whole
        let kind = match &val {
            Val::Expr(Expr::Truth(value)) => Some(SettingKind::YesNo { value: *value }),
            Val::Expr(expr) => plain(expr).map(|number| {
                let is_whole = number.fract() == 0.0
                    && number.abs() < 1e15
                    && !matches!(value, py::Expr::NumberLiteral(own) if own.value.is_float());
                let step = range
                    .as_ref()
                    .map(|all| (all[0], all[all.len() - 1], all[1] - all[0]))
                    .filter(|(from, to, step)| *step > 0.0 && (*from..=*to).contains(&number));
                if is_whole
                    && step.is_none_or(|(a, b, c)| [a, b, c].iter().all(|n| n.fract() == 0.0))
                {
                    SettingKind::Whole {
                        value: number as i64,
                        min: step.map(|step| step.0 as i64),
                        max: step.map(|step| step.1 as i64),
                        step: step.map(|step| step.2 as i64),
                    }
                } else {
                    SettingKind::Number {
                        value: number,
                        min: step.map(|step| step.0),
                        max: step.map(|step| step.1),
                        step: step.map(|step| step.2),
                    }
                }
            }),
            _ => None,
        };
        let Some(kind) = kind else {
            self.params.insert(own.to_owned(), val);
            return;
        };
        let fresh = self.fresh(&names::plain(own.trim_start_matches('_')));
        self.kinds.insert(
            fresh.clone(),
            match kind {
                SettingKind::YesNo { .. } => Kind::Truth,
                _ => Kind::Number,
            },
        );
        if let Val::Expr(expr) = &val
            && let Some(number) = plain(expr)
        {
            self.settings.insert(fresh.clone(), number);
        }
        let comment = self
            .source
            .lines()
            .nth(self.line_at(at) - 1)
            .and_then(steps::end_comment)
            .map(shown)
            .filter(|comment| !comment.is_empty());
        self.file.settings.push(Setting {
            name: fresh.clone(),
            label: None,
            comment,
            kind,
        });
        self.placed.push((at, fresh.clone()));
        self.params.insert(own.to_owned(), Expr::Name(fresh).into());
    }

    /// The functions that run while the test does.
    fn running(&self) -> impl Iterator<Item = &'a StmtFunctionDef> {
        let own = self.methods.iter().filter(|(own, _)| {
            !matches!(**own, "__init__" | "init" | "start" | "stop") && !own.starts_with("notify")
        });
        let mut own: Vec<&'a StmtFunctionDef> = own.map(|(_, function)| *function).collect();
        own.sort_by_key(|function| function.start());
        own.into_iter()
    }

    /// Finds what the rules keep on `self` from candle to candle.
    fn keepers(&mut self) {
        // What it holds, and whether that is only ever an order.
        let mut kept: Vec<(&'a str, bool)> = Vec::new();
        let mut changed = Vec::new();
        for function in self.running() {
            for statement in &function.body {
                assigned(statement, &mut |target, is_whole| {
                    if let Some(own) = own_name(target) {
                        if is_whole {
                            if !kept.iter().any(|(known, _)| *known == own) {
                                kept.push((own, true));
                            }
                        } else {
                            changed.push(own);
                        }
                    }
                });
                values(statement, &mut |own, value| {
                    let is_sent = matches!(value, py::Expr::Call(call)
                        if own_name(&call.func).is_some_and(library::is_order));
                    if !is_sent
                        && !value.is_none_literal_expr()
                        && let Some(known) = kept.iter_mut().find(|(known, _)| *known == own)
                    {
                        known.1 = false;
                    }
                });
            }
        }
        for own in changed {
            let reason = "it is a list the rules change, which isn't read yet";
            self.state
                .me
                .insert(own.to_owned(), Val::Unknown(reason.to_owned()));
        }
        for (own, is_order) in kept {
            if is_order && self.order_kept(own) {
                continue;
            }
            if self.learnt.dates.iter().any(|known| known == own) {
                self.state.me.insert(own.to_owned(), Val::LastDate);
                continue;
            }
            self.remember(own);
        }
    }

    /// Keeps a value from candle to candle, from what it is before the first.
    pub fn remember(&mut self, own: &str) {
        let start = match self.state.me.get(own) {
            None | Some(Val::None) => Ok(Expr::Missing),
            Some(Val::Expr(expr)) if matches!(expr, Expr::Truth(_)) || plain(expr).is_some() => {
                Ok(expr.clone())
            }
            Some(Val::Expr(Expr::Name(setting))) if self.settings.contains_key(setting) => {
                Ok(name(setting))
            }
            Some(Val::Unknown(reason)) => Err(reason.clone()),
            Some(_) => Err(
                "it starts as something that can't be kept from candle to candle here".to_owned(),
            ),
        };
        let start = match start {
            Ok(start) => start,
            Err(reason) => {
                self.state.me.insert(own.to_owned(), Val::Unknown(reason));
                return;
            }
        };
        let fresh = self.fresh(&names::plain(own.trim_start_matches('_')));
        self.kinds.insert(fresh.clone(), self.kind(&start));
        self.file.remembered.push(Remembered {
            name: fresh.clone(),
            comment: None,
            start,
        });
        self.remembered.insert(own.to_owned(), fresh.clone());
        self.state
            .me
            .insert(own.to_owned(), Expr::Name(fresh).into());
    }

    /// `self.order`: an order at the market has always filled by the next
    /// candle, so it is empty again if the script empties it then.
    fn order_kept(&mut self, own: &str) -> bool {
        let mut sends = false;
        for function in self.running() {
            for statement in &function.body {
                values(statement, &mut |known, value| {
                    sends |= known == own && value.is_call_expr();
                });
            }
        }
        if !sends {
            return false;
        }
        let mut empties = false;
        if let Some(function) = self.methods.get("notify_order") {
            for statement in &function.body {
                values(statement, &mut |known, value| {
                    empties |= known == own && value.is_none_literal_expr();
                });
            }
        }
        let val = if empties {
            Val::None
        } else {
            Val::Unknown("nothing empties it once its order has filled".to_owned())
        };
        self.state.me.insert(own.to_owned(), val);
        true
    }

    /// What `notify_order` and `notify_trade` keep about a fill.
    fn fills(&mut self) {
        for word in ["notify_order", "notify_trade"] {
            let Some(function) = self.methods.get(word).copied() else {
                continue;
            };
            let mut kept = Vec::new();
            for statement in &function.body {
                values(statement, &mut |own, value| kept.push((own, value)));
            }
            for (own, value) in kept {
                if value.is_none_literal_expr() {
                    continue;
                }
                let text = &self.source[value.range()];
                let val = if word == "notify_order" && text.ends_with(".executed.price") {
                    Val::Expr(name("entry_price"))
                } else if word == "notify_order" && matches!(text, "len(self)" | "len(self.data)") {
                    Val::Bar(name("candles_in_trade"))
                } else {
                    Val::Unknown(
                        "it is set when an order fills, in a way that isn't read yet".to_owned(),
                    )
                };
                let line = self.line_at(value.start());
                let depth = self.depth_at(value.start());
                if !matches!(val, Val::Unknown(_)) {
                    self.marks.set(
                        line,
                        line,
                        depth,
                        Mark::Converted,
                        &["here the rules ask the position itself".to_owned()],
                        is_blank,
                    );
                }
                if !self.remembered.contains_key(own) {
                    self.state.me.insert(own.to_owned(), val);
                }
            }
        }
    }

    /// `self.own`.
    pub fn of_me(&mut self, own: &str) -> Read<Val<'a>> {
        if let Some(val) = self.state.me.get(own) {
            // Only a position has a price and an age.
            if self.phase == Phase::Rules
                && matches!(val, Val::Bar(_))
                && self.state.cases.iter().any(|case| case.start == Pos::Flat)
            {
                return Err("it asks when the last order filled while there may be no position; ask about the position first".to_owned());
            }
            return Ok(val.clone());
        }
        if let Some(function) = self.methods.get(own) {
            return Ok(Val::Function(function, true));
        }
        Ok(match own {
            "p" | "params" if self.is_backtrader() => Val::Params,
            "data" | "data0" | "data_0" => Val::Data,
            "datas" => Val::Tuple(vec![Val::Data]),
            "datetime" | "data_datetime" => Val::Moment,
            "position" => Val::Position,
            "broker" => Val::Broker,
            "equity" if !self.is_backtrader() => name("equity").into(),
            "l" | "lines" => Val::Me,
            "trades" if !self.is_backtrader() => {
                if self.state.has_sent {
                    return Err("it looks at its trades after an order of the same candle; put that before the order".to_owned());
                }
                Val::Trades
            }
            "closed_trades" | "orders" if !self.is_backtrader() => Val::Unknown(
                "it goes through its trades or orders one by one; here ask about the position"
                    .to_owned(),
            ),
            _ => {
                if let Some(val) = self.params.get(own).filter(|_| !self.is_backtrader()) {
                    val.clone()
                } else if let Some(price) = own.strip_prefix("data_").and_then(eval::field) {
                    Val::Line(price)
                } else if own == "data1" {
                    Val::Unknown(
                        "it reads the prices of a second instrument or candle size".to_owned(),
                    )
                } else if library::is_order(own)
                    || matches!(
                        own,
                        "I" | "getposition"
                            | "signal_add"
                            | "addminperiod"
                            | "set_signal"
                            | "set_trailing_sl"
                            | "set_trailing_pct"
                            | "set_atr_periods"
                    )
                {
                    Val::Part(Box::new(Val::Me), own.to_owned())
                } else {
                    Val::Unknown(format!("self.{own} isn't read here"))
                }
            }
        })
    }

    /// Tidies the rules and says what concerns the whole.
    fn finish(&mut self) {
        // The names it drops may be all that an earlier one was for.
        loop {
            let before = self.file.rules.clone();
            self.drop_unread();
            if self.file.rules == before {
                break;
            }
        }
        self.guard();
        let mut used = HashSet::new();
        each_expr(&self.file.rules, &mut |expr| note_names(expr, &mut used));
        let mut kept = Vec::new();
        for calculation in std::mem::take(&mut self.file.calculations)
            .into_iter()
            .rev()
        {
            if used.contains(&calculation.name) {
                note_names(&calculation.value, &mut used);
                kept.push(calculation);
            }
        }
        kept.reverse();
        self.file.calculations = kept;
        self.file.remembered.retain(|own| used.contains(&own.name));
        for own in &self.file.remembered {
            note_names(&own.start, &mut used);
        }
        self.file.settings.retain(|own| used.contains(&own.name));
        for (at, setting) in std::mem::take(&mut self.placed) {
            let line = self.line_at(at);
            let depth = self.depth_at(at) + 1;
            let (mark, reasons) = if used.contains(&setting) {
                (Mark::Converted, Vec::new())
            } else {
                (Mark::LeftOut, vec!["no order depends on it".to_owned()])
            };
            self.marks.set(line, line, depth, mark, &reasons, is_blank);
        }
        let mut notes = vec!["Pick the instrument and the candles when you test or start it: the script loads its own prices, and FlintTrade uses its own.".to_owned()];
        if let Some(money) = self.start_money {
            let does = match self.library {
                Library::Vectorbt => "vectorbt buys fewer units when its money runs out",
                Library::Backtesting => {
                    "backtesting.py refuses an order that costs more than its money"
                }
                _ => "Backtrader refuses an order that costs more than its money",
            };
            notes.push(format!(
                "Its test starts with {money}. {does}; here your own limits decide."
            ));
        }
        notes.append(&mut self.notes);
        self.notes = notes;
    }

    /// Drops names that nothing reads.
    fn drop_unread(&mut self) {
        let mut read = HashSet::new();
        each_read(&self.file.rules, &mut read);
        let mut known: HashSet<&String> = self.locals.iter().collect();
        known.extend(self.remembered.values());
        known.extend(self.levels.iter().flatten());
        let is_unread = |own: &String| known.contains(own) && !read.contains(own);
        drop_sets(&mut self.file.rules, &is_unread);
        self.file.rules = steps::prune(std::mem::take(&mut self.file.rules));
    }

    /// Both libraries start the rules once every indicator has a value.
    fn guard(&mut self) {
        let starts_early = self
            .methods
            .get("prenext")
            .is_some_and(|function| self.source[function.range()].contains("self.next()"));
        let more = usize::from(!self.is_backtrader());
        let widest = self.warm.iter().max_by_key(|expr| self.need(expr)).cloned();
        let Some(widest) = widest.filter(|_| !starts_early) else {
            return;
        };
        let wanted = self.need(&widest) + more;
        if wanted <= 1 || !self.is_early(&self.file.rules, 1, wanted) {
            return;
        }
        let known = self
            .file
            .calculations
            .iter()
            .find(|own| own.value == widest);
        let widest = known.map_or(widest.clone(), |own| name(&own.name));
        #[allow(clippy::cast_precision_loss)] // 0 or 1
        let ask = not(call("is_missing", [ago(widest, num(more as f64))]));
        let rules = std::mem::take(&mut self.file.rules);
        self.file.rules = match rules.as_slice() {
            // One question already: ask both at once.
            [only] => match &only.action {
                Action::If {
                    when,
                    then,
                    otherwise_if,
                    otherwise,
                } if otherwise_if.is_empty() && otherwise.is_empty() => vec![Step {
                    comment: only.comment.clone(),
                    action: Action::If {
                        when: all([ask, when.clone()]),
                        then: then.clone(),
                        otherwise_if: Vec::new(),
                        otherwise: Vec::new(),
                    },
                }],
                _ => vec![self.guarded(ask, rules)],
            },
            _ => vec![self.guarded(ask, rules)],
        };
    }

    fn guarded(&self, when: Expr, then: Vec<Step>) -> Step {
        let comment = if self.in_loop.is_empty() {
            format!(
                "{} starts once every indicator has a value.",
                self.library_name()
            )
        } else {
            "The script's loop starts with this candle.".to_owned()
        };
        Step {
            comment: Some(comment),
            action: Action::If {
                when,
                then,
                otherwise_if: Vec::new(),
                otherwise: Vec::new(),
            },
        }
    }

    /// Whether anything that lasts can happen before `wanted` candles.
    fn is_early(&self, steps: &[Step], sure: usize, wanted: usize) -> bool {
        steps.iter().any(|step| match &step.action {
            Action::Enter(_) => sure < wanted,
            Action::Set { name, .. } => sure < wanted && !self.locals.contains(name),
            Action::If {
                when,
                then,
                otherwise_if,
                otherwise,
            } => {
                self.is_early(then, sure.max(self.sure(when)), wanted)
                    || otherwise_if.iter().any(|branch| {
                        self.is_early(&branch.then, sure.max(self.sure(&branch.when)), wanted)
                    })
                    || self.is_early(otherwise, sure, wanted)
            }
            _ => false,
        })
    }

    /// How many candles there must have been for a yes.
    fn sure(&self, when: &Expr) -> usize {
        match when {
            Expr::Compare { left, right, .. } => self.need(left).max(self.need(right)),
            Expr::All(parts) => parts.iter().map(|part| self.sure(part)).max().unwrap_or(1),
            Expr::Any(parts) => parts.iter().map(|part| self.sure(part)).min().unwrap_or(1),
            Expr::Not(inner) => match &**inner {
                Expr::Call { name, inputs } if name == "is_missing" => self.need(&inputs[0]),
                _ => 1,
            },
            Expr::Call { name, inputs } if name.starts_with("crosses") => {
                inputs
                    .iter()
                    .map(|input| self.need(input))
                    .max()
                    .unwrap_or(1)
                    + 1
            }
            Expr::Name(own) => {
                let known = self
                    .file
                    .calculations
                    .iter()
                    .find(|known| known.name == *own);
                let local = self
                    .locals
                    .contains(own)
                    .then(|| set_to(&self.file.rules, own))
                    .flatten();
                known
                    .map(|known| &known.value)
                    .or(local)
                    .map_or(1, |value| self.sure(value))
            }
            _ => 1,
        }
    }

    /// How many candles a value needs before it has one.
    fn need(&self, expr: &Expr) -> usize {
        let fixed = |expr: Option<&Expr>, default: usize| -> usize {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // a small count
            expr.and_then(|expr| now(expr, &self.settings))
                .map_or(default, |number| number.clamp(0.0, 1e6) as usize)
        };
        let most = |parts: &[&Expr]| parts.iter().map(|part| self.need(part)).max().unwrap_or(1);
        match expr {
            Expr::Name(own) => {
                let known = self
                    .file
                    .calculations
                    .iter()
                    .find(|known| known.name == *own);
                let local = self
                    .locals
                    .contains(own)
                    .then(|| set_to(&self.file.rules, own))
                    .flatten();
                known
                    .map(|known| &known.value)
                    .or(local)
                    .map_or(1, |value| self.need(value))
            }
            Expr::Past { of, back } => self.need(of) + fixed(Some(back), 0),
            Expr::Not(inner) | Expr::Minus(inner) => self.need(inner),
            Expr::Math { left, right, .. } | Expr::Compare { left, right, .. } => {
                most(&[left, right])
            }
            Expr::All(parts) | Expr::Any(parts) => most(&parts.iter().collect::<Vec<_>>()),
            Expr::Choose {
                then, otherwise, ..
            } => self.need(then).min(self.need(otherwise)),
            Expr::Call { name, inputs } => {
                let first = inputs.first().map_or(1, |input| self.need(input));
                let period = |index: usize, default| fixed(inputs.get(index), default);
                match name.as_str() {
                    "ema" if self.file.test.ema_start == EmaStart::FirstValue => first,
                    "sma"
                    | "ema"
                    | "rma"
                    | "wma"
                    | "highest"
                    | "lowest"
                    | "total"
                    | "mean_deviation"
                    | "percentile"
                    | "alma"
                    | "candles_since_highest"
                    | "candles_since_lowest"
                    | "bollinger_upper"
                    | "bollinger_middle"
                    | "bollinger_lower" => (first + period(1, 20)).saturating_sub(1),
                    "rsi" | "percent_rank" => first + period(1, 14),
                    "change" => first + period(1, 1),
                    "macd" => (first + period(2, 26)).saturating_sub(1),
                    "macd_signal" | "macd_histogram" => {
                        (first + period(2, 26) + period(3, 9)).saturating_sub(2)
                    }
                    "atr" => period(0, 14),
                    "plus_di" | "minus_di" => period(0, 14) + 1,
                    "adx" => 2 * period(0, 14),
                    "or_else" => inputs
                        .iter()
                        .map(|input| self.need(input))
                        .min()
                        .unwrap_or(1),
                    _ => inputs
                        .iter()
                        .map(|input| self.need(input))
                        .max()
                        .unwrap_or(1),
                }
            }
            _ => 1,
        }
    }
}

fn is_text(statement: &Stmt) -> bool {
    matches!(statement, Stmt::Expr(own) if own.value.is_string_literal_expr())
}

/// The value a name is given in the rules.
fn set_to<'s>(steps: &'s [Step], own: &str) -> Option<&'s Expr> {
    steps.iter().find_map(|step| match &step.action {
        Action::Set { name, value } if name == own => Some(value),
        Action::If {
            then,
            otherwise_if,
            otherwise,
            ..
        } => set_to(then, own)
            .or_else(|| {
                otherwise_if
                    .iter()
                    .find_map(|branch| set_to(&branch.then, own))
            })
            .or_else(|| set_to(otherwise, own)),
        _ => None,
    })
}

/// Every name the steps read, but not one that only gives itself a value.
fn each_read(steps: &[Step], read: &mut HashSet<String>) {
    for step in steps {
        match &step.action {
            Action::Set { name, value } => {
                let mut own = HashSet::new();
                note_names(value, &mut own);
                own.remove(name);
                read.extend(own);
            }
            Action::If {
                when,
                then,
                otherwise_if,
                otherwise,
            } => {
                note_names(when, read);
                each_read(then, read);
                for branch in otherwise_if {
                    note_names(&branch.when, read);
                    each_read(&branch.then, read);
                }
                each_read(otherwise, read);
            }
            _ => each_expr(std::slice::from_ref(step), &mut |expr| {
                note_names(expr, read)
            }),
        }
    }
}

fn drop_sets(steps: &mut Vec<Step>, is_unread: &dyn Fn(&String) -> bool) {
    steps.retain(|step| !matches!(&step.action, Action::Set { name, .. } if is_unread(name)));
    for step in steps {
        if let Action::If {
            then,
            otherwise_if,
            otherwise,
            ..
        } = &mut step.action
        {
            drop_sets(then, is_unread);
            for branch in otherwise_if {
                drop_sets(&mut branch.then, is_unread);
            }
            drop_sets(otherwise, is_unread);
        }
    }
}

fn note_names(expr: &Expr, names: &mut HashSet<String>) {
    crate::pine::value::each(expr, &mut |part| {
        if let Expr::Name(own) = part {
            names.insert(own.clone());
        }
    });
}

/// The names and defaults of Backtrader's `params`.
fn pairs(value: &py::Expr) -> Vec<(&str, &py::Expr, TextSize)> {
    match value {
        py::Expr::Dict(dict) => dict
            .items
            .iter()
            .filter_map(|item| match &item.key {
                Some(py::Expr::StringLiteral(key)) => {
                    Some((key.value.to_str(), &item.value, key.start()))
                }
                _ => None,
            })
            .collect(),
        py::Expr::Call(call) => call
            .arguments
            .keywords
            .iter()
            .filter_map(|own| Some((own.arg.as_ref()?.as_str(), &own.value, own.start())))
            .collect(),
        py::Expr::Tuple(py::ExprTuple { elts, .. }) | py::Expr::List(py::ExprList { elts, .. }) => {
            elts.iter()
                .filter_map(|pair| {
                    let (py::Expr::Tuple(py::ExprTuple { elts: pair, .. })
                    | py::Expr::List(py::ExprList { elts: pair, .. })) = pair
                    else {
                        return None;
                    };
                    match pair.as_slice() {
                        [py::Expr::StringLiteral(key), value] => {
                            Some((key.value.to_str(), value, key.start()))
                        }
                        _ => None,
                    }
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

/// Every `self.x = value` in a statement.
fn values<'a>(statement: &'a Stmt, see: &mut dyn FnMut(&'a str, &'a py::Expr)) {
    struct Find<'a, 'b>(&'b mut dyn FnMut(&'a str, &'a py::Expr));
    impl<'a> Visitor<'a> for Find<'a, '_> {
        fn visit_stmt(&mut self, statement: &'a Stmt) {
            match statement {
                Stmt::Assign(own) => {
                    for target in &own.targets {
                        if let Some(name) = own_name(target) {
                            (self.0)(name, &own.value);
                        }
                    }
                }
                Stmt::AugAssign(own) => {
                    if let Some(name) = own_name(&own.target) {
                        (self.0)(name, &own.value);
                    }
                }
                _ => {}
            }
            walk_stmt(self, statement);
        }
    }
    Find(see).visit_stmt(statement);
}

/// The functions of a class.
fn functions(body: &[Stmt]) -> impl Iterator<Item = &StmtFunctionDef> {
    body.iter().filter_map(|own| match own {
        Stmt::FunctionDef(own) => Some(own),
        _ => None,
    })
}

/// The parameters that a call has to give.
fn missing(function: &StmtFunctionDef, is_method: bool) -> impl Iterator<Item = &py::Parameter> {
    let parameters = &function.parameters;
    let places = parameters.posonlyargs.iter().chain(&parameters.args);
    places
        .skip(usize::from(is_method))
        .chain(&parameters.kwonlyargs)
        .filter(|own| own.default.is_none())
        .map(|own| &own.parameter)
}

/// The libraries that are asked for inside a `try`, an `if` or a function.
struct Imports<'a>(Vec<&'a Stmt>);

impl<'a> Visitor<'a> for Imports<'a> {
    fn visit_stmt(&mut self, own: &'a Stmt) {
        match own {
            Stmt::Import(_) | Stmt::ImportFrom(_) => self.0.push(own),
            own => walk_stmt(self, own),
        }
    }
    fn visit_expr(&mut self, _: &'a py::Expr) {}
}
