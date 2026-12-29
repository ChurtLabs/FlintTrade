//! Turns Buy, Sell, Short and Cover, the prices, stops and sizes into rules.

use std::collections::BTreeSet;

use flinttrade_core::Decimal;
use flinttrade_strategy::file::{
    Action, Branch, CompareOp, Entry, Expr, FillTime, Holding, Level, MathOp, Protection, Side,
    Size, Step, Trail,
};

use super::Read;
use super::eval::{Reader, What};
use crate::pine::value::{above, add, below, compare, div, equal, mul, name, num, sub};
use crate::python::value::{ago, all, any, not, now, plain};

/// An `ApplyStop`.
#[derive(Debug, Clone)]
pub struct Stop {
    /// 0 for a loss, 1 for a profit, 2 for a trailing stop, 3 for a number
    /// of candles.
    pub kind: f64,
    /// 1 for percent, 2 for points.
    pub mode: f64,
    pub amount: Expr,
    /// 0 to look at the price it trades at, 1 to leave at the stop, 2 to
    /// leave on the next candle.
    pub exit: f64,
    /// Whether its distance changes during the trade.
    pub follows: bool,
    pub at: usize,
    pub from: BTreeSet<usize>,
}

/// The names AmiBroker's test reads.
pub fn is_own(key: &str) -> bool {
    matches!(
        key,
        "buy"
            | "sell"
            | "short"
            | "cover"
            | "buyprice"
            | "sellprice"
            | "shortprice"
            | "coverprice"
            | "positionsize"
            | "positionscore"
            | "roundlotsize"
            | "ticksize"
            | "pointvalue"
            | "margindeposit"
            | "filter"
            | "title"
    )
}

/// What each side trades on, no when it never does.
struct Signals {
    buy: Expr,
    sell: Expr,
    short: Expr,
    cover: Expr,
}

const NO: Expr = Expr::Truth(false);

impl Reader<'_> {
    fn used(&mut self, from: &BTreeSet<usize>) {
        for id in from {
            self.fates[*id].is_used = true;
        }
    }

    /// Says that a statement could not be converted, and that it matters.
    fn stopped(&mut self, id: usize, reason: &str) {
        let fate = &mut self.fates[id];
        fate.is_used = true;
        fate.refused.get_or_insert(reason.to_owned());
    }

    /// Whether the formula trades at all.
    pub fn has_trades(&self) -> bool {
        ["buy", "short"].iter().any(|own| {
            self.global(own)
                .is_some_and(|val| val.what != What::Expr(NO) && val.what != What::Expr(num(0.0)))
        })
    }

    fn signal(&mut self, own: &str) -> (Expr, usize) {
        let Some(val) = self.global(own).cloned() else {
            return (NO, 0);
        };
        self.used(&val.from);
        let last = val.from.last().copied().unwrap_or_default();
        if val.frame.is_some()
            && let What::Expr(expr) = &val.what
            && self.is_data(expr)
        {
            self.stopped(
                last,
                "it is worked out on larger candles; put TimeFrameExpand around it",
            );
            return (NO, last);
        }
        match self.truth(val.what) {
            Ok(expr) => (expr, last),
            Err(reason) => {
                // A line before it may already say why.
                if !val.from.iter().any(|id| self.fates[*id].refused.is_some()) {
                    self.stopped(last, &reason);
                }
                (NO, last)
            }
        }
    }

    /// The rules, and the money the test starts with.
    pub fn trades(&mut self, notes: &mut Vec<String>) -> Option<Decimal> {
        let (buy, buy_at) = self.signal("buy");
        let (sell, sell_at) = self.signal("sell");
        let (short, short_at) = self.signal("short");
        let (cover, cover_at) = self.signal("cover");
        let mut signals = Signals {
            buy,
            sell,
            short,
            cover,
        };
        self.leave_first_only(&mut signals);
        self.prices(
            &mut signals,
            [
                ("buyprice", 0, buy_at),
                ("sellprice", 1, sell_at),
                ("shortprice", 2, short_at),
                ("coverprice", 3, cover_at),
            ],
            notes,
        );
        for (own, reason) in [
            (
                "roundlotsize",
                "FlintTrade takes the lot size from the instrument",
            ),
            (
                "ticksize",
                "FlintTrade takes the price step from the instrument",
            ),
            (
                "pointvalue",
                "FlintTrade takes what a point is worth from the instrument",
            ),
            (
                "positionscore",
                "it ranks several instruments; the strategy trades one here",
            ),
        ] {
            if let Some(val) = self.global(own).cloned() {
                let last = val.from.last().copied().unwrap_or_default();
                self.fates[last].is_used = true;
                self.fates[last].refused = None;
                self.fates[last].changed.push(reason.to_owned());
            }
        }
        let size = self.size(notes);
        let mut protection = Protection::default();
        let mut leave = [Vec::new(), Vec::new()];
        for stop in std::mem::take(&mut self.stops) {
            self.used(&stop.from);
            if let Err(reason) = self.stop(&stop, &mut protection, &mut leave) {
                self.stopped(stop.at, &reason);
            }
        }
        self.rules(&signals, &size, &protection, leave);
        self.file.prices.holding = Holding::Overnight;
        let (money, at) = self.options.get("initialequity")?.clone();
        self.fates[at].is_used = true;
        let What::Expr(money) = money else {
            return None;
        };
        Decimal::from_str_exact(&plain(&money)?.to_string()).ok()
    }

    /// AmiBroker's test skips a signal that repeats, as the rules here do, so
    /// an `ExRem` that only does the same is not needed. It is once a stop
    /// can close the trade, or a trade the other way.
    fn leave_first_only(&self, signals: &mut Signals) {
        let raw = |expr: &Expr| {
            let mut expr = expr.clone();
            let mut left = 8;
            loop {
                let written = self.once_out(&expr);
                let mut known = self.first_only.iter();
                match known.find(|own| own.0 == written || own.0 == expr) {
                    Some(own) if left > 0 => expr = own.1.clone(),
                    _ => return expr,
                }
                left -= 1;
            }
        };
        let (buy, sell) = (raw(&signals.buy), raw(&signals.sell));
        let (short, cover) = (raw(&signals.short), raw(&signals.cover));
        // Whether each `ExRem` waits for the signal that ends its trade.
        let fits = |own: &Expr, other: &Expr| {
            let written = self.once_out(own);
            let mut known = self.first_only.iter();
            known
                .find(|known| known.0 == written || known.0 == *own)
                .is_none_or(|known| raw(&known.2) == *other)
        };
        let one_way = short == NO || buy == NO;
        let turns = short == sell && cover == buy;
        if self.stops.is_empty()
            && (one_way || turns)
            && fits(&signals.buy, &sell)
            && fits(&signals.sell, &buy)
            && fits(&signals.short, &cover)
            && fits(&signals.cover, &short)
        {
            *signals = Signals {
                buy,
                sell,
                short,
                cover,
            };
        }
    }

    /// A calculation's own value, for its name.
    fn once_out(&self, expr: &Expr) -> Expr {
        let Expr::Name(own) = expr else {
            return expr.clone();
        };
        let mut known = self.file.calculations.iter();
        let known = known.find(|known| known.name == *own && known.larger.is_none());
        known.map_or_else(|| expr.clone(), |known| known.value.clone())
    }

    /// When and at which price orders fill.
    fn prices(
        &mut self,
        signals: &mut Signals,
        sides: [(&str, usize, usize); 4],
        notes: &mut Vec<String>,
    ) {
        let own = [&signals.buy, &signals.sell, &signals.short, &signals.cover];
        let active: Vec<(&str, usize, usize)> = sides
            .into_iter()
            .zip(own)
            .filter(|(_, signal)| **signal != NO)
            .map(|(side, _)| side)
            .collect();
        let mut price: Option<&str> = None;
        for (own, ..) in &active {
            let Some(val) = self.global(own).cloned() else {
                continue;
            };
            self.used(&val.from);
            let last = val.from.last().copied().unwrap_or_default();
            let expr = match &val.what {
                What::Expr(expr) => self.written_out(expr),
                _ => Expr::Missing,
            };
            // The price where the signal was, on the signal's own candle.
            let expr = match expr {
                Expr::Call { name: word, inputs } if word == "value_when" => {
                    let side = own.trim_end_matches("price");
                    let signal = self.global(side).map(|val| val.what.clone());
                    let is_own = matches!(&signal, Some(What::Expr(signal))
                        if self.written_out(signal) == inputs[0]);
                    if is_own {
                        inputs[1].clone()
                    } else {
                        Expr::Missing
                    }
                }
                expr => expr,
            };
            let found = match &expr {
                Expr::Name(word) if word == "open" => "open",
                Expr::Name(word) if word == "close" => "close",
                _ => {
                    self.stopped(
                        last,
                        "it trades at a price of its own; only Open and Close are read yet",
                    );
                    continue;
                }
            };
            if price.is_some_and(|known| known != found) {
                self.stopped(
                    last,
                    "it trades at the open one way and at the close the other",
                );
            }
            price = Some(found);
        }
        let mut delay = None;
        if let Some((delays, at)) = self.delays {
            self.fates[at].is_used = true;
            for (_, index, _) in &active {
                let own = delays[*index];
                #[allow(clippy::float_cmp)] // whole numbers
                if delay.is_some_and(|known| known != own) || own != 0.0 && own != 1.0 {
                    self.stopped(
                        at,
                        "FlintTrade can wait no candle or one, and the same for all orders",
                    );
                }
                delay = Some(own);
            }
        }
        let told = "The formula does not say when its orders trade; AmiBroker's own settings do.";
        let delay_told = "The formula does not say how many candles its orders wait (SetTradeDelays); AmiBroker's own settings do.";
        let forward = |reader: &Self, signals: &Signals| {
            Some(Signals {
                buy: reader.forward(&signals.buy)?,
                sell: reader.forward(&signals.sell)?,
                short: reader.forward(&signals.short)?,
                cover: reader.forward(&signals.cover)?,
            })
        };
        let early = "AmiBroker trades at the open of the very candle this is worked out from, before it can be known";
        let fill = match (delay, price) {
            (Some(1.0), None | Some("open")) => FillTime::NextOpen,
            (Some(1.0), _) => {
                let at = self.delays.map_or(0, |own| own.1);
                self.stopped(
                    at,
                    "it trades at the close of the next candle, which FlintTrade's test can't do",
                );
                FillTime::NextOpen
            }
            (Some(_), Some("open")) => {
                if let Some(moved) = forward(self, signals) {
                    *signals = moved;
                } else {
                    for (_, _, at) in &active {
                        self.stopped(*at, early);
                    }
                }
                FillTime::NextOpen
            }
            (Some(_), Some(_)) => FillTime::SameClose,
            (Some(_), None) => {
                notes.push(format!("{told} Here they trade at the close of the candle that gives the signal, as they wait no candle."));
                FillTime::SameClose
            }
            (None, None) => {
                notes.push(format!("{told} Here they trade at the next candle's open, as with a delay of one candle and the open price."));
                FillTime::NextOpen
            }
            (None, Some("close")) => {
                notes.push(format!("{delay_told} Here they wait none, and trade at the close of the candle that gives the signal."));
                FillTime::SameClose
            }
            (None, Some(_)) => {
                if let Some(moved) = forward(self, signals) {
                    *signals = moved;
                    notes.push(format!("{delay_told} Here they wait none, as the signals already look one candle back."));
                } else {
                    notes.push(format!(
                        "{delay_told} Here they wait one, and trade at the next candle's open."
                    ));
                }
                FillTime::NextOpen
            }
        };
        self.file.test.fill = fill;
    }

    /// The same answer one candle earlier, if it only looks back.
    fn forward(&self, expr: &Expr) -> Option<Expr> {
        let moved = |expr: &Expr| self.forward(expr).map(Box::new);
        let every = |parts: &[Expr]| {
            let parts = parts.iter().map(|part| self.forward(part));
            parts.collect::<Option<Vec<Expr>>>()
        };
        if !self.is_data(expr) {
            return Some(expr.clone());
        }
        let written = self.once_out(expr);
        if written != *expr {
            return self.forward(&written);
        }
        Some(match expr {
            Expr::Past { of, back } => {
                let back = plain(back).filter(|back| *back >= 1.0)?;
                ago((**of).clone(), num(back - 1.0))
            }
            Expr::Not(of) => not(self.forward(of)?),
            Expr::Minus(of) => Expr::Minus(moved(of)?),
            Expr::Math { op, left, right } => Expr::Math {
                op: *op,
                left: moved(left)?,
                right: moved(right)?,
            },
            Expr::Compare { op, left, right } => Expr::Compare {
                op: *op,
                left: moved(left)?,
                right: moved(right)?,
            },
            Expr::All(parts) => Expr::All(every(parts)?),
            Expr::Any(parts) => Expr::Any(every(parts)?),
            Expr::Choose {
                when,
                then,
                otherwise,
            } => Expr::Choose {
                when: moved(when)?,
                then: moved(then)?,
                otherwise: moved(otherwise)?,
            },
            Expr::Call { name, inputs } if !Self::reads_candle(name) => Expr::Call {
                name: name.clone(),
                inputs: every(inputs)?,
            },
            _ => return None,
        })
    }

    /// How much each entry trades.
    fn size(&mut self, notes: &mut Vec<String>) -> Size {
        let one = Size::Units(num(1.0));
        let has_margin = self.global("margindeposit").cloned();
        let (size, at) = if let Some((how, at)) = self.options.get("size").cloned() {
            let how = match how {
                What::Expr(how) => plain(&how).unwrap_or(0.0),
                _ => 0.0,
            };
            let key = format!("size {how}");
            let own = match self.options.get(&key) {
                Some((What::Expr(own), _)) => own.clone(),
                _ => return one,
            };
            let size = match how {
                1.0 => self.money(own),
                2.0 => Size::EquityPercent(own),
                4.0 => Size::Units(own),
                _ => {
                    self.stopped(
                        at,
                        "it changes a part of an open position, which isn't read yet",
                    );
                    return one;
                }
            };
            (size, at)
        } else if let Some(val) = self.global("positionsize").cloned() {
            self.used(&val.from);
            let at = val.from.last().copied().unwrap_or_default();
            let own = match self.number(val.what) {
                Ok(own) => own,
                Err(reason) => {
                    self.stopped(at, &reason);
                    return one;
                }
            };
            let size = match now(&own, &self.settings) {
                Some(own) if own < -2000.0 => Size::Units(num(-own - 2000.0)),
                Some(own) if (-1000.0..0.0).contains(&own) => Size::EquityPercent(num(-own)),
                Some(own) if own < 0.0 => {
                    self.stopped(
                        at,
                        "it changes a part of an open position, which isn't read yet",
                    );
                    return one;
                }
                Some(_) => self.money(own),
                None => match own {
                    // A minus sign means a part of the account.
                    Expr::Minus(own) => Size::EquityPercent(*own),
                    own => self.money(own),
                },
            };
            (size, at)
        } else {
            notes.push("The formula does not say how much to buy; AmiBroker's own settings do. Here it buys one unit. Change the size to suit you.".to_owned());
            return one;
        };
        let (Size::Units(own) | Size::Money(own) | Size::EquityPercent(own) | Size::Lots(own)) =
            &size;
        if self.is_data(own) && self.file.test.fill == FillTime::NextOpen {
            self.fates[at]
                .changed
                .push("its size is worked out on the signal's candle, as the entry's candle is not finished yet".to_owned());
        }
        if let Some(margin) = has_margin
            && !matches!(size, Size::Units(_))
        {
            self.used(&margin.from);
            let last = margin.from.last().copied().unwrap_or_default();
            self.stopped(last, "it buys by margin, and FlintTrade sizes by the full value; give the size in units instead");
        }
        size
    }

    /// Rupees, or units when it is so many times the price.
    fn money(&self, own: Expr) -> Size {
        let price = match self.global("buyprice").map(|val| &val.what) {
            Some(What::Expr(price)) => price.clone(),
            _ => name("close"),
        };
        if let Expr::Math {
            op: MathOp::Multiply,
            left,
            right,
        } = self.once_out(&own)
        {
            if *left == price {
                return Size::Units(*right);
            }
            if *right == price {
                return Size::Units(*left);
            }
        }
        Size::Money(own)
    }

    fn stop(
        &mut self,
        stop: &Stop,
        protection: &mut Protection,
        leave: &mut [Vec<Expr>; 2],
    ) -> Read<()> {
        let is_next = self.file.test.fill == FillTime::NextOpen;
        let changes = self.is_data(&stop.amount);
        let at = stop.at;
        let mut changed = |reason: &str| self.fates[at].changed.push(reason.to_owned());
        if stop.kind == 3.0 {
            if changes {
                return Err("its number of candles changes".to_owned());
            }
            changed("AmiBroker does not say on which candle it counts from; compare one trade");
            let count = if is_next {
                sub(stop.amount.clone(), num(1.0))
            } else {
                stop.amount.clone()
            };
            let done = compare(CompareOp::AtLeast, name("candles_in_trade"), count);
            for side in leave {
                side.push(done.clone());
            }
            return Ok(());
        }
        if stop.mode != 1.0 && stop.mode != 2.0 {
            return Err("it is a part of the profit, which isn't read yet".to_owned());
        }
        let level = if stop.mode == 1.0 {
            Level::Percent(stop.amount.clone())
        } else {
            Level::Points(stop.amount.clone())
        };
        if stop.exit == 1.0 {
            if stop.follows && changes {
                changed(
                    "its distance changes during the trade in AmiBroker; here it stays as it was at the signal",
                );
            } else if changes && is_next {
                changed(
                    "its distance is worked out on the signal's candle, as the entry's candle is not finished yet",
                );
            }
            let is_at_once = self.options.get("activatestopsimmediately");
            let is_at_once =
                is_at_once.is_some_and(|own| own.0 != What::Expr(NO) && own.0 != num(0.0).into());
            if is_next && !is_at_once {
                self.fates[at].changed.push("here it also works on the candle of the entry; in AmiBroker only with ActivateStopsImmediately".to_owned());
            }
            match stop.kind {
                0.0 => protection.stop = Some(level),
                1.0 => protection.target = Some(level),
                _ => {
                    self.fates[at].changed.push("AmiBroker does not say how the stop follows the price inside a candle; compare one trade".to_owned());
                    protection.trail = Some(Trail {
                        by: level,
                        after: None,
                    });
                }
            }
            return Ok(());
        }
        if stop.kind == 2.0 || changes {
            return Err("it does not leave at the stop itself, and that is read only for a fixed loss or profit; make its fourth value 1".to_owned());
        }
        let is_close = stop.exit == 0.0;
        if is_close == is_next {
            return Err(if is_close {
                "it looks only at the open of each candle, which FlintTrade's rules can't do; make its fourth value 1"
            } else {
                "it leaves at the close of the next candle, which FlintTrade's test can't do; make its fourth value 1"
            }
            .to_owned());
        }
        let entry = || name("entry_price");
        let price = |up: bool| match (&level, up) {
            (Level::Percent(by), true) => mul(entry(), add(num(1.0), div(by.clone(), num(100.0)))),
            (Level::Percent(by), false) => mul(entry(), sub(num(1.0), div(by.clone(), num(100.0)))),
            (Level::Points(by) | Level::Price(by), true) => add(entry(), by.clone()),
            (Level::Points(by) | Level::Price(by), false) => sub(entry(), by.clone()),
        };
        for (index, side) in leave.iter_mut().enumerate() {
            // A long's profit and a short's loss are above the entry.
            let up = (stop.kind == 1.0) == (index == 0);
            let own = match (is_close, up) {
                (true, _) => "close",
                (false, true) => "high",
                (false, false) => "low",
            };
            let op = if up {
                CompareOp::AtLeast
            } else {
                CompareOp::AtMost
            };
            let hit = compare(op, name(own), price(up));
            side.push(if is_next {
                all([hit, above(name("candles_in_trade"), num(0.0))])
            } else {
                hit
            });
        }
        Ok(())
    }

    fn is_on(&self, option: &str) -> bool {
        self.options
            .get(option)
            .is_none_or(|(what, _)| *what != What::Expr(NO) && *what != What::Expr(num(0.0)))
    }

    fn rules(
        &mut self,
        signals: &Signals,
        size: &Size,
        protection: &Protection,
        leave: [Vec<Expr>; 2],
    ) {
        for option in [
            "allowsamebarexit",
            "reversesignalforcesexit",
            "activatestopsimmediately",
        ] {
            if let Some((_, at)) = self.options.get(option) {
                self.fates[*at].is_used = true;
            }
        }
        let same_bar = self.is_on("allowsamebarexit");
        let turns = self.is_on("reversesignalforcesexit");
        let enter = |side: Side| -> Step {
            Action::Enter(Box::new(Entry {
                side,
                size: size.clone(),
                limit: None,
                trigger: None,
                id: None,
                group: None,
                protection: protection.clone(),
            }))
            .into()
        };
        // A trade that opens and closes at one price is no trade here.
        let alone = |reader: &Self, own: &Expr, other: &Expr| {
            let is_apart = !same_bar || *other == NO || *own == NO || reader.are_apart(own, other);
            if is_apart {
                own.clone()
            } else {
                all([own.clone(), not(other.clone())])
            }
        };
        let flat = chain(vec![
            (alone(self, &signals.buy, &signals.sell), enter(Side::Buy)),
            (
                alone(self, &signals.short, &signals.cover),
                enter(Side::Sell),
            ),
        ]);
        let close = || -> Step {
            Action::Close {
                id: None,
                part: None,
            }
            .into()
        };
        let held = |own: &Expr, other: &Expr, side: Side, stops: Vec<Expr>| {
            let mut out = vec![own.clone()];
            out.extend(stops);
            if turns && !same_bar {
                out.insert(1, other.clone());
            }
            let turn = if turns && same_bar { other.clone() } else { NO };
            // What already turns the trade round need not close it too.
            out.retain(|own| *own != turn);
            chain(vec![(turn, enter(side)), (any(out), close())])
        };
        let [long_stops, short_stops] = leave;
        let long = held(&signals.sell, &signals.short, Side::Sell, long_stops);
        let short = held(&signals.cover, &signals.buy, Side::Buy, short_stops);
        let mut sides = vec![(equal(name("position"), num(0.0)), flat)];
        if signals.buy != NO {
            sides.push((above(name("position"), num(0.0)), long));
        }
        if signals.short != NO {
            sides.push((below(name("position"), num(0.0)), short));
        }
        sides.retain(|(_, steps)| !steps.is_empty());
        let mut sides = sides.into_iter();
        let Some((when, then)) = sides.next() else {
            return;
        };
        self.file.rules = vec![
            Action::If {
                when,
                then,
                otherwise_if: sides
                    .map(|(when, then)| Branch {
                        comment: None,
                        when,
                        then,
                    })
                    .collect(),
                otherwise: Vec::new(),
            }
            .into(),
        ];
    }

    /// Whether two signals can never come on the same candle.
    fn are_apart(&self, a: &Expr, b: &Expr) -> bool {
        let parts = |expr: &Expr| match self.written_out(expr) {
            Expr::All(parts) => parts,
            one => vec![one],
        };
        let (a, b) = (parts(a), parts(b));
        a.iter().any(|a| b.iter().any(|b| oppose(a, b)))
    }
}

/// Which of two values an answer says is larger.
fn order(expr: &Expr) -> Option<(&Expr, &Expr)> {
    match expr {
        Expr::Call { name, inputs } if inputs.len() == 2 => match name.as_str() {
            "crosses_above" => Some((&inputs[0], &inputs[1])),
            "crosses_below" => Some((&inputs[1], &inputs[0])),
            _ => None,
        },
        Expr::Compare { op, left, right } => match op {
            CompareOp::Above => Some((left, right)),
            CompareOp::Below => Some((right, left)),
            _ => None,
        },
        _ => None,
    }
}

fn oppose(a: &Expr, b: &Expr) -> bool {
    if *a == not(b.clone()) {
        return true;
    }
    let (Some((high, low)), Some((other_high, other_low))) = (order(a), order(b)) else {
        return false;
    };
    // Above 70 and below 30 can't both be.
    let is_at_least =
        |a: &Expr, b: &Expr| a == b || plain(a).zip(plain(b)).is_some_and(|(a, b)| a >= b);
    high == other_low && is_at_least(low, other_high)
        || low == other_high && is_at_least(other_low, high)
}

/// Does the first of these whose question is yes.
fn chain(steps: Vec<(Expr, Step)>) -> Vec<Step> {
    let mut steps = steps.into_iter().filter(|(when, _)| *when != NO);
    let Some((when, first)) = steps.next() else {
        return Vec::new();
    };
    vec![
        Action::If {
            when,
            then: vec![first],
            otherwise_if: steps
                .map(|(when, step)| Branch {
                    comment: None,
                    when,
                    then: vec![step],
                })
                .collect(),
            otherwise: Vec::new(),
        }
        .into(),
    ]
}
