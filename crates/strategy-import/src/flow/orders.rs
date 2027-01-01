//! What the workflow's orders do to the one position of a strategy.

use flinttrade_strategy::file::{
    Action, Branch, Clock, CompareOp, Entry, Expr, Holding, Level, Part, Protection, Side, Size,
    Step,
};

use super::graph::{Flow, Node};
use super::options;
use super::position::{self, Possible, plain};
use super::{Path, REPEATED, Read, Reader, Runs, Seen, number, seen, word};
use crate::Mark;
use crate::pine::value::{above, add, below, call, compare, name, num, sub};

const EARLIER: &str = "another order of the same run may come before it: OpenAlgo sees the position after that order, and here the rules see the position as the candle closed";

pub fn is_order(kind: &str) -> bool {
    matches!(
        kind,
        "placeOrder"
            | "smartOrder"
            | "splitOrder"
            | "optionsOrder"
            | "optionsMultiOrder"
            | "basketOrder"
            | "modifyOrder"
            | "cancelOrder"
            | "cancelAllOrders"
            | "closePositions"
    )
}

/// The instrument the workflow trades: that of its first order, or of its
/// first price when its orders do not name one.
pub fn instrument(flow: &Flow) -> Option<(String, String)> {
    let named = |node: &Node| {
        let symbol = word(node, "symbol").filter(|text| !text.contains("{{"))?;
        let exchange = word(node, "exchange").unwrap_or_else(|| "NSE".to_owned());
        (!exchange.contains("{{")).then(|| (symbol.to_uppercase(), exchange.to_uppercase()))
    };
    let orders = flow.nodes.iter().filter(|node| {
        matches!(
            node.kind.as_str(),
            "placeOrder" | "smartOrder" | "splitOrder"
        )
    });
    let options = flow.nodes.iter().filter_map(options::underlying);
    let options = options.filter_map(Result::ok).next();
    let mut orders = orders.peekable();
    if orders.peek().is_none() && options.is_some() {
        return options;
    }
    orders.chain(&flow.nodes).find_map(named)
}

/// When a market opens and closes, in minutes since midnight.
pub fn hours(exchange: &str) -> (u16, u16) {
    match exchange {
        "CDS" | "BCD" => (9 * 60, 17 * 60),
        "NCDEX" => (9 * 60, 17 * 60),
        "MCX" => (9 * 60, 23 * 60 + 30),
        _ => (9 * 60 + 15, 15 * 60 + 30),
    }
}

/// When OpenAlgo's practice account closes intraday positions.
fn square_off(exchange: &str) -> u16 {
    match exchange {
        "CDS" | "BCD" => 16 * 60 + 45,
        "NCDEX" => 17 * 60,
        "MCX" => 23 * 60 + 30,
        _ => 15 * 60 + 15,
    }
}

/// What an order does from one position.
#[derive(Debug, Clone, PartialEq)]
enum Does {
    Nothing,
    CloseAll,
    /// Closes so many units.
    Close(f64),
    /// Trades so many units more its own way.
    Open(Side, f64),
}

const fn sign(side: Side) -> f64 {
    match side {
        Side::Buy => 1.0,
        Side::Sell => -1.0,
    }
}

impl Does {
    /// Trading `units` one way from `position`.
    #[allow(clippy::float_cmp)] // whole numbers of units
    fn trade(side: Side, units: f64, position: f64) -> Self {
        let held = position * sign(side);
        if held >= 0.0 {
            Self::Open(side, units)
        } else if held + units > 0.0 {
            Self::Open(side, held + units)
        } else if held + units == 0.0 {
            Self::CloseAll
        } else {
            Self::Close(units)
        }
    }

    /// Going from `position` to `target`.
    #[allow(clippy::float_cmp)]
    fn reach(target: f64, position: f64) -> Self {
        if position == target {
            return Self::Nothing;
        }
        if target == 0.0 {
            return Self::CloseAll;
        }
        let side = if target > 0.0 { Side::Buy } else { Side::Sell };
        let (held, wanted) = (position * sign(side), target.abs());
        if held > wanted {
            Self::Close(held - wanted)
        } else {
            Self::Open(side, wanted - held.max(0.0))
        }
    }
}

/// An order node's own fields.
pub(super) struct Order {
    pub side: Side,
    pub units: Expr,
    pub limit: Option<Expr>,
    pub trigger: Option<Expr>,
}

impl Reader<'_> {
    pub fn check_product(&mut self, node: &Node) -> Read<()> {
        let exchange = word(node, "exchange").unwrap_or_default().to_uppercase();
        let usual = if matches!(
            exchange.as_str(),
            "NFO" | "BFO" | "CDS" | "BCD" | "MCX" | "NCDEX" | "NCO"
        ) || options::trades(self.flow)
        {
            "NRML"
        } else {
            "MIS"
        };
        let own = word(node, "product")
            .unwrap_or_else(|| usual.to_owned())
            .to_uppercase();
        if !matches!(own.as_str(), "CNC" | "NRML" | "MIS") {
            return Err(format!("its product {own} comes from outside the workflow"));
        }
        match &self.product {
            Some(known) if *known != own => Err(format!(
                "it is for a {own} position while an earlier node is for {known}; a strategy here holds one position"
            )),
            Some(_) => Ok(()),
            None => {
                self.product = Some(own.clone());
                if own == "MIS" {
                    let clock = Clock::from_minutes(square_off(&exchange));
                    self.file.exits.square_off = clock;
                    self.file.prices.holding = Holding::Intraday;
                    if let Some(clock) = clock {
                        self.whole.push(format!("Its orders are MIS, so everything is closed at {clock}, as OpenAlgo's practice account does. Your broker may close at another time."));
                    }
                } else {
                    self.file.prices.holding = Holding::Overnight;
                }
                Ok(())
            }
        }
    }

    /// Whether a node asks about the position this strategy holds.
    pub fn check_position(&mut self, node: &Node) -> Read<()> {
        self.check_symbol(node)?;
        self.check_product(node)?;
        if options::trades(self.flow) {
            self.asks_about_options(node)?;
        }
        Ok(())
    }

    /// Whether the position a node reads is still the one the candle closed
    /// with.
    pub fn sees_position(&mut self, at: usize) -> Read<()> {
        match self.earlier() {
            Seen::Never => Ok(()),
            Seen::Maybe => {
                self.mark(at, Mark::Changed, Some(EARLIER));
                Ok(())
            }
            Seen::Always => Err("it reads the position after an order of the same run, and here an order fills only after the candle's rules have run".to_owned()),
        }
    }

    /// How something on another path looks from here, by what both ways'
    /// answers say.
    fn seen_here(&self, path: &Path) -> Seen {
        let found = seen(path, &self.path);
        if found != Seen::Maybe {
            return found;
        }
        let (then, now) = (self.facts(path), self.facts(&self.path));
        let is_never = then
            .iter()
            .any(|then| now.iter().any(|now| position::excludes(then, now)));
        if is_never { Seen::Never } else { found }
    }

    /// An order here can't close units that the same run has only just asked
    /// for.
    fn closes(&self) -> Read<()> {
        let opened = self
            .entries
            .iter()
            .any(|(path, ..)| self.seen_here(path) == Seen::Always);
        if opened {
            Err("it closes what the same run has just opened, and here an order fills only after the candle's rules have run".to_owned())
        } else {
            Ok(())
        }
    }

    /// Everything that is true on a path.
    fn facts(&self, path: &Path) -> Vec<Expr> {
        let mut facts = Vec::new();
        for (node, is_yes) in path {
            let mut asked = self.asked.iter();
            let found =
                asked.find(|(own, from, _)| own == node && seen(from, path) == Seen::Always);
            let Some((_, _, answers)) = found else {
                continue;
            };
            match if *is_yes { &answers.yes } else { &answers.no } {
                Expr::All(parts) => facts.extend(parts.iter().cloned()),
                fact => facts.push(fact.clone()),
            }
        }
        facts
    }

    /// What the earlier orders of this run made of the position: nothing
    /// when none is sure to have come, and no positions when they can't be
    /// told.
    fn after_earlier(&self) -> Option<Option<&Possible>> {
        let is_sure = self
            .sent
            .iter()
            .any(|(path, _)| self.seen_here(path) == Seen::Always);
        let mut before =
            self.sent
                .iter()
                .rev()
                .filter_map(|(path, after)| match self.seen_here(path) {
                    Seen::Always => Some(after.as_ref()),
                    Seen::Maybe => Some(None),
                    Seen::Never => None,
                });
        before.next().filter(|_| is_sure)
    }

    /// The one position there can be here once an earlier order of the run
    /// has changed it.
    pub fn known_position(&self) -> Option<f64> {
        match self.after_earlier()??.exact.as_deref()? {
            [only] => Some(*only),
            _ => None,
        }
    }

    /// Whether this run has sent an order before.
    fn earlier(&self) -> Seen {
        let mut found = Seen::Never;
        for (path, _) in &self.sent {
            match self.seen_here(path) {
                Seen::Always => return Seen::Always,
                Seen::Maybe => found = Seen::Maybe,
                Seen::Never => {}
            }
        }
        found
    }

    /// The positions possible as an order is sent, and whether they are
    /// already different from the one the rules see.
    fn position_now(&mut self, at: usize) -> Read<(Possible, bool)> {
        if let Some(after) = self.after_earlier() {
            return after.cloned().map(|after| (after, true)).ok_or_else(|| {
                "what it does depends on an earlier order of the same run".to_owned()
            });
        }
        if self.earlier() == Seen::Maybe {
            self.mark(at, Mark::Changed, Some(EARLIER));
        }
        Ok((self.reach.within(&self.limits), false))
    }

    pub fn order(&mut self, at: usize) -> Read<Vec<Step>> {
        let node = self.node(at);
        let steps = match node.kind.as_str() {
            "placeOrder" | "splitOrder" => {
                self.check_symbol(node)?;
                self.check_product(node)?;
                if node.kind == "splitOrder" {
                    self.mark(at, Mark::Converted, Some("it is one order here; FlintTrade splits it where the exchange's freeze quantity asks for it"));
                }
                let order = self.order_fields(node)?;
                if order.limit.is_some() || order.trigger.is_some() {
                    self.waiting(at, order)?
                } else {
                    self.trade(at, order.side, order.units)?
                }
            }
            "smartOrder" => {
                self.check_symbol(node)?;
                self.check_product(node)?;
                self.smart(at)?
            }
            "closePositions" => {
                if word(node, "symbol").is_some() {
                    self.check_position(node)?;
                }
                self.mark(at, Mark::Changed, Some("in live trading OpenAlgo closes every position in the account here; this closes only the strategy's own"));
                self.closes()?;
                self.note_sent(at, |_| Some(Possible::flat()))?;
                vec![close(None)]
            }
            "cancelAllOrders" => {
                self.mark(at, Mark::Changed, Some("OpenAlgo cancels every order in the account here; this cancels only the strategy's own"));
                let can_wait = |node: &Node| {
                    word(node, "priceType").is_some_and(|kind| !kind.eq_ignore_ascii_case("MARKET"))
                };
                if !self.flow.nodes.iter().any(can_wait) {
                    // It has none that wait.
                    return Ok(Vec::new());
                }
                if self.earlier() != Seen::Never {
                    return Err("here it would also cancel the order that the same run sends before it; put it before that order".to_owned());
                }
                vec![Action::Cancel { id: None }.into()]
            }
            "optionsOrder" | "optionsMultiOrder" => self.choose(at)?,
            "basketOrder" => return Err("it trades several instruments; make one strategy here for each".to_owned()),
            _ => return Err("it changes an order by its number; here a new order of the same name replaces the one that waits".to_owned()),
        };
        self.mark(at, Mark::Converted, None);
        let comment = self.comment(at);
        let mut steps = steps;
        if let Some(first) = steps.first_mut()
            && first.comment.is_none()
        {
            first.comment = comment;
        }
        Ok(steps)
    }

    /// Notes an order, and what it makes of every position it can meet.
    pub(super) fn note_sent(
        &mut self,
        at: usize,
        after: impl Fn(&Possible) -> Option<Possible>,
    ) -> Read<()> {
        let (now, _) = self.position_now(at)?;
        let after = after(&now);
        if let Some(after) = &after {
            self.reached = self.reached.and(after);
        }
        self.sent.push((self.path.clone(), after));
        Ok(())
    }

    pub(super) fn order_fields(&mut self, node: &Node) -> Read<Order> {
        let side = match word(node, "action")
            .unwrap_or_default()
            .to_uppercase()
            .as_str()
        {
            "BUY" => Side::Buy,
            "SELL" => Side::Sell,
            _ => return Err("whether it buys or sells comes from outside the workflow".to_owned()),
        };
        let units = self
            .field(node, "quantity")?
            .ok_or("it has no quantity")?
            .number()?;
        let kind = word(node, "priceType")
            .unwrap_or_else(|| "MARKET".to_owned())
            .to_uppercase();
        let mut price = |key: &str| -> Read<Expr> {
            self.field(node, key)?
                .ok_or(format!("it has no {key}"))?
                .number()
        };
        let (limit, trigger) = match kind.as_str() {
            "MARKET" => (None, None),
            "LIMIT" => (Some(price("price")?), None),
            "SL" => (Some(price("price")?), Some(price("triggerPrice")?)),
            "SL-M" => (None, Some(price("triggerPrice")?)),
            _ => {
                return Err(format!(
                    "its price type {kind} comes from outside the workflow"
                ));
            }
        };
        Ok(Order {
            side,
            units,
            limit,
            trigger,
        })
    }

    /// Writes what an order does from each position it can meet.
    fn write_each(
        &mut self,
        at: usize,
        all: &[f64],
        is_later: bool,
        does: impl Fn(f64) -> Does,
    ) -> Read<Vec<Step>> {
        let mut groups: Vec<(Does, Vec<f64>)> = Vec::new();
        for position in all {
            let own = does(*position);
            match groups.iter_mut().find(|(known, _)| *known == own) {
                Some((_, positions)) => positions.push(*position),
                None => groups.push((own, vec![*position])),
            }
        }
        groups.retain(|(does, _)| *does != Does::Nothing);
        if groups
            .iter()
            .any(|(does, _)| matches!(does, Does::CloseAll | Does::Close(_)))
        {
            self.closes()?;
        }
        let mut branches = Vec::new();
        let mut left = all.to_vec();
        for (does, positions) in groups {
            let when = position::question(&positions, &left);
            if when.is_some() && is_later {
                return Err("what it does depends on an earlier order of the same run".to_owned());
            }
            left.retain(|position| !positions.contains(position));
            let adds = positions
                .iter()
                .any(|p| matches!(&does, Does::Open(side, _) if p * sign(*side) > 0.0));
            branches.push((when, vec![self.step(at, does, adds)]));
        }
        Ok(either(branches))
    }

    fn step(&mut self, at: usize, does: Does, adds: bool) -> Step {
        match does {
            Does::Nothing => Action::Note(String::new()).into(),
            Does::CloseAll => close(None),
            Does::Close(units) => close(Some(num(units))),
            Does::Open(side, units) => self.enter(at, side, num(units), None, None, adds),
        }
    }

    fn enter(
        &mut self,
        at: usize,
        side: Side,
        units: Expr,
        limit: Option<Expr>,
        trigger: Option<Expr>,
        adds: bool,
    ) -> Step {
        // An entry this run closes first still counts as open to the rules.
        let held = self.reach.within(&self.limits);
        let is_open = if side == Side::Buy {
            held.long
        } else {
            held.short
        };
        if adds || is_open && self.earlier() != Seen::Never {
            // OpenAlgo itself has no limit.
            self.file.exits.open_entries = 1000;
        }
        if adds {
            self.mark(at, Mark::Converted, Some("it can add to its position on every run, as in OpenAlgo; ask about the position first to stop that"));
        }
        let mut same = self.flow.nodes.iter().filter(|node| {
            matches!(
                node.kind.as_str(),
                "placeOrder" | "smartOrder" | "splitOrder"
            )
        });
        let only = same.by_ref().take(2).count() < 2;
        // An order replaces a waiting one of the same name, so each node has
        // its own.
        let id = if only || self.entry_nodes(side) < 2 {
            side.code().to_owned()
        } else {
            let node = self.node(at);
            node.label()
                .unwrap_or(&node.id)
                .chars()
                .filter(|c| !c.is_control())
                .take(90)
                .collect()
        };
        let mut own = id.clone();
        let mut count = 2;
        while self
            .entries
            .iter()
            .any(|(path, known, ..)| *known == own && seen(path, &self.path) != Seen::Never)
        {
            own = format!("{id} {count}");
            count += 1;
        }
        self.entries
            .push((self.path.clone(), own.clone(), side, units.clone()));
        Action::Enter(Box::new(Entry {
            option: None,
            side,
            size: Size::Units(units),
            limit,
            trigger,
            id: (own != side.code()).then_some(own),
            group: None,
            protection: Protection::default(),
        }))
        .into()
    }

    /// How many nodes can buy, or sell.
    fn entry_nodes(&self, side: Side) -> usize {
        let nodes =
            self.flow
                .nodes
                .iter()
                .filter(|node| match node.kind.as_str() {
                    "placeOrder" | "splitOrder" => word(node, "action")
                        .is_some_and(|own| own.eq_ignore_ascii_case(side.code())),
                    "smartOrder" => {
                        let target = number(node, "positionSize").unwrap_or(0.0);
                        target * sign(side) > 0.0
                            || target == 0.0
                                && word(node, "action")
                                    .is_some_and(|own| own.eq_ignore_ascii_case(side.code()))
                    }
                    _ => false,
                });
        nodes.count()
    }

    fn trade(&mut self, at: usize, side: Side, units: Expr) -> Read<Vec<Step>> {
        let (now, is_later) = self.position_now(at)?;
        if now.is_never() {
            return self.never(at);
        }
        let is_delivery_sale = side == Side::Sell && self.product.as_deref() == Some("CNC");
        if let (Some(all), Some(count)) = (now.exact.clone(), plain(&units)) {
            let does = move |position: f64| {
                if is_delivery_sale && position <= 0.0 {
                    Does::Nothing
                } else if is_delivery_sale && count >= position {
                    Does::CloseAll
                } else {
                    Does::trade(side, count, position)
                }
            };
            let steps = self.write_each(at, &all, is_later, does)?;
            if steps.is_empty() {
                return self.never(at);
            }
            self.note_sent(at, |now| {
                now.each(|position| match does(position) {
                    Does::Nothing => position,
                    _ => {
                        let after = position + count * sign(side);
                        if is_delivery_sale {
                            after.max(0.0)
                        } else {
                            after
                        }
                    }
                })
            })?;
            return Ok(steps);
        }
        if is_later {
            return Err("what it does depends on an earlier order of the same run".to_owned());
        }
        let position = || name("position");
        let (against, flat, along) = match side {
            Side::Buy => (now.short, now.flat, now.long),
            Side::Sell => (now.long, now.flat, now.short),
        };
        if is_delivery_sale {
            if !against {
                return self.never(at);
            }
            self.note_sent(at, |_| Some(Possible::signs(false, true, true)))?;
            let sale = close(Some(units));
            return Ok(if flat || along {
                vec![when(above(position(), num(0.0)), sale)]
            } else {
                vec![sale]
            });
        }
        let after = Possible::signs(
            side == Side::Sell || now.short,
            against,
            side == Side::Buy || now.long,
        );
        self.note_sent(at, |_| Some(after.clone()))?;
        if !against {
            return Ok(vec![self.enter(at, side, units, None, None, along)]);
        }
        // What is held the other way is closed first; the rest opens.
        let (covered, rest) = match side {
            Side::Buy => (
                compare(CompareOp::AtMost, position(), minus(units.clone())),
                add(units.clone(), call("min", [position(), num(0.0)])),
            ),
            Side::Sell => (
                compare(CompareOp::AtLeast, position(), units.clone()),
                sub(units.clone(), call("max", [position(), num(0.0)])),
            ),
        };
        let open = self.enter(at, side, rest, None, None, along);
        Ok(either(vec![
            (Some(covered), vec![close(Some(units))]),
            (None, vec![open]),
        ]))
    }

    /// An order that the position rules out.
    fn never(&mut self, at: usize) -> Read<Vec<Step>> {
        let note = "the workflow never holds a position this order could act on, so it is left out";
        // Later walks may find one.
        self.mark(at, Mark::Changed, Some(note));
        Ok(Vec::new())
    }

    fn smart(&mut self, at: usize) -> Read<Vec<Step>> {
        let node = self.node(at);
        let order = self.order_fields(node)?;
        if order.limit.is_some() || order.trigger.is_some() {
            return Err("it goes to a position with an order that waits for a price; use a market order, or an entry with a limit".to_owned());
        }
        let target = self
            .field(node, "positionSize")?
            .map_or(Ok(num(0.0)), super::Val::number)?;
        let target = plain(&target).ok_or("the position it goes to is not a plain number")?;
        let count = plain(&order.units).ok_or("its quantity is not a plain number")?;
        let (now, is_later) = self.position_now(at)?;
        let side = order.side;
        #[allow(clippy::float_cmp)] // whole numbers of units
        let does = move |position: f64| {
            if target == 0.0 && position == 0.0 && count > 0.0 {
                Does::Open(side, count)
            } else {
                Does::reach(target, position)
            }
        };
        if target == 0.0 && count > 0.0 && now.flat {
            self.mark(at, Mark::Converted, Some("without a position, OpenAlgo places its quantity instead of closing; set its quantity to 0 there to only close"));
        }
        if let Some(all) = now.exact.clone() {
            let steps = self.write_each(at, &all, is_later, does)?;
            if steps.is_empty() {
                return self.never(at);
            }
            self.note_sent(at, |now| {
                now.each(|position| match does(position) {
                    Does::Open(side, units) if target == 0.0 => units * sign(side),
                    _ => target,
                })
            })?;
            return Ok(steps);
        }
        if is_later {
            return Err("what it does depends on an earlier order of the same run".to_owned());
        }
        let position = || name("position");
        self.note_sent(at, |now| {
            let opened = Possible::flat().each(does_to(does, target));
            opened.map(|opened| {
                if now.flat {
                    opened
                } else {
                    opened.and(&Possible::flat())
                }
            })
        })?;
        if target == 0.0 {
            let mut branches = vec![(
                now.flat
                    .then(|| compare(CompareOp::NotEqual, position(), num(0.0))),
                vec![close(None)],
            )];
            if now.flat && count > 0.0 {
                branches.push((
                    None,
                    vec![self.enter(at, side, num(count), None, None, false)],
                ));
            }
            return Ok(either(branches));
        }
        let buys = target > 0.0;
        let goal = || num(target);
        let (short_of, past, missing, extra) = if buys {
            (
                below(position(), goal()),
                above(position(), goal()),
                sub(goal(), call("max", [position(), num(0.0)])),
                sub(position(), goal()),
            )
        } else {
            (
                above(position(), goal()),
                below(position(), goal()),
                sub(call("min", [position(), num(0.0)]), goal()),
                sub(goal(), position()),
            )
        };
        let side = if buys { Side::Buy } else { Side::Sell };
        let open = self.enter(at, side, missing, None, None, false);
        self.file.exits.open_entries = 1000;
        Ok(either(vec![
            (Some(short_of), vec![open]),
            (Some(past), vec![close(Some(extra))]),
        ]))
    }

    /// An order that waits for a price.
    fn waiting(&mut self, at: usize, order: Order) -> Read<Vec<Step>> {
        let Order {
            side,
            units,
            limit,
            trigger,
        } = order;
        let entry = self
            .entries
            .iter()
            .rev()
            .find(|(path, _, own, _)| *own != side && seen(path, &self.path) == Seen::Always)
            .cloned();
        if let Some((_, id, own, held)) = entry {
            // It protects the entry of the same run.
            let part = (held != units).then_some(units);
            let id = (id != own.code()).then_some(id);
            return Ok(self.protect(at, id, part, limit, trigger));
        }
        let (now, is_later) = self.position_now(at)?;
        let (against, along) = match side {
            Side::Buy => (now.short, now.long),
            Side::Sell => (now.long, now.short),
        };
        if against && !now.flat && !along {
            let count = plain(&units);
            let is_all = now
                .exact
                .as_ref()
                .is_some_and(|all| all.iter().all(|p| Some(p.abs()) == count));
            if !is_all {
                return Err("it closes a part of the position that can't be told here; use protect with a percent".to_owned());
            }
            return Ok(self.protect(at, None, None, limit, trigger));
        }
        if against || is_later {
            return Err("whether it opens or closes depends on the position when its price comes; ask about the position before it".to_owned());
        }
        if self.product.as_deref() == Some("CNC") && side == Side::Sell {
            return self.never(at);
        }
        self.has_waiting = true;
        if matches!(self.runs, Runs::Every(_) | Runs::Candles) {
            self.mark(at, Mark::Changed, Some(REPEATED));
        }
        let count = plain(&units);
        let after = now.each(|position| position + count.unwrap_or(1.0) * sign(side));
        let after = after.filter(|_| count.is_some()).unwrap_or(Possible::signs(
            side == Side::Sell,
            false,
            side == Side::Buy,
        ));
        self.reached = self.reached.and(&after);
        self.sent.push((self.path.clone(), None));
        Ok(vec![self.enter(at, side, units, limit, trigger, along)])
    }

    fn protect(
        &mut self,
        at: usize,
        id: Option<String>,
        part: Option<Expr>,
        limit: Option<Expr>,
        trigger: Option<Expr>,
    ) -> Vec<Step> {
        if limit.is_some() && trigger.is_some() {
            self.mark(at, Mark::Changed, Some("once its trigger is reached it sells or buys at the market here, not at its limit"));
        }
        self.mark(at, Mark::Changed, Some("here it belongs to the position: when a stop or target closes it, the other one is cancelled, while OpenAlgo's order would stay and could open a new position"));
        let mut protection = Protection::default();
        let name = if let Some(trigger) = trigger {
            protection.stop = Some(Level::Price(trigger));
            "stop"
        } else {
            protection.target = limit.map(Level::Price);
            "target"
        };
        vec![
            Action::Protect {
                id,
                name: Some(name.to_owned()),
                part: part.map(Part::Units),
                protection,
            }
            .into(),
        ]
    }
}

fn does_to(does: impl Fn(f64) -> Does, target: f64) -> impl Fn(f64) -> f64 {
    move |position| match does(position) {
        Does::Open(side, units) if target == 0.0 => units * sign(side),
        _ => target,
    }
}

fn minus(expr: Expr) -> Expr {
    plain(&expr).map_or_else(
        || Expr::Minus(Box::new(expr.clone())),
        |number| num(-number),
    )
}

fn close(units: Option<Expr>) -> Step {
    Action::Close {
        id: None,
        part: units.map(Part::TotalUnits),
    }
    .into()
}

fn when(when: Expr, then: Step) -> Step {
    Action::If {
        when,
        then: vec![then],
        otherwise_if: Vec::new(),
        otherwise: Vec::new(),
    }
    .into()
}

/// The first branch whose question is yes; one without a question is last.
fn either(branches: Vec<(Option<Expr>, Vec<Step>)>) -> Vec<Step> {
    let mut branches = branches.into_iter();
    let Some((when, then)) = branches.next() else {
        return Vec::new();
    };
    let Some(when) = when else {
        return then;
    };
    let mut otherwise_if = Vec::new();
    let mut otherwise = Vec::new();
    for (when, then) in branches {
        match when {
            Some(when) => otherwise_if.push(Branch {
                comment: None,
                when,
                then,
            }),
            None => {
                otherwise = then;
                break;
            }
        }
    }
    vec![
        Action::If {
            when,
            then,
            otherwise_if,
            otherwise,
        }
        .into(),
    ]
}
