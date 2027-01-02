//! Pine's calculations over values the rules change.
//!
//! The file works its calculations out from prices, before the rules run. One
//! over a value of the rules is kept by the rules themselves: an average in a
//! few remembered values, one over the last values in a list. Like Pine's, it
//! takes the candles on which its line is reached.

use flinttrade_strategy::file::{Action, Change, CompareOp, Expr, Item, List, Remembered};
use flinttrade_strategy::words::Kind;

use super::value::{self, Val, add, call, choose, div, mul, name, num, sub};
use super::{Block, Place, Read, Reader};

/// What a calculation became, so that one written twice is kept once.
type Done = Vec<(Expr, Expr)>;

impl Reader<'_> {
    /// Keeps every calculation in `value` that reads a value of the rules.
    pub fn keep_all(&mut self, value: Val, word: &str) -> Read<Val> {
        let mut done = Done::new();
        match value {
            Val::Expr(expr) => Ok(self.keep_in(&expr, word, &mut done)?.into()),
            Val::Flag(expr) => Ok(Val::Flag(self.keep_in(&expr, word, &mut done)?)),
            Val::Tuple(values) => {
                let mut all = Vec::new();
                for value in values {
                    all.push(match value {
                        Val::Expr(expr) => self.keep_in(&expr, word, &mut done)?.into(),
                        value => value,
                    });
                }
                Ok(Val::Tuple(all))
            }
            value => Ok(value),
        }
    }

    fn keep_in(&mut self, expr: &Expr, word: &str, done: &mut Done) -> Read<Expr> {
        if self.is_prices(expr) {
            return Ok(expr.clone());
        }
        value::rewrite(expr, &mut |part| {
            let Expr::Call { name, inputs } = part else {
                return Ok(None);
            };
            if self.is_prices(part) || !is_over_candles(name) {
                return Ok(None);
            }
            if let Some((_, kept)) = done.iter().find(|(known, _)| known == part) {
                return Ok(Some(kept.clone()));
            }
            if !self.loops.is_empty() {
                return Err(format!(
                    "{word} reads a value the rules change, inside a loop"
                ));
            }
            let mut given = Vec::new();
            for input in inputs {
                given.push(self.keep_in(input, word, done)?);
            }
            self.note("it starts from the first candle the strategy runs on");
            let kept = self.work_out(name, &given, word, done)?;
            done.push((part.clone(), kept.clone()));
            Ok(Some(kept))
        })
    }

    /// One calculation, its inputs already worked out on this candle.
    fn work_out(&mut self, of: &str, inputs: &[Expr], word: &str, done: &mut Done) -> Read<Expr> {
        let source = match &inputs[0] {
            known @ Expr::Name(_) => known.clone(),
            source => self.now(&format!("{of}_of"), source.clone()),
        };
        let missing = call("is_missing", [source.clone()]);
        let known = value::not(missing);
        let more = |index: usize| inputs.get(index).cloned().unwrap_or(Expr::Missing);
        let length = more(1);
        let mut again = |reader: &mut Self, of: &str, inputs: Vec<Expr>| {
            let wanted = call(of, inputs);
            reader.keep_in(&wanted, word, done)
        };
        Ok(match of {
            "ema" | "rma" => {
                let by = if of == "ema" {
                    div(num(2.0), add(length.clone(), num(1.0)))
                } else {
                    div(num(1.0), length.clone())
                };
                self.smooth(of, &source, known, length, by)
            }
            "rsi" => {
                let change = self.now("rsi_change", call("change", [source]));
                let rise = call("max", [change.clone(), num(0.0)]);
                let fall = call("max", [Expr::Minus(Box::new(change)), num(0.0)]);
                let rise = again(self, "rma", vec![rise, length.clone()])?;
                let fall = again(self, "rma", vec![fall, length])?;
                let ratio = add(num(1.0), div(rise, fall.clone()));
                let usual = sub(num(100.0), div(num(100.0), ratio));
                let usual = choose(value::equal(fall.clone(), num(0.0)), num(100.0), usual);
                let missing = call("is_missing", [fall]);
                self.now("rsi", choose(missing, Expr::Missing, usual))
            }
            "macd" | "macd_signal" | "macd_histogram" => {
                let fast = again(self, "ema", vec![source.clone(), more(1)])?;
                let slow = again(self, "ema", vec![source, more(2)])?;
                let line = sub(fast, slow);
                if of == "macd" {
                    return Ok(line);
                }
                let signal = again(self, "ema", vec![line.clone(), more(3)])?;
                if of == "macd_signal" {
                    signal
                } else {
                    sub(line, signal)
                }
            }
            "candles_since" => {
                let count = self.kept_value("candles_since", Kind::Number, Expr::Missing);
                let mut yes = Block::default();
                yes.push(self.line, set(&count, num(0.0)));
                let mut no = Block::default();
                no.push(self.line, set(&count, add(name(&count), num(1.0))));
                self.when(vec![(source, yes)], no);
                name(&count)
            }
            "value_when" => {
                let kind = self.kind(&more(1));
                let last = self.kept_value("value_when", kind, Expr::Missing);
                let mut yes = Block::default();
                yes.push(self.line, set(&last, more(1)));
                self.when(vec![(source, yes)], Block::default());
                name(&last)
            }
            "total_so_far" | "total_today" => {
                let sum = self.kept_value(of, Kind::Number, num(0.0));
                let from = if of == "total_today" {
                    choose(name("new_day"), num(0.0), name(&sum))
                } else {
                    name(&sum)
                };
                let with = add(from, call("or_else", [source, num(0.0)]));
                self.before.push(self.line, set(&sum, with));
                name(&sum)
            }
            _ => self.over_list(of, &source, known, inputs, word)?,
        })
    }

    /// A moving average that remembers only itself: the plain average of the
    /// first values, then each new one by a part.
    fn smooth(&mut self, of: &str, source: &Expr, known: Expr, length: Expr, by: Expr) -> Expr {
        let line = self.kept_value(of, Kind::Number, Expr::Missing);
        let sum = self.kept_value(&format!("{of}_sum"), Kind::Number, num(0.0));
        let count = self.kept_value(&format!("{of}_count"), Kind::Number, num(0.0));
        let mut first = Block::default();
        first.push(self.line, set(&sum, add(name(&sum), source.clone())));
        first.push(self.line, set(&count, add(name(&count), num(1.0))));
        let mut full = Block::default();
        full.push(self.line, set(&line, div(name(&sum), length.clone())));
        let is_full = value::equal(name(&count), length);
        self.push_if(vec![(is_full, None, full)], Block::default(), &mut first);
        let mut next = Block::default();
        let moved = add(name(&line), mul(sub(source.clone(), name(&line)), by));
        next.push(self.line, set(&line, moved));
        let mut then = Block::default();
        let is_new = call("is_missing", [name(&line)]);
        self.push_if(vec![(is_new, None, first)], next, &mut then);
        self.when(vec![(known, then)], Block::default());
        name(&line)
    }

    /// A calculation over the last values, which a list holds.
    fn over_list(
        &mut self,
        of: &str,
        source: &Expr,
        known: Expr,
        inputs: &[Expr],
        word: &str,
    ) -> Read<Expr> {
        let mut length = inputs.get(1).cloned().unwrap_or(Expr::Missing);
        // It is compared with the values before it.
        if of == "percent_rank" {
            length = add(length, num(1.0));
        }
        let list = self.fresh(&format!("{of}_values"));
        let all = name(&list);
        let size = call("list_size", [all.clone()]);
        let average = call("list_average", [all.clone()]);
        let spread = |by: f64| {
            let deviation = call("list_deviation", [all.clone()]);
            let times = inputs.get(2).cloned().unwrap_or(num(1.0));
            add(
                average.clone(),
                mul(deviation, mul(times, value::negative(by))),
            )
        };
        let found = match of {
            "sma" | "bollinger_middle" => average.clone(),
            "total" => call("list_total", [all.clone()]),
            "highest" => call("list_highest", [all.clone()]),
            "lowest" => call("list_lowest", [all.clone()]),
            "bollinger_upper" => spread(1.0),
            "bollinger_lower" => spread(-1.0),
            "percentile" => {
                let percent = inputs.get(2).cloned().unwrap_or(num(50.0));
                call("list_percentile", [all.clone(), percent])
            }
            "wma"
            | "mean_deviation"
            | "percent_rank"
            | "candles_since_highest"
            | "candles_since_lowest" => Expr::Missing,
            _ => {
                return Err(format!(
                    "{word} reads a value the rules change, and FlintTrade works it out from prices only"
                ));
            }
        };
        self.remember_name(&list, Kind::Number, Place::Rules);
        self.file.lists.push(List {
            name: list.clone(),
            comment: None,
            of: Item::Number,
        });
        let mut then = Block::default();
        let change = |how| Action::Change {
            list: list.clone(),
            how,
        };
        then.push(self.line, change(Change::Add(source.clone())));
        let mut cut = Block::default();
        cut.push(self.line, change(Change::Remove(num(0.0))));
        let is_long = value::above(size.clone(), length.clone());
        self.push_if(vec![(is_long, None, cut)], Block::default(), &mut then);
        self.when(vec![(known, then)], Block::default());
        let found = if found == Expr::Missing {
            self.walk(of, source, &all, &size, &length)
        } else {
            found
        };
        let is_full = value::compare(CompareOp::AtLeast, size, length);
        Ok(self.now(of, choose(is_full, found, Expr::Missing)))
    }

    /// What needs a look at each value of the list, the oldest first.
    fn walk(&mut self, of: &str, source: &Expr, all: &Expr, size: &Expr, length: &Expr) -> Expr {
        let counter = self.fresh("place");
        self.remember_name(&counter, Kind::Number, Place::Rules);
        let item = call("list_item", [all.clone(), name(&counter)]);
        let found = self.now(&format!("{of}_found"), num(0.0));
        let (next, answer) = match of {
            "wma" => {
                // The newest counts most.
                let weight = add(name(&counter), num(1.0));
                let weights = mul(length.clone(), add(length.clone(), num(1.0)));
                let next = add(found.clone(), mul(item, weight));
                (next, div(found.clone(), div(weights, num(2.0))))
            }
            "percent_rank" => {
                let counts = value::compare(CompareOp::AtMost, item, source.clone());
                let next = add(found.clone(), choose(counts, num(1.0), num(0.0)));
                let others = sub(length.clone(), num(1.0));
                // It is not above itself.
                let share = div(sub(found.clone(), num(1.0)), others);
                (next, mul(num(100.0), share))
            }
            "mean_deviation" => {
                let middle = self.now("average", call("list_average", [all.clone()]));
                let next = add(found.clone(), call("abs", [sub(item, middle)]));
                (next, div(found.clone(), length.clone()))
            }
            _ => {
                // Of equal values the newest counts.
                let edge = if of == "candles_since_highest" {
                    "list_highest"
                } else {
                    "list_lowest"
                };
                let is_it = value::equal(item, call(edge, [all.clone()]));
                let next = choose(is_it, name(&counter), found.clone());
                (next, sub(sub(size.clone(), num(1.0)), found.clone()))
            }
        };
        let mut body = Block::default();
        if let Expr::Name(found) = &found {
            body.push(self.line, set(found, next));
        }
        let repeat = Action::Repeat {
            counter,
            from: num(0.0),
            to: size.clone(),
            body: body.steps,
        };
        self.before
            .push_with(self.line, repeat.into(), vec![body.origins]);
        answer
    }

    /// Names what `value` is on this candle.
    fn now(&mut self, wanted: &str, value: Expr) -> Expr {
        let target = self.fresh(wanted);
        self.remember_name(&target, self.kind(&value), Place::Rules);
        self.before.push(self.line, set(&target, value));
        Expr::Name(target)
    }

    /// A new value kept from candle to candle.
    fn kept_value(&mut self, wanted: &str, kind: Kind, start: Expr) -> String {
        let target = self.fresh(wanted);
        self.remember_name(&target, kind, Place::Rules);
        self.file.remembered.push(Remembered {
            name: target.clone(),
            comment: None,
            start,
        });
        target
    }

    /// Adds an `if` before the statement being read.
    fn when(&mut self, questions: Vec<(Expr, Block)>, otherwise: Block) {
        let mut steps = std::mem::take(&mut self.before);
        let questions = questions.into_iter().map(|(when, then)| (when, None, then));
        self.push_if(questions.collect(), otherwise, &mut steps);
        self.before = steps;
    }
}

fn set(target: &str, value: Expr) -> Action {
    Action::Set {
        name: target.to_owned(),
        value,
    }
}

/// Whether a word of the file is worked out over several candles.
fn is_over_candles(word: &str) -> bool {
    matches!(
        word,
        "sma"
            | "ema"
            | "rma"
            | "wma"
            | "rsi"
            | "total"
            | "highest"
            | "lowest"
            | "candles_since_highest"
            | "candles_since_lowest"
            | "total_today"
            | "total_so_far"
            | "mean_deviation"
            | "percentile"
            | "percent_rank"
            | "candles_since"
            | "value_when"
            | "macd"
            | "macd_signal"
            | "macd_histogram"
            | "bollinger_middle"
            | "bollinger_upper"
            | "bollinger_lower"
    )
}
