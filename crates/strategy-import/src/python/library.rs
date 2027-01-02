//! The words of Python's libraries: what each call gives or does.

use flinttrade_core::Decimal;
use flinttrade_strategy::file::{CompareOp, Expr, FillTime, Level, Protection, Side};

use super::eval::is_line;
use super::indicators::{self, Indicator};
use super::orders::{Amount, Ask};
use super::value::{Fill, Read, Val, ago, all, any, deviation, minus, not, now, pick, plain};
use super::{Library, Phase, Reader};
use crate::pine::value::{above, add, call, compare, div, mul, name, num, sub};
use flinttrade_strategy::words::Kind;

type Named<'a> = Vec<(String, Val<'a>)>;

const NO_FILE: &str = "it is made from a file or a download; FlintTrade brings its own prices";

fn take<'a>(named: &mut Named<'a>, own: &str) -> Option<Val<'a>> {
    let at = named.iter().position(|(name, _)| name == own)?;
    Some(named.remove(at).1)
}

/// Every order a strategy can call on itself.
pub fn is_order(own: &str) -> bool {
    matches!(
        own,
        "buy"
            | "sell"
            | "close"
            | "cancel"
            | "buy_bracket"
            | "sell_bracket"
            | "order_target_size"
            | "order_target_value"
            | "order_target_percent"
    )
}

/// Whether a function of another file loads prices, by its name:
/// `fetch_backtest_data`, `get_ohlcv`.
fn loads_prices(own: &str) -> bool {
    const LOADS: &[&str] = &["get", "load", "fetch", "download", "read", "import"];
    const PRICES: &[&str] = &[
        "data",
        "history",
        "historical",
        "ohlc",
        "ohlcv",
        "prices",
        "candles",
        "bars",
        "klines",
    ];
    let word = own.to_ascii_lowercase();
    let mut parts = word.split('_').filter(|part| !part.is_empty());
    parts.next().is_some_and(|first| LOADS.contains(&first))
        && parts.any(|part| PRICES.contains(&part))
}

impl<'a> Reader<'a> {
    /// A call of a library's own word.
    pub fn library(&mut self, path: &str, args: Vec<Val<'a>>, named: Named<'a>) -> Read<Val<'a>> {
        if path.starts_with("vectorbt.") || path.contains(".vbt.") {
            return self.vectorbt(path, args, named);
        }
        let (home, own) = path.rsplit_once('.').unwrap_or(("", path));
        match home {
            "builtins" => self.builtin(own, args),
            "numpy" | "math" => self.numpy(own, args),
            "pandas" => self.pandas(own, args, named),
            "talib" | "talib.abstract" | "backtrader.talib" => {
                let table = indicators::TALIB;
                let indicator = indicators::find(table, own)
                    .ok_or_else(|| format!("TA-Lib's {own} can't be worked out here yet"))?;
                self.indicator(indicator, args, named)
            }
            "pandas_ta" | "pandas_ta_classic" => self.pandas_ta(own, args, named),
            "prices.ta" => {
                // Its prices come with it.
                let table = indicators::find(indicators::PANDAS_TA, own);
                let prices = table
                    .iter()
                    .flat_map(|own| own.inputs())
                    .filter_map(|(input, _)| {
                        let input = if input == "source" { "close" } else { input };
                        super::eval::field(input).map(Val::Line)
                    });
                let args = prices.chain(args).collect();
                self.pandas_ta(own, args, named)
            }
            "backtrader.feeds" => Ok(Val::Unknown(NO_FILE.to_owned())),
            "backtrader.indicators"
            | "backtrader.ind"
            | "backtrader.indicators.MovAv"
            | "backtrader.ind.MovAv"
            | "backtrader.indicators.MovingAverage" => self.backtrader(own, args, named),
            "backtrader" => match own {
                "And" | "Or" => {
                    let parts: Vec<Expr> = args
                        .iter()
                        .map(|arg| self.truth(arg))
                        .collect::<Read<_>>()?;
                    Ok(Val::Line(if own == "And" {
                        all(parts)
                    } else {
                        any(parts)
                    }))
                }
                "If" => {
                    let [when, then, otherwise] = args.as_slice() else {
                        return Err("bt.If takes a question and two values".to_owned());
                    };
                    let when = self.truth(when)?;
                    let (a, b) = (self.number(then)?, self.number(otherwise)?);
                    Ok(Val::Line(pick(&when, a, b)))
                }
                "Max" => self.extreme("max", args).map(as_line),
                "Min" => self.extreme("min", args).map(as_line),
                "Cerebro" => Ok(Val::Path("cerebro".to_owned())),
                _ => Ok(Val::Unknown(NO_FILE.to_owned())),
            },
            "cerebro" => self.cerebro(own, &args, named),
            "cerebro.broker" => self.broker_setup(own, &args),
            "backtest" => self.backtest_run(own, named),
            "backtesting" if own == "Backtest" => self.backtest(&args, named),
            "backtesting.lib" => self.backtesting_lib(own, args),
            "backtesting.test" if own == "SMA" => {
                let [of, period] = args.as_slice() else {
                    return Err("SMA takes prices and a number of candles".to_owned());
                };
                let all = [self.number(of)?, self.number(period)?];
                Ok(Val::Line(call("sma", all)))
            }
            "yfinance" if own == "Ticker" => Ok(Val::Path("ticker".to_owned())),
            "yfinance" if own == "download" => Ok(self.prices()),
            "prices.columns" | "prices.columns.str" => {
                Ok(Val::Path(super::eval::COLUMNS.to_owned()))
            }
            "ticker" if own == "history" => Ok(self.prices()),
            "openalgo" if matches!(own, "api" | "API") => {
                Ok(Val::Path("openalgo.client".to_owned()))
            }
            "openalgo.client" if own == "history" => Ok(self.prices()),
            "openalgo.ta" | "openalgo.indicators.ta" => self.openalgo_ta(own, args, named),
            "datetime" if own == "time" => self.time_of_day(&args),
            _ if loads_prices(own) => Ok(self.prices()),
            _ => Ok(Val::Unknown(format!("{own} isn't read yet"))),
        }
    }

    /// A word of `openalgo.ta`.
    fn openalgo_ta(
        &mut self,
        own: &str,
        args: Vec<Val<'a>>,
        mut named: Named<'a>,
    ) -> Read<Val<'a>> {
        if let Some(unknown) = args.iter().find(|arg| matches!(arg, Val::Unknown(_))) {
            return Ok(unknown.clone());
        }
        match (own, args.as_slice()) {
            ("exrem", [a, b]) => {
                let (a, b) = (self.truth(a)?, self.truth(b)?);
                return Ok(Val::Line(self.first_only(a, b)));
            }
            ("flip", [a, b]) => {
                let on = call("candles_since", [self.truth(a)?]);
                let off = call("candles_since", [self.truth(b)?]);
                let off = call("or_else", [off, add(name("candle_number"), num(1.0))]);
                return Ok(Val::Line(compare(CompareOp::AtMost, on, off)));
            }
            ("crossover" | "crossunder" | "cross", [a, b]) => {
                let word = match own {
                    "crossover" => "crosses_above",
                    "crossunder" => "crosses_below",
                    _ => "crosses",
                };
                return Ok(Val::Line(call(word, [self.number(a)?, self.number(b)?])));
            }
            ("valuewhen", [when, of]) => {
                let inputs = [self.truth(when)?, self.number(of)?];
                return Ok(Val::Line(call("value_when", inputs)));
            }
            _ => {}
        }
        for (input, _) in &mut named {
            match input.as_str() {
                "data" => "source".clone_into(input),
                "open_prices" => "open".clone_into(input),
                _ => {}
            }
        }
        let indicator = indicators::find(indicators::OPENALGO, own)
            .ok_or_else(|| format!("OpenAlgo's {own} can't be worked out here yet"))?;
        let answer = self.indicator(indicator, args, named)?;
        Ok(match answer {
            Val::Lines(lines) => {
                Val::Tuple(lines.into_iter().map(|(_, line)| Val::Line(line)).collect())
            }
            one => one,
        })
    }

    fn builtin(&mut self, own: &str, args: Vec<Val<'a>>) -> Read<Val<'a>> {
        if own == "super" {
            return Ok(Val::Super);
        }
        if matches!(own, "max" | "min") {
            return self.extreme(own, args);
        }
        if own == "sum"
            && let [Val::Window(of, period)] = args.as_slice()
        {
            return Ok(call("total", [of.clone(), period.clone()]).into());
        }
        if let "tqdm" | "list" = own
            && let [each @ Val::Each(..)] = args.as_slice()
        {
            return Ok(each.clone());
        }
        if own == "enumerate"
            && let [of] = args.as_slice()
            && let Some((item, first)) = self.each_candle(of)
        {
            let item = Val::Tuple(vec![Val::Bar(num(0.0)), item]);
            return Ok(Val::Each(Box::new(item), first));
        }
        if own == "zip"
            && let Some(items) = args
                .iter()
                .map(|of| self.each_candle(of).map(|(item, _)| item))
                .collect()
        {
            return Ok(Val::Each(Box::new(Val::Tuple(items)), num(0.0)));
        }
        if own == "range"
            && let Some((Val::Bar(_), before)) = args.split_last()
            && before.len() < 2
        {
            let first = match before.first() {
                Some(first) => self.number(first)?,
                None => num(0.0),
            };
            return Ok(Val::Each(Box::new(Val::Bar(num(0.0))), first));
        }
        if own == "range" {
            let ends: Vec<f64> = args
                .iter()
                .map(|arg| self.number(arg).ok().and_then(|arg| plain(&arg)))
                .collect::<Option<_>>()
                .ok_or("how often it repeats changes")?;
            let (from, to, step) = match ends.as_slice() {
                [to] => (0.0, *to, 1.0),
                [from, to] => (*from, *to, 1.0),
                [from, to, step] if *step != 0.0 => (*from, *to, *step),
                _ => return Err("its range can't be read".to_owned()),
            };
            let mut parts = Vec::new();
            let mut at = from;
            while (to - at) * step.signum() > 0.0 {
                if parts.len() == 500 {
                    return Err("it repeats too often".to_owned());
                }
                parts.push(num(at).into());
                at += step;
            }
            return Ok(Val::Tuple(parts));
        }
        if own == "isinstance"
            && let [Val::Data, Val::Path(kind)] = args.as_slice()
        {
            return Ok(Expr::Truth(kind == "pandas.DataFrame").into());
        }
        let [of] = args.as_slice() else {
            return Err(format!("{own} isn't read in this way yet"));
        };
        if let Val::Unknown(_) = of {
            return Ok(of.clone());
        }
        #[allow(clippy::cast_precision_loss)] // short lists
        Ok(match (own, of) {
            ("len", Val::Data | Val::Line(_) | Val::Moment) if self.holds.is_some() => {
                Val::Endless(false)
            }
            ("len", Val::Me | Val::Data | Val::Line(_) | Val::Moment) => Val::Bar(num(0.0)),
            ("len", Val::Trades) => Val::TradeCount,
            ("float", Val::Text(text)) => match text.trim_start_matches(['+', '-']) {
                "inf" | "infinity" | "Infinity" => Val::Endless(text.starts_with('-')),
                "nan" => Val::Expr(Expr::Missing),
                _ => return Err("it reads a number from a text".to_owned()),
            },
            ("len", Val::Tuple(parts)) => num(parts.len() as f64).into(),
            ("abs", _) => {
                let expr = self.number(of)?;
                same_line(
                    of,
                    match plain(&expr) {
                        Some(number) => num(number.abs()),
                        None => call("abs", [expr]),
                    },
                )
            }
            ("round", _) => {
                self.changed_only("a value halfway between two whole numbers rounds away from zero here, and to the even one in Python");
                call("round", [self.number(of)?]).into()
            }
            ("int", _) => {
                let expr = self.number(of)?;
                match plain(&expr) {
                    Some(number) => num(number.trunc()).into(),
                    None => mul(
                        call("sign", [expr.clone()]),
                        call("floor", [call("abs", [expr])]),
                    )
                    .into(),
                }
            }
            ("float", _) => self.number(of)?.into(),
            ("bool", _) => self.truth(of)?.into(),
            ("any" | "all", Val::Tuple(parts)) => {
                let parts: Vec<Expr> = parts
                    .iter()
                    .map(|part| self.truth(part))
                    .collect::<Read<_>>()?;
                Val::Expr(if own == "any" { any(parts) } else { all(parts) })
            }
            ("list" | "tuple", Val::Tuple(_)) => of.clone(),
            _ => Val::Unknown(format!("{own} isn't read yet")),
        })
    }

    fn numpy(&mut self, own: &str, args: Vec<Val<'a>>) -> Read<Val<'a>> {
        if let Some(unknown) = args.iter().find(|arg| matches!(arg, Val::Unknown(_))) {
            return Ok(unknown.clone());
        }
        match (own, args.as_slice()) {
            ("arange", _) => self.builtin("range", args),
            ("array" | "asarray" | "nan_to_num" | "float64", [of]) => Ok(of.clone()),
            (
                "abs" | "absolute" | "fabs" | "sqrt" | "log" | "exp" | "sign" | "floor" | "ceil",
                [of],
            ) => {
                let word = match own {
                    "absolute" | "fabs" => "abs",
                    own => own,
                };
                Ok(same_line(of, call(word, [self.number(of)?])))
            }
            ("log10", [of]) => Ok(same_line(
                of,
                div(
                    call("log", [self.number(of)?]),
                    num(std::f64::consts::LN_10),
                ),
            )),
            ("isnan", [of]) => Ok(same_line(of, call("is_missing", [self.number(of)?]))),
            ("maximum" | "fmax", _) => self.extreme("max", args),
            ("minimum" | "fmin", _) => self.extreme("min", args),
            ("power" | "pow", [a, b]) => {
                let line = is_line(a);
                let answer = call("power", [self.number(a)?, self.number(b)?]);
                Ok(if line {
                    Val::Line(answer)
                } else {
                    answer.into()
                })
            }
            ("where", [when, a, b]) => {
                let when = self.truth(when)?;
                Ok(Val::Line(pick(&when, self.number(a)?, self.number(b)?)))
            }
            ("mean" | "max" | "min" | "sum" | "std" | "median", [of @ Val::Window(..)]) => self
                .method(
                    of.clone(),
                    own,
                    Vec::new(),
                    vec![("ddof".to_owned(), num(0.0).into())],
                ),
            ("max" | "min", _) => self.extreme(own, args),
            ("select", [Val::Tuple(asks), Val::Tuple(gives), rest @ ..])
                if asks.len() == gives.len() =>
            {
                let mut answer = rest.first().map_or(Ok(num(0.0)), |val| self.number(val))?;
                for (ask, give) in asks.iter().zip(gives).rev() {
                    answer = pick(&self.truth(ask)?, self.number(give)?, answer);
                }
                Ok(Val::Line(answer))
            }
            _ => Ok(Val::Unknown(format!("numpy's {own} isn't read here yet"))),
        }
    }

    fn pandas(&mut self, own: &str, args: Vec<Val<'a>>, _: Named<'a>) -> Read<Val<'a>> {
        match (own, args.as_slice()) {
            ("Series" | "concat" | "DataFrame", [of, ..]) => Ok(of.clone()),
            ("isna" | "isnull", [of]) => Ok(same_line(of, call("is_missing", [self.number(of)?]))),
            ("notna" | "notnull", [of]) => {
                Ok(same_line(of, not(call("is_missing", [self.number(of)?]))))
            }
            ("to_datetime", _) => Ok(Val::Moment),
            _ if own.starts_with("read_") => Ok(self.prices()),
            _ => Ok(Val::Unknown(NO_FILE.to_owned())),
        }
    }

    /// The prices a script loads. Only one set has a place here.
    pub fn prices(&mut self) -> Val<'a> {
        if std::mem::replace(&mut self.has_prices, true) {
            return Val::Unknown("it reads the prices of a second instrument".to_owned());
        }
        Val::Data
    }

    /// An indicator of one of the tables.
    pub fn indicator(
        &mut self,
        indicator: &'static Indicator,
        args: Vec<Val<'a>>,
        mut named: Named<'a>,
    ) -> Read<Val<'a>> {
        let what = indicator.names.split(' ').next().unwrap_or_default();
        let mut given = args.into_iter().peekable();
        let mut values: Vec<(String, Expr)> = Vec::new();
        let mut averages: Vec<(&str, &str)> = Vec::new();
        // Backtrader's prices come first and may be left out; the rest is
        // given by name only.
        let mut prices = None;
        if self.is_backtrader()
            && matches!(given.peek(), Some(Val::Data | Val::Line(_) | Val::Lines(_)))
        {
            prices = given.next();
        }
        let is_whole = prices.as_ref().is_none_or(|val| *val == Val::Data);
        for (input, default) in indicator.inputs() {
            if input == "movav" {
                let average = match take(&mut named, "movav") {
                    None => default.unwrap_or("sma"),
                    Some(Val::Path(path)) => average_word(&path)
                        .ok_or_else(|| format!("{what} uses an average that isn't read here"))?,
                    Some(_) => return Err(format!("{what} uses an average that isn't read here")),
                };
                averages.push(("average", average));
                continue;
            }
            // vectorbt asks whether an average fades.
            if input.ends_with("ewm") {
                let val = take(&mut named, input).or_else(|| given.next());
                let average = match val {
                    Some(Val::Expr(Expr::Truth(true))) => "ema",
                    Some(Val::Expr(Expr::Truth(false))) => "sma",
                    None if default == Some("True") => "ema",
                    None => "sma",
                    Some(_) => return Err(format!("{what} uses an average that isn't read here")),
                };
                if average == "ema" && !indicator.code.contains(&format!("{input}(")) {
                    return Err(format!("{what} is worked out in a way that isn't read yet"));
                }
                averages.push((input, average));
                continue;
            }
            let is_price = matches!(
                input,
                "source" | "open" | "high" | "low" | "close" | "volume"
            );
            let val = if self.is_backtrader() && is_price && !indicator.lines.starts_with("real") {
                prices.clone()
            } else {
                take(&mut named, input).or_else(|| given.next())
            };
            let expr = match (val, default) {
                (Some(val), _) => self.number(&val)?,
                (None, Some(default)) => num(default
                    .parse()
                    .map_err(|_| "its default can't be read".to_owned())?),
                (None, None) if input == "source" => name("close"),
                (None, None) if is_price => name(input),
                (None, None) => return Err(format!("{what} has no {input}")),
            };
            values.push((input.to_owned(), expr));
        }
        if given.next().is_some() || !named.is_empty() {
            return Err(format!("{what} is asked for in a way that isn't read yet"));
        }
        let reads = |word: &str| indicator.code.contains(word);
        let is_own = |input: &str| {
            values
                .iter()
                .all(|(own, expr)| own != input || *expr == name(input))
        };
        if indicators::WHOLE
            .iter()
            .any(|word| reads(&format!("{word}(")))
            && !["high", "low", "close"].into_iter().all(is_own)
            || !is_whole && !indicator.inputs.contains("source")
        {
            return Err(format!(
                "{what} is worked out from something other than the candle's own prices"
            ));
        }
        if let Some(note) = indicator.note {
            self.changed(note);
        }
        let fades = averages.iter().any(|(_, average)| *average == "ema");
        let is_openalgo = indicators::OPENALGO
            .iter()
            .any(|known| std::ptr::eq(known, indicator));
        if is_openalgo && reads("ema(") || self.library == Library::Vectorbt && fades {
            self.starts_at_first(true);
        } else if reads("ema(") || reads("macd(") || fades {
            self.starts_at_first(false);
        }
        let hint = self
            .hint
            .clone()
            .unwrap_or_else(|| what.to_ascii_lowercase());
        let mut lines = Vec::new();
        let steps = indicator.steps(&averages)?;
        let outputs: Vec<&str> = indicator.lines.split(' ').collect();
        for (index, (step, value)) in steps.iter().enumerate() {
            let value = crate::pine::value::rewrite(value, &mut |part| {
                let Expr::Name(own) = part else {
                    return Ok(None);
                };
                Ok(values
                    .iter()
                    .rev()
                    .find(|(name, _)| name == own)
                    .map(|(_, new)| new.clone()))
            })?;
            let plain_name = step.trim_end_matches('_');
            let output = outputs
                .iter()
                .position(|own| *own == plain_name)
                .or_else(|| (outputs.len() == 1 && index + 1 == steps.len()).then_some(0));
            let kept = match output {
                Some(at) => {
                    lines.push((at, outputs[at].to_owned(), value.clone()));
                    // What later lines read has a name.
                    if steps[index + 1..]
                        .iter()
                        .any(|(_, later)| super::value::reads(later, step))
                    {
                        let base = if outputs.len() == 1 {
                            hint.clone()
                        } else {
                            format!("{hint}_{plain_name}")
                        };
                        let named = self.calculation(&base, value);
                        if let Some(last) = lines.last_mut() {
                            last.2 = named.clone();
                        }
                        named
                    } else {
                        value
                    }
                }
                None => self.calculation(&format!("{hint}_{plain_name}"), value),
            };
            values.push((step.clone(), kept));
        }
        lines.sort_by_key(|(at, ..)| *at);
        let lines: Vec<(String, Expr)> = lines
            .into_iter()
            .map(|(_, line, expr)| (line, expr))
            .collect();
        for (_, expr) in &lines {
            self.needed(expr.clone());
        }
        Ok(match lines.as_slice() {
            [(_, only)] => Val::Line(only.clone()),
            _ if self.is_backtrader() => Val::Lines(lines),
            _ => Val::Tuple(lines.into_iter().map(|(_, expr)| Val::Line(expr)).collect()),
        })
    }

    fn backtrader(&mut self, own: &str, args: Vec<Val<'a>>, named: Named<'a>) -> Read<Val<'a>> {
        if matches!(own, "CrossOver" | "CrossUp" | "CrossDown") {
            let mut parts = Vec::new();
            for arg in &args {
                parts.push(self.number(arg)?);
            }
            let [a, b] = parts.as_slice() else {
                return Err("it needs two lines to cross".to_owned());
            };
            self.changed(indicators::CROSS);
            let gap = sub(a.clone(), b.clone());
            self.needed(ago(gap, num(1.0)));
            let (a, b) = (a.clone(), b.clone());
            return Ok(match own {
                "CrossOver" => Val::Cross(a, b),
                "CrossUp" => Val::Line(call("crosses_above", [a, b])),
                _ => Val::Line(call("crosses_below", [a, b])),
            });
        }
        let table = indicators::BACKTRADER;
        let indicator = indicators::find(table, own)
            .ok_or_else(|| format!("Backtrader's {own} can't be worked out here yet"))?;
        let mut named = named;
        // Another average inside.
        if let Some(Val::Path(path)) = named
            .iter()
            .find(|(own, _)| own == "movav")
            .map(|(_, val)| val.clone())
            && indicator.names.starts_with("RSI ")
        {
            take(&mut named, "movav");
            let swapped = match average_word(&path) {
                Some("rma") => "RSI",
                Some("sma") => "RSI_SMA",
                Some("ema") => "RSI_EMA",
                _ => return Err("RSI uses an average that isn't read here".to_owned()),
            };
            return self.backtrader(swapped, args, named);
        }
        // Lines only drawn on a chart.
        named.retain(|(own, _)| {
            !matches!(
                own.as_str(),
                "upperband" | "lowerband" | "safediv" | "safepow" | "safehigh" | "safelow"
            )
        });
        self.indicator(indicator, args, named)
    }

    /// An indicator of pandas-ta, which can add itself to the prices.
    pub fn pandas_ta(
        &mut self,
        own: &str,
        args: Vec<Val<'a>>,
        mut named: Named<'a>,
    ) -> Read<Val<'a>> {
        let indicator = indicators::find(indicators::PANDAS_TA, own)
            .filter(|found| found.names.starts_with(own))
            .ok_or_else(|| format!("pandas-ta's {own} can't be worked out here yet"))?;
        let adds = matches!(
            take(&mut named, "append"),
            Some(Val::Expr(Expr::Truth(true)))
        );
        named.retain(|(own, val)| *val != Val::None && !matches!(own.as_str(), "talib" | "fillna"));
        // Older versions have one width for both bands.
        if let Some(width) = take(&mut named, "std") {
            named.push(("lower_std".to_owned(), width.clone()));
            named.push(("upper_std".to_owned(), width));
        }
        let mut words = Vec::new();
        for (index, (input, default)) in indicator
            .inputs()
            .filter(|(_, default)| default.is_some())
            .enumerate()
        {
            let prices = indicator.inputs().count()
                - indicator.inputs().filter(|own| own.1.is_some()).count();
            let given = named
                .iter()
                .find(|(own, _)| own == input)
                .map(|(_, val)| val)
                .or(args.get(prices + index));
            let number = match given {
                Some(val) => self
                    .number(val)
                    .ok()
                    .and_then(|val| now(&val, &self.settings)),
                None => default.and_then(|own| own.parse().ok()),
            };
            let Some(number) = number else {
                continue;
            };
            words.push(if input.ends_with("std") || input == "multiplier" {
                format!("{number:?}")
            } else {
                number.to_string()
            });
        }
        let lines = indicator.lines;
        let answer = self.indicator(indicator, args, named)?;
        let answer = match answer {
            Val::Tuple(parts) => Val::Lines(
                lines
                    .split(' ')
                    .zip(parts)
                    .map(|(line, part)| Ok((line.to_owned(), self.number(&part)?)))
                    .collect::<Read<_>>()?,
            ),
            answer => answer,
        };
        if adds {
            let end: String = words.iter().map(|word| format!("_{word}")).collect();
            match &answer {
                Val::Lines(lines) => {
                    for (line, expr) in lines {
                        self.columns
                            .insert(format!("{line}{end}"), Val::Line(expr.clone()));
                    }
                }
                own => {
                    let first = indicator.names.rsplit(' ').next().unwrap_or_default();
                    self.columns.insert(format!("{first}{end}"), own.clone());
                }
            }
            self.is_used();
        }
        Ok(answer)
    }

    fn backtesting_lib(&mut self, own: &str, args: Vec<Val<'a>>) -> Read<Val<'a>> {
        match (own, args.as_slice()) {
            ("crossover" | "cross", [a, b]) => {
                let (a, b) = (self.number(a)?, self.number(b)?);
                let turned = |first: &Expr, second: &Expr| {
                    all([
                        compare(
                            CompareOp::Below,
                            ago(first.clone(), num(1.0)),
                            ago(second.clone(), num(1.0)),
                        ),
                        compare(CompareOp::Above, first.clone(), second.clone()),
                    ])
                };
                let up = turned(&a, &b);
                Ok(Val::Expr(if own == "cross" {
                    any([up, turned(&b, &a)])
                } else {
                    up
                }))
            }
            ("barssince", [when, ..]) => Ok(call("candles_since", [self.truth(when)?]).into()),
            _ => Ok(Val::Unknown(format!(
                "backtesting.py's {own} isn't read here yet"
            ))),
        }
    }

    /// Something called on a value.
    pub fn method(
        &mut self,
        of: Val<'a>,
        own: &str,
        args: Vec<Val<'a>>,
        mut named: Named<'a>,
    ) -> Read<Val<'a>> {
        let first = |reader: &Self, named: &mut Named<'a>, own: &str| -> Read<Option<Expr>> {
            take(named, own)
                .as_ref()
                .or(args.first())
                .map(|val| reader.number(val))
                .transpose()
        };
        match &of {
            Val::Me => return self.own_method(own, args, named),
            // `entries.vbt.signals.clean(exits)`
            Val::Line(_) if own == "clean" && args.len() == 1 => {
                self.is_used();
                return self.clean(&[of, args[0].clone()]);
            }
            Val::Super => {
                let rank = self.ranks.last().copied().unwrap_or(0);
                let hidden = self
                    .chains
                    .get(own)
                    .and_then(|chain| chain.iter().find(|(known, _)| *known > rank))
                    .map(|(_, function)| *function);
                return match hidden {
                    Some(function) => self.run_function(function, true, args, named),
                    None if own == "next" && self.phase == Phase::Rules => {
                        self.library_next();
                        self.is_used();
                        Ok(Val::None)
                    }
                    None if own == "init" || own == "__init__" => {
                        self.is_used();
                        Ok(Val::None)
                    }
                    None => Ok(Val::None),
                };
            }
            Val::Filled(fill) => {
                let is_buy = match fill {
                    Fill::Entry => above(name("position"), num(0.0)),
                    Fill::Exit(side) => Expr::Truth(*side == Side::Buy),
                    Fill::Other(status) => {
                        return Ok(match own {
                            "alive" => Expr::Truth(matches!(
                                *status,
                                "Created" | "Submitted" | "Accepted" | "Partial"
                            ))
                            .into(),
                            _ => Val::Unknown(
                                "it asks about an order that has not filled".to_owned(),
                            ),
                        });
                    }
                };
                return Ok(match own {
                    "isbuy" => is_buy.into(),
                    "issell" => not(is_buy).into(),
                    "alive" => Expr::Truth(false).into(),
                    _ => Val::Unknown(format!("an order's {own} isn't read here")),
                });
            }
            Val::Trade if own == "close" => {
                let portion = first(self, &mut named, "portion")?.unwrap_or(num(1.0));
                if plain(&portion) != Some(1.0) {
                    return Err("it closes a part of a trade, which isn't read yet".to_owned());
                }
                self.close_all()?;
                return Ok(Val::None);
            }
            Val::Row(_) if own == "get" => {
                let Some(Val::Text(column)) = args.first() else {
                    return Err("it asks a candle for something that isn't read yet".to_owned());
                };
                return self.part(of, column);
            }
            Val::Data if matches!(own, "iterrows" | "itertuples") => {
                let row = Val::Row(num(0.0));
                let item = if own == "iterrows" {
                    Val::Tuple(vec![self.label(), row])
                } else {
                    row
                };
                return Ok(Val::Each(Box::new(item), num(0.0)));
            }
            // Something done to the whole table of prices.
            Val::Data if !self.is_backtrader() || self.phase == Phase::Module => {
                return match own {
                    "get" => match args.first() {
                        Some(Val::Text(column)) => self.part(of, column),
                        _ => Ok(of),
                    },
                    "copy" | "dropna" | "sort_index" | "reset_index" | "set_index" | "rename"
                    | "astype" | "ffill" | "bfill" | "fillna" | "tz_localize" | "tz_convert"
                    | "round" | "drop" | "drop_duplicates" | "tail" | "head" => Ok(of),
                    "apply" | "progress_apply" if matches!(take(&mut named, "axis"), Some(Val::Expr(axis)) if plain(&axis) == Some(1.0)) =>
                    {
                        let function = args.first().cloned().ok_or("it applies nothing")?;
                        let answer = self.call(function, vec![Val::Data], Vec::new())?;
                        Ok(match answer {
                            Val::Expr(expr) => Val::Line(expr),
                            answer => answer,
                        })
                    }
                    "resample" => Err("it makes larger candles, which isn't read yet".to_owned()),
                    _ => Err(format!("{own} of its prices isn't read here yet")),
                };
            }
            Val::Unknown(_) => return Ok(of),
            Val::Later(..) => return Err("it reads candles that have not come yet".to_owned()),
            Val::Broker => {
                return Ok(match own {
                    "getvalue" | "get_value" => name("equity").into(),
                    "getcash" | "get_cash" => {
                        sub(name("equity"), mul(name("position"), name("close"))).into()
                    }
                    "getposition" => Val::Position,
                    "cancel" => return self.cancel().map(|()| Val::None),
                    _ => Val::Unknown(format!("the broker's {own} isn't read here")),
                });
            }
            Val::Position if own == "close" => {
                let portion = first(self, &mut named, "portion")?.unwrap_or(num(1.0));
                if plain(&portion) != Some(1.0) {
                    return Err(
                        "it closes a part of the position; use close_position with a percent"
                            .to_owned(),
                    );
                }
                self.close_all()?;
                return Ok(Val::None);
            }
            Val::Moment | Val::Date => {
                return Ok(match own {
                    "time" => self.at_open(),
                    "date" => Val::Date,
                    "datetime" => Val::Moment,
                    "weekday" => sub(name("weekday"), num(1.0)).into(),
                    "isoweekday" => name("weekday").into(),
                    _ => Val::Unknown("it makes a text of a date".to_owned()),
                });
            }
            _ => {}
        }
        if self.is_by_columns()
            && let Some(answer) = self.line_question(&of, own, &args, &named)
        {
            return answer;
        }
        if matches!(own, "cumprod" | "cumsum" | "sum" | "prod" | "mean" | "std")
            && matches!(of, Val::Line(_))
            && self.earned(&of, self.at)
        {
            self.is_used();
            return Ok(Self::earned_val());
        }
        let is_truth = matches!(&of, Val::Line(expr) if self.kind(expr) == Kind::Truth);
        let period = |reader: &Self, val: Option<Expr>| -> Read<Expr> {
            let period = val.ok_or("it does not say over how many candles")?;
            now(&period, &reader.settings)
                .map(|_| period)
                .ok_or_else(|| "over how many candles changes".to_owned())
        };
        match (own, &of) {
            (
                "copy" | "to_numpy" | "dropna" | "astype" | "squeeze" | "to_frame"
                | "infer_objects",
                _,
            ) => {
                return Ok(of);
            }
            ("bfill" | "backfill", _) => {
                self.changed(
                    "it fills gaps with a later value, which nobody has yet; here they stay empty",
                );
                return Ok(of);
            }
            ("ffill" | "pad", Val::Line(expr)) => {
                return Ok(Val::Line(last_value(expr)));
            }
            ("ffill" | "pad", _) => return Ok(of),
            // A yes or no stays one.
            ("fillna", Val::Line(expr))
                if is_truth && args.first() == Some(&Val::Expr(Expr::Truth(false))) =>
            {
                return Ok(Val::Line(expr.clone()));
            }
            ("shift" | "fshift", Val::Line(expr)) if is_truth => {
                let by = named
                    .first()
                    .map(|(_, val)| val)
                    .or(args.first())
                    .map_or(Ok(num(1.0)), |val| self.number(val))?;
                if now(&by, &self.settings).is_none_or(|by| by < 0.0) {
                    return Err("it reads candles that have not come yet".to_owned());
                }
                return Ok(Val::Line(ago(expr.clone(), by)));
            }
            ("get", Val::Line(expr)) if self.is_backtrader() => {
                let size = first(self, &mut named, "size")?;
                let ago_by = take(&mut named, "ago")
                    .map(|val| self.number(&val))
                    .transpose()?;
                let back = minus(ago_by.unwrap_or(num(0.0)));
                return Ok(Val::Window(ago(expr.clone(), back), period(self, size)?));
            }
            ("max" | "min", Val::Tuple(parts)) => return self.row_extreme(own, parts),
            (
                "mean" | "std" | "var" | "max" | "min" | "sum" | "median" | "quantile",
                Val::Rolling(expr, period) | Val::Window(expr, period),
            ) => {
                let line = matches!(of, Val::Rolling(..));
                let (expr, period) = (expr.clone(), period.clone());
                let whole = |word: &str| call(word, [expr.clone(), period.clone()]);
                let answer = match own {
                    "mean" => whole("sma"),
                    "max" => whole("highest"),
                    "min" => whole("lowest"),
                    "sum" => whole("total"),
                    "median" => call("percentile", [expr, period, num(50.0)]),
                    "quantile" => {
                        let share = first(self, &mut named, "q")?.ok_or("it has no share")?;
                        call("percentile", [expr, period, mul(share, num(100.0))])
                    }
                    _ => {
                        let less = take(&mut named, "ddof")
                            .map(|val| self.number(&val))
                            .transpose()?;
                        let less = less.as_ref().map_or(Some(1.0), plain);
                        let spread = deviation(&expr, &period);
                        // Of a sample, it divides by one less than the period.
                        let more = div(period.clone(), sub(period, num(1.0)));
                        match (own, less) {
                            ("std", Some(0.0)) => spread,
                            ("std", Some(1.0)) => mul(spread, call("sqrt", [more])),
                            ("var", Some(0.0)) => mul(spread.clone(), spread),
                            ("var", Some(1.0)) => mul(mul(spread.clone(), spread), more),
                            _ => {
                                return Err(
                                    "its spread is worked out in a way that isn't read yet"
                                        .to_owned(),
                                );
                            }
                        }
                    }
                };
                return Ok(if line {
                    Val::Line(answer)
                } else {
                    answer.into()
                });
            }
            ("mean", Val::Ewm(expr, span)) => {
                self.starts_at_first(true);
                return Ok(Val::Line(call("ema", [expr.clone(), span.clone()])));
            }
            _ => {}
        }
        let expr = self.number(&of)?;
        Ok(match own {
            "rolling" => {
                let window = first(self, &mut named, "window")?;
                named.retain(|(own, val)| !(own == "min_periods" && *val == Val::None));
                if !named.is_empty() {
                    let least = take(&mut named, "min_periods")
                        .map(|val| self.number(&val))
                        .transpose()?;
                    if !named.is_empty() || least != window {
                        return Err(
                            "its rolling window has options that aren't read yet".to_owned()
                        );
                    }
                }
                Val::Rolling(expr, period(self, window)?)
            }
            "ewm" => {
                let is_adjusted = !matches!(
                    take(&mut named, "adjust"),
                    Some(Val::Expr(Expr::Truth(false)))
                );
                if is_adjusted {
                    self.changed("pandas weighs its first values differently unless adjust=False is given, so they differ here");
                }
                if take(&mut named, "min_periods").is_some_and(
                    |val| !matches!(&val, Val::Expr(least) if plain(least) == Some(0.0)),
                ) {
                    self.changed("it has its first value later in pandas than here");
                }
                let mut number = |own: &str| {
                    take(&mut named, own)
                        .map(|val| self.number(&val))
                        .transpose()
                };
                let (span, com) = (number("span")?, number("com")?);
                let alpha = number("alpha")?;
                let com = match (com, args.first()) {
                    (None, Some(first)) => Some(self.number(first)?),
                    (com, _) => com,
                };
                // Wilder's average over n is an EMA over 2n - 1.
                let span = match (span, com, alpha) {
                    (Some(span), ..) => span,
                    (_, Some(com), _) => add(mul(num(2.0), com), num(1.0)),
                    (_, _, Some(alpha)) => match &alpha {
                        Expr::Math {
                            op: flinttrade_strategy::file::MathOp::Divide,
                            left,
                            right,
                        } if plain(left) == Some(1.0) => {
                            sub(mul(num(2.0), (**right).clone()), num(1.0))
                        }
                        _ => {
                            let span = plain(&alpha)
                                .map(|alpha| ((2.0 / alpha - 1.0) * 1e9).round() / 1e9);
                            num(span
                                .filter(|span| span.fract() == 0.0)
                                .ok_or("its alpha is not one over a whole number")?)
                        }
                    },
                    _ => {
                        return Err("its average fades in a way that isn't read yet".to_owned());
                    }
                };
                Val::Ewm(expr, period(self, Some(span))?)
            }
            "shift" | "fshift" => {
                let by = first(self, &mut named, "periods")?.unwrap_or(num(1.0));
                if self.is_by_columns() && plain(&by) == Some(-1.0) {
                    return Ok(Val::Later(expr, 1));
                }
                if now(&by, &self.settings).is_none_or(|by| by < 0.0) {
                    return Err("it reads candles that have not come yet".to_owned());
                }
                Val::Line(ago(expr, by))
            }
            "diff" | "pct_change" => {
                let by = period(
                    self,
                    Some(first(self, &mut named, "periods")?.unwrap_or(num(1.0))),
                )?;
                let before = ago(expr.clone(), by);
                Val::Line(if own == "diff" {
                    sub(expr, before)
                } else {
                    sub(div(expr, before), num(1.0))
                })
            }
            "abs" => same_line(&of, call("abs", [expr])),
            "cumsum" => Val::Line(call("total_so_far", [expr])),
            "clip" => {
                let lower = first(self, &mut named, "lower")?;
                let upper = take(&mut named, "upper")
                    .or(args.get(1).cloned())
                    .map(|val| self.number(&val))
                    .transpose()?;
                let mut expr = expr;
                if let Some(lower) = lower {
                    expr = call("max", [expr, lower]);
                }
                if let Some(upper) = upper {
                    expr = call("min", [expr, upper]);
                }
                Val::Line(expr)
            }
            "fillna" => {
                let with = first(self, &mut named, "value")?
                    .ok_or("it fills gaps in a way that isn't read yet")?;
                Val::Line(call("or_else", [expr, with]))
            }
            "where" | "mask" => {
                let when = args.first().ok_or("it has no question")?;
                let when = self.truth(when)?;
                let other = args
                    .get(1)
                    .map_or(Ok(Expr::Missing), |val| self.number(val))?;
                Val::Line(if own == "where" {
                    pick(&when, expr, other)
                } else {
                    pick(&when, other, expr)
                })
            }
            "replace" if matches!(take(&mut named, "method"), Some(Val::Text(how)) if how == "ffill") =>
            {
                let gone = take(&mut named, "to_replace").or(args.first().cloned());
                let gone = self.number(&gone.ok_or("it replaces nothing")?)?;
                let kept = pick(
                    &compare(CompareOp::Equal, expr.clone(), gone),
                    Expr::Missing,
                    expr,
                );
                Val::Line(last_value(&kept))
            }
            "replace" => {
                let [from, to] = args.as_slice() else {
                    return Err("it replaces values in a way that isn't read yet".to_owned());
                };
                let (from, to) = (self.number(from)?, self.number(to)?);
                Val::Line(pick(
                    &compare(CompareOp::Equal, expr.clone(), from),
                    to,
                    expr,
                ))
            }
            "isna" | "isnull" => Val::Line(call("is_missing", [expr])),
            "item" => expr.into(),
            "total_seconds" | "strftime" | "isoformat" | "format" => {
                Val::Unknown("it makes a text".to_owned())
            }
            _ => return Err(format!("{own} isn't read here yet")),
        })
    }

    /// pandas' `max(axis=1)`: the largest of a row, without what is missing.
    fn row_extreme(&mut self, own: &str, parts: &[Val<'a>]) -> Read<Val<'a>> {
        let parts: Vec<Expr> = parts
            .iter()
            .map(|part| self.number(part))
            .collect::<Read<_>>()?;
        let last = || ago(name("close"), num(1.0));
        let gap = |word: &str| call("abs", [sub(name(word), last())]);
        let range = [sub(name("high"), name("low")), gap("high"), gap("low")];
        let whole: Vec<Expr> = parts.iter().map(|part| self.written_out(part)).collect();
        if own == "max" && parts.len() == 3 && range.iter().all(|part| whole.contains(part)) {
            return Ok(Val::Line(call("atr", [num(1.0)])));
        }
        let mut parts = parts.into_iter();
        let mut answer = parts.next().ok_or("it has nothing to compare")?;
        for part in parts {
            let or = |a: &Expr, b: &Expr| call("or_else", [a.clone(), b.clone()]);
            answer = call(own, [or(&answer, &part), or(&part, &answer)]);
        }
        Ok(Val::Line(answer))
    }

    /// A call of a strategy's own library method.
    fn own_method(&mut self, own: &str, args: Vec<Val<'a>>, mut named: Named<'a>) -> Read<Val<'a>> {
        if own == "I" {
            named.retain(|(own, _)| own != "name");
            let mut args = args.into_iter();
            let callee = args.next().ok_or("self.I has no function")?;
            let answer = self.call(callee, args.collect(), named)?;
            let answer = match answer {
                Val::Data => Val::Line(name("close")),
                Val::Lines(lines) => {
                    Val::Tuple(lines.into_iter().map(|(_, expr)| Val::Line(expr)).collect())
                }
                answer => answer,
            };
            if let Val::Unknown(reason) = answer {
                return Err(reason);
            }
            return Ok(answer);
        }
        if own == "getposition" {
            return Ok(Val::Position);
        }
        if super::signals::is_signal_word(own) {
            self.set_signal(own, &args, named)?;
            return Ok(Val::None);
        }
        if own == "addminperiod" {
            let count = args.first().ok_or("it has no number of candles")?;
            self.wait_for(count)?;
            return Ok(Val::None);
        }
        if !is_order(own) {
            return Ok(Val::Unknown(format!("{own} isn't read here yet")));
        }
        if self.phase != Phase::Rules {
            return Err("it orders before the first candle".to_owned());
        }
        named.retain(|(own, val)| {
            !(*val == Val::None || matches!(own.as_str(), "data" | "tag" | "transmit"))
        });
        let mut args = args.into_iter().peekable();
        if args.peek() == Some(&Val::Data) {
            args.next();
        }
        match own {
            "close" => {
                if named.is_empty() && args.next().is_none() {
                    self.close_all()?;
                    return Ok(Val::Sent);
                }
                return Err("it closes in a way that isn't read yet".to_owned());
            }
            "cancel" => return self.cancel().map(|()| Val::None),
            _ => {}
        }
        if own.starts_with("order_target") {
            let target = take(&mut named, "target").or_else(|| args.next());
            let target = self.number(&target.ok_or("it has no target")?)?;
            if !named.is_empty() {
                return Err("its target comes with options that aren't read yet".to_owned());
            }
            if own != "order_target_size" && now(&target, &self.settings) != Some(0.0) {
                return self.target_share(own, target);
            }
            self.target(&target)?;
            return Ok(Val::Sent);
        }
        let side = if own.starts_with("buy") {
            Side::Buy
        } else {
            Side::Sell
        };
        let mut number = |own: &str| {
            take(&mut named, own)
                .map(|val| self.number(&val))
                .transpose()
        };
        let mut ask = Ask {
            side,
            amount: Amount::Units(num(1.0)),
            limit: None,
            trigger: None,
            trail: None,
            protection: Protection::default(),
        };
        if self.is_backtrader() {
            let size = number("size")?;
            let (price, plimit) = (number("price")?, number("plimit")?);
            if own.ends_with("_bracket") {
                ask.protection.stop = number("stopprice")?.map(Level::Price);
                ask.protection.target = number("limitprice")?.map(Level::Price);
                let has_all = ask.protection.stop.is_some() && ask.protection.target.is_some();
                if !has_all {
                    return Err("its bracket has no stop price or no limit price".to_owned());
                }
            }
            let trail = match (number("trailamount")?, number("trailpercent")?) {
                (Some(by), _) => Some(Level::Points(by)),
                (None, Some(by)) => Some(Level::Percent(mul(by, num(100.0)))),
                _ => None,
            };
            let kind = match take(&mut named, "exectype") {
                None if own.ends_with("_bracket") => "Limit".to_owned(),
                None => "Market".to_owned(),
                Some(Val::Path(path)) => path.rsplit('.').next().unwrap_or_default().to_owned(),
                Some(_) => return Err("its kind of order can't be read".to_owned()),
            };
            let needs = || "it waits for a price that it doesn't give".to_owned();
            match kind.as_str() {
                "Market" => {}
                "Limit" => ask.limit = Some(price.ok_or_else(needs)?),
                "Stop" => ask.trigger = Some(price.ok_or_else(needs)?),
                "StopLimit" => {
                    ask.trigger = Some(price.ok_or_else(needs)?);
                    ask.limit = Some(plimit.ok_or_else(needs)?);
                }
                "StopTrail" => ask.trail = Some(trail.ok_or_else(needs)?),
                _ => return Err(format!("its kind of order, {kind}, isn't read yet")),
            }
            ask.amount = match size.or_else(|| args.next().and_then(|val| self.number(&val).ok())) {
                Some(size) => Amount::Units(size),
                None => self.sizer.clone(),
            };
        } else {
            let size = number("size")?;
            ask.limit = number("limit")?;
            ask.trigger = number("stop")?;
            ask.protection.stop = number("sl")?.map(Level::Price);
            ask.protection.target = number("tp")?.map(Level::Price);
            let size = size.or_else(|| args.next().and_then(|val| self.number(&val).ok()));
            ask.amount = self.backtesting_size(size)?;
        }
        if own.ends_with("_bracket") {
            self.changed("Backtrader's stop and target start working on the candle after the entry; here they work at once");
        }
        if !named.is_empty() {
            return Err(format!("its option {} isn't read yet", named[0].0));
        }
        self.send(&ask)?;
        Ok(Val::Sent)
    }

    pub fn backtesting_size(&mut self, size: Option<Expr>) -> Read<Amount> {
        let size = size.unwrap_or(num(0.9999));
        // A number that changes is a number of units.
        let Some(own) = now(&size, &self.settings) else {
            return Ok(Amount::Units(size));
        };
        if own <= 0.0 {
            return Err("its size is not above zero".to_owned());
        }
        if own >= 1.0 {
            return Ok(Amount::Units(size));
        }
        self.changed("backtesting.py sizes a part of the account at the price it fills at, and here it is sized at the candle's close, so the number of units can differ");
        let percent = match plain(&size) {
            Some(own) => num((own * 1e6).round() / 1e4),
            None => mul(size, num(100.0)),
        };
        Ok(Amount::Percent(percent))
    }

    /// Backtrader's targets as a part of the account or an amount of money.
    fn target_share(&mut self, own: &str, target: Expr) -> Read<Val<'a>> {
        use super::orders::Pos;
        let goal = now(&target, &self.settings).ok_or("its target changes")?;
        let side = if goal > 0.0 { Side::Buy } else { Side::Sell };
        let share = if goal > 0.0 { target } else { minus(target) };
        let known = (side, share.clone());
        if self.shares.iter().any(|own| own.0 == side && *own != known) {
            return Err(
                "it moves the position between several parts of the account, which isn't read yet"
                    .to_owned(),
            );
        }
        self.shares.push(known);
        self.changed("it is sized in whole units at the candle's close");
        let amount = if own == "order_target_value" {
            Amount::Units(call("floor", [div(share, name("close"))]))
        } else {
            Amount::Percent(match plain(&share) {
                Some(own) => num((own * 1e6).round() / 1e4),
                None => mul(share, num(100.0)),
            })
        };
        let ask = Ask {
            side,
            amount,
            limit: None,
            trigger: None,
            trail: None,
            protection: Protection::default(),
        };
        let held = match side {
            Side::Buy => compare(CompareOp::AtMost, name("position"), num(0.0)),
            Side::Sell => compare(CompareOp::AtLeast, name("position"), num(0.0)),
        };
        let is_held = |case: &super::orders::Case| matches!(&case.after, Some(Pos::Held(own, _)) if *own == side);
        if self.state.cases.iter().any(is_held) {
            if self.state.has_sent {
                return Err(
                    "it goes to a part of the account after another order of the same candle"
                        .to_owned(),
                );
            }
            self.changed("Backtrader tops up or trims an open position as the price moves; here it stays as it is");
        }
        let mut failed = None;
        self.fork(
            held,
            None,
            &mut |reader| {
                // An entry the other way closes the position by itself.
                for case in &mut reader.state.cases {
                    if case.after.is_some() {
                        case.after = Some(Pos::Flat);
                    }
                }
                failed = reader.send(&ask).err();
            },
            &mut |_| {},
        );
        failed.map_or(Ok(Val::Sent), Err)
    }

    pub fn money(&self, val: Option<&Val<'a>>) -> Option<Decimal> {
        let number = now(&self.number(val?).ok()?, &self.settings)?;
        Decimal::try_from(number).ok()
    }

    fn cerebro(&mut self, own: &str, args: &[Val<'a>], mut named: Named<'a>) -> Read<Val<'a>> {
        match own {
            "addstrategy" | "optstrategy" => {
                if let Some(Val::Path(class)) = args.first() {
                    self.chosen = class.strip_prefix("class:").map(str::to_owned);
                    self.overrides.extend(named);
                    self.is_used();
                }
            }
            "add_signal" => {
                let (Some(Val::Path(kind)), Some(maker)) = (args.first(), args.get(1)) else {
                    return Err("its signal can't be read".to_owned());
                };
                let more = args[2..].to_vec();
                self.makers
                    .push((kind.clone(), maker.clone(), more, named, self.at));
                self.is_used();
            }
            "addsizer" => {
                let Some(Val::Path(sizer)) = args.first() else {
                    return Err("its sizer can't be read".to_owned());
                };
                let sizer = sizer.rsplit('.').next().unwrap_or_default().to_owned();
                let mut number = |own: &str| {
                    take(&mut named, own)
                        .map(|val| self.number(&val))
                        .transpose()
                };
                let amount = match sizer.as_str() {
                    "FixedSize" | "SizerFix" => Amount::Units(number("stake")?.unwrap_or(num(1.0))),
                    "PercentSizer" | "PercentSizerInt" => {
                        Amount::Percent(number("percents")?.unwrap_or(num(20.0)))
                    }
                    "AllInSizer" | "AllInSizerInt" => {
                        Amount::Percent(number("percents")?.unwrap_or(num(100.0)))
                    }
                    _ => {
                        self.sizer_problem =
                            Some(format!("its sizes come from {sizer}, which isn't read yet"));
                        return Err(format!("the sizer {sizer} isn't read yet"));
                    }
                };
                if let Amount::Percent(_) = amount {
                    self.changed("it is sized in whole units at the candle's close");
                }
                self.sizer = amount;
                self.is_used();
            }
            _ => {}
        }
        Ok(Val::Unknown(NO_FILE.to_owned()))
    }

    fn broker_setup(&mut self, own: &str, args: &[Val<'a>]) -> Read<Val<'a>> {
        match own {
            "setcash" | "set_cash" => {
                self.start_money = self.money(args.first()).or(self.start_money);
                self.is_used();
            }
            "set_coc" => {
                if matches!(args.first(), Some(Val::Expr(Expr::Truth(true)))) {
                    self.file.test.fill = FillTime::SameClose;
                    self.is_used();
                }
            }
            "setcommission" | "set_slippage_perc" | "set_slippage_fixed" => {
                self.reasons
                    .push("a test here uses your broker's own charges".to_owned());
            }
            _ => {}
        }
        Ok(Val::Unknown(
            "it is about the test, not the strategy".to_owned(),
        ))
    }

    fn backtest(&mut self, args: &[Val<'a>], mut named: Named<'a>) -> Read<Val<'a>> {
        let class = take(&mut named, "strategy").or(args.get(1).cloned());
        if let Some(Val::Path(class)) = class {
            self.chosen = class.strip_prefix("class:").map(str::to_owned);
            self.is_used();
        }
        let cash = take(&mut named, "cash").or(args.get(2).cloned());
        self.start_money = self.money(cash.as_ref()).or(self.start_money);
        let mut is_on =
            |own: &str| matches!(take(&mut named, own), Some(Val::Expr(Expr::Truth(true))));
        self.is_exclusive |= is_on("exclusive_orders");
        if is_on("trade_on_close") {
            self.file.test.fill = FillTime::SameClose;
        }
        if is_on("hedging") {
            self.notes.push(
                "It may hold both sides at once (hedging), and a strategy here holds one position."
                    .to_owned(),
            );
        }
        if named.iter().any(|(own, _)| own == "margin") {
            self.found.parts = true;
        }
        if named.iter().any(|(own, _)| own == "commission") {
            self.reasons
                .push("a test here uses your broker's own charges".to_owned());
        }
        Ok(Val::Path("backtest".to_owned()))
    }

    fn backtest_run(&mut self, own: &str, named: Named<'a>) -> Read<Val<'a>> {
        if matches!(own, "run" | "optimize") {
            self.overrides.extend(named);
        }
        Ok(Val::Unknown("it is the test's result".to_owned()))
    }

    /// Notes how an EMA starts; a file has one way for all of them.
    pub fn starts_at_first(&mut self, is_first: bool) {
        use flinttrade_strategy::file::EmaStart;
        let own = if is_first {
            EmaStart::FirstValue
        } else {
            EmaStart::Average
        };
        match self.ema_start {
            Some(known) if known != own => self.changed("another average of the script starts in another way, and a strategy here has one way for all, so its first values differ"),
            _ => {
                self.ema_start = Some(own);
                self.file.test.ema_start = own;
            }
        }
    }

    pub fn library_name(&self) -> &'static str {
        match self.library {
            Library::Backtrader => "Backtrader",
            Library::Backtesting => "backtesting.py",
            Library::Vectorbt => "vectorbt",
            Library::Pandas => "pandas",
        }
    }
}

/// The last value there was, as pandas fills a gap.
fn last_value(expr: &Expr) -> Expr {
    let is_there = match expr {
        // Only one of its values is a gap.
        Expr::Choose {
            when,
            then,
            otherwise,
        } if **otherwise == Expr::Missing && plain(then).is_some() => (**when).clone(),
        _ => not(call("is_missing", [expr.clone()])),
    };
    call("value_when", [is_there, expr.clone()])
}

fn as_line(val: Val<'_>) -> Val<'_> {
    match val {
        Val::Expr(expr) => Val::Line(expr),
        val => val,
    }
}

fn same_line<'a>(of: &Val<'a>, expr: Expr) -> Val<'a> {
    if is_line(of) {
        Val::Line(expr)
    } else {
        Val::Expr(expr)
    }
}

/// Our word for one of Backtrader's averages.
fn average_word(path: &str) -> Option<&'static str> {
    Some(match path.rsplit('.').next()? {
        "SMA" | "Simple" | "SimpleMovingAverage" | "MovingAverageSimple" => "sma",
        "EMA" | "Exponential" | "ExponentialMovingAverage" | "MovingAverageExponential" => "ema",
        "SMMA" | "Smoothed" | "Wilder" | "SmoothedMovingAverage" | "MovingAverageSmoothed" => "rma",
        "WMA" | "Weighted" | "WeightedMovingAverage" | "MovingAverageWeighted" => "wma",
        _ => return None,
    })
}
