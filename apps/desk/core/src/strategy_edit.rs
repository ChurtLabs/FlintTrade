//! Editing one strategy as blocks and as code, side by side.
//!
//! Both are views of one [`StrategyFile`]. A change to a block writes the
//! code again; code that reads well gives the blocks. While the code has a
//! mistake the blocks keep the last strategy that had none, and take no
//! changes, so nothing typed is lost to them.
//!
//! Nothing here saves, starts or tests a strategy.

use flinttrade_strategy::StrategyFile;
use flinttrade_strategy::code::{self, Lines, Mistake};
use flinttrade_strategy::file::{
    Action, Branch, Calculation, CandleSize, Change, Clock, CompareOp, EmaStart, Entry, Expiry,
    Expr, FillTime, Holding, InstrumentRef, Item, Larger, Level, List, OptionPick, Part, PricePath,
    Protection, Remembered, Reversal, Right, Setting, SettingKind, Side, Size, Step, SymbolRef,
    Trail,
};
use flinttrade_strategy::words::{ACCOUNT_WORDS, CALL_WORDS, CANDLE_WORDS};
use flinttrade_view::words::strategy_editor as w;

/// Where the parts that are not a list's item are.
pub mod place {
    /// The name, candle and holding.
    pub const ABOUT: &str = "/prices";
    /// The exits for every entry.
    pub const EXITS: &str = "/exits";
    /// How a test fills.
    pub const TEST: &str = "/test";
    /// The rules as a whole.
    pub const RULES: &str = "/rules";
}

/// The most changes kept to take back.
const MOST_KEPT: usize = 200;

/// What the last change was, so that a run of typing is taken back at once.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Touch {
    Code,
    Box(String, String),
    Other,
}

/// A strategy being edited.
#[derive(Debug, Clone)]
pub struct Draft {
    /// The last strategy without a mistake.
    file: StrategyFile,
    /// The lines of [`Self::code`], while it has no mistake.
    lines: Lines,
    code: String,
    mistakes: Vec<Mistake>,
    /// The code of the version saved.
    saved: String,
    past: Vec<String>,
    next: Vec<String>,
    last: Touch,
}

/// One line of the blocks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Row {
    /// Where in the file it is: a JSON pointer. A heading that opens nothing
    /// has none.
    pub place: String,
    /// How far in it stands.
    pub depth: usize,
    /// What it does, in a word or two.
    pub lead: String,
    /// With what.
    pub detail: String,
    /// The person's comment.
    pub comment: Option<String>,
    /// It heads a part of the strategy.
    pub heading: bool,
    /// It stops the strategy from starting.
    pub blocks: bool,
}

/// What a box takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Takes {
    /// Plain text.
    Text,
    /// A value as code, such as `ema(close, 9)`.
    Value,
    /// One of these: what it is saved as and its words.
    Choice(Vec<(&'static str, &'static str)>),
    /// Nothing: it is only shown.
    Nothing,
}

/// One box of the block chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    /// What [`Draft::set`] knows it by.
    pub id: String,
    /// Its label; empty for one beside another.
    pub label: &'static str,
    /// A quiet line under it.
    pub note: Option<&'static str>,
    /// What it takes.
    pub takes: Takes,
    /// What is in it.
    pub value: String,
}

/// Boxes beside each other.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Line {
    /// Left to right.
    pub slots: Vec<Slot>,
    /// What takes the whole line away, for [`Draft::drop_condition`].
    pub condition: Option<usize>,
}

/// What can be added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum New {
    /// A setting.
    Setting,
    /// A value from prices.
    Value,
    /// A value the rules keep.
    Kept,
    /// A list the rules keep.
    List,
    /// A question.
    If,
    /// A further question of the one chosen.
    ElseIf,
    /// What to do when none is true.
    Else,
    /// An entry.
    Buy,
    /// An entry the other way.
    Sell,
    /// New exits.
    Protect,
    /// A close.
    Close,
    /// A cancel.
    Cancel,
    /// A value to give.
    Set,
    /// A change to a list.
    Change,
}

impl New {
    /// What always can be, in the order shown.
    pub const ALWAYS: [Self; 12] = [
        Self::If,
        Self::Buy,
        Self::Sell,
        Self::Close,
        Self::Protect,
        Self::Cancel,
        Self::Set,
        Self::Change,
        Self::Setting,
        Self::Value,
        Self::Kept,
        Self::List,
    ];

    /// Its words.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Setting => w::ADD_SETTING,
            Self::Value => w::ADD_VALUE,
            Self::Kept => w::ADD_KEPT,
            Self::If => w::ADD_IF,
            Self::ElseIf => w::ADD_ELSE_IF,
            Self::Else => w::ADD_ELSE,
            Self::Buy => w::BUY,
            Self::Sell => w::SELL,
            Self::Protect => w::ADD_PROTECT,
            Self::Close => w::CLOSE,
            Self::Cancel => w::CANCEL,
            Self::Set => w::ADD_SET,
            Self::List => w::ADD_LIST,
            Self::Change => w::CHANGE_LIST,
        }
    }
}

/// A word that can stand in a value, for the list shown while typing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    /// The word.
    pub name: String,
    /// What is put in: the word, and `(` when it takes inputs.
    pub insert: String,
    /// What it means.
    pub help: String,
}

impl Draft {
    /// Opens `file` as it was saved.
    #[must_use]
    pub fn open(file: &StrategyFile) -> Self {
        let code = code::write(file);
        let (file, lines, mistakes) = match code::read_with_lines(&code) {
            Ok((file, lines)) => (file, lines, Vec::new()),
            Err(mistakes) => (file.clone(), Lines::default(), mistakes),
        };
        Self {
            file,
            lines,
            saved: code.clone(),
            code,
            mistakes,
            past: Vec::new(),
            next: Vec::new(),
            last: Touch::Other,
        }
    }

    /// The last strategy without a mistake.
    #[must_use]
    pub const fn file(&self) -> &StrategyFile {
        &self.file
    }

    /// The code as it stands.
    #[must_use]
    pub fn code(&self) -> &str {
        &self.code
    }

    /// What is wrong in the code.
    #[must_use]
    pub fn mistakes(&self) -> &[Mistake] {
        &self.mistakes
    }

    /// Whether it differs from the version saved.
    #[must_use]
    pub fn changed(&self) -> bool {
        self.code != self.saved
    }

    /// What is to be saved; `None` while the code has a mistake.
    #[must_use]
    pub fn to_save(&self) -> Option<&StrategyFile> {
        self.mistakes.is_empty().then_some(&self.file)
    }

    /// `file` was saved. Changes made since stay changes.
    pub fn was_saved(&mut self, file: &StrategyFile) {
        self.saved = code::write(file);
        if self.mistakes.is_empty() && self.file == *file {
            // Only spacing can differ from what was written.
            self.saved.clone_from(&self.code);
        }
    }

    /// The part written on line `line` of the code, from 1.
    #[must_use]
    pub fn place_at(&self, line: usize) -> Option<&str> {
        self.lines.at(line)
    }

    /// The line `place` is written on, from 1.
    #[must_use]
    pub fn line_of(&self, place: &str) -> Option<usize> {
        self.lines.of(place)
    }

    fn remember(&mut self, touch: Touch) {
        let goes_on = self.last == touch && touch != Touch::Other && !self.past.is_empty();
        if !goes_on {
            self.past.push(self.code.clone());
            if self.past.len() > MOST_KEPT {
                self.past.remove(0);
            }
        }
        self.next.clear();
        self.last = touch;
    }

    fn take(&mut self, code: String) {
        match code::read_with_lines(&code) {
            Ok((file, lines)) => {
                self.file = file;
                self.lines = lines;
                self.mistakes.clear();
            }
            Err(mistakes) => {
                self.lines = Lines::default();
                self.mistakes = mistakes;
            }
        }
        self.code = code;
    }

    /// Takes the code as typed.
    pub fn type_code(&mut self, text: String) {
        if text != self.code {
            self.remember(Touch::Code);
            self.take(text);
        }
    }

    /// Puts `file` in place of what is there, as one change.
    pub fn put(&mut self, file: &StrategyFile) {
        let code = code::write(file);
        if code != self.code {
            self.remember(Touch::Other);
            self.take(code);
        }
    }

    /// Whether a change can be taken back.
    #[must_use]
    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    /// Whether one taken back can be made again.
    #[must_use]
    pub fn can_redo(&self) -> bool {
        !self.next.is_empty()
    }

    /// Takes the last change back.
    pub fn undo(&mut self) {
        if let Some(code) = self.past.pop() {
            self.next.push(self.code.clone());
            self.take(code);
            self.last = Touch::Other;
        }
    }

    /// Makes it again.
    pub fn redo(&mut self) {
        if let Some(code) = self.next.pop() {
            self.past.push(self.code.clone());
            self.take(code);
            self.last = Touch::Other;
        }
    }

    /// Changes the file with `change`, if what comes out has no mistake.
    fn change<T>(
        &mut self,
        touch: Touch,
        change: impl FnOnce(&mut StrategyFile) -> Result<T, String>,
    ) -> Result<T, String> {
        if !self.mistakes.is_empty() {
            return Err(w::FIX_CODE.to_owned());
        }
        let mut file = self.file.clone();
        let done = change(&mut file)?;
        let code = code::write(&file);
        if code == self.code {
            return Ok(done);
        }
        match code::read_with_lines(&code) {
            Ok((file, lines)) => {
                self.remember(touch);
                self.file = file;
                self.lines = lines;
                self.code = code;
                Ok(done)
            }
            Err(mistakes) => Err(mistakes
                .into_iter()
                .next()
                .map(|mistake| mistake.message)
                .unwrap_or_default()),
        }
    }

    /// Puts `text` in box `slot` of the block at `place`.
    ///
    /// # Errors
    ///
    /// What is wrong with it, in plain words; nothing has changed.
    pub fn set(&mut self, place: &str, slot: &str, text: &str) -> Result<(), String> {
        let touch = Touch::Box(place.to_owned(), slot.to_owned());
        self.change(touch, |file| set(file, place, slot, text))
    }

    /// Adds `new` where it belongs: a rule goes inside the block chosen, or
    /// after it, and at the end when none is. Gives its place.
    ///
    /// # Errors
    ///
    /// Why it can't be; nothing has changed.
    pub fn add(&mut self, new: New, chosen: Option<&str>) -> Result<String, String> {
        self.change(Touch::Other, |file| add(file, new, chosen.unwrap_or("")))
    }

    /// Adds a condition to the question at `place`.
    ///
    /// # Errors
    ///
    /// Why it can't be; nothing has changed.
    pub fn add_condition(&mut self, place: &str) -> Result<(), String> {
        self.change(Touch::Other, |file| {
            let when = question(file, place).ok_or_else(gone)?;
            let (any, mut parts) = conditions(when);
            parts.push(compare(CompareOp::Above, "close", "open"));
            *when = join(any, parts);
            Ok(())
        })
    }

    /// Takes condition `index` from the question at `place`.
    ///
    /// # Errors
    ///
    /// Why it can't be; nothing has changed.
    pub fn drop_condition(&mut self, place: &str, index: usize) -> Result<(), String> {
        self.change(Touch::Other, |file| {
            let when = question(file, place).ok_or_else(gone)?;
            let (any, mut parts) = conditions(when);
            if parts.len() < 2 || index >= parts.len() {
                return Err(gone());
            }
            parts.remove(index);
            *when = join(any, parts);
            Ok(())
        })
    }

    /// Whether the block at `place` can be taken away.
    #[must_use]
    pub fn can_remove(&self, place: &str) -> bool {
        let mut file = self.file.clone();
        remove(&mut file, place).is_ok()
    }

    /// Takes the block at `place` away, with what is inside it.
    ///
    /// # Errors
    ///
    /// Why it can't be, such as a value still used; nothing has changed.
    pub fn remove(&mut self, place: &str) -> Result<(), String> {
        self.change(Touch::Other, |file| remove(file, place))
    }

    /// Where the block at `place` goes when moved by one; `None` at the end
    /// of its list.
    #[must_use]
    pub fn beside(&self, place: &str, up: bool) -> Option<String> {
        let (list, index) = place.rsplit_once('/')?;
        let index: usize = index.parse().ok()?;
        let to = if up { index.checked_sub(1)? } else { index + 1 };
        let beside = format!("{list}/{to}");
        let is_there = match list {
            "/settings" => to < self.file.settings.len(),
            "/calculations" => to < self.file.calculations.len(),
            "/remembered" => to < self.file.remembered.len(),
            _ => {
                step(&self.file, &beside).is_some_and(|s| !matches!(s.action, Action::Note(_)))
                    && step(&self.file, place).is_some_and(|s| !matches!(s.action, Action::Note(_)))
            }
        };
        is_there.then_some(beside)
    }

    /// Moves the block at `place` past the one beside it. Gives its new
    /// place.
    ///
    /// # Errors
    ///
    /// Why it can't be, such as a value used before it is worked out;
    /// nothing has changed.
    pub fn shift(&mut self, place: &str, up: bool) -> Result<String, String> {
        let to = self.beside(place, up).ok_or_else(gone)?;
        let number = |place: &str| {
            place
                .rsplit_once('/')
                .and_then(|(_, index)| index.parse::<usize>().ok())
        };
        let (Some(a), Some(b)) = (number(place), number(&to)) else {
            return Err(gone());
        };
        self.change(Touch::Other, |file| {
            match place.rsplit_once('/').map(|(list, _)| list) {
                Some("/settings") => file.settings.swap(a, b),
                Some("/calculations") => file.calculations.swap(a, b),
                Some("/remembered") => file.remembered.swap(a, b),
                Some(list) => steps_mut(file, list).ok_or_else(gone)?.swap(a, b),
                None => return Err(gone()),
            }
            Ok(())
        })?;
        Ok(to)
    }

    /// Whether something is at `place`.
    #[must_use]
    pub fn has(&self, place: &str) -> bool {
        self.rows().iter().any(|row| row.place == place)
    }

    /// What else can be added at `place`.
    #[must_use]
    pub fn also(&self, place: &str) -> Vec<New> {
        let owner = place.split("/action/if/otherwise").next().unwrap_or(place);
        match step(&self.file, owner).map(|step| &step.action) {
            Some(Action::If { otherwise, .. }) if owner == place || !has_step(place, owner) => {
                let mut also = vec![New::ElseIf];
                if otherwise.is_empty() {
                    also.push(New::Else);
                }
                also
            }
            _ => Vec::new(),
        }
    }

    /// Every word a value may use, the strategy's own first.
    #[must_use]
    pub fn known(&self) -> Vec<Known> {
        let own = |name: &str, help: &str| Known {
            name: name.to_owned(),
            insert: name.to_owned(),
            help: help.to_owned(),
        };
        let mut known = Vec::new();
        for setting in &self.file.settings {
            let help = setting.label.as_deref().unwrap_or(w::ADD_SETTING);
            known.push(own(&setting.name, help));
        }
        for value in &self.file.calculations {
            known.push(own(&value.name, &code::write_value(&value.value)));
        }
        for kept in &self.file.remembered {
            known.push(own(&kept.name, w::ADD_KEPT));
        }
        for list in &self.file.lists {
            known.push(own(&list.name, w::ADD_LIST));
        }
        known.extend(
            CANDLE_WORDS
                .iter()
                .chain(ACCOUNT_WORDS)
                .map(|word| own(word.name, word.help)),
        );
        known.extend(CALL_WORDS.iter().map(|word| {
            let inputs: Vec<&str> = word.inputs.iter().map(|input| input.name).collect();
            Known {
                name: word.name.to_owned(),
                insert: format!("{}(", word.name),
                help: format!("({}) {}", inputs.join(", "), word.help),
            }
        }));
        known
    }

    /// Every word the code may use: [`Self::known`]'s and those that start a
    /// line.
    #[must_use]
    pub fn known_in_code(&self) -> Vec<Known> {
        let mut known = self.known();
        known.extend(w::STATEMENTS.iter().map(|(name, help)| Known {
            name: (*name).to_owned(),
            insert: format!("{name}("),
            help: (*help).to_owned(),
        }));
        known
    }

    /// The strategy as blocks, top to bottom.
    #[must_use]
    pub fn rows(&self) -> Vec<Row> {
        rows(&self.file)
    }

    /// The boxes of the block at `place`; empty when nothing is there.
    #[must_use]
    pub fn boxes(&self, place: &str) -> Vec<Line> {
        boxes(&self.file, place)
    }
}

/// Whether `place` is a step inside `owner`, and not a part of `owner`.
fn has_step(place: &str, owner: &str) -> bool {
    let inside = &place[owner.len()..];
    inside.contains("/do/")
        || inside
            .strip_prefix("/action/if/otherwise/")
            .is_some_and(|rest| !rest.is_empty())
}

fn gone() -> String {
    // Only a press that came after the block went; the page is drawn again.
    String::new()
}

// Finding a block.

/// One of an `if`'s parts, or a step, from its pointer.
fn step<'a>(file: &'a StrategyFile, place: &str) -> Option<&'a Step> {
    let (list, index) = place.rsplit_once('/')?;
    steps(file, list)?.get(index.parse::<usize>().ok()?)
}

fn steps<'a>(file: &'a StrategyFile, list: &str) -> Option<&'a Vec<Step>> {
    let mut parts = list.strip_prefix("/rules")?.split('/').skip(1);
    let mut steps = &file.rules;
    while let Some(index) = parts.next() {
        let step = steps.get(index.parse::<usize>().ok()?)?;
        if parts.next()? != "action" {
            return None;
        }
        steps = match (&step.action, parts.next()?, parts.next()?) {
            (Action::If { then, .. }, "if", "do") => then,
            (Action::If { otherwise, .. }, "if", "otherwise") => otherwise,
            (Action::If { otherwise_if, .. }, "if", "otherwise_if") => {
                let branch = otherwise_if.get(parts.next()?.parse::<usize>().ok()?)?;
                if parts.next()? != "do" {
                    return None;
                }
                &branch.then
            }
            (Action::Repeat { body, .. }, "repeat", "do") => body,
            _ => return None,
        };
    }
    Some(steps)
}

fn steps_mut<'a>(file: &'a mut StrategyFile, list: &str) -> Option<&'a mut Vec<Step>> {
    let mut parts = list.strip_prefix("/rules")?.split('/').skip(1);
    let mut steps = &mut file.rules;
    while let Some(index) = parts.next() {
        let step = steps.get_mut(index.parse::<usize>().ok()?)?;
        if parts.next()? != "action" {
            return None;
        }
        steps = match (&mut step.action, parts.next()?, parts.next()?) {
            (Action::If { then, .. }, "if", "do") => then,
            (Action::If { otherwise, .. }, "if", "otherwise") => otherwise,
            (Action::If { otherwise_if, .. }, "if", "otherwise_if") => {
                let branch = otherwise_if.get_mut(parts.next()?.parse::<usize>().ok()?)?;
                if parts.next()? != "do" {
                    return None;
                }
                &mut branch.then
            }
            (Action::Repeat { body, .. }, "repeat", "do") => body,
            _ => return None,
        };
    }
    Some(steps)
}

fn step_mut<'a>(file: &'a mut StrategyFile, place: &str) -> Option<&'a mut Step> {
    let (list, index) = place.rsplit_once('/')?;
    steps_mut(file, list)?.get_mut(index.parse::<usize>().ok()?)
}

/// The owner and number of a further question's pointer.
fn branch_of(place: &str) -> Option<(&str, usize)> {
    let (owner, index) = place.rsplit_once("/action/if/otherwise_if/")?;
    Some((owner, index.parse().ok()?))
}

fn branch<'a>(file: &'a StrategyFile, place: &str) -> Option<&'a Branch> {
    let (owner, index) = branch_of(place)?;
    match &step(file, owner)?.action {
        Action::If { otherwise_if, .. } => otherwise_if.get(index),
        _ => None,
    }
}

fn branch_mut<'a>(file: &'a mut StrategyFile, place: &str) -> Option<&'a mut Branch> {
    let (owner, index) = branch_of(place)?;
    match &mut step_mut(file, owner)?.action {
        Action::If { otherwise_if, .. } => otherwise_if.get_mut(index),
        _ => None,
    }
}

/// The question at `place`.
fn question<'a>(file: &'a mut StrategyFile, place: &str) -> Option<&'a mut Expr> {
    if branch_of(place).is_some() {
        return branch_mut(file, place).map(|branch| &mut branch.when);
    }
    match &mut step_mut(file, place)?.action {
        Action::If { when, .. } => Some(when),
        _ => None,
    }
}

/// The number of an item of `list`.
fn item(place: &str, list: &str) -> Option<usize> {
    place
        .strip_prefix(list)?
        .strip_prefix('/')?
        .parse::<usize>()
        .ok()
}

// Conditions.

fn compare(op: CompareOp, left: &str, right: &str) -> Expr {
    Expr::Compare {
        op,
        left: Box::new(Expr::Name(left.to_owned())),
        right: Box::new(Expr::Name(right.to_owned())),
    }
}

/// Whether one is enough, and the conditions.
fn conditions(when: &Expr) -> (bool, Vec<Expr>) {
    match when {
        Expr::All(parts) => (false, parts.clone()),
        Expr::Any(parts) => (true, parts.clone()),
        one => (false, vec![one.clone()]),
    }
}

fn join(any: bool, mut parts: Vec<Expr>) -> Expr {
    match (parts.len(), any) {
        (1, _) => parts.remove(0),
        (_, true) => Expr::Any(parts),
        (_, false) => Expr::All(parts),
    }
}

/// How a condition is asked, and what it is saved as here.
const OPS: [(&str, &str); 10] = [
    (">", w::ABOVE),
    (">=", w::AT_LEAST),
    ("<", w::BELOW),
    ("<=", w::AT_MOST),
    ("==", w::EQUAL),
    ("!=", w::NOT_EQUAL),
    ("crosses_above", w::CROSSES_ABOVE),
    ("crosses_below", w::CROSSES_BELOW),
    ("true", w::IS_TRUE),
    ("false", w::IS_FALSE),
];

/// A condition as its left value, how it is asked and its right value, if it
/// has one.
fn split(condition: &Expr) -> (Expr, &'static str, Option<Expr>) {
    match condition {
        Expr::Compare { op, left, right } => ((**left).clone(), op.code(), Some((**right).clone())),
        Expr::Call { name, inputs } if inputs.len() == 2 => {
            match OPS[6..8].iter().find(|(code, _)| code == name) {
                Some((code, _)) => (inputs[0].clone(), code, Some(inputs[1].clone())),
                None => (condition.clone(), "true", None),
            }
        }
        Expr::Not(inner) => ((**inner).clone(), "false", None),
        other => (other.clone(), "true", None),
    }
}

fn unsplit(left: Expr, op: &str, right: Option<Expr>) -> Expr {
    let right = || right.unwrap_or(Expr::Number(0.0));
    if let Some(op) = CompareOp::from_code(op) {
        return Expr::Compare {
            op,
            left: Box::new(left),
            right: Box::new(right()),
        };
    }
    match op {
        "crosses_above" | "crosses_below" => Expr::Call {
            name: op.to_owned(),
            inputs: vec![left, right()],
        },
        "false" => Expr::Not(Box::new(left)),
        _ => left,
    }
}

/// A question in plain words.
fn condition_words(when: &Expr) -> String {
    fn part(expr: &Expr) -> String {
        match expr {
            Expr::All(_) | Expr::Any(_) => format!("({})", condition_words(expr)),
            _ => condition_words(expr),
        }
    }
    let joined = |parts: &[Expr], word: &str| {
        let parts: Vec<String> = parts.iter().map(part).collect();
        parts.join(&format!(" {word} "))
    };
    match when {
        Expr::All(parts) => joined(parts, w::AND),
        Expr::Any(parts) => joined(parts, w::OR),
        Expr::Not(inner) => format!("{} {}", w::NOT, part(inner)),
        _ => {
            let (left, op, right) = split(when);
            let left = code::write_value(&left);
            match (right, OPS.iter().find(|(code, _)| *code == op)) {
                (Some(right), Some((_, words))) => {
                    format!("{left} {words} {}", code::write_value(&right))
                }
                _ => left,
            }
        }
    }
}

// The blocks.

fn rows(file: &StrategyFile) -> Vec<Row> {
    let heading = |place: &str, lead: &str, detail: String| Row {
        place: place.to_owned(),
        lead: lead.to_owned(),
        detail,
        heading: true,
        ..Row::default()
    };
    let named = |place: String, name: &str, detail: String, comment: &Option<String>| Row {
        place,
        depth: 1,
        lead: name.to_owned(),
        detail,
        comment: comment.clone(),
        ..Row::default()
    };
    let holding = match file.prices.holding {
        Holding::Intraday => w::INTRADAY,
        Holding::Overnight => w::OVERNIGHT,
    };
    let mut rows = vec![Row {
        comment: file.comment.clone(),
        ..heading(
            place::ABOUT,
            &file.name,
            format!("{}, {}", file.prices.candle, holding.to_lowercase()),
        )
    }];
    if !file.settings.is_empty() {
        rows.push(heading("", w::SETTINGS, String::new()));
        rows.extend(file.settings.iter().enumerate().map(|(i, s)| {
            named(
                format!("/settings/{i}"),
                &s.name,
                setting_value(&s.kind),
                &s.comment,
            )
        }));
    }
    if !file.calculations.is_empty() {
        rows.push(heading("", w::VALUES, String::new()));
        rows.extend(file.calculations.iter().enumerate().map(|(i, c)| {
            let value = code::write_value(&c.value);
            let detail = match &c.larger {
                Some(Larger {
                    candle,
                    of: Some(of),
                    ..
                }) => format!("{value}, {of} {candle}"),
                Some(larger) => format!("{value}, {}", larger.candle),
                None => value,
            };
            named(format!("/calculations/{i}"), &c.name, detail, &c.comment)
        }));
    }
    if !file.remembered.is_empty() {
        rows.push(heading("", w::KEPT, String::new()));
        rows.extend(file.remembered.iter().enumerate().map(|(i, r)| {
            let detail = code::write_value(&r.start);
            named(format!("/remembered/{i}"), &r.name, detail, &r.comment)
        }));
    }
    if !file.lists.is_empty() {
        rows.push(heading("", w::LISTS, String::new()));
        rows.extend(file.lists.iter().enumerate().map(|(i, list)| {
            let detail = kind_words(&ITEMS, list.of.code());
            named(format!("/lists/{i}"), &list.name, detail, &list.comment)
        }));
    }
    let mut exits = protection_words(&file.exits.protection);
    for (words, clock) in [
        (w::SQUARE_OFF, file.exits.square_off),
        (w::LAST_ENTRY, file.exits.last_entry),
    ] {
        exits.extend(clock.map(|clock| format!("{} {clock}", words.to_lowercase())));
    }
    exits.extend(
        file.exits
            .losing_days
            .as_ref()
            .map(|days| w::after_losing_days(&code::write_value(days))),
    );
    rows.push(Row {
        comment: file.exits.comment.clone(),
        ..heading(
            place::EXITS,
            w::EXITS,
            if exits.is_empty() {
                w::NO_EXITS.to_owned()
            } else {
                exits.join(", ")
            },
        )
    });
    rows.push(Row {
        comment: file.test.comment.clone(),
        ..heading(
            place::TEST,
            w::TEST,
            match file.test.fill {
                FillTime::NextOpen => w::NEXT_OPEN,
                FillTime::SameClose => w::SAME_CLOSE,
            }
            .to_lowercase(),
        )
    });
    rows.push(Row {
        comment: file.rules_comment.clone(),
        ..heading(place::RULES, w::RULES, String::new())
    });
    step_rows(&mut rows, place::RULES, 1, &file.rules);
    if file.rules.is_empty() {
        rows.push(Row {
            depth: 1,
            detail: w::NO_RULES.to_owned(),
            ..Row::default()
        });
    }
    rows
}

fn step_rows(rows: &mut Vec<Row>, list: &str, depth: usize, steps: &[Step]) {
    for (index, step) in steps.iter().enumerate() {
        let place = format!("{list}/{index}");
        let row = |lead: &str, detail: String| Row {
            place: place.clone(),
            depth,
            lead: lead.to_owned(),
            detail,
            comment: step.comment.clone(),
            ..Row::default()
        };
        match &step.action {
            Action::If {
                when,
                then,
                otherwise_if,
                otherwise,
            } => {
                rows.push(row(w::IF, condition_words(when)));
                step_rows(rows, &format!("{place}/action/if/do"), depth + 1, then);
                for (index, branch) in otherwise_if.iter().enumerate() {
                    let place = format!("{place}/action/if/otherwise_if/{index}");
                    step_rows_of_branch(rows, place, depth, branch);
                }
                if !otherwise.is_empty() {
                    let place = format!("{place}/action/if/otherwise");
                    rows.push(Row {
                        place: place.clone(),
                        depth,
                        lead: w::ELSE.to_owned(),
                        ..Row::default()
                    });
                    step_rows(rows, &place, depth + 1, otherwise);
                }
            }
            Action::Repeat {
                counter,
                from,
                to,
                body,
            } => {
                let (from, to) = (code::write_value(from), code::write_value(to));
                rows.push(row(w::REPEAT, format!("{counter}: {from} to {to}")));
                step_rows(rows, &format!("{place}/action/repeat/do"), depth + 1, body);
            }
            Action::Set { name, value } => {
                let value = code::write_value(value);
                rows.push(row(w::SET, format!("{name} = {value}")));
            }
            Action::Change { list, how } => {
                rows.push(row(
                    w::CHANGE_LIST,
                    format!("{list}: {}", change_words(how)),
                ));
            }
            Action::Leave => rows.push(row(w::LEAVE, String::new())),
            Action::Enter(entry) => {
                let lead = match entry.side {
                    Side::Buy => w::BUY,
                    Side::Sell => w::SELL,
                };
                rows.push(row(lead, entry_words(entry)));
            }
            Action::Protect { id, protection, .. } => {
                let mut words = protection_words(protection);
                words.extend(id.clone());
                rows.push(row(w::PROTECT, words.join(", ")));
            }
            Action::Close { id, part } => {
                let mut words = vec![id.clone().unwrap_or_else(|| w::WHOLE_POSITION.to_owned())];
                words.extend(part.as_ref().map(|part| {
                    let (kind, size) = part_of(part);
                    count_words(size, kind, &PARTS)
                }));
                rows.push(row(w::CLOSE, words.join(", ")));
            }
            Action::Cancel { id } => rows.push(row(
                w::CANCEL,
                id.clone().unwrap_or_else(|| w::ALL_WAITING.to_owned()),
            )),
            Action::NotConverted { source, .. } => rows.push(Row {
                blocks: true,
                ..row(w::NOT_CONVERTED, source.clone())
            }),
            Action::Note(text) => rows.push(row(w::NOTE, text.replace('\n', " "))),
        }
    }
}

fn step_rows_of_branch(rows: &mut Vec<Row>, place: String, depth: usize, branch: &Branch) {
    let inside = format!("{place}/do");
    rows.push(Row {
        place,
        depth,
        lead: w::ELSE_IF.to_owned(),
        detail: condition_words(&branch.when),
        comment: branch.comment.clone(),
        ..Row::default()
    });
    step_rows(rows, &inside, depth + 1, &branch.then);
}

fn kind_words(kinds: &[(&'static str, &'static str)], code: &str) -> String {
    kinds
        .iter()
        .find(|(known, _)| *known == code)
        .map(|(_, words)| words.to_lowercase())
        .unwrap_or_default()
}

/// How much, in words: `2 lots`, `1 unit`.
fn count_words(size: &Expr, kind: &str, kinds: &[(&'static str, &'static str)]) -> String {
    let number = code::write_value(size);
    match (number.as_str(), kind) {
        ("1", "lots") => w::ONE_LOT.to_owned(),
        ("1", "units") => w::ONE_UNIT.to_owned(),
        _ => format!("{number} {}", kind_words(kinds, kind)),
    }
}

/// What a list is made to do, in words.
fn change_words(how: &Change) -> String {
    let value = code::write_value;
    match how {
        Change::Add(new) => w::list_add(&value(new)),
        Change::Insert { at, value: new } => w::list_insert(&value(new), &value(at)),
        Change::Replace { at, value: new } => w::list_replace(&value(at), &value(new)),
        Change::Remove(at) => w::list_remove(&value(at)),
        Change::Clear => w::LIST_CLEAR.to_lowercase(),
        Change::Fill { times, value: new } => w::list_fill(&value(new), &value(times)),
        Change::Copy { of, from, to } => {
            w::list_copy(of, &value(from), to.as_ref().map(value).as_deref())
        }
        Change::Sort { down: false } => w::LIST_SORT_UP.to_lowercase(),
        Change::Sort { down: true } => w::LIST_SORT_DOWN.to_lowercase(),
        Change::Reverse => w::LIST_REVERSE.to_lowercase(),
    }
}

fn entry_words(entry: &Entry) -> String {
    let (kind, size) = size_of(&entry.size);
    let mut words = vec![count_words(size, kind, &SIZES)];
    words.extend(entry.option.as_ref().map(|option| {
        w::option(
            option.right == Right::Call,
            &code::write_value(&option.strikes),
            &kind_words(&EXPIRIES, option.expiry.code()),
        )
    }));
    for (name, price) in [(w::LIMIT, &entry.limit), (w::TRIGGER, &entry.trigger)] {
        words.extend(
            price
                .as_ref()
                .map(|price| format!("{} {}", name.to_lowercase(), code::write_value(price))),
        );
    }
    words.extend(protection_words(&entry.protection));
    words.join(", ")
}

fn protection_words(protection: &Protection) -> Vec<String> {
    let level = |name: &str, level: &Level| {
        let (kind, value) = level_of(level);
        let value = code::write_value(value);
        let name = name.to_lowercase();
        match kind {
            "percent" => format!("{name} {value}%"),
            "price" => format!("{name} at {value}"),
            _ => format!("{name} {value} points"),
        }
    };
    let mut words = Vec::new();
    words.extend(protection.stop.as_ref().map(|l| level(w::STOP, l)));
    words.extend(protection.target.as_ref().map(|l| level(w::TARGET, l)));
    words.extend(protection.trail.as_ref().map(|t| level(w::TRAIL, &t.by)));
    words
}

fn setting_value(kind: &SettingKind) -> String {
    match kind {
        SettingKind::Whole { value, .. } => value.to_string(),
        SettingKind::Number { value, .. } => value.to_string(),
        SettingKind::YesNo { value: true } => w::YES.to_owned(),
        SettingKind::YesNo { value: false } => w::NO.to_owned(),
        SettingKind::Choice { value, .. } => value.clone(),
        SettingKind::Clock { value } => value.to_string(),
    }
}

// The boxes.

const SIZES: [(&str, &str); 4] = [
    ("lots", w::LOTS),
    ("units", w::UNITS),
    ("money", w::MONEY),
    ("equity_percent", w::EQUITY),
];
const OPTIONS: [(&str, &str); 3] = [
    ("", w::NO_OPTION),
    (Right::Call.code(), w::CALL),
    (Right::Put.code(), w::PUT),
];
const EXPIRIES: [(&str, &str); 4] = [
    (Expiry::Week.code(), w::THIS_WEEK),
    (Expiry::NextWeek.code(), w::NEXT_WEEK),
    (Expiry::Month.code(), w::THIS_MONTH),
    (Expiry::NextMonth.code(), w::NEXT_MONTH),
];
const ITEMS: [(&str, &str); 4] = [
    (Item::Number.code(), w::NUMBERS),
    (Item::YesNo.code(), w::YES_OR_NO),
    (Item::Word.code(), w::TEXTS),
    (Item::Time.code(), w::TIMES),
];

const CHANGES: [(&str, &str); 10] = [
    ("add", w::LIST_ADD),
    ("insert", w::LIST_INSERT),
    ("replace", w::LIST_REPLACE),
    ("remove", w::LIST_REMOVE),
    ("clear", w::LIST_CLEAR),
    ("fill", w::LIST_FILL),
    ("copy", w::LIST_COPY),
    ("sort_up", w::LIST_SORT_UP),
    ("sort_down", w::LIST_SORT_DOWN),
    ("reverse", w::LIST_REVERSE),
];

const fn change_of(how: &Change) -> &'static str {
    match how {
        Change::Add(_) => "add",
        Change::Insert { .. } => "insert",
        Change::Replace { .. } => "replace",
        Change::Remove(_) => "remove",
        Change::Clear => "clear",
        Change::Fill { .. } => "fill",
        Change::Copy { .. } => "copy",
        Change::Sort { down: false } => "sort_up",
        Change::Sort { down: true } => "sort_down",
        Change::Reverse => "reverse",
    }
}

/// Another change to `list`, with the value and place `how` has.
fn change_as(kind: &str, how: &Change, list: &str) -> Option<Change> {
    let value = match how {
        Change::Add(value)
        | Change::Insert { value, .. }
        | Change::Replace { value, .. }
        | Change::Fill { value, .. } => value.clone(),
        _ => Expr::Name("close".to_owned()),
    };
    let at = match how {
        Change::Insert { at, .. } | Change::Replace { at, .. } | Change::Remove(at) => at.clone(),
        _ => Expr::Number(0.0),
    };
    Some(match kind {
        "add" => Change::Add(value),
        "insert" => Change::Insert { at, value },
        "replace" => Change::Replace { at, value },
        "remove" => Change::Remove(at),
        "clear" => Change::Clear,
        "fill" => Change::Fill {
            times: Expr::Number(1.0),
            value,
        },
        "copy" => Change::Copy {
            of: list.to_owned(),
            from: Expr::Number(0.0),
            to: None,
        },
        "sort_up" => Change::Sort { down: false },
        "sort_down" => Change::Sort { down: true },
        "reverse" => Change::Reverse,
        _ => return None,
    })
}

const PARTS: [(&str, &str); 5] = [
    ("all", w::ALL_OF_IT),
    ("percent", w::PART_PERCENT),
    ("lots", w::LOTS),
    ("units", w::UNITS),
    ("total_units", w::TOTAL_UNITS),
];
const LEVELS: [(&str, &str); 4] = [
    ("none", w::NONE),
    ("points", w::POINTS),
    ("percent", w::PERCENT),
    ("price", w::AT_PRICE),
];

const fn size_of(size: &Size) -> (&'static str, &Expr) {
    match size {
        Size::Lots(size) => ("lots", size),
        Size::Units(size) => ("units", size),
        Size::Money(size) => ("money", size),
        Size::EquityPercent(size) => ("equity_percent", size),
    }
}

fn size_as(kind: &str, value: Expr) -> Size {
    match kind {
        "units" => Size::Units(value),
        "money" => Size::Money(value),
        "equity_percent" => Size::EquityPercent(value),
        _ => Size::Lots(value),
    }
}

const fn part_of(part: &Part) -> (&'static str, &Expr) {
    match part {
        Part::Percent(size) => ("percent", size),
        Part::Units(size) => ("units", size),
        Part::Lots(size) => ("lots", size),
        Part::TotalUnits(size) => ("total_units", size),
    }
}

fn part_as(kind: &str, value: Expr) -> Option<Part> {
    match kind {
        "percent" => Some(Part::Percent(value)),
        "units" => Some(Part::Units(value)),
        "lots" => Some(Part::Lots(value)),
        "total_units" => Some(Part::TotalUnits(value)),
        _ => None,
    }
}

const fn level_of(level: &Level) -> (&'static str, &Expr) {
    match level {
        Level::Points(value) => ("points", value),
        Level::Percent(value) => ("percent", value),
        Level::Price(value) => ("price", value),
    }
}

fn level_as(kind: &str, value: Expr) -> Option<Level> {
    match kind {
        "points" => Some(Level::Points(value)),
        "percent" => Some(Level::Percent(value)),
        "price" => Some(Level::Price(value)),
        _ => None,
    }
}

fn slot(id: impl Into<String>, label: &'static str, takes: Takes, value: String) -> Slot {
    Slot {
        id: id.into(),
        label,
        note: None,
        takes,
        value,
    }
}

fn noted(slot: Slot, note: &'static str) -> Slot {
    Slot {
        note: Some(note),
        ..slot
    }
}

const fn line(slots: Vec<Slot>) -> Line {
    Line {
        slots,
        condition: None,
    }
}

fn value_or_empty(value: Option<&Expr>) -> String {
    value.map(code::write_value).unwrap_or_default()
}

fn comment_line(comment: Option<&String>) -> Line {
    line(vec![slot(
        "comment",
        w::COMMENT,
        Takes::Text,
        comment.cloned().unwrap_or_default().replace('\n', " "),
    )])
}

fn protection_lines(protection: &Protection) -> Vec<Line> {
    let level = |id: &str, label, level: Option<&Level>| {
        let (kind, value) = level.map_or(("none", None), |level| {
            let (kind, value) = level_of(level);
            (kind, Some(value))
        });
        let mut slots = vec![slot(
            format!("{id}_in"),
            label,
            Takes::Choice(LEVELS.to_vec()),
            kind.to_owned(),
        )];
        if value.is_some() {
            slots.push(slot(id, w::VALUE, Takes::Value, value_or_empty(value)));
        }
        line(slots)
    };
    let mut lines = vec![
        level("stop", w::STOP, protection.stop.as_ref()),
        level("target", w::TARGET, protection.target.as_ref()),
    ];
    let trail = protection.trail.as_ref();
    let mut by = level("trail", w::TRAIL, trail.map(|trail| &trail.by));
    if let Takes::Choice(kinds) = &mut by.slots[0].takes {
        // A trail follows by a distance, never from a fixed price.
        kinds.retain(|(kind, _)| *kind != "price");
    }
    lines.push(by);
    if let Some(trail) = trail {
        lines.push(level("trail_after", w::TRAIL_AFTER, trail.after.as_ref()));
    }
    lines
}

fn question_lines(when: &Expr) -> Vec<Line> {
    let (any, parts) = conditions(when);
    let mut lines = Vec::new();
    if parts.len() > 1 {
        lines.push(line(vec![slot(
            "join",
            "",
            Takes::Choice(vec![("all", w::ALL_TRUE), ("any", w::ANY_TRUE)]),
            if any { "any" } else { "all" }.to_owned(),
        )]));
    }
    let alone = parts.len() == 1;
    for (index, condition) in parts.iter().enumerate() {
        let (left, op, right) = split(condition);
        let mut slots = vec![
            slot(
                format!("left:{index}"),
                "",
                Takes::Value,
                code::write_value(&left),
            ),
            slot(
                format!("op:{index}"),
                "",
                Takes::Choice(OPS.to_vec()),
                op.to_owned(),
            ),
        ];
        if let Some(right) = &right {
            slots.push(slot(
                format!("right:{index}"),
                "",
                Takes::Value,
                code::write_value(right),
            ));
        }
        lines.push(Line {
            slots,
            condition: (!alone).then_some(index),
        });
    }
    lines
}

fn part_line(part: Option<&Part>, total: bool) -> Line {
    let (kind, value) = part.map_or(("all", None), |part| {
        let (kind, value) = part_of(part);
        (kind, Some(value))
    });
    let mut kinds = PARTS.to_vec();
    if !total {
        kinds.pop();
    }
    let mut slots = vec![slot(
        "part_in",
        w::PART,
        Takes::Choice(kinds),
        kind.to_owned(),
    )];
    if value.is_some() {
        slots.push(slot(
            "part",
            w::HOW_MUCH,
            Takes::Value,
            value_or_empty(value),
        ));
    }
    line(slots)
}

fn which_slot(id: Option<&String>) -> Slot {
    noted(
        slot("id", w::WHICH, Takes::Text, id.cloned().unwrap_or_default()),
        w::WHICH_NOTE,
    )
}

fn boxes(file: &StrategyFile, place: &str) -> Vec<Line> {
    let clock = |clock: Option<Clock>| clock.map(|clock| clock.to_string()).unwrap_or_default();
    match place {
        place::ABOUT => {
            return vec![
                line(vec![slot("name", w::NAME, Takes::Text, file.name.clone())]),
                line(vec![
                    noted(
                        slot(
                            "candle",
                            w::CANDLE,
                            Takes::Text,
                            file.prices.candle.to_string(),
                        ),
                        w::CANDLE_NOTE,
                    ),
                    slot(
                        "holding",
                        w::HOLDING,
                        Takes::Choice(vec![("intraday", w::INTRADAY), ("overnight", w::OVERNIGHT)]),
                        match file.prices.holding {
                            Holding::Intraday => "intraday",
                            Holding::Overnight => "overnight",
                        }
                        .to_owned(),
                    ),
                ]),
                comment_line(file.comment.as_ref()),
            ];
        }
        place::EXITS => {
            let exits = &file.exits;
            let mut lines = protection_lines(&exits.protection);
            lines.push(line(vec![
                noted(
                    slot(
                        "square_off",
                        w::SQUARE_OFF,
                        Takes::Text,
                        clock(exits.square_off),
                    ),
                    w::TIME_NOTE,
                ),
                noted(
                    slot(
                        "last_entry",
                        w::LAST_ENTRY,
                        Takes::Text,
                        clock(exits.last_entry),
                    ),
                    w::TIME_NOTE,
                ),
            ]));
            let most = exits.entries_per_day;
            lines.push(line(vec![
                slot(
                    "entries_per_day",
                    w::PER_DAY,
                    Takes::Text,
                    most.map(|n| n.to_string()).unwrap_or_default(),
                ),
                slot(
                    "open_entries",
                    w::OPEN_ENTRIES,
                    Takes::Text,
                    exits.open_entries.to_string(),
                ),
            ]));
            lines.push(line(vec![slot(
                "losing_days",
                w::LOSING_DAYS,
                Takes::Value,
                value_or_empty(exits.losing_days.as_ref()),
            )]));
            lines.push(comment_line(exits.comment.as_ref()));
            return lines;
        }
        place::TEST => {
            let test = &file.test;
            return vec![
                line(vec![slot(
                    "fill",
                    w::FILL,
                    Takes::Choice(vec![
                        (FillTime::NextOpen.code(), w::NEXT_OPEN),
                        (FillTime::SameClose.code(), w::SAME_CLOSE),
                    ]),
                    test.fill.code().to_owned(),
                )]),
                line(vec![slot(
                    "path",
                    w::PATH,
                    Takes::Choice(vec![
                        (PricePath::WorstFirst.code(), w::WORST_FIRST),
                        (PricePath::NearestFirst.code(), w::NEAREST_FIRST),
                    ]),
                    test.path.code().to_owned(),
                )]),
                line(vec![slot(
                    "ema_start",
                    w::EMA_START,
                    Takes::Choice(vec![
                        (EmaStart::Average.code(), w::EMA_AVERAGE),
                        (EmaStart::FirstValue.code(), w::EMA_FIRST),
                    ]),
                    test.ema_start.code().to_owned(),
                )]),
                line(vec![slot(
                    "tick",
                    w::TICK,
                    Takes::Text,
                    test.tick.map(|tick| tick.to_string()).unwrap_or_default(),
                )]),
                line(vec![slot(
                    "slippage",
                    w::SLIPPAGE,
                    Takes::Text,
                    test.slippage
                        .map(|steps| steps.to_string())
                        .unwrap_or_default(),
                )]),
                line(vec![slot(
                    "reversal",
                    w::REVERSAL,
                    Takes::Choice(vec![
                        (Reversal::WhenFilled.code(), w::WHEN_FILLED),
                        (Reversal::WhenPlaced.code(), w::WHEN_PLACED),
                    ]),
                    test.reversal.code().to_owned(),
                )]),
                comment_line(test.comment.as_ref()),
            ];
        }
        place::RULES => return vec![comment_line(file.rules_comment.as_ref())],
        _ => {}
    }
    let name = |name: &str| slot("name", w::NAME, Takes::Text, name.to_owned());
    if let Some(setting) = item(place, "/settings").and_then(|i| file.settings.get(i)) {
        return setting_lines(setting);
    }
    if let Some(value) = item(place, "/calculations").and_then(|i| file.calculations.get(i)) {
        return vec![
            line(vec![name(&value.name)]),
            line(vec![slot(
                "value",
                w::VALUE,
                Takes::Value,
                code::write_value(&value.value),
            )]),
            line(vec![noted(
                slot(
                    "larger",
                    w::ON_CANDLE,
                    Takes::Text,
                    value
                        .larger
                        .as_ref()
                        .map(|larger| larger.candle.to_string())
                        .unwrap_or_default(),
                ),
                w::ON_CANDLE_NOTE,
            )]),
            line(vec![noted(
                slot(
                    "other",
                    w::OF_OTHER,
                    Takes::Text,
                    (value.larger.as_ref())
                        .and_then(|larger| larger.of.as_ref())
                        .map(ToString::to_string)
                        .unwrap_or_default(),
                ),
                w::OF_OTHER_NOTE,
            )]),
            comment_line(value.comment.as_ref()),
        ];
    }
    if let Some(kept) = item(place, "/remembered").and_then(|i| file.remembered.get(i)) {
        return vec![
            line(vec![
                name(&kept.name),
                slot(
                    "start",
                    w::START,
                    Takes::Value,
                    code::write_value(&kept.start),
                ),
            ]),
            comment_line(kept.comment.as_ref()),
        ];
    }
    if let Some(list) = item(place, "/lists").and_then(|i| file.lists.get(i)) {
        return vec![
            line(vec![
                name(&list.name),
                slot(
                    "of",
                    w::LIST_OF,
                    Takes::Choice(ITEMS.to_vec()),
                    list.of.code().to_owned(),
                ),
            ]),
            comment_line(list.comment.as_ref()),
        ];
    }
    if let Some(branch) = branch(file, place) {
        let mut lines = question_lines(&branch.when);
        lines.push(comment_line(branch.comment.as_ref()));
        return lines;
    }
    step(file, place).map(step_lines).unwrap_or_default()
}

fn setting_lines(setting: &Setting) -> Vec<Line> {
    fn bounds<T: ToString>(value: T, of: [Option<T>; 3]) -> Vec<Line> {
        let [min, max, step] =
            of.map(|bound| bound.map(|bound| bound.to_string()).unwrap_or_default());
        vec![
            line(vec![slot(
                "value",
                w::VALUE,
                Takes::Text,
                value.to_string(),
            )]),
            line(vec![
                slot("min", w::LOWEST, Takes::Text, min),
                slot("max", w::HIGHEST, Takes::Text, max),
                slot("step", w::STEP, Takes::Text, step),
            ]),
        ]
    }
    let mut lines = vec![line(vec![
        slot("name", w::NAME, Takes::Text, setting.name.clone()),
        slot(
            "label",
            w::LABEL,
            Takes::Text,
            setting.label.clone().unwrap_or_default(),
        ),
    ])];
    match &setting.kind {
        SettingKind::Whole {
            value,
            min,
            max,
            step,
        } => lines.extend(bounds(*value, [*min, *max, *step])),
        SettingKind::Number {
            value,
            min,
            max,
            step,
        } => lines.extend(bounds(*value, [*min, *max, *step])),
        SettingKind::YesNo { value } => lines.push(line(vec![slot(
            "value",
            w::VALUE,
            Takes::Choice(vec![("yes", w::YES), ("no", w::NO)]),
            if *value { "yes" } else { "no" }.to_owned(),
        )])),
        SettingKind::Choice { value, .. } => lines.push(line(vec![slot(
            "value",
            w::VALUE,
            Takes::Text,
            value.clone(),
        )])),
        SettingKind::Clock { value } => lines.push(line(vec![noted(
            slot("value", w::VALUE, Takes::Text, value.to_string()),
            w::TIME_NOTE,
        )])),
    }
    lines.push(comment_line(setting.comment.as_ref()));
    lines
}

fn step_lines(step: &Step) -> Vec<Line> {
    let mut lines = match &step.action {
        Action::Set { name, value } => vec![line(vec![
            slot("name", w::NAME, Takes::Text, name.clone()),
            slot("value", w::VALUE, Takes::Value, code::write_value(value)),
        ])],
        Action::If { when, .. } => question_lines(when),
        Action::Repeat {
            counter, from, to, ..
        } => vec![line(vec![
            slot("name", w::COUNTER, Takes::Text, counter.clone()),
            slot("from", w::FROM, Takes::Value, code::write_value(from)),
            slot("to", w::TO, Takes::Value, code::write_value(to)),
        ])],
        Action::Change { list, how } => change_lines(list, how),
        Action::Leave => Vec::new(),
        Action::Enter(entry) => entry_lines(entry),
        Action::Protect {
            id,
            name,
            part,
            protection,
        } => {
            let mut lines = protection_lines(protection);
            lines.push(part_line(part.as_ref(), false));
            lines.push(line(vec![
                which_slot(id.as_ref()),
                slot(
                    "exit_name",
                    w::EXIT_NAME,
                    Takes::Text,
                    name.clone().unwrap_or_default(),
                ),
            ]));
            lines
        }
        Action::Close { id, part } => vec![
            part_line(part.as_ref(), true),
            line(vec![which_slot(id.as_ref())]),
        ],
        Action::Cancel { id } => vec![line(vec![which_slot(id.as_ref())])],
        Action::NotConverted { source, reason } => {
            return vec![
                line(vec![slot(
                    "source",
                    w::SOURCE,
                    Takes::Nothing,
                    source.clone(),
                )]),
                line(vec![slot(
                    "reason",
                    w::REASON,
                    Takes::Nothing,
                    reason.clone(),
                )]),
            ];
        }
        Action::Note(text) => {
            return vec![line(vec![slot(
                "note",
                w::NOTE,
                Takes::Text,
                text.replace('\n', " "),
            )])];
        }
    };
    lines.push(comment_line(step.comment.as_ref()));
    lines
}

fn change_lines(list: &str, how: &Change) -> Vec<Line> {
    let value =
        |id: &str, label, value: &Expr| slot(id, label, Takes::Value, code::write_value(value));
    let place = |at: &Expr| noted(value("at", w::LIST_PLACE, at), w::LIST_PLACE_NOTE);
    let more = match how {
        Change::Add(new) => vec![value("value", w::VALUE, new)],
        Change::Insert { at, value: new } | Change::Replace { at, value: new } => {
            vec![place(at), value("value", w::VALUE, new)]
        }
        Change::Remove(at) => vec![place(at)],
        Change::Fill { times, value: new } => vec![
            value("value", w::VALUE, new),
            value("times", w::LIST_TIMES, times),
        ],
        Change::Copy { of, from, to } => vec![
            slot("from_list", w::LIST_COPY_OF, Takes::Text, of.clone()),
            value("from", w::FROM, from),
            noted(
                slot("to", w::TO, Takes::Value, value_or_empty(to.as_ref())),
                w::LIST_END_NOTE,
            ),
        ],
        Change::Clear | Change::Sort { .. } | Change::Reverse => Vec::new(),
    };
    let mut lines = vec![line(vec![
        slot("list", w::LIST, Takes::Text, list.to_owned()),
        slot(
            "how",
            w::LIST_HOW,
            Takes::Choice(CHANGES.to_vec()),
            change_of(how).to_owned(),
        ),
    ])];
    if !more.is_empty() {
        lines.push(line(more));
    }
    lines
}

fn entry_lines(entry: &Entry) -> Vec<Line> {
    let (kind, size) = size_of(&entry.size);
    let mut lines = vec![
        line(vec![
            slot(
                "side",
                "",
                Takes::Choice(vec![("buy", w::BUY), ("sell", w::SELL)]),
                entry.side.code().to_owned(),
            ),
            slot("size", "", Takes::Value, code::write_value(size)),
            slot(
                "size_in",
                "",
                Takes::Choice(SIZES.to_vec()),
                kind.to_owned(),
            ),
        ]),
        line(vec![
            noted(
                slot(
                    "limit",
                    w::LIMIT,
                    Takes::Value,
                    value_or_empty(entry.limit.as_ref()),
                ),
                w::LIMIT_NOTE,
            ),
            noted(
                slot(
                    "trigger",
                    w::TRIGGER,
                    Takes::Value,
                    value_or_empty(entry.trigger.as_ref()),
                ),
                w::TRIGGER_NOTE,
            ),
        ]),
    ];
    lines.insert(1, line(option_slots(entry.option.as_ref())));
    lines.extend(protection_lines(&entry.protection));
    lines.push(line(vec![
        noted(
            slot(
                "id",
                w::ID,
                Takes::Text,
                entry.id.clone().unwrap_or_default(),
            ),
            w::ID_NOTE,
        ),
        noted(
            slot(
                "group",
                w::GROUP,
                Takes::Text,
                entry.group.clone().unwrap_or_default(),
            ),
            w::GROUP_NOTE,
        ),
    ]));
    lines
}

fn option_slots(option: Option<&OptionPick>) -> Vec<Slot> {
    let kind = option.map_or("", |option| option.right.code());
    let mut slots = vec![noted(
        slot(
            "option",
            w::OPTION,
            Takes::Choice(OPTIONS.to_vec()),
            kind.to_owned(),
        ),
        w::OPTION_NOTE,
    )];
    if let Some(option) = option {
        slots.push(noted(
            slot(
                "strikes",
                w::STRIKES,
                Takes::Value,
                code::write_value(&option.strikes),
            ),
            w::STRIKES_NOTE,
        ));
        slots.push(slot(
            "expiry",
            w::EXPIRY,
            Takes::Choice(EXPIRIES.to_vec()),
            option.expiry.code().to_owned(),
        ));
    }
    slots
}

// Changing a box.

fn value(text: &str) -> Result<Expr, String> {
    if text.trim().is_empty() {
        return Err(w::EMPTY.to_owned());
    }
    code::read_value(text).map_err(|problem| problem.message)
}

fn maybe_value(text: &str) -> Result<Option<Expr>, String> {
    if text.trim().is_empty() {
        Ok(None)
    } else {
        value(text).map(Some)
    }
}

fn maybe_text(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn maybe<T>(
    text: &str,
    read: impl FnOnce(&str) -> Option<T>,
    wrong: &str,
) -> Result<Option<T>, String> {
    match maybe_text(text) {
        None => Ok(None),
        Some(text) => read(&text).map(Some).ok_or_else(|| wrong.to_owned()),
    }
}

/// What a value is before one is typed, when its kind is picked first.
fn first_value(kind: &str) -> Expr {
    match kind {
        "price" => Expr::Name("close".to_owned()),
        "percent" => Expr::Number(1.0),
        _ => Expr::Number(10.0),
    }
}

fn set_protection(
    protection: &mut Protection,
    slot: &str,
    text: &str,
) -> Option<Result<(), String>> {
    let (id, picks) = slot
        .strip_suffix("_in")
        .map_or((slot, false), |id| (id, true));
    let old = match id {
        "stop" => protection.stop.clone(),
        "target" => protection.target.clone(),
        "trail" => protection.trail.as_ref().map(|trail| trail.by.clone()),
        "trail_after" => protection
            .trail
            .as_ref()
            .and_then(|trail| trail.after.clone()),
        _ => return None,
    };
    let new = if picks {
        // A distance and a price are not the same figure, so only a change
        // between points and percent keeps what was typed.
        let kept = old
            .as_ref()
            .map(level_of)
            .filter(|(kind, _)| (*kind == "price") == (text == "price"))
            .map(|(_, value)| value.clone());
        level_as(text, kept.unwrap_or_else(|| first_value(text)))
    } else {
        let kind = old.as_ref().map_or("points", |level| level_of(level).0);
        match value(text) {
            Ok(value) => level_as(kind, value),
            Err(why) => return Some(Err(why)),
        }
    };
    match id {
        "stop" => protection.stop = new,
        "target" => protection.target = new,
        "trail" => {
            let after = protection.trail.take().and_then(|trail| trail.after);
            protection.trail = new.map(|by| Trail { by, after });
        }
        _ => {
            if let Some(trail) = &mut protection.trail {
                trail.after = new;
            }
        }
    }
    Some(Ok(()))
}

fn set_part(part: &mut Option<Part>, slot: &str, text: &str) -> Option<Result<(), String>> {
    match slot {
        "part_in" => {
            let kept = part.as_ref().map(|part| part_of(part).1.clone());
            let first = Expr::Number(if text == "percent" { 50.0 } else { 1.0 });
            *part = part_as(text, kept.unwrap_or(first));
            Some(Ok(()))
        }
        "part" => Some(value(text).map(|value| {
            let kind = part.as_ref().map_or("percent", |part| part_of(part).0);
            *part = part_as(kind, value);
        })),
        _ => None,
    }
}

fn set_question(when: &mut Expr, slot: &str, text: &str) -> Option<Result<(), String>> {
    let (any, mut parts) = conditions(when);
    if slot == "join" {
        *when = join(text == "any", parts);
        return Some(Ok(()));
    }
    let (which, index) = slot.split_once(':')?;
    let part = parts.get_mut(index.parse::<usize>().ok()?)?;
    let (mut left, mut op, mut right) = split(part);
    match which {
        "op" => {
            op = OPS.iter().find(|(code, _)| *code == text)?.0;
            if matches!(op, "true" | "false") {
                right = None;
            }
        }
        "left" | "right" => match value(text) {
            Ok(value) if which == "left" => left = value,
            Ok(value) => right = Some(value),
            Err(why) => return Some(Err(why)),
        },
        _ => return None,
    }
    *part = unsplit(left, op, right);
    *when = join(any, parts);
    Some(Ok(()))
}

fn set_setting(setting: &mut Setting, slot: &str, text: &str) -> Result<(), String> {
    let text = text.trim();
    if slot == "label" {
        setting.label = maybe_text(text);
        return Ok(());
    }
    let whole = |text: &str| text.parse::<i64>().map_err(|_| w::BAD_WHOLE.to_owned());
    let number = |text: &str| {
        text.parse::<f64>()
            .ok()
            .filter(|number| number.is_finite())
            .ok_or_else(|| w::BAD_NUMBER.to_owned())
    };
    match &mut setting.kind {
        SettingKind::Whole {
            value,
            min,
            max,
            step,
        } => {
            let bound = match slot {
                "value" => {
                    *value = whole(text)?;
                    return Ok(());
                }
                "min" => min,
                "max" => max,
                "step" => step,
                _ => return Err(gone()),
            };
            *bound = maybe_text(text).map(|text| whole(&text)).transpose()?;
        }
        SettingKind::Number {
            value,
            min,
            max,
            step,
        } => {
            let bound = match slot {
                "value" => {
                    *value = number(text)?;
                    return Ok(());
                }
                "min" => min,
                "max" => max,
                "step" => step,
                _ => return Err(gone()),
            };
            *bound = maybe_text(text).map(|text| number(&text)).transpose()?;
        }
        SettingKind::YesNo { value } => *value = text == "yes",
        SettingKind::Choice { value, .. } => text.clone_into(value),
        SettingKind::Clock { value } => {
            *value = Clock::from_code(text).ok_or_else(|| w::BAD_TIME.to_owned())?;
        }
    }
    Ok(())
}

/// An option before its strike is picked: the one at the price, this week.
fn first_option(right: Right) -> OptionPick {
    OptionPick {
        right,
        strikes: Expr::Number(0.0),
        expiry: Expiry::Week,
    }
}

/// Changes which option the entry at `place` picks. Either every entry of a
/// strategy picks one or none does, so the others follow.
fn set_option(file: &mut StrategyFile, place: &str, text: &str) -> Result<(), String> {
    let right = match text {
        "" => None,
        "call" => Some(Right::Call),
        "put" => Some(Right::Put),
        _ => return Err(gone()),
    };
    let chosen = step_mut(file, place).ok_or_else(gone)?;
    let Action::Enter(entry) = &mut chosen.action else {
        return Err(gone());
    };
    if let (Some(right), Some(option)) = (right, &mut entry.option) {
        option.right = right;
        return Ok(());
    }
    each_entry(&mut file.rules, &mut |entry| {
        entry.option = right.map(first_option);
        if right.is_some() && !matches!(entry.size, Size::Lots(_) | Size::Units(_)) {
            entry.size = Size::Lots(Expr::Number(1.0));
        }
    });
    Ok(())
}

fn each_entry(steps: &mut [Step], see: &mut dyn FnMut(&mut Entry)) {
    for step in steps {
        match &mut step.action {
            Action::Enter(entry) => see(entry),
            Action::If {
                then,
                otherwise_if,
                otherwise,
                ..
            } => {
                each_entry(then, see);
                for branch in otherwise_if {
                    each_entry(&mut branch.then, see);
                }
                each_entry(otherwise, see);
            }
            Action::Repeat { body, .. } => each_entry(body, see),
            _ => {}
        }
    }
}

fn set(file: &mut StrategyFile, place: &str, slot: &str, text: &str) -> Result<(), String> {
    if slot == "option" {
        return set_option(file, place, text);
    }
    let is_comment = slot == "comment";
    let count = |text: &str| maybe(text, |text| text.parse::<u32>().ok(), w::BAD_WHOLE);
    match place {
        place::ABOUT => {
            match slot {
                "name" => file.name = maybe_text(text).ok_or_else(|| w::EMPTY.to_owned())?,
                "candle" => {
                    file.prices.candle = CandleSize::from_code(text.trim())
                        .ok_or_else(|| w::BAD_CANDLE.to_owned())?;
                }
                "holding" => {
                    file.prices.holding = if text == "overnight" {
                        Holding::Overnight
                    } else {
                        Holding::Intraday
                    };
                }
                "instrument" => {
                    file.prices.instrument = maybe_text(text)
                        .map(|text| InstrumentRef::from_code(&text))
                        .transpose()?;
                }
                _ if is_comment => file.comment = maybe_text(text),
                _ => return Err(gone()),
            }
            return Ok(());
        }
        place::EXITS => {
            let exits = &mut file.exits;
            if let Some(done) = set_protection(&mut exits.protection, slot, text) {
                return done;
            }
            match slot {
                "square_off" => exits.square_off = maybe(text, Clock::from_code, w::BAD_TIME)?,
                "last_entry" => exits.last_entry = maybe(text, Clock::from_code, w::BAD_TIME)?,
                "entries_per_day" => exits.entries_per_day = count(text)?,
                "open_entries" => {
                    exits.open_entries = count(text)?.ok_or_else(|| w::EMPTY.to_owned())?;
                }
                "losing_days" => exits.losing_days = maybe_value(text)?,
                _ if is_comment => exits.comment = maybe_text(text),
                _ => return Err(gone()),
            }
            return Ok(());
        }
        place::TEST => {
            let test = &mut file.test;
            match slot {
                "fill" => test.fill = FillTime::from_code(text).ok_or_else(gone)?,
                "path" => test.path = PricePath::from_code(text).ok_or_else(gone)?,
                "ema_start" => test.ema_start = EmaStart::from_code(text).ok_or_else(gone)?,
                "tick" => test.tick = maybe(text, |text| text.parse().ok(), w::BAD_NUMBER)?,
                "slippage" => {
                    test.slippage = maybe(text, |text| text.parse().ok(), w::BAD_NUMBER)?;
                }
                "reversal" => test.reversal = Reversal::from_code(text).ok_or_else(gone)?,
                _ if is_comment => test.comment = maybe_text(text),
                _ => return Err(gone()),
            }
            return Ok(());
        }
        place::RULES if is_comment => {
            file.rules_comment = maybe_text(text);
            return Ok(());
        }
        _ => {}
    }
    if slot == "name" {
        let old = name_at(file, place).ok_or_else(gone)?;
        return rename(file, &old, text.trim());
    }
    if let Some(index) = item(place, "/settings") {
        let setting = file.settings.get_mut(index).ok_or_else(gone)?;
        if is_comment {
            setting.comment = maybe_text(text);
            return Ok(());
        }
        return set_setting(setting, slot, text);
    }
    if let Some(index) = item(place, "/calculations") {
        let own = file.prices.candle;
        let found = file.calculations.get_mut(index).ok_or_else(gone)?;
        match slot {
            "value" => found.value = value(text)?,
            "larger" => {
                let candle = maybe(text, CandleSize::from_code, w::BAD_CANDLE)?;
                let (of, previous) = (found.larger.take())
                    .map_or((None, false), |larger| (larger.of, larger.previous));
                // Another instrument's are read on some candle.
                let candle = candle.or_else(|| of.is_some().then_some(own));
                found.larger = candle.map(|candle| Larger {
                    candle,
                    of,
                    previous,
                });
            }
            "other" => {
                let of = maybe(text, |text| SymbolRef::from_code(text).ok(), w::BAD_OTHER)?;
                let (candle, previous) = (found.larger.take())
                    .map_or((own, false), |larger| (larger.candle, larger.previous));
                let is_needed = of.is_some() || candle != own;
                found.larger = is_needed.then_some(Larger {
                    candle,
                    of,
                    previous,
                });
            }
            _ if is_comment => found.comment = maybe_text(text),
            _ => return Err(gone()),
        }
        return Ok(());
    }
    if let Some(index) = item(place, "/remembered") {
        let kept = file.remembered.get_mut(index).ok_or_else(gone)?;
        match slot {
            "start" => kept.start = value(text)?,
            _ if is_comment => kept.comment = maybe_text(text),
            _ => return Err(gone()),
        }
        return Ok(());
    }
    if let Some(index) = item(place, "/lists") {
        let list = file.lists.get_mut(index).ok_or_else(gone)?;
        match slot {
            "of" => list.of = Item::from_code(text).ok_or_else(gone)?,
            _ if is_comment => list.comment = maybe_text(text),
            _ => return Err(gone()),
        }
        return Ok(());
    }
    if let Some(branch) = branch_mut(file, place) {
        if is_comment {
            branch.comment = maybe_text(text);
            return Ok(());
        }
        return set_question(&mut branch.when, slot, text).unwrap_or_else(|| Err(gone()));
    }
    let step = step_mut(file, place).ok_or_else(gone)?;
    if is_comment {
        step.comment = maybe_text(text);
        return Ok(());
    }
    set_step(&mut step.action, slot, text)
}

fn set_step(action: &mut Action, slot: &str, text: &str) -> Result<(), String> {
    let refused = || Err(gone());
    match action {
        Action::Set { value: found, .. } if slot == "value" => *found = value(text)?,
        Action::Change { list, how } => return set_change(list, how, slot, text),
        Action::If { when, .. } => {
            return set_question(when, slot, text).unwrap_or_else(refused);
        }
        Action::Repeat { from, .. } if slot == "from" => *from = value(text)?,
        Action::Repeat { to, .. } if slot == "to" => *to = value(text)?,
        Action::Enter(entry) => {
            if let Some(done) = set_protection(&mut entry.protection, slot, text) {
                return done;
            }
            let (kind, size) = size_of(&entry.size);
            match slot {
                "strikes" => entry.option.as_mut().ok_or_else(gone)?.strikes = value(text)?,
                "expiry" => {
                    entry.option.as_mut().ok_or_else(gone)?.expiry =
                        Expiry::from_code(text).ok_or_else(gone)?;
                }
                "side" => entry.side = Side::from_code(text).ok_or_else(gone)?,
                "size" => entry.size = size_as(kind, value(text)?),
                "size_in" => entry.size = size_as(text, size.clone()),
                "limit" => entry.limit = maybe_value(text)?,
                "trigger" => entry.trigger = maybe_value(text)?,
                "id" => entry.id = maybe_text(text),
                "group" => entry.group = maybe_text(text),
                _ => return refused(),
            }
        }
        Action::Protect {
            id,
            name,
            part,
            protection,
        } => {
            if let Some(done) = set_protection(protection, slot, text) {
                return done;
            }
            if let Some(done) = set_part(part, slot, text) {
                return done;
            }
            match slot {
                "id" => *id = maybe_text(text),
                "exit_name" => *name = maybe_text(text),
                _ => return refused(),
            }
        }
        Action::Close { id, part } => {
            if let Some(done) = set_part(part, slot, text) {
                return done;
            }
            if slot != "id" {
                return refused();
            }
            *id = maybe_text(text);
        }
        Action::Cancel { id } if slot == "id" => *id = maybe_text(text),
        Action::Note(note) if slot == "note" => {
            *note = maybe_text(text).ok_or_else(|| w::EMPTY.to_owned())?;
        }
        _ => return refused(),
    }
    Ok(())
}

fn set_change(list: &mut String, how: &mut Change, slot: &str, text: &str) -> Result<(), String> {
    let name = || maybe_text(text).ok_or_else(|| w::EMPTY.to_owned());
    match (slot, how) {
        ("list", _) => *list = name()?,
        ("how", how) => {
            if text != change_of(how) {
                *how = change_as(text, how, list).ok_or_else(gone)?;
            }
        }
        (
            "value",
            Change::Add(found)
            | Change::Insert { value: found, .. }
            | Change::Replace { value: found, .. }
            | Change::Fill { value: found, .. },
        )
        | (
            "at",
            Change::Insert { at: found, .. }
            | Change::Replace { at: found, .. }
            | Change::Remove(found),
        )
        | ("times", Change::Fill { times: found, .. })
        | ("from", Change::Copy { from: found, .. }) => *found = value(text)?,
        ("from_list", Change::Copy { of, .. }) => *of = name()?,
        ("to", Change::Copy { to, .. }) => *to = maybe_value(text)?,
        _ => return Err(gone()),
    }
    Ok(())
}

// Names.

fn name_at(file: &StrategyFile, place: &str) -> Option<String> {
    if let Some(index) = item(place, "/settings") {
        return file.settings.get(index).map(|found| found.name.clone());
    }
    if let Some(index) = item(place, "/calculations") {
        return file.calculations.get(index).map(|found| found.name.clone());
    }
    if let Some(index) = item(place, "/remembered") {
        return file.remembered.get(index).map(|found| found.name.clone());
    }
    if let Some(index) = item(place, "/lists") {
        return file.lists.get(index).map(|found| found.name.clone());
    }
    match &step(file, place)?.action {
        Action::Set { name, .. } => Some(name.clone()),
        Action::Repeat { counter, .. } => Some(counter.clone()),
        _ => None,
    }
}

/// Calls `see` with every name in `file`: those given and those used.
fn each_name(file: &mut StrategyFile, see: &mut dyn FnMut(&mut String)) {
    fn expr(value: &mut Expr, see: &mut dyn FnMut(&mut String)) {
        match value {
            Expr::Name(name) => see(name),
            Expr::Number(_) | Expr::Truth(_) | Expr::Text(_) | Expr::Clock(_) | Expr::Missing => {}
            Expr::Not(inner) | Expr::Minus(inner) => expr(inner, see),
            Expr::Past { of, back } => {
                expr(of, see);
                expr(back, see);
            }
            Expr::Math { left, right, .. } | Expr::Compare { left, right, .. } => {
                expr(left, see);
                expr(right, see);
            }
            Expr::All(parts) | Expr::Any(parts) => {
                parts.iter_mut().for_each(|part| expr(part, see));
            }
            Expr::Choose {
                when,
                then,
                otherwise,
            } => {
                expr(when, see);
                expr(then, see);
                expr(otherwise, see);
            }
            Expr::Call { inputs, .. } => inputs.iter_mut().for_each(|input| expr(input, see)),
        }
    }
    fn level(level: &mut Level, see: &mut dyn FnMut(&mut String)) {
        match level {
            Level::Points(value) | Level::Percent(value) | Level::Price(value) => expr(value, see),
        }
    }
    fn protect(protection: &mut Protection, see: &mut dyn FnMut(&mut String)) {
        for found in [&mut protection.stop, &mut protection.target]
            .into_iter()
            .flatten()
        {
            level(found, see);
        }
        if let Some(trail) = &mut protection.trail {
            level(&mut trail.by, see);
            if let Some(after) = &mut trail.after {
                level(after, see);
            }
        }
    }
    fn part(part: &mut Option<Part>, see: &mut dyn FnMut(&mut String)) {
        if let Some(
            Part::Percent(size) | Part::Units(size) | Part::Lots(size) | Part::TotalUnits(size),
        ) = part
        {
            expr(size, see);
        }
    }
    fn steps(list: &mut [Step], see: &mut dyn FnMut(&mut String)) {
        for step in list {
            match &mut step.action {
                Action::Set { name, value } => {
                    see(name);
                    expr(value, see);
                }
                Action::If {
                    when,
                    then,
                    otherwise_if,
                    otherwise,
                } => {
                    expr(when, see);
                    steps(then, see);
                    for branch in otherwise_if {
                        expr(&mut branch.when, see);
                        steps(&mut branch.then, see);
                    }
                    steps(otherwise, see);
                }
                Action::Repeat {
                    counter,
                    from,
                    to,
                    body,
                } => {
                    see(counter);
                    expr(from, see);
                    expr(to, see);
                    steps(body, see);
                }
                Action::Enter(entry) => {
                    match &mut entry.size {
                        Size::Lots(size)
                        | Size::Units(size)
                        | Size::Money(size)
                        | Size::EquityPercent(size) => expr(size, see),
                    }
                    if let Some(option) = &mut entry.option {
                        expr(&mut option.strikes, see);
                    }
                    for price in [&mut entry.limit, &mut entry.trigger].into_iter().flatten() {
                        expr(price, see);
                    }
                    protect(&mut entry.protection, see);
                }
                Action::Protect {
                    part: size,
                    protection,
                    ..
                } => {
                    part(size, see);
                    protect(protection, see);
                }
                Action::Close { part: size, .. } => part(size, see),
                Action::Change { list, how } => {
                    see(list);
                    match how {
                        Change::Add(value) | Change::Remove(value) => expr(value, see),
                        Change::Insert {
                            at: one,
                            value: two,
                        }
                        | Change::Replace {
                            at: one,
                            value: two,
                        }
                        | Change::Fill {
                            times: one,
                            value: two,
                        } => {
                            expr(one, see);
                            expr(two, see);
                        }
                        Change::Copy { of, from, to } => {
                            see(of);
                            expr(from, see);
                            if let Some(to) = to {
                                expr(to, see);
                            }
                        }
                        Change::Clear | Change::Sort { .. } | Change::Reverse => {}
                    }
                }
                Action::Leave
                | Action::Cancel { .. }
                | Action::NotConverted { .. }
                | Action::Note(_) => {}
            }
        }
    }
    for setting in &mut file.settings {
        see(&mut setting.name);
    }
    for value in &mut file.calculations {
        see(&mut value.name);
        expr(&mut value.value, see);
    }
    for kept in &mut file.remembered {
        see(&mut kept.name);
        expr(&mut kept.start, see);
    }
    for list in &mut file.lists {
        see(&mut list.name);
    }
    protect(&mut file.exits.protection, see);
    if let Some(days) = &mut file.exits.losing_days {
        expr(days, see);
    }
    steps(&mut file.rules, see);
}

/// Whether `name` is given or used anywhere.
fn uses(file: &StrategyFile, name: &str) -> bool {
    let mut found = false;
    each_name(&mut file.clone(), &mut |known| found |= known == name);
    found
}

/// Gives `old` another name wherever it is used.
fn rename(file: &mut StrategyFile, old: &str, new: &str) -> Result<(), String> {
    if new == old {
        return Ok(());
    }
    let mut letters = new.chars();
    let starts = letters.next().is_some_and(|c| c.is_ascii_alphabetic());
    if !starts || !letters.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(w::BAD_NAME.to_owned());
    }
    if flinttrade_strategy::words::is_taken(new) || uses(file, new) {
        return Err(w::name_taken(new));
    }
    each_name(file, &mut |name| {
        if name == old {
            new.clone_into(name);
        }
    });
    Ok(())
}

/// `stem_1`, or the first number not used yet.
fn free_name(file: &StrategyFile, stem: &str) -> String {
    (1..)
        .map(|n| format!("{stem}_{n}"))
        .find(|name| !uses(file, name))
        .unwrap_or_default()
}

// Adding and removing.

/// Where a new rule goes when `chosen` is: the list, and the place in it.
fn landing(file: &StrategyFile, chosen: &str) -> (String, usize) {
    let end = |steps: &[Step]| {
        // A block's closing note stays last.
        let note = steps
            .last()
            .is_some_and(|step| matches!(step.action, Action::Note(_)));
        steps.len() - usize::from(note)
    };
    let inside = |list: String| steps(file, &list).map(|steps| (list, end(steps)));
    if branch(file, chosen).is_some()
        && let Some(found) = inside(format!("{chosen}/do"))
    {
        return found;
    }
    if chosen.ends_with("/otherwise")
        && let Some(found) = inside(chosen.to_owned())
    {
        return found;
    }
    match step(file, chosen).map(|step| &step.action) {
        Some(Action::If { .. }) => inside(format!("{chosen}/action/if/do")),
        Some(Action::Repeat { .. }) => inside(format!("{chosen}/action/repeat/do")),
        Some(action) => chosen.rsplit_once('/').and_then(|(list, index)| {
            let after = usize::from(!matches!(action, Action::Note(_)));
            Some((list.to_owned(), index.parse::<usize>().ok()? + after))
        }),
        None => None,
    }
    .unwrap_or_else(|| (place::RULES.to_owned(), end(&file.rules)))
}

fn add(file: &mut StrategyFile, new: New, chosen: &str) -> Result<String, String> {
    let name = |name: &str| Expr::Name(name.to_owned());
    let option = file.picks_options().then(|| first_option(Right::Call));
    let enter = |side| {
        Action::Enter(Box::new(Entry {
            option: option.clone(),
            side,
            size: Size::Lots(Expr::Number(1.0)),
            limit: None,
            trigger: None,
            id: None,
            group: None,
            protection: Protection::default(),
        }))
    };
    let action = match new {
        New::Setting => {
            file.settings.push(Setting {
                name: free_name(file, "setting"),
                label: None,
                comment: None,
                kind: SettingKind::Whole {
                    value: 10,
                    min: None,
                    max: None,
                    step: None,
                },
            });
            return Ok(format!("/settings/{}", file.settings.len() - 1));
        }
        New::Value => {
            file.calculations.push(Calculation {
                name: free_name(file, "value"),
                comment: None,
                larger: None,
                value: Expr::Call {
                    name: "ema".to_owned(),
                    inputs: vec![name("close"), Expr::Number(20.0)],
                },
            });
            return Ok(format!("/calculations/{}", file.calculations.len() - 1));
        }
        New::Kept => {
            file.remembered.push(Remembered {
                name: free_name(file, "kept"),
                comment: None,
                start: Expr::Number(0.0),
            });
            return Ok(format!("/remembered/{}", file.remembered.len() - 1));
        }
        New::List => {
            file.lists.push(new_list(file));
            return Ok(format!("/lists/{}", file.lists.len() - 1));
        }
        New::Change => {
            if file.lists.is_empty() {
                file.lists.push(new_list(file));
            }
            let list = &file.lists[0];
            Action::Change {
                list: list.name.clone(),
                how: match list.of {
                    Item::Number => Change::Add(name("close")),
                    _ => Change::Clear,
                },
            }
        }
        New::ElseIf | New::Else => {
            let owner = chosen
                .split("/action/if/otherwise")
                .next()
                .unwrap_or(chosen);
            let Some(Action::If {
                otherwise_if,
                otherwise,
                ..
            }) = step_mut(file, owner).map(|step| &mut step.action)
            else {
                return Err(gone());
            };
            if new == New::ElseIf {
                otherwise_if.push(Branch {
                    comment: None,
                    when: compare(CompareOp::Below, "close", "open"),
                    then: Vec::new(),
                });
                let index = otherwise_if.len() - 1;
                return Ok(format!("{owner}/action/if/otherwise_if/{index}"));
            }
            if !otherwise.is_empty() {
                return Err(gone());
            }
            // An empty one is not kept, so it starts with a rule in it.
            otherwise.push(
                Action::Close {
                    id: None,
                    part: None,
                }
                .into(),
            );
            return Ok(format!("{owner}/action/if/otherwise/0"));
        }
        New::If => Action::If {
            when: compare(CompareOp::Above, "close", "open"),
            then: Vec::new(),
            otherwise_if: Vec::new(),
            otherwise: Vec::new(),
        },
        New::Buy => enter(Side::Buy),
        New::Sell => enter(Side::Sell),
        New::Protect => Action::Protect {
            id: None,
            name: None,
            part: None,
            protection: Protection {
                stop: Some(Level::Percent(Expr::Number(1.0))),
                ..Protection::default()
            },
        },
        New::Close => Action::Close {
            id: None,
            part: None,
        },
        New::Cancel => Action::Cancel { id: None },
        New::Set => Action::Set {
            name: file
                .remembered
                .first()
                .map_or_else(|| free_name(file, "value"), |kept| kept.name.clone()),
            value: name("close"),
        },
    };
    let (list, index) = landing(file, chosen);
    steps_mut(file, &list)
        .ok_or_else(gone)?
        .insert(index, action.into());
    Ok(format!("{list}/{index}"))
}

fn new_list(file: &StrategyFile) -> List {
    List {
        name: free_name(file, "list"),
        comment: None,
        of: Item::Number,
    }
}

fn remove(file: &mut StrategyFile, place: &str) -> Result<(), String> {
    fn from<T>(list: &mut Vec<T>, index: usize) -> Result<(), String> {
        if index < list.len() {
            list.remove(index);
            Ok(())
        } else {
            Err(gone())
        }
    }
    if let Some(index) = item(place, "/settings") {
        return from(&mut file.settings, index);
    }
    if let Some(index) = item(place, "/calculations") {
        return from(&mut file.calculations, index);
    }
    if let Some(index) = item(place, "/remembered") {
        return from(&mut file.remembered, index);
    }
    if let Some(index) = item(place, "/lists") {
        return from(&mut file.lists, index);
    }
    if let Some((owner, index)) = branch_of(place) {
        let Some(Action::If { otherwise_if, .. }) =
            step_mut(file, owner).map(|step| &mut step.action)
        else {
            return Err(gone());
        };
        return from(otherwise_if, index);
    }
    if place.ends_with("/otherwise") {
        steps_mut(file, place).ok_or_else(gone)?.clear();
        return Ok(());
    }
    let (list, index) = place.rsplit_once('/').ok_or_else(gone)?;
    let index = index.parse().map_err(|_| gone())?;
    from(steps_mut(file, list).ok_or_else(gone)?, index)
}

#[cfg(test)]
#[path = "strategy_edit_tests.rs"]
mod tests;
