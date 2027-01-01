//! What the workflow's data nodes put into its variables.

use flinttrade_strategy::code;
use flinttrade_strategy::file::{
    Calculation, CandleSize, Expr, Larger, Setting, SettingKind, StrategyFile, SymbolRef,
};
use serde_json::{Map, Value};

use super::graph::Node;
use super::indicators::{self, Indicator};
use super::position::plain;
use super::{FORMING, Read, Reader, Runs, Seen, number, open_profit, seen, text, word};
use crate::Mark;
use crate::pine::value::{self, call, compare, name, num};

/// The most candles OpenAlgo works an indicator out on.
const MOST_BARS: f64 = 200.0;
/// The candles it adds to the ones asked for.
const EXTRA_BARS: f64 = 50.0;

/// A value a field holds.
#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    Number(Expr),
    Truth(Expr),
    Text(String),
}

impl Val {
    pub fn number(self) -> Read<Expr> {
        match self {
            Self::Number(expr) => Ok(expr),
            Self::Truth(_) => Err("it compares a yes or no with a number".to_owned()),
            Self::Text(text) => Err(format!("{text:?} is not a number")),
        }
    }
}

/// Prices or answers on candles of one size, by field.
#[derive(Debug, Clone)]
pub struct Series {
    larger: Option<Larger>,
    fields: Vec<(String, Expr)>,
}

/// What a node put into a variable.
#[derive(Debug, Clone)]
pub enum Output {
    Value(Val),
    Fields(Vec<(String, Read<Val>)>, Option<Series>),
    /// Nothing this import can use, and why.
    Failed(String),
}

/// Reads an interval such as `5m`, `1h` or `D`.
pub fn size(text: &str) -> Read<CandleSize> {
    let unknown = || format!("FlintTrade has no {text} candle");
    let (digits, unit) = text.split_at(
        text.find(|c: char| !c.is_ascii_digit())
            .unwrap_or(text.len()),
    );
    let count: u16 = if digits.is_empty() {
        1
    } else {
        digits.parse().map_err(|_| unknown())?
    };
    let minutes = match unit {
        "m" | "min" => count,
        "h" | "H" => count.checked_mul(60).ok_or_else(unknown)?,
        "D" | "d" if count == 1 => return Ok(CandleSize::Day),
        "W" | "w" if count == 1 => return Ok(CandleSize::Week),
        "M" if count == 1 => return Ok(CandleSize::Months(1)),
        _ => return Err(unknown()),
    };
    if (1..=1440).contains(&minutes) {
        Ok(CandleSize::Minutes(minutes))
    } else {
        Err(unknown())
    }
}

fn numbers(fields: Vec<(&str, Expr)>) -> Vec<(String, Read<Val>)> {
    let fields = fields.into_iter();
    fields
        .map(|(field, value)| (field.to_owned(), Ok(Val::Number(value))))
        .collect()
}

/// The words OpenAlgo's own shape gives a few indicators' outputs.
fn output_name(indicator: &str, output: &str) -> String {
    let names: &[&str] = match indicator {
        "macd" | "ppo" => &["line", "signal", "histogram"],
        "bbands" | "donchian" | "keltner" | "starc" | "ma_envelopes" => {
            &["upper", "middle", "lower"]
        }
        "supertrend" => &["line", "direction"],
        "stochastic" | "stochf" | "stochrsi" => &["k", "d"],
        "adx" | "dmi" => &["plus", "minus", "strength"],
        "aroon" => &["up", "down"],
        _ => &[],
    };
    let index: Option<usize> = output.strip_prefix("out").and_then(|n| n.parse().ok());
    index
        .and_then(|index| names.get(index))
        .map_or_else(|| output.to_owned(), |name| (*name).to_owned())
}

impl Reader<'_> {
    /// What a field holds; nothing when it is blank.
    pub fn field(&mut self, node: &Node, key: &str) -> Read<Option<Val>> {
        let text = match node.data.get(key) {
            None | Some(Value::Null) => return Ok(None),
            Some(Value::Bool(truth)) => return Ok(Some(Val::Truth(Expr::Truth(*truth)))),
            Some(Value::Number(number)) => {
                let number = number
                    .as_f64()
                    .ok_or(format!("its {key} is not a number"))?;
                return Ok(Some(Val::Number(num(number))));
            }
            Some(Value::String(text)) => text.trim(),
            Some(_) => return Err(format!("its {key} can't be read")),
        };
        if text.is_empty() {
            return Ok(None);
        }
        if let Some(path) = text::reference(text) {
            return self.resolve(path).map(Some);
        }
        if text.contains("{{") {
            return Err(format!("its {key} mixes words and values"));
        }
        Ok(Some(match text {
            "true" | "True" => Val::Truth(Expr::Truth(true)),
            "false" | "False" => Val::Truth(Expr::Truth(false)),
            _ => text
                .parse()
                .ok()
                .filter(|number: &f64| number.is_finite())
                .map_or_else(|| Val::Text(text.to_owned()), |n| Val::Number(num(n))),
        }))
    }

    /// The variable of this name as a run has it here.
    fn variable_here(&self, wanted: &str) -> Read<Option<&Output>> {
        for (own, path, output) in self.values.iter().rev() {
            if own != wanted {
                continue;
            }
            match seen(path, &self.path) {
                Seen::Always => return Ok(Some(output)),
                Seen::Never => {}
                Seen::Maybe => {
                    return Err(format!("{wanted} is set only by some runs before this"));
                }
            }
        }
        Ok(None)
    }

    fn resolve(&mut self, path: &str) -> Read<Val> {
        let path = path.replace('[', ".").replace(']', "");
        let (first, rest) = path.split_once('.').unwrap_or((&path, ""));
        if first == "webhook" {
            return Err(
                "it uses what another program sends with its call; put the value here yourself"
                    .to_owned(),
            );
        }
        match self.variable_here(first)? {
            Some(Output::Value(value)) if rest.is_empty() => return Ok(value.clone()),
            Some(Output::Failed(reason)) => return Err(reason.clone()),
            Some(Output::Fields(fields, _)) => {
                let field = fields.iter().find(|(field, _)| field == rest);
                return match field {
                    Some((_, value)) => value.clone(),
                    None => Err(format!("{{{{{path}}}}} is not something {first} has")),
                };
            }
            Some(Output::Value(_)) => {
                return Err(format!("{{{{{path}}}}} is not something {first} has"));
            }
            None => {}
        }
        let hour = || value::call("floor", [value::div(self.minute_of_day(), num(60.0))]);
        let number = match (first, rest) {
            ("hour", "") => hour(),
            ("minute", "") => value::math(
                flinttrade_strategy::file::MathOp::Remainder,
                self.minute_of_day(),
                num(60.0),
            ),
            ("weekday_num", "") => name("weekday"),
            ("day", "") => name("day_of_month"),
            ("month", "") => name("month"),
            ("quarter", "") => quarter(name("month")),
            ("year", "") => name("year"),
            _ => return Err(format!("nothing before this sets {{{{{path}}}}}")),
        };
        Ok(Val::Number(number))
    }

    /// Whether a node reads the instrument the workflow trades.
    pub fn check_symbol(&self, node: &Node) -> Read<()> {
        let symbol = word(node, "symbol").ok_or("it does not say which symbol")?;
        if symbol.contains("{{") {
            return Err("its symbol comes from outside the workflow; a strategy here trades one instrument that you pick".to_owned());
        }
        let exchange = word(node, "exchange").unwrap_or_else(|| "NSE".to_owned());
        match &self.traded {
            Some((own, on))
                if !own.eq_ignore_ascii_case(&symbol) || !on.eq_ignore_ascii_case(&exchange) =>
            {
                Err(format!(
                    "it is about {symbol} on {exchange} while the workflow trades {own} on {on}; a strategy here reads and trades one instrument"
                ))
            }
            _ => Ok(()),
        }
    }

    /// The instrument a node reads, when it is not the one the workflow
    /// trades.
    pub fn other(&self, node: &Node) -> Read<Option<SymbolRef>> {
        if self.check_symbol(node).is_ok() {
            return Ok(None);
        }
        let symbol = word(node, "symbol").filter(|symbol| !symbol.contains("{{"));
        let Some(symbol) = symbol else {
            return self.check_symbol(node).map(|()| None);
        };
        let exchange = word(node, "exchange").unwrap_or_else(|| "NSE".to_owned());
        crate::symbols::named(&format!("{exchange}:{symbol}")).map(Some)
    }

    /// Adds a calculation, or finds the same one.
    fn work_out(&mut self, wanted: &str, larger: Option<Larger>, value: Expr) -> Expr {
        if larger.is_none() && matches!(value, Expr::Name(_)) || plain(&value).is_some() {
            return value;
        }
        let mut known = self.file.calculations.iter();
        if let Some(same) = known.find(|own| own.larger == larger && own.value == value) {
            return name(&same.name);
        }
        let own = self.fresh(wanted);
        self.file.calculations.push(Calculation {
            name: own.clone(),
            comment: None,
            larger,
            value,
        });
        Expr::Name(own)
    }

    /// A value `back` candles of its own size ago.
    fn ago(&mut self, value: &Expr, larger: Option<Larger>, back: f64) -> Expr {
        if back == 0.0 {
            return value.clone();
        }
        let past = value::past(value.clone(), num(back));
        let Expr::Name(own) = value else { return past };
        if larger.is_none() {
            return past;
        }
        let wanted = if back == 1.0 {
            format!("{own}_before")
        } else {
            format!("{own}_{back}_ago")
        };
        self.work_out(&wanted, larger, past)
    }

    /// The larger candle a node reads, and whether each run finds it finished.
    fn place(&self, node: &Node, usual: &str) -> Read<(Option<Larger>, bool)> {
        let text = word(node, "interval").unwrap_or_else(|| usual.to_owned());
        let candle = size(&text)?;
        let of = self.other(node)?;
        if candle == CandleSize::Minutes(self.base) && of.is_none() {
            return Ok((None, true));
        }
        let is_whole = match (candle, self.runs) {
            (CandleSize::Minutes(minutes), Runs::Every(every)) => {
                every.is_multiple_of(minutes) && self.hours.0.is_multiple_of(minutes)
            }
            (CandleSize::Minutes(minutes), Runs::At(at)) => {
                at.saturating_sub(self.hours.0).is_multiple_of(minutes)
            }
            _ => false,
        };
        let larger = Larger {
            candle,
            of,
            previous: false,
        };
        Ok((Some(larger), is_whole))
    }

    /// One of the day's prices by OpenAlgo's name for it.
    pub fn quote(&mut self, field: &str, of: Option<&SymbolRef>) -> Read<Expr> {
        if let Some(of) = of {
            return self.quote_of(field, of);
        }
        Ok(match field {
            "ltp" => name("close"),
            "open" => self.work_out(
                "day_open",
                None,
                call("value_when", [name("new_day"), name("open")]),
            ),
            "high" => name("day_high"),
            "low" => name("day_low"),
            "volume" => self.work_out("day_volume", None, call("total_today", [name("volume")])),
            "prev_close" => self.work_out("last_close", Some(YESTERDAY), name("close")),
            "change_percent" => {
                let last = self.quote("prev_close", None)?;
                let change = value::div(value::sub(name("close"), last.clone()), last);
                value::mul(change, num(100.0))
            }
            _ => return Err(format!("a candle does not have the price {field}")),
        })
    }

    /// As [`Self::quote`], of another instrument.
    fn quote_of(&mut self, field: &str, of: &SymbolRef) -> Read<Expr> {
        let value = match field {
            "ltp" => name("close"),
            "open" => call("value_when", [name("new_day"), name("open")]),
            "high" => name("day_high"),
            "low" => name("day_low"),
            "volume" => call("total_today", [name("volume")]),
            "prev_close" => name("close"),
            "change_percent" => {
                let (now, last) = (self.quote_of("ltp", of)?, self.quote_of("prev_close", of)?);
                let change = value::div(value::sub(now, last.clone()), last);
                return Ok(value::mul(change, num(100.0)));
            }
            _ => return Err(format!("a candle does not have the price {field}")),
        };
        let is_last = field == "prev_close";
        let larger = Larger {
            candle: if is_last {
                CandleSize::Day
            } else {
                CandleSize::Minutes(self.base)
            },
            of: Some(of.clone()),
            previous: is_last,
        };
        let wanted = format!("{}_{field}", crate::symbols::short(of));
        Ok(self.work_out(&wanted, Some(larger), value))
    }

    /// What a data node gives.
    pub fn data(&mut self, at: usize) -> Output {
        let node = self.node(at);
        let output = match node.kind.as_str() {
            "getQuote" => self.quotes(node),
            "indicator" => self.indicator(at),
            "priorPeriodOhlc" => self.prior(node),
            "barOffset" => self.bar(at),
            "history" => self.history(at),
            "mathExpression" => self.arithmetic(node),
            "strategyPnl" => self.own_profit(at),
            "openPosition" => self.own_position(at),
            "calendar" => self.calendar(node),
            "optionSymbol" | "expiry" | "optionChain" | "syntheticFuture" => {
                Err("it picks an option or future by its strike or expiry; a strategy here trades one instrument that you pick".to_owned())
            }
            "httpRequest" => Err("it asks another website, which an imported strategy never does".to_owned()),
            "funds" | "margin" | "holdings" => {
                Err("a strategy here does not see the account's money or holdings".to_owned())
            }
            "orderBook" | "tradeBook" | "positionBook" | "getOrderStatus" => {
                Err("a strategy here does not read the account's lists of orders".to_owned())
            }
            "getDepth" | "multiQuotes" => {
                Err("a strategy here reads the candles of one instrument".to_owned())
            }
            kind => Err(format!("{kind} has nothing like it here")),
        };
        output.unwrap_or_else(Output::Failed)
    }

    fn quotes(&mut self, node: &Node) -> Read<Output> {
        let of = self.other(node)?;
        let mut fields = Vec::new();
        for field in [
            "ltp",
            "open",
            "high",
            "low",
            "prev_close",
            "volume",
            "oi",
            "bid",
            "ask",
        ] {
            let value = self.quote(field, of.as_ref()).map(Val::Number);
            fields.push((format!("data.{field}"), value));
        }
        Ok(Output::Fields(fields, None))
    }

    fn prior(&mut self, node: &Node) -> Read<Output> {
        let of = self.other(node)?;
        let period = word(node, "period").unwrap_or_else(|| "previous_day".to_owned());
        let (candle, wanted) = match period.as_str() {
            "previous_hour" => (CandleSize::Minutes(60), "last_hour"),
            "previous_day" => (CandleSize::Day, "last_day"),
            "previous_week" => (CandleSize::Week, "last_week"),
            "previous_month" => (CandleSize::Months(1), "last_month"),
            _ => return Err(format!("OpenAlgo does not know the period {period:?}")),
        };
        let wanted = match &of {
            Some(of) => format!("{}_{wanted}", crate::symbols::short(of)),
            None => wanted.to_owned(),
        };
        let larger = Larger {
            candle,
            of,
            previous: true,
        };
        let mut found = Vec::new();
        for price in PRICES {
            let value = self.work_out(
                &format!("{wanted}_{price}"),
                Some(larger.clone()),
                name(price),
            );
            for (own, field) in [("high", "pdh"), ("low", "pdl"), ("close", "pdc")] {
                if own == *price {
                    found.push((field, value.clone()));
                }
            }
            found.push((*price, value));
        }
        Ok(Output::Fields(numbers(found), None))
    }

    fn bar(&mut self, at: usize) -> Read<Output> {
        let node = self.node(at);
        // It drops a candle that is still being formed, as larger candles do.
        let (larger, _) = self.place(node, "D")?;
        let back = number(node, "offsetBars").unwrap_or(0.0);
        let wanted = word(node, "outputVariable").unwrap_or_else(|| "bar".to_owned());
        let mut found = Vec::new();
        for price in PRICES {
            let value = if back == 0.0 {
                name(price)
            } else {
                value::past(name(price), num(back))
            };
            let value = if larger.is_some() {
                self.work_out(&format!("{wanted}_{price}"), larger.clone(), value)
            } else {
                value
            };
            found.push((*price, value));
        }
        Ok(Output::Fields(numbers(found), None))
    }

    fn history(&mut self, at: usize) -> Read<Output> {
        let node = self.node(at);
        let (larger, is_whole) = self.place(node, "1d")?;
        if !is_whole {
            self.mark(at, Mark::Changed, Some(FORMING));
        }
        let fields = PRICES
            .iter()
            .map(|price| ((*price).to_owned(), name(price)));
        Ok(Output::Fields(
            Vec::new(),
            Some(Series {
                larger,
                fields: fields.collect(),
            }),
        ))
    }

    fn arithmetic(&mut self, node: &Node) -> Read<Output> {
        let expression = word(node, "expression").ok_or("it has no arithmetic")?;
        let value = text::arithmetic(&expression, &mut |path| self.resolve(path)?.number())?;
        let wanted = word(node, "outputVariable").unwrap_or_else(|| "result".to_owned());
        Ok(Output::Value(Val::Number(self.named(&wanted, value))))
    }

    /// Gives a longer value from prices a name of its own.
    fn named(&mut self, wanted: &str, value: Expr) -> Expr {
        let mut is_prices = true;
        value::each(&value, &mut |part| {
            is_prices &= !matches!(part, Expr::Name(name) if RULES.contains(&name.as_str()));
        });
        if is_prices {
            self.work_out(wanted, None, value)
        } else {
            value
        }
    }

    fn own_profit(&mut self, at: usize) -> Read<Output> {
        let node = self.node(at);
        if word(node, "strategy").is_some_and(|own| own != self.flow.name) {
            return Err("it reads the profit of another strategy".to_owned());
        }
        self.sees_position(at)?;
        self.mark(at, Mark::Changed, Some("its profit is worked out from this strategy's own money, after charges, since it started here"));
        let total = value::sub(name("equity"), name("start_equity"));
        let fields = numbers(vec![
            ("unrealized", open_profit()),
            ("total", total.clone()),
            ("realized", value::sub(total, open_profit())),
            ("open_quantity", name("position")),
        ]);
        Ok(Output::Fields(fields, None))
    }

    fn own_position(&mut self, at: usize) -> Read<Output> {
        self.check_position(self.node(at))?;
        self.sees_position(at)?;
        let fields = numbers(vec![("quantity", name("position")), ("pnl", open_profit())]);
        Ok(Output::Fields(fields, None))
    }

    fn calendar(&mut self, node: &Node) -> Read<Output> {
        if word(node, "date").is_some() {
            return Err("it asks about one fixed date".to_owned());
        }
        let mut fields = numbers(vec![
            ("weekday_num", name("weekday")),
            ("day", name("day_of_month")),
            ("month", name("month")),
            ("quarter", quarter(name("month"))),
            ("year", name("year")),
        ]);
        let last = |reader: &mut Self, word: &str| {
            reader.work_out(&format!("last_day_{word}"), Some(YESTERDAY), name(word))
        };
        let (month, year) = (last(self, "month"), last(self, "year"));
        let weekday = last(self, "weekday");
        let differs =
            |a: Expr, b: Expr| compare(flinttrade_strategy::file::CompareOp::NotEqual, a, b);
        let mut truth = |field: &str, value: Expr| {
            fields.push((field.to_owned(), Ok(Val::Truth(value))));
        };
        truth("is_new_day", Expr::Truth(true));
        truth("is_trading_day", Expr::Truth(true));
        truth("is_new_week", value::below(name("weekday"), weekday));
        truth("is_new_month", differs(name("month"), month.clone()));
        truth(
            "is_new_quarter",
            differs(quarter(name("month")), quarter(month)),
        );
        truth("is_new_year", differs(name("year"), year));
        truth("is_weekend", value::above(name("weekday"), num(5.0)));
        for field in [
            "is_last_day_of_week",
            "is_last_day_of_month",
            "is_last_day_of_quarter",
            "is_last_day_of_year",
        ] {
            let reason = "a strategy here does not know the days still to come";
            fields.push((field.to_owned(), Err(reason.to_owned())));
        }
        Ok(Output::Fields(fields, None))
    }

    /// A variable node.
    pub fn variable(&mut self, at: usize) -> Output {
        self.changed_variable(at).unwrap_or_else(Output::Failed)
    }

    fn changed_variable(&mut self, at: usize) -> Read<Output> {
        let node = self.node(at);
        let own = word(node, "variableName").ok_or("it does not name its variable")?;
        let operation = word(node, "operation").unwrap_or_else(|| "set".to_owned());
        if operation == "get" {
            let from = word(node, "sourceVariable").ok_or("it does not say what to copy")?;
            let path = word(node, "jsonPath")
                .map_or_else(|| from.clone(), |rest| format!("{from}.{rest}"));
            return self.resolve(&path).map(Output::Value);
        }
        if operation == "set" {
            let value = self
                .field(node, "value")?
                .unwrap_or(Val::Text(String::new()));
            return Ok(Output::Value(value));
        }
        let old = match self.variable_here(&own)? {
            None => num(0.0),
            Some(Output::Value(value)) => value.clone().number()?,
            Some(Output::Failed(reason)) => return Err(reason.clone()),
            Some(Output::Fields(..)) => return Err(format!("{own} is not a number")),
        };
        let given = || "it has no number".to_owned();
        let new = match operation.as_str() {
            "increment" => value::add(old, num(1.0)),
            "decrement" => value::sub(old, num(1.0)),
            "add" => value::add(old, self.field(node, "value")?.ok_or_else(given)?.number()?),
            "subtract" => value::sub(old, self.field(node, "value")?.ok_or_else(given)?.number()?),
            "multiply" => value::mul(old, self.field(node, "value")?.ok_or_else(given)?.number()?),
            "divide" => value::div(old, self.field(node, "value")?.ok_or_else(given)?.number()?),
            _ => return Err("it changes words, which no order here reads".to_owned()),
        };
        Ok(Output::Value(Val::Number(new)))
    }

    fn indicator(&mut self, at: usize) -> Read<Output> {
        let node = self.node(at);
        let wanted = word(node, "indicatorName").ok_or("it does not name its indicator")?;
        let indicator = indicators::find(&wanted).ok_or_else(|| {
            format!("{wanted} can't be worked out here yet; pick another indicator in its place")
        })?;
        let (source, larger) = match word(node, "sourceSeries") {
            Some(series) => self.nested(node, &series, indicator)?,
            None => {
                let (larger, is_whole) = self.place(node, "D")?;
                if !is_whole {
                    self.mark(at, Mark::Changed, Some(FORMING));
                }
                (name("close"), larger)
            }
        };
        let params = match node.data.get("params") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(params)) => params.clone(),
            Some(Value::String(text)) if text.trim().is_empty() => Map::new(),
            Some(Value::String(text)) => {
                serde_json::from_str(text).map_err(|_| "its params can't be read".to_owned())?
            }
            Some(_) => return Err("its params can't be read".to_owned()),
        };
        let template = template(indicator)?;
        if let Some(unknown) = params
            .keys()
            .find(|key| !template.settings.iter().any(|own| own.name == **key))
        {
            return Err(format!("{wanted} is not worked out with {unknown} here"));
        }
        let variable = word(node, "outputVariable").unwrap_or_else(|| wanted.clone());
        let mut names: Vec<(String, Expr)> = vec![("flow_source".to_owned(), source)];
        let mut longest = 1.0_f64;
        for setting in &template.settings {
            let kind = match params.get(&setting.name) {
                None => setting.kind.clone(),
                Some(given) => {
                    let given = given
                        .as_f64()
                        .or_else(|| given.as_str()?.trim().parse().ok());
                    with(
                        &setting.kind,
                        given.ok_or(format!("its {} is not a number", setting.name))?,
                    )
                    .ok_or(format!("its {} is not a whole number", setting.name))?
                }
            };
            if let SettingKind::Whole { value, .. } = &kind {
                #[allow(clippy::cast_precision_loss)] // a small count
                let value = *value as f64;
                longest = longest.max(value);
            }
            let own = self.fresh(&format!("{variable}_{}", setting.name));
            names.push((setting.name.clone(), name(&own)));
            self.file.settings.push(Setting {
                name: own,
                label: None,
                comment: None,
                kind,
            });
        }
        let bars = (number(node, "lookbackBars").unwrap_or(100.0) + EXTRA_BARS).min(MOST_BARS);
        if longest > bars && word(node, "sourceSeries").is_none() {
            return Err(format!(
                "it needs more than the {bars} candles OpenAlgo gives it, so it never has a value"
            ));
        }
        if starts_late(indicator, longest, bars) {
            self.mark(at, Mark::Changed, Some(&format!("OpenAlgo works it out from the last {bars} candles only; here it uses every candle since the start, so its value can differ a little")));
        }
        if let Some(note) = indicator.note {
            self.mark(at, Mark::Changed, Some(note));
        }
        let mut outputs = Vec::new();
        for calculation in &template.calculations {
            if calculation.name == "flow_source" {
                continue;
            }
            let value = value::rewrite(&calculation.value, &mut |part| {
                let Expr::Name(own) = part else {
                    return Ok(None);
                };
                Ok(names
                    .iter()
                    .find(|(name, _)| name == own)
                    .map(|(_, new)| new.clone()))
            })?;
            let own = &calculation.name;
            let is_output = own == "value"
                || own
                    .strip_prefix("out")
                    .is_some_and(|n| n.parse::<u8>().is_ok());
            let wanted = if own == "value" {
                if flinttrade_strategy::words::is_taken(&variable) {
                    format!("{variable}_value")
                } else {
                    variable.clone()
                }
            } else {
                format!("{variable}_{}", output_name(&wanted, own))
            };
            let made = self.work_out(&wanted, larger.clone(), value);
            if is_output {
                outputs.push((own.clone(), made.clone()));
            }
            names.push((own.clone(), made));
        }
        let back = number(node, "offsetBars").unwrap_or(0.0).max(0.0);
        let mut fields = Vec::new();
        for (output, value) in &outputs {
            for (when, back) in [("latest", 0.0), ("previous", 1.0), ("at_offset", back)] {
                let value = self.ago(value, larger.clone(), back);
                fields.push((format!("{when}.{output}"), Ok(Val::Number(value))));
            }
        }
        Ok(Output::Fields(
            fields,
            Some(Series {
                larger,
                fields: outputs,
            }),
        ))
    }

    /// The series an indicator of an indicator reads.
    fn nested(
        &mut self,
        node: &Node,
        series: &str,
        indicator: &Indicator,
    ) -> Read<(Expr, Option<Larger>)> {
        let path = text::reference(series).ok_or("its series can't be read")?;
        let variable = path.split('.').next().unwrap_or(path);
        let output = self.variable_here(variable)?;
        let series = match output {
            Some(Output::Fields(_, Some(series))) => series.clone(),
            Some(Output::Failed(reason)) => return Err(reason.clone()),
            _ => return Err(format!("nothing before this gives the series {path}")),
        };
        if !indicator.code.contains("source") {
            return Err(format!(
                "{} needs whole candles, not one series, and OpenAlgo stops with an error",
                indicator.name
            ));
        }
        let fields = match word(node, "sourceField") {
            Some(field) => vec![field],
            None => ["value", "out0", "close"].map(str::to_owned).to_vec(),
        };
        let found = fields.iter().find_map(|field| {
            let mut own = series.fields.iter();
            own.find(|(name, _)| name == field)
                .map(|(_, value)| value.clone())
        });
        let value = found.ok_or(format!("{variable} has no such field"))?;
        Ok((value, series.larger.clone()))
    }
}

const PRICES: &[&str] = &["open", "high", "low", "close", "volume"];
/// Words whose value the rules or the account give.
const RULES: &[&str] = &[
    "position",
    "entry_price",
    "open_profit",
    "candles_in_trade",
    "equity",
    "closed_trades",
    "day_high",
    "day_low",
    "start_equity",
];
/// The day before the candle's own.
const YESTERDAY: Larger = Larger {
    of: None,
    candle: CandleSize::Day,
    previous: true,
};

fn quarter(month: Expr) -> Expr {
    call("ceil", [value::div(month, num(3.0))])
}

/// The indicator as a small file of settings and calculations.
fn template(indicator: &Indicator) -> Read<StrategyFile> {
    let steps = indicator.code.replace("source", "flow_source");
    let text = format!(
        "strategy(\"t\", candle=\"5m\", holding=\"overnight\")\nflow_source = close\n{steps}\ndef on_candle():\n    pass\n"
    );
    code::read(&text).map_err(|_| format!("{} can't be worked out here", indicator.name))
}

fn with(kind: &SettingKind, given: f64) -> Option<SettingKind> {
    match kind {
        SettingKind::Whole { min, max, step, .. } => {
            #[allow(clippy::cast_possible_truncation)] // checked
            let value = (given.fract() == 0.0 && given.abs() < 1e9).then_some(given as i64)?;
            Some(SettingKind::Whole {
                value,
                min: *min,
                max: *max,
                step: *step,
            })
        }
        SettingKind::Number { min, max, step, .. } => Some(SettingKind::Number {
            value: given,
            min: *min,
            max: *max,
            step: *step,
        }),
        _ => None,
    }
}

/// Whether where an indicator starts still shows after so many candles.
fn starts_late(indicator: &Indicator, longest: f64, bars: f64) -> bool {
    let reads = |words: &[&str]| words.iter().any(|word| indicator.code.contains(word));
    if reads(&["total_so_far(", "obv()", "sar("]) {
        return true;
    }
    let left = if reads(&["rma(", "rsi(", "atr(", "adx(", "_di(", "supertrend("]) {
        1.0 - 1.0 / longest
    } else if reads(&["ema(", "macd("]) {
        1.0 - 2.0 / (longest + 1.0)
    } else {
        return false;
    };
    left.powf(bars - longest) > 0.001
}
