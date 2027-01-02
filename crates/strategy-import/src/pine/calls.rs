//! Calls: Pine's own calculations and the user's functions.

use std::collections::HashMap;

use flinttrade_strategy::file::{CompareOp, Expr, MathOp, Setting, SettingKind};
use flinttrade_strategy::words::Kind;
use pinewasm_syntax::ast::{CallArg, Expr as Pine, FieldTypeKind, FuncDef, Ident, Stmt};

use super::value::{
    self, Moment, Val, above, add, below, call, choose, compare, div, mul, name, num, past, sub,
};
use super::{Block, Bound, Read, Reader, larger, names, words};

const ANOTHER: &str = "it reads another instrument's Heikin Ashi candles, which isn't read yet";

/// How deeply functions may call each other.
const MOST_CALLS: u32 = 20;

/// The inputs of a call, by name.
pub struct Given {
    of: String,
    values: Vec<(&'static str, Option<Val>)>,
}

impl Given {
    pub fn take(&mut self, name: &str) -> Option<Val> {
        self.values
            .iter_mut()
            .find(|(known, _)| *known == name)
            .and_then(|(_, value)| value.take())
    }

    fn need(&mut self, name: &str) -> Read<Val> {
        self.take(name)
            .ok_or_else(|| format!("{} is missing its {name}", self.of))
    }
}

/// Puts a call's inputs beside their names.
pub fn by_name<'p>(
    of: &str,
    args: &'p [CallArg],
    inputs: &[&'static str],
) -> Read<Vec<(&'static str, Option<&'p Pine>)>> {
    let mut found: Vec<(&'static str, Option<&Pine>)> =
        inputs.iter().map(|name| (*name, None)).collect();
    for (index, arg) in args.iter().enumerate() {
        let slot = match &arg.name {
            Some(name) => found.iter_mut().find(|(known, _)| *known == name.name),
            None => found.get_mut(index),
        };
        match slot {
            Some(slot) => slot.1 = Some(&arg.value),
            None => {
                let extra = arg.name.as_ref().map_or("one more", |name| &name.name);
                return Err(format!(
                    "{of} is given an input FlintTrade does not know: {extra}"
                ));
            }
        }
    }
    Ok(found)
}

impl Reader<'_> {
    pub fn given(&mut self, of: &str, args: &[CallArg], inputs: &[&'static str]) -> Read<Given> {
        let mut values = Vec::new();
        for (name, value) in by_name(of, args, inputs)? {
            values.push((name, value.map(|value| self.value(value)).transpose()?));
        }
        Ok(Given {
            of: of.to_owned(),
            values,
        })
    }

    /// Notes that Pine only works this out on the candles that reach it.
    fn over_candles(&mut self, word: &str) {
        if self.conditions > 0 {
            self.note(format!(
                "Pine works out this {word} only on candles that reach this line; FlintTrade works it out on every candle"
            ));
        }
    }

    /// An input a calculation over several candles reads on each of them.
    fn source(&mut self, given: &mut Given, input: &str) -> Read<Expr> {
        let value = given.need(input)?;
        self.expr(value)
    }

    /// An input that must stay the same on every candle.
    fn fixed(&mut self, given: &mut Given, input: &str, default: Option<f64>) -> Read<Expr> {
        let value = match (given.take(input), default) {
            (Some(value), _) => self.expr(value)?,
            (None, Some(default)) => num(default),
            (None, None) => return Err(format!("{} is missing its {input}", given.of)),
        };
        if self.is_fixed(&value) {
            let is_period = input.to_lowercase().ends_with("length") || input == "atrPeriod";
            if is_period
                && !self.is_whole(&value)
                && (self.version < 6 || matches!(value, Expr::Number(_)))
            {
                self.note(format!("its {input} is cut to a whole number, as in Pine"));
                return Ok(match value {
                    Expr::Number(value) => num(value.trunc()),
                    value => call("floor", [value]),
                });
            }
            Ok(value)
        } else {
            Err(format!(
                "the {input} of {} changes from candle to candle, and FlintTrade's stays the same",
                given.of
            ))
        }
    }

    /// Any call: of one of the script's own functions, of a method or of one
    /// of Pine's. `is_value` says whether what it gives is used.
    pub fn any_call(
        &mut self,
        callee: &Ident,
        args: &[CallArg],
        types: &[Ident],
        is_value: bool,
    ) -> Read<Val> {
        if let Some((of, method)) = callee.name.rsplit_once('.') {
            if self.look_up(super::live::head(of)).is_some() {
                let receiver = Pine::Ident(Ident {
                    name: of.to_owned(),
                    span: callee.span,
                });
                return self.method_call(&receiver, method, args, is_value);
            }
            if self.types.contains_key(of) {
                return match (method, args) {
                    ("new", args) => self.make_object(of, args),
                    ("copy", [object]) => {
                        let object = self.value(&object.value)?;
                        self.copy_object(object)
                    }
                    _ => Err(format!("its type {of} has no {method}")),
                };
            }
            if of == "array" {
                return if method == "new" || method.starts_with("new_") {
                    self.new_array(&callee.name, types, args)
                } else {
                    self.array_call(&callee.name, args, is_value)
                };
            }
        }
        self.call(&callee.name, args)
    }

    /// A call of something a value can do.
    pub fn method_call(
        &mut self,
        receiver: &Pine,
        method: &str,
        args: &[CallArg],
        is_value: bool,
    ) -> Read<Val> {
        if let Some(function) = self.functions.get(method).copied()
            && let Some(of) = &function.receiver
        {
            // Pine's own methods keep their names for what they work on.
            let is_list = matches!(
                of.kind,
                FieldTypeKind::Array(_) | FieldTypeKind::Map(..) | FieldTypeKind::Matrix(_)
            );
            let own = match receiver {
                Pine::Ident(word) => match self.look_up(&word.name) {
                    Some(Bound::Value(Val::List(_))) => is_list,
                    Some(Bound::Value(Val::Object(_))) => !is_list,
                    _ => true,
                },
                _ => true,
            };
            if own {
                return self.call_own(function, &with_receiver(receiver, args));
            }
        }
        let value = self.value(receiver)?;
        match value {
            Val::Object(_) if method == "copy" => self.copy_object(value),
            Val::List(_) | Val::Style => self.list_method(value, method, args, is_value),
            Val::Object(_) => Err(format!("its own type has no {method}")),
            _ => Err(format!("it asks a plain value for its {method}")),
        }
    }

    pub fn call(&mut self, callee: &str, args: &[CallArg]) -> Read<Val> {
        if let Some(function) = self.functions.get(callee).copied() {
            return self.call_own(function, args);
        }
        let word = names::modern(callee, self.version);
        if let Some(calculation) = word.strip_prefix("ta.") {
            let value = self.ta(&word, calculation, args)?;
            return self.keep_all(value, &word);
        }
        if let Some(function) = word.strip_prefix("math.") {
            let value = self.math_call(&word, function, args)?;
            return self.keep_all(value.into(), &word);
        }
        let expr = match word.as_str() {
            "na" => {
                let mut given = self.given(&word, args, &["x"])?;
                match given.take("x") {
                    None => Expr::Missing,
                    Some(Val::Session(on)) => value::not(on),
                    Some(Val::Moment(_)) => Expr::Truth(false),
                    Some(value @ (Val::List(_) | Val::Object(_))) => self.is_absent(&value)?,
                    Some(value) => call("is_missing", [self.expr(value)?]),
                }
            }
            "nz" => {
                let mut given = self.given(&word, args, &["source", "replacement"])?;
                let source = given.need("source")?;
                let source = self.expr(source)?;
                let instead = match given.take("replacement") {
                    Some(value) => self.expr(value)?,
                    None if self.kind(&source) == Kind::Truth => Expr::Truth(false),
                    None => num(0.0),
                };
                call("or_else", [source, instead])
            }
            "fixnan" => {
                let mut given = self.given(&word, args, &["source"])?;
                let source = self.source(&mut given, "source")?;
                let known = value::not(call("is_missing", [source.clone()]));
                let value = call("value_when", [known, source]);
                return self.keep_all(value.into(), &word);
            }
            "iff" => {
                let mut given = self.given(&word, args, &["condition", "then", "_else"])?;
                let when = given.need("condition")?;
                let when = self.truth(when)?;
                let (then, otherwise) = (given.need("then")?, given.need("_else")?);
                return self.choose(&when, then, otherwise);
            }
            "int" => {
                let mut given = self.given(&word, args, &["x"])?;
                let x = given.need("x")?;
                let x = self.expr(x)?;
                match x {
                    Expr::Number(x) => num(x.trunc()),
                    x if self.is_whole(&x) => x,
                    x => choose(
                        below(x.clone(), num(0.0)),
                        call("ceil", [x.clone()]),
                        call("floor", [x]),
                    ),
                }
            }
            "float" => {
                let mut given = self.given(&word, args, &["x"])?;
                return given.need("x");
            }
            "bool" => {
                let mut given = self.given(&word, args, &["x"])?;
                let x = given.need("x")?;
                let x = self.truth(x)?;
                if self.kind(&x) == Kind::Number {
                    compare(CompareOp::NotEqual, x, num(0.0))
                } else {
                    x
                }
            }
            "string" | "str.tostring" if args.len() == 1 => {
                return match self.number(&args[0].value)? {
                    Expr::Text(text) => Ok(Expr::Text(text).into()),
                    Expr::Number(number) if number.fract() == 0.0 => {
                        Ok(Expr::Text(format!("{number:.0}")).into())
                    }
                    _ => Err("it makes text while it runs".to_owned()),
                };
            }
            "string" | "str.tostring" | "str.format" => {
                return Err("it makes text while it runs".to_owned());
            }
            "timestamp" => return self.timestamp(args).map(Val::Moment),
            "time" => return self.time_call(args),
            "timeframe.change" => {
                let mut given = self.given(&word, args, &["timeframe"])?;
                let unit = given.need("timeframe")?;
                return match self.unit(&unit) {
                    Some(unit) => Ok(words::started(unit).into()),
                    None => Err("it asks for the start of another candle size".to_owned()),
                };
            }
            "hour" | "minute" | "dayofmonth" | "month" | "year" | "dayofweek" => {
                // Of an earlier candle: the same question, asked then.
                if let Some(first) = args.first()
                    && let Pine::History {
                        target,
                        offset,
                        span,
                    } = &first.value
                    && matches!(&**target, Pine::Ident(of) if of.name == "time")
                {
                    let mut now = args.to_vec();
                    now[0].value = (**target).clone();
                    let call = Pine::Call {
                        callee: Ident {
                            name: callee.to_owned(),
                            span: *span,
                        },
                        type_args: Vec::new(),
                        args: now,
                        span: *span,
                    };
                    return self.history(&call, offset);
                }
                let mut given = self.given(&word, args, &["time", "timezone"])?;
                if given.take("time") != Some(Val::Moment(Moment::Open)) {
                    return Err(format!(
                        "it asks for the {word} of another time than the candle's"
                    ));
                }
                let zone = given.take("timezone");
                let zone = self.zone(zone)?;
                if zone != super::dates::INDIA {
                    let now = self.minute_of_day(zone);
                    return match word.as_str() {
                        "minute" => Ok(value::math(MathOp::Remainder, now, num(60.0)).into()),
                        "hour" => Ok(call("floor", [div(now, num(60.0))]).into()),
                        word => Err(format!("it asks for the {word} in another city")),
                    };
                }
                return match word.as_str() {
                    "dayofweek" => Ok(Val::Weekday),
                    "dayofmonth" => Ok(name("day_of_month").into()),
                    word => Ok(name(word).into()),
                };
            }
            "request.security" => return self.security(args),
            "strategy.opentrades.entry_bar_index" => {
                self.one_trade(args)?;
                sub(name("candle_number"), name("candles_in_trade"))
            }
            "strategy.opentrades.size" => {
                self.one_trade(args)?;
                name("position")
            }
            "timeframe.in_seconds" => {
                let mut given = self.given(&word, args, &["timeframe"])?;
                use flinttrade_strategy::file::CandleSize;
                let candle = match given.take("timeframe") {
                    None | Some(Val::ChartCandle) => self.options.candle,
                    Some(Val::Expr(Expr::Text(code))) => {
                        super::larger::candle(&code, self.options.candle)?
                    }
                    Some(_) => return Err("its candle size changes".to_owned()),
                };
                num(match candle {
                    CandleSize::Minutes(minutes) => 60.0 * f64::from(minutes),
                    CandleSize::Day => 86_400.0,
                    CandleSize::Week => 604_800.0,
                    // As long as Pine's own month.
                    CandleSize::Months(months) => 2_628_003.0 * f64::from(months),
                })
            }
            "strategy.opentrades.entry_price" => {
                self.one_trade(args)?;
                name("entry_price")
            }
            "strategy.opentrades.profit" => {
                self.one_trade(args)?;
                name("open_profit")
            }
            "strategy.closedtrades.profit" => {
                self.last_trade(args)?;
                name("last_profit")
            }
            "strategy.closedtrades.exit_bar_index" => {
                self.last_trade(args)?;
                sub(name("candle_number"), name("candles_since_exit"))
            }
            "ticker.heikinashi" => {
                let mut given = self.given(&word, args, &["symbol"])?;
                return match given.need("symbol")? {
                    Val::ChartInstrument => Ok(Val::HeikinAshi),
                    _ => Err(ANOTHER.to_owned()),
                };
            }
            "color.new" if args.len() == 2 => {
                let mut given = self.given(&word, args, &["color", "transp"])?;
                let (of, clear) = (given.need("color")?, given.need("transp")?);
                return Ok(match (of, clear) {
                    (Val::Expr(Expr::Number(of)), Val::Expr(Expr::Number(clear))) => {
                        super::words::colour(of % f64::from(1_u32 << 24), clear).into()
                    }
                    _ => Val::Style,
                });
            }
            word if names::is_drawing(word) || word.starts_with("color.") => {
                return Ok(Val::Style);
            }
            word if word.starts_with("request.") => {
                return Err(format!("{word} asks for data the strategy can't read"));
            }
            word => return Err(self.unknown(word)),
        };
        Ok(expr.into())
    }

    /// Checks that a question about an open trade can only mean the one.
    fn one_trade(&self, args: &[CallArg]) -> Read<()> {
        if self.file.exits.open_entries > 1 || args.len() != 1 {
            return Err("it asks about one of several open entries".to_owned());
        }
        Ok(())
    }

    /// Checks that a question about a closed trade means the last one.
    fn last_trade(&mut self, args: &[CallArg]) -> Read<()> {
        let mut given = self.given("strategy.closedtrades", args, &["trade_num"])?;
        let which = given.need("trade_num")?;
        if self.expr(which)? == sub(name("closed_trades"), num(1.0)) {
            Ok(())
        } else {
            Err("it asks about a trade other than the last closed trade".to_owned())
        }
    }

    /// Whether a value is always a whole number.
    pub fn is_whole(&self, expr: &Expr) -> bool {
        use flinttrade_strategy::file::SettingKind;
        match expr {
            Expr::Number(number) => number.fract() == 0.0,
            Expr::Minus(inner) => self.is_whole(inner),
            Expr::Name(name) => {
                matches!(
                    name.as_str(),
                    "candle_number" | "hour" | "minute" | "position"
                ) || self.file.settings.iter().any(|setting| {
                    setting.name == *name && matches!(setting.kind, SettingKind::Whole { .. })
                })
            }
            Expr::Math { op, left, right } => {
                *op != MathOp::Divide && self.is_whole(left) && self.is_whole(right)
            }
            Expr::Call { name, .. } => matches!(name.as_str(), "floor" | "ceil" | "round"),
            Expr::Choose {
                then, otherwise, ..
            } => self.is_whole(then) && self.is_whole(otherwise),
            _ => false,
        }
    }

    /// Whether the value is there on every candle, even the first.
    pub fn is_always_known(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Number(_) => true,
            Expr::Name(name) => {
                matches!(name.as_str(), "open" | "high" | "low" | "close")
                    || self
                        .file
                        .settings
                        .iter()
                        .any(|setting| setting.name == *name)
                    || self.file.calculations.iter().any(|calculation| {
                        calculation.name == *name && self.is_always_known(&calculation.value)
                    })
            }
            Expr::Minus(inner) => self.is_always_known(inner),
            Expr::Math { op, left, right } => {
                self.is_always_known(left)
                    && match op {
                        MathOp::Divide | MathOp::Remainder => {
                            matches!(**right, Expr::Number(number) if number != 0.0)
                        }
                        _ => self.is_always_known(right),
                    }
            }
            Expr::Call { name, inputs } => {
                matches!(
                    name.as_str(),
                    "abs" | "min" | "max" | "floor" | "ceil" | "round"
                ) && inputs.iter().all(|input| self.is_always_known(input))
            }
            _ => false,
        }
    }

    /// Prices of the chart's own candles and larger ones can be read, and of
    /// another instrument.
    fn security(&mut self, args: &[CallArg]) -> Read<Val> {
        let inputs = [
            "symbol",
            "timeframe",
            "expression",
            "gaps",
            "lookahead",
            "ignore_invalid_symbol",
            "currency",
            "calc_bars_count",
        ];
        let given = by_name("request.security", args, &inputs)?;
        let input = |name| given.iter().find(|(n, _)| *n == name).and_then(|(_, v)| *v);
        let (Some(symbol), Some(frame), Some(expression)) =
            (input("symbol"), input("timeframe"), input("expression"))
        else {
            return Err("request.security is missing an input".to_owned());
        };
        let own = |text: &str| Val::Expr(Expr::Text(text.to_owned()));
        let symbol = self.value(symbol)?;
        let on_heikin_ashi = symbol == Val::HeikinAshi;
        let of = match &symbol {
            Val::HeikinAshi | Val::ChartInstrument => None,
            _ if symbol == own("") => None,
            Val::Expr(Expr::Text(name)) => Some(crate::symbols::named(name)?),
            _ => return Err("which instrument it reads changes".to_owned()),
        };
        let frame = self.value(frame)?;
        let code = match &frame {
            Val::ChartCandle => String::new(),
            Val::Expr(Expr::Text(code)) => code.clone(),
            Val::Expr(Expr::Name(setting)) => {
                let choice = |s: &&Setting| s.name == *setting;
                let found = self.file.settings.iter().find(choice).map(|s| &s.kind);
                let Some(SettingKind::Choice { value, .. }) = found else {
                    return Err("its candle size changes".to_owned());
                };
                let code = value.clone();
                self.spent.insert(setting.clone());
                self.note(format!(
                    "its candle size stays {code}; it can be changed in the code, not as a setting"
                ));
                code
            }
            _ => return Err("its candle size changes".to_owned()),
        };
        let is_own = code.is_empty() || self.is_chart_candle(&code);
        if is_own && of.is_none() {
            let value = self.value(expression)?;
            return if on_heikin_ashi {
                self.on_heikin_ashi(value)
            } else {
                Ok(value)
            };
        }
        let candle = if is_own {
            self.options.candle
        } else {
            larger::candle(&code, self.options.candle)?
        };
        let gaps = input("gaps").map(is_on);
        if gaps.unwrap_or(Some(false)) != Some(false) {
            return Err("it leaves gaps between larger candles (gaps)".to_owned());
        }
        // Until version 3 it looked ahead unless told not to.
        let ahead = match input("lookahead") {
            Some(ahead) => is_on(ahead).ok_or("whether it looks ahead changes")?,
            None => self.version < 3,
        };
        // A candle of the chart's own size ends with the chart's.
        let ahead = ahead && !is_own;
        let mut value = self.value(expression)?;
        if on_heikin_ashi {
            value = self.on_heikin_ashi(value)?;
        }
        self.on_larger(value, candle, of.as_ref(), ahead)
    }

    fn math_call(&mut self, word: &str, function: &str, args: &[CallArg]) -> Read<Expr> {
        let same = match function {
            "abs" | "sign" | "sqrt" | "log" | "exp" | "floor" | "ceil" | "sin" | "cos" | "tan"
            | "asin" | "acos" | "atan" => Some(function),
            _ => None,
        };
        if let Some(name) = same {
            let input = match name {
                "sin" | "cos" | "tan" | "asin" | "acos" | "atan" => "angle",
                _ => "number",
            };
            let mut given = self.given(word, args, &[input])?;
            let number = given.need(input)?;
            return Ok(call(name, [self.expr(number)?]));
        }
        match function {
            "max" | "min" | "avg" => {
                let mut values = Vec::new();
                for arg in args {
                    values.push(self.number(&arg.value)?);
                }
                #[allow(clippy::cast_precision_loss)] // a call has few inputs
                let count = num(values.len() as f64);
                let join = |a, b| {
                    if function == "avg" {
                        add(a, b)
                    } else {
                        call(function, [a, b])
                    }
                };
                let joined = values.into_iter().reduce(join);
                let joined = joined.ok_or_else(|| format!("{word} is given nothing"))?;
                Ok(if function == "avg" {
                    div(joined, count)
                } else {
                    joined
                })
            }
            "pow" => {
                let mut given = self.given(word, args, &["base", "exponent"])?;
                let (base, by) = (given.need("base")?, given.need("exponent")?);
                Ok(call("power", [self.expr(base)?, self.expr(by)?]))
            }
            "log10" => {
                let mut given = self.given(word, args, &["number"])?;
                let number = given.need("number")?;
                let log = call("log", [self.expr(number)?]);
                Ok(div(log, num(std::f64::consts::LN_10)))
            }
            "round" => {
                let mut given = self.given(word, args, &["number", "precision"])?;
                let number = given.need("number")?;
                let number = self.expr(number)?;
                Ok(match given.take("precision") {
                    None => call("round", [number]),
                    Some(places) => {
                        let places = self.expr(places)?;
                        let scale = match places {
                            Expr::Number(places) => num(10_f64.powf(places)),
                            places => call("power", [num(10.0), places]),
                        };
                        div(call("round", [mul(number, scale.clone())]), scale)
                    }
                })
            }
            "round_to_mintick" => {
                let mut given = self.given(word, args, &["number"])?;
                let number = given.need("number")?;
                let number = self.expr(number)?;
                let tick = self.tick()?;
                Ok(mul(call("round", [div(number, tick.clone())]), tick))
            }
            "sum" => {
                let mut given = self.given(word, args, &["source", "length"])?;
                self.over_candles(word);
                let source = self.source(&mut given, "source")?;
                let length = self.fixed(&mut given, "length", None)?;
                Ok(call("total", [source, length]))
            }
            _ => Err(format!("FlintTrade has no {word}")),
        }
    }

    #[allow(clippy::too_many_lines)] // one arm for each of Pine's words
    fn ta(&mut self, word: &str, calculation: &str, args: &[CallArg]) -> Read<Val> {
        self.over_candles(word);
        // The words that take a source and a length and mean the same here.
        if let "sma" | "ema" | "rma" | "wma" | "rsi" = calculation {
            let mut given = self.given(word, args, &["source", "length"])?;
            let source = self.source(&mut given, "source")?;
            let length = self.fixed(&mut given, "length", None)?;
            return Ok(call(calculation, [source, length]).into());
        }
        let expr = match calculation {
            "highest" | "lowest" | "highestbars" | "lowestbars" => {
                // The source may be left out.
                let mut given = if args.len() == 1 {
                    self.given(word, args, &["length"])?
                } else {
                    self.given(word, args, &["source", "length"])?
                };
                let length = self.fixed(&mut given, "length", None)?;
                let source = if args.len() == 1 {
                    name(if calculation.starts_with("highest") {
                        "high"
                    } else {
                        "low"
                    })
                } else {
                    self.source(&mut given, "source")?
                };
                match calculation {
                    // Pine counts back, below zero.
                    "highestbars" => {
                        Expr::Minus(Box::new(call("candles_since_highest", [source, length])))
                    }
                    "lowestbars" => {
                        Expr::Minus(Box::new(call("candles_since_lowest", [source, length])))
                    }
                    _ => call(calculation, [source, length]),
                }
            }
            "crossover" | "crossunder" | "cross" => {
                let mut given = self.given(word, args, &["source1", "source2"])?;
                let (a, b) = (given.need("source1")?, given.need("source2")?);
                let to = match calculation {
                    "crossover" => "crosses_above",
                    "crossunder" => "crosses_below",
                    _ => "crosses",
                };
                let (a, b) = (self.expr(a)?, self.expr(b)?);
                call(to, [self.settle(a)?, self.settle(b)?])
            }
            "change" | "mom" => {
                let mut given = self.given(word, args, &["source", "length"])?;
                let source = given.need("source")?;
                let length = self.fixed(&mut given, "length", Some(1.0))?;
                match source {
                    Val::Start(unit, false) if length == num(1.0) => {
                        return Ok(Val::Flag(words::started(unit)));
                    }
                    source => {
                        let source = self.expr(source)?;
                        let source = self.settle(source)?;
                        if self.kind(&source) == Kind::Truth {
                            compare(CompareOp::NotEqual, source.clone(), past(source, length))
                        } else if length == num(1.0) {
                            call("change", [source])
                        } else {
                            call("change", [source, length])
                        }
                    }
                }
            }
            "roc" => {
                let mut given = self.given(word, args, &["source", "length"])?;
                let source = given.need("source")?;
                let source = self.expr(source)?;
                let length = self.fixed(&mut given, "length", None)?;
                let change = call("change", [source.clone(), length.clone()]);
                div(mul(num(100.0), change), past(source, length))
            }
            "rising" | "falling" => {
                let mut given = self.given(word, args, &["source", "length"])?;
                let source = self.source(&mut given, "source")?;
                let length = self.fixed(&mut given, "length", None)?;
                if calculation == "rising" {
                    let highest = call("highest", [source.clone(), length]);
                    above(source, value::before(highest))
                } else {
                    let lowest = call("lowest", [source.clone(), length]);
                    below(source, value::before(lowest))
                }
            }
            "atr" => {
                let mut given = self.given(word, args, &["length"])?;
                call("atr", [self.fixed(&mut given, "length", None)?])
            }
            "tr" => {
                let mut given = self.given(word, args, &["handle_na"])?;
                let first = given.take("handle_na") == Some(Expr::Truth(true).into());
                self.true_range(first)
            }
            "macd" => {
                let inputs = ["source", "fastlen", "slowlen", "siglen"];
                let mut given = self.given(word, args, &inputs)?;
                let mut all = vec![self.source(&mut given, "source")?];
                for input in &inputs[1..] {
                    all.push(self.fixed(&mut given, input, None)?);
                }
                return Ok(Val::Tuple(
                    ["macd", "macd_signal", "macd_histogram"]
                        .map(|line| call(line, all.clone()).into())
                        .to_vec(),
                ));
            }
            "bb" | "bbw" => {
                let mut given = self.given(word, args, &["series", "length", "mult"])?;
                let all = [
                    self.source(&mut given, "series")?,
                    self.fixed(&mut given, "length", None)?,
                    self.fixed(&mut given, "mult", None)?,
                ];
                let [middle, upper, lower] =
                    ["bollinger_middle", "bollinger_upper", "bollinger_lower"]
                        .map(|line| call(line, all.clone()));
                if calculation == "bb" {
                    return Ok(Val::Tuple([middle, upper, lower].map(Val::from).to_vec()));
                }
                mul(div(sub(upper, lower), middle), num(100.0))
            }
            "stdev" | "variance" => {
                let mut given = self.given(word, args, &["source", "length", "biased"])?;
                let is_whole = match given.take("biased") {
                    None | Some(Val::Expr(Expr::Truth(true))) => true,
                    Some(Val::Expr(Expr::Truth(false))) => false,
                    Some(_) => return Err(format!("{word} is asked for in a way that changes")),
                };
                let source = self.source(&mut given, "source")?;
                let length = self.fixed(&mut given, "length", None)?;
                let spread = deviation(source, length.clone());
                // Of a sample, it divides by one less than the length.
                let more = div(length.clone(), sub(length, num(1.0)));
                match (calculation, is_whole) {
                    ("stdev", true) => spread,
                    ("stdev", false) => mul(spread, call("sqrt", [more])),
                    (_, true) => call("power", [spread, num(2.0)]),
                    (_, false) => mul(call("power", [spread, num(2.0)]), more),
                }
            }
            "kc" | "kcw" => {
                let inputs = ["series", "length", "mult", "useTrueRange"];
                let mut given = self.given(word, args, &inputs)?;
                let source = self.source(&mut given, "series")?;
                let length = self.fixed(&mut given, "length", None)?;
                let mult = self.fixed(&mut given, "mult", None)?;
                let range = match given.take("useTrueRange") {
                    None | Some(Val::Expr(Expr::Truth(true))) => self.true_range(false),
                    Some(Val::Expr(Expr::Truth(false))) => sub(name("high"), name("low")),
                    Some(_) => return Err(format!("{word} is asked for in a way that changes")),
                };
                let middle = call("ema", [source, length.clone()]);
                let width = mul(call("ema", [range, length]), mult);
                if calculation == "kcw" {
                    return Ok(div(mul(num(2.0), width), middle).into());
                }
                return Ok(Val::Tuple(vec![
                    middle.clone().into(),
                    add(middle.clone(), width.clone()).into(),
                    sub(middle, width).into(),
                ]));
            }
            "dmi" => {
                let mut given = self.given(word, args, &["diLength", "adxSmoothing"])?;
                let length = self.fixed(&mut given, "diLength", None)?;
                let smoothing = self.fixed(&mut given, "adxSmoothing", None)?;
                let [up, down, usual] =
                    ["plus_di", "minus_di", "adx"].map(|line| call(line, [length.clone()]));
                let strength = if smoothing == length {
                    usual
                } else {
                    let up = self.helper("plus_di_line", up.clone());
                    let down = self.helper("minus_di_line", down.clone());
                    let sum = add(up.clone(), down.clone());
                    let sum = choose(value::equal(sum.clone(), num(0.0)), num(1.0), sum);
                    let apart = div(call("abs", [sub(up, down)]), sum);
                    mul(num(100.0), call("rma", [apart, smoothing]))
                };
                return Ok(Val::Tuple([up, down, strength].map(Val::from).to_vec()));
            }
            "supertrend" => {
                let mut given = self.given(word, args, &["factor", "atrPeriod"])?;
                let factor = self.fixed(&mut given, "factor", None)?;
                let period = self.fixed(&mut given, "atrPeriod", None)?;
                let all = [period, factor, num(1.0)];
                // Pine writes up as -1, and down as 1 from the first candle.
                let way = choose(
                    call("supertrend_up", all.clone()),
                    value::negative(-1.0),
                    num(1.0),
                );
                let way = self.helper("supertrend_way", way);
                return Ok(Val::Tuple(vec![call("supertrend", all).into(), way.into()]));
            }
            "stoch" => {
                let mut given = self.given(word, args, &["source", "high", "low", "length"])?;
                let source = self.source(&mut given, "source")?;
                let high = self.source(&mut given, "high")?;
                let low = self.source(&mut given, "low")?;
                let length = self.fixed(&mut given, "length", None)?;
                let top = call("highest", [high, length.clone()]);
                let bottom = call("lowest", [low, length]);
                let place = div(sub(source, bottom.clone()), sub(top, bottom));
                mul(num(100.0), place)
            }
            "wpr" => {
                let mut given = self.given(word, args, &["length"])?;
                let length = self.fixed(&mut given, "length", None)?;
                let top = call("highest", [name("high"), length.clone()]);
                let bottom = call("lowest", [name("low"), length]);
                let place = div(sub(name("close"), top.clone()), sub(top, bottom));
                mul(num(100.0), place)
            }
            "sar" => {
                let mut given = self.given(word, args, &["start", "inc", "max"])?;
                let start = self.fixed(&mut given, "start", None)?;
                let step = self.fixed(&mut given, "inc", None)?;
                let max = self.fixed(&mut given, "max", None)?;
                call("sar", [step, max, start])
            }
            "vwap" => {
                let mut given = self.given(word, args, &["source", "anchor", "stdev_mult"])?;
                let source = given.take("source");
                let anchor = given.take("anchor");
                if given.take("stdev_mult").is_some() {
                    return Err("FlintTrade has no bands around VWAP yet".to_owned());
                }
                if anchor.is_some_and(|anchor| anchor != words::started(value::Unit::Day).into()) {
                    return Err("FlintTrade's VWAP starts again each day".to_owned());
                }
                let usual = self.value(&Pine::Ident(pinewasm_syntax::ast::Ident {
                    name: "hlc3".to_owned(),
                    span: pinewasm_span::Span::dummy(),
                }))?;
                match source {
                    Some(source) if source != usual => {
                        let source = self.expr(source)?;
                        let traded = call("total_today", [mul(source, name("volume"))]);
                        div(traded, call("total_today", [name("volume")]))
                    }
                    _ => call("vwap", []),
                }
            }
            "barssince" => {
                let mut given = self.given(word, args, &["condition"])?;
                let when = given.need("condition")?;
                let when = self.truth(when)?;
                call("candles_since", [when])
            }
            "valuewhen" => {
                let mut given = self.given(word, args, &["condition", "source", "occurrence"])?;
                let when = given.need("condition")?;
                let when = self.truth(when)?;
                let source = self.source(&mut given, "source")?;
                let back = self.fixed(&mut given, "occurrence", Some(0.0))?;
                let mut found = call("value_when", [when.clone(), source]);
                // One time further back is what was remembered just before
                // the last one.
                let times = match back {
                    Expr::Number(back) if (0.0..=20.0).contains(&back) => back,
                    _ => return Err("how many times back it looks can't be a setting".to_owned()),
                };
                let mut done = 0.0;
                while done < times {
                    let when = self.helper("happened", when.clone());
                    found = self.helper("last_value", found);
                    found = call("value_when", [when, value::before(found)]);
                    done += 1.0;
                }
                found
            }
            "hma" => {
                let mut given = self.given(word, args, &["source", "length"])?;
                let source = self.source(&mut given, "source")?;
                let length = self.fixed(&mut given, "length", None)?;
                let half = call("floor", [div(length.clone(), num(2.0))]);
                let root = call("floor", [call("sqrt", [length.clone()])]);
                let ahead = mul(num(2.0), call("wma", [source.clone(), half]));
                let line = sub(ahead, call("wma", [source, length]));
                call("wma", [line, root])
            }
            "vwma" => {
                let mut given = self.given(word, args, &["source", "length"])?;
                let source = self.source(&mut given, "source")?;
                let length = self.fixed(&mut given, "length", None)?;
                div(
                    call("sma", [mul(source, name("volume")), length.clone()]),
                    call("sma", [name("volume"), length]),
                )
            }
            "swma" => {
                let mut given = self.given(word, args, &["source"])?;
                let source = given.need("source")?;
                let source = self.expr(source)?;
                let at = |back: f64, weight: f64| {
                    let then = if back == 0.0 {
                        source.clone()
                    } else {
                        past(source.clone(), num(back))
                    };
                    mul(then, num(weight))
                };
                let sum = add(
                    add(add(at(3.0, 1.0), at(2.0, 2.0)), at(1.0, 2.0)),
                    at(0.0, 1.0),
                );
                div(sum, num(6.0))
            }
            "linreg" => {
                // The end of a least-squares line is three times the weighted
                // average less twice the simple one.
                let mut given = self.given(word, args, &["source", "length", "offset"])?;
                let source = self.source(&mut given, "source")?;
                let length = self.fixed(&mut given, "length", None)?;
                let offset = self.fixed(&mut given, "offset", Some(0.0))?;
                let weighted = call("wma", [source.clone(), length.clone()]);
                let simple = call("sma", [source, length.clone()]);
                let end = sub(
                    mul(num(3.0), weighted.clone()),
                    mul(num(2.0), simple.clone()),
                );
                if offset == num(0.0) {
                    end
                } else {
                    let slope = div(mul(num(6.0), sub(weighted, simple)), sub(length, num(1.0)));
                    sub(end, mul(offset, slope))
                }
            }
            "range" => {
                let mut given = self.given(word, args, &["source", "length"])?;
                let source = self.source(&mut given, "source")?;
                let length = self.fixed(&mut given, "length", None)?;
                sub(
                    call("highest", [source.clone(), length.clone()]),
                    call("lowest", [source, length]),
                )
            }
            "mfi" | "cmo" => {
                let input = if calculation == "mfi" {
                    "series"
                } else {
                    "source"
                };
                let mut given = self.given(word, args, &[input, "length"])?;
                let source = self.source(&mut given, input)?;
                let length = self.fixed(&mut given, "length", None)?;
                let change = call("change", [source.clone()]);
                if calculation == "cmo" {
                    let sum = |of| call("total", [of, length.clone()]);
                    let rise = sum(call("max", [change.clone(), num(0.0)]));
                    let fall = sum(call("max", [Expr::Minus(Box::new(change)), num(0.0)]));
                    let rise = self.helper("cmo_up", rise);
                    let fall = self.helper("cmo_down", fall);
                    div(
                        mul(num(100.0), sub(rise.clone(), fall.clone())),
                        add(rise, fall),
                    )
                } else {
                    let flow = mul(source, name("volume"));
                    let mut sum = |op, wanted| {
                        let part = choose(
                            compare(op, change.clone(), num(0.0)),
                            num(0.0),
                            flow.clone(),
                        );
                        self.helper(wanted, call("total", [part, length.clone()]))
                    };
                    let rise = sum(CompareOp::AtMost, "mfi_up");
                    let fall = sum(CompareOp::AtLeast, "mfi_down");
                    let ratio = add(num(1.0), div(rise.clone(), fall.clone()));
                    let usual = sub(num(100.0), div(num(100.0), ratio));
                    let only_up = value::both(value::equal(fall, num(0.0)), above(rise, num(0.0)));
                    choose(only_up, num(100.0), usual)
                }
            }
            "cum" => {
                let mut given = self.given(word, args, &["source"])?;
                call("total_so_far", [self.source(&mut given, "source")?])
            }
            "dev" | "percentrank" | "median" | "cog" | "cci" => {
                let mut given = self.given(word, args, &["source", "length"])?;
                let source = self.source(&mut given, "source")?;
                let length = self.fixed(&mut given, "length", None)?;
                let both = [source.clone(), length.clone()];
                match calculation {
                    "dev" => call("mean_deviation", both),
                    "percentrank" => call("percent_rank", both),
                    "median" => call("percentile", [source, length, num(50.0)]),
                    "cci" => {
                        let apart = sub(source, call("sma", both.clone()));
                        div(apart, mul(num(0.015), call("mean_deviation", both)))
                    }
                    // The newest counts once and the oldest `length` times:
                    // the weights of a weighted average the other way round.
                    _ => {
                        let twice = mul(num(2.0), call("sma", both.clone()));
                        let place = sub(div(call("wma", both), twice), num(1.0));
                        mul(add(length, num(1.0)), place)
                    }
                }
            }
            "percentile_linear_interpolation" | "percentile_nearest_rank" => {
                let mut given = self.given(word, args, &["source", "length", "percentage"])?;
                let source = self.source(&mut given, "source")?;
                let length = self.fixed(&mut given, "length", None)?;
                let mut percent = self.fixed(&mut given, "percentage", None)?;
                if calculation == "percentile_nearest_rank" {
                    // The place of a value of the window, as a percent.
                    let place = mul(div(percent, num(100.0)), length.clone());
                    let place = call("max", [call("ceil", [place]), num(1.0)]);
                    let of = sub(length.clone(), num(1.0));
                    percent = mul(div(sub(place, num(1.0)), of), num(100.0));
                }
                call("percentile", [source, length, percent])
            }
            "alma" => {
                let inputs = ["series", "length", "offset", "sigma", "floor"];
                let mut given = self.given(word, args, &inputs)?;
                let source = self.source(&mut given, "series")?;
                let length = self.fixed(&mut given, "length", None)?;
                let mut offset = self.fixed(&mut given, "offset", None)?;
                let sigma = self.fixed(&mut given, "sigma", None)?;
                match given.take("floor") {
                    None | Some(Val::Expr(Expr::Truth(false))) => {}
                    Some(Val::Expr(Expr::Truth(true))) => {
                        let last = sub(length.clone(), num(1.0));
                        offset = div(call("floor", [mul(offset, last.clone())]), last);
                    }
                    Some(_) => return Err(format!("{word} is asked for in a way that changes")),
                }
                call("alma", [source, length, offset, sigma])
            }
            "tsi" => {
                let inputs = ["source", "short_length", "long_length"];
                let mut given = self.given(word, args, &inputs)?;
                let source = self.source(&mut given, "source")?;
                let short = self.fixed(&mut given, "short_length", None)?;
                let long = self.fixed(&mut given, "long_length", None)?;
                let change = call("change", [source]);
                let smooth = |of| call("ema", [call("ema", [of, long.clone()]), short.clone()]);
                div(smooth(change.clone()), smooth(call("abs", [change])))
            }
            "correlation" => {
                let mut given = self.given(word, args, &["source1", "source2", "length"])?;
                let a = self.source(&mut given, "source1")?;
                let b = self.source(&mut given, "source2")?;
                let length = self.fixed(&mut given, "length", None)?;
                let average = |of| call("sma", [of, length.clone()]);
                let together = sub(
                    average(mul(a.clone(), b.clone())),
                    mul(average(a.clone()), average(b.clone())),
                );
                let spread = mul(deviation(a, length.clone()), deviation(b, length));
                div(together, spread)
            }
            "pivothigh" | "pivotlow" => self.pivot(word, calculation == "pivothigh", args)?,
            _ => return Err(format!("FlintTrade has no {word} yet")),
        };
        Ok(expr.into())
    }

    /// A high or low with none beyond it on either side, known some candles
    /// later. Of equal ones the latest counts.
    fn pivot(&mut self, word: &str, is_high: bool, args: &[CallArg]) -> Read<Expr> {
        let mut given = if args.len() == 2 {
            self.given(word, args, &["leftbars", "rightbars"])?
        } else {
            self.given(word, args, &["source", "leftbars", "rightbars"])?
        };
        let source = if args.len() == 2 {
            name(if is_high { "high" } else { "low" })
        } else {
            self.source(&mut given, "source")?
        };
        let left = self.fixed(&mut given, "leftbars", None)?;
        let right = self.fixed(&mut given, "rightbars", None)?;
        let extreme = if is_high { "highest" } else { "lowest" };
        let whole = add(add(left, right.clone()), num(1.0));
        let turn = self.helper("turn", past(source.clone(), right.clone()));
        let beyond = call(extreme, [source.clone(), whole]);
        let since = call(extreme, [source, right]);
        let clear = if is_high {
            above(turn.clone(), since)
        } else {
            below(turn.clone(), since)
        };
        let is_turn = value::both(value::equal(turn.clone(), beyond), clear);
        Ok(choose(is_turn, turn, Expr::Missing))
    }

    /// Opens a function's own scope, with its inputs in it.
    fn enter<T>(
        &mut self,
        function: &FuncDef,
        args: &[CallArg],
        work: impl FnOnce(&mut Self) -> Read<T>,
    ) -> Read<T> {
        let called = &function.name.name;
        if self.calls >= MOST_CALLS {
            return Err(format!("{called} calls itself"));
        }
        if args.len() > function.params.len() {
            return Err(format!("{called} is given too many inputs"));
        }
        if self.twice.contains(called) {
            return Err(format!("the script has several functions called {called}"));
        }
        let changes = self.live.is_changing(called);
        let read = std::mem::take(&mut self.reads);
        let mut scope = std::collections::HashMap::new();
        for (index, param) in function.params.iter().enumerate() {
            let named = |arg: &&CallArg| {
                arg.name
                    .as_ref()
                    .is_some_and(|name| name.name == param.name.name)
            };
            let given = args
                .iter()
                .find(named)
                .or_else(|| args.get(index).filter(|arg| arg.name.is_none()))
                .map(|arg| &arg.value)
                .or(param.default.as_ref())
                .ok_or_else(|| format!("{called} is missing its {}", param.name.name))?;
            let own = param.ty.as_ref().and_then(|ty| match &ty.kind {
                FieldTypeKind::Named(own) => Some(own),
                _ => None,
            });
            let mut value = self.typed(given, own)?;
            if changes {
                value = self.hold(value, &param.name.name)?;
            }
            scope.insert(param.name.name.clone(), Bound::Value(value));
        }
        let outer = std::mem::replace(&mut self.base, self.scopes.len());
        let depth = self.scopes.len();
        self.scopes.push(scope);
        self.calls += 1;
        let pending = self.pending.clone();
        self.pending.extend(read.iter().cloned());
        let done = work(self);
        self.pending = pending;
        self.reads.extend(read);
        self.calls -= 1;
        self.scopes.truncate(depth);
        self.base = outer;
        done
    }

    /// The value of a function of the script's own.
    fn call_own(&mut self, function: &FuncDef, args: &[CallArg]) -> Read<Val> {
        if self.live.ordering.contains(&function.name.name) {
            return Err("it takes a value from a function that places orders".to_owned());
        }
        let keeps = keeps(function, &self.text.text);
        let steps = self.live.is_changing(&function.name.name)
            || function.body.iter().any(super::loops::is_open_ended);
        if !keeps && !steps {
            return self.enter(function, args, |reader| reader.body(&function.body));
        }
        let called = &function.name.name;
        // One that only reads may as well be worked out every time.
        let is_reached = self.conditions <= self.standing && self.turns == 0;
        if !is_reached && (keeps || self.live.is_changing(called)) {
            return Err(if keeps {
                format!(
                    "{called} keeps a value from candle to candle, and is called only on some candles"
                )
            } else {
                format!("{called} is called in a part of a value Pine does not always work out")
            });
        }
        if keeps && self.conditions > 0 && looks_back(&function.body, &self.text.text) {
            return Err(format!(
                "{called} reads its own earlier values, and is called only on some candles"
            ));
        }
        self.enter(function, args, |reader| {
            let Some((last, others)) = function.body.split_last() else {
                return Err(format!("{called} is empty"));
            };
            let mut steps = Block::default();
            // What its inputs need comes before all of it.
            let inputs = std::mem::take(&mut reader.before);
            for statement in others {
                reader.statement(statement, &mut steps, 1);
            }
            // The last line is what the function gives.
            let gives = match last {
                Stmt::Expr { expr, .. } => reader.value(expr),
                Stmt::Assign { name, .. } | Stmt::Reassign { name, .. } => {
                    reader.statement(last, &mut steps, 1);
                    reader.value(&Pine::Ident(name.clone()))
                }
                _ => Err(format!("{called} ends with a block, not with a value")),
            };
            if let Some(reason) = reader.broken.take() {
                return Err(reason);
            }
            // Functions called by the last line come after the lines above it.
            let inner = std::mem::replace(&mut reader.before, inputs);
            let at = reader.before.steps.len();
            reader.before.put_before(at, steps);
            let at = reader.before.steps.len();
            reader.before.put_before(at, inner);
            gives
        })
    }

    /// Writes out a function that places orders.
    pub fn call_steps(
        &mut self,
        function: &FuncDef,
        args: &[CallArg],
        out: &mut Block,
        depth: u32,
    ) -> Read<()> {
        self.enter(function, args, |reader| {
            for statement in &function.body {
                reader.statement(statement, out, depth);
            }
            match reader.broken.take() {
                Some(reason) => Err(reason),
                None => Ok(()),
            }
        })
    }
}

/// A method's inputs with what it was called on in front.
pub fn with_receiver(receiver: &Pine, args: &[CallArg]) -> Vec<CallArg> {
    let first = CallArg {
        name: None,
        value: receiver.clone(),
        span: receiver.span(),
    };
    std::iter::once(first).chain(args.iter().cloned()).collect()
}

/// Whether a function keeps a value from one candle to the next: a `var`, or
/// a value it changes and reads from an earlier candle.
fn keeps(function: &FuncDef, source: &str) -> bool {
    fn has_var(statements: &[Stmt]) -> bool {
        statements.iter().any(|statement| {
            let mut found = matches!(
                statement,
                Stmt::Assign { is_var, is_varip, .. } if *is_var || *is_varip
            );
            super::live::each_block(statement, &mut |block| found |= has_var(block));
            found
        })
    }
    has_var(&function.body) || looks_back(&function.body, source)
}

/// Whether statements change a value after, or while, reading what it was on
/// an earlier candle.
fn looks_back(statements: &[Stmt], source: &str) -> bool {
    let mut last_change = HashMap::new();
    for statement in statements {
        let end = statement.span().end;
        statement.for_each_reassigned_name(&mut |name| {
            last_change.insert(name.name.clone(), end);
        });
    }
    let mut found = false;
    for statement in statements {
        statement.for_each_read_ident(&mut |word| {
            let after = usize::try_from(word.span.end).unwrap_or(usize::MAX);
            let mut rest = source.get(after..).unwrap_or("").trim_start().chars();
            // `x[1]`, or `(x + y)[1]`, which is looked at less closely.
            let reads_past = match rest.next() {
                Some('[') => true,
                Some(')') => rest.next() == Some('['),
                _ => false,
            };
            let changes = last_change.get(&word.name);
            found |= reads_past && changes.is_some_and(|end| word.span.start < *end);
        });
    }
    found
}

/// The standard deviation of the last few values.
fn deviation(source: Expr, length: Expr) -> Expr {
    let all = [source, length, num(1.0)];
    sub(
        call("bollinger_upper", all.clone()),
        call("bollinger_middle", all),
    )
}

/// Whether `barmerge.gaps_on` or `barmerge.lookahead_on`, or the yes and no
/// older scripts write, says yes.
fn is_on(value: &Pine) -> Option<bool> {
    match value {
        Pine::Bool { value, .. } => Some(*value),
        Pine::Ident(word) => match word.name.as_str() {
            "barmerge.gaps_on" | "barmerge.lookahead_on" => Some(true),
            "barmerge.gaps_off" | "barmerge.lookahead_off" => Some(false),
            _ => None,
        },
        _ => None,
    }
}
