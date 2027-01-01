//! Loops over the candles. What such a loop does for candle `i` the rules do
//! when that candle finishes, so it must not look at later ones, and what it
//! keeps from one time to the next is a value the rules remember.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::mem;

use flinttrade_strategy::file::{Action, Branch, CompareOp, Expr, MathOp, Remembered, Step};
use flinttrade_strategy::words::Kind;

use super::Read;
use super::eval::{Reader, Val, What};
use super::syntax::{Does, Node, Stmt};
use crate::pine::names;
use crate::pine::value::{add, call, choose, compare, div, each, mul, name, num, sub};
use crate::python::value::{ago, all, any, kind, not, now, plain, reads};

/// Why a value a loop counts with can't be read once it has ended.
pub const AFTER: &str = "after its loop, where AmiBroker has its value on the very last candle, known to no earlier one";
const OTHER_CANDLE: &str = "it reads a candle that can't be told from the loop's own";
pub const WHOLE: &str = "inside a loop it uses all candles of a value at once, without [i]";
const LATER: &str = "it looks at candles that have not come yet";

/// A loop over the candles while it is read.
#[derive(Debug, Clone, Default)]
pub struct Loop {
    /// The name that counts the candles.
    index: String,
    /// How many functions are being read around it.
    depth: usize,
    /// Each name it changes, whether by candle, and what stands for it.
    own: HashMap<String, (bool, String)>,
    /// The counters of the loops in it.
    counters: HashMap<String, String>,
    /// What can't be read, as something it needs can't.
    lost: HashSet<String>,
    /// Whether what is read now has an `[i]` behind it.
    is_whole: bool,
    /// The statements that only draw.
    drawing: BTreeSet<usize>,
}

/// What stands in the brackets of a `for`.
type Head<'a> = [&'a Option<Node>; 3];

fn is_name(node: &Node, own: &str) -> bool {
    matches!(node, Node::Name(name) if name.eq_ignore_ascii_case(own))
}

/// The counter of `for (i = 3; i < 9; i++)`, its start, and how it goes on.
fn head<'a>(head: Head<'a>) -> Read<(&'a str, &'a Node, &'static str, &'a Node)> {
    let reason = "it is not a loop that counts up one by one";
    let [
        Some(Node::Give(own, from)),
        Some(still),
        Some(Node::Give(stepped, step)),
    ] = head
    else {
        return Err(reason.to_owned());
    };
    let is_one = matches!(&**step, Node::Between("+", left, right)
        if is_name(left, own) && **right == Node::Number(1.0));
    match still {
        Node::Between(sign @ ("<" | "<="), left, to)
            if is_one && own.eq_ignore_ascii_case(stepped) && is_name(left, own) =>
        {
            Ok((own, from, sign, to))
        }
        _ => Err(reason.to_owned()),
    }
}

/// Whether the loop goes on to the last candle.
fn is_to_the_end(sign: &str, to: &Node) -> bool {
    match to {
        Node::Name(_) => sign == "<" && is_name(to, "BarCount"),
        Node::Between("-", left, right) => {
            sign == "<=" && is_name(left, "BarCount") && **right == Node::Number(1.0)
        }
        _ => false,
    }
}

/// The names a part of a formula gives a value, and whether by candle.
fn gives(node: &Node, found: &mut Vec<(String, bool)>) {
    match node {
        Node::Number(_) | Node::Text(_) | Node::Name(_) | Node::Outside => {}
        Node::Call(_, inputs) => inputs.iter().for_each(|own| gives(own, found)),
        Node::Before(_, of) => gives(of, found),
        Node::Between(_, a, b) | Node::One(a, b) => {
            gives(a, found);
            gives(b, found);
        }
        Node::Give(own, value) => {
            found.push((own.to_lowercase(), false));
            gives(value, found);
        }
        Node::GiveOne(own, at, value) => {
            found.push((own.to_lowercase(), true));
            gives(at, found);
            gives(value, found);
        }
    }
}

fn given_in(statements: &[Stmt], found: &mut Vec<(String, bool)>) {
    for statement in statements {
        match &statement.does {
            Does::Value(node) | Does::Return(Some(node)) => gives(node, found),
            Does::If(when, then, otherwise) => {
                gives(when, found);
                given_in(then, found);
                given_in(otherwise, found);
            }
            Does::For(first, still, after, inside) => {
                // Its counter is no value of its own.
                if head([first, still, after]).is_err() {
                    for node in [first, still, after].into_iter().flatten() {
                        gives(node, found);
                    }
                }
                given_in(inside, found);
            }
            Does::Loop(names, _) => {
                found.extend(names.iter().map(|own| (own.to_lowercase(), false)));
            }
            _ => {}
        }
    }
}

fn ids(statements: &[Stmt], found: &mut Vec<(usize, usize, usize, u32)>) {
    for statement in statements {
        found.push((
            statement.id,
            statement.first,
            statement.last,
            statement.depth,
        ));
        match &statement.does {
            Does::If(_, then, otherwise) => {
                ids(then, found);
                ids(otherwise, found);
            }
            Does::For(.., inside) => ids(inside, found),
            _ => {}
        }
    }
}

/// Words that read only what they are given, not the candles before.
fn is_of_one_candle(word: &str) -> bool {
    matches!(
        word,
        "abs"
            | "sqrt"
            | "exp"
            | "log"
            | "floor"
            | "ceil"
            | "round"
            | "sign"
            | "max"
            | "min"
            | "or_else"
            | "is_missing"
            | "crosses_above"
            | "crosses_below"
            | "crosses"
    )
}

impl<'a> Reader<'a> {
    /// Whether a value depends on something the loops change.
    pub fn is_kept(&self, expr: &Expr) -> bool {
        let mut found = false;
        each(expr, &mut |part| {
            found |= matches!(part, Expr::Name(own) if self.kept.contains(own));
        });
        found
    }

    /// Checks that a calculation over several candles reads no such value.
    pub fn check_kept(&self, expr: &Expr) -> Read<()> {
        let mut found = None;
        each(expr, &mut |part| {
            if let Expr::Call { name, inputs } = part
                && !is_of_one_candle(name)
                && inputs.iter().any(|input| self.is_kept(input))
            {
                found.get_or_insert_with(|| name.clone());
            }
        });
        found.map_or(Ok(()), |_| {
            Err("it works something out over several candles of a value that a loop makes, which isn't read yet".to_owned())
        })
    }

    /// A value the rules remember.
    fn remember(&mut self, base: &str, start: Expr, of: Kind) -> String {
        let own = self.fresh(&names::plain(base));
        self.kinds.insert(own.clone(), of);
        self.kept.insert(own.clone());
        self.file.remembered.push(Remembered {
            name: own.clone(),
            comment: None,
            start,
        });
        own
    }

    fn set(&mut self, own: &str, value: Expr) {
        let action = Action::Set {
            name: own.to_owned(),
            value,
        };
        self.steps.push(action.into());
    }

    /// Works a value out once on every candle, in the rules.
    pub fn kept_as(&mut self, base: &str, value: Expr) -> Expr {
        let of = kind(&value, &self.kinds);
        let start = match of {
            Kind::Truth => Expr::Truth(false),
            _ => Expr::Missing,
        };
        let own = self.remember(base, start, of);
        self.made.insert(own.clone(), value.clone());
        self.set(&own, value);
        Expr::Name(own)
    }

    /// Whether the first signal came after the last of the second.
    pub fn latch(&mut self, a: &Expr, b: &Expr) -> Expr {
        let own = self.remember("is_on", Expr::Truth(false), Kind::Truth);
        self.set(&own, all([any([name(&own), a.clone()]), not(b.clone())]));
        Expr::Name(own)
    }

    /// A calculation over several candles, worked out by the rules when it
    /// reads what the loops make.
    pub fn over<const MANY: usize>(&mut self, word: &str, inputs: [Expr; MANY]) -> Expr {
        if !inputs.iter().any(|input| self.is_kept(input)) {
            return call(word, inputs);
        }
        let mut inputs = inputs.to_vec();
        let last = inputs.pop().unwrap_or(Expr::Missing);
        let Some(of) = inputs.pop() else {
            // `candles_since`
            let own = self.remember("candles_since", Expr::Missing, Kind::Number);
            self.set(&own, choose(last, num(0.0), add(name(&own), num(1.0))));
            return Expr::Name(own);
        };
        let of = match of {
            Expr::Name(_) => of,
            other => self.kept_as("source", other),
        };
        match word {
            "value_when" => {
                let own = self.remember("value_then", Expr::Missing, Kind::Number);
                self.set(&own, choose(of, last, name(&own)));
                Expr::Name(own)
            }
            "sma" | "total" | "highest" | "lowest" => {
                let own = self.remember(word, Expr::Missing, Kind::Number);
                let back = self.fresh("back");
                self.kinds.insert(back.clone(), Kind::Number);
                self.set(&own, of.clone());
                let before = ago(of, name(&back));
                let value = match word {
                    "highest" => call("max", [name(&own), before]),
                    "lowest" => call("min", [name(&own), before]),
                    _ => add(name(&own), before),
                };
                self.steps.push(
                    Action::Repeat {
                        counter: back,
                        from: num(1.0),
                        to: last.clone(),
                        body: vec![
                            Action::Set {
                                name: own.clone(),
                                value,
                            }
                            .into(),
                        ],
                    }
                    .into(),
                );
                if word == "sma" {
                    // Divided where it is read, so that it is added up whole.
                    return div(Expr::Name(own), last);
                }
                Expr::Name(own)
            }
            "ema" | "rma" => {
                let share = if word == "ema" {
                    div(num(2.0), add(last, num(1.0)))
                } else {
                    div(num(1.0), last)
                };
                let own = self.remember(word, Expr::Missing, Kind::Number);
                let next = add(name(&own), mul(share, sub(of.clone(), name(&own))));
                self.set(
                    &own,
                    call("or_else", [next, call("or_else", [name(&own), of])]),
                );
                Expr::Name(own)
            }
            // Refused by `check_kept`.
            word => call(word, [of, last]),
        }
    }

    pub fn over_candles(&mut self, statement: &'a Stmt, parts: Head<'a>, inside: &'a [Stmt]) {
        let mut given = Vec::new();
        given_in(inside, &mut given);
        let mut all_ids = Vec::new();
        ids(inside, &mut all_ids);
        for (id, first, last, depth) in &all_ids {
            let fate = &mut self.fates[*id];
            (fate.first, fate.last, fate.depth) = (*first, *last, *depth);
        }
        let all_ids: BTreeSet<usize> = all_ids.into_iter().map(|own| own.0).collect();
        let mut lost = HashSet::new();
        let begun = self.begin(parts);
        if let Err(reason) = &begun {
            self.refuse(statement.id, reason.clone());
            lost.extend(given.iter().map(|own| own.0.clone()));
        }
        for (own, by_candle) in &given {
            if given.contains(&(own.clone(), !by_candle)) {
                lost.insert(own.clone());
                self.refuse(
                    statement.id,
                    format!("it changes {own} both as a whole and by candle"),
                );
            }
        }
        // What the loop started from, to begin again once more is lost.
        let before = (
            self.file.remembered.clone(),
            self.kinds.clone(),
            self.kept.clone(),
            self.steps.len(),
        );
        let reading = self.reading.clone();
        let names = self.names().clone();
        loop {
            let known = lost.len();
            self.reading.clone_from(&reading);
            let mut drawing = BTreeSet::new();
            if let Ok((index, from)) = &begun {
                let read = self.read_loop(index, from, &given, inside, lost);
                lost = read.lost;
                drawing = read.drawing;
                self.end_loop(&given, &read.own, &lost, &all_ids, &drawing);
            }
            if begun.is_err() {
                self.end_loop(&given, &HashMap::new(), &lost, &all_ids, &drawing);
            }
            if lost.len() == known {
                return;
            }
            // The loop comes back to lines above the one that was lost.
            self.file.remembered.clone_from(&before.0);
            self.kinds.clone_from(&before.1);
            self.kept.clone_from(&before.2);
            self.steps.truncate(before.3);
            self.names().clone_from(&names);
        }
    }

    /// The name that counts the candles, and the first one.
    fn begin(&mut self, parts: Head<'a>) -> Read<(String, Expr)> {
        if self.inside.is_some() {
            return Err("it is a loop over all candles inside another".to_owned());
        }
        if self.unsure > 0 {
            return Err("it is inside an if, so whether it counts can't be told".to_owned());
        }
        if self.frame.is_some() {
            return Err("it goes through candles of another size".to_owned());
        }
        let (own, from, sign, to) = head(parts)?;
        if !is_to_the_end(sign, to) {
            return Err("only a loop over all candles, up to BarCount, is read".to_owned());
        }
        let from = self.value(from)?;
        let from = self.number(from)?;
        if self.is_data(&from) {
            return Err("where it starts changes from candle to candle".to_owned());
        }
        Ok((own.to_lowercase(), from))
    }

    fn read_loop(
        &mut self,
        index: &str,
        from: &Expr,
        given: &[(String, bool)],
        inside: &'a [Stmt],
        lost: HashSet<String>,
    ) -> Loop {
        let mut own = Loop {
            index: index.to_owned(),
            depth: self.scopes.len(),
            lost,
            ..Loop::default()
        };
        for (key, by_candle) in given {
            if own.lost.contains(key) || own.own.contains_key(key) {
                continue;
            }
            match self.start(key, *by_candle) {
                Ok(kept) => {
                    own.own.insert(key.clone(), (*by_candle, kept));
                }
                Err(reason) => {
                    self.refuse(self.at, reason);
                    own.lost.insert(key.clone());
                }
            }
        }
        self.inside = Some(own);
        self.unsure += 1;
        let outer = mem::take(&mut self.steps);
        self.follow(inside);
        let body = mem::replace(&mut self.steps, outer);
        self.unsure -= 1;
        if now(from, &self.settings).is_some_and(|from| from <= 0.0) && plain(from).is_some() {
            self.steps.extend(body);
        } else if !body.is_empty() {
            let when = compare(CompareOp::AtLeast, name("candle_number"), from.clone());
            self.steps.push(question(when, body, Vec::new()));
        }
        self.inside.take().unwrap_or_default()
    }

    /// Makes a remembered value of what a name holds before the loop.
    fn start(&mut self, key: &str, by_candle: bool) -> Read<String> {
        let first = match self.known(key)? {
            None => Expr::Missing,
            Some(What::Expr(expr)) => expr,
            Some(other) => self.number(other)?,
        };
        let is_signal = matches!(key, "buy" | "sell" | "short" | "cover");
        let base = match self.written.get(key) {
            _ if is_signal => format!("{key}_signal"),
            Some(own) => own.clone(),
            None => key.to_owned(),
        };
        let is_truth = is_signal || kind(&first, &self.kinds) == Kind::Truth;
        let of = if is_truth { Kind::Truth } else { Kind::Number };
        let first = if is_signal {
            self.truth(first.into())?
        } else {
            first
        };
        if !by_candle {
            if self.is_data(&first) {
                return Err(format!(
                    "{key} holds all candles before the loop and one value in it"
                ));
            }
            return Ok(self.remember(&base, first, of));
        }
        let start = if is_truth {
            Expr::Truth(false)
        } else {
            Expr::Missing
        };
        let own = self.remember(&base, start, of);
        // Each candle starts with what the value was before the loop.
        self.set(&own, first);
        Ok(own)
    }

    /// Gives the names what stands for them once the loop has ended.
    fn end_loop(
        &mut self,
        given: &[(String, bool)],
        own: &HashMap<String, (bool, String)>,
        lost: &HashSet<String>,
        all_ids: &BTreeSet<usize>,
        drawing: &BTreeSet<usize>,
    ) {
        let mut from = self.reading.clone();
        from.extend(all_ids.difference(drawing));
        for (key, _) in given {
            let what = match own.get(key) {
                Some((true, kept)) if !lost.contains(key) => What::Expr(name(kept)),
                Some((false, _)) if !lost.contains(key) => What::Unknown(AFTER.to_owned()),
                _ => What::Unknown("its loop could not be read".to_owned()),
            };
            self.give_all(
                key,
                Val {
                    what,
                    from: from.clone(),
                    frame: None,
                },
            );
        }
    }

    fn follow(&mut self, statements: &'a [Stmt]) {
        for statement in statements {
            let before = mem::replace(&mut self.at, statement.id);
            if let Err(reason) = self.follow_one(statement) {
                self.refuse(statement.id, reason);
                let mut given = Vec::new();
                given_in(std::slice::from_ref(statement), &mut given);
                if matches!(statement.does, Does::Value(Node::Call(..))) {
                    // A call by itself does something, and it isn't known what.
                    self.fates[statement.id].is_used = true;
                }
                if let Some(inside) = &mut self.inside {
                    if matches!(
                        statement.does,
                        Does::Break | Does::Continue | Does::Return(_) | Does::Include
                    ) {
                        inside.lost.extend(inside.own.keys().cloned());
                    }
                    inside.lost.extend(given.into_iter().map(|own| own.0));
                }
            }
            self.at = before;
        }
    }

    fn follow_one(&mut self, statement: &'a Stmt) -> Read<()> {
        match &statement.does {
            Does::Nothing | Does::Local(_) => {}
            Does::Value(node) => {
                let what = self.value(node)?;
                if let Some(inside) = &mut self.inside
                    && what == What::Style
                {
                    inside.drawing.insert(statement.id);
                }
            }
            Does::If(when, then, otherwise) => {
                let when = self.value(when)?;
                let when = self.truth(when)?;
                let outer = mem::take(&mut self.steps);
                if when != Expr::Truth(false) {
                    self.follow(then);
                }
                let first = mem::take(&mut self.steps);
                if when != Expr::Truth(true) {
                    self.follow(otherwise);
                }
                let second = mem::replace(&mut self.steps, outer);
                match when {
                    Expr::Truth(_) => self.steps.extend(first.into_iter().chain(second)),
                    _ if first.is_empty() && second.is_empty() => {}
                    when if first.is_empty() => {
                        self.steps.push(question(not(when), second, Vec::new()));
                    }
                    when => self.steps.push(question(when, first, second)),
                }
            }
            Does::For(first, still, after, inside) => {
                let (own, from, sign, to) = head([first, still, after])?;
                let from = self.value(from)?;
                let from = self.number(from)?;
                let to = self.value(to)?;
                let to = self.number(to)?;
                let to = if sign == "<=" { add(to, num(1.0)) } else { to };
                let key = own.to_lowercase();
                let counter = self.fresh(&names::plain(own));
                self.kinds.insert(counter.clone(), Kind::Number);
                let Some(known) = &mut self.inside else {
                    return Err(WHOLE.to_owned());
                };
                if known.counters.contains_key(&key) || known.own.contains_key(&key) {
                    return Err(format!("it counts with {own}, which has a use already"));
                }
                known.counters.insert(key.clone(), counter.clone());
                let outer = mem::take(&mut self.steps);
                self.follow(inside);
                let body = mem::replace(&mut self.steps, outer);
                if let Some(known) = &mut self.inside {
                    known.counters.remove(&key);
                }
                if !body.is_empty() {
                    self.steps.push(
                        Action::Repeat {
                            counter,
                            from,
                            to,
                            body,
                        }
                        .into(),
                    );
                }
            }
            Does::Break => {
                if self
                    .inside
                    .as_ref()
                    .is_none_or(|own| own.counters.is_empty())
                {
                    return Err("it ends the loop before the last candle".to_owned());
                }
                self.steps.push(Action::Leave.into());
            }
            Does::Continue => return Err("it goes on with the next time early".to_owned()),
            Does::Return(_) => return Err("it leaves the function inside a loop".to_owned()),
            Does::Loop(..) => {
                return Err(
                    "it is a while or a switch inside a loop, which isn't read yet".to_owned(),
                );
            }
            Does::Include | Does::Function(..) => {
                return Err("it does not belong inside a loop".to_owned());
            }
        }
        Ok(())
    }

    /// Whether names are read as in the loop itself, not in a function that
    /// it calls.
    pub fn is_inside(&self) -> bool {
        self.inside
            .as_ref()
            .is_some_and(|own| own.depth == self.scopes.len())
    }

    pub fn name_inside(&mut self, own: &str) -> Read<What> {
        let key = own.to_lowercase();
        let Some(inside) = &self.inside else {
            return Err(WHOLE.to_owned());
        };
        let is_whole = inside.is_whole;
        if inside.index == key {
            return Ok(name("candle_number").into());
        }
        if let Some(counter) = inside.counters.get(&key) {
            return Ok(name(counter).into());
        }
        if inside.lost.contains(&key) {
            return Err(format!("it uses {own}, which could not be converted"));
        }
        if let Some((by_candle, kept)) = inside.own.get(&key) {
            return if *by_candle && !is_whole {
                Err(WHOLE.to_owned())
            } else {
                Ok(name(kept).into())
            };
        }
        let what = match self.known(own)? {
            Some(what) => what,
            None => super::library::word(own)?,
        };
        match &what {
            What::Expr(expr) if !is_whole && self.is_data(expr) => Err(WHOLE.to_owned()),
            _ => Ok(what),
        }
    }

    /// How many candles before the loop's own a place in a value is.
    fn back(&self, at: &Expr) -> Read<Expr> {
        let is_loops = |expr: &Expr| reads(expr, "candle_number");
        match at {
            Expr::Name(own) if own == "candle_number" => Ok(num(0.0)),
            Expr::Math {
                op: MathOp::Subtract,
                left,
                right,
            } if is_loops(left) && !is_loops(right) => Ok(add(self.back(left)?, (**right).clone())),
            Expr::Math {
                op: MathOp::Add,
                left,
                right,
            } if is_loops(left) != is_loops(right) => {
                let (own, more) = if is_loops(left) {
                    (left, right)
                } else {
                    (right, left)
                };
                Ok(sub(self.back(own)?, (**more).clone()))
            }
            // A counter of its own, from some candle up to this one.
            expr if !is_loops(expr)
                && self
                    .inside
                    .iter()
                    .flat_map(|own| own.counters.values())
                    .any(|own| reads(expr, own)) =>
            {
                Ok(sub(name("candle_number"), expr.clone()))
            }
            _ => Err(OTHER_CANDLE.to_owned()),
        }
    }

    /// The place in brackets as candles back, never ahead.
    fn place(&mut self, at: &'a Node) -> Read<Expr> {
        let is_whole = self.as_whole(false);
        let at = self.value(at);
        self.as_whole(is_whole);
        let back = self.back(&self.number(at?)?)?;
        if now(&back, &self.settings).is_some_and(|back| back < 0.0) {
            return Err(LATER.to_owned());
        }
        Ok(back)
    }

    fn as_whole(&mut self, is_whole: bool) -> bool {
        self.inside
            .as_mut()
            .is_some_and(|own| mem::replace(&mut own.is_whole, is_whole))
    }

    pub fn one_inside(&mut self, of: &'a Node, at: &'a Node) -> Read<What> {
        let back = self.place(at)?;
        let is_whole = self.as_whole(true);
        let of = self.value(of);
        self.as_whole(is_whole);
        let of = match of? {
            What::Expr(expr) => expr,
            other => self.number(other)?,
        };
        if !self.is_data(&of) {
            return Ok(of.into());
        }
        Ok(ago(of, back).into())
    }

    pub fn give_inside(&mut self, own: &str, at: Option<&'a Node>, value: &'a Node) -> Read<What> {
        let key = own.to_lowercase();
        if let Some(at) = at
            && plain(&self.place(at)?) != Some(0.0)
        {
            return Err("it changes another candle than the one the loop is at".to_owned());
        }
        let value = self.value(value)?;
        let kept = self.inside.as_ref().and_then(|inside| {
            let known = inside.own.get(&key).map(|own| own.1.clone());
            known.filter(|_| !inside.lost.contains(&key))
        });
        let Some(kept) = kept else {
            return Err(format!("it uses {own}, which could not be converted"));
        };
        let value = if self.kinds.get(&kept) == Some(&Kind::Truth) {
            self.truth(value)?
        } else {
            self.number(value)?
        };
        self.set(&kept, value);
        Ok(name(&kept).into())
    }
}

fn question(when: Expr, then: Vec<Step>, otherwise: Vec<Step>) -> Step {
    Action::If {
        when,
        then,
        otherwise_if: Vec::new(),
        otherwise,
    }
    .into()
}

/// Writes an `else` with only a question in it as a further question.
fn flatten(steps: &mut [Step]) {
    for step in steps {
        match &mut step.action {
            Action::If {
                then,
                otherwise_if,
                otherwise,
                ..
            } => {
                flatten(then);
                flatten(otherwise);
                let is_question = matches!(
                    otherwise.as_slice(),
                    [Step {
                        action: Action::If { .. },
                        ..
                    }]
                );
                if is_question
                    && let Some(Action::If {
                        when,
                        then,
                        otherwise_if: more,
                        otherwise: last,
                    }) = otherwise.pop().map(|step| step.action)
                {
                    otherwise_if.push(Branch {
                        comment: None,
                        when,
                        then,
                    });
                    otherwise_if.extend(more);
                    *otherwise = last;
                }
            }
            Action::Repeat { body, .. } => flatten(body),
            _ => {}
        }
    }
}

/// Leaves out what the rules keep and nothing reads.
pub fn drop_unread(
    steps: &mut Vec<Step>,
    names: &mut HashSet<String>,
    see: &impl Fn(&Expr, &mut HashSet<String>),
) {
    loop {
        let known = names.len();
        needed(steps, names, see);
        if names.len() == known {
            break;
        }
    }
    thin(steps, names);
    flatten(steps);
}

/// Notes what the steps that matter read; whether any here matters.
fn needed(
    steps: &[Step],
    names: &mut HashSet<String>,
    see: &impl Fn(&Expr, &mut HashSet<String>),
) -> bool {
    let mut matters = false;
    for step in steps {
        matters |= match &step.action {
            Action::Set { name, value } => {
                let is_read = names.contains(name);
                if is_read {
                    see(value, names);
                }
                is_read
            }
            Action::If {
                when,
                then,
                otherwise,
                ..
            } => {
                let inside = needed(then, names, see) | needed(otherwise, names, see);
                if inside {
                    see(when, names);
                }
                inside
            }
            Action::Repeat { from, to, body, .. } => {
                let inside = needed(body, names, see);
                if inside {
                    see(from, names);
                    see(to, names);
                    // What leaves it early matters as much.
                    leaves(body, names, see);
                }
                inside
            }
            _ => false,
        };
    }
    matters
}

fn leaves(
    steps: &[Step],
    names: &mut HashSet<String>,
    see: &impl Fn(&Expr, &mut HashSet<String>),
) -> bool {
    let mut found = false;
    for step in steps {
        found |= match &step.action {
            Action::Leave => true,
            Action::If {
                when,
                then,
                otherwise,
                ..
            } => {
                let inside = leaves(then, names, see) | leaves(otherwise, names, see);
                if inside {
                    see(when, names);
                }
                inside
            }
            _ => false,
        };
    }
    found
}

fn thin(steps: &mut Vec<Step>, names: &HashSet<String>) {
    steps.retain_mut(|step| match &mut step.action {
        Action::Set { name, .. } => names.contains(name),
        Action::If {
            then, otherwise, ..
        } => {
            thin(then, names);
            thin(otherwise, names);
            !then.is_empty() || !otherwise.is_empty()
        }
        Action::Repeat { body, .. } => {
            thin(body, names);
            body.iter()
                .any(|step| !matches!(step.action, Action::Leave))
        }
        _ => true,
    });
}
