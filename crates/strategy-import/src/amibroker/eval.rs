//! Follows a formula's statements and works out what each value is here.

use std::collections::{BTreeSet, HashMap, HashSet};

use flinttrade_strategy::file::{
    Calculation, CandleSize, Clock, CompareOp, Expr, Larger, MathOp, Setting, Step, StrategyFile,
    SymbolRef,
};
use flinttrade_strategy::words::{self, CANDLE_WORDS, Kind};

use super::Read;
use super::loops::{AFTER, Loop};
use super::syntax::{Does, Node, Stmt};
use super::trades::Stop;
use crate::pine::names;
use crate::pine::value::{add, choose, compare, each, math, mul, name, num, rewrite, size};
use crate::python::value::{Kinds, ago, all, any, is_not_zero, kind, minus, not, now, pick, plain};

/// The largest a value may grow before it is given up.
const LARGEST: usize = 400;
/// The most calls of the formula's own functions.
const MOST_CALLS: u32 = 2000;

/// What a part of a formula stands for.
#[derive(Debug, Clone, PartialEq)]
pub enum What {
    Expr(Expr),
    /// The candle's time as AmiBroker writes it, 93000 for 9:30.
    Time,
    /// A time the user can change.
    Clock(Expr),
    Text(String),
    /// Something only drawing uses.
    Style,
    /// Nothing this import can use, and why.
    Unknown(String),
}

impl From<Expr> for What {
    fn from(expr: Expr) -> Self {
        Self::Expr(expr)
    }
}

/// Other candles than the strategy's own.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub size: CandleSize,
    /// Another instrument.
    pub of: Option<SymbolRef>,
}

impl Frame {
    fn larger(&self) -> Larger {
        Larger {
            candle: self.size,
            of: self.of.clone(),
            previous: false,
        }
    }
}

/// A value under a name, and the statements it comes from.
#[derive(Debug, Clone, PartialEq)]
pub struct Val {
    pub what: What,
    pub from: BTreeSet<usize>,
    /// The candles its prices are of, when not the strategy's own.
    pub frame: Option<Frame>,
}

/// What became of a statement.
#[derive(Debug, Clone, Default)]
pub struct Fate {
    pub first: usize,
    pub last: usize,
    pub depth: u32,
    pub is_used: bool,
    pub refused: Option<String>,
    pub changed: Vec<String>,
}

struct Function<'a> {
    inputs: &'a [String],
    body: &'a [Stmt],
    from: usize,
}

#[derive(Default)]
pub struct Scope {
    pub names: HashMap<String, Val>,
    local: BTreeSet<String>,
    answer: Option<What>,
}

pub struct Reader<'a> {
    pub file: StrategyFile,
    pub kinds: Kinds,
    /// The settings' numbers as they are.
    pub settings: HashMap<String, f64>,
    pub fates: Vec<Fate>,
    globals: HashMap<String, Val>,
    pub scopes: Vec<Scope>,
    functions: HashMap<String, Function<'a>>,
    calls: u32,
    /// The statement being read.
    pub at: usize,
    /// The statements that what is being read comes from.
    pub reading: BTreeSet<usize>,
    /// The statements that decide whether this one is reached.
    asked: BTreeSet<usize>,
    /// How many unanswered questions this statement depends on.
    pub unsure: u32,
    pub frame: Option<Frame>,
    /// The name what is being read will get.
    pub naming: Option<String>,
    /// What each `ExRem` was made from: its result, and its two inputs.
    pub first_only: Vec<(Expr, Expr, Expr)>,
    pub stops: Vec<Stop>,
    pub options: HashMap<String, (What, usize)>,
    /// The four delays, and their statement.
    pub delays: Option<([f64; 4], usize)>,
    /// What the loops do on every candle, before the orders.
    pub steps: Vec<Step>,
    /// The names those steps change.
    pub kept: HashSet<String>,
    /// What those that change once on every candle are given.
    pub made: HashMap<String, Expr>,
    /// Names as they were first written.
    pub written: HashMap<String, String>,
    /// The loop over the candles being read.
    pub inside: Option<Loop>,
}

impl<'a> Reader<'a> {
    pub fn new(candle: CandleSize, count: usize) -> Self {
        Self {
            file: StrategyFile::new("AmiBroker formula", candle),
            kinds: Kinds::new(),
            settings: HashMap::new(),
            fates: vec![Fate::default(); count],
            globals: HashMap::new(),
            scopes: Vec::new(),
            functions: HashMap::new(),
            calls: 0,
            at: 0,
            reading: BTreeSet::new(),
            asked: BTreeSet::new(),
            unsure: 0,
            frame: None,
            naming: None,
            first_only: Vec::new(),
            stops: Vec::new(),
            options: HashMap::new(),
            delays: None,
            steps: Vec::new(),
            kept: HashSet::new(),
            made: HashMap::new(),
            written: HashMap::new(),
            inside: None,
        }
    }

    pub fn global(&self, own: &str) -> Option<&Val> {
        self.globals.get(own)
    }

    /// Says what is different here about the statement being read.
    pub fn changed(&mut self, reason: &str) {
        let changed = &mut self.fates[self.at].changed;
        if !changed.iter().any(|own| own == reason) {
            changed.push(reason.to_owned());
        }
    }

    pub fn run(&mut self, statements: &'a [Stmt]) {
        for statement in statements {
            if self.scopes.last().is_some_and(|own| own.answer.is_some()) {
                break;
            }
            self.statement(statement);
        }
    }

    pub fn refuse(&mut self, id: usize, reason: String) {
        self.fates[id].refused.get_or_insert(reason);
    }

    fn statement(&mut self, statement: &'a Stmt) {
        let id = statement.id;
        let (before, asked) = (self.at, self.asked.clone());
        self.at = id;
        let fate = &mut self.fates[id];
        (fate.first, fate.last, fate.depth) = (statement.first, statement.last, statement.depth);
        let outer = std::mem::replace(&mut self.reading, asked);
        self.reading.insert(id);
        self.naming = None;
        match &statement.does {
            Does::Nothing => {}
            Does::Include => {
                self.fates[id].is_used = true;
                self.refuse(
                    id,
                    "it takes in another file, which isn't here; put that file's text in its place"
                        .to_owned(),
                );
            }
            Does::Value(node) => {
                if let Err(reason) = self.value(node)
                    && *node != Node::Outside
                {
                    self.refuse(id, reason);
                    // A call by itself does something, and it isn't known what.
                    if matches!(node, Node::Call(..)) {
                        self.fates[id].is_used = true;
                    }
                }
            }
            Does::Function(own, inputs, body) => {
                let function = Function {
                    inputs,
                    body,
                    from: id,
                };
                self.functions.insert(own.to_lowercase(), function);
            }
            Does::Local(names) => {
                if let Some(scope) = self.scopes.last_mut() {
                    scope
                        .local
                        .extend(names.iter().map(|own| own.to_lowercase()));
                }
            }
            Does::Return(value) => {
                let answer = match value {
                    _ if self.unsure > 0 => {
                        Err("its function gives its answer inside an if".to_owned())
                    }
                    None => Ok(What::Style),
                    Some(value) => self.value(value),
                };
                let answer = answer.unwrap_or_else(|reason| {
                    self.refuse(id, reason.clone());
                    What::Unknown(reason)
                });
                if let Some(scope) = self.scopes.last_mut() {
                    scope.answer = Some(answer);
                }
            }
            Does::Loop(names, is_outside) => {
                if *is_outside {
                    self.outside();
                }
                let reason = "only a for over all candles is read, and this is another kind of loop or a switch";
                for own in names {
                    self.give(own, What::Unknown(reason.to_owned()));
                }
                self.refuse(id, reason.to_owned());
            }
            Does::For(first, still, after, inside) => {
                self.over_candles(statement, [first, still, after], inside);
            }
            Does::Break | Does::Continue => {
                self.refuse(id, "it is not inside a loop that is read here".to_owned());
            }
            Does::If(when, then, otherwise) => self.branch(when, then, otherwise),
        }
        self.reading = outer;
        self.at = before;
    }

    /// What another program is asked to do can't be known.
    fn outside(&mut self) {
        self.fates[self.at].is_used = true;
        self.changed("it calls another program, perhaps to place orders; here the strategy places its own orders, from Buy, Sell, Short and Cover");
    }

    fn branch(&mut self, when: &'a Node, then: &'a [Stmt], otherwise: &'a [Stmt]) {
        let id = self.at;
        let answer = self.value(when).and_then(|what| {
            let answer = self.truth(what)?;
            if self.is_data(&answer) {
                return Err(
                    "this if asks about candles, and AmiBroker answers an if only once for all of them"
                        .to_owned(),
                );
            }
            Ok(answer)
        });
        let asked = self.asked.clone();
        self.asked.extend(self.reading.iter().copied());
        match answer {
            Ok(Expr::Truth(answer)) => self.run(if answer { then } else { otherwise }),
            answer => {
                if let Err(reason) = &answer {
                    self.refuse(id, reason.clone());
                }
                self.unsure += 1;
                let start = self.names().clone();
                self.run(then);
                let first = std::mem::replace(self.names(), start.clone());
                self.run(otherwise);
                let second = std::mem::replace(self.names(), start);
                self.unsure -= 1;
                self.join(&answer, first, second);
            }
        }
        self.asked = asked;
    }

    pub fn names(&mut self) -> &mut HashMap<String, Val> {
        match self.scopes.last_mut() {
            Some(scope) => &mut scope.names,
            None => &mut self.globals,
        }
    }

    /// Joins what two branches of an `if` left behind.
    fn join(
        &mut self,
        answer: &Read<Expr>,
        first: HashMap<String, Val>,
        mut second: HashMap<String, Val>,
    ) {
        let mut names: Vec<String> = first.keys().chain(second.keys()).cloned().collect();
        names.sort();
        names.dedup();
        let mut first = first;
        for own in names {
            let (a, b) = (first.remove(&own), second.remove(&own));
            if a == b {
                if let Some(a) = a {
                    self.names().insert(own, a);
                }
                continue;
            }
            let mut from = self.reading.clone();
            for side in [&a, &b].into_iter().flatten() {
                from.extend(side.from.iter().copied());
            }
            let frame = a.as_ref().or(b.as_ref()).and_then(|own| own.frame.clone());
            let expr = |side: Option<Val>| match side.map(|own| own.what) {
                None => Ok(Expr::Missing),
                Some(What::Expr(expr)) => Ok(expr),
                Some(What::Unknown(reason)) => Err(reason),
                Some(_) => Err("it is one of two things that can't be joined".to_owned()),
            };
            let what = match (answer.clone(), expr(a), expr(b)) {
                (Ok(answer), Ok(a), Ok(b)) => {
                    let (a, b) = self.alike(a, b);
                    What::Expr(pick(&answer, a, b))
                }
                (Err(reason), ..) | (_, Err(reason), _) | (_, _, Err(reason)) => {
                    What::Unknown(reason)
                }
            };
            self.names().insert(own, Val { what, from, frame });
        }
    }

    /// Gives a name a value, as a calculation of its own when it is one.
    fn give(&mut self, own: &str, what: What) {
        let key = own.to_lowercase();
        self.written
            .entry(key.clone())
            .or_insert_with(|| own.to_owned());
        let mut foreign = false;
        let what = match what {
            What::Expr(expr) if size(&expr) > LARGEST => {
                What::Unknown("this is too long to be read".to_owned())
            }
            What::Expr(expr) if self.is_foreign() && self.is_data(&expr) => {
                // It has a value on each of the strategy's candles, so it can
                // be read after the prices come back too.
                let larger = self.frame.as_ref().map(Frame::larger);
                foreign = true;
                match self.others_in(&expr, larger.as_ref()) {
                    0 => What::Expr(self.keep(own, expr, larger)),
                    _ if matches!(expr, Expr::Name(_)) => What::Expr(expr),
                    _ => What::Unknown("it is worked out from two kinds of candles; do that after RestorePriceArrays".to_owned()),
                }
            }
            What::Expr(expr) if self.frame.is_none() => {
                let base = match key.as_str() {
                    "buy" | "sell" | "short" | "cover" => format!("{key}_signal"),
                    _ => own.to_owned(),
                };
                What::Expr(self.calculation(&base, expr))
            }
            other => other,
        };
        let val = Val {
            what,
            from: self.reading.clone(),
            frame: if foreign { None } else { self.frame.clone() },
        };
        self.give_all(&key, val);
    }

    /// Puts a value under a name, in the function or for the whole formula.
    pub fn give_all(&mut self, key: &str, val: Val) {
        let is_local = self.scopes.last().is_some_and(|scope| {
            scope.names.contains_key(key)
                || scope.local.contains(key)
                || !self.globals.contains_key(key) && !super::trades::is_own(key)
        });
        if is_local {
            self.names().insert(key.to_owned(), val);
        } else {
            self.globals.insert(key.to_owned(), val);
        }
    }

    /// A name no other value has.
    pub fn fresh(&self, base: &str) -> String {
        let is_free = |own: &str| {
            !self.kinds.contains_key(own)
                && !self.kept.contains(own)
                && !self.file.settings.iter().any(|set| set.name == own)
        };
        if is_free(base) {
            return base.to_owned();
        }
        let mut count = 2;
        loop {
            let own = format!("{base}_{count}");
            if is_free(&own) {
                return own;
            }
            count += 1;
        }
    }

    pub fn calculation(&mut self, base: &str, value: Expr) -> Expr {
        if matches!(
            value,
            Expr::Name(_) | Expr::Truth(_) | Expr::Missing | Expr::Clock(_)
        ) || plain(&value).is_some()
        {
            return value;
        }
        self.keep(base, value, None)
    }

    /// A value worked out on larger candles.
    pub fn larger(&mut self, base: &str, value: Expr, larger: Larger) -> Expr {
        self.keep(base, value, Some(larger))
    }

    fn keep(&mut self, base: &str, value: Expr, larger: Option<Larger>) -> Expr {
        if self.is_kept(&value) {
            if larger.is_none() {
                return self.kept_as(base, value);
            }
            let reason =
                "it puts a value that a loop makes on larger candles, which isn't read yet";
            self.refuse(self.at, reason.to_owned());
            return Expr::Missing;
        }
        let mut known = self.file.calculations.iter();
        if let Some(known) = known.find(|own| own.value == value && own.larger == larger) {
            return name(&known.name);
        }
        let own = self.fresh(&names::plain(base));
        self.kinds.insert(own.clone(), kind(&value, &self.kinds));
        self.file.calculations.push(Calculation {
            name: own.clone(),
            comment: None,
            larger,
            value,
        });
        Expr::Name(own)
    }

    /// Whether the prices are another instrument's, on candles of the
    /// strategy's own size.
    fn is_foreign(&self) -> bool {
        let frame = self.frame.as_ref();
        frame.is_some_and(|f| f.of.is_some() && f.size == self.file.prices.candle)
    }

    /// How many names in a value were worked out on other candles than these.
    fn others_in(&self, expr: &Expr, here: Option<&Larger>) -> usize {
        let mut count = 0;
        each(expr, &mut |part| {
            if let Expr::Name(own) = part {
                let mut known = self.file.calculations.iter();
                let known = known.find(|c| c.name == *own);
                count += usize::from(known.is_some_and(|c| c.larger.as_ref() != here));
            }
        });
        count
    }

    /// Whether a name's value was worked out on the candles being read now.
    fn is_of_frame(&self, expr: &Expr) -> bool {
        let (Expr::Name(own), Some(frame)) = (expr, &self.frame) else {
            return false;
        };
        let mut known = self.file.calculations.iter();
        known.any(|c| c.name == *own && c.larger.as_ref() == Some(&frame.larger()))
    }

    pub fn setting(&mut self, setting: Setting, of: Kind) -> Expr {
        let own = setting.name.clone();
        self.kinds.insert(own.clone(), of);
        self.file.settings.push(setting);
        Expr::Name(own)
    }

    /// A value with the calculations on the strategy's own candles put in
    /// their place.
    pub fn written_out(&self, expr: &Expr) -> Expr {
        let written = rewrite(expr, &mut |part| {
            let Expr::Name(own) = part else {
                return Ok(None);
            };
            if let Some(made) = self.made.get(own) {
                return Ok(Some(self.written_out(made)));
            }
            let mut known = self.file.calculations.iter();
            let known = known.find(|known| known.name == *own && known.larger.is_none());
            Ok(known.map(|known| self.written_out(&known.value)))
        });
        written.unwrap_or_else(|_| expr.clone())
    }

    /// Whether a value can differ from candle to candle.
    pub fn is_data(&self, expr: &Expr) -> bool {
        let mut found = false;
        each(expr, &mut |part| {
            found |= match part {
                Expr::Name(own) => !self.file.settings.iter().any(|set| set.name == *own),
                Expr::Past { .. } => true,
                Expr::Call { name, inputs } => {
                    inputs.is_empty() || matches!(name.as_str(), "atr" | "adx" | "sar")
                }
                _ => false,
            };
        });
        found
    }

    /// What a name holds, noting where that comes from.
    pub fn known(&mut self, own: &str) -> Read<Option<What>> {
        let key = own.to_lowercase();
        let local = self.scopes.last().and_then(|scope| scope.names.get(&key));
        let Some(val) = local.or_else(|| self.globals.get(&key)).cloned() else {
            return Ok(None);
        };
        self.reading.extend(val.from.iter().copied());
        match val.what {
            What::Unknown(reason) if reason == AFTER => Err(format!("it uses {own} {AFTER}")),
            What::Unknown(_) => Err(format!("it uses {own}, which could not be converted")),
            What::Expr(expr)
                if val.frame != self.frame && self.is_data(&expr) && !self.is_of_frame(&expr) =>
            {
                // A calculation of the strategy's own candles, read again
                // inside a TimeFrameSet, or the other way round.
                Err(format!(
                    "it uses {own} with candles of another size; put TimeFrameExpand around it"
                ))
            }
            what => Ok(Some(what)),
        }
    }

    pub fn value(&mut self, node: &'a Node) -> Read<What> {
        if !matches!(node, Node::Call(..)) {
            self.naming = None;
        }
        Ok(match node {
            Node::Number(number) => num(*number).into(),
            Node::Text(text) => What::Text(text.clone()),
            Node::Name(own) if self.is_inside() => self.name_inside(own)?,
            Node::Name(own) => match self.known(own)? {
                Some(what) => what,
                None => super::library::word(own)?,
            },
            Node::Give(own, value) if self.is_inside() => self.give_inside(own, None, value)?,
            Node::GiveOne(own, at, value) if self.is_inside() => {
                self.give_inside(own, Some(at), value)?
            }
            Node::One(of, at) if self.is_inside() => self.one_inside(of, at)?,
            Node::Give(own, value) => {
                self.naming = Some(own.clone());
                let value = self.value(value);
                self.naming = None;
                let value = value.unwrap_or_else(|reason| {
                    self.refuse(self.at, reason.clone());
                    What::Unknown(reason)
                });
                self.give(own, value.clone());
                // `Buy = Sell = 0` gives both the same.
                match value {
                    What::Expr(_) => {
                        let key = own.to_lowercase();
                        let local = self.scopes.last().and_then(|own| own.names.get(&key));
                        let own = local.or_else(|| self.globals.get(&key));
                        own.map_or(value, |own| own.what.clone())
                    }
                    other => other,
                }
            }
            Node::GiveOne(own, ..) => {
                let reason = "it changes one certain candle by itself";
                self.give(own, What::Unknown(reason.to_owned()));
                return Err(reason.to_owned());
            }
            Node::One(..) => return Err("it reads one certain candle by itself".to_owned()),
            Node::Outside => {
                self.outside();
                return Err("it asks another program".to_owned());
            }
            Node::Before("-", of) => {
                let of = self.value(of)?;
                minus(self.number(of)?).into()
            }
            Node::Before(_, of) => {
                let of = self.value(of)?;
                not(self.truth(of)?).into()
            }
            Node::Between(sign, a, b) => {
                let (a, b) = (self.value(a)?, self.value(b)?);
                self.between(sign, a, b)?
            }
            Node::Call(own, inputs) => {
                let key = own.to_lowercase();
                if self.functions.contains_key(&key) {
                    self.own_function(own, &key, inputs)?
                } else {
                    let what = self.library(own, &key, inputs)?;
                    if let What::Expr(expr) = &what {
                        self.check_kept(expr)?;
                    }
                    what
                }
            }
        })
    }

    fn own_function(&mut self, own: &str, key: &str, inputs: &'a [Node]) -> Read<What> {
        self.naming = None;
        self.calls += 1;
        if self.calls > MOST_CALLS || self.scopes.len() > 20 {
            return Err("its functions call each other too often".to_owned());
        }
        let mut given = Vec::new();
        for input in inputs {
            given.push(match self.value(input) {
                Ok(what) => what,
                Err(reason) => What::Unknown(reason),
            });
        }
        let Some(function) = self.functions.get(key) else {
            return Err(format!("{own} isn't read here"));
        };
        let (names, body, from) = (function.inputs, function.body, function.from);
        if names.len() != given.len() {
            return Err(format!("{own} takes {} values", names.len()));
        }
        self.reading.insert(from);
        let mut scope = Scope::default();
        for (own, what) in names.iter().zip(given) {
            let val = Val {
                what,
                from: self.reading.clone(),
                frame: self.frame.clone(),
            };
            scope.names.insert(own.to_lowercase(), val);
        }
        self.scopes.push(scope);
        let asked = std::mem::replace(&mut self.asked, self.reading.clone());
        // An `if` around the call does not make the answer unsure.
        let unsure = std::mem::take(&mut self.unsure);
        let mut read = BTreeSet::new();
        for statement in body {
            if self.scopes.last().is_some_and(|own| own.answer.is_some()) {
                break;
            }
            self.statement(statement);
            if matches!(statement.does, Does::Return(_)) {
                read.insert(statement.id);
            }
        }
        // The answer comes from every value the function named.
        let scope = self.scopes.pop().unwrap_or_default();
        for val in scope.names.values() {
            read.extend(val.from.iter().copied());
        }
        self.unsure = unsure;
        self.asked = asked;
        self.reading.extend(read);
        match scope.answer {
            Some(What::Unknown(_)) => Err(format!("it uses {own}, which could not be converted")),
            Some(what) => Ok(what),
            None => Ok(What::Style),
        }
    }

    pub fn number(&self, what: What) -> Read<Expr> {
        match what {
            What::Expr(expr) => Ok(match kind(&expr, &self.kinds) {
                Kind::Truth => match expr {
                    Expr::Truth(truth) => num(f64::from(u8::from(truth))),
                    expr => choose(expr, num(1.0), num(0.0)),
                },
                Kind::Text => return Err("it counts with a text".to_owned()),
                _ => expr,
            }),
            What::Time => Ok(add(
                mul(name("hour"), num(10_000.0)),
                mul(name("minute"), num(100.0)),
            )),
            What::Clock(_) => Err("it counts with a time the user can change".to_owned()),
            What::Text(_) => Err("it counts with a text".to_owned()),
            What::Style => Err("it reads something that is only drawn".to_owned()),
            What::Unknown(reason) => Err(reason),
        }
    }

    pub fn truth(&self, what: What) -> Read<Expr> {
        match what {
            What::Expr(Expr::Missing) => Ok(Expr::Truth(false)),
            What::Expr(expr) if kind(&expr, &self.kinds) == Kind::Truth => Ok(expr),
            other => self.number(other).map(is_not_zero),
        }
    }

    /// Two values of the same kind.
    pub fn alike(&self, a: Expr, b: Expr) -> (Expr, Expr) {
        let is_truth = |expr: &Expr| kind(expr, &self.kinds) == Kind::Truth;
        let as_truth = |expr: Expr| match plain(&expr) {
            Some(0.0) => Some(Expr::Truth(false)),
            Some(1.0) => Some(Expr::Truth(true)),
            _ if expr == Expr::Missing => Some(Expr::Truth(false)),
            _ => None,
        };
        match (is_truth(&a), is_truth(&b)) {
            (true, false) => match as_truth(b.clone()) {
                Some(b) => (a, b),
                None => (self.number(a.into()).unwrap_or(Expr::Missing), b),
            },
            (false, true) => {
                let (b, a) = self.alike(b, a);
                (a, b)
            }
            _ => (a, b),
        }
    }

    fn between(&mut self, sign: &str, a: What, b: What) -> Read<What> {
        let op = match sign {
            "and" => {
                let parts = [self.truth(a)?, self.truth(b)?];
                return Ok(all(parts).into());
            }
            "or" => {
                let parts = [self.truth(a)?, self.truth(b)?];
                return Ok(any(parts).into());
            }
            "&" | "|" => {
                let is_truth = |what: &What| match what {
                    What::Expr(expr) => {
                        kind(expr, &self.kinds) == Kind::Truth
                            || matches!(plain(expr), Some(0.0 | 1.0))
                    }
                    _ => false,
                };
                if !is_truth(&a) || !is_truth(&b) {
                    return Err(format!(
                        "{sign} joins the bits of two numbers, which isn't read here"
                    ));
                }
                let parts = [self.truth(a)?, self.truth(b)?];
                return Ok(if sign == "&" { all(parts) } else { any(parts) }.into());
            }
            "==" => CompareOp::Equal,
            "!=" => CompareOp::NotEqual,
            "<" => CompareOp::Below,
            "<=" => CompareOp::AtMost,
            ">" => CompareOp::Above,
            ">=" => CompareOp::AtLeast,
            _ => return self.sum(sign, a, b),
        };
        self.asks(op, a, b).map(What::Expr)
    }

    fn sum(&mut self, sign: &str, a: What, b: What) -> Read<What> {
        if matches!(a, What::Text(_) | What::Style) || matches!(b, What::Text(_) | What::Style) {
            return Ok(What::Style);
        }
        let (a, b) = (self.number(a)?, self.number(b)?);
        let op = match sign {
            "+" => MathOp::Add,
            "-" => MathOp::Subtract,
            "*" => MathOp::Multiply,
            "/" => MathOp::Divide,
            "%" => MathOp::Remainder,
            "^" => return Ok(crate::pine::value::call("power", [a, b]).into()),
            _ => return Err(format!("{sign} isn't read here")),
        };
        Ok(math(op, a, b).into())
    }

    fn asks(&mut self, op: CompareOp, a: What, b: What) -> Read<Expr> {
        let turned = match op {
            CompareOp::Above => CompareOp::Below,
            CompareOp::AtLeast => CompareOp::AtMost,
            CompareOp::Below => CompareOp::Above,
            CompareOp::AtMost => CompareOp::AtLeast,
            same => same,
        };
        match (a, b) {
            (What::Time, What::Clock(clock)) => Ok(compare(op, name("time"), clock)),
            (a @ What::Clock(_), What::Time) => self.asks(turned, What::Time, a),
            (What::Time, What::Expr(expr)) if plain(&expr).is_some() => {
                Ok(at_time(op, plain(&expr).unwrap_or(0.0)))
            }
            (What::Expr(expr), What::Time) if plain(&expr).is_some() => {
                self.asks(turned, What::Time, What::Expr(expr))
            }
            (What::Text(text), What::Expr(expr)) | (What::Expr(expr), What::Text(text))
                if kind(&expr, &self.kinds) == Kind::Text =>
            {
                Ok(compare(op, expr, Expr::Text(text)))
            }
            (What::Text(a), What::Text(b)) => Ok(match op {
                CompareOp::Equal => Expr::Truth(a == b),
                CompareOp::NotEqual => Expr::Truth(a != b),
                _ => return Err("it compares two texts".to_owned()),
            }),
            (What::Expr(a), What::Expr(b)) => {
                let is_truth = |expr: &Expr| kind(expr, &self.kinds) == Kind::Truth;
                let (a, b) = if is_truth(&a) != is_truth(&b) {
                    self.alike(a, b)
                } else {
                    (a, b)
                };
                // `x == True` is x, and `x == False` the opposite.
                for (own, other) in [(&a, &b), (&b, &a)] {
                    if let Expr::Truth(wanted) = other {
                        match op {
                            CompareOp::Equal if *wanted => return Ok(own.clone()),
                            CompareOp::NotEqual if !*wanted => return Ok(own.clone()),
                            CompareOp::Equal | CompareOp::NotEqual => return Ok(not(own.clone())),
                            _ => {}
                        }
                    }
                }
                if is_truth(&a) {
                    let (a, b) = (self.number(a.into())?, self.number(b.into())?);
                    return Ok(compare(op, a, b));
                }
                if op == CompareOp::NotEqual && self.is_new_day(&a, &b) {
                    return Ok(name("new_day"));
                }
                let now = |expr| now(expr, &HashMap::new());
                if let (Some(a), Some(b)) = (now(&a), now(&b)) {
                    return Ok(Expr::Truth(match op {
                        CompareOp::Above => a > b,
                        CompareOp::AtLeast => a >= b,
                        CompareOp::Below => a < b,
                        CompareOp::AtMost => a <= b,
                        #[allow(clippy::float_cmp)] // as AmiBroker compares them
                        CompareOp::Equal => a == b,
                        #[allow(clippy::float_cmp)]
                        CompareOp::NotEqual => a != b,
                    }));
                }
                Ok(compare(op, a, b))
            }
            (a, b) => {
                let (a, b) = (self.number(a)?, self.number(b)?);
                Ok(compare(op, a, b))
            }
        }
    }

    /// Whether two values are the date and the date of the candle before.
    fn is_new_day(&self, a: &Expr, b: &Expr) -> bool {
        let (a, b) = (self.written_out(a), self.written_out(b));
        let is = |now: &Expr, before: &Expr| {
            [name("day_of_month"), super::library::date()].contains(now)
                && *before == ago(now.clone(), num(1.0))
        };
        is(&a, &b) || is(&b, &a)
    }

    /// Whether an expression reads the candle and not only what it is given.
    pub fn reads_candle(own: &str) -> bool {
        CANDLE_WORDS.iter().any(|word| word.name == own)
            || words::find_call(own).is_some_and(|word| {
                word.inputs
                    .first()
                    .is_none_or(|input| !matches!(input.name, "source" | "a" | "when"))
            })
    }
}

/// The candle's time compared with a time written as 151459.
fn at_time(op: CompareOp, number: f64) -> Expr {
    let whole = number.max(0.0).trunc();
    let (hour, minute, second) = (
        (whole / 10_000.0).trunc(),
        (whole / 100.0).trunc() % 100.0,
        whole % 100.0,
    );
    let minutes = hour * 60.0 + minute;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // below 1440
    let clock = (minute < 60.0 && minutes < 1440.0)
        .then(|| Clock::from_minutes(minutes as u16))
        .flatten();
    let Some(clock) = clock else {
        // No candle opens that late.
        return Expr::Truth(matches!(
            op,
            CompareOp::Below | CompareOp::AtMost | CompareOp::NotEqual
        ));
    };
    // A candle opens on a full minute.
    let op = match op {
        _ if second == 0.0 && number >= 0.0 => op,
        CompareOp::Above | CompareOp::AtLeast => CompareOp::Above,
        CompareOp::Below | CompareOp::AtMost => CompareOp::AtMost,
        CompareOp::Equal => return Expr::Truth(false),
        CompareOp::NotEqual => return Expr::Truth(true),
    };
    compare(op, name("time"), Expr::Clock(clock))
}
