//! Scripts that work on whole columns of prices: vectorbt, and plain pandas.
//!
//! Neither has a strategy that runs candle by candle. vectorbt is given
//! columns that say when to enter and leave. A pandas script multiplies what
//! it holds by the return of the next candle, and that product is all there
//! is to say what it trades.

use flinttrade_strategy::file::{
    Action, CompareOp, Expr, FillTime, Level, MathOp, Remembered, Setting, SettingKind, Side,
};
use flinttrade_strategy::words::Kind;
use ruff_python_ast as py;
use ruff_text_size::{Ranged, TextRange};

use super::candles::Loop;
use super::indicators;
use super::orders::{Amount, Case};
use super::signals::market;
use super::value::{Read, Val, ago, all, any, is_flat, minus, not, now, pick, plain};
use super::{Library, Phase, Reader};
use crate::pine::value::{
    above, add, below, call, choose, compare, div, equal, mul, name, num, rewrite, sub,
};

type Named<'a> = Vec<(String, Val<'a>)>;

/// What a script does with its columns.
#[derive(Debug, Clone)]
pub enum Plan<'a> {
    /// `Portfolio.from_signals`
    Signals(Vec<Val<'a>>, Named<'a>, TextRange),
    /// It holds this over each candle, as known at that candle's close.
    Held(Expr, TextRange),
    /// It goes through the candles itself.
    Loop(Box<Loop<'a>>, TextRange),
    Unread(String, TextRange),
}

impl Plan<'_> {
    const fn at(&self) -> TextRange {
        match self {
            Self::Signals(_, _, at)
            | Self::Held(_, at)
            | Self::Loop(_, at)
            | Self::Unread(_, at) => *at,
        }
    }
}

const EARNED: &str = "it is what the test earned";
const OWN_CHARGES: &str = "a test here uses your broker's own charges";

/// Options that change nothing about when it trades.
const NO_MATTER: &[&str] = &[
    "freq",
    "log",
    "seed",
    "max_orders",
    "max_logs",
    "attach_call_seq",
    "call_seq",
    "wrapper_kwargs",
    "broadcast_kwargs",
    "group_by",
    "cash_sharing",
    "engine",
    "raise_reject",
    "allow_partial",
    "ffill_val_price",
    "update_value",
    "val_price",
    "min_size",
    "size_granularity",
    "use_stops",
];

/// Each entry and exit, long before short.
struct Signals {
    enter: [Expr; 2],
    leave: [Expr; 2],
}

/// The stops of `from_signals`, each a part of the entry's price.
struct Stops {
    stop: Option<Expr>,
    target: Option<Expr>,
    trails: bool,
    /// It has no high or low, so it only looks at closes.
    on_close: bool,
}

/// All that `from_signals` asks for.
struct Rules {
    signals: Signals,
    amount: Amount,
    stops: Stops,
    /// The name that remembers a trade is open, where a stop can end it.
    in_trade: Option<String>,
}

fn take<'a>(named: &mut Named<'a>, own: &str) -> Option<Val<'a>> {
    let at = named.iter().position(|(name, _)| name == own)?;
    Some(named.remove(at).1)
}

/// An option given as a word or as one of vectorbt's own names.
fn word(val: Option<Val<'_>>) -> Read<Option<String>> {
    let own = match val {
        None | Some(Val::None) => return Ok(None),
        Some(Val::Text(text)) => text,
        Some(Val::Path(path)) => path.rsplit('.').next().unwrap_or_default().to_owned(),
        Some(Val::Expr(Expr::Truth(truth))) => truth.to_string(),
        Some(_) => return Err("one of its options can't be read".to_owned()),
    };
    Ok(Some(own.to_ascii_lowercase().replace('_', "")))
}

/// Whether two questions are never both yes.
fn never_both(a: &Expr, b: &Expr) -> bool {
    use CompareOp::{Above, AtLeast, AtMost, Below};
    match (a, b) {
        (Expr::Truth(false), _) | (_, Expr::Truth(false)) => true,
        (Expr::All(parts), other) | (other, Expr::All(parts)) => {
            parts.iter().any(|part| never_both(part, other))
        }
        (Expr::Any(parts), other) | (other, Expr::Any(parts)) => {
            parts.iter().all(|part| never_both(part, other))
        }
        (Expr::Not(inner), other) | (other, Expr::Not(inner)) => **inner == *other,
        (Expr::Past { of: a, back: x }, Expr::Past { of: b, back: y }) => {
            x == y && never_both(a, b)
        }
        (
            Expr::Call {
                name: x,
                inputs: up,
            },
            Expr::Call {
                name: y,
                inputs: down,
            },
        ) => {
            let is_turned = matches!(
                (x.as_str(), y.as_str()),
                ("crosses_above", "crosses_below") | ("crosses_below", "crosses_above")
            );
            // Over one level and under another can't be on the same candle.
            is_turned
                && up.first() == down.first()
                && (up == down
                    || [up, down]
                        .iter()
                        .all(|inputs| inputs.get(1).is_some_and(|level| plain(level).is_some())))
        }
        (
            Expr::Compare {
                op: x,
                left: a,
                right: c,
            },
            Expr::Compare {
                op: y,
                left: b,
                right: d,
            },
        ) => {
            let (y, b, d) = if a == d && c == b {
                let turned = match y {
                    Above => Below,
                    Below => Above,
                    AtLeast => AtMost,
                    AtMost => AtLeast,
                    same => *same,
                };
                (turned, d, b)
            } else {
                (*y, b, d)
            };
            let (upper, lower) = match (x, y) {
                (Below | AtMost, Above | AtLeast) => (c, d),
                (Above | AtLeast, Below | AtMost) => (d, c),
                _ => return false,
            };
            let can_touch = matches!((x, y), (AtMost, AtLeast) | (AtLeast, AtMost));
            a == b
                && (upper == lower && !can_touch
                    || plain(upper)
                        .zip(plain(lower))
                        .is_some_and(|(upper, lower)| upper < lower))
        }
        _ => false,
    }
}

/// A part of one as a percentage, without the dust of the sum.
fn percent(part: &Expr) -> Expr {
    match plain(part) {
        Some(part) => num((part * 1e8).round() / 1e6),
        None => mul(part.clone(), num(100.0)),
    }
}

impl<'a> Reader<'a> {
    /// Whether the script works on whole columns.
    pub fn is_by_columns(&self) -> bool {
        matches!(self.library, Library::Vectorbt | Library::Pandas)
    }

    /// `name = 20` in the script itself: a setting, when it is the only value
    /// the name is given.
    pub fn is_constant(&mut self, target: &'a py::Expr, value: &'a py::Expr) -> bool {
        let py::Expr::Name(own) = target else {
            return false;
        };
        let own = own.id.as_str();
        let is_number = match value {
            py::Expr::UnaryOp(unary) => {
                unary.op == py::UnaryOp::USub && unary.operand.is_number_literal_expr()
            }
            value => value.is_number_literal_expr(),
        };
        if !is_number
            || !self.is_by_columns()
            || self.phase != Phase::Module
            || self.state.frames.len() != 1
            || self.given_twice.contains(own)
        {
            return false;
        }
        self.parameter(own, value, target.start());
        let val = self.params.get(own).cloned().unwrap_or(Val::None);
        self.globals.insert(own.to_owned(), val.clone());
        if let Some(frame) = self.state.frames.last_mut() {
            frame.insert(own.to_owned(), val);
        }
        true
    }

    /// A word of vectorbt, called.
    pub fn vectorbt(
        &mut self,
        path: &str,
        mut args: Vec<Val<'a>>,
        mut named: Named<'a>,
    ) -> Read<Val<'a>> {
        // `pd.Series.vbt.signals.clean(entries, exits)`
        if let Some((_, own)) = path.split_once(".vbt.") {
            let own = own.rsplit('.').next().unwrap_or(own);
            if own == "clean" && args.len() == 2 {
                self.is_used();
                return self.clean(&args);
            }
            if args.is_empty() {
                return Err(format!("{own} has nothing to work on"));
            }
            let of = args.remove(0);
            return self.method(of, own, args, named);
        }
        let parts: Vec<&str> = path.split('.').skip(1).collect();
        match parts.as_slice() {
            [source, "download" | "download_symbol" | "from_data"] if source.ends_with("Data") => {
                Ok(self.prices())
            }
            [.., "Portfolio", "from_signals"] => {
                let at = self.at;
                self.plans.push(Plan::Signals(args, named, at));
                Ok(Val::Path("vectorbt.result".to_owned()))
            }
            ["result", ..] => Ok(Val::Unknown("it is the test's result".to_owned())),
            [.., "Portfolio", "from_holding" | "from_random_signals"] => Ok(Val::Unknown(
                "it is another test, to compare with".to_owned(),
            )),
            [.., "Portfolio", own] => {
                let reason = format!("it trades by Portfolio.{own}, which isn't read yet");
                self.plans.push(Plan::Unread(reason.clone(), self.at));
                Ok(Val::Unknown(reason))
            }
            [library @ ("talib" | "pandas_ta")]
            | [
                "IndicatorFactory",
                library @ ("from_talib" | "from_pandas_ta"),
            ] => {
                let Some(Val::Text(own)) = args.first() else {
                    return Err("it names no indicator".to_owned());
                };
                let library = library.trim_start_matches("from_");
                Ok(Val::Path(format!("vectorbt.{library}.{own}")))
            }
            ["signals", "clean"] | ["signals", "nb", "clean_enex_nb"] if args.len() == 2 => {
                self.clean(&args)
            }
            [.., own, "run_combs"] => {
                let (index, windows) = match take(&mut named, "window") {
                    Some(windows) => (None, windows),
                    None => (Some(1), args.get(1).cloned().ok_or("it has no windows")?),
                };
                let is_pair = match take(&mut named, "r") {
                    None => true,
                    Some(count) => plain(&self.number(&count)?) == Some(2.0),
                };
                let Val::Tuple(windows) = windows else {
                    return Err("the windows it tries can't be read".to_owned());
                };
                if !is_pair || windows.len() < 2 {
                    return Err("it tries more than pairs of windows".to_owned());
                }
                self.changed("it tries every pair of its values; here it has the first pair, and you can try the others with FlintTrade's own optimiser");
                let mut pair = Vec::new();
                for window in windows.into_iter().take(2) {
                    let (mut args, mut named) = (args.clone(), named.clone());
                    match index {
                        Some(index) => args[index] = window,
                        None => named.push(("window".to_owned(), window)),
                    }
                    pair.push(self.vectorbt_run(own, args, named)?);
                }
                Ok(Val::Tuple(pair))
            }
            ["talib", own, "run"] => {
                self.first_of_each(&mut args, &mut named);
                let table = indicators::TALIB;
                let indicator = indicators::find(table, own)
                    .ok_or_else(|| format!("TA-Lib's {own} can't be worked out here yet"))?;
                let answer = self.indicator(indicator, args, named)?;
                self.with_lines(indicator.lines, answer)
            }
            ["pandas_ta", own, "run"] => {
                self.first_of_each(&mut args, &mut named);
                self.pandas_ta(&own.to_ascii_lowercase(), args, named)
            }
            [.., own, "run"] => self.vectorbt_run(own, args, named),
            _ => Ok(Val::Unknown(format!(
                "vectorbt's {} isn't read here yet",
                parts.join(".")
            ))),
        }
    }

    /// Entries and exits by turns: an entry counts only when the signal before
    /// it was an exit, whether or not a trade is still open.
    pub fn clean(&mut self, args: &[Val<'a>]) -> Read<Val<'a>> {
        let mut raw = Vec::new();
        for val in args {
            raw.push(self.truth(val)?);
        }
        let [enter, leave] = <[Expr; 2]>::try_from(raw).map_err(|_| "it is not one pair")?;
        let (alone, out) = self.apart(enter.clone(), leave.clone());
        let was_in = ago(
            call(
                "value_when",
                [
                    any([alone.clone(), out.clone()]),
                    choose(alone.clone(), num(1.0), num(0.0)),
                ],
            ),
            num(1.0),
        );
        let was_in = equal(call("or_else", [was_in, num(0.0)]), num(1.0));
        let clean = [all([alone, not(was_in.clone())]), all([out, was_in])];
        self.cleaned.push((clean.clone(), [enter, leave]));
        Ok(Val::Tuple(clean.map(Val::Line).into()))
    }

    /// OpenAlgo's `exrem`: a signal counts only when the other one has come
    /// since it last did.
    pub fn first_only(&mut self, a: Expr, b: Expr) -> Expr {
        if !never_both(&self.written_out(&a), &self.written_out(&b)) {
            self.changed("when both signals come on one candle, OpenAlgo takes them by turns and FlintTrade counts neither as the one before");
        }
        let before = |of: &Expr| ago(call("candles_since", [of.clone()]), num(1.0));
        let never = add(name("candle_number"), num(1.0));
        let other = call("or_else", [before(&b), never]);
        let value = all([a.clone(), not(below(before(&a), other))]);
        let turned = self.first_only.iter().find(|(_, x, y)| *x == b && *y == a);
        if let Some((first, ..)) = turned {
            self.cleaned
                .push(([first.clone(), value.clone()], [b.clone(), a.clone()]));
            self.cleaned
                .push(([value.clone(), first.clone()], [a.clone(), b.clone()]));
        }
        self.first_only.push((value.clone(), a, b));
        value
    }

    /// The first of several values to try, which is a job for the optimiser.
    fn first_of_each(&mut self, args: &mut [Val<'a>], named: &mut Named<'a>) {
        named.retain(|(own, _)| {
            !matches!(
                own.as_str(),
                "short_name" | "short_names" | "param_product" | "per_column" | "run_unique"
            )
        });
        let all = args.iter_mut().chain(named.iter_mut().map(|(_, val)| val));
        let mut is_changed = false;
        for val in all {
            if let Val::Tuple(parts) = val
                && let Some(first) = parts.first().cloned()
                && !super::eval::is_line(&first)
            {
                is_changed |= parts.len() > 1;
                *val = first;
            }
        }
        if is_changed {
            self.changed("it tries several values; here it has the first, and you can try the others with FlintTrade's own optimiser");
        }
    }

    fn vectorbt_run(
        &mut self,
        own: &str,
        mut args: Vec<Val<'a>>,
        mut named: Named<'a>,
    ) -> Read<Val<'a>> {
        let indicator = indicators::find(indicators::VECTORBT, own)
            .ok_or_else(|| format!("vectorbt's {own} can't be worked out here yet"))?;
        self.first_of_each(&mut args, &mut named);
        if take(&mut named, "adjust").is_some_and(|val| val != Val::Expr(Expr::Truth(false))) {
            self.changed("pandas weighs its first values differently here");
        }
        let given = |own: &str, index: usize| {
            let known = named.iter().find(|(name, _)| name == own);
            known.map(|(_, val)| val).or(args.get(index)).cloned()
        };
        let mut prices = Vec::new();
        for (index, own) in ["source", "high", "low", "close"].into_iter().enumerate() {
            let is_one = indicator.inputs.starts_with("source");
            if is_one != (own == "source") {
                continue;
            }
            let word = if is_one { "close" } else { own };
            let index = if is_one { 0 } else { index - 1 };
            if let Some(val) = given(word, index) {
                prices.push((word.to_owned(), self.number(&val)?));
            }
        }
        // A moving average has no value before its window is full.
        let mut fades = Vec::new();
        for (index, (input, default)) in indicator.inputs().enumerate() {
            if input.ends_with("ewm") {
                let is_on = match given(input, index) {
                    Some(val) => val == Val::Expr(Expr::Truth(true)),
                    None => default == Some("True"),
                };
                if is_on {
                    fades.push(input);
                }
            }
        }
        if !fades.is_empty() {
            let mut first = num(0.0);
            for (index, (input, default)) in indicator.inputs().enumerate() {
                let is_counted = match input {
                    "window" => fades.contains(&"ewm"),
                    "slow_window" => fades.contains(&"macd_ewm"),
                    "signal_window" => fades.contains(&"signal_ewm"),
                    "d_window" => fades.contains(&"d_ewm"),
                    _ => false,
                };
                if is_counted {
                    let window = match (given(input, index), default) {
                        (Some(val), _) => self.number(&val)?,
                        (None, Some(own)) => num(own.parse().unwrap_or(1.0)),
                        _ => continue,
                    };
                    first = if first == num(0.0) {
                        window
                    } else {
                        add(first, sub(window, num(1.0)))
                    };
                }
            }
            // Its RSI needs one candle more, for the first change.
            if own != "RSI" {
                first = sub(first, num(1.0));
            }
            if !self.starts_at.contains(&first) {
                self.starts_at.push(first);
            }
        }
        if indicator.inputs.starts_with("source")
            && let Some(source) = take(&mut named, "close")
        {
            named.push(("source".to_owned(), source));
        }
        let answer = self.indicator(indicator, args, named)?;
        let Val::Lines(mut lines) = self.with_lines(indicator.lines, answer)? else {
            return Err(format!("vectorbt's {own} has no line"));
        };
        lines.extend(prices);
        Ok(Val::Lines(lines))
    }

    /// An indicator's lines by their names.
    pub fn with_lines(&self, names: &str, answer: Val<'a>) -> Read<Val<'a>> {
        let parts = match answer {
            Val::Tuple(parts) => parts,
            Val::Lines(_) => return Ok(answer),
            answer => vec![answer],
        };
        names
            .split(' ')
            .zip(parts)
            .map(|(line, part)| Ok((line.to_owned(), self.number(&part)?)))
            .collect::<Read<_>>()
            .map(Val::Lines)
    }

    /// `rsi.rsi_crossed_above(30)`, or the same asked of a column.
    pub fn line_question(
        &mut self,
        of: &Val<'a>,
        own: &str,
        args: &[Val<'a>],
        named: &Named<'a>,
    ) -> Option<Read<Val<'a>>> {
        let (line, op) = if matches!(own, "crossed_above" | "crossed_below") {
            ("", own)
        } else {
            ["_crossed_above", "_crossed_below", "_above", "_below"]
                .into_iter()
                .find_map(|op| own.strip_suffix(op).map(|line| (line, &op[1..])))?
        };
        let left = match of {
            Val::Lines(lines) if !line.is_empty() => {
                let known = lines.iter().find(|(name, _)| name == line)?;
                known.1.clone()
            }
            Val::Line(expr) if line.is_empty() => expr.clone(),
            _ => return None,
        };
        let is_crossed = op.starts_with("crossed")
            || named
                .iter()
                .any(|(own, val)| own == "crossover" && *val == Val::Expr(Expr::Truth(true)));
        if let Some((own, _)) = named
            .iter()
            .find(|(own, _)| !matches!(own.as_str(), "crossover" | "level_name" | "other"))
        {
            return Some(Err(format!("its option {own} isn't read yet")));
        }
        let other = named
            .iter()
            .find(|(own, _)| own == "other")
            .map(|(_, val)| val)
            .or(args.first());
        let right = match other {
            Some(Val::Tuple(parts)) => match parts.first() {
                Some(first) => {
                    let first = first.clone();
                    self.changed("it tries several levels; here it has the first, and you can try the others with FlintTrade's own optimiser");
                    self.number(&first)
                }
                None => Err("it has nothing to compare with".to_owned()),
            },
            Some(val) => self.number(val),
            None => Err("it has nothing to compare with".to_owned()),
        };
        Some(right.map(|right| {
            Val::Line(match (is_crossed, op.ends_with("above")) {
                (true, true) => call("crosses_above", [left, right]),
                (true, false) => call("crosses_below", [left, right]),
                (false, true) => above(left, right),
                (false, false) => below(left, right),
            })
        }))
    }

    /// Whether a value is the price's change from the candle before.
    fn is_return(&self, expr: &Expr) -> bool {
        let whole = self.written_out(expr);
        let whole = match &whole {
            Expr::Call { name, inputs } if name == "or_else" => inputs[0].clone(),
            _ => whole,
        };
        let price = || name("close");
        let last = || ago(price(), num(1.0));
        let change = sub(price(), last());
        let log = |of: Expr| call("log", [of]);
        [
            sub(div(price(), last()), num(1.0)),
            log(div(price(), last())),
            sub(log(price()), ago(log(price()), num(1.0))),
            sub(log(price()), log(last())),
            div(change.clone(), last()),
            change,
        ]
        .contains(&whole)
    }

    /// What a product of returns holds of each: 1 for the return itself.
    fn share(&self, expr: &Expr) -> Option<Expr> {
        if self.is_return(expr) {
            return Some(num(1.0));
        }
        match expr {
            Expr::Name(own) => {
                let mut known = self.file.calculations.iter();
                let known = known.find(|known| known.name == *own)?;
                self.share(&known.value)
            }
            Expr::Minus(of) => Some(minus(self.share(of)?)),
            Expr::Math {
                op: MathOp::Multiply,
                left,
                right,
            } => match (self.share(left), self.share(right)) {
                (Some(share), None) => Some(if share == num(1.0) {
                    (**right).clone()
                } else {
                    mul(share, (**right).clone())
                }),
                (None, Some(share)) => Some(if share == num(1.0) {
                    (**left).clone()
                } else {
                    mul((**left).clone(), share)
                }),
                _ => None,
            },
            // `1 + return`
            Expr::Math {
                op: MathOp::Add,
                left,
                right,
            } => match (plain(left), plain(right)) {
                (Some(1.0), _) => self.share(right),
                (_, Some(1.0)) => self.share(left),
                _ => None,
            },
            Expr::Call { name, inputs } if name == "or_else" => self.share(inputs.first()?),
            Expr::Choose {
                when,
                then,
                otherwise,
            } => {
                let part = |of: &Expr| match of {
                    Expr::Missing => Some(num(0.0)),
                    of if plain(of) == Some(0.0) => Some(num(0.0)),
                    of => self.share(of),
                };
                let (a, b) = (part(then)?, part(otherwise)?);
                Some(pick(when, a, b))
            }
            _ => None,
        }
    }

    /// Notes what a script holds when it works out what that earned.
    pub fn earned(&mut self, val: &Val<'a>, at: TextRange) -> bool {
        if self.library != Library::Pandas || self.phase != Phase::Module {
            return false;
        }
        let (Val::Line(expr) | Val::Later(expr, _)) = val else {
            return false;
        };
        let Some(share) = self.share(expr) else {
            return false;
        };
        // The return alone is what holding all the time earns.
        if now(&share, &self.settings).is_some() {
            return false;
        }
        self.plans.push(Plan::Held(share, at));
        true
    }

    pub fn earned_val() -> Val<'a> {
        Val::Unknown(EARNED.to_owned())
    }

    /// The value one candle later, when that is known by now.
    fn one_later(&self, expr: &Expr) -> Option<Expr> {
        rewrite(expr, &mut |part| match part {
            Expr::Past { of, back } => match plain(back) {
                Some(back) if back >= 1.0 => Ok(Some(ago((**of).clone(), num(back - 1.0)))),
                _ => Err(String::new()),
            },
            Expr::Name(own) if self.settings.contains_key(own) => Ok(None),
            Expr::Name(own) => {
                let mut known = self.file.calculations.iter();
                let known = known.find(|known| known.name == *own).ok_or("")?;
                self.one_later(&known.value)
                    .map(Some)
                    .ok_or_else(String::new)
            }
            Expr::Call { name, .. } if indicators::WHOLE.contains(&name.as_str()) => {
                Err(String::new())
            }
            _ => Ok(None),
        })
        .ok()
    }

    /// Writes the rules of whatever the script does with its columns.
    pub fn column_rules(&mut self) -> Result<(), String> {
        let plans = std::mem::take(&mut self.plans);
        let Some(plan) = plans.last().cloned() else {
            return Err(match self.library {
                Library::Vectorbt => "There is no strategy in this script that can be read: nothing calls vectorbt's Portfolio.from_signals.",
                _ => "There is no strategy in this script that can be read. FlintTrade reads a Backtrader or backtesting.py strategy, vectorbt's Portfolio.from_signals, a pandas script that multiplies the position it holds by the price's returns, and a loop over the candles that keeps what it holds in a variable called position.",
            }.to_owned());
        };
        if plans.iter().any(|other| other.at() != plan.at()) {
            self.notes.push(format!(
                "The script tests more than one strategy, and this is the last, on line {}.",
                self.line_at(plan.at().start())
            ));
        }
        self.phase = Phase::Rules;
        self.out.clear();
        self.state.cases = self
            .reach
            .iter()
            .map(|pos| Case {
                start: pos.clone(),
                after: Some(pos.clone()),
            })
            .collect();
        let at = plan.at();
        match plan {
            Plan::Signals(args, named, _) => {
                self.start_money = None;
                self.aside(at, |reader| reader.read_signals(&args, named));
            }
            Plan::Held(share, _) => {
                self.start_money = None;
                self.aside(at, |reader| reader.hold(&share));
            }
            Plan::Loop(turn, _) => {
                self.start_money = None;
                self.aside(at, |reader| reader.read_loop(&turn));
            }
            Plan::Unread(reason, _) => self.refuse(at, &reason),
        }
        self.file.rules = std::mem::take(&mut self.out);
        // An average that fades has a value here before vectorbt gives one.
        let first = self
            .starts_at
            .iter()
            .max_by_key(|first| now(first, &self.settings).unwrap_or(0.0) as i64)
            .cloned();
        if let Some(first) = first
            && !self.file.rules.is_empty()
        {
            let when = compare(CompareOp::AtLeast, name("candle_number"), first);
            let rules = std::mem::take(&mut self.file.rules);
            self.file.rules = vec![self.guarded(when, rules)];
        }
        Ok(())
    }

    /// Holds one unit of the share a pandas script has of each return.
    fn hold(&mut self, share: &Expr) -> Read<()> {
        let share = match self.one_later(share) {
            Some(known) => known,
            None => {
                self.changed("it uses the return of the candle that gives the signal, which has passed by then; here it trades after that candle, so its results are less good");
                share.clone()
            }
        };
        let mut sizes = self
            .outcomes(&share)
            .ok_or("how much it holds can't be told")?;
        sizes.retain(|size| *size != 0.0);
        let first = sizes.first().ok_or("it never holds anything")?.abs();
        if sizes.iter().any(|size| (size.abs() - first).abs() > 1e-9) {
            return Err(
                "it holds more at some times than at others, which isn't read yet".to_owned(),
            );
        }
        self.file.test.fill = FillTime::SameClose;
        let units = self.units_setting();
        self.notes.push("The script sends no orders and has no size: it works out what holding a position would have earned. Here it holds as many units as the setting called units, bought or sold at the close.".to_owned());
        let share = self.calculation("holds", share);
        let mut wants = Vec::new();
        if sizes.iter().any(|size| *size > 0.0) {
            wants.push((Side::Buy, above(share.clone(), num(0.0))));
        }
        if sizes.iter().any(|size| *size < 0.0) {
            wants.push((Side::Sell, below(share, num(0.0))));
        }
        self.hold_side(&wants, &units, wants.len() == 2)
    }

    /// A setting for how many units to hold, where the script has no size.
    pub fn units_setting(&mut self) -> String {
        let units = self.fresh("units");
        self.kinds.insert(units.clone(), Kind::Number);
        self.settings.insert(units.clone(), 1.0);
        self.file.settings.push(Setting {
            name: units.clone(),
            label: None,
            comment: Some("How many units to hold.".to_owned()),
            kind: SettingKind::Whole {
                value: 1,
                min: None,
                max: None,
                step: None,
            },
        });
        units
    }

    /// Holds the first side whose question is yes, or nothing.
    pub fn hold_side(&mut self, wants: &[(Side, Expr)], units: &str, has_both: bool) -> Read<()> {
        let Some(((side, wants), rest)) = wants.split_first() else {
            let mut failed = Ok(());
            self.fork(
                not(is_flat()),
                None,
                &mut |reader| failed = reader.close_all(),
                &mut |_| {},
            );
            return failed;
        };
        let has_not = match side {
            Side::Buy => CompareOp::AtMost,
            Side::Sell => CompareOp::AtLeast,
        };
        let has_not = if has_both {
            compare(has_not, name("position"), num(0.0))
        } else {
            is_flat()
        };
        let (mut sent, mut others) = (Ok(()), Ok(()));
        self.fork(
            wants.clone(),
            None,
            &mut |reader| {
                reader.fork(
                    has_not.clone(),
                    None,
                    &mut |reader| {
                        sent = reader.send(&market(*side, Amount::Units(name(units))));
                    },
                    &mut |_| {},
                );
            },
            &mut |reader| others = reader.hold_side(rest, units, has_both),
        );
        sent.and(others)
    }

    /// `Portfolio.from_signals`
    fn read_signals(&mut self, args: &[Val<'a>], mut named: Named<'a>) -> Read<()> {
        const FIRST: [&str; 5] = ["close", "entries", "exits", "short_entries", "short_exits"];
        if args.len() > FIRST.len() {
            return Err("it is asked for in a way that isn't read yet".to_owned());
        }
        let mut given = FIRST.into_iter().enumerate().map(|(index, own)| {
            take(&mut named, own)
                .or_else(|| args.get(index).cloned())
                .filter(|val| *val != Val::None)
        });
        let close = given.next().flatten().ok_or("it has no prices")?;
        let signals: Vec<Option<Val<'a>>> = given.collect();
        if self.written_out(&self.number(&close)?) != name("close") {
            return Err("it trades at something other than the candle's close".to_owned());
        }
        let is_by_side = signals[2..].iter().any(Option::is_some);
        let mut truths = Vec::new();
        for val in &signals {
            truths.push(match val {
                Some(val) => self.truth(val)?,
                None => Expr::Truth(false),
            });
        }
        let mut truths = truths.into_iter();
        let mut next = || truths.next().unwrap_or(Expr::Truth(false));
        let [mut enter, mut leave, short, cover] = [next(), next(), next(), next()];
        let nothing = || Expr::Truth(false);
        let direction = word(take(&mut named, "direction"))?;
        let mut stops = self.stops(&mut named)?;
        // Taking turns changes nothing when only signals open and close trades.
        let is_one_way = !is_by_side && direction.as_deref() != Some("both");
        if is_one_way && stops.stop.is_none() && stops.target.is_none() {
            let own = [self.written_out(&enter), self.written_out(&leave)];
            let same = self
                .cleaned
                .iter()
                .find(|(clean, _)| clean.each_ref().map(|part| self.written_out(part)) == own);
            if let Some((_, raw)) = same {
                [enter, leave] = raw.clone();
            }
        }
        let mut signals = match direction.as_deref() {
            _ if is_by_side => Signals {
                enter: [enter, short],
                leave: [leave, cover],
            },
            None | Some("longonly") => Signals {
                enter: [enter, nothing()],
                leave: [leave, nothing()],
            },
            Some("shortonly") => Signals {
                enter: [nothing(), enter],
                leave: [nothing(), leave],
            },
            Some("both") => Signals {
                enter: [enter, leave],
                leave: [nothing(), nothing()],
            },
            _ => return Err("its direction can't be read".to_owned()),
        };
        self.fill_time(&mut named, &mut signals, &mut stops)?;
        let amount = self.vectorbt_size(&mut named)?;
        self.other_options(named)?;

        let [long, short] = signals.enter;
        let [leave, cover] = signals.leave;
        let ((long, leave), (short, cover)) = (self.apart(long, leave), self.apart(short, cover));
        let (long, short) = self.apart(long, short);
        let signals = Signals {
            enter: [long, short],
            leave: [leave, cover],
        };
        if signals.enter.iter().all(|own| *own == Expr::Truth(false)) {
            return Err("it never enters".to_owned());
        }
        // A stop ends what vectorbt does on a candle.
        let is_watched = (stops.stop.is_some() || stops.target.is_some()) && !stops.on_close;
        let in_trade =
            (is_watched && self.file.test.fill == FillTime::SameClose).then(|| self.in_trade());
        let rules = Rules {
            signals,
            amount,
            stops,
            in_trade,
        };
        self.fork(
            is_flat(),
            Some("vectorbt's own rules for signals.".to_owned()),
            &mut |reader| reader.flat(&rules),
            &mut |reader| {
                reader.fork(
                    above(name("position"), num(0.0)),
                    None,
                    &mut |reader| reader.held(&rules, 0),
                    &mut |reader| reader.held(&rules, 1),
                );
            },
        );
        self.problem.take().map_or(Ok(()), Err)
    }

    /// Two signals of which vectorbt follows neither when both are there.
    fn apart(&self, a: Expr, b: Expr) -> (Expr, Expr) {
        if never_both(&self.written_out(&a), &self.written_out(&b)) {
            return (a, b);
        }
        (all([a.clone(), not(b.clone())]), all([b, not(a)]))
    }

    fn tried(&mut self, done: Read<()>) {
        if let Err(reason) = done {
            self.problem.get_or_insert(reason);
        }
    }

    fn flat(&mut self, rules: &Rules) {
        match &rules.in_trade {
            Some(own) => self.fork(
                name(own),
                Some("A stop or target closed it on this candle.".to_owned()),
                &mut |reader| reader.set(own, Expr::Truth(false)),
                &mut |reader| reader.enter_either(rules),
            ),
            None => self.enter_either(rules),
        }
    }

    fn enter_either(&mut self, rules: &Rules) {
        self.fork(
            rules.signals.enter[0].clone(),
            None,
            &mut |reader| reader.enter(rules, 0),
            &mut |reader| {
                reader.fork(
                    rules.signals.enter[1].clone(),
                    None,
                    &mut |reader| reader.enter(rules, 1),
                    &mut |_| {},
                );
            },
        );
    }

    /// The price so far from the close as a stop (`-1`) or target (`1`) is.
    fn away(from: &str, part: &Expr, side: usize, way: f64) -> Expr {
        let way = if side == 0 { way } else { -way };
        let share = match plain(part) {
            Some(part) => num(((1.0 + way * part) * 1e12).round() / 1e12),
            None if way > 0.0 => add(num(1.0), part.clone()),
            None => sub(num(1.0), part.clone()),
        };
        mul(name(from), share)
    }

    fn enter(&mut self, rules: &Rules, side: usize) {
        let stops = &rules.stops;
        let mut ask = market([Side::Buy, Side::Sell][side], rules.amount.clone());
        let level = |part: &Option<Expr>, way: f64| {
            part.as_ref().map(|part| {
                if stops.trails {
                    Level::Price(Self::away("close", part, side, way))
                } else {
                    Level::Percent(percent(part))
                }
            })
        };
        if !stops.on_close {
            ask.protection.stop = level(&stops.stop, -1.0);
            ask.protection.target = level(&stops.target, 1.0);
            if stops.trails && stops.target.is_some() {
                // Moving the stop sends the target again.
                let _ = self.level("tp");
            }
        }
        let done = self.send(&ask);
        self.tried(done);
        if stops.on_close {
            for (own, part, way) in [("sl", &stops.stop, -1.0), ("tp", &stops.target, 1.0)] {
                if let Some(part) = part
                    && let Some(kept) = self.level(own)
                {
                    self.set(&kept, Self::away("close", part, side, way));
                }
            }
        }
        if let Some(own) = &rules.in_trade {
            self.set(own, Expr::Truth(true));
        }
    }

    fn held(&mut self, rules: &Rules, side: usize) {
        let stops = &rules.stops;
        let mut hit = Vec::new();
        if stops.on_close {
            for (own, part) in [("sl", &stops.stop), ("tp", &stops.target)] {
                if part.is_none() {
                    continue;
                }
                let Some(kept) = self.level(own) else {
                    continue;
                };
                let op = if (own == "sl") == (side == 0) {
                    CompareOp::AtMost
                } else {
                    CompareOp::AtLeast
                };
                hit.push(compare(op, name("close"), name(&kept)));
            }
        }
        self.fork(
            any(hit),
            None,
            &mut |reader| reader.leave(rules),
            &mut |reader| {
                reader.fork(
                    rules.signals.enter[1 - side].clone(),
                    None,
                    &mut |reader| reader.enter(rules, 1 - side),
                    &mut |reader| {
                        reader.fork(
                            rules.signals.leave[side].clone(),
                            None,
                            &mut |reader| reader.leave(rules),
                            &mut |reader| reader.follow_price(rules, side),
                        );
                    },
                );
            },
        );
    }

    fn leave(&mut self, rules: &Rules) {
        let done = self.close_all();
        self.tried(done);
        if let Some(own) = &rules.in_trade {
            self.set(own, Expr::Truth(false));
        }
    }

    /// Moves a trailing stop.
    fn follow_price(&mut self, rules: &Rules, side: usize) {
        let stops = &rules.stops;
        let (Some(part), true) = (&stops.stop, stops.trails) else {
            return;
        };
        let Some(kept) = self.level("sl") else {
            return;
        };
        let (word, best) = if side == 0 {
            ("max", "high")
        } else {
            ("min", "low")
        };
        let best = if stops.on_close { "close" } else { best };
        let new = call(word, [name(&kept), Self::away(best, part, side, -1.0)]);
        if stops.on_close {
            self.set(&kept, new);
        } else {
            let done = self.set_level("sl", &Val::Expr(new));
            self.tried(done);
        }
    }

    /// A name that remembers whether the rules have a trade open.
    fn in_trade(&mut self) -> String {
        if let Some(known) = self.remembered.get("in_trade") {
            return known.clone();
        }
        let own = self.fresh("in_trade");
        self.kinds.insert(own.clone(), Kind::Truth);
        self.file.remembered.push(Remembered {
            name: own.clone(),
            comment: None,
            start: Expr::Truth(false),
        });
        self.remembered.insert("in_trade".to_owned(), own.clone());
        own
    }

    fn stops(&mut self, named: &mut Named<'a>) -> Read<Stops> {
        let mut part = |own: &str| -> Read<Option<Expr>> {
            let Some(val) = take(named, own).filter(|val| *val != Val::None) else {
                return Ok(None);
            };
            let part = self.number(&val)?;
            Ok((part != Expr::Missing).then_some(part))
        };
        let (stop, target) = (part("sl_stop")?, part("tp_stop")?);
        let mut has = |own: &str| -> Read<bool> {
            let Some(val) = take(named, own).filter(|val| *val != Val::None) else {
                return Ok(false);
            };
            if self.written_out(&self.number(&val)?) == name(own) {
                Ok(true)
            } else {
                Err(format!("its {own} is not the candle's own"))
            }
        };
        let (open, high, low) = (has("open")?, has("high")?, has("low")?);
        let trails = match take(named, "sl_trail") {
            None | Some(Val::None | Val::Expr(Expr::Truth(false))) => false,
            Some(Val::Expr(Expr::Truth(true))) => true,
            _ => return Err("whether its stop trails changes".to_owned()),
        };
        let is_on = stop.is_some() || target.is_some();
        let on_close = is_on && !high && !low;
        if is_on && high != low {
            return Err("it gives only one of high and low".to_owned());
        }
        if on_close {
            self.changed_only("without high and low, vectorbt looks at its stops only at the close, and so do these rules");
        } else if is_on && !open {
            self.changed("without open, vectorbt leaves at the close when the candle closes past the stop or target; here it leaves at the stop or target");
        }
        if trails
            && stop
                .as_ref()
                .is_some_and(|stop| now(stop, &self.settings).is_none())
        {
            return Err("how far its trailing stop follows changes".to_owned());
        }
        Ok(Stops {
            trails: trails && stop.is_some(),
            stop,
            target,
            on_close,
        })
    }

    /// When it trades: at the close, or at the open with signals moved on by
    /// a candle.
    fn fill_time(
        &mut self,
        named: &mut Named<'a>,
        signals: &mut Signals,
        stops: &mut Stops,
    ) -> Read<()> {
        self.file.test.fill = FillTime::SameClose;
        let is_open = |reader: &Self, expr: &Expr| reader.written_out(expr) == name("open");
        match take(named, "price") {
            None | Some(Val::None | Val::Endless(_)) => {}
            Some(Val::Later(expr, 1)) if is_open(self, &ago(expr.clone(), num(0.0))) => {
                self.file.test.fill = FillTime::NextOpen;
            }
            Some(val) => {
                let price = self.number(&val)?;
                if is_open(self, &price) {
                    self.file.test.fill = FillTime::NextOpen;
                    let all = signals.enter.iter_mut().chain(&mut signals.leave);
                    let mut is_early = false;
                    for own in all {
                        match self.one_later(own) {
                            Some(known) => *own = known,
                            None => is_early = true,
                        }
                    }
                    if is_early {
                        self.changed("it trades at the open of the candle that gives the signal, which has passed by then; here it trades at the next open, so its results are less good");
                    }
                } else if self.written_out(&price) != name("close") {
                    return Err("it trades at a price other than the open or the close".to_owned());
                }
            }
        }
        if self.file.test.fill == FillTime::NextOpen
            && (stops.stop.is_some() || stops.target.is_some())
        {
            stops.on_close = false;
            self.changed("vectorbt measures its stop and target from the close of the entry's candle, and here they are measured from the entry");
        }
        Ok(())
    }

    fn vectorbt_size(&mut self, named: &mut Named<'a>) -> Read<Amount> {
        const WHOLE: &str = "vectorbt buys parts of a unit, and here the number of units is whole";
        let kind = word(take(named, "size_type"))?;
        let size = match take(named, "size") {
            None | Some(Val::None | Val::Endless(_)) => None,
            Some(val) => Some(self.number(&val)?),
        };
        let Some(size) = size else {
            self.changed("it buys with all the money of its test; here that is 100% of the account you give the strategy, in whole units");
            return Ok(Amount::Percent(num(100.0)));
        };
        Ok(match kind.as_deref() {
            None | Some("amount") => {
                if now(&size, &self.settings).is_some_and(|size| size.fract() != 0.0) {
                    self.changed(WHOLE);
                }
                Amount::Units(size)
            }
            Some("value") => {
                self.changed(WHOLE);
                Amount::Units(call("floor", [div(size, name("close"))]))
            }
            Some("percent") => {
                self.changed(WHOLE);
                Amount::Percent(percent(&size))
            }
            _ => return Err("it sizes orders by a target, which isn't read yet".to_owned()),
        })
    }

    fn other_options(&mut self, named: Named<'a>) -> Read<()> {
        for (own, val) in named {
            match own.as_str() {
                "init_cash" => self.start_money = self.money(Some(&val)),
                "fees" | "fixed_fees" | "slippage" => self.changed_only(OWN_CHARGES),
                known if NO_MATTER.contains(&known) => {}
                _ => {
                    // Named as it would be left out.
                    let usual = match own.as_str() {
                        "accumulate" => "false",
                        "upon_long_conflict" | "upon_short_conflict" | "upon_dir_conflict" => {
                            "ignore"
                        }
                        "upon_opposite_entry" => "reversereduce",
                        "stop_entry_price" | "upon_stop_exit" => "close",
                        "stop_exit_price" => "stoplimit",
                        "upon_stop_update" => "override",
                        _ => "",
                    };
                    let is_usual = match word(Some(val))? {
                        None => true,
                        Some(given) => {
                            given == usual
                                || own == "upon_opposite_entry" && given == "reverse"
                                || own == "accumulate" && given == "disabled"
                        }
                    };
                    if !is_usual {
                        return Err(format!("its option {own} isn't read yet"));
                    }
                }
            }
        }
        Ok(())
    }

    fn set(&mut self, own: &str, value: Expr) {
        // An entry has just emptied the level that gets its value here.
        self.out.retain(|step| {
            !matches!(&step.action, Action::Set { name, value: Expr::Missing } if name == own)
        });
        self.out.push(
            Action::Set {
                name: own.to_owned(),
                value,
            }
            .into(),
        );
    }
}
