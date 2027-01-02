//! A checked strategy, ready to run.
//!
//! Every value that changes from candle to candle (a price, a calculation, a
//! built-in calculation's result, a remembered value, the position) is a
//! column of one [`Table`] with a row for each recent candle. A value some
//! candles ago is the same expression read from an earlier row, so `x[1]`
//! works for anything.
//!
//! Built-in calculations over several candles, such as `ema`, may only read
//! prices, settings and calculations. They run once on every candle, before
//! the rules, wherever they are written, so one inside an `if` never misses a
//! candle.

use std::cell::Cell;
use std::collections::HashMap;

use crate::file::{
    Action, Calculation, CandleSize, Change, CompareOp, EmaStart, Entry, Exits, Expiry, Expr,
    FORMAT, Holding, Item, Larger, Level, Loss, MathOp, Part, Problem, Protection, Reversal, Right,
    SettingKind, Side, Size, Step, StrategyFile, SymbolRef, Trail, VERSION,
};
use crate::series::{self, Engine, OUTPUTS};
use crate::words::{self, ACCOUNT_WORDS, CANDLE_WORDS, Kind, Takes};

/// The furthest back a fixed `x[n]` may look, and the longest period.
pub const MAX_BACK: usize = 5000;
/// How far back `x[n]` can look when `n` changes from candle to candle.
pub const CHANGING_BACK: usize = 500;
/// The most built-in calculations in one strategy.
const MAX_SERIES: usize = 1000;
/// The most other instruments one strategy reads.
const MAX_OTHERS: usize = 20;
/// The most steps in one strategy.
const MAX_STEPS: usize = 5000;
/// The most cells the table may have: 16 bytes each.
const MAX_CELLS: usize = 2_000_000;
/// The most values all lists may hold together.
pub const MAX_ITEMS: usize = 10_000;
/// How deeply blocks and values may nest, counted in levels of JSON. Below
/// the 128 a JSON reader accepts, so a strategy that passes can be read back.
const MAX_LEVELS: usize = 120;

/// A value while running.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Value {
    #[default]
    Missing,
    Number(f64),
    Truth(bool),
    /// An index into [`Program::texts`].
    Text(u32),
    /// Minutes since midnight.
    Clock(u16),
}

impl Value {
    /// A number, or missing when there is none or it is not finite.
    pub fn from_number(number: Option<f64>) -> Self {
        match number {
            Some(number) if number.is_finite() => Self::Number(number),
            _ => Self::Missing,
        }
    }

    pub const fn number(self) -> Option<f64> {
        match self {
            Self::Number(number) => Some(number),
            _ => None,
        }
    }

    /// Whether it is yes. Missing is not.
    pub const fn is_yes(self) -> bool {
        matches!(self, Self::Truth(true))
    }
}

/// An expression with every name resolved.
#[derive(Debug, Clone, PartialEq)]
pub enum Code {
    Fixed(Value),
    Column(usize),
    /// A value so many candles ago.
    Past(Box<Code>, Box<Code>),
    Not(Box<Code>),
    Minus(Box<Code>),
    Math(MathOp, Box<Code>, Box<Code>),
    Compare(CompareOp, Box<Code>, Box<Code>),
    All(Vec<Code>),
    Any(Vec<Code>),
    Choose(Box<[Code; 3]>),
    Function(Function, Vec<Code>),
    /// A value less its value so many candles ago.
    Change(Box<Code>, usize),
    /// Whether the first value crosses the second.
    Cross(Cross, Box<[Code; 2]>),
    /// Something about a list, which has the values of this candle only.
    List(OfList, ListAt, Option<Box<Code>>),
}

/// A list: its place in the [`Table`], and a column that is always missing
/// and stands for it where the compiler asks what a value reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListAt {
    pub index: usize,
    column: usize,
}

/// What can be asked of a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfList {
    Size,
    Item,
    Find,
    Lowest,
    Highest,
    Total,
    Average,
    Percentile,
    Deviation,
}

impl OfList {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "list_size" => Self::Size,
            "list_item" => Self::Item,
            "list_find" => Self::Find,
            "list_lowest" => Self::Lowest,
            "list_highest" => Self::Highest,
            "list_total" => Self::Total,
            "list_average" => Self::Average,
            "list_percentile" => Self::Percentile,
            "list_deviation" => Self::Deviation,
            _ => return None,
        })
    }

    #[allow(clippy::cast_precision_loss)] // a list has at most MAX_ITEMS
    fn answer(self, list: &[Value], input: Value) -> Value {
        let count = |n: usize| Value::Number(n as f64);
        match self {
            Self::Size => return count(list.len()),
            Self::Item => {
                let at = place(input, list.len());
                return at.map_or(Value::Missing, |at| list[at]);
            }
            Self::Find => {
                let mut items = list.iter();
                let at = items.position(|item| compare(CompareOp::Equal, *item, input));
                return at.map_or(Value::Missing, count);
            }
            _ => {}
        }
        let mut numbers: Vec<f64> = list.iter().filter_map(|item| item.number()).collect();
        if numbers.is_empty() {
            return Value::Missing;
        }
        let total: f64 = numbers.iter().sum();
        let average = total / numbers.len() as f64;
        Value::from_number(match self {
            Self::Lowest => numbers.into_iter().reduce(f64::min),
            Self::Highest => numbers.into_iter().reduce(f64::max),
            Self::Total => Some(total),
            Self::Average => Some(average),
            Self::Deviation => {
                let squares = numbers.iter().map(|n| (n - average).powi(2));
                Some((squares.sum::<f64>() / numbers.len() as f64).sqrt())
            }
            _ => {
                numbers.sort_unstable_by(f64::total_cmp);
                let percent = input.number().filter(|p| (0.0..=100.0).contains(p));
                percent.map(|percent| {
                    let at = percent / 100.0 * (numbers.len() - 1) as f64;
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let (low, high) = (at.floor() as usize, at.ceil() as usize);
                    numbers[low] + (numbers[high] - numbers[low]) * at.fract()
                })
            }
        })
    }
}

/// A place in a list of `length`, from 0, or from the end below zero.
pub fn place(at: Value, length: usize) -> Option<usize> {
    #[allow(clippy::cast_precision_loss)] // a list has at most MAX_ITEMS
    let length = length as f64;
    let at = at.number()?.trunc();
    let at = if at < 0.0 { at + length } else { at };
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    (0.0..length).contains(&at).then_some(at as usize)
}

/// Which way one value crosses another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cross {
    Above,
    Below,
    Either,
}

/// Built-in calculations on one candle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Function {
    Abs,
    Sign,
    Min,
    Max,
    Sqrt,
    Log,
    Exp,
    Power,
    Atan,
    Acos,
    Asin,
    Tan,
    Cos,
    Sin,
    Floor,
    Ceil,
    Round,
    IsMissing,
    OrElse,
}

impl Function {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "abs" => Self::Abs,
            "sign" => Self::Sign,
            "min" => Self::Min,
            "max" => Self::Max,
            "sqrt" => Self::Sqrt,
            "log" => Self::Log,
            "exp" => Self::Exp,
            "power" => Self::Power,
            "atan" => Self::Atan,
            "acos" => Self::Acos,
            "asin" => Self::Asin,
            "tan" => Self::Tan,
            "cos" => Self::Cos,
            "sin" => Self::Sin,
            "floor" => Self::Floor,
            "ceil" => Self::Ceil,
            "round" => Self::Round,
            "is_missing" => Self::IsMissing,
            "or_else" => Self::OrElse,
            _ => return None,
        })
    }

    fn apply(self, a: Value, b: Value) -> Value {
        match self {
            Self::IsMissing => return Value::Truth(a == Value::Missing),
            Self::OrElse => return if a == Value::Missing { b } else { a },
            _ => {}
        }
        let Some(x) = a.number() else {
            return Value::Missing;
        };
        let two = |with: fn(f64, f64) -> f64| b.number().map(|y| with(x, y));
        Value::from_number(match self {
            Self::Abs => Some(x.abs()),
            Self::Sign => Some(if x == 0.0 { 0.0 } else { x.signum() }),
            Self::Min => two(f64::min),
            Self::Max => two(f64::max),
            Self::Sqrt => Some(x.sqrt()),
            Self::Log => Some(x.ln()),
            Self::Exp => Some(x.exp()),
            Self::Power => two(f64::powf),
            Self::Atan => Some(x.atan()),
            Self::Acos => Some(x.acos()),
            Self::Asin => Some(x.asin()),
            Self::Tan => Some(x.tan()),
            Self::Cos => Some(x.cos()),
            Self::Sin => Some(x.sin()),
            Self::Floor => Some(x.floor()),
            Self::Ceil => Some(x.ceil()),
            Self::Round => Some(x.round()),
            Self::IsMissing | Self::OrElse => None,
        })
    }
}

/// The recent values of every column.
#[derive(Debug, Clone)]
pub struct Table {
    width: usize,
    depth: usize,
    cells: Vec<Value>,
    /// The row of the current candle.
    current: usize,
    /// Rows written so far, up to `depth`.
    rows: usize,
    /// What is left of the candle's allowance of work.
    work: Cell<u32>,
    /// The lists, as they are now.
    pub lists: Vec<Vec<Value>>,
}

impl Table {
    pub fn new(width: usize, depth: usize) -> Self {
        Self {
            width,
            depth,
            cells: vec![Value::Missing; width * depth],
            current: depth - 1,
            rows: 0,
            work: Cell::new(0),
            lists: Vec::new(),
        }
    }

    pub const fn depth(&self) -> usize {
        self.depth
    }

    /// Starts a new candle with every value missing and `work` to spend.
    pub fn start_row(&mut self, work: u32) {
        self.current = (self.current + 1) % self.depth;
        self.rows = (self.rows + 1).min(self.depth);
        let start = self.current * self.width;
        self.cells[start..start + self.width].fill(Value::Missing);
        self.work.set(work);
    }

    pub fn set(&mut self, column: usize, value: Value) {
        self.cells[self.current * self.width + column] = value;
    }

    /// The value of `column` some candles ago; missing before the first.
    pub fn get(&self, column: usize, back: usize) -> Value {
        if back >= self.rows {
            return Value::Missing;
        }
        let row = (self.current + self.depth - back) % self.depth;
        self.cells[row * self.width + column]
    }

    /// Overwrites a value some candles ago, when restoring a run.
    pub fn put_back(&mut self, column: usize, back: usize, value: Value) {
        if back < self.rows {
            let row = (self.current + self.depth - back) % self.depth;
            self.cells[row * self.width + column] = value;
        }
    }

    /// Spends one unit of work; false when the allowance is gone.
    pub fn spend(&self) -> bool {
        self.spend_on(0)
    }

    /// Spends the work of going through so many values of a list.
    pub fn spend_on(&self, items: usize) -> bool {
        let left = self.work.get();
        let work = u32::try_from(1 + items / 8).unwrap_or(u32::MAX);
        self.work.set(left.saturating_sub(work));
        left > 0
    }

    /// Whether no candle has started yet.
    pub const fn is_empty(&self) -> bool {
        self.rows == 0
    }

    pub fn is_spent(&self) -> bool {
        self.work.get() == 0
    }
}

impl Code {
    /// Its value on the current candle.
    pub fn value(&self, table: &Table) -> Value {
        self.value_at(table, 0)
    }

    fn value_at(&self, table: &Table, back: usize) -> Value {
        if !table.spend() {
            return Value::Missing;
        }
        let at = |code: &Self| code.value_at(table, back);
        match self {
            Self::Fixed(value) => *value,
            Self::Column(column) => table.get(*column, back),
            Self::Past(of, by) => match at(by).number() {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                Some(by) if (0.0..=MAX_BACK as f64).contains(&by) => {
                    of.value_at(table, back + by as usize)
                }
                _ => Value::Missing,
            },
            Self::Not(code) => Value::Truth(!at(code).is_yes()),
            Self::Minus(code) => Value::from_number(at(code).number().map(|x| -x)),
            Self::Math(op, left, right) => {
                let (left, right) = (at(left).number(), at(right).number());
                Value::from_number(left.zip(right).map(|(x, y)| match op {
                    MathOp::Add => x + y,
                    MathOp::Subtract => x - y,
                    MathOp::Multiply => x * y,
                    MathOp::Divide => x / y,
                    MathOp::Remainder => x - y * (x / y).floor(),
                }))
            }
            Self::Compare(op, left, right) => Value::Truth(compare(*op, at(left), at(right))),
            Self::All(codes) => Value::Truth(codes.iter().all(|code| at(code).is_yes())),
            Self::Any(codes) => Value::Truth(codes.iter().any(|code| at(code).is_yes())),
            Self::Choose(codes) => {
                let [when, then, otherwise] = codes.as_ref();
                if at(when).is_yes() {
                    at(then)
                } else {
                    at(otherwise)
                }
            }
            Self::Function(function, inputs) => {
                let input = |index: usize| inputs.get(index).map_or(Value::Missing, at);
                function.apply(input(0), input(1))
            }
            Self::Change(of, by) => {
                let before = of.value_at(table, back + by).number();
                Value::from_number(
                    at(of)
                        .number()
                        .zip(before)
                        .map(|(now, before)| now - before),
                )
            }
            Self::Cross(way, pair) => {
                let [a, b] = pair.as_ref();
                let now = (at(a), at(b));
                let before = (a.value_at(table, back + 1), b.value_at(table, back + 1));
                let above = compare(CompareOp::Above, now.0, now.1)
                    && compare(CompareOp::AtMost, before.0, before.1);
                let below = compare(CompareOp::Below, now.0, now.1)
                    && compare(CompareOp::AtLeast, before.0, before.1);
                Value::Truth(match way {
                    Cross::Above => above,
                    Cross::Below => below,
                    Cross::Either => above || below,
                })
            }
            Self::List(asked, list, input) => {
                let input = input.as_deref().map_or(Value::Missing, at);
                let list = table.lists.get(list.index).map_or(&[][..], Vec::as_slice);
                let whole = !matches!(asked, OfList::Size | OfList::Item);
                if whole && !table.spend_on(list.len()) {
                    return Value::Missing;
                }
                asked.answer(list, input)
            }
        }
    }

    /// Whether any column it reads passes `test`.
    fn reads(&self, test: &dyn Fn(usize) -> bool) -> bool {
        match self {
            Self::Fixed(_) => false,
            Self::Column(column) => test(*column),
            Self::Not(a) | Self::Minus(a) | Self::Change(a, _) => a.reads(test),
            Self::Cross(_, pair) => pair.iter().any(|code| code.reads(test)),
            Self::List(_, list, input) => {
                test(list.column) || input.as_ref().is_some_and(|code| code.reads(test))
            }
            Self::Past(a, b) | Self::Math(_, a, b) | Self::Compare(_, a, b) => {
                a.reads(test) || b.reads(test)
            }
            Self::All(codes) | Self::Any(codes) | Self::Function(_, codes) => {
                codes.iter().any(|code| code.reads(test))
            }
            Self::Choose(codes) => codes.iter().any(|code| code.reads(test)),
        }
    }

    /// Its value when it reads no column at all.
    fn fixed(&self) -> Option<Value> {
        if let Self::Fixed(value) = self {
            return Some(*value);
        }
        if self.reads(&|_| true) {
            return None;
        }
        let table = Table::new(0, 1);
        // Plenty for a number anyone would write.
        table.work.set(100_000);
        let value = self.value(&table);
        (!table.is_spent()).then_some(value)
    }

    /// How many candles back it can look.
    fn reach(&self) -> usize {
        match self {
            Self::Fixed(_) | Self::Column(_) => 0,
            Self::Not(a) | Self::Minus(a) => a.reach(),
            Self::Change(of, by) => by + of.reach(),
            Self::Cross(_, pair) => 1 + pair[0].reach().max(pair[1].reach()),
            Self::List(_, _, input) => input.as_ref().map_or(0, |code| code.reach()),
            Self::Math(_, a, b) | Self::Compare(_, a, b) => a.reach().max(b.reach()),
            Self::All(codes) | Self::Any(codes) | Self::Function(_, codes) => {
                codes.iter().map(Self::reach).max().unwrap_or(0)
            }
            Self::Choose(codes) => codes.iter().map(Self::reach).max().unwrap_or(0),
            Self::Past(of, by) => {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let back = match by.fixed() {
                    Some(Value::Number(by)) => by as usize,
                    _ => CHANGING_BACK,
                };
                (back + of.reach()).max(by.reach())
            }
        }
    }
}

/// Numbers this close are equal: they differ only by rounding. Pine uses the
/// same width.
const SAME: f64 = 1e-10;

fn compare(op: CompareOp, left: Value, right: Value) -> bool {
    use std::cmp::Ordering::{Equal, Greater, Less};
    let order = match (left, right) {
        (Value::Number(a), Value::Number(b)) if (a - b).abs() <= SAME => Some(Equal),
        (Value::Number(a), Value::Number(b)) => a.partial_cmp(&b),
        (Value::Clock(a), Value::Clock(b)) => Some(a.cmp(&b)),
        (Value::Truth(a), Value::Truth(b)) => Some(a.cmp(&b)),
        (Value::Text(a), Value::Text(b)) => Some(a.cmp(&b)),
        _ => None,
    };
    order.is_some_and(|order| match op {
        CompareOp::Above => order == Greater,
        CompareOp::AtLeast => order != Less,
        CompareOp::Below => order == Less,
        CompareOp::AtMost => order != Greater,
        CompareOp::Equal => order == Equal,
        CompareOp::NotEqual => order != Equal,
    })
}

/// Work done on every candle before the rules.
#[derive(Debug, Clone)]
pub enum Prepare {
    /// Works out a calculation into its column.
    Column(usize, Code),
    /// Moves a built-in calculation on by one candle.
    Series(usize),
    /// Reads a value worked out on larger candles into a column.
    Larger(usize, LargerValue),
}

/// The candles a [`Sheet`] is worked out on, when they are not the strategy's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct On {
    pub size: CandleSize,
    /// Another instrument.
    pub of: Option<SymbolRef>,
}

impl std::fmt::Display for On {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} candles", self.size)?;
        match &self.of {
            Some(of) => write!(f, " of {of}"),
            None => Ok(()),
        }
    }
}

/// A value on a larger candle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LargerValue {
    /// Its index in [`Program::larger`].
    pub sheet: usize,
    pub column: usize,
    /// Of the candle before the one the strategy is in, rather than of the
    /// last to finish.
    pub previous: bool,
}

/// What is worked out from prices on every candle of one size.
#[derive(Debug, Clone, Default)]
pub struct Sheet {
    pub width: usize,
    pub depth: usize,
    pub prepare: Vec<Prepare>,
    pub series: Vec<Series>,
}

/// A built-in calculation over several candles.
#[derive(Debug, Clone)]
pub struct Series {
    /// It as it starts.
    pub engine: Engine,
    /// Its changing inputs.
    pub inputs: Vec<Code>,
    /// The first of its [`OUTPUTS`] columns.
    pub column: usize,
    key: &'static str,
    fixed: Vec<f64>,
}

/// A step with every name resolved.
#[derive(Debug, Clone)]
pub enum Do {
    Set(usize, Code),
    If(Vec<(Code, Vec<Do>)>, Vec<Do>),
    Repeat {
        counter: usize,
        from: Code,
        to: Code,
        body: Vec<Do>,
    },
    Leave,
    Enter(Box<Enter>),
    Protect {
        id: Option<String>,
        name: Option<String>,
        part: Option<PartOf>,
        exits: Protect,
    },
    Close(Option<String>, Option<PartOf>),
    Cancel(Option<String>),
    /// Changes the list at a place among the lists.
    Change(usize, Edit),
}

/// A [`Change`] with every name resolved.
#[derive(Debug, Clone)]
pub enum Edit {
    Add(Code),
    Insert(Code, Code),
    Replace(Code, Code),
    Remove(Code),
    Clear,
    Fill(Code, Code),
    /// The other list, the first place and the one to stop before.
    Copy(usize, Code, Option<Code>),
    /// Whether the largest comes first.
    Sort(bool),
    Reverse,
}

/// An [`Entry`] with every name resolved.
#[derive(Debug, Clone)]
pub struct Enter {
    pub id: String,
    pub group: Option<String>,
    pub side: Side,
    pub unit: Unit,
    pub size: Code,
    pub limit: Option<Code>,
    pub trigger: Option<Code>,
    pub exits: Protect,
    pub option: Option<(Right, Code, Expiry)>,
}

/// What is read of an option the strategy holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfLeg {
    Units,
    EntryPrice,
    Price,
}

impl OfLeg {
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "leg_units" => Self::Units,
            "leg_entry_price" => Self::EntryPrice,
            "leg_price" => Self::Price,
            _ => return None,
        })
    }
}

/// What an entry's size counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Lots,
    Units,
    Money,
    EquityPercent,
}

/// A [`Part`] with every name resolved.
pub type PartOf = (Share, Code);

/// What a part counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Share {
    Percent,
    Units,
    Lots,
    TotalUnits,
}

/// How a level is measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Measure {
    Points,
    Percent,
    Price,
}

/// A [`Level`] with every name resolved.
pub type Placed = (Measure, Code);

/// A [`Protection`] with every name resolved.
#[derive(Debug, Clone, Default)]
pub struct Protect {
    pub stop: Option<Placed>,
    pub target: Option<Placed>,
    /// How far behind, and where it starts.
    pub trail: Option<(Placed, Option<Placed>)>,
}

/// A checked strategy, ready to run.
#[derive(Debug, Clone)]
pub struct Program {
    pub main: Sheet,
    /// What is worked out on each size of larger candle.
    pub larger: Vec<(On, Sheet)>,
    /// Remembered values: column and start.
    pub remembered: Vec<(usize, Value)>,
    /// How many lists there are.
    pub lists: usize,
    /// The columns a saved run keeps: everything not worked out from prices.
    pub kept: Vec<usize>,
    pub rules: Vec<Do>,
    pub exits: Exits,
    /// When a waiting entry's size and room are settled.
    pub reversal: Reversal,
    pub limits: Limits,
    /// What the rules read of each entry's option, and the column for it.
    pub legs: Vec<(String, OfLeg, usize)>,
    /// Lines of an import that must be dealt with before it can run.
    pub not_converted: Vec<Problem>,
}

/// The limits that end a day or a strategy, with every name resolved. For a
/// loss, `true` counts a percentage.
#[derive(Debug, Clone, Default)]
pub struct Limits {
    pub day_loss: Option<(bool, Code)>,
    pub drawdown: Option<(bool, Code)>,
    pub orders_per_day: Option<Code>,
    pub losing_days: Option<Code>,
}

/// The first of the account's columns.
pub const ACCOUNT_COLUMN: usize = CANDLE_WORDS.len();
/// Where the account's money is, with the closed trades after it.
pub const EQUITY_COLUMN: usize = ACCOUNT_COLUMN + 4;

impl Program {
    /// Checks a strategy and resolves every name in it.
    pub fn compile(file: &StrategyFile) -> Result<Self, Vec<Problem>> {
        let mut c = Compiler::new(file.test.ema_start);
        c.file(file);
        if !c.problems.is_empty() {
            return Err(c.problems);
        }
        let kept = (0..c.draft.columns.len())
            .filter(|&column| !matches!(c.draft.columns[column], Column::Prices | Column::List))
            .collect();
        let main = c.draft.done();
        let larger: Vec<_> = c
            .larger
            .into_iter()
            .map(|(size, draft)| (size, draft.done()))
            .collect();
        let cells = |sheet: &Sheet| sheet.depth.saturating_mul(sheet.width);
        let all = larger.iter().map(|(_, sheet)| cells(sheet));
        if all.fold(cells(&main), usize::saturating_add) > MAX_CELLS {
            return Err(vec![Problem {
                place: "/".to_owned(),
                message: "it looks too far back over too many values at once".to_owned(),
            }]);
        }
        Ok(Self {
            main,
            larger,
            remembered: c.remembered,
            lists: file.lists.len(),
            kept,
            rules: c.rules,
            exits: file.exits.clone(),
            reversal: file.test.reversal,
            limits: c.limits,
            legs: c.legs,
            not_converted: c.not_converted,
        })
    }
}

/// What a column depends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Column {
    /// Prices alone.
    Prices,
    /// The account or the rules.
    Rules,
    /// A repeat's counter.
    Counter,
    /// A list, which has no cells of its own.
    List,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Named {
    Setting(Value),
    /// Its column, and its place among the larger candles when it has one.
    Calculation(usize, Option<LargerValue>),
    /// Remembered, or named for one candle.
    Changing(usize),
    Counter(usize),
    List(ListAt),
}

/// A [`Sheet`] being filled in.
struct Draft {
    columns: Vec<Column>,
    prepare: Vec<Prepare>,
    series: Vec<Series>,
    reach: usize,
}

impl Draft {
    fn new() -> Self {
        let mut columns = vec![Column::Prices; CANDLE_WORDS.len()];
        columns.resize(CANDLE_WORDS.len() + ACCOUNT_WORDS.len(), Column::Rules);
        Self {
            columns,
            prepare: Vec::new(),
            series: Vec::new(),
            reach: 0,
        }
    }

    fn done(self) -> Sheet {
        Sheet {
            width: self.columns.len(),
            depth: self.reach + 1,
            prepare: self.prepare,
            series: self.series,
        }
    }
}

struct Compiler {
    problems: Vec<Problem>,
    not_converted: Vec<Problem>,
    path: Vec<String>,
    levels: usize,
    names: HashMap<String, (Named, Kind)>,
    texts: Vec<String>,
    /// The sheet being filled in: the strategy's own candles, or the larger
    /// ones at `on` while one of their calculations is read.
    draft: Draft,
    on: Option<usize>,
    larger: Vec<(On, Draft)>,
    remembered: Vec<(usize, Value)>,
    rules: Vec<Do>,
    steps: usize,
    entry_ids: Vec<String>,
    all_converted: bool,
    default_exits: Protect,
    limits: Limits,
    ema_start: EmaStart,
    picks_options: bool,
    legs: Vec<(String, OfLeg, usize)>,
}

type Compiled = (Code, Kind);

const NOTHING: Compiled = (Code::Fixed(Value::Missing), Kind::Unknown);

impl Compiler {
    fn new(ema_start: EmaStart) -> Self {
        Self {
            problems: Vec::new(),
            not_converted: Vec::new(),
            path: Vec::new(),
            levels: 0,
            names: HashMap::new(),
            texts: Vec::new(),
            draft: Draft::new(),
            on: None,
            larger: Vec::new(),
            remembered: Vec::new(),
            rules: Vec::new(),
            steps: 0,
            entry_ids: Vec::new(),
            all_converted: true,
            default_exits: Protect::default(),
            limits: Limits::default(),
            ema_start,
            picks_options: false,
            legs: Vec::new(),
        }
    }

    fn problem(&mut self, message: impl Into<String>) {
        // Enough to work through; one mistake can cause many more.
        if self.problems.len() < 50 {
            let place = self.place();
            let message = message.into();
            self.problems.push(Problem { place, message });
        }
    }

    fn place(&self) -> String {
        format!("/{}", self.path.join("/"))
    }

    /// Runs `work` one part further into the file, `levels` of JSON deeper.
    fn within<T: Default>(
        &mut self,
        part: &dyn ToString,
        levels: usize,
        work: impl FnOnce(&mut Self) -> T,
    ) -> T {
        self.path.push(part.to_string());
        self.levels += levels;
        let done = if self.levels > MAX_LEVELS {
            self.problem("this is nested too deeply; give a part of it a name of its own");
            T::default()
        } else {
            work(self)
        };
        self.levels -= levels;
        self.path.pop();
        done
    }

    fn column(&mut self, kind: Column) -> usize {
        self.draft.columns.push(kind);
        self.draft.columns.len() - 1
    }

    fn comment(&mut self, comment: Option<&String>) {
        if comment.is_some_and(|text| {
            text.chars()
                .any(|c| c.is_control() && c != '\n' && c != '\t')
        }) {
            self.problem("the comment has a character that can't be shown");
        }
    }

    fn text(&mut self, text: &str, what: &str) {
        if text.chars().any(char::is_control) {
            self.problem(format!("{what} has a character that can't be shown"));
        }
    }

    /// Checks a new name and gives it to `named`.
    fn name(&mut self, name: &str, named: Named, kind: Kind) {
        let mut chars = name.chars();
        let starts = chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
        if !starts || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') || name.len() > 64 {
            self.problem(format!(
                "{name:?} can't be a name: use up to 64 letters, digits and _, not starting with a digit"
            ));
        } else if words::is_taken(name) {
            self.problem(format!(
                "{name} already means something; choose another name"
            ));
        } else if self.names.contains_key(name) {
            self.problem(format!("there are two values called {name}"));
        } else {
            self.names.insert(name.to_owned(), (named, kind));
        }
    }

    fn intern(&mut self, text: &str) -> Value {
        let index = self
            .texts
            .iter()
            .position(|known| known == text)
            .unwrap_or_else(|| {
                self.texts.push(text.to_owned());
                self.texts.len() - 1
            });
        u32::try_from(index).map_or(Value::Missing, Value::Text)
    }

    fn file(&mut self, file: &StrategyFile) {
        if file.format != FORMAT || file.version != VERSION {
            self.problem(format!(
                "this is not a version {VERSION} FlintTrade strategy"
            ));
            return;
        }
        if file.name.trim().is_empty() || file.name.chars().count() > 200 {
            self.problem("give the strategy a name of up to 200 characters");
        }
        self.text(&file.name, "the name");
        self.comment(file.comment.as_ref());
        self.comment(file.rules_comment.as_ref());
        self.prices(file);
        self.picks_options = file.picks_options();
        if self.picks_options
            && matches!(file.prices.candle, CandleSize::Week | CandleSize::Months(_))
        {
            self.problem("a strategy that chooses options needs candles of a day or less");
        }
        self.all_converted = collect_entry_ids(&file.rules, &mut self.entry_ids);
        self.within(&"settings", 2, |c| {
            for (index, setting) in file.settings.iter().enumerate() {
                c.within(&index, 1, |c| {
                    c.comment(setting.comment.as_ref());
                    if let Some(label) = &setting.label {
                        c.text(label, "the label");
                    }
                    if let Err(message) = setting.kind.check() {
                        c.problem(message);
                    }
                    #[allow(clippy::cast_precision_loss)] // bounded to 2^53 by its check
                    let (value, kind) = match &setting.kind {
                        SettingKind::Whole { value, .. } => {
                            (Value::Number(*value as f64), Kind::Number)
                        }
                        SettingKind::Number { value, .. } => {
                            (Value::from_number(Some(*value)), Kind::Number)
                        }
                        SettingKind::YesNo { value } => (Value::Truth(*value), Kind::Truth),
                        SettingKind::Choice { value, options } => {
                            for option in options {
                                c.text(option, "a choice");
                            }
                            (c.intern(value), Kind::Text)
                        }
                        SettingKind::Clock { value } => {
                            (Value::Clock(value.minutes()), Kind::Clock)
                        }
                    };
                    c.name(&setting.name, Named::Setting(value), kind);
                });
            }
        });
        self.within(&"calculations", 2, |c| {
            for (index, calculation) in file.calculations.iter().enumerate() {
                c.within(&index, 1, |c| {
                    c.comment(calculation.comment.as_ref());
                    c.calculation(calculation, file.prices.candle);
                });
            }
        });
        self.within(&"remembered", 2, |c| {
            for (index, remembered) in file.remembered.iter().enumerate() {
                c.within(&index, 1, |c| {
                    c.comment(remembered.comment.as_ref());
                    let (code, kind) = c.expr(&remembered.start);
                    let start = code.fixed().unwrap_or_else(|| {
                        c.problem("it must start from a number, a setting or None");
                        Value::Missing
                    });
                    let column = c.column(Column::Rules);
                    c.remembered.push((column, start));
                    // It is carried over from the candle before.
                    c.draft.reach = c.draft.reach.max(1);
                    c.name(&remembered.name, Named::Changing(column), kind);
                });
            }
        });
        self.within(&"lists", 2, |c| {
            for (index, list) in file.lists.iter().enumerate() {
                c.within(&index, 1, |c| {
                    c.comment(list.comment.as_ref());
                    let column = c.column(Column::List);
                    let kind = match list.of {
                        Item::Number => Kind::Number,
                        Item::YesNo => Kind::Truth,
                        Item::Word => Kind::Text,
                        Item::Time => Kind::Clock,
                    };
                    c.name(&list.name, Named::List(ListAt { index, column }), kind);
                });
            }
        });
        self.within(&"exits", 1, |c| c.exits(file));
        self.within(&"test", 1, |c| {
            c.comment(file.test.comment.as_ref());
            if file
                .test
                .tick
                .is_some_and(|tick| tick <= flinttrade_core::Decimal::ZERO)
            {
                c.problem("the price step must be above zero");
            }
        });
        self.rules = self.within(&"rules", 2, |c| c.block(&file.rules, 0));
    }

    fn calculation(&mut self, calculation: &Calculation, own: CandleSize) {
        let sheet = calculation
            .larger
            .as_ref()
            .and_then(|larger| self.within(&"larger", 1, |c| c.sheet(larger, own)));
        if calculation.larger.is_some() && sheet.is_none() {
            self.name(
                &calculation.name,
                Named::Setting(Value::Missing),
                Kind::Unknown,
            );
            return;
        }
        self.swap_sheet(sheet);
        let (code, kind) = self
            .within(&"value", 0, |c| {
                let (code, kind) = c.expr(&calculation.value);
                if !c.is_prices(&code) {
                    c.problem(
                        "a calculation can only read prices, settings and calculations; move this into the rules",
                    );
                }
                Some((code, kind))
            })
            .unwrap_or(NOTHING);
        let mut column = self.column(Column::Prices);
        self.draft.prepare.push(Prepare::Column(column, code));
        let previous = calculation.larger.as_ref().is_some_and(|l| l.previous);
        if previous {
            self.draft.reach = self.draft.reach.max(1);
        }
        self.swap_sheet(sheet);
        let from = sheet.map(|sheet| LargerValue {
            sheet,
            column,
            previous,
        });
        if let Some(from) = from {
            column = self.column(Column::Prices);
            self.draft.prepare.push(Prepare::Larger(column, from));
        }
        self.name(&calculation.name, Named::Calculation(column, from), kind);
    }

    /// The sheet of a larger candle size, new when it is the first of it.
    fn sheet(&mut self, larger: &Larger, own: CandleSize) -> Option<usize> {
        let size = larger.candle;
        let on = On {
            size,
            of: larger.of.clone(),
        };
        let known = self.larger.iter().position(|(known, _)| *known == on);
        if known.is_some() {
            return known;
        }
        if let Some(of) = &on.of {
            let mut known: Vec<&SymbolRef> = Vec::new();
            for other in self.larger.iter().filter_map(|(on, _)| on.of.as_ref()) {
                if !known.contains(&other) {
                    known.push(other);
                }
            }
            if !known.contains(&of) && known.len() >= MAX_OTHERS {
                self.problem(format!(
                    "a strategy reads at most {MAX_OTHERS} other instruments"
                ));
                return None;
            }
        }
        match (own, size) {
            _ if on.of.is_some() && own == size => {}
            (CandleSize::Minutes(own), CandleSize::Minutes(size)) if own < size && size <= 1440 => {
                if !size.is_multiple_of(own) {
                    self.problem("a larger candle must hold a whole number of the strategy's own");
                    return None;
                }
            }
            (
                CandleSize::Minutes(_),
                CandleSize::Day | CandleSize::Week | CandleSize::Months(_),
            )
            | (CandleSize::Day, CandleSize::Week | CandleSize::Months(_)) => {}
            (CandleSize::Months(own), CandleSize::Months(size))
                if own < size && size.is_multiple_of(own) => {}
            _ if on.of.is_some() => {
                self.problem(
                    "another instrument's candle must be at least as large as the strategy's own",
                );
                return None;
            }
            _ => {
                self.problem("this candle must be larger than the strategy's own");
                return None;
            }
        }
        self.larger.push((on, Draft::new()));
        Some(self.larger.len() - 1)
    }

    /// Goes from the strategy's own candles to larger ones, or back.
    fn swap_sheet(&mut self, sheet: Option<usize>) {
        if let Some(sheet) = sheet {
            std::mem::swap(&mut self.draft, &mut self.larger[sheet].1);
            self.on = if self.on.is_some() { None } else { Some(sheet) };
        }
    }

    fn prices(&mut self, file: &StrategyFile) {
        let daily = !matches!(file.prices.candle, CandleSize::Minutes(_));
        self.within(&"prices", 1, |c| {
            if let CandleSize::Minutes(minutes) = file.prices.candle
                && !(1..=1440).contains(&minutes)
            {
                c.problem("a candle is 1 to 1440 minutes, 1d, 1w or 1mo");
            }
            if daily && file.prices.holding == Holding::Intraday {
                c.problem("a strategy on daily or larger candles must hold overnight");
            }
        });
    }

    fn exits(&mut self, file: &StrategyFile) {
        let exits = &file.exits;
        self.comment(exits.comment.as_ref());
        self.default_exits = self.within(&"protection", 1, |c| c.protection(&exits.protection));
        let loss = |c: &mut Self, part: &str, loss: &Loss| {
            let (is_percent, kind, most) = match loss {
                Loss::Money(most) => (false, "money", most),
                Loss::Percent(most) => (true, "percent", most),
            };
            let code = c.within(&part, 1, |c| Some(c.wanted(kind, most, Kind::Number)));
            (is_percent, code.unwrap_or(NOTHING.0))
        };
        self.limits = Limits {
            day_loss: exits.day_loss.as_ref().map(|l| loss(self, "day_loss", l)),
            drawdown: exits.drawdown.as_ref().map(|l| loss(self, "drawdown", l)),
            orders_per_day: exits
                .orders_per_day
                .as_ref()
                .map(|most| self.wanted("orders_per_day", most, Kind::Number)),
            losing_days: exits
                .losing_days
                .as_ref()
                .map(|most| self.wanted("losing_days", most, Kind::Number)),
        };
        if exits.open_entries == 0 {
            self.problem("allow at least one open entry");
        }
        if exits.entries_per_day == Some(0) {
            self.problem("allow at least one entry a day");
        }
        if !matches!(file.prices.candle, CandleSize::Minutes(_))
            && (exits.square_off.is_some() || exits.last_entry.is_some())
        {
            self.problem("a time of day needs candles shorter than a day");
        }
    }

    fn is_prices(&self, code: &Code) -> bool {
        !code.reads(&|column| self.draft.columns[column] != Column::Prices)
    }

    /// An expression used by the rules, of the kind they need.
    fn wanted(&mut self, part: &str, expr: &Expr, wanted: Kind) -> Code {
        self.within(&part, 1, |c| {
            let (code, kind) = c.expr(expr);
            if !kind.fits(wanted) {
                c.problem(format!("this needs {}, not {}", wanted.name(), kind.name()));
            }
            Some(code)
        })
        .unwrap_or(NOTHING.0)
    }

    fn expr(&mut self, expr: &Expr) -> Compiled {
        let (code, kind) = self.expr_inner(expr);
        self.draft.reach = self.draft.reach.max(code.reach());
        (code, kind)
    }

    /// An inner expression, `levels` of JSON deeper.
    fn inner(&mut self, part: &dyn ToString, levels: usize, expr: &Expr) -> Compiled {
        self.within(part, levels, |c| Some(c.expr_inner(expr)))
            .unwrap_or(NOTHING)
    }

    fn inner_wanted(
        &mut self,
        part: &dyn ToString,
        levels: usize,
        expr: &Expr,
        wanted: Kind,
    ) -> Code {
        self.within(part, levels, |c| {
            let (code, kind) = c.expr_inner(expr);
            if !kind.fits(wanted) {
                c.problem(format!("this needs {}, not {}", wanted.name(), kind.name()));
            }
            Some(code)
        })
        .unwrap_or(NOTHING.0)
    }

    fn expr_inner(&mut self, expr: &Expr) -> Compiled {
        let two = 2;
        match expr {
            Expr::Number(number) => {
                if !number.is_finite() {
                    self.problem("the number must be finite");
                }
                (Code::Fixed(Value::from_number(Some(*number))), Kind::Number)
            }
            Expr::Truth(truth) => (Code::Fixed(Value::Truth(*truth)), Kind::Truth),
            Expr::Text(text) => {
                self.text(text, "the word");
                if crate::file::Clock::from_code(text).is_some() {
                    self.problem("write a time as a time, not as a word");
                }
                (Code::Fixed(self.intern(text)), Kind::Text)
            }
            Expr::Clock(clock) => (Code::Fixed(Value::Clock(clock.minutes())), Kind::Clock),
            Expr::Missing => NOTHING,
            Expr::Name(name) => self.read_name(name),
            Expr::Past { of, back } => {
                let (of, kind) = self.inner(&"past/of", two, of);
                let back = self.inner_wanted(&"past/back", two, back, Kind::Number);
                self.past(of, back, kind)
            }
            Expr::Not(inner) => (
                Code::Not(Box::new(self.inner_wanted(&"not", 1, inner, Kind::Truth))),
                Kind::Truth,
            ),
            Expr::Minus(inner) => (
                Code::Minus(Box::new(self.inner_wanted(
                    &"minus",
                    1,
                    inner,
                    Kind::Number,
                ))),
                Kind::Number,
            ),
            Expr::Math { op, left, right } => {
                let left = self.inner_wanted(&"math/left", two, left, Kind::Number);
                let right = self.inner_wanted(&"math/right", two, right, Kind::Number);
                (
                    Code::Math(*op, Box::new(left), Box::new(right)),
                    Kind::Number,
                )
            }
            Expr::Compare { op, left, right } => {
                let (left, left_kind) = self.inner(&"compare/left", two, left);
                let (right, right_kind) = self.inner(&"compare/right", two, right);
                if !left_kind.fits(right_kind) {
                    self.problem(format!(
                        "{} can't be compared with {}",
                        left_kind.name(),
                        right_kind.name()
                    ));
                }
                let ordered = !matches!(op, CompareOp::Equal | CompareOp::NotEqual);
                if ordered
                    && [left_kind, right_kind]
                        .iter()
                        .any(|kind| matches!(kind, Kind::Truth | Kind::Text))
                {
                    self.problem("only numbers and times can be above or below each other");
                }
                (
                    Code::Compare(*op, Box::new(left), Box::new(right)),
                    Kind::Truth,
                )
            }
            Expr::All(parts) => (Code::All(self.parts("all", parts)), Kind::Truth),
            Expr::Any(parts) => (Code::Any(self.parts("any", parts)), Kind::Truth),
            Expr::Choose {
                when,
                then,
                otherwise,
            } => {
                let when = self.inner_wanted(&"choose/when", two, when, Kind::Truth);
                let (then, kind) = self.inner(&"choose/then", two, then);
                let (otherwise, other_kind) = self.inner(&"choose/otherwise", two, otherwise);
                if !kind.fits(other_kind) {
                    self.problem("both values must be of the same kind");
                }
                (
                    Code::Choose(Box::new([when, then, otherwise])),
                    known(kind, other_kind),
                )
            }
            Expr::Call { name, inputs } => self.call(name, inputs),
        }
    }

    fn parts(&mut self, part: &str, exprs: &[Expr]) -> Vec<Code> {
        if exprs.len() < 2 {
            self.problem("this joins at least two questions");
        }
        exprs
            .iter()
            .enumerate()
            .map(|(index, expr)| {
                self.inner_wanted(&format!("{part}/{index}"), 2, expr, Kind::Truth)
            })
            .collect()
    }

    fn read_name(&mut self, name: &str) -> Compiled {
        if let Some((named, kind)) = self.names.get(name) {
            let code = match named {
                Named::Setting(value) => Code::Fixed(*value),
                Named::Calculation(column, from) => match (self.on, from) {
                    (None, _) => Code::Column(*column),
                    (Some(on), Some(from)) if from.sheet == on => Code::Column(from.column),
                    (Some(on), _) => {
                        let on = self.larger[on].0.clone();
                        self.problem(format!(
                            "{name} is not worked out on {on}, so this can't read it"
                        ));
                        return NOTHING;
                    }
                },
                Named::Changing(column) | Named::Counter(column) => Code::Column(*column),
                Named::List(_) => {
                    self.problem(format!(
                        "{name} is a list; read one of its values, such as list_item({name}, 0)"
                    ));
                    return NOTHING;
                }
            };
            return (code, *kind);
        }
        let built_in = CANDLE_WORDS.iter().chain(ACCOUNT_WORDS);
        for (column, word) in built_in.enumerate() {
            if word.name == name {
                if name == "entry_price" && self.picks_options {
                    self.problem("the options it holds have a price each; read leg_entry_price(\"...\") with the entry's name");
                    return NOTHING;
                }
                return (Code::Column(column), word.kind);
            }
        }
        self.problem(format!("nothing called {name} is set before this"));
        NOTHING
    }

    /// Whether it reads something with no value on earlier candles, which is
    /// a problem where this is asked.
    fn only_now(&mut self, code: &Code) -> bool {
        let columns = &self.draft.columns;
        let message = if code.reads(&|column| columns[column] == Column::Counter) {
            "a repeat's counter has no value on earlier candles"
        } else if code.reads(&|column| columns[column] == Column::List) {
            "a list has no values on earlier candles; give this a name first and look back on that"
        } else {
            return false;
        };
        self.problem(message);
        true
    }

    /// A value some candles ago.
    fn past(&mut self, of: Code, back: Code, kind: Kind) -> Compiled {
        if self.only_now(&of) {
            return NOTHING;
        }
        if let Some(back) = back.fixed() {
            let whole = back
                .number()
                .is_some_and(|n| n.fract() == 0.0 && (0.0..=MAX_BACK as f64).contains(&n));
            if !whole {
                self.problem(format!(
                    "look back a whole number of candles, up to {MAX_BACK}"
                ));
                return NOTHING;
            }
        }
        (Code::Past(Box::new(of), Box::new(back)), kind)
    }

    /// What is read of the option an entry opened.
    fn leg(&mut self, name: &str, what: OfLeg, given: &[Expr]) -> Compiled {
        let [Expr::Text(id)] = given else {
            self.problem(format!(
                "{name} takes an entry's name, such as {name}(\"CE\")"
            ));
            return NOTHING;
        };
        if !self.picks_options {
            self.problem(format!("{name} is for entries that trade an option"));
            return NOTHING;
        }
        if self.on.is_some() {
            self.problem("a calculation on other candles can't read the account");
            return NOTHING;
        }
        self.known_id(Some(id));
        let known = self.legs.iter().find(|leg| leg.0 == *id && leg.1 == what);
        let column = known.map(|leg| leg.2).unwrap_or_else(|| {
            let column = self.draft.columns.len();
            self.draft.columns.push(Column::Rules);
            self.legs.push((id.clone(), what, column));
            column
        });
        (Code::Column(column), Kind::Number)
    }

    fn call(&mut self, name: &str, given: &[Expr]) -> Compiled {
        if let Some(what) = OfLeg::from_name(name) {
            return self.leg(name, what, given);
        }
        let Some(word) = words::find_call(name) else {
            self.problem(format!("there is no calculation called {name}"));
            return NOTHING;
        };
        let needed = word.inputs.iter().filter(|i| i.default.is_none()).count();
        if given.len() < needed || given.len() > word.inputs.len() {
            let names: Vec<_> = word.inputs.iter().map(|input| input.name).collect();
            self.problem(format!("{name} takes ({})", names.join(", ")));
            return NOTHING;
        }
        let mut changing = Vec::new();
        let mut fixed = Vec::new();
        let mut kinds = Vec::new();
        let mut list = None;
        let before = self.problems.len();
        for (index, input) in word.inputs.iter().enumerate() {
            let Some(expr) = given.get(index) else {
                fixed.push(input.default.unwrap_or(f64::NAN));
                continue;
            };
            let part = format!("call/inputs/{index}");
            let wanted = match input.takes {
                Takes::Any | Takes::List | Takes::Entry => Kind::Unknown,
                Takes::Truth => Kind::Truth,
                Takes::Number | Takes::Period | Takes::Fixed => Kind::Number,
            };
            match input.takes {
                // Only what is read of an option takes one.
                Takes::Entry => {}
                Takes::List => list = self.within(&part, 3, |c| c.list(expr)),
                Takes::Period | Takes::Fixed => {
                    let code = self.inner_wanted(&part, 3, expr, wanted);
                    let number = code.fixed().and_then(Value::number);
                    let period = number
                        .is_some_and(|n| n.fract() == 0.0 && (1.0..=MAX_BACK as f64).contains(&n));
                    if input.takes == Takes::Period && !period {
                        self.problem(format!(
                            "{name}'s {} must be a whole number from 1 to {MAX_BACK} that stays the same",
                            input.name
                        ));
                    } else if number.is_none() {
                        self.problem(format!(
                            "{name}'s {} must be a number that stays the same",
                            input.name
                        ));
                    }
                    fixed.push(number.unwrap_or(f64::NAN));
                }
                Takes::Number | Takes::Truth | Takes::Any => {
                    let (code, kind) = self.inner(&part, 3, expr);
                    if !kind.fits(wanted) {
                        self.problem(format!(
                            "{name}'s {} needs {}, not {}",
                            input.name,
                            wanted.name(),
                            kind.name()
                        ));
                    }
                    changing.push(code);
                    kinds.push(kind);
                }
            }
        }
        if self.problems.len() > before {
            return (Code::Fixed(Value::Missing), word.gives);
        }
        if let Some((asked, (list, kind))) = OfList::from_name(name).zip(list) {
            return self.ask_list(name, asked, list, kind, changing.pop().zip(kinds.pop()));
        }
        if let Some((key, output, engine)) = series::engine(name, &fixed, self.ema_start) {
            return match engine {
                Ok(engine) => (
                    self.series(key, output, engine, changing, fixed),
                    word.gives,
                ),
                Err(error) => {
                    self.problem(format!("{name} can't use these numbers ({})", error.code()));
                    NOTHING
                }
            };
        }
        if let Some(function) = Function::from_name(name) {
            let mut kind = word.gives;
            if function == Function::OrElse {
                if !kinds[0].fits(kinds[1]) {
                    self.problem("both values must be of the same kind");
                }
                kind = known(kinds[0], kinds[1]);
            }
            return (Code::Function(function, changing), kind);
        }
        self.against_earlier(name, changing, &fixed, word.gives)
    }

    /// The list an expression names.
    fn list(&mut self, expr: &Expr) -> Option<(ListAt, Kind)> {
        if let Expr::Name(name) = expr {
            return self.list_called(name);
        }
        self.problem("this needs the name of a list");
        None
    }

    fn list_called(&mut self, name: &str) -> Option<(ListAt, Kind)> {
        if let Some((Named::List(list), kind)) = self.names.get(name) {
            return Some((*list, *kind));
        }
        self.problem(format!("there is no list called {name}"));
        None
    }

    fn ask_list(
        &mut self,
        name: &str,
        asked: OfList,
        list: ListAt,
        of: Kind,
        input: Option<Compiled>,
    ) -> Compiled {
        let gives = match asked {
            OfList::Item => of,
            OfList::Size => Kind::Number,
            OfList::Find => {
                if let Some((_, kind)) = input
                    && !kind.fits(of)
                {
                    self.problem(format!(
                        "the list holds {} each, not {}",
                        of.name(),
                        kind.name()
                    ));
                }
                Kind::Number
            }
            _ => {
                if of != Kind::Number {
                    self.problem(format!("{name} needs a list of numbers"));
                }
                Kind::Number
            }
        };
        let input = input.map(|(code, _)| Box::new(code));
        (Code::List(asked, list, input), gives)
    }

    /// Calculations that compare a value with itself on an earlier candle.
    /// These work on anything, not only on prices.
    fn against_earlier(
        &mut self,
        name: &str,
        mut inputs: Vec<Code>,
        fixed: &[f64],
        gives: Kind,
    ) -> Compiled {
        if inputs.iter().any(|code| self.only_now(code)) {
            return NOTHING;
        }
        let way = match name {
            "crosses_above" => Cross::Above,
            "crosses_below" => Cross::Below,
            "crosses" => Cross::Either,
            _ => {
                // Checked to be a whole number up to MAX_BACK.
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let by = fixed.first().map_or(1, |by| *by as usize);
                return (Code::Change(Box::new(inputs.remove(0)), by), gives);
            }
        };
        let b = inputs.remove(1);
        let a = inputs.remove(0);
        (Code::Cross(way, Box::new([a, b])), gives)
    }

    /// The column of a built-in calculation, shared when it is already there.
    fn series(
        &mut self,
        key: &'static str,
        output: usize,
        engine: Engine,
        inputs: Vec<Code>,
        fixed: Vec<f64>,
    ) -> Code {
        if !inputs.iter().all(|code| self.is_prices(code)) {
            self.problem(
                "a calculation over several candles can only read prices, settings and calculations, not values the rules change",
            );
            return NOTHING.0;
        }
        for known in &self.draft.series {
            if known.key == key && known.inputs == inputs && known.fixed == fixed {
                return Code::Column(known.column + output);
            }
        }
        if self.draft.series.len() == MAX_SERIES {
            self.problem(format!("use at most {MAX_SERIES} built-in calculations"));
            return NOTHING.0;
        }
        for input in &inputs {
            self.draft.reach = self.draft.reach.max(input.reach());
        }
        let column = self.draft.columns.len();
        self.draft.columns.resize(column + OUTPUTS, Column::Prices);
        self.draft
            .prepare
            .push(Prepare::Series(self.draft.series.len()));
        self.draft.series.push(Series {
            engine,
            inputs,
            column,
            key,
            fixed,
        });
        Code::Column(column + output)
    }

    fn block(&mut self, steps: &[Step], repeats: usize) -> Vec<Do> {
        let mut done = Vec::with_capacity(steps.len());
        for (index, step) in steps.iter().enumerate() {
            self.steps += 1;
            if self.steps == MAX_STEPS + 1 {
                self.problem(format!("use at most {MAX_STEPS} steps"));
            }
            if self.steps > MAX_STEPS {
                break;
            }
            let last = index + 1 == steps.len();
            let step = self.within(&index, 2, |c| {
                c.comment(step.comment.as_ref());
                c.within(&"action", 0, |c| c.action(step, last, repeats))
            });
            done.extend(step);
        }
        done
    }

    fn action(&mut self, step: &Step, last: bool, repeats: usize) -> Option<Do> {
        Some(match &step.action {
            Action::Note(text) => {
                self.comment(Some(text));
                if !last || step.comment.is_some() {
                    self.problem(
                        "a note goes at the end of a block; make it the next step's comment",
                    );
                }
                return None;
            }
            Action::NotConverted { source, reason } => {
                self.text(source, "the line");
                self.text(reason, "the reason");
                self.not_converted.push(Problem {
                    place: self.place(),
                    message: format!("this line was not converted: {source} ({reason})"),
                });
                return None;
            }
            Action::Set { name, value } => self.set(name, value),
            Action::Change { list, how } => self.within(&"change", 1, |c| {
                let (list, kind) = c.list_called(list)?;
                let edit = c.within(&"how", 1, |c| c.edit(how, kind))?;
                Some(Do::Change(list.index, edit))
            })?,
            Action::If {
                when,
                then,
                otherwise_if,
                otherwise,
            } => self.within(&"if", 1, |c| {
                let mut branches = vec![(
                    c.wanted("when", when, Kind::Truth),
                    c.within(&"do", 1, |c| c.block(then, repeats)),
                )];
                c.within(&"otherwise_if", 1, |c| {
                    for (index, branch) in otherwise_if.iter().enumerate() {
                        c.within(&index, 1, |c| {
                            c.comment(branch.comment.as_ref());
                            let when = c.wanted("when", &branch.when, Kind::Truth);
                            let then = c.within(&"do", 1, |c| c.block(&branch.then, repeats));
                            branches.push((when, then));
                        });
                    }
                });
                let otherwise = c.within(&"otherwise", 1, |c| c.block(otherwise, repeats));
                Some(Do::If(branches, otherwise))
            })?,
            Action::Repeat {
                counter,
                from,
                to,
                body,
            } => self.within(&"repeat", 1, |c| {
                let from = c.wanted("from", from, Kind::Number);
                let to = c.wanted("to", to, Kind::Number);
                let column = c.column(Column::Counter);
                // A counter's name lasts for its repeat, so two repeats in a
                // row may both use `i`.
                c.name(counter, Named::Counter(column), Kind::Number);
                let body = c.within(&"do", 1, |c| c.block(body, repeats + 1));
                if c.names
                    .get(counter)
                    .is_some_and(|(n, _)| *n == Named::Counter(column))
                {
                    c.names.remove(counter);
                }
                Some(Do::Repeat {
                    counter: column,
                    from,
                    to,
                    body,
                })
            })?,
            Action::Leave => {
                if repeats == 0 {
                    self.problem("there is no repeat to leave here");
                }
                Do::Leave
            }
            Action::Enter(entry) => {
                let entry = self.within(&"enter", 1, |c| Some(c.entry(entry)))?;
                Do::Enter(Box::new(entry))
            }
            Action::Protect {
                id,
                name,
                part,
                protection,
            } => self.within(&"protect", 1, |c| {
                c.known_id(id.as_ref());
                if let Some(name) = name {
                    c.short_name(name, "exit");
                }
                if matches!(part, Some(Part::TotalUnits(_))) {
                    c.problem("only a close can count units in all; use units here");
                }
                let part = part.as_ref().map(|part| c.part(part));
                if protection.is_empty() {
                    c.problem("give a stop, a target or a trailing stop");
                }
                let exits = c.within(&"protection", 1, |c| c.protection(protection));
                Some(Do::Protect {
                    id: id.clone(),
                    name: name.clone(),
                    part,
                    exits,
                })
            })?,
            Action::Close { id, part } => self.within(&"close", 1, |c| {
                c.known_id(id.as_ref());
                let part = part.as_ref().map(|part| c.part(part));
                Some(Do::Close(id.clone(), part))
            })?,
            Action::Cancel { id } => {
                self.known_id(id.as_ref());
                Do::Cancel(id.clone())
            }
        })
    }

    fn set(&mut self, name: &str, value: &Expr) -> Do {
        self.within(&"set", 1, |c| {
            let (code, kind) = c
                .within(&"value", 0, |c| Some(c.expr(value)))
                .unwrap_or(NOTHING);
            let column = match c.names.get(name).copied() {
                Some((Named::Changing(column), known_kind)) => {
                    if !kind.fits(known_kind) {
                        c.problem(format!(
                            "{name} holds {}, not {}",
                            known_kind.name(),
                            kind.name()
                        ));
                    }
                    if known_kind == Kind::Unknown {
                        c.names
                            .insert(name.to_owned(), (Named::Changing(column), kind));
                    }
                    column
                }
                Some(_) => {
                    c.problem(format!("{name} can't be changed by the rules"));
                    0
                }
                None => {
                    let column = c.column(Column::Rules);
                    c.name(name, Named::Changing(column), kind);
                    column
                }
            };
            Some(Do::Set(column, code))
        })
        .unwrap_or(Do::Leave)
    }

    fn edit(&mut self, how: &Change, kind: Kind) -> Option<Edit> {
        let mut at = |part: &str, at: &Expr| self.wanted(part, at, Kind::Number);
        Some(match how {
            Change::Add(value) => Edit::Add(self.wanted("add", value, kind)),
            Change::Insert { at: place, value } => {
                let place = at("insert/at", place);
                Edit::Insert(place, self.wanted("insert/value", value, kind))
            }
            Change::Replace { at: place, value } => {
                let place = at("replace/at", place);
                Edit::Replace(place, self.wanted("replace/value", value, kind))
            }
            Change::Remove(place) => Edit::Remove(at("remove", place)),
            Change::Clear => Edit::Clear,
            Change::Fill { times, value } => {
                let times = at("fill/times", times);
                Edit::Fill(times, self.wanted("fill/value", value, kind))
            }
            Change::Copy { of, from, to } => {
                let from = at("copy/from", from);
                let to = to.as_ref().map(|to| at("copy/to", to));
                let (other, other_kind) = self.list_called(of)?;
                if other_kind != kind {
                    self.problem("both lists must hold the same kind of value");
                }
                Edit::Copy(other.index, from, to)
            }
            Change::Sort { down } => {
                if !matches!(kind, Kind::Number | Kind::Clock) {
                    self.problem("only numbers and times can be put in order");
                }
                Edit::Sort(*down)
            }
            Change::Reverse => Edit::Reverse,
        })
    }

    fn known_id(&mut self, id: Option<&String>) {
        if let Some(id) = id
            && self.all_converted
            && !self.entry_ids.contains(id)
        {
            self.problem(format!("no entry is called {id:?}"));
        }
    }

    fn short_name(&mut self, name: &str, of: &str) {
        self.text(name, &format!("the {of}'s name"));
        if name.is_empty() || name.chars().count() > 100 {
            self.problem(format!("give the {of} a name of up to 100 characters"));
        }
    }

    fn part(&mut self, part: &Part) -> PartOf {
        let (share, place, expr) = match part {
            Part::Percent(expr) => (Share::Percent, "part/percent", expr),
            Part::Units(expr) => (Share::Units, "part/units", expr),
            Part::Lots(expr) => (Share::Lots, "part/lots", expr),
            Part::TotalUnits(expr) => (Share::TotalUnits, "part/total_units", expr),
        };
        (share, self.wanted(place, expr, Kind::Number))
    }

    fn entry(&mut self, entry: &Entry) -> Enter {
        let id = entry_id(entry);
        self.short_name(&id, "entry");
        if let Some(group) = &entry.group {
            self.short_name(group, "group");
        }
        let (unit, part, size) = match &entry.size {
            Size::Lots(size) => (Unit::Lots, "size/lots", size),
            Size::Units(size) => (Unit::Units, "size/units", size),
            Size::Money(size) => (Unit::Money, "size/money", size),
            Size::EquityPercent(size) => (Unit::EquityPercent, "size/equity_percent", size),
        };
        let size = self.wanted(part, size, Kind::Number);
        let price = |c: &mut Self, part: &str, expr: &Option<Expr>| {
            expr.as_ref().map(|expr| c.wanted(part, expr, Kind::Number))
        };
        let option = entry.option.as_ref().map(|option| {
            if entry.group.is_some() {
                self.problem("an entry that trades an option can't be in a group");
            }
            if matches!(unit, Unit::Money | Unit::EquityPercent) {
                self.problem("give the size of an option in lots or units");
            }
            let strikes = self.wanted("option/strikes", &option.strikes, Kind::Number);
            (option.right, strikes, option.expiry)
        });
        if option.is_none() && self.picks_options {
            self.problem(
                "its other entries trade options, and a strategy trades either those or its own instrument; give this one an option too",
            );
        }
        let limit = price(self, "limit", &entry.limit);
        let trigger = price(self, "trigger", &entry.trigger);
        let exits = if entry.protection.is_empty() {
            self.default_exits.clone()
        } else {
            self.within(&"protection", 1, |c| c.protection(&entry.protection))
        };
        Enter {
            id,
            group: entry.group.clone(),
            side: entry.side,
            unit,
            size,
            limit,
            trigger,
            exits,
            option,
        }
    }

    fn protection(&mut self, protection: &Protection) -> Protect {
        let level = |c: &mut Self, part: &str, level: &Level| {
            c.within(&part, 1, |c| Some(c.level(level)))
                .unwrap_or((Measure::Points, NOTHING.0))
        };
        let stop = protection.stop.as_ref().map(|l| level(self, "stop", l));
        let target = protection.target.as_ref().map(|l| level(self, "target", l));
        let trail = protection.trail.as_ref().map(|Trail { by, after }| {
            if matches!(by, Level::Price(_)) {
                self.problem("a trailing stop follows by points or percent, not at a price");
            }
            (
                level(self, "trail/by", by),
                after.as_ref().map(|l| level(self, "trail/after", l)),
            )
        });
        Protect {
            stop,
            target,
            trail,
        }
    }

    fn level(&mut self, level: &Level) -> Placed {
        let (measure, part, expr) = match level {
            Level::Points(expr) => (Measure::Points, "points", expr),
            Level::Percent(expr) => (Measure::Percent, "percent", expr),
            Level::Price(expr) => (Measure::Price, "price", expr),
        };
        (measure, self.wanted(part, expr, Kind::Number))
    }
}

const fn known(a: Kind, b: Kind) -> Kind {
    if matches!(a, Kind::Unknown) { b } else { a }
}

/// An entry's name: its own, or `buy` or `sell`.
fn entry_id(entry: &Entry) -> String {
    entry
        .id
        .clone()
        .unwrap_or_else(|| entry.side.code().to_owned())
}

/// Adds the entries' names, and answers whether every line was converted. One
/// that was not may have placed an entry.
fn collect_entry_ids(steps: &[Step], ids: &mut Vec<String>) -> bool {
    // Blocks nested past the limit are refused when they are checked; this
    // stops short of them so a hostile file can't use up the stack.
    fn walk(steps: &[Step], ids: &mut Vec<String>, depth: usize) -> bool {
        if depth > MAX_LEVELS {
            return true;
        }
        let mut whole = true;
        for step in steps {
            match &step.action {
                Action::Enter(entry) => {
                    let id = entry_id(entry);
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
                Action::If {
                    then,
                    otherwise_if,
                    otherwise,
                    ..
                } => {
                    whole &= walk(then, ids, depth + 1);
                    for branch in otherwise_if {
                        whole &= walk(&branch.then, ids, depth + 1);
                    }
                    whole &= walk(otherwise, ids, depth + 1);
                }
                Action::Repeat { body, .. } => whole &= walk(body, ids, depth + 1),
                Action::NotConverted { .. } => whole = false,
                _ => {}
            }
        }
        whole
    }
    walk(steps, ids, 0)
}
