//! What a script's orders do to its one position.
//!
//! Backtrader and backtesting.py keep a net position: a sale closes what was
//! bought, and opens a short position with the rest. An order here opens,
//! adds or closes, so each order is read for every position it can meet.

use flinttrade_strategy::file::{Action, Entry, Expr, Level, Part, Protection, Side, Size, Trail};

use super::Reader;
use super::value::{Read, is_flat, minus, now, plain};
use crate::pine::value::{above, add, below, call, compare, name, num, sub};
use flinttrade_strategy::file::CompareOp;

/// The most sizes of one side kept apart.
const MOST: usize = 4;
const UNSURE: &str = "what it does depends on an earlier order of the same candle";

/// A position; its units when they stay the same.
#[derive(Debug, Clone, PartialEq)]
pub enum Pos {
    Flat,
    Held(Side, Option<Expr>),
}

/// The position as the candle closed, and as the orders of this candle leave
/// it. Nothing is known of the second once an order waits for a price.
#[derive(Debug, Clone, PartialEq)]
pub struct Case {
    pub start: Pos,
    pub after: Option<Pos>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Amount {
    Units(Expr),
    /// A percent of the account.
    Percent(Expr),
}

/// An order as a script asks for it.
pub struct Ask {
    pub side: Side,
    pub amount: Amount,
    pub limit: Option<Expr>,
    pub trigger: Option<Expr>,
    pub trail: Option<Level>,
    pub protection: Protection,
}

#[derive(Debug, Clone, PartialEq)]
enum Does {
    CloseAll,
    Close(Expr),
    Open(Amount),
    /// Whatever the position asks for when the rules run.
    Net,
    Nothing,
}

fn is_all(units: &Expr, side: Side) -> bool {
    let position = name("position");
    *units == call("abs", [position.clone()])
        || match side {
            Side::Buy => *units == position,
            Side::Sell => *units == minus(position),
        }
}

/// The question that tells these positions from the rest, by their sign.
fn question(these: &[Pos], rest: &[Pos]) -> Option<Expr> {
    let signs = |all: &[Pos]| {
        let has = |wanted: Option<Side>| {
            all.iter().any(|pos| match pos {
                Pos::Flat => wanted.is_none(),
                Pos::Held(side, _) => wanted == Some(*side),
            })
        };
        [has(Some(Side::Sell)), has(None), has(Some(Side::Buy))]
    };
    let (own, others) = (signs(these), signs(rest));
    if own.iter().zip(others).any(|(own, other)| *own && other) {
        return None;
    }
    let ask = |op| compare(op, name("position"), num(0.0));
    Some(match (own, others) {
        ([false, true, false], _) => is_flat(),
        (_, [false, true, false]) => ask(CompareOp::NotEqual),
        ([true, false, false], _) => ask(CompareOp::Below),
        ([false, false, true], _) => ask(CompareOp::Above),
        ([true, true, false], _) => ask(CompareOp::AtMost),
        ([false, true, true], _) => ask(CompareOp::AtLeast),
        _ => ask(CompareOp::NotEqual),
    })
}

impl Reader<'_> {
    pub fn add_reach(&mut self, pos: Pos) {
        if let Pos::Held(side, _) = &pos {
            let same = |known: &Pos| matches!(known, Pos::Held(own, _) if own == side);
            if self.reached.contains(&Pos::Held(*side, None)) {
                return;
            }
            let is_new = !self.reached.contains(&pos);
            let count = self.reached.iter().filter(|known| same(known)).count();
            if pos == Pos::Held(*side, None) || is_new && count >= MOST {
                self.reached.retain(|known| !same(known));
                self.reached.push(Pos::Held(*side, None));
                return;
            }
        }
        if !self.reached.contains(&pos) {
            self.reached.push(pos);
        }
    }

    fn lasting(&self, units: Expr) -> Option<Expr> {
        now(&units, &self.settings).map(|_| units)
    }

    fn afters(&self) -> Read<Vec<Pos>> {
        let cases = self.state.cases.iter();
        cases
            .map(|case| case.after.clone().ok_or_else(|| UNSURE.to_owned()))
            .collect()
    }

    /// What a market order does from one position, and what it leaves.
    fn net(&self, case: &Case, ask: &Ask) -> Read<(Does, Vec<Pos>)> {
        let after = case.after.as_ref().ok_or(UNSURE)?;
        let side = ask.side;
        let opened = |units: &Amount| match units {
            Amount::Units(units) => Pos::Held(side, self.lasting(units.clone())),
            Amount::Percent(_) => Pos::Held(side, None),
        };
        let Pos::Held(held, own) = after else {
            return Ok((Does::Open(ask.amount.clone()), vec![opened(&ask.amount)]));
        };
        // All the money is in the shares it holds.
        if *held == Side::Buy
            && matches!(ask.amount, Amount::Percent(_))
            && !self.is_by_columns()
            && !self.is_backtrader()
            && !self.learnt.parts
        {
            return Ok((Does::Nothing, vec![after.clone()]));
        }
        if *held == side {
            let Amount::Units(units) = &ask.amount else {
                return Err("it adds a part of the money that is left to a position; ask first whether there is a position, or give it a number of units".to_owned());
            };
            let sum = match own {
                Some(own) => plain(&add(own.clone(), units.clone())).map(num),
                None => None,
            };
            return Ok((Does::Open(ask.amount.clone()), vec![Pos::Held(side, sum)]));
        }
        // An entry the other way ends at its own size.
        if self.is_by_columns() {
            return Ok((Does::Open(ask.amount.clone()), vec![opened(&ask.amount)]));
        }
        let Amount::Units(units) = &ask.amount else {
            return if self.is_backtrader() {
                // Its sizer gives the whole position.
                Ok((Does::CloseAll, vec![Pos::Flat]))
            } else {
                Err("backtesting.py sizes it by the money the open position leaves; close the position first, or give it a number of units".to_owned())
            };
        };
        let is_start = case.start == *after;
        if own.as_ref() == Some(units) || is_start && is_all(units, *held) {
            return Ok((Does::CloseAll, vec![Pos::Flat]));
        }
        if let (Some(own), Some(count)) = (own.as_ref().and_then(plain), plain(units)) {
            return Ok(if count < own {
                let left = Pos::Held(*held, Some(num(own - count)));
                (Does::Close(units.clone()), vec![left])
            } else {
                let rest = num(count - own);
                let left = Pos::Held(side, Some(rest.clone()));
                (Does::Open(Amount::Units(rest)), vec![left])
            });
        }
        if !is_start {
            return Err(UNSURE.to_owned());
        }
        let after = vec![Pos::Flat, Pos::Held(*held, None), Pos::Held(side, None)];
        Ok((Does::Net, after))
    }

    /// Sends an order.
    pub fn send(&mut self, ask: &Ask) -> Read<()> {
        if self.state.cases.is_empty() {
            return Ok(());
        }
        self.found.parts |= match &ask.amount {
            Amount::Units(_) => true,
            Amount::Percent(part) => plain(part).is_none_or(|part| part < 99.0),
        };
        if ask.limit.is_some() || ask.trigger.is_some() || ask.trail.is_some() {
            return self.wait(ask);
        }
        if self.is_exclusive {
            self.close_first(ask.side)?;
        }
        if !ask.protection.is_empty()
            && !self.is_by_columns()
            && self
                .afters()?
                .iter()
                .any(|after| matches!(after, Pos::Held(side, _) if *side != ask.side))
        {
            return Err("it has its own stop or target and can meet a position the other way; close that position first".to_owned());
        }
        let cases = std::mem::take(&mut self.state.cases);
        let mut answers = Vec::new();
        for case in &cases {
            match self.net(case, ask) {
                Ok((does, afters)) => answers.push((case.start.clone(), does, afters)),
                Err(reason) => {
                    self.state.cases = cases;
                    return Err(reason);
                }
            }
        }
        if answers.iter().any(|(_, does, _)| *does == Does::Nothing) {
            self.changed("backtesting.py has no money left for another order while it holds shares for all of it; here such an order does nothing");
        }
        let is_plain = cases
            .iter()
            .all(|case| case.after.as_ref() == Some(&case.start));
        let steps = self.each(&answers, ask).or_else(|| {
            let is_units = matches!(ask.amount, Amount::Units(_)) && is_plain;
            is_units.then(|| self.whole_net(ask))
        });
        let Some(steps) = steps else {
            self.state.cases = cases;
            return Err(UNSURE.to_owned());
        };
        for (start, _, afters) in answers {
            for after in afters {
                self.add_reach(after.clone());
                let case = Case {
                    start: start.clone(),
                    after: Some(after),
                };
                if !self.state.cases.contains(&case) {
                    self.state.cases.push(case);
                }
            }
        }
        self.state.has_sent = true;
        self.out.extend(steps);
        self.keep_levels(ask);
        Ok(())
    }

    /// Keeps the stop and target an entry starts with.
    fn keep_levels(&mut self, ask: &Ask) {
        let given = [("sl", &ask.protection.stop), ("tp", &ask.protection.target)];
        if !self.learnt.levels.contains(&true) {
            return;
        }
        for (own, level) in given {
            let is_given = matches!(level, Some(Level::Price(_)));
            if !is_given && !self.learnt.levels[usize::from(own == "tp")] {
                continue;
            }
            let Some(kept) = self.level(own) else {
                continue;
            };
            let value = match level {
                Some(Level::Price(price)) => price.clone(),
                _ => Expr::Missing,
            };
            // What is added shares the stop there is.
            let adds = self
                .state
                .cases
                .iter()
                .any(|case| matches!(case.start, Pos::Held(side, _) if side == ask.side));
            let value = if adds {
                let holds = match ask.side {
                    Side::Buy => above(name("position"), num(0.0)),
                    Side::Sell => below(name("position"), num(0.0)),
                };
                super::value::pick(&holds, name(&kept), value)
            } else {
                value
            };
            self.out.push(Action::Set { name: kept, value }.into());
        }
    }

    /// `trade.sl = …`
    pub fn set_level(&mut self, own: &str, val: &super::value::Val<'_>) -> Read<()> {
        let price = match val {
            super::value::Val::Expr(expr) | super::value::Val::Line(expr) => expr.clone(),
            _ => return Err("it gives a trade a stop or target that can't be read".to_owned()),
        };
        if self.state.has_sent {
            return Err(UNSURE.to_owned());
        }
        if self.learnt.adds {
            self.changed(
                "every trade has its own stop in the library; here the whole position shares one",
            );
        }
        let Some(kept) = self.level(own) else {
            return Ok(());
        };
        self.out.push(
            Action::Set {
                name: kept,
                value: price,
            }
            .into(),
        );
        let level = |own: &Option<String>| own.as_ref().map(|own| Level::Price(name(own)));
        self.out.push(
            Action::Protect {
                id: None,
                name: None,
                part: None,
                protection: Protection {
                    stop: level(&self.levels[0]),
                    target: level(&self.levels[1]),
                    trail: None,
                },
            }
            .into(),
        );
        Ok(())
    }

    /// Writes what an order does, asking for the position where that differs.
    fn each(
        &mut self,
        answers: &[(Pos, Does, Vec<Pos>)],
        ask: &Ask,
    ) -> Option<Vec<flinttrade_strategy::file::Step>> {
        let mut groups: Vec<(Does, Vec<Pos>)> = Vec::new();
        for (start, does, _) in answers {
            match groups.iter_mut().find(|(known, _)| known == does) {
                Some((_, starts)) => starts.push(start.clone()),
                None => groups.push((does.clone(), vec![start.clone()])),
            }
        }
        // Closing reads best first.
        groups.sort_by_key(|(does, _)| !matches!(does, Does::CloseAll | Does::Close(_)));
        let mut branches = Vec::new();
        for index in 0..groups.len() {
            let (does, starts) = &groups[index];
            let rest: Vec<Pos> = groups[index + 1..]
                .iter()
                .flat_map(|(_, starts)| starts.iter().cloned())
                .collect();
            let when = if rest.is_empty() {
                None
            } else {
                Some(question(starts, &rest)?)
            };
            let adds = starts
                .iter()
                .any(|start| matches!(start, Pos::Held(side, _) if *side == ask.side));
            let then = match does {
                Does::Nothing => Vec::new(),
                Does::CloseAll => vec![close(None)],
                Does::Close(units) => vec![close(Some(units.clone()))],
                Does::Open(amount) => vec![self.open(ask, amount.clone(), adds)],
                Does::Net => self.whole_net(ask),
            };
            branches.push((when, then));
        }
        Some(super::steps::either(branches))
    }

    /// An order whose meaning only the position tells: it covers first, and
    /// opens with the rest.
    fn whole_net(&mut self, ask: &Ask) -> Vec<flinttrade_strategy::file::Step> {
        let Amount::Units(units) = &ask.amount else {
            return Vec::new();
        };
        let position = || name("position");
        let (covered, rest) = match ask.side {
            Side::Buy => (
                compare(CompareOp::AtMost, position(), minus(units.clone())),
                add(units.clone(), call("min", [position(), num(0.0)])),
            ),
            Side::Sell => (
                compare(CompareOp::AtLeast, position(), units.clone()),
                sub(units.clone(), call("max", [position(), num(0.0)])),
            ),
        };
        let open = self.open(ask, Amount::Units(rest), true);
        super::steps::either(vec![
            (Some(covered), vec![close(Some(units.clone()))]),
            (None, vec![open]),
        ])
    }

    fn open(&mut self, ask: &Ask, amount: Amount, adds: bool) -> flinttrade_strategy::file::Step {
        if adds {
            // The library itself has no limit.
            self.found.adds = true;
            self.file.exits.open_entries = 1000;
        }
        Action::Enter(Box::new(Entry {
            option: None,
            side: ask.side,
            size: match amount {
                Amount::Units(units) => Size::Units(units),
                Amount::Percent(percent) => Size::EquityPercent(percent),
            },
            limit: ask.limit.clone(),
            trigger: ask.trigger.clone(),
            id: None,
            group: None,
            protection: ask.protection.clone(),
        }))
        .into()
    }

    /// Closes the position before an order that wants none.
    fn close_first(&mut self, side: Side) -> Read<()> {
        let afters = self.afters()?;
        // An entry the other way closes the position by itself.
        if afters
            .iter()
            .any(|after| matches!(after, Pos::Held(own, _) if *own == side))
        {
            self.check_closes()?;
            self.out.push(close(None));
        }
        for case in &mut self.state.cases {
            case.after = Some(Pos::Flat);
        }
        Ok(())
    }

    /// An order closes only what was open as the candle closed.
    fn check_closes(&self) -> Read<()> {
        let is_known =
            self.state.cases.iter().all(|case| {
                case.after.as_ref() == Some(&case.start) || case.after == Some(Pos::Flat)
            });
        if is_known {
            Ok(())
        } else {
            Err(
                "it closes what an order of the same candle has only just opened or changed"
                    .to_owned(),
            )
        }
    }

    /// Closes the whole position.
    pub fn close_all(&mut self) -> Read<()> {
        self.check_closes()?;
        let is_closed = |case: &Case| case.start != Pos::Flat && case.after == Some(Pos::Flat);
        if self.is_backtrader() && self.state.cases.iter().any(is_closed) {
            return Err("an order of the same candle has already closed it, so Backtrader would open a position the other way".to_owned());
        }
        if self.state.cases.iter().any(|case| case.start != Pos::Flat) {
            self.out.push(close(None));
            self.state.has_sent = true;
        }
        for case in &mut self.state.cases {
            case.after = Some(Pos::Flat);
        }
        Ok(())
    }

    /// Goes to a position of so many units, below zero for a short one.
    pub fn target(&mut self, target: &Expr) -> Read<()> {
        let goal = now(target, &self.settings)
            .ok_or("the position it goes to is not a number or a setting")?;
        if goal == 0.0 {
            return self.close_all();
        }
        self.check_closes()?;
        let side = if goal > 0.0 { Side::Buy } else { Side::Sell };
        let units = if goal > 0.0 {
            target.clone()
        } else {
            minus(target.clone())
        };
        let ask = Ask {
            side,
            amount: Amount::Units(units.clone()),
            limit: None,
            trigger: None,
            trail: None,
            protection: Protection::default(),
        };
        let goal_pos = Pos::Held(side, Some(units.clone()));
        let mut answers = Vec::new();
        for case in &self.state.cases {
            let does = match case.after.as_ref().ok_or(UNSURE)? {
                known if *known == goal_pos => Does::Nothing,
                // An entry the other way closes everything first.
                Pos::Flat => Does::Open(ask.amount.clone()),
                Pos::Held(own, _) if *own != side => Does::Open(ask.amount.clone()),
                Pos::Held(..) => Does::Net,
            };
            answers.push((case.start.clone(), does, vec![goal_pos.clone()]));
        }
        let position = || name("position");
        let steps = if answers.iter().any(|(_, does, _)| *does == Does::Net) {
            let (short_of, past, missing, extra) = match side {
                Side::Buy => (
                    below(position(), target.clone()),
                    above(position(), target.clone()),
                    sub(target.clone(), call("max", [position(), num(0.0)])),
                    sub(position(), target.clone()),
                ),
                Side::Sell => (
                    above(position(), target.clone()),
                    below(position(), target.clone()),
                    sub(call("min", [position(), num(0.0)]), target.clone()),
                    sub(target.clone(), position()),
                ),
            };
            let open = self.open(&ask, Amount::Units(missing), true);
            super::steps::either(vec![
                (Some(short_of), vec![open]),
                (Some(past), vec![close(Some(extra))]),
            ])
        } else {
            self.each(&answers, &ask).ok_or(UNSURE)?
        };
        self.out.extend(steps);
        self.state.has_sent = true;
        self.add_reach(goal_pos.clone());
        for case in &mut self.state.cases {
            case.after = Some(goal_pos.clone());
        }
        Ok(())
    }

    /// An order that waits for a price.
    fn wait(&mut self, ask: &Ask) -> Read<()> {
        let afters = self.afters()?;
        let is_against = |after: &Pos| matches!(after, Pos::Held(side, _) if *side != ask.side);
        if afters.iter().all(is_against) {
            let is_whole = |after: &Pos| match (after, &ask.amount) {
                (Pos::Held(side, own), Amount::Units(units)) => {
                    own.as_ref() == Some(units) || is_all(units, *side)
                }
                _ => true,
            };
            if !afters.iter().all(is_whole) {
                return Err("it closes a part of the position that can't be told here; use protect with a percent".to_owned());
            }
            self.found.protects = true;
            self.changed("here it belongs to the position: it ends with it, and when a stop or target closes the position the other one is cancelled");
            let mut protection = Protection::default();
            let own = if let Some(level) = &ask.trail {
                protection.trail = Some(Trail {
                    by: level.clone(),
                    after: None,
                });
                "trail"
            } else if let Some(trigger) = &ask.trigger {
                protection.stop = Some(Level::Price(trigger.clone()));
                "stop"
            } else {
                protection.target = ask.limit.clone().map(Level::Price);
                "target"
            };
            self.out.push(
                Action::Protect {
                    id: None,
                    name: Some(own.to_owned()),
                    part: None,
                    protection,
                }
                .into(),
            );
            return Ok(());
        }
        if afters.iter().any(is_against)
            || self.is_exclusive && afters.iter().any(|a| *a != Pos::Flat)
        {
            return Err("whether it opens or closes depends on the position when its price comes; ask about the position before it".to_owned());
        }
        if ask.trail.is_some() {
            return Err(
                "it opens a position with a trailing stop; use a stop or a limit price".to_owned(),
            );
        }
        self.changed("the library keeps every such order until it fills; here a new one takes the place of the one still waiting");
        let adds = afters.iter().any(|after| *after != Pos::Flat);
        let step = self.open(ask, ask.amount.clone(), adds);
        self.out.push(step);
        let units = match &ask.amount {
            Amount::Units(units) if !adds => self.lasting(units.clone()),
            _ => None,
        };
        self.add_reach(Pos::Held(ask.side, units));
        for case in &mut self.state.cases {
            case.after = None;
        }
        self.state.has_sent = true;
        Ok(())
    }

    /// Cancels what waits.
    pub fn cancel(&mut self) -> Read<()> {
        if self.learnt.protects {
            let is_closed = |case: &Case| case.after == Some(Pos::Flat);
            if !self.state.cases.iter().all(is_closed) {
                return Err("it cancels an order while a stop or target may be waiting, and which one can't be told yet".to_owned());
            }
            self.changed_only("a stop or target here ends with its position");
            return Ok(());
        }
        if self.state.has_sent {
            return Err("here it would also cancel the order sent before it on the same candle; put it before that order".to_owned());
        }
        self.changed("it cancels every entry that still waits, not only this one");
        self.out.push(Action::Cancel { id: None }.into());
        Ok(())
    }
}

fn close(units: Option<Expr>) -> flinttrade_strategy::file::Step {
    Action::Close {
        id: None,
        part: units.map(Part::TotalUnits),
    }
    .into()
}
