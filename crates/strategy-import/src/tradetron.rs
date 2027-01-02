//! Reads Tradetron's strategies, as its strategy builder exports them
//! (`"_format": "tt-strategy/v2"`).
//!
//! Tradetron does not publish the form. It was read from two public exports,
//! from conditions people published and from Tradetron's own guide to its
//! keywords. Whatever isn't known by name is refused by name, and the strategy
//! can't start until the user has dealt with it.

mod condition;

use flinttrade_core::codes::Exchange;
use flinttrade_core::instrument::index::resolve_index;
use flinttrade_strategy::file::{
    Action, Calculation, CandleSize, Clock, Expiry, Expr, Holding, Larger, Protection, Remembered,
    Right, Side, Step, SymbolRef,
};
use serde_json::{Map, Value};

use self::condition::Node;
use crate::Import;
use crate::legs::{Leg, Read, Writer, nothing, word};
use crate::pine::value::{add, call, clock, compare, div, equal, mul, name, not, num, past, sub};

const FORMING: &str =
    "Tradetron reads this candle while it is still being formed; here it is the last finished one";
const AGAIN: &str = "While the question to enter stays yes, the strategy enters again after it has closed everything. Tradetron asks when you deploy a strategy how often it may.";

/// Whether this is such a file.
pub fn is_own(value: &Value) -> bool {
    let format = value.get("_format").and_then(Value::as_str);
    format.is_some_and(|own| own.starts_with("tt-strategy/"))
}

/// Converts a Tradetron strategy, as its builder exports it.
///
/// The answer always has a report, with a line for each question and each leg.
/// The strategy, when there is one, always passes
/// [`StrategyFile::check`](flinttrade_strategy::StrategyFile::check).
#[must_use]
pub fn convert(source: &str) -> Import {
    let value: Option<Value> = serde_json::from_str(source).ok();
    let own = value.as_ref().filter(|value| is_own(value));
    let Some(own) = own.and_then(Value::as_object) else {
        return nothing(
            "This is not a Tradetron strategy that can be read. Export it from Tradetron's strategy builder.",
            Vec::new(),
        );
    };
    let sets = own.get("sets").and_then(Value::as_array);
    let conditions = |set: &Value| {
        let own = set.get("conditions").and_then(Value::as_array);
        own.cloned().unwrap_or_default()
    };
    let sets: Vec<&Value> = sets.into_iter().flatten().collect();
    let has_exits = sets
        .iter()
        .flat_map(|set| conditions(set))
        .any(|own| own.get("type").and_then(Value::as_str) == Some("Exit"));
    // The questions come before the legs, and both speak of it.
    let on = sets
        .first()
        .map(|set| conditions(set))
        .into_iter()
        .flatten()
        .filter_map(|own| own.get("legs")?.as_array()?.first()?.as_object().cloned())
        .find_map(|leg| word(&leg, "underlyingSymbol").map(ToOwned::to_owned));
    let mut reader = Reader {
        writer: Writer::new(word(own, "name").unwrap_or("Tradetron strategy")),
        on,
        has_exits,
        at: 0,
    };
    reader.writer.unknown(
        "",
        own,
        &["name", "description", "tags", "sets", "universalExit"],
    );
    for (index, set) in sets.iter().enumerate() {
        if index > 0 {
            let at = reader.writer.line(&format!("set {}", index + 1));
            let step = reader.writer.refused(at, "it has more than one set, and only the first is read here; import the others on their own");
            reader.writer.enter.push(step);
            continue;
        }
        if let Some(set) = set.as_object() {
            reader
                .writer
                .unknown("set: ", set, &["list", "name", "conditions"]);
        }
        let all = conditions(set);
        let entries = all.iter().filter(|own| kind(own) == "Entry").count();
        for own in &all {
            reader.condition(own, entries > 1);
        }
    }
    reader.universal(own.get("universalExit"));
    reader.writer.notes.push(AGAIN.to_owned());
    reader.writer.notes.push("Tradetron looks at its questions all the time. Here they are asked when each minute has ended, and a test fills the orders at the next minute's first price.".to_owned());
    if let Some(on) = &reader.on {
        let note =
            format!("It trades options on {on}: pick that instrument when you test or start it.");
        reader.writer.notes.insert(0, note);
    }
    reader.writer.finish()
}

fn kind(condition: &Value) -> &str {
    condition
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// What a part of a question is.
#[derive(Debug, Clone)]
enum Val {
    /// The time now.
    Time,
    Value(Expr),
    Truth(Expr),
    /// The instrument and the candles to read.
    Feed(Option<Larger>),
    /// A value of each candle.
    Series(Expr, Option<Larger>),
    Instrument(Option<SymbolRef>),
    Text(String),
}

struct Reader {
    writer: Writer,
    /// What the options are on.
    on: Option<String>,
    /// Whether a set closes itself, so that the profit counts closed trades.
    has_exits: bool,
    /// The line being read.
    at: usize,
}

impl Reader {
    fn condition(&mut self, own: &Value, has_rivals: bool) {
        let Some(object) = own.as_object() else {
            return;
        };
        let what = kind(own);
        let text = word(object, "conditionValue").unwrap_or_default();
        let at = self.writer.line(&format!(
            "{what}: {}",
            word(object, "conditionDisplay").unwrap_or(text)
        ));
        self.at = at;
        let legs = own.get("legs").and_then(Value::as_array);
        let legs: Vec<&Map<String, Value>> = legs
            .into_iter()
            .flatten()
            .filter_map(Value::as_object)
            .collect();
        match what {
            "Entry" => {
                let when = self.question(text);
                let mut steps: Vec<Step> = Vec::new();
                for leg in &legs {
                    steps.push(self.leg(leg));
                }
                match when {
                    Ok(when) if !has_rivals => self.writer.enter.push(when_(when, steps)),
                    Ok(when) => {
                        // Each asks again once the one before has entered.
                        let when = Expr::All(vec![equal(name("position"), num(0.0)), when]);
                        self.writer.enter.push(when_(when, steps));
                        self.writer
                            .changed(at, "only one of its entries is open at a time here");
                    }
                    Err(reason) => {
                        let step = self.writer.refused(at, &reason);
                        self.writer.enter.push(step);
                        self.writer.enter.extend(steps);
                    }
                }
            }
            "Exit" if legs.is_empty() => {
                let step = match self.question(text) {
                    Ok(when) => when_(when, vec![close()]),
                    Err(reason) => self.writer.refused(at, &reason),
                };
                self.writer.hold.push(step);
            }
            _ => {
                let step = self.writer.refused(
                    at,
                    "it changes an open position, which isn't read yet; here write it with close_position and a new entry",
                );
                self.writer.hold.push(step);
                for leg in legs {
                    let line = self.writer.line(&told(leg));
                    self.writer
                        .refused(line, "it belongs to a question that isn't read yet");
                }
            }
        }
        self.writer.unknown(
            &format!("{what}: "),
            object,
            &[
                "type",
                "conditionValue",
                "conditionDisplay",
                "visible",
                "legs",
            ],
        );
    }

    /// The question that closes everything.
    fn universal(&mut self, own: Option<&Value>) {
        let own = own.and_then(Value::as_object);
        let text = own.and_then(|own| word(own, "conditionValue"));
        let (Some(own), Some(text)) = (own, text) else {
            return;
        };
        let at = self.writer.line(&format!(
            "Universal exit: {}",
            word(own, "conditionDisplay").unwrap_or(text)
        ));
        self.at = at;
        let step = match self.question(text) {
            Ok(when) => {
                let mut steps = vec![close()];
                if self.has_exits {
                    steps.push(set("starts_again", Expr::Truth(true)));
                }
                when_(when, steps)
            }
            Err(reason) => self.writer.refused(at, &reason),
        };
        self.writer.hold.insert(0, step);
        self.writer.unknown(
            "Universal exit: ",
            own,
            &["conditionValue", "conditionDisplay", "visible"],
        );
        if self
            .writer
            .file
            .remembered
            .iter()
            .any(|own| own.name == "profit_before")
        {
            self.writer.file.remembered.push(Remembered {
                name: "starts_again".to_owned(),
                comment: None,
                start: Expr::Truth(false),
            });
            let fresh = Expr::All(vec![
                name("starts_again"),
                equal(name("position"), num(0.0)),
            ]);
            self.writer.file.rules.push(when_(
                fresh,
                vec![
                    set("profit_before", name("closed_profit")),
                    set("starts_again", Expr::Truth(false)),
                ],
            ));
        } else if self.has_exits {
            // Nothing asks for the profit, so nothing has to be kept.
            if let Some(Step {
                action: Action::If { then, .. },
                ..
            }) = self.writer.hold.first_mut()
            {
                then.truncate(1);
            }
        }
    }

    fn leg(&mut self, own: &Map<String, Value>) -> Step {
        let at = self.writer.line(&told(own));
        let before = std::mem::replace(&mut self.at, at);
        let step = match self.read_leg(own) {
            Ok(leg) => self.writer.leg(leg),
            Err(reason) => self.writer.refused(at, &reason),
        };
        self.at = before;
        self.writer.unknown(
            "leg: ",
            own,
            &[
                "optionType",
                "expiryType",
                "expiry",
                "strikeType",
                "strike",
                "strikeDisplay",
                "qty",
                "qtyType",
                "qtyDisplay",
                "buySell",
                "productType",
                "underlyingSymbol",
            ],
        );
        step
    }

    fn read_leg(&mut self, own: &Map<String, Value>) -> Read<Leg> {
        let text = |key: &str| word(own, key).ok_or_else(|| format!("it has no {key}"));
        let right = match text("optionType")? {
            "CE" => Right::Call,
            "PE" => Right::Put,
            other => {
                return Err(format!(
                    "it trades {other}, and only options are read from a Tradetron file"
                ));
            }
        };
        let side = match text("buySell")? {
            "B" => Side::Buy,
            "S" => Side::Sell,
            other => return Err(format!("whether {other} buys or sells isn't known")),
        };
        let on = text("underlyingSymbol")?.to_owned();
        match &self.on {
            Some(known) if *known != on => {
                return Err(format!(
                    "it is on {on} and an earlier leg on {known}; a strategy here trades options on one instrument"
                ));
            }
            _ => self.on = Some(on.clone()),
        }
        let Node::Call(how, inputs) = condition::read(text("strike")?)? else {
            return Err("it names one strike; here a strike is counted from the price".to_owned());
        };
        let (of, steps) = place(&inputs)?;
        match how.as_str() {
            "tt_ATM_SPOT" => {}
            "tt_ATM" => self.writer.changed(self.at, "Tradetron counts this strike from the future's price, and here it is counted from the index's or share's own"),
            _ => return Err(format!("its strike comes from {how}; here a strike is counted from the price")),
        }
        if of != on {
            return Err(format!("its strike is counted from the price of {of}"));
        }
        // Tradetron counts upwards, for a put too.
        let strikes = if right == Right::Call { steps } else { -steps };
        if !(-50..=50).contains(&strikes) {
            return Err("its strike is too far from the price".to_owned());
        }
        let Node::Call(how, inputs) = condition::read(text("expiry")?)? else {
            return Err("it names one expiry day; here it is this week's or next week's, or this month's or next month's".to_owned());
        };
        let (of, later) = place(&inputs)?;
        let expiry = match (how.as_str(), later) {
            _ if of != on => None,
            ("tt_curr_weekexpiry", 0) => Some(Expiry::Week),
            ("tt_curr_weekexpiry", 1) => Some(Expiry::NextWeek),
            ("tt_curr_monthexpiry", 0) => Some(Expiry::Month),
            ("tt_curr_monthexpiry", 1) => Some(Expiry::NextMonth),
            _ => None,
        };
        let expiry = expiry
            .ok_or_else(|| format!("its expiry is {}", text("expiry").unwrap_or_default()))?;
        let lots = match condition::read(text("qty")?)? {
            Node::Call(how, inputs) if how == "tt_lots" => match inputs.first() {
                Some(Node::Number(lots)) => Some(*lots),
                Some(Node::Text(lots)) => lots.trim().parse().ok(),
                _ => None,
            },
            _ => None,
        };
        let lots = lots
            .filter(|lots| *lots >= 1.0 && lots.fract() == 0.0)
            .ok_or("its quantity is not a number of lots")?;
        match text("productType")? {
            "NRML" => {}
            "MIS" => {
                self.writer.file.prices.holding = Holding::Intraday;
                self.writer.file.exits.square_off = Clock::from_minutes(15 * 60 + 15);
                self.writer.changed(self.at, "it is an intraday order, so everything is closed at 15:15; your broker may close at another time");
            }
            other => return Err(format!("its product is {other}")),
        }
        Ok(Leg {
            right,
            strikes,
            expiry,
            side,
            lots,
            protection: Protection::default(),
        })
    }

    fn question(&mut self, text: &str) -> Read<Expr> {
        if text.is_empty() {
            return Err("it asks nothing that can be read".to_owned());
        }
        let node = condition::read(text)?;
        match self.value(&node)? {
            Val::Truth(expr) => Ok(expr),
            _ => Err("it is a value and not a question".to_owned()),
        }
    }

    fn truth(&mut self, node: &Node) -> Read<Expr> {
        match self.value(node)? {
            Val::Truth(expr) => Ok(expr),
            _ => Err("a part of it is a value and not a question".to_owned()),
        }
    }

    fn number(&mut self, node: &Node) -> Read<Expr> {
        match self.value(node)? {
            Val::Value(expr) => Ok(expr),
            Val::Text(text) => text
                .trim()
                .parse()
                .map(num)
                .map_err(|_| format!("{text:?} is no number")),
            Val::Time => Err("it works with the time in a way that isn't read yet".to_owned()),
            Val::Series(..) | Val::Feed(_) => {
                Err("it does not say which candle it means".to_owned())
            }
            _ => Err("a part of it is no number".to_owned()),
        }
    }

    fn value(&mut self, node: &Node) -> Read<Val> {
        Ok(match node {
            Node::Number(number) => Val::Value(num(*number)),
            Node::Text(text) => Val::Text(text.clone()),
            Node::All(parts) => Val::Truth(Expr::All(self.truths(parts)?)),
            Node::Any(parts) => Val::Truth(Expr::Any(self.truths(parts)?)),
            Node::Not(inner) => Val::Truth(not(self.truth(inner)?)),
            Node::Math(op, a, b) => {
                let (a, b) = (self.number(a)?, self.number(b)?);
                Val::Value(worked_out(*op, a, b))
            }
            Node::Compare(op, a, b) => {
                let (left, right) = (self.value(a)?, self.value(b)?);
                let sides = match (&left, &right) {
                    (Val::Time, Val::Value(Expr::Number(time))) => {
                        Some((name("close_time"), time_of_day(*time)?))
                    }
                    (Val::Value(Expr::Number(time)), Val::Time) => {
                        Some((time_of_day(*time)?, name("close_time")))
                    }
                    _ => None,
                };
                let (left, right) = match sides {
                    Some(sides) => sides,
                    None => (self.number(a)?, self.number(b)?),
                };
                Val::Truth(compare(*op, left, right))
            }
            Node::Call(own, inputs) => return self.keyword(own, inputs),
        })
    }

    fn truths(&mut self, parts: &[Node]) -> Read<Vec<Expr>> {
        parts.iter().map(|part| self.truth(part)).collect()
    }

    /// One of Tradetron's keywords.
    fn keyword(&mut self, own: &str, inputs: &[Node]) -> Read<Val> {
        let bare = own.strip_prefix("tt_").unwrap_or(own);
        let bad = || format!("Tradetron's {bare} is asked for in a way that isn't read yet");
        Ok(match (bare, inputs) {
            ("Time", _) => Val::Time,
            ("Number", [of]) => Val::Value(self.number(of)?),
            // FlintTrade starts a strategy once, in the size it says.
            ("Multiplier", _) => Val::Value(num(1.0)),
            ("PNL", _) => Val::Value(self.profit()),
            ("math", [a, b, Node::Text(op)]) => {
                let op = op.trim().chars().next().filter(|op| "+-*/".contains(*op));
                let op = op.ok_or_else(bad)?;
                let (a, b) = (self.number(a)?, self.number(b)?);
                Val::Value(worked_out(op, a, b))
            }
            ("get_instrument", [Node::Text(text)]) => Val::Instrument(self.instrument(text)?),
            ("get_data", [of, Node::Text(size), ..]) => {
                let Val::Instrument(of) = self.value(of)? else {
                    return Err(bad());
                };
                let candle = candle(size)?;
                let is_own = of.is_none() && candle == CandleSize::Minutes(1);
                Val::Feed((!is_own).then_some(Larger {
                    candle,
                    of,
                    previous: false,
                }))
            }
            ("OPEN" | "HIGH" | "LOW" | "CLOSE", [of]) => {
                let Val::Feed(larger) = self.value(of)? else {
                    return Err(bad());
                };
                Val::Series(name(&bare.to_ascii_lowercase()), larger)
            }
            ("RSI" | "SMA" | "EMA", [of, period]) => {
                let (of, larger) = match self.value(of)? {
                    Val::Feed(larger) => (name("close"), larger),
                    Val::Series(of, larger) => (of, larger),
                    _ => return Err(bad()),
                };
                let Expr::Number(period) = self.number(period)? else {
                    return Err(bad());
                };
                let word = bare.to_ascii_lowercase();
                Val::Series(call(&word, [of, num(period)]), larger)
            }
            ("get_element", [of, place]) => {
                let Val::Series(of, larger) = self.value(of)? else {
                    return Err(bad());
                };
                let Expr::Number(place) = self.number(place)? else {
                    return Err(bad());
                };
                if place > 0.0 || place.fract() != 0.0 {
                    return Err("it reads a candle that has not come yet".to_owned());
                }
                if place == 0.0 {
                    self.writer.changed(self.at, FORMING);
                }
                // -1 is the last finished candle.
                let back = (-place - 1.0).max(0.0);
                let value = if back > 0.0 { past(of, num(back)) } else { of };
                Val::Value(match larger {
                    Some(larger) => self.calculation(larger, value),
                    None => value,
                })
            }
            _ => return Err(format!("Tradetron's {bare} isn't read here yet")),
        })
    }

    /// The profit since everything was last closed.
    fn profit(&mut self) -> Expr {
        let open = call("or_else", [name("open_profit"), num(0.0)]);
        if !self.has_exits {
            return open;
        }
        let before = "profit_before";
        let kept = &mut self.writer.file.remembered;
        if kept.iter().all(|own| own.name != before) {
            kept.push(Remembered {
                name: before.to_owned(),
                comment: Some("The profit before the last universal exit.".to_owned()),
                start: num(0.0),
            });
        }
        sub(add(name("closed_profit"), open), name(before))
    }

    /// `NFO,NIFTY BANK,,,,,`: an exchange and a name, and nothing else. The
    /// strategy's own instrument is `None`.
    fn instrument(&self, text: &str) -> Read<Option<SymbolRef>> {
        let mut parts = text.split(',').map(str::trim);
        let exchange = parts.next().unwrap_or_default();
        let symbol = parts.next().unwrap_or_default();
        if parts.any(|part| !part.is_empty()) {
            return Err(
                "it reads the prices of a future or an option; here only those of an index or a share"
                    .to_owned(),
            );
        }
        if self.on.as_deref() == Some(symbol) {
            return Ok(None);
        }
        let found = match resolve_index(symbol) {
            Some(index) => SymbolRef {
                exchange: index.exchange,
                symbol: index.code.to_owned(),
            },
            None if matches!(exchange, "NSE" | "NFO")
                && !symbol.is_empty()
                && !symbol.contains(' ') =>
            {
                SymbolRef {
                    exchange: Exchange::Nse,
                    symbol: symbol.to_owned(),
                }
            }
            None => {
                return Err(format!(
                    "it reads {symbol} on {exchange}, which isn't known here"
                ));
            }
        };
        let own = self.on.as_deref().and_then(resolve_index);
        let is_own = own.is_some_and(|own| own.code == found.symbol);
        Ok((!is_own).then_some(found))
    }

    /// A value of other candles, under a name.
    fn calculation(&mut self, larger: Larger, value: Expr) -> Expr {
        let all = &mut self.writer.file.calculations;
        let known = all
            .iter()
            .find(|own| own.larger.as_ref() == Some(&larger) && own.value == value);
        if let Some(known) = known {
            return name(&known.name);
        }
        let size = match larger.candle {
            CandleSize::Minutes(minutes) => format!("{minutes}m"),
            _ => "day".to_owned(),
        };
        let of = larger.of.as_ref().map(|of| {
            let is_part = |c: char| c.is_ascii_alphanumeric();
            format!(
                "{}_",
                of.symbol.to_ascii_lowercase().replace(|c| !is_part(c), "_")
            )
        });
        // `rsi` of `close` is the rsi.
        let mut what = "value".to_owned();
        crate::pine::value::each(&value, &mut |part| match part {
            Expr::Call { name, .. } => what.clone_from(name),
            Expr::Name(price) if what == "value" => what.clone_from(price),
            _ => {}
        });
        let wanted = format!("{}{what}_{size}", of.unwrap_or_default());
        let own = std::iter::once(wanted.clone())
            .chain((2..).map(|count| format!("{wanted}_{count}")))
            .find(|own| all.iter().all(|known| known.name != *own))
            .unwrap_or_default();
        all.push(Calculation {
            name: own.clone(),
            comment: None,
            larger: Some(larger),
            value,
        });
        name(&own)
    }
}

/// `'NIFTY 50', '4'`: a name, and a number that may be left out.
fn place(inputs: &[Node]) -> Read<(String, i32)> {
    let bad = || "how far it is from the price or the day can't be read".to_owned();
    let (Some(Node::Text(of)), rest) = (inputs.first(), inputs.get(1)) else {
        return Err(bad());
    };
    let count = match rest {
        None => 0,
        Some(Node::Text(count)) => count.trim().parse().map_err(|_| bad())?,
        Some(Node::Number(count)) if count.fract() == 0.0 && count.abs() < 1000.0 => {
            count.to_string().parse().map_err(|_| bad())?
        }
        Some(_) => return Err(bad()),
    };
    Ok((of.trim().to_owned(), count))
}

/// A leg as the report shows it.
fn told(leg: &Map<String, Value>) -> String {
    let side = match word(leg, "buySell") {
        Some("B") => "Buy",
        Some("S") => "Sell",
        other => other.unwrap_or_default(),
    };
    let part = |key: &str| word(leg, key).unwrap_or_default();
    let quantity = word(leg, "qtyDisplay").or(word(leg, "qty"));
    let strike = word(leg, "strikeDisplay").or(word(leg, "strike"));
    format!(
        "{side} {} {} {} {} {}",
        quantity.unwrap_or_default(),
        part("underlyingSymbol"),
        part("expiryType"),
        strike.unwrap_or_default(),
        part("optionType")
    )
}

/// 930 is 09:30.
fn time_of_day(number: f64) -> Read<Expr> {
    let (hour, minute) = ((number / 100.0).floor(), number % 100.0);
    let is_time = (0.0..24.0).contains(&hour) && (0.0..60.0).contains(&minute);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // checked
    let minutes = (is_time && number.fract() == 0.0).then_some((hour * 60.0 + minute) as u16);
    minutes
        .and_then(clock)
        .ok_or_else(|| format!("{number} is not a time such as 930"))
}

fn candle(text: &str) -> Read<CandleSize> {
    let text = text.trim().to_ascii_lowercase();
    let found = match text.as_str() {
        "1d" | "d" | "day" => Some(CandleSize::Day),
        _ => {
            let (count, unit) = text.split_at(text.len() - text.len().min(1));
            let count: Option<u16> = count.parse().ok();
            let minutes = count.and_then(|count| match unit {
                "m" => Some(count),
                "h" => count.checked_mul(60),
                _ => None,
            });
            minutes
                .filter(|minutes| (1..=375).contains(minutes))
                .map(CandleSize::Minutes)
        }
    };
    found.ok_or_else(|| format!("its candle of {text} isn't known here"))
}

fn worked_out(op: char, a: Expr, b: Expr) -> Expr {
    match op {
        '+' => add(a, b),
        '-' => sub(a, b),
        '*' => mul(a, b),
        _ => div(a, b),
    }
}

fn when_(when: Expr, then: Vec<Step>) -> Step {
    Action::If {
        when,
        then,
        otherwise_if: Vec::new(),
        otherwise: Vec::new(),
    }
    .into()
}

fn close() -> Step {
    Action::Close {
        id: None,
        part: None,
    }
    .into()
}

fn set(name: &str, value: Expr) -> Step {
    Action::Set {
        name: name.to_owned(),
        value,
    }
    .into()
}
