//! AmiBroker's own functions and words.

use super::eval::Frame;
use flinttrade_strategy::file::{CandleSize, Clock, CompareOp, Expr, Larger, Setting, SettingKind};
use flinttrade_strategy::words::Kind;

use super::Read;
use super::eval::{Reader, What};
use super::syntax::Node;
use super::trades::Stop;
use crate::pine::names;
use crate::pine::value::{above, add, below, both, call, compare, div, equal, mul, name, num, sub};
use crate::python::value::{ago, all, deviation, not, now, pick, plain};

const FADES: &str = "AmiBroker starts this average from the first value and FlintTrade from an average; the difference fades over the first candles";
const FUTURE: &str = "it looks at candles that have not come yet";

/// The words of a period, in seconds.
fn period(own: &str) -> Option<f64> {
    Some(match own {
        "in1minute" => 60.0,
        "in5minute" => 300.0,
        "in15minute" => 900.0,
        "inhourly" => 3600.0,
        "indaily" => 86_400.0,
        "inweekly" => 432_001.0,
        "inmonthly" => 2_160_001.0,
        _ => return None,
    })
}

fn typical() -> Expr {
    div(add(add(name("high"), name("low")), name("close")), num(3.0))
}

/// `DateNum()`: 1261229 for 29 December 2026.
pub fn date() -> Expr {
    add(
        add(
            mul(sub(name("year"), num(1900.0)), num(10_000.0)),
            mul(name("month"), num(100.0)),
        ),
        name("day_of_month"),
    )
}

/// What a word means that the formula did not give a value.
pub fn word(own: &str) -> Read<What> {
    let key = own.to_lowercase();
    let price = match key.as_str() {
        "open" | "o" => name("open"),
        "high" | "h" => name("high"),
        "low" | "l" => name("low"),
        "close" | "c" => name("close"),
        "volume" | "v" => name("volume"),
        "avg" | "average" => typical(),
        "true" => Expr::Truth(true),
        "false" => Expr::Truth(false),
        "null" => Expr::Missing,
        "openint" | "oi" => return Err("FlintTrade's candles have no open interest".to_owned()),
        "barcount" => {
            return Err("it counts all candles, those that have not come yet too".to_owned());
        }
        "stoptypeloss" | "stopmodedisable" | "spsnochange" | "expandlast" | "expandclose" => {
            num(0.0)
        }
        "stoptypeprofit" | "stopmodepercent" | "stopmodebars" | "spsvalue" | "expandfirst"
        | "expandopen" => num(1.0),
        "stoptypetrailing" | "stopmodepoint" | "spspercentofequity" | "expandpoint" => num(2.0),
        "stoptypenbar" | "stopmoderisk" | "spspercentofposition" => num(3.0),
        "spsshares" => num(4.0),
        "backtestregular" => num(0.0),
        "sigscalein" | "sigscaleout" => {
            return Err(
                "it adds to an open position or closes a part of it, which isn't read yet"
                    .to_owned(),
            );
        }
        // A price the test's own settings give.
        "buyprice" | "sellprice" | "shortprice" | "coverprice" => {
            return Err(format!("it reads {own}, which the formula does not set"));
        }
        _ if period(&key).is_some() => num(period(&key).unwrap_or(0.0)),
        _ if ["color", "style", "shape", "chart", "param"]
            .iter()
            .any(|start| key.starts_with(start)) =>
        {
            return Ok(What::Style);
        }
        _ => return Err(format!("{own} has no value here")),
    };
    Ok(price.into())
}

/// Whether a function only draws, writes or tells the user something.
fn is_drawing(key: &str) -> bool {
    const WORDS: &[&str] = &[
        "title",
        "printf",
        "say",
        "playsound",
        "popupwindow",
        "sendemail",
        "error",
        "alertif",
        "writeif",
        "writeval",
        "strformat",
        "strleft",
        "strright",
        "strmid",
        "strreplace",
        "strtoupper",
        "strtolower",
        "strtrim",
        "strextract",
        "numtostr",
        "encodecolor",
        "name",
        "fullname",
        "date",
        "datetimetostr",
        "datetimeformat",
        "setbarsrequired",
        "setchartoptions",
        "setchartbkcolor",
        "setchartbkgradientfill",
        "setbarfillcolor",
        "setsortcolumns",
        "setformulaname",
        "enabletextoutput",
        "enablescript",
        "requesttimedrefresh",
        "requestmousemoverefresh",
        "addtocomposite",
        "colorrgb",
        "colorhsb",
        "colorblend",
        "getpricestyle",
        "getchartbkcolor",
        "getchartid",
        "fopen",
        "fclose",
        "fputs",
        "fmkdir",
        "fdelete",
        "clipboardset",
        "noteset",
        "optimizersetengine",
        "optimizersetoption",
        "getformulapath",
        "version",
        "datetime",
        "status",
        "now",
    ];
    const FAMILIES: &[&str] = &[
        "plot",
        "gfx",
        "gui",
        "_section",
        "_trace",
        "_default",
        "_param",
        "add",
        "staticvarset",
        "xychart",
        "paramcolor",
        "paramstyle",
        "paramtrigger",
        "voice",
    ];
    WORDS.contains(&key)
        || FAMILIES
            .iter()
            .any(|family| key.starts_with(family) && !key.starts_with("adline"))
}

fn candle(seconds: f64) -> Read<CandleSize> {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // checked to be in range
    match seconds {
        86_400.0 => Ok(CandleSize::Day),
        432_001.0 => Ok(CandleSize::Week),
        2_160_001.0 => Ok(CandleSize::Months(1)),
        _ if (60.0..86_400.0).contains(&seconds) && seconds % 60.0 == 0.0 => {
            Ok(CandleSize::Minutes((seconds / 60.0) as u16))
        }
        _ => Err("FlintTrade has no candles of that size".to_owned()),
    }
}

impl<'a> Reader<'a> {
    fn plain_number(&mut self, node: Option<&'a Node>, default: f64) -> Read<f64> {
        let Some(node) = node else {
            return Ok(default);
        };
        let what = self.value(node)?;
        let expr = self.number(what)?;
        plain(&expr).ok_or_else(|| "one of its values must be a plain number".to_owned())
    }

    fn input(&mut self, inputs: &'a [Node], index: usize) -> Read<Expr> {
        let node = inputs.get(index).ok_or("one of its values is missing")?;
        let what = self.value(node)?;
        self.number(what)
    }

    fn input_or(&mut self, inputs: &'a [Node], index: usize, default: f64) -> Read<Expr> {
        if index < inputs.len() {
            self.input(inputs, index)
        } else {
            Ok(num(default))
        }
    }

    fn question(&mut self, inputs: &'a [Node], index: usize) -> Read<Expr> {
        let node = inputs.get(index).ok_or("one of its values is missing")?;
        let what = self.value(node)?;
        self.truth(what)
    }

    /// A number of candles, which must stay the same.
    fn count(&mut self, inputs: &'a [Node], index: usize, default: Option<f64>) -> Read<Expr> {
        let expr = match default {
            Some(default) => self.input_or(inputs, index, default)?,
            None => self.input(inputs, index)?,
        };
        self.whole(expr)
    }

    fn whole(&mut self, expr: Expr) -> Read<Expr> {
        if self.is_data(&expr) {
            return Err("its number of candles changes from candle to candle".to_owned());
        }
        if let Expr::Name(own) = &expr {
            // A setting that counts candles is a whole number.
            let setting = self.file.settings.iter_mut().find(|set| set.name == *own);
            if let Some(setting) = setting
                && let SettingKind::Number {
                    value,
                    min,
                    max,
                    step,
                } = &setting.kind
            {
                if value.fract() != 0.0 {
                    return Err("its number of candles is not a whole number".to_owned());
                }
                let step = step.map(|step| step.max(1.0).round());
                setting.kind = whole_kind(*value, min.map(f64::ceil), max.map(f64::floor), step);
            }
            return Ok(expr);
        }
        let number = now(&expr, &self.settings)
            .ok_or("its number of candles can't be worked out before the start")?;
        if number.fract() == 0.0 {
            return Ok(expr);
        }
        self.changed("its number of candles is not whole, and is rounded down here");
        Ok(match plain(&expr) {
            Some(number) => num(number.floor()),
            None => call("floor", [expr]),
        })
    }

    /// A name for a value that is made on the way.
    fn part(&mut self, base: &str, value: Expr) -> Expr {
        if self.frame.is_some() {
            return value;
        }
        self.calculation(base, value)
    }

    pub fn library(&mut self, own: &str, key: &str, inputs: &'a [Node]) -> Read<What> {
        let naming = self.naming.take();
        if (key.starts_with("param") || key == "optimize")
            && let Some(found) = self.param(key, inputs, naming.clone())?
        {
            return Ok(found);
        }
        if is_drawing(key) {
            return Ok(What::Style);
        }
        // Only keeps what it is given from being shown.
        if key == "_n"
            && let [shown] = inputs
        {
            return self.value(shown);
        }
        if let Some(found) = self.trading(key, inputs)? {
            return Ok(found);
        }
        if key == "timenum" {
            return Ok(What::Time);
        }
        if key == "iif" {
            let when = self.question(inputs, 0)?;
            let side = |reader: &mut Self, index| -> Read<Expr> {
                match reader.value(inputs.get(index).ok_or("one of its values is missing")?)? {
                    What::Expr(expr) => Ok(expr),
                    other => reader.number(other),
                }
            };
            let (a, b) = match (side(self, 1), side(self, 2)) {
                (Ok(a), Ok(b)) => self.alike(a, b),
                (Err(reason), _) | (_, Err(reason)) => return Err(reason),
            };
            return Ok(pick(&when, a, b).into());
        }
        if matches!(key, "foreign" | "setforeign" | "restorepricearrays") {
            return self.foreign(key, inputs, naming.as_deref()).map(What::Expr);
        }
        if key.starts_with("timeframe") {
            return self
                .time_frame(key, inputs, naming.as_deref())
                .map(What::Expr);
        }
        if let Some(found) = self.signals(key, inputs)? {
            return Ok(found.into());
        }
        if let Some(found) = self.averages(key, inputs)? {
            return Ok(found.into());
        }
        if let Some(found) = self.one_candle(key, inputs)? {
            return Ok(found.into());
        }
        Err(match key {
            "zig"
            | "peak"
            | "trough"
            | "peakbars"
            | "troughbars"
            | "lastvalue"
            | "selectedvalue"
            | "endvalue"
            | "beginvalue"
            | "highestvisiblevalue"
            | "lowestvisiblevalue" => FUTURE.to_owned(),
            "relstrength" | "plotforeign" => {
                "it reads another instrument, which isn't read yet".to_owned()
            }
            "createobject"
            | "createstaticobject"
            | "gettradinginterface"
            | "internetopenurl"
            | "internetpostrequest"
            | "shellexecute" => "it talks to another program".to_owned(),
            _ => format!("{own} isn't read here yet"),
        })
    }

    /// The values a formula lets its user change.
    fn param(
        &mut self,
        key: &str,
        inputs: &'a [Node],
        naming: Option<String>,
    ) -> Read<Option<What>> {
        let label = match inputs.first() {
            Some(Node::Text(text)) => Some(text.trim().to_owned()),
            _ => None,
        };
        // The same words give the same value again.
        if let Some(label) = &label
            && let Some(known) = self
                .file
                .settings
                .iter()
                .find(|set| set.label.as_ref() == Some(label))
        {
            let known_name = name(&known.name);
            return Ok(Some(if matches!(known.kind, SettingKind::Clock { .. }) {
                What::Clock(known_name)
            } else {
                known_name.into()
            }));
        }
        let kind = match key {
            "param" | "optimize" => {
                let given = self.input(inputs, 1)?;
                let value =
                    now(&given, &self.settings).ok_or("its value must be a plain number")?;
                let min = self.plain_number(inputs.get(2), value)?;
                let max = self.plain_number(inputs.get(3), value)?;
                let step = self.plain_number(inputs.get(4), 1.0)?;
                let has = inputs.len() > 3 && min <= value && value <= max && min < max;
                let step = (step > 0.0).then_some(step);
                let numbers = [value, min, max, step.unwrap_or(1.0)];
                if numbers.iter().all(|own| own.fract() == 0.0) {
                    whole_kind(value, has.then_some(min), has.then_some(max), step)
                } else {
                    SettingKind::Number {
                        value,
                        min: has.then_some(min),
                        max: has.then_some(max),
                        step,
                    }
                }
            }
            "paramtoggle" => SettingKind::YesNo {
                value: self.plain_number(inputs.get(2), 0.0)? != 0.0,
            },
            "paramlist" => {
                let Some(Node::Text(words)) = inputs.get(1) else {
                    return Err("its choices can't be read".to_owned());
                };
                let by = if words.contains('|') { '|' } else { ',' };
                let options: Vec<String> = words.split(by).map(str::to_owned).collect();
                let index = self.plain_number(inputs.get(2), 0.0)?;
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let value = options.get(index as usize).cloned();
                SettingKind::Choice {
                    value: value.ok_or("its choice is not in its list")?,
                    options,
                }
            }
            "paramtime" => {
                let Some(Node::Text(time)) = inputs.get(1) else {
                    return Err("its time can't be read".to_owned());
                };
                if self.plain_number(inputs.get(2), 0.0)? != 0.0 {
                    return Err("its time is used as a text".to_owned());
                }
                let mut parts = time.split(':').map(|part| part.trim().parse::<u16>().ok());
                let (hour, minute) = (parts.next().flatten(), parts.next().flatten());
                let clock = hour
                    .zip(minute)
                    .filter(|own| own.0 < 24 && own.1 < 60)
                    .and_then(|own| Clock::from_minutes(own.0 * 60 + own.1));
                SettingKind::Clock {
                    value: clock.ok_or("its time can't be read")?,
                }
            }
            "paramfield" => {
                self.changed("the price it reads can be changed in the code, not as a setting");
                #[allow(clippy::cast_possible_truncation)] // a small number
                let field = self.plain_number(inputs.get(1), 3.0)? as i64;
                let own = match field {
                    0 => "open",
                    1 => "high",
                    2 => "low",
                    -1 | 3 => "close",
                    4 => return Ok(Some(typical().into())),
                    5 => "volume",
                    _ => return Err("it reads another indicator of the chart".to_owned()),
                };
                return Ok(Some(name(own).into()));
            }
            _ => return Ok(None),
        };
        let base = match (&naming, &label) {
            (Some(own), _) => names::plain(own),
            (None, Some(label)) => names::from_label(label),
            _ => "setting_".to_owned(),
        };
        let own = self.fresh(&base);
        let of = match &kind {
            SettingKind::Whole { value, .. } => {
                #[allow(clippy::cast_precision_loss)] // it came from such a number
                self.settings.insert(own.clone(), *value as f64);
                Kind::Number
            }
            SettingKind::Number { value, .. } => {
                self.settings.insert(own.clone(), *value);
                Kind::Number
            }
            SettingKind::YesNo { .. } => Kind::Truth,
            SettingKind::Choice { .. } => Kind::Text,
            SettingKind::Clock { .. } => Kind::Clock,
        };
        let setting = Setting {
            name: own,
            label: label.filter(|label| !label.is_empty()),
            comment: None,
            kind,
        };
        let setting = self.setting(setting, of);
        Ok(Some(if of == Kind::Clock {
            What::Clock(setting)
        } else {
            setting.into()
        }))
    }

    /// The calls that say how the test trades.
    fn trading(&mut self, key: &str, inputs: &'a [Node]) -> Read<Option<What>> {
        let is_own = matches!(
            key,
            "applystop"
                | "setoption"
                | "settradedelays"
                | "setpositionsize"
                | "setbacktestmode"
                | "setcustombacktestproc"
                | "enablerotationaltrading"
                | "setstopprecedence"
        );
        if !is_own {
            return Ok(None);
        }
        let at = self.at;
        self.fates[at].is_used = true;
        if self.unsure > 0 {
            return Err("it is inside an if, so whether it counts can't be told".to_owned());
        }
        match key {
            "settradedelays" => {
                let mut all = [0.0; 4];
                for (index, own) in all.iter_mut().enumerate() {
                    *own = self.plain_number(inputs.get(index), 0.0)?;
                }
                self.delays = Some((all, at));
            }
            "setpositionsize" => {
                let size = self.input(inputs, 0)?;
                let how = self.plain_number(inputs.get(1), 1.0)?;
                self.options
                    .insert(format!("size {how}"), (size.into(), at));
                self.options
                    .insert("size".to_owned(), (num(how).into(), at));
            }
            "setoption" => {
                let Some(Node::Text(word)) = inputs.first() else {
                    return Err("which option it sets can't be read".to_owned());
                };
                let value = self.value(inputs.get(1).ok_or("it has no value")?)?;
                self.option(&word.to_lowercase(), &value)?;
                self.options.insert(word.to_lowercase(), (value, at));
            }
            "setbacktestmode" => {
                if self.plain_number(inputs.first(), 0.0)? != 0.0 {
                    return Err("only AmiBroker's regular kind of test is read here".to_owned());
                }
            }
            "applystop" => {
                let kind = self.plain_number(inputs.first(), 0.0)?;
                let mode = self.plain_number(inputs.get(1), 1.0)?;
                let amount = self.input(inputs, 2)?;
                let exit = self.plain_number(inputs.get(3), 0.0)?;
                let follows = self.plain_number(inputs.get(4), 0.0)? != 0.0;
                for (index, none) in [(5, 0.0), (6, 0.0), (7, -1.0)] {
                    let own = self.plain_number(inputs.get(index), none)?;
                    #[allow(clippy::float_cmp)] // exactly the value for none
                    if own != none {
                        return Err("it waits some candles before it works or before the next entry, which isn't read yet".to_owned());
                    }
                }
                #[allow(clippy::float_cmp)] // whole numbers
                self.stops.retain(|own| own.kind != kind);
                if mode != 0.0 && plain(&amount) != Some(0.0) {
                    self.stops.push(Stop {
                        kind,
                        mode,
                        amount,
                        exit,
                        follows,
                        at,
                        from: self.reading.clone(),
                    });
                }
            }
            _ => return Err("it trades by rules of its own, which aren't read here".to_owned()),
        }
        Ok(Some(What::Style))
    }

    /// Whether an option of the test can be kept.
    fn option(&mut self, word: &str, value: &What) -> Read<()> {
        let number = match value {
            What::Expr(expr) => match expr {
                Expr::Truth(truth) => Some(f64::from(u8::from(*truth))),
                expr => plain(expr),
            },
            _ => None,
        };
        match word {
            "initialequity"
            | "allowsamebarexit"
            | "reversesignalforcesexit"
            | "activatestopsimmediately" => {
                number.ok_or("its value must be a plain number")?;
            }
            "holdminbars" | "holdmindays" | "earlyexitbars" | "earlyexitdays"
            | "settlementdelay"
                if number != Some(0.0) =>
            {
                return Err("it keeps trades open for some time, which isn't read yet".to_owned());
            }
            "maxopenpositions" | "maxopenlong" | "maxopenshort" | "worstrankheld" => {
                self.changed("the strategy trades one instrument here; start it on each one");
            }
            "commissionmode" | "commissionamount" | "interestrate" => {
                self.changed("FlintTrade works out the charges of your broker itself");
            }
            "accountmargin" | "futuresmode" if number != Some(100.0) && number != Some(0.0) => {
                self.changed("FlintTrade uses your broker's margin");
            }
            "allowpositionshrinking" | "minshares" | "minposvalue" | "usecustombacktestproc" => {
                self.changed("what happens when there is too little money is up to FlintTrade");
            }
            _ => {
                // How the report looks, or a setting that is off.
                let at = self.at;
                self.fates[at].is_used = false;
            }
        }
        Ok(())
    }

    /// Prices of another instrument: `Foreign` for one of them, and
    /// `SetForeign` for everything up to `RestorePriceArrays`.
    fn foreign(&mut self, key: &str, inputs: &'a [Node], naming: Option<&str>) -> Read<Expr> {
        let at = self.at;
        if key == "restorepricearrays" {
            if self.frame.as_ref().is_some_and(|frame| frame.of.is_some()) {
                self.fates[at].is_used = true;
            }
            self.frame = None;
            return Ok(Expr::Missing);
        }
        if self.is_inside() {
            return Err(super::loops::WHOLE.to_owned());
        }
        let own = self.file.prices.candle;
        let symbol = inputs.first().ok_or("it does not say which instrument")?;
        let of = match self.value(symbol)? {
            What::Text(symbol) => crate::symbols::named(&symbol),
            _ => Err("which instrument it reads can't be told".to_owned()),
        };
        if key == "setforeign" {
            self.fates[at].is_used = true;
            let is_inside = self.frame.is_some();
            // What is read until the prices come back is lost if this is.
            self.frame = Some(Frame {
                size: own,
                of: of.as_ref().ok().cloned(),
            });
            if is_inside {
                return Err("it reads another instrument on larger candles; put TimeFrameSet after SetForeign".to_owned());
            }
            return of.map(|of| {
                self.changed(&format!("it reads {of} here"));
                Expr::Missing
            });
        }
        let of = of?;
        if self.frame.is_some() {
            return Err("it reads another instrument inside other candles".to_owned());
        }
        let field = match inputs.get(1) {
            Some(Node::Text(field)) => match field.to_lowercase().as_str() {
                "o" => "open",
                "h" => "high",
                "l" => "low",
                "c" => "close",
                "v" => "volume",
                _ => return Err("FlintTrade's candles have no open interest".to_owned()),
            },
            _ => return Err("which price it reads can't be told".to_owned()),
        };
        self.changed(&format!("it reads {of} here"));
        let short = crate::symbols::short(&of);
        let base = naming.map_or_else(|| format!("{short}_{field}"), str::to_owned);
        let larger = Larger {
            candle: own,
            of: Some(of),
            previous: false,
        };
        Ok(self.larger(&base, name(field), larger))
    }

    fn time_frame(&mut self, key: &str, inputs: &'a [Node], naming: Option<&str>) -> Read<Expr> {
        let base = naming.unwrap_or("larger_candle").to_owned();
        let at = self.at;
        self.fates[at].is_used |= matches!(key, "timeframeset" | "timeframerestore");
        let of = self.frame.as_ref().and_then(|frame| frame.of.clone());
        match key {
            "timeframerestore" => {
                self.frame = of.map(|of| Frame {
                    size: self.file.prices.candle,
                    of: Some(of),
                });
                return Ok(Expr::Missing);
            }
            "timeframeset" => {
                // What is read until the prices come back is lost if this is.
                let size = self.plain_number(inputs.first(), 0.0).and_then(candle);
                self.frame = Some(Frame {
                    size: *size.as_ref().unwrap_or(&CandleSize::Week),
                    of: of.clone(),
                });
                let own = self.file.prices.candle;
                if size.as_ref() == Ok(&own) && of.is_none() {
                    self.frame = None;
                }
                return size.map(|_| Expr::Missing);
            }
            _ => {}
        }
        let is_price = key == "timeframegetprice";
        if !is_price && key != "timeframeexpand" {
            return Err("it makes larger candles by itself; TimeFrameSet is read here".to_owned());
        }
        let size = self.plain_number(inputs.get(1), 0.0).and_then(candle)?;
        let own = self.file.prices.candle;
        if size != own {
            let fits = match (own, size) {
                (CandleSize::Minutes(own), CandleSize::Minutes(size)) => size % own == 0,
                (CandleSize::Minutes(_), _)
                | (CandleSize::Day, CandleSize::Week | CandleSize::Months(_)) => true,
                _ => false,
            };
            if !fits {
                return Err(format!(
                    "candles of {size} can't be built from the strategy's own of {own}"
                ));
            }
        }
        let (value, mode) = if is_price {
            let Some(Node::Text(field)) = inputs.first() else {
                return Err("which price it reads can't be told".to_owned());
            };
            let field = match field.to_lowercase().as_str() {
                "o" => "open",
                "h" => "high",
                "l" => "low",
                "c" => "close",
                "v" => "volume",
                _ => return Err("FlintTrade's candles have no open interest".to_owned()),
            };
            let shift = self.plain_number(inputs.get(2), 0.0)?;
            if shift > 0.0 {
                return Err(FUTURE.to_owned());
            }
            let mode = self.plain_number(inputs.get(3), 1.0)?;
            (ago(name(field), num(-shift)), mode)
        } else {
            let mode = self.plain_number(inputs.get(2), 0.0)?;
            let frame = std::mem::replace(
                &mut self.frame,
                (size != own || of.is_some()).then(|| Frame {
                    size,
                    of: of.clone(),
                }),
            );
            let value = self.input(inputs, 0);
            self.frame = frame;
            (value?, mode)
        };
        if size == own && of.is_none() {
            return Ok(value);
        }
        if self.frame.as_ref().is_some_and(|frame| frame.size != own) {
            return Err("it reads one larger candle inside another".to_owned());
        }
        let larger = |previous| Larger {
            candle: size,
            of: of.clone(),
            previous,
        };
        match (mode, value) {
            (0.0, value) => Ok(self.larger(&base, value, larger(false))),
            // Seen from the larger candle's start: only what is known then.
            (1.0, Expr::Past { of, back }) if plain(&back).is_some_and(|back| back >= 1.0) => {
                let back = plain(&back).unwrap_or(1.0) - 1.0;
                let value = ago(*of, num(back));
                Ok(self.larger(&base, value, larger(true)))
            }
            (1.0, Expr::Name(own)) if own == "open" && size == CandleSize::Day => {
                Ok(self.part(&base, call("value_when", [name("new_day"), name("open")])))
            }
            (1.0, _) => Err("it sees the end of a larger candle from its start; read the candle before it, with -1".to_owned()),
            _ => Err("it has a value only on the last candle of each larger one, which isn't read yet".to_owned()),
        }
    }

    /// What looks back for the last time something was so.
    fn signals(&mut self, key: &str, inputs: &'a [Node]) -> Read<Option<Expr>> {
        Ok(Some(match key {
            "cross" => {
                let (a, b) = (self.input(inputs, 0)?, self.input(inputs, 1)?);
                call("crosses_above", [a, b])
            }
            "barssince" => {
                let when = self.question(inputs, 0)?;
                self.over("candles_since", [when])
            }
            "valuewhen" => {
                let when = self.question(inputs, 0)?;
                let value = self.input(inputs, 1)?;
                let count = self.plain_number(inputs.get(2), 1.0)?;
                if !(1.0..=10.0).contains(&count) || count.fract() != 0.0 {
                    return Err(FUTURE.to_owned());
                }
                let mut value = self.over("value_when", [when.clone(), value]);
                let mut left = count;
                while left > 1.0 {
                    value = self.over("value_when", [when.clone(), ago(value, num(1.0))]);
                    left -= 1.0;
                }
                value
            }
            "exrem" => {
                let (a, b) = (self.question(inputs, 0)?, self.question(inputs, 1)?);
                let a = self.part("signal", a);
                if self.is_kept(&a) || self.is_kept(&b) {
                    let on = self.latch(&a, &b);
                    let value = all([a.clone(), not(ago(on, num(1.0)))]);
                    self.first_only.push((value.clone(), a, b));
                    return Ok(Some(value));
                }
                let on = compare(
                    CompareOp::Below,
                    ago(call("candles_since", [a.clone()]), num(1.0)),
                    call(
                        "or_else",
                        [
                            ago(call("candles_since", [b.clone()]), num(1.0)),
                            add(name("candle_number"), num(1.0)),
                        ],
                    ),
                );
                let value = all([a.clone(), not(on)]);
                self.first_only.push((value.clone(), a, b));
                value
            }
            "flip" => {
                let (a, b) = (self.question(inputs, 0)?, self.question(inputs, 1)?);
                if self.is_kept(&a) || self.is_kept(&b) {
                    return Ok(Some(self.latch(&a, &b)));
                }
                below(
                    call("candles_since", [a]),
                    call(
                        "or_else",
                        [
                            call("candles_since", [b]),
                            add(name("candle_number"), num(1.0)),
                        ],
                    ),
                )
            }
            "hold" => {
                let when = self.question(inputs, 0)?;
                let count = self.count(inputs, 1, None)?;
                below(self.over("candles_since", [when]), count)
            }
            "ref" => {
                let what = self.value(inputs.first().ok_or("one of its values is missing")?)?;
                let of = match what {
                    What::Expr(expr) => expr,
                    other => self.number(other)?,
                };
                let by = self.input(inputs, 1)?;
                let back = crate::python::value::minus(by);
                let number = now(&back, &self.settings)
                    .ok_or("how far it looks back changes from candle to candle")?;
                if number < 0.0 {
                    return Err(FUTURE.to_owned());
                }
                ago(of, self.whole(back)?)
            }
            "gapup" => above(name("low"), ago(name("high"), num(1.0))),
            "gapdown" => below(name("high"), ago(name("low"), num(1.0))),
            "inside" => both(
                below(name("high"), ago(name("high"), num(1.0))),
                above(name("low"), ago(name("low"), num(1.0))),
            ),
            "outside" => both(
                above(name("high"), ago(name("high"), num(1.0))),
                below(name("low"), ago(name("low"), num(1.0))),
            ),
            "sumsince" => {
                let when = self.question(inputs, 0)?;
                let value = self.input(inputs, 1)?;
                if self.written_out(&when) != name("new_day") {
                    return Err(
                        "it adds up since something other than the day's start, which isn't read yet"
                            .to_owned(),
                    );
                }
                call("total_today", [value])
            }
            _ => return Ok(None),
        }))
    }

    /// What is worked out over several candles.
    fn averages(&mut self, key: &str, inputs: &'a [Node]) -> Read<Option<Expr>> {
        let simple = match key {
            "ma" => "sma",
            "ema" => "ema",
            "wma" => "wma",
            "hhv" => "highest",
            "llv" => "lowest",
            "hhvbars" => "candles_since_highest",
            "llvbars" => "candles_since_lowest",
            "sum" => "total",
            "wilders" => "rma",
            "rsia" => "rsi",
            _ => "",
        };
        if !simple.is_empty() {
            let of = self.input(inputs, 0)?;
            let period = self.count(inputs, 1, (key == "rsia").then_some(14.0))?;
            if matches!(key, "wilders" | "rsia") {
                self.changed(FADES);
            }
            return Ok(Some(self.over(simple, [of, period])));
        }
        let close = || name("close");
        Ok(Some(match key {
            "dema" | "tema" => {
                let of = self.input(inputs, 0)?;
                let period = self.count(inputs, 1, None)?;
                let ema = |of: Expr| call("ema", [of, period.clone()]);
                let one = self.part("ema_once", ema(of));
                let two = self.part("ema_twice", ema(one.clone()));
                if key == "dema" {
                    sub(mul(num(2.0), one), two)
                } else {
                    add(mul(num(3.0), sub(one, two.clone())), ema(two))
                }
            }
            "cum" => match self.input(inputs, 0)? {
                Expr::Number(1.0) => add(name("candle_number"), num(1.0)),
                of => call("total_so_far", [of]),
            },
            "stdev" => {
                let of = self.input(inputs, 0)?;
                let period = self.count(inputs, 1, None)?;
                if self.plain_number(inputs.get(2), 1.0)? == 0.0 {
                    return Err("it is the sample's deviation, which isn't read yet".to_owned());
                }
                deviation(&of, &period)
            }
            "bbandtop" | "bbandbot" => {
                let of = self.input(inputs, 0)?;
                let period = self.count(inputs, 1, Some(15.0))?;
                let width = self.input_or(inputs, 2, 2.0)?;
                let own = if key == "bbandtop" {
                    "bollinger_upper"
                } else {
                    "bollinger_lower"
                };
                call(own, [of, period, width])
            }
            "rsi" => {
                self.changed(FADES);
                call("rsi", [close(), self.count(inputs, 0, Some(14.0))?])
            }
            "atr" => {
                self.changed(FADES);
                call("atr", [self.count(inputs, 0, None)?])
            }
            "adx" | "pdi" | "mdi" => {
                self.changed(FADES);
                let period = self.count(inputs, 0, Some(14.0))?;
                let own = match key {
                    "adx" => "adx",
                    "pdi" => "plus_di",
                    _ => "minus_di",
                };
                call(own, [period])
            }
            "macd" | "signal" => {
                let fast = self.count(inputs, 0, Some(12.0))?;
                let slow = self.count(inputs, 1, Some(26.0))?;
                if key == "macd" {
                    call("macd", [close(), fast, slow])
                } else {
                    let signal = self.count(inputs, 2, Some(9.0))?;
                    call("macd_signal", [close(), fast, slow, signal])
                }
            }
            "cci" | "ccia" => {
                let (of, index) = if key == "cci" {
                    (typical(), 0)
                } else {
                    (self.input(inputs, 0)?, 1)
                };
                let period = self.count(inputs, index, Some(14.0))?;
                let of = self.part("typical_price", of);
                let mean = call("sma", [of.clone(), period.clone()]);
                let spread = call("mean_deviation", [of.clone(), period]);
                div(sub(of, mean), mul(num(0.015), spread))
            }
            "mfi" => {
                let period = self.count(inputs, 0, Some(14.0))?;
                let of = self.part("typical_price", typical());
                let flow = mul(of.clone(), name("volume"));
                let change = call("change", [of]);
                let sum = |op| {
                    let counts = compare(op, change.clone(), num(0.0));
                    let part = crate::pine::value::choose(counts, flow.clone(), num(0.0));
                    call("total", [part, period.clone()])
                };
                let rise = self.part("mfi_up", sum(CompareOp::Above));
                let fall = self.part("mfi_down", sum(CompareOp::Below));
                div(mul(num(100.0), rise.clone()), add(rise, fall))
            }
            "roc" => {
                let of = self.input(inputs, 0)?;
                let before = ago(of.clone(), self.count(inputs, 1, Some(12.0))?);
                if self.plain_number(inputs.get(2), 0.0)? != 0.0 {
                    return Err("it uses logarithms, which isn't read yet".to_owned());
                }
                mul(div(sub(of, before.clone()), before), num(100.0))
            }
            "stochk" | "stochd" => {
                self.changed("AmiBroker does not say how it smooths this; compare its values on a few candles");
                let period = self.count(inputs, 0, Some(14.0))?;
                let smooth = self.count(inputs, 1, Some(3.0))?;
                let own = call("stochastic_k", [period, smooth]);
                if key == "stochk" {
                    own
                } else {
                    call("sma", [own, self.count(inputs, 2, Some(3.0))?])
                }
            }
            "sar" => {
                let step = self.input_or(inputs, 0, 0.02)?;
                let max = self.input_or(inputs, 1, 0.2)?;
                self.changed(
                    "AmiBroker does not say how it starts this; the first candles can differ",
                );
                call("sar", [step, max])
            }
            "obv" => {
                self.changed(
                    "it counts from the first candle there is, so only its changes compare",
                );
                call("obv", [])
            }
            _ => return Ok(None),
        }))
    }

    fn one_candle(&mut self, key: &str, inputs: &'a [Node]) -> Read<Option<Expr>> {
        let simple = match key {
            "abs" | "sqrt" | "exp" | "log" | "floor" | "ceil" | "round" | "sign" => 1,
            "max" | "min" => 2,
            _ => 0,
        };
        if simple > 0 {
            let mut given = Vec::new();
            for index in 0..simple {
                given.push(self.input(inputs, index)?);
            }
            return Ok(Some(call(key, given)));
        }
        Ok(Some(match key {
            "int" => {
                let of = self.input(inputs, 0)?;
                match plain(&of) {
                    Some(number) => crate::pine::value::negative(number.trunc()),
                    None => mul(
                        call("sign", [of.clone()]),
                        call("floor", [call("abs", [of])]),
                    ),
                }
            }
            "frac" => {
                let of = self.input(inputs, 0)?;
                let whole = mul(
                    call("sign", [of.clone()]),
                    call("floor", [call("abs", [of.clone()])]),
                );
                sub(of, whole)
            }
            "log10" => {
                let of = self.input(inputs, 0)?;
                div(call("log", [of]), num(std::f64::consts::LN_10))
            }
            "nz" => {
                let of = self.input(inputs, 0)?;
                let other = self.input_or(inputs, 1, 0.0)?;
                call("or_else", [of, other])
            }
            "isnull" | "isempty" | "isnan" => call("is_missing", [self.input(inputs, 0)?]),
            "istrue" => self.question(inputs, 0)?,
            "barindex" => name("candle_number"),
            "hour" => name("hour"),
            "minute" => name("minute"),
            "second" => num(0.0),
            "day" => name("day_of_month"),
            "month" => name("month"),
            "year" => name("year"),
            "datenum" => date(),
            "dayofweek" => {
                // Sunday is 0 there and 7 here.
                pick(&equal(name("weekday"), num(7.0)), num(0.0), name("weekday"))
            }
            "interval" => num(match self.file.prices.candle {
                CandleSize::Minutes(minutes) => f64::from(minutes) * 60.0,
                CandleSize::Day => 86_400.0,
                CandleSize::Week => 432_001.0,
                CandleSize::Months(months) => 2_160_000.0 * f64::from(months) + 1.0,
            }),
            _ => return Ok(None),
        }))
    }
}

#[allow(clippy::cast_possible_truncation)] // checked to be whole
fn whole_kind(value: f64, min: Option<f64>, max: Option<f64>, step: Option<f64>) -> SettingKind {
    SettingKind::Whole {
        value: value as i64,
        min: min.map(|own| own as i64),
        max: max.map(|own| own as i64),
        step: step.map(|own| own as i64),
    }
}
