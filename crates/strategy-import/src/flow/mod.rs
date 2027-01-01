//! Reads OpenAlgo Flow workflows.
//!
//! A workflow is a drawing: a trigger, questions, prices and orders joined by
//! wires, and OpenAlgo walks it afresh on every run. [`convert`] walks it once
//! and writes down what a run does as the steps of a candle's close. The
//! report has one line for each node, in the file's order.
//!
//! What a run knows about the position decides what an order means: a sale
//! closes a long position, and opens a short one when there is none. The walk
//! is therefore repeated until it knows every position the workflow can hold.

mod data;
mod graph;
mod indicators;
mod options;
mod orders;
pub(crate) mod position;
mod text;

use std::collections::HashSet;

use flinttrade_core::Decimal;
use flinttrade_strategy::StrategyFile;
use flinttrade_strategy::file::{
    Action, Branch, CandleSize, Clock, CompareOp, EmaStart, Expr, Holding, MathOp, Remembered, Step,
};
use serde_json::Value;

use self::data::{Output, Val};
use self::graph::{Flow, Node, Way};
use self::position::{Limit, Possible};
use crate::pine::names;
use crate::pine::value::{self, call, compare, name, num};
use crate::report::{Line, Report};
use crate::{Import, Mark, Options};

type Read<T> = Result<T, String>;

/// The most times a workflow is walked to learn its positions.
const WALKS: usize = 12;
/// The most steps written before a workflow is given up.
const MOST_STEPS: usize = 5000;
/// The money OpenAlgo's own practice account starts with.
const START_MONEY: i64 = 10_000_000;

const FORMING: &str = "OpenAlgo reads this larger candle while it is still being formed; here it is the last finished one";
const REPEATED: &str = "OpenAlgo places another order on every run, and the ones before it stay; here a new one takes the place of the one still waiting";

/// Converts an OpenAlgo Flow workflow, exported as JSON.
///
/// The answer always has a report. It has a strategy when the workflow places
/// orders, and that strategy always passes [`StrategyFile::check`].
///
/// The candle follows from the workflow's schedule; `options` gives it for a
/// workflow that runs on something else.
#[must_use]
pub fn convert(source: &str, options: &Options) -> Import {
    let nothing = |note: String, lines: Vec<Line>| Import {
        strategy: None,
        report: Report {
            lines,
            notes: vec![note],
            is_strategy: false,
            is_draft: false,
            runs_as_is: false,
        },
        start_money: None,
    };
    let flow = match Flow::read(source) {
        Ok(flow) => flow,
        Err(problem) => return nothing(problem, Vec::new()),
    };
    let mut reach = Possible::flat();
    for _ in 0..WALKS {
        let mut reader = Reader::new(&flow, options, reach.clone());
        reader.whole_flow();
        let more = reach.and(&reader.reached);
        if more != reach && !reader.acts_once() {
            reach = more;
            continue;
        }
        let lines = reader.lines();
        if !flow.nodes.iter().any(|node| orders::is_order(&node.kind)) {
            return nothing("This workflow places no orders.".to_owned(), lines);
        }
        if let Err(problems) = reader.file.check() {
            let problem = problems
                .first()
                .map(ToString::to_string)
                .unwrap_or_default();
            return nothing(
                format!("This workflow could not be turned into a strategy: {problem}"),
                lines,
            );
        }
        return Import {
            strategy: Some(reader.file),
            report: Report {
                lines,
                notes: reader.whole,
                is_strategy: true,
                is_draft: false,
                runs_as_is: false,
            },
            start_money: reader.uses_money.then(|| Decimal::from(START_MONEY)),
        };
    }
    nothing(
        "This workflow could not be turned into a strategy: its positions can't be told."
            .to_owned(),
        Vec::new(),
    )
}

/// The answers a run gave on the way to a node.
type Path = Vec<(usize, bool)>;

/// How something that happened on one path looks from another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    /// It has happened.
    Always,
    /// It can't have.
    Never,
    /// It depends on an answer not on this path.
    Maybe,
}

fn seen(from: &Path, then: &Path) -> Seen {
    let answer = |node: usize| then.iter().find(|(other, _)| *other == node);
    let mut all = true;
    for (node, yes) in from {
        match answer(*node) {
            Some((_, other)) if other != yes => return Seen::Never,
            Some(_) => {}
            None => all = false,
        }
    }
    if all { Seen::Always } else { Seen::Maybe }
}

/// A question's answers. Neither is yes while a value it needs is missing.
#[derive(Debug, Clone)]
struct Answers {
    yes: Expr,
    no: Expr,
    /// The values that may be missing.
    needs: Vec<Expr>,
    /// It could not be converted: both answers are kept, never followed.
    refused: bool,
}

impl Answers {
    fn sure(yes: Expr) -> Self {
        Self {
            no: value::not(yes.clone()),
            yes,
            needs: Vec::new(),
            refused: false,
        }
    }

    fn refused() -> Self {
        Self {
            yes: Expr::Truth(false),
            no: Expr::Truth(false),
            needs: Vec::new(),
            refused: true,
        }
    }
}

/// When a run happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Runs {
    /// Every so many minutes by the clock.
    Every(u16),
    /// Once a day at this minute.
    At(u16),
    /// At every candle's close.
    Candles,
}

struct Reader<'a> {
    flow: &'a Flow,
    file: StrategyFile,
    /// The minutes of a candle.
    base: u16,
    /// The minutes the market opens and closes at.
    hours: (u16, u16),
    runs: Runs,
    /// The instrument, by symbol and exchange, and the product.
    traded: Option<(String, String)>,
    product: Option<String>,
    marks: Vec<(Option<Mark>, Vec<String>)>,
    whole: Vec<String>,
    /// The names the file has already.
    known: HashSet<String>,
    /// Every position known so far, and every one this walk found.
    reach: Possible,
    reached: Possible,
    path: Path,
    limits: Vec<Limit>,
    asked: Vec<(usize, Path, Answers)>,
    values: Vec<(String, Path, Output)>,
    /// The orders of this run so far: the path, and the position after them
    /// when it is known.
    sent: Vec<(Path, Option<Possible>)>,
    /// The entries of this run: the path, the name, the side and the units.
    entries: Vec<(Path, String, flinttrade_strategy::file::Side, Expr)>,
    has_waiting: bool,
    uses_money: bool,
    steps: usize,
}

impl<'a> Reader<'a> {
    fn new(flow: &'a Flow, options: &Options, reach: Possible) -> Self {
        let traded = orders::instrument(flow);
        let exchange = traded
            .as_ref()
            .map_or("NSE", |(_, exchange)| exchange.as_str());
        let hours = orders::hours(exchange);
        let trigger = &flow.nodes[flow.trigger];
        let runs = runs(trigger);
        let base = candle(flow, runs, hours, options);
        let title: String = flow.name.chars().filter(|c| !c.is_control()).collect();
        let mut file = StrategyFile::new(title.trim(), CandleSize::Minutes(base));
        file.test.ema_start = EmaStart::FirstValue;
        Self {
            flow,
            file,
            base,
            hours,
            runs,
            traded,
            product: None,
            marks: vec![(None, Vec::new()); flow.nodes.len()],
            whole: Vec::new(),
            known: HashSet::new(),
            reached: reach.clone(),
            reach,
            path: Vec::new(),
            limits: Vec::new(),
            asked: Vec::new(),
            values: Vec::new(),
            sent: Vec::new(),
            entries: Vec::new(),
            has_waiting: false,
            uses_money: false,
            steps: 0,
        }
    }

    /// Whether the workflow ends with its first run.
    fn acts_once(&self) -> bool {
        let trigger = self.node(self.flow.trigger);
        trigger.kind == "priceAlert" && word(trigger, "trigger").as_deref() != Some("every_time")
    }

    fn mark(&mut self, at: usize, mark: Mark, reason: Option<&str>) {
        let (old, reasons) = &mut self.marks[at];
        *old = Some(old.map_or(mark, |old| old.max(mark)));
        if let Some(reason) = reason
            && !reasons.iter().any(|known| known == reason)
        {
            reasons.push(reason.to_owned());
        }
    }

    /// Marks a node that can't be converted, and keeps it in the rules.
    fn refuse(&mut self, at: usize, reason: &str) -> Step {
        self.mark(at, Mark::NotConverted, Some(reason));
        Action::NotConverted {
            source: self.flow.nodes[at].line(),
            reason: reason.to_owned(),
        }
        .into()
    }

    fn lines(&self) -> Vec<Line> {
        let nodes = self.flow.nodes.iter().zip(&self.marks).enumerate();
        nodes
            .map(|(index, (node, (mark, reasons)))| Line {
                number: index + 1,
                source: node.line(),
                mark: mark.unwrap_or(Mark::LeftOut),
                reasons: match mark {
                    Some(_) => reasons.clone(),
                    None => vec!["no run ever gets here".to_owned()],
                },
            })
            .collect()
    }

    fn node(&self, at: usize) -> &'a Node {
        &self.flow.nodes[at]
    }

    /// Walks the workflow and writes the file.
    fn whole_flow(&mut self) {
        let trigger = self.flow.trigger;
        self.whole.push(match &self.traded {
            Some((symbol, exchange)) => format!(
                "It trades {symbol} on {exchange}: pick that instrument when you test or start it."
            ),
            None => "The workflow does not say what it trades: pick the instrument when you test or start it.".to_owned(),
        });
        self.whole.push("OpenAlgo runs a workflow about two seconds after the clock time and orders at once. Here the rules run when the candle closes, and a test fills their orders at the next candle's open.".to_owned());
        let mut rules = Vec::new();
        let body = match self.start(trigger) {
            Ok((when, first)) => {
                let mut body = first;
                body.extend(self.follow(trigger, |way| way != Way::No));
                match when {
                    Some(when) if !body.is_empty() => vec![self.when(trigger, when, body)],
                    _ => body,
                }
            }
            Err(reason) => {
                rules.push(self.refuse(trigger, &reason));
                self.follow(trigger, |_| true)
            }
        };
        rules.extend(body);
        rules.extend(self.never_reached());
        if self.has_waiting && self.file.exits.square_off.is_none() {
            // OpenAlgo's orders are for one day.
            if let Some(close) = value::clock(self.hours.1) {
                rules.push(Step {
                    comment: Some("Orders still waiting end with the day.".to_owned()),
                    action: Action::If {
                        when: compare(CompareOp::AtLeast, name("close_time"), close),
                        then: vec![Action::Cancel { id: None }.into()],
                        otherwise_if: Vec::new(),
                        otherwise: Vec::new(),
                    },
                });
            }
        }
        if self.product.is_none() {
            self.file.prices.holding = Holding::Overnight;
        }
        self.finish(rules);
        let mut opens = false;
        each_step(&self.file.rules, &mut |step| {
            opens |= matches!(step.action, Action::Enter(_) | Action::NotConverted { .. });
        });
        if !opens {
            self.whole.push("It has no order that opens a position. A strategy here acts only on what it bought or sold itself, so add an entry to these rules.".to_owned());
        }
    }

    fn when(&self, at: usize, when: Expr, then: Vec<Step>) -> Step {
        Step {
            comment: self.comment(at),
            action: Action::If {
                when,
                then,
                otherwise_if: Vec::new(),
                otherwise: Vec::new(),
            },
        }
    }

    fn comment(&self, at: usize) -> Option<String> {
        let label = self.node(at).label()?;
        Some(label.chars().filter(|c| !c.is_control()).collect())
    }

    /// The trigger: when to run, and what to do first.
    fn start(&mut self, at: usize) -> Read<(Option<Expr>, Vec<Step>)> {
        let node = self.node(at);
        match node.kind.as_str() {
            "start" => Ok((self.schedule(at)?, Vec::new())),
            "priceAlert" => self.alert(at),
            "webhookTrigger" => Err("it runs when another program calls its web address; here the rules run when a candle closes, so say here when to act".to_owned()),
            _ => Err("it runs when an order changes; here the rules run when a candle closes, so say here when to act".to_owned()),
        }
    }

    fn schedule(&mut self, at: usize) -> Read<Option<Expr>> {
        let node = self.node(at);
        let (open, close) = self.hours;
        let mut when = Vec::new();
        self.mark(at, Mark::Converted, None);
        match word(node, "scheduleType").unwrap_or_default().as_str() {
            "interval" => {
                let Runs::Every(every) = self.runs else {
                    return Err("its interval can't be read".to_owned());
                };
                if word(node, "intervalUnit").as_deref() == Some("seconds") {
                    self.mark(at, Mark::Changed, Some("it runs every few seconds; here it runs when each one-minute candle closes"));
                }
                if every > self.base {
                    if !1440_u16.is_multiple_of(every) {
                        self.mark(at, Mark::Changed, Some("its interval does not divide a day, so its runs may start from another minute here"));
                    }
                    when.push(value::equal(
                        value::math(MathOp::Remainder, self.minute_of_day(), num(every.into())),
                        num(0.0),
                    ));
                }
            }
            kind @ ("daily" | "weekly") => {
                let Runs::At(time) = self.runs else {
                    return Err("its time can't be read".to_owned());
                };
                if time >= close {
                    return Err("it runs at or after the market's close, when there is no candle left to order on".to_owned());
                }
                if time <= open {
                    self.mark(at, Mark::Changed, Some("it runs before the day has a candle; here it runs when the day's first candle closes"));
                    when.push(name("new_day"));
                } else if let Some(time) = value::clock(time) {
                    when.push(value::equal(name("close_time"), time));
                }
                if kind == "weekly" {
                    let days: Option<Vec<f64>> = node
                        .data
                        .get("days")
                        .and_then(Value::as_array)
                        .map(|days| days.iter().filter_map(Value::as_f64).collect());
                    let days = days
                        .filter(|days| !days.is_empty())
                        .ok_or("it does not say on which days it runs")?;
                    let mut asks: Vec<Expr> = days
                        .iter()
                        .map(|day| value::equal(name("weekday"), num(day + 1.0)))
                        .collect();
                    when.push(if asks.len() == 1 {
                        asks.remove(0)
                    } else {
                        Expr::Any(asks)
                    });
                } else if node.data.contains_key("days") {
                    self.mark(at, Mark::Converted, Some("OpenAlgo reads its days only for a weekly schedule, so it runs on every trading day"));
                }
            }
            "once" => return Err("it runs once, on one date; say here when to act".to_owned()),
            "manual" => {
                return Err("it runs only when you press Run; say here when to act".to_owned());
            }
            _ => return Err("its schedule can't be read".to_owned()),
        }
        let mut from_open = matches!(self.runs, Runs::Every(every) if open.is_multiple_of(every));
        if node.data.get("marketHoursOnly").and_then(Value::as_bool) == Some(true) {
            let time = |key: &str, usual: &str| {
                let text = word(node, key).unwrap_or_else(|| usual.to_owned());
                clock_minutes(&text).ok_or("its market hours can't be read")
            };
            let from = time("marketHoursStart", "09:15")?;
            from_open &= from <= open;
            let to = time("marketHoursEnd", "15:15")?;
            let fixed = match self.runs {
                Runs::At(time) => Some(time.max(open + 1)),
                _ => None,
            };
            if fixed.is_some_and(|time| time < from || time > to) {
                return Err("its time is outside its own market hours, so it never runs".to_owned());
            }
            if fixed.is_none() {
                if from > open
                    && let Some(from) = value::clock(from)
                {
                    when.push(compare(CompareOp::AtLeast, name("close_time"), from));
                }
                if to < close
                    && let Some(to) = value::clock(to)
                {
                    when.push(compare(CompareOp::AtMost, name("close_time"), to));
                }
            }
        }
        if from_open {
            self.mark(at, Mark::Changed, Some("OpenAlgo also runs as the market opens, before the day has a candle; here the first run is when the first candle closes"));
        }
        Ok(all(when))
    }

    /// The minutes since midnight at the candle's close.
    fn minute_of_day(&self) -> Expr {
        let opened = value::add(value::mul(name("hour"), num(60.0)), name("minute"));
        value::add(opened, num(self.base.into()))
    }

    fn alert(&mut self, at: usize) -> Read<(Option<Expr>, Vec<Step>)> {
        let node = self.node(at);
        self.check_symbol(node)?;
        let number = |key: &str| number(node, key).ok_or(format!("its {key} is not a number"));
        let price = || number("price").map(num);
        let inside = |back: bool| -> Read<Expr> {
            let price = if back {
                value::before(name("close"))
            } else {
                name("close")
            };
            Ok(Expr::All(vec![
                compare(
                    CompareOp::AtLeast,
                    price.clone(),
                    num(number("priceLower")?),
                ),
                compare(CompareOp::AtMost, price, num(number("priceUpper")?)),
            ]))
        };
        let close = || name("close");
        let when = match word(node, "condition").unwrap_or_default().as_str() {
            "greater_than" | "above" => value::above(close(), price()?),
            "less_than" | "below" => value::below(close(), price()?),
            "crossing" => call("crosses", [close(), price()?]),
            "crossing_up" | "crosses_above" => call("crosses_above", [close(), price()?]),
            "crossing_down" | "crosses_below" => call("crosses_below", [close(), price()?]),
            "inside_channel" => inside(false)?,
            "outside_channel" => value::not(inside(false)?),
            "entering_channel" => value::both(inside(false)?, value::not(inside(true)?)),
            "exiting_channel" => {
                let Expr::All(mut parts) = inside(true)? else {
                    return Err("its channel can't be read".to_owned());
                };
                parts.push(value::not(inside(false)?));
                Expr::All(parts)
            }
            "moving_up" => value::above(close(), value::before(close())),
            "moving_down" => value::below(close(), value::before(close())),
            _ => return Err("it watches how far the price moves from tick to tick, which a candle does not show; say here when to act".to_owned()),
        };
        self.mark(
            at,
            Mark::Changed,
            Some(
                "OpenAlgo watches every price; here the price is looked at when each candle closes",
            ),
        );
        if word(node, "expiration").is_some_and(|until| until != "none") {
            self.mark(
                at,
                Mark::Changed,
                Some("it does not expire here: stop the strategy yourself"),
            );
        }
        if !self.acts_once() {
            return Ok((Some(when), Vec::new()));
        }
        // OpenAlgo switches the whole workflow off after its first alert.
        let done = self.fresh("alert_done");
        self.file.remembered.push(Remembered {
            name: done.clone(),
            comment: Some("The alert acts once.".to_owned()),
            start: Expr::Truth(false),
        });
        let once = value::both(value::not(name(&done)), when);
        let set = Action::Set {
            name: done,
            value: Expr::Truth(true),
        };
        Ok((Some(once), vec![set.into()]))
    }

    /// Everything behind the wires of a node that `take` accepts.
    fn follow(&mut self, from: usize, take: impl Fn(Way) -> bool) -> Vec<Step> {
        let mut steps = Vec::new();
        for (way, to) in &self.flow.out[from] {
            if take(*way) {
                steps.extend(self.arrive(*to));
            }
        }
        steps
    }

    fn arrive(&mut self, at: usize) -> Vec<Step> {
        self.steps += 1;
        if self.steps > MOST_STEPS || self.path.len() > 40 {
            return vec![self.refuse(
                at,
                "this workflow has too many ways to get here to write them all out",
            )];
        }
        let node = self.node(at);
        if node.is_question() {
            return self.question(at);
        }
        let mut steps = match self.act(at) {
            Ok(steps) => steps,
            Err(reason) => vec![self.refuse(at, &reason)],
        };
        steps.extend(self.follow(at, |_| true));
        steps
    }

    /// The answers a node gave on every way to here.
    fn answers(&self, at: usize) -> Option<&Answers> {
        let mut asked = self.asked.iter();
        asked
            .find(|(node, path, _)| *node == at && seen(path, &self.path) == Seen::Always)
            .map(|(_, _, answers)| answers)
    }

    fn question(&mut self, at: usize) -> Vec<Step> {
        if self.answers(at).is_some() {
            // A run asks each question once.
            return Vec::new();
        }
        let mut steps = Vec::new();
        let earlier = self
            .asked
            .iter()
            .any(|(node, path, _)| *node == at && seen(path, &self.path) == Seen::Maybe);
        let answers = if earlier {
            Err("some runs have asked this already and some have not, and OpenAlgo asks it only once".to_owned())
        } else if self.node(at).is_gate() {
            match self.gate(at) {
                Ok(Some(answers)) => Ok(answers),
                Ok(None) => return Vec::new(),
                Err(reason) => Err(reason),
            }
        } else {
            self.ask(at)
        };
        let answers = answers.unwrap_or_else(|reason| {
            steps.push(self.refuse(at, &reason));
            Answers::refused()
        });
        self.asked.push((at, self.path.clone(), answers.clone()));
        // Wires that are followed whatever the answer stay in their order.
        let flow = self.flow;
        for wires in flow.out[at].chunk_by(|a, b| is_plain(flow, *a) == is_plain(flow, *b)) {
            if is_plain(flow, wires[0]) {
                for (_, to) in wires {
                    steps.extend(self.arrive(*to));
                }
                continue;
            }
            let yes = self.branch(at, true, &answers.yes, wires, Way::Yes);
            let no = self.branch(at, false, &answers.no, wires, Way::No);
            steps.extend(self.ask_either(at, &answers, yes, no));
        }
        steps
    }

    fn branch(
        &mut self,
        at: usize,
        is_yes: bool,
        answer: &Expr,
        wires: &[(Way, usize)],
        way: Way,
    ) -> Vec<Step> {
        self.path.push((at, is_yes));
        let before = self.limits.len();
        self.limits.extend(position::limits(answer));
        let mut steps = Vec::new();
        for (_, to) in wires.iter().filter(|(own, _)| *own == way) {
            steps.extend(self.arrive(*to));
        }
        self.limits.truncate(before);
        self.path.pop();
        steps
    }

    fn ask_either(&self, at: usize, answers: &Answers, yes: Vec<Step>, no: Vec<Step>) -> Vec<Step> {
        let is = |answer: &Expr, truth| *answer == Expr::Truth(truth) && !answers.refused;
        if yes.is_empty() && no.is_empty() {
            return Vec::new();
        }
        if is(&answers.yes, true) {
            return yes;
        }
        if is(&answers.no, true) {
            return no;
        }
        if yes.is_empty() {
            return vec![self.when(at, answers.no.clone(), no)];
        }
        let mut step = self.when(at, answers.yes.clone(), yes);
        if let Action::If {
            otherwise_if,
            otherwise,
            ..
        } = &mut step.action
            && !no.is_empty()
        {
            if answers.needs.is_empty() && !answers.refused {
                *otherwise = no;
            } else {
                otherwise_if.push(Branch {
                    comment: None,
                    when: answers.no.clone(),
                    then: no,
                });
            }
        }
        vec![step]
    }

    /// A gate's answers; nothing while it still waits for one.
    fn gate(&mut self, at: usize) -> Read<Option<Answers>> {
        let node = self.node(at);
        let is_not = node.kind == "notGate";
        let count = if is_not {
            1
        } else {
            number(node, "inputCount").unwrap_or(2.0) as usize
        };
        let from = &self.flow.into[at];
        if from.len() != count {
            return Err(format!(
                "it waits for {count} answers and {} are wired to it, so OpenAlgo stops here with an error",
                from.len()
            ));
        }
        let mut given = Vec::new();
        for from in from {
            match self.answers(*from) {
                Some(answers) => given.push(answers.clone()),
                None => return Ok(None),
            }
        }
        self.mark(at, Mark::Converted, None);
        if given.iter().any(|answers| answers.refused) {
            return Ok(Some(Answers::refused()));
        }
        if is_not {
            let input = given.remove(0);
            return Ok(Some(Answers {
                yes: input.no,
                no: input.yes,
                ..input
            }));
        }
        let mut needs: Vec<Expr> = Vec::new();
        for need in given.iter().flat_map(|answers| &answers.needs) {
            if !needs.contains(need) {
                needs.push(need.clone());
            }
        }
        let yes_all: Vec<Expr> = given.iter().map(|answers| answers.yes.clone()).collect();
        let no_all: Vec<Expr> = given.iter().map(|answers| answers.no.clone()).collect();
        // Every answer must be there before a gate speaks at all.
        let whole = |answer: Expr| {
            let mut parts: Vec<Expr> = needs
                .iter()
                .map(|need| value::not(call("is_missing", [need.clone()])))
                .collect();
            parts.push(answer);
            all(parts).unwrap_or(Expr::Truth(true))
        };
        let (yes, no) = if node.kind == "andGate" {
            (
                all(yes_all).unwrap_or(Expr::Truth(true)),
                whole(any(no_all)),
            )
        } else {
            (
                whole(any(yes_all)),
                all(no_all).unwrap_or(Expr::Truth(true)),
            )
        };
        Ok(Some(Answers {
            yes,
            no,
            needs,
            refused: false,
        }))
    }

    fn ask(&mut self, at: usize) -> Read<Answers> {
        let node = self.node(at);
        let answers = match node.kind.as_str() {
            "varCondition" => {
                let left = self
                    .field(node, "leftValue")?
                    .ok_or("its left value is blank")?;
                let right = self
                    .field(node, "rightValue")?
                    .ok_or("its right value is blank")?;
                let op = operator(node)?;
                if let (Val::Truth(ask), Val::Truth(Expr::Truth(answer)))
                | (Val::Truth(Expr::Truth(answer)), Val::Truth(ask)) = (&left, &right)
                {
                    let is_same = match op {
                        CompareOp::Equal => true,
                        CompareOp::NotEqual => false,
                        _ => return Err("it asks whether a yes or no is larger".to_owned()),
                    };
                    if is_same == *answer {
                        Answers::sure(ask.clone())
                    } else {
                        Answers::sure(value::not(ask.clone()))
                    }
                } else {
                    self.compared(op, left.number()?, right.number()?)
                }
            }
            "priceCondition" => {
                let of = self.other(node)?;
                let field = word(node, "field").unwrap_or_else(|| "ltp".to_owned());
                if matches!(field.as_str(), "volume" | "close") {
                    return Err(format!(
                        "OpenAlgo has no price called {field} here and stops with an error"
                    ));
                }
                let left = self.quote(&field, of.as_ref())?;
                let key = if node.data.contains_key("value") {
                    "value"
                } else {
                    "threshold"
                };
                let right = self.field(node, key)?.ok_or("its value is blank")?;
                self.compared(operator(node)?, left, right.number()?)
            }
            "timeWindow" => {
                let time = |key: &str, usual: &str| {
                    let text = word(node, key).unwrap_or_else(|| usual.to_owned());
                    clock_minutes(&text)
                        .and_then(value::clock)
                        .ok_or("its times can't be read")
                };
                let (from, to) = (time("startTime", "09:15")?, time("endTime", "15:30")?);
                let past = compare(CompareOp::AtLeast, name("close_time"), from.clone());
                let until = compare(CompareOp::AtMost, name("close_time"), to.clone());
                let spans_midnight =
                    matches!((&from, &to), (Expr::Clock(a), Expr::Clock(b)) if a > b);
                let inside = if spans_midnight {
                    Expr::Any(vec![past, until])
                } else {
                    Expr::All(vec![past, until])
                };
                if node.data.contains_key("days") {
                    self.mark(at, Mark::Converted, Some("OpenAlgo does not read its days"));
                }
                if node.data.get("invertCondition").and_then(Value::as_bool) == Some(true) {
                    Answers::sure(value::not(inside))
                } else {
                    Answers::sure(inside)
                }
            }
            "timeCondition" => {
                let text = word(node, "targetTime").unwrap_or_default();
                let time = clock_minutes(&text)
                    .and_then(value::clock)
                    .ok_or("its time can't be read, or has seconds")?;
                // A run comes just after the minute, so it is past its time.
                let op = match operator(node)? {
                    CompareOp::Above | CompareOp::AtLeast => CompareOp::AtLeast,
                    CompareOp::Below | CompareOp::AtMost => CompareOp::Below,
                    CompareOp::Equal => CompareOp::Equal,
                    CompareOp::NotEqual => {
                        return Err("OpenAlgo has no != here and stops with an error".to_owned());
                    }
                };
                Answers {
                    yes: compare(op, name("close_time"), time.clone()),
                    no: compare(opposite(op), name("close_time"), time),
                    needs: Vec::new(),
                    refused: false,
                }
            }
            "positionCheck" => {
                self.check_position(node)?;
                let limit = number(node, "threshold").unwrap_or(0.0);
                let condition = word(node, "condition").unwrap_or_default();
                let (op, limit) = match condition.as_str() {
                    "exists" => (CompareOp::NotEqual, 0.0),
                    "not_exists" => (CompareOp::Equal, 0.0),
                    "quantity_above" | "pnl_above" => (CompareOp::Above, limit),
                    "quantity_below" | "pnl_below" => (CompareOp::Below, limit),
                    _ => {
                        return Err(format!(
                            "OpenAlgo does not know the condition {condition:?} and stops with an error"
                        ));
                    }
                };
                if condition.starts_with("pnl") {
                    self.sees_position(at)?;
                    self.compared(op, open_profit(), num(limit))
                } else if let Some(position) = self.known_position() {
                    let answer = position::passes(position, &(op, limit));
                    Answers {
                        yes: Expr::Truth(answer),
                        no: Expr::Truth(!answer),
                        needs: Vec::new(),
                        refused: false,
                    }
                } else {
                    self.sees_position(at)?;
                    self.compared(op, name("position"), num(limit))
                }
            }
            "fundCheck" => {
                self.mark(at, Mark::Changed, Some("this check is left out and taken as passed: a strategy here does not see the account's free money"));
                Answers::sure(Expr::Truth(true))
            }
            _ => return Err(format!("{} is not a question this import knows", node.kind)),
        };
        self.mark(at, Mark::Converted, None);
        Ok(answers)
    }

    fn compared(&self, op: CompareOp, left: Expr, right: Expr) -> Answers {
        let needs = [&left, &right]
            .into_iter()
            .filter(|side| may_miss(side))
            .cloned()
            .collect();
        Answers {
            yes: compare(op, left.clone(), right.clone()),
            no: compare(opposite(op), left, right),
            needs,
            refused: false,
        }
    }

    /// What a node that asks nothing does.
    fn act(&mut self, at: usize) -> Read<Vec<Step>> {
        let node = self.node(at);
        if orders::is_order(&node.kind) {
            return self.order(at);
        }
        let output = match node.kind.as_str() {
            "log" | "telegramAlert" | "whatsappAlert" | "group" | "subscribeLtp"
            | "subscribeQuote" | "subscribeDepth" | "unsubscribe" => {
                self.mark(at, Mark::LeftOut, Some("it places no orders"));
                return Ok(Vec::new());
            }
            "delay" => {
                self.mark(
                    at,
                    Mark::Changed,
                    Some("there is no wait here: what follows happens at the same candle's close"),
                );
                return Ok(Vec::new());
            }
            "waitUntil" => {
                return Err("it waits for a time in the middle of a run; give what follows its own time here".to_owned());
            }
            "variable" => self.variable(at),
            _ => self.data(at),
        };
        let usual = match node.kind.as_str() {
            "mathExpression" => "result",
            "variable" => "",
            _ => "ind",
        };
        let key = if node.kind == "variable" {
            "variableName"
        } else {
            "outputVariable"
        };
        let named = word(node, key).unwrap_or_else(|| usual.to_owned());
        match &output {
            Output::Failed(reason) => self.mark(at, Mark::LeftOut, Some(&reason.clone())),
            _ => self.mark(at, Mark::Converted, None),
        }
        self.values.push((named, self.path.clone(), output));
        Ok(Vec::new())
    }

    /// Nodes that matter and that no run reaches.
    fn never_reached(&mut self) -> Vec<Step> {
        let mut steps = Vec::new();
        for at in 0..self.flow.nodes.len() {
            let is_first = self.marks[at].0.is_none()
                && self.flow.into[at]
                    .iter()
                    .any(|from| self.marks[*from].0.is_some());
            if !is_first || !self.leads_to_order(at) {
                continue;
            }
            let reason = if self.node(at).is_gate() {
                "it waits for answers that no single run gives, or that only some runs give"
            } else {
                "no run ever gets here"
            };
            steps.push(self.refuse(at, reason));
        }
        steps
    }

    fn leads_to_order(&self, at: usize) -> bool {
        let mut left = vec![at];
        let mut known = HashSet::new();
        while let Some(at) = left.pop() {
            if known.insert(at) {
                if orders::is_order(&self.node(at).kind) {
                    return true;
                }
                left.extend(self.flow.out[at].iter().map(|(_, to)| *to));
            }
        }
        false
    }

    /// Drops what nothing uses, and adds what the rules turned out to need.
    fn finish(&mut self, mut rules: Vec<Step>) {
        let mut used = HashSet::new();
        crate::pine::steps::each_expr(&rules, &mut |expr| note_names(expr, &mut used));
        let mut first = Vec::new();
        for (extreme, of, choose) in [("day_high", "high", "max"), ("day_low", "low", "min")] {
            if !used.contains(extreme) {
                continue;
            }
            self.file.remembered.push(Remembered {
                name: extreme.to_owned(),
                comment: Some(format!("The day's {of} so far.")),
                start: Expr::Missing,
            });
            let so_far = call(choose, [name(extreme), name(of)]);
            first.push(Step::from(Action::Set {
                name: extreme.to_owned(),
                value: value::choose(name("new_day"), name(of), so_far),
            }));
        }
        if used.contains("start_equity") {
            self.file.remembered.push(Remembered {
                name: "start_equity".to_owned(),
                comment: Some("The money it started with.".to_owned()),
                start: Expr::Missing,
            });
            first.push(Step::from(Action::Set {
                name: "start_equity".to_owned(),
                value: call("or_else", [name("start_equity"), name("equity")]),
            }));
            self.uses_money = true;
        }
        first.append(&mut rules);
        self.file.rules = first;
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
        self.file
            .settings
            .retain(|setting| used.contains(&setting.name));
    }

    /// A name nothing in the file has yet.
    fn fresh(&mut self, wanted: &str) -> String {
        let plain = names::plain(wanted);
        let mut found = plain.clone();
        let mut count = 2_u32;
        while matches!(found.as_str(), "day_high" | "day_low" | "start_equity")
            || !self.known.insert(found.clone())
        {
            found = format!("{}_{count}", plain.trim_end_matches('_'));
            count += 1;
        }
        found
    }
}

fn each_step(steps: &[Step], see: &mut dyn FnMut(&Step)) {
    for step in steps {
        see(step);
        if let Action::If {
            then,
            otherwise_if,
            otherwise,
            ..
        } = &step.action
        {
            each_step(then, see);
            for branch in otherwise_if {
                each_step(&branch.then, see);
            }
            each_step(otherwise, see);
        }
    }
}

fn note_names(expr: &Expr, names: &mut HashSet<String>) {
    value::each(expr, &mut |part| {
        if let Expr::Name(name) = part {
            names.insert(name.clone());
        }
    });
}

/// Whether a wire is followed whatever the answer: a gate takes the answer
/// itself.
fn is_plain(flow: &Flow, (way, to): (Way, usize)) -> bool {
    way == Way::Always || flow.nodes[to].is_gate()
}

/// Every part, without those that are always yes; nothing when none is left.
fn all(parts: Vec<Expr>) -> Option<Expr> {
    let mut kept: Vec<Expr> = Vec::new();
    for part in parts {
        match part {
            Expr::Truth(true) => {}
            Expr::Truth(false) => return Some(Expr::Truth(false)),
            Expr::All(parts) => kept.extend(parts),
            part => kept.push(part),
        }
    }
    let mut unique: Vec<Expr> = Vec::new();
    for part in kept {
        if !unique.contains(&part) {
            unique.push(part);
        }
    }
    match unique.len() {
        0 => None,
        1 => unique.pop(),
        _ => Some(Expr::All(unique)),
    }
}

fn any(parts: Vec<Expr>) -> Expr {
    let mut kept: Vec<Expr> = Vec::new();
    for part in parts {
        match part {
            Expr::Truth(false) => {}
            Expr::Truth(true) => return part,
            Expr::Any(parts) => kept.extend(parts),
            part => kept.push(part),
        }
    }
    match kept.len() {
        0 => Expr::Truth(false),
        1 => kept.remove(0),
        _ => Expr::Any(kept),
    }
}

const fn opposite(op: CompareOp) -> CompareOp {
    match op {
        CompareOp::Above => CompareOp::AtMost,
        CompareOp::AtLeast => CompareOp::Below,
        CompareOp::Below => CompareOp::AtLeast,
        CompareOp::AtMost => CompareOp::Above,
        CompareOp::Equal => CompareOp::NotEqual,
        CompareOp::NotEqual => CompareOp::Equal,
    }
}

fn operator(node: &Node) -> Read<CompareOp> {
    word(node, "operator")
        .and_then(|op| CompareOp::from_code(&op))
        .ok_or_else(|| "its operator can't be read".to_owned())
}

fn open_profit() -> Expr {
    call("or_else", [name("open_profit"), num(0.0)])
}

/// Whether a value can be missing once the strategy runs.
fn may_miss(expr: &Expr) -> bool {
    const SURE: &[&str] = &[
        "open",
        "high",
        "low",
        "close",
        "volume",
        "hour",
        "minute",
        "day_of_month",
        "month",
        "year",
        "weekday",
        "candle_number",
        "position",
        "day_high",
        "day_low",
    ];
    match expr {
        Expr::Number(_) => false,
        Expr::Minus(inner) => may_miss(inner),
        Expr::Name(name) => !SURE.contains(&name.as_str()),
        Expr::Math { op, left, right } => {
            *op == MathOp::Divide && !matches!(**right, Expr::Number(_))
                || may_miss(left)
                || may_miss(right)
        }
        Expr::Call { name, inputs } => match name.as_str() {
            "or_else" => inputs.last().is_none_or(may_miss),
            "floor" | "ceil" | "abs" | "min" | "max" => inputs.iter().any(may_miss),
            _ => true,
        },
        _ => true,
    }
}

/// A field's plain words.
fn word(node: &Node, key: &str) -> Option<String> {
    match node.data.get(key)? {
        Value::String(text) if text.trim().is_empty() => None,
        Value::String(text) => Some(text.trim().to_owned()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// A field's plain number.
fn number(node: &Node, key: &str) -> Option<f64> {
    word(node, key)?
        .parse()
        .ok()
        .filter(|n: &f64| n.is_finite())
}

/// `09:15` or `09:15:00` as minutes.
fn clock_minutes(text: &str) -> Option<u16> {
    let text = text
        .strip_suffix(":00")
        .filter(|t| t.len() > 3)
        .unwrap_or(text);
    let padded = if text.len() == 4 {
        format!("0{text}")
    } else {
        text.to_owned()
    };
    Clock::from_code(&padded).map(Clock::minutes)
}

fn runs(trigger: &Node) -> Runs {
    if trigger.kind != "start" {
        return Runs::Candles;
    }
    match word(trigger, "scheduleType").as_deref() {
        Some("interval") => {
            let count = number(trigger, "intervalValue").unwrap_or(1.0);
            let minutes = match word(trigger, "intervalUnit").as_deref() {
                Some("seconds") => 1.0,
                Some("hours") => count * 60.0,
                _ => count,
            };
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // checked
            if (1.0..=1440.0).contains(&minutes) && minutes.fract() == 0.0 {
                Runs::Every(minutes as u16)
            } else {
                Runs::Candles
            }
        }
        Some("daily" | "weekly") => word(trigger, "time")
            .and_then(|time| clock_minutes(&time))
            .map_or(Runs::Candles, Runs::At),
        _ => Runs::Candles,
    }
}

/// The largest candle whose closes include every run and every larger candle
/// the workflow reads.
fn candle(flow: &Flow, runs: Runs, (open, close): (u16, u16), options: &Options) -> u16 {
    fn common(a: u16, b: u16) -> u16 {
        if b == 0 { a } else { common(b, a % b) }
    }
    let mut base = match runs {
        Runs::Every(every) => common(every, open),
        Runs::At(time) if time > open && time < close => common(time - open, 15),
        Runs::At(_) => 15,
        Runs::Candles => match options.candle {
            CandleSize::Minutes(minutes) => minutes,
            _ => 15,
        },
    };
    for node in &flow.nodes {
        if let Some(CandleSize::Minutes(minutes)) =
            word(node, "interval").and_then(|text| data::size(&text).ok())
        {
            base = common(base, minutes);
        }
        if word(node, "period").as_deref() == Some("previous_hour") {
            base = common(base, 60);
        }
    }
    base
}
