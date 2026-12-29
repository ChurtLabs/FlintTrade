//! What the libraries' own strategies do with the signals a script gives
//! them, and the indicators a script makes itself.

use std::collections::HashMap;

use flinttrade_strategy::file::{CompareOp, Expr, Protection, Side};
use ruff_python_ast::{CmpOp, Stmt};
use ruff_text_size::{Ranged, TextRange};

use super::orders::{Amount, Ask};
use super::steps::{assigned, own_name};
use super::value::{Read, Val, all, any, either_of, is_flat, minus, now, pick};
use super::{Phase, Reader, pairs};
use crate::Mark;
use crate::pine::value::{above, add, below, call, compare, mul, name, num, sub};

type Named<'a> = Vec<(String, Val<'a>)>;

/// Everything asked of a library's own strategy at the start.
pub fn is_signal_word(own: &str) -> bool {
    matches!(
        own,
        "signal_add" | "set_signal" | "set_trailing_sl" | "set_trailing_pct" | "set_atr_periods"
    )
}

pub fn market(side: Side, amount: Amount) -> Ask {
    Ask {
        side,
        amount,
        limit: None,
        trigger: None,
        trail: None,
        protection: Protection::default(),
    }
}

impl<'a> Reader<'a> {
    /// `signal_add`, `set_signal` and what goes with them.
    pub fn set_signal(&mut self, own: &str, args: &[Val<'a>], mut named: Named<'a>) -> Read<()> {
        let at = self.at;
        let mut take = |word: &str, index: usize| {
            let known = named.iter().position(|(own, _)| own == word);
            known
                .map(|known| named.remove(known).1)
                .or_else(|| args.get(index).cloned())
        };
        if self.phase != Phase::Start {
            return Err("it changes its signals while the test runs".to_owned());
        }
        match own {
            "signal_add" => {
                let (kind, signal) = (take("sigtype", 0), take("signal", 1));
                let (Some(Val::Path(kind)), Some(signal)) = (kind, signal) else {
                    return Err("its signal can't be read".to_owned());
                };
                self.add_signal(&kind, signal, at);
            }
            "set_signal" => {
                let entry = take("entry_size", 0).ok_or("it has no signal")?;
                self.signals
                    .retain(|(kind, ..)| kind != "entry" && kind != "exit");
                if let Some(exit) = take("exit_portion", 1).filter(|exit| *exit != Val::None) {
                    self.signals.push(("exit".to_owned(), exit, at));
                }
                self.signals.push(("entry".to_owned(), entry, at));
            }
            "set_trailing_sl" => {
                let by = take("n_atr", 0).map_or(Ok(num(6.0)), |val| self.number(&val))?;
                self.trail = Some((by, at));
            }
            "set_atr_periods" => {
                let periods = take("periods", 0).map_or(Ok(num(100.0)), |val| self.number(&val))?;
                self.atr = Some(periods);
            }
            _ => {
                self.trail = Some((num(6.0), at));
                self.signals.push((
                    "trail".to_owned(),
                    Val::Unknown("its trailing stop follows by a percentage it works out from the whole test, the future included; use set_trailing_sl".to_owned()),
                    at,
                ));
            }
        }
        self.is_used();
        Ok(())
    }

    pub fn add_signal(&mut self, kind: &str, signal: Val<'a>, at: TextRange) {
        let kind = kind.rsplit('.').next().unwrap_or_default();
        let kind = kind.trim_start_matches("SIGNAL_").to_owned();
        self.signals.push((kind, signal, at));
    }

    /// Whether every signal of a kind passes, and no when there is none.
    fn signal(&mut self, kind: &str, op: Option<CmpOp>) -> Read<Expr> {
        let own: Vec<Val<'a>> = self
            .signals
            .iter()
            .filter(|(known, ..)| known == kind)
            .map(|(_, val, _)| val.clone())
            .collect();
        if own.is_empty() {
            return Ok(Expr::Truth(false));
        }
        let zero = Val::Expr(num(0.0));
        let asks: Vec<Expr> = own
            .iter()
            .map(|val| match op {
                _ if matches!(val, Val::Unknown(_)) => self.truth(val),
                Some(op) => self.compare_two(op, val, &zero),
                None => self.truth(val),
            })
            .collect::<Read<_>>()?;
        Ok(all(asks))
    }

    /// The signals of a kind and of those turned round.
    fn signals_of(&mut self, kind: &str, op: CmpOp) -> Read<Expr> {
        let turned = if op == CmpOp::Gt {
            CmpOp::Lt
        } else {
            CmpOp::Gt
        };
        Ok(any([
            self.signal(kind, Some(op))?,
            self.signal(&format!("{kind}_INV"), Some(turned))?,
            self.signal(&format!("{kind}_ANY"), None)?,
        ]))
    }

    /// What Backtrader's `SignalStrategy` does before the script's own
    /// `next`.
    pub fn backtrader_signals(&mut self) {
        let Some(at) = self.signals.first().map(|(_, _, at)| *at) else {
            return;
        };
        let all: Vec<TextRange> = self.signals.iter().map(|(_, _, at)| *at).collect();
        self.aside(at, |reader| {
            if let Some(problem) = reader.sizer_problem.clone() {
                return Err(problem);
            }
            if reader.params.contains_key("_accumulate") {
                return Err(
                    "it adds to an open position on every signal, which isn't read yet".to_owned(),
                );
            }
            let has =
                |reader: &Self, kind: &str| reader.signals.iter().any(|(own, ..)| own == kind);
            let (up, down) = (CmpOp::Gt, CmpOp::Lt);
            let long = reader.signal("LONGSHORT", Some(up))?;
            let short = reader.signal("LONGSHORT", Some(down))?;
            let long_enter = reader.signals_of("LONG", up)?;
            let short_enter = reader.signals_of("SHORT", down)?;
            let long_exit = reader.signals_of("LONGEXIT", down)?;
            let short_exit = reader.signals_of("SHORTEXIT", up)?;
            // Its opposite closes it, unless exits are given.
            let unless = |given: bool, ask: Expr| if given { Expr::Truth(false) } else { ask };
            let long_turn = unless(has(reader, "LONGEXIT"), short_enter.clone());
            let short_turn = unless(has(reader, "SHORTEXIT"), long_enter.clone());
            let long_leave = reader.signals_of("LONG", down)?;
            let long_leave = unless(has(reader, "LONGEXIT"), long_leave);
            let short_leave = reader.signals_of("SHORT", up)?;
            let short_leave = unless(has(reader, "SHORTEXIT"), short_leave);

            let buys = any([long.clone(), long_enter]);
            let sells = any([short.clone(), short_enter]);
            let long_turns = any([short.clone(), long_turn]);
            let long_closes = any([short, long_exit, long_leave]);
            let short_turns = any([long.clone(), short_turn]);
            let short_closes = any([long, short_exit, short_leave]);
            let order = |reader: &mut Self, side| {
                let ask = market(side, reader.sizer.clone());
                reader.aside(at, |reader| reader.send(&ask));
            };
            // Out of one side, and into the other when that is asked too.
            let out = |reader: &mut Self, turns: &Expr, closes: &Expr, side| {
                reader.fork(
                    turns.clone(),
                    None,
                    &mut |reader| {
                        reader.aside(at, Self::close_all);
                        order(reader, side);
                    },
                    &mut |reader| {
                        reader.fork(
                            closes.clone(),
                            None,
                            &mut |reader| reader.aside(at, Self::close_all),
                            &mut |_| {},
                        );
                    },
                );
            };
            reader.fork(
                is_flat(),
                Some("Backtrader's own rules for signals.".to_owned()),
                &mut |reader| {
                    reader.fork(
                        buys.clone(),
                        None,
                        &mut |reader| order(reader, Side::Buy),
                        &mut |reader| {
                            reader.fork(
                                sells.clone(),
                                None,
                                &mut |reader| order(reader, Side::Sell),
                                &mut |_| {},
                            );
                        },
                    );
                },
                &mut |reader| {
                    reader.fork(
                        above(name("position"), num(0.0)),
                        None,
                        &mut |reader| out(reader, &long_turns, &long_closes, Side::Sell),
                        &mut |reader| out(reader, &short_turns, &short_closes, Side::Buy),
                    );
                },
            );
            Ok(())
        });
        for at in all {
            self.aside(at, |_| Ok(()));
        }
    }

    /// What `super().next()` does once no class of the script is left: the
    /// rules of backtesting.py's own strategies.
    pub fn library_next(&mut self) {
        let mut own: Vec<&str> = self
            .made_from
            .iter()
            .filter_map(|base| base.strip_prefix("backtesting.lib."))
            .map(|base| {
                if base == "SignalStrategy" {
                    "signal"
                } else {
                    "trail"
                }
            })
            .collect();
        // Each calls the next one first.
        own.reverse();
        for own in own {
            if own == "trail" {
                self.trail_next();
            } else {
                self.signal_next();
            }
        }
    }

    fn signal_next(&mut self) {
        let of = |reader: &Self, kind: &str| {
            let mut signals = reader.signals.iter();
            signals
                .find(|(own, ..)| own == kind)
                .map(|(_, val, at)| (val.clone(), *at))
        };
        if let Some((exit, at)) = of(self, "exit") {
            self.aside(at, |reader| {
                let exit = reader.number(&exit)?;
                let sizes = reader.outcomes(&exit).unwrap_or_default();
                if sizes.is_empty() || sizes.iter().any(|size| ![0.0, 1.0, -1.0].contains(size)) {
                    return Err(
                        "it closes a part of each trade; use close_position with a percent"
                            .to_owned(),
                    );
                }
                for (sign, side) in [(1.0, Side::Buy), (-1.0, Side::Sell)] {
                    if !sizes.contains(&sign) {
                        continue;
                    }
                    let holds = |op| compare(op, name("position"), num(0.0));
                    let (signal, held) = if side == Side::Buy {
                        (above(exit.clone(), num(0.0)), holds(CompareOp::Above))
                    } else {
                        (below(exit.clone(), num(0.0)), holds(CompareOp::Below))
                    };
                    reader.fork(
                        all([held, signal]),
                        None,
                        &mut |reader| reader.aside(at, Self::close_all),
                        &mut |_| {},
                    );
                }
                Ok(())
            });
        }
        if let Some((entry, at)) = of(self, "entry") {
            self.aside(at, |reader| {
                let entry = reader.number(&entry)?;
                let sizes = reader
                    .outcomes(&entry)
                    .ok_or("how much it buys or sells can't be told")?;
                let mut asks = Vec::new();
                for side in [Side::Buy, Side::Sell] {
                    let sign = if side == Side::Buy { 1.0 } else { -1.0 };
                    let own: Vec<f64> = sizes
                        .iter()
                        .map(|size| size * sign)
                        .filter(|size| *size > 0.0)
                        .collect();
                    let Some(first) = own.first() else {
                        continue;
                    };
                    let (when, size) = if side == Side::Buy {
                        (above(entry.clone(), num(0.0)), entry.clone())
                    } else {
                        (below(entry.clone(), num(0.0)), minus(entry.clone()))
                    };
                    let amount = if own.iter().all(|size| size == first) {
                        reader.backtesting_size(Some(num(*first)))?
                    } else if own.iter().all(|size| *size >= 1.0) {
                        Amount::Units(size)
                    } else if own.iter().all(|size| *size < 1.0) {
                        reader.backtesting_size(Some(num(*first)))?;
                        Amount::Percent(mul(size, num(100.0)))
                    } else {
                        return Err(
                            "it sizes some entries in units and others as a part of the account"
                                .to_owned(),
                        );
                    };
                    asks.push((when, market(side, amount)));
                }
                let order = |reader: &mut Self, ask: &Ask| {
                    reader.aside(at, |reader| reader.send(ask));
                };
                match asks.as_slice() {
                    [(when, ask)] => reader.fork(
                        when.clone(),
                        None,
                        &mut |reader| order(reader, ask),
                        &mut |_| {},
                    ),
                    [(when, ask), (other, turned)] => reader.fork(
                        when.clone(),
                        None,
                        &mut |reader| order(reader, ask),
                        &mut |reader| {
                            reader.fork(
                                other.clone(),
                                None,
                                &mut |reader| order(reader, turned),
                                &mut |_| {},
                            );
                        },
                    ),
                    _ => {}
                }
                Ok(())
            });
        }
    }

    fn trail_next(&mut self) {
        let (by, at) = match (&self.trail, self.made_from.first()) {
            (Some(trail), _) => trail.clone(),
            // It trails by six ranges when nothing else is asked for.
            (None, Some(_)) => {
                let class = self
                    .methods
                    .values()
                    .map(|own| own.name.range())
                    .min_by_key(Ranged::start);
                (num(6.0), class.unwrap_or_default())
            }
            _ => return,
        };
        if let Some((_, Val::Unknown(reason), at)) = self
            .signals
            .iter()
            .find(|(own, ..)| own == "trail")
            .cloned()
        {
            self.refuse(at, &reason);
            return;
        }
        let periods = self.atr.clone().unwrap_or(num(100.0));
        self.aside(at, |reader| {
            let before = super::value::ago(name("close"), num(1.0));
            let range = sub(
                call("max", [name("high"), before.clone()]),
                call("min", [name("low"), before]),
            );
            let range = reader.calculation("true_range", range);
            let atr = reader.calculation("average_range", call("sma", [range, periods]));
            reader.changed("until the average range has a value, backtesting.py takes a later one, and here the stop starts with the first");
            let far = mul(atr, by);
            let mut failed = None;
            reader.fork(
                compare(CompareOp::NotEqual, name("position"), num(0.0)),
                Some("Moves the stop with the price.".to_owned()),
                &mut |reader| {
                    let Some(stop) = reader.level("sl") else {
                        return;
                    };
                    let sides = [Side::Buy, Side::Sell].map(|side| {
                        reader.reach.iter().any(
                            |pos| matches!(pos, super::orders::Pos::Held(own, _) if *own == side),
                        )
                    });
                    let long = either_of("max", name(&stop), sub(name("close"), far.clone()));
                    let short = either_of("min", name(&stop), add(name("close"), far.clone()));
                    let new = match sides {
                        [true, false] => long,
                        [false, true] => short,
                        _ => pick(&above(name("position"), num(0.0)), long, short),
                    };
                    failed = reader.set_level("sl", &Val::Expr(new)).err();
                },
                &mut |_| {},
            );
            failed.map_or(Ok(()), Err)
        });
    }

    /// Every number a value can be, when they are few.
    pub fn outcomes(&self, expr: &Expr) -> Option<Vec<f64>> {
        let join = |a: Option<Vec<f64>>, b: Option<Vec<f64>>| {
            let mut all = a?;
            for number in b? {
                if !all.contains(&number) {
                    all.push(number);
                }
            }
            (all.len() <= 24).then_some(all)
        };
        if let Some(number) = now(expr, &self.settings) {
            return Some(vec![number]);
        }
        match expr {
            Expr::Missing => Some(Vec::new()),
            Expr::Name(own) => {
                let mut known = self.file.calculations.iter();
                let known = known.find(|known| known.name == *own)?;
                self.outcomes(&known.value)
            }
            Expr::Past { of, .. } => self.outcomes(of),
            Expr::Minus(of) => Some(self.outcomes(of)?.iter().map(|own| -own).collect()),
            Expr::Choose {
                when,
                then,
                otherwise,
            } => {
                let mut rest = self.outcomes(otherwise)?;
                // `x if x != 1 else 0` is never 1.
                if let Expr::Compare {
                    op: CompareOp::Equal,
                    left,
                    right,
                } = &**when
                    && left == otherwise
                    && let Some(gone) = now(right, &self.settings)
                {
                    rest.retain(|own| *own != gone);
                }
                join(self.outcomes(then), Some(rest))
            }
            Expr::Call { name, inputs } if name == "value_when" => self.outcomes(inputs.get(1)?),
            Expr::Call { name, inputs } if name == "or_else" => join(
                self.outcomes(inputs.first()?),
                self.outcomes(inputs.get(1)?),
            ),
            Expr::Math { op, left, right } => {
                let (left, right) = (self.outcomes(left)?, self.outcomes(right)?);
                let mut all = Vec::new();
                for a in &left {
                    for b in &right {
                        let sum = Expr::Math {
                            op: *op,
                            left: Box::new(num(*a)),
                            right: Box::new(num(*b)),
                        };
                        all = join(Some(all), Some(vec![now(&sum, &HashMap::new())?]))?;
                    }
                }
                Some(all)
            }
            _ => None,
        }
    }

    /// An indicator the script makes from `bt.Indicator`, written out where
    /// it is used.
    pub fn own_indicator(
        &mut self,
        own: &str,
        args: Vec<Val<'a>>,
        named: Named<'a>,
    ) -> Read<Val<'a>> {
        let Some(class) = self.classes.get(own).copied() else {
            return Err(format!("{own} isn't read here"));
        };
        let family = self.family(class);
        let is_indicator = family.iter().any(|class| {
            self.bases(class).iter().any(|base| {
                matches!(
                    base.as_str(),
                    "backtrader.Indicator" | "backtrader.indicator.Indicator"
                )
            })
        });
        if !is_indicator {
            return Ok(Val::Unknown(format!("{own} isn't read here")));
        }
        let methods = std::mem::take(&mut self.methods);
        let chains = std::mem::take(&mut self.chains);
        let made_from = std::mem::take(&mut self.made_from);
        let params = std::mem::take(&mut self.params);
        let me = std::mem::take(&mut self.state.me);
        let hint = self.hint.take();
        let done = self.deeper(|reader| {
            reader.functions(&family);
            let mut lines = Vec::new();
            for class in family.iter().rev() {
                for statement in &class.body {
                    reader.indicator_statement(statement, &mut lines)?;
                }
            }
            for (own, val) in named {
                if !reader.params.contains_key(&own) {
                    return Err(format!("its indicator has no parameter called {own}"));
                }
                reader.params.insert(own, val);
            }
            for (index, val) in args.into_iter().enumerate() {
                if index == 0 {
                    reader.state.me.insert("data".to_owned(), val.clone());
                    reader
                        .state
                        .me
                        .insert("datas".to_owned(), Val::Tuple(vec![val.clone()]));
                }
                reader.state.me.insert(format!("data{index}"), val);
            }
            reader.run_indicator(&lines)
        });
        self.methods = methods;
        self.chains = chains;
        self.made_from = made_from;
        self.params = params;
        self.state.me = me;
        self.hint = hint;
        done
    }

    /// The lines and parameters of an indicator's class.
    fn indicator_statement(&mut self, statement: &'a Stmt, lines: &mut Vec<String>) -> Read<()> {
        let Stmt::Assign(own) = statement else {
            return Ok(());
        };
        let [ruff_python_ast::Expr::Name(target)] = own.targets.as_slice() else {
            return Ok(());
        };
        match target.id.as_str() {
            "lines" => {
                let given = self.eval(&own.value)?;
                let parts = match given {
                    Val::Tuple(parts) => parts,
                    one => vec![one],
                };
                for part in parts {
                    let Val::Text(line) = part else {
                        return Err("its indicator's lines can't be read".to_owned());
                    };
                    lines.push(line);
                }
            }
            "params" => {
                for (own, value, _) in pairs(&own.value) {
                    let val = self.eval_kept(value);
                    self.params.insert(own.to_owned(), val);
                }
            }
            "plotinfo" | "plotlines" | "alias" => return Ok(()),
            other => {
                let val = self.eval_kept(&own.value);
                self.state.me.insert(other.to_owned(), val);
            }
        }
        let (first, last) = (self.line_at(own.start()), self.line_at(own.end()));
        let depth = self.depth_at(own.start());
        self.marks
            .set(first, last, depth, Mark::Converted, &[], super::is_blank);
        Ok(())
    }

    fn run_indicator(&mut self, lines: &[String]) -> Read<Val<'a>> {
        if let Some(function) = self.methods.get("__init__").copied() {
            self.run_function(function, true, Vec::new(), Vec::new())?;
        }
        for own in ["once", "prenext", "nextstart"] {
            if self.methods.contains_key(own) {
                return Err(format!(
                    "its own indicator has a {own}, which isn't read yet"
                ));
            }
        }
        if let Some(function) = self.methods.get("next").copied() {
            // What it keeps from candle to candle can't be written out.
            let mut keeps = None;
            for statement in &function.body {
                assigned(statement, &mut |target, is_whole| {
                    if let Some(own) = own_name(target)
                        && (is_whole || !matches!(own, "lines" | "l"))
                    {
                        keeps = Some(own);
                    }
                });
            }
            if let Some(own) = keeps {
                return Err(format!(
                    "its own indicator keeps {own} from candle to candle, which isn't read yet"
                ));
            }
            self.run_function(function, true, Vec::new(), Vec::new())?;
        }
        let mut found = Vec::new();
        for line in lines {
            let val = match self.state.me.get(line) {
                Some(val) => self.number(&val.clone())?,
                None => return Err(format!("its own indicator gives {line} no value")),
            };
            let expr = self.calculation(line, val);
            self.needed(expr.clone());
            found.push((line.clone(), expr));
        }
        if found.is_empty() {
            return Err("its own indicator has no lines".to_owned());
        }
        Ok(Val::Lines(found))
    }

    /// `addminperiod`: the strategy waits for so many candles.
    pub fn wait_for(&mut self, count: &Val<'a>) -> Read<()> {
        let count = self.number(count)?;
        if let Some(count) = now(&count, &self.settings).filter(|count| *count > 1.0) {
            self.needed(super::value::ago(name("close"), num(count - 1.0)));
        }
        self.is_used();
        Ok(())
    }
}
