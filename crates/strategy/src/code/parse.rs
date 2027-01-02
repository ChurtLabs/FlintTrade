//! Reads a strategy from code.

use std::str::FromStr;

use flinttrade_core::Decimal;

use super::lex::{Kind, Token, lex, problem};
use crate::file::{
    Action, Branch, Calculation, CandleSize, Change, Clock, CompareOp, EmaStart, Entry, Expiry,
    Expr, FillTime, Holding, InstrumentRef, Item, Larger, Level, List, Loss, MAX_FILE_BYTES,
    MathOp, OptionPick, Part, PricePath, Problem, Protection, Remembered, Reversal, Right, Setting,
    SettingKind, Side, Size, Step, StrategyFile, SymbolRef, Trail,
};
use crate::words;

/// How deeply brackets and blocks may nest while reading.
const MAX_DEPTH: usize = 60;
/// The longest run of `+`, `*` and the like without brackets.
const MAX_CHAIN: usize = 200;

/// Reads a strategy written as code and checks it.
///
/// # Errors
///
/// The first line that can't be read, or every [`Problem`] of a strategy that
/// can.
pub fn read(code: &str) -> Result<StrategyFile, Vec<Problem>> {
    let (file, _) = parse(code).map_err(|error| vec![error])?;
    file.check()?;
    Ok(file)
}

/// As [`read`], with the line every part of the file was written on.
///
/// # Errors
///
/// What [`read`] gives, each with its line.
pub fn read_with_lines(code: &str) -> Result<(StrategyFile, Lines), Vec<Mistake>> {
    let (file, lines) = parse(code).map_err(|error| {
        vec![Mistake {
            line: error
                .place
                .strip_prefix("line ")
                .and_then(|line| line.parse().ok()),
            message: error.message,
        }]
    })?;
    match file.check() {
        Ok(()) => Ok((file, lines)),
        Err(problems) => Err(problems
            .into_iter()
            .map(|problem| Mistake {
                line: lines.of(&problem.place),
                message: problem.message,
            })
            .collect()),
    }
}

/// Reads one value, such as `ema(close, 9)`. Whether its names exist is for
/// the strategy it is put in to say.
///
/// # Errors
///
/// What is wrong with it.
pub fn read_value(code: &str) -> Result<Expr, Problem> {
    if code.contains(['\n', '\r', '#']) {
        return Err(problem(1, "write one value, on one line"));
    }
    let mut reader = Reader::new(lex(code.trim())?);
    let value = reader.expr()?;
    if *reader.peek() == Kind::Newline {
        reader.next();
    }
    if *reader.peek() == Kind::End {
        Ok(value)
    } else {
        reader.error("this should have ended here")
    }
}

/// The strategy in `code`, before its checks.
fn parse(code: &str) -> Result<(StrategyFile, Lines), Problem> {
    if code.len() > MAX_FILE_BYTES {
        return Err(problem(1, "the code is larger than 4 MB"));
    }
    let mut reader = Reader::new(lex(code)?);
    let file = reader.file()?;
    Ok((file, reader.lines))
}

/// Something wrong in code, and the line it is on when that is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mistake {
    /// From 1.
    pub line: Option<usize>,
    /// What is wrong, in plain words.
    pub message: String,
}

/// Which line each part of a file was written on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lines(Vec<(String, usize)>);

impl Lines {
    /// The line, from 1, that `place` (a JSON pointer, as in
    /// [`Problem::place`]) or the nearest part around it starts on.
    #[must_use]
    pub fn of(&self, place: &str) -> Option<usize> {
        let mut part = place;
        while !part.is_empty() {
            if let Some((_, line)) = self.0.iter().find(|(known, _)| known == part) {
                return Some(*line);
            }
            part = &part[..part.rfind('/')?];
        }
        None
    }

    /// The part written on `line`, from 1, or the last one before it.
    #[must_use]
    pub fn at(&self, line: usize) -> Option<&str> {
        self.0
            .iter()
            .filter(|(_, start)| *start <= line)
            .max_by_key(|(_, start)| *start)
            .map(|(place, _)| place.as_str())
    }
}

type Read<T> = Result<T, Problem>;

struct Reader {
    tokens: Vec<Token>,
    at: usize,
    depth: usize,
    /// Comments not yet given to anything.
    comments: Vec<String>,
    /// Where in the file what is read goes.
    place: String,
    lines: Lines,
}

/// One input of a call: its name, if written, its value and its line.
struct Given {
    name: Option<String>,
    value: Input,
    line: usize,
}

enum Input {
    Value(Expr),
    /// A number as written, for a setting or a price step.
    Number(String),
    List(Vec<Expr>),
}

impl Input {
    fn into_expr(self, line: usize) -> Read<Expr> {
        match self {
            Self::Value(value) => Ok(value),
            Self::Number(number) => Ok(Expr::Number(read_number(&number, line)?)),
            Self::List(_) => Err(problem(line, "a list can't be used here")),
        }
    }
}

fn read_number(number: &str, line: usize) -> Read<f64> {
    number
        .parse()
        .map_err(|_| problem(line, format!("{number} is not a number")))
}

/// The inputs of a call, taken one by one.
struct Inputs {
    of: String,
    given: Vec<Given>,
    line: usize,
}

impl Inputs {
    /// The unnamed inputs, at most `most`.
    fn unnamed(&mut self, most: usize) -> Read<Vec<Given>> {
        let count = self.given.iter().take_while(|g| g.name.is_none()).count();
        if count > most {
            let message = format!("{} takes named inputs here, such as lots=1", self.of);
            return Err(problem(self.line, message));
        }
        Ok(self.given.drain(..count).collect())
    }

    fn take(&mut self, name: &str) -> Option<Given> {
        let index = self
            .given
            .iter()
            .position(|given| given.name.as_deref() == Some(name))?;
        Some(self.given.remove(index))
    }

    fn expr(&mut self, name: &str) -> Read<Option<Expr>> {
        self.take(name)
            .map(|given| given.value.into_expr(given.line))
            .transpose()
    }

    fn text(&mut self, name: &str) -> Read<Option<String>> {
        self.take(name).map(into_text).transpose()
    }

    /// The option of an entry, such as `call(0, "week")`.
    fn option(&mut self) -> Read<Option<OptionPick>> {
        let line = self.line;
        let wrong = || {
            let expiries = Expiry::ALL.map(|expiry| format!("{:?}", expiry.code()));
            problem(
                line,
                format!(
                    "option is call(strikes, expiry) or put(strikes, expiry), such as call(0, \"week\"); the expiry is {}",
                    expiries.join(", ")
                ),
            )
        };
        let Some(given) = self.expr("option")? else {
            return Ok(None);
        };
        let Expr::Call { name, mut inputs } = given else {
            return Err(wrong());
        };
        let right = [Right::Call, Right::Put];
        let right = right.into_iter().find(|right| right.code() == name);
        let expiry = match inputs.pop() {
            Some(Expr::Text(code)) => Expiry::from_code(&code),
            _ => None,
        };
        match (right, inputs.pop(), expiry) {
            (Some(right), Some(strikes), Some(expiry)) if inputs.is_empty() => {
                Ok(Some(OptionPick {
                    right,
                    strikes,
                    expiry,
                }))
            }
            _ => Err(wrong()),
        }
    }

    /// A word read with `read`, or what it should have been.
    fn word<T>(
        &mut self,
        name: &str,
        read: impl Fn(&str) -> Option<T>,
        wanted: &str,
    ) -> Read<Option<T>> {
        let line = self.line;
        let Some(text) = self.text(name)? else {
            return Ok(None);
        };
        match read(&text) {
            Some(value) => Ok(Some(value)),
            None => Err(problem(
                line,
                format!("{name} must be {wanted}, not {text:?}"),
            )),
        }
    }

    fn count(&mut self, name: &str) -> Read<Option<u32>> {
        let Some(given) = self.take(name) else {
            return Ok(None);
        };
        match &given.value {
            Input::Number(number) => number.parse().ok(),
            _ => None,
        }
        .map(Some)
        .ok_or_else(|| problem(given.line, format!("{name} must be a whole number")))
    }

    /// One of `name`, `name_percent` and `name_price`.
    fn level(&mut self, name: &str) -> Read<Option<Level>> {
        let mut found = None;
        for (suffix, level) in [
            ("", Level::Points as fn(Expr) -> Level),
            ("_percent", Level::Percent),
            ("_price", Level::Price),
        ] {
            if let Some(value) = self.expr(&format!("{name}{suffix}"))?
                && found.replace(level(value)).is_some()
            {
                return Err(problem(self.line, format!("give {name} only one way")));
            }
        }
        Ok(found)
    }

    /// One of `name` and `name_percent`.
    fn loss(&mut self, name: &str) -> Read<Option<Loss>> {
        let money = self.expr(name)?.map(Loss::Money);
        let percent = self.expr(&format!("{name}_percent"))?.map(Loss::Percent);
        if money.is_some() && percent.is_some() {
            return Err(problem(self.line, format!("give {name} only one way")));
        }
        Ok(money.or(percent))
    }

    /// How much of an entry to close.
    fn part(&mut self) -> Read<Option<Part>> {
        let mut part = None;
        for (name, kind) in [
            ("percent", Part::Percent as fn(Expr) -> Part),
            ("units", Part::Units),
            ("lots", Part::Lots),
            ("total_units", Part::TotalUnits),
        ] {
            if let Some(size) = self.expr(name)?
                && part.replace(kind(size)).is_some()
            {
                return Err(problem(self.line, "give the size only one way"));
            }
        }
        Ok(part)
    }

    fn protection(&mut self) -> Read<Protection> {
        let stop = self.level("stop")?;
        let target = self.level("target")?;
        let by = self.level("trail")?;
        let after = self.level("trail_after")?;
        let trail = match (by, after) {
            (Some(by), after) => Some(Trail { by, after }),
            (None, Some(_)) => {
                return Err(problem(self.line, "trail_after needs a trail to start"));
            }
            (None, None) => None,
        };
        Ok(Protection {
            stop,
            target,
            trail,
        })
    }

    /// Refuses anything left over.
    fn done(self) -> Read<()> {
        match self.given.first() {
            None => Ok(()),
            Some(Given {
                name: Some(name),
                line,
                ..
            }) => {
                let message = format!("{} does not take {name}, or takes it once", self.of);
                Err(problem(*line, message))
            }
            Some(given) => Err(problem(
                given.line,
                format!("{} does not take this", self.of),
            )),
        }
    }
}

fn into_text(given: Given) -> Read<String> {
    match given.value {
        Input::Value(Expr::Text(text)) => Ok(text),
        Input::Value(Expr::Clock(clock)) => Ok(clock.to_string()),
        _ => Err(problem(given.line, "this needs text in quotes")),
    }
}

impl Reader {
    fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            at: 0,
            depth: 0,
            comments: Vec::new(),
            place: String::new(),
            lines: Lines::default(),
        }
    }

    /// Notes that `part` of the place being read starts on `line`.
    fn starts(&mut self, part: &str, line: usize) {
        self.lines.0.push((format!("{}{part}", self.place), line));
    }

    /// Reads `part` of the place being read.
    fn within<T>(&mut self, part: &str, read: impl FnOnce(&mut Self) -> Read<T>) -> Read<T> {
        let length = self.place.len();
        self.place.push_str(part);
        let done = read(self);
        self.place.truncate(length);
        done
    }

    fn peek(&self) -> &Kind {
        &self.tokens[self.at].kind
    }

    fn line(&self) -> usize {
        self.tokens[self.at].line
    }

    fn next(&mut self) -> Kind {
        let kind = self.tokens[self.at].kind.clone();
        // The last token is End, which stays.
        if self.at + 1 < self.tokens.len() {
            self.at += 1;
        }
        kind
    }

    fn error<T>(&self, message: impl Into<String>) -> Read<T> {
        Err(problem(self.line(), message))
    }

    fn is_mark(&self, mark: &str) -> bool {
        matches!(self.peek(), Kind::Mark(found) if *found == mark)
    }

    fn is_word(&self, word: &str) -> bool {
        matches!(self.peek(), Kind::Name(found) if found == word)
    }

    fn take_mark(&mut self, mark: &str) -> bool {
        let found = self.is_mark(mark);
        if found {
            self.next();
        }
        found
    }

    fn take_word(&mut self, word: &str) -> bool {
        let found = self.is_word(word);
        if found {
            self.next();
        }
        found
    }

    fn mark(&mut self, mark: &str) -> Read<()> {
        if self.take_mark(mark) {
            Ok(())
        } else {
            self.error(format!("expected {mark} here"))
        }
    }

    fn word(&mut self, word: &str) -> Read<()> {
        if self.take_word(word) {
            Ok(())
        } else {
            self.error(format!("expected {word} here"))
        }
    }

    fn name(&mut self) -> Read<String> {
        match self.next() {
            Kind::Name(name) => Ok(name),
            _ => {
                self.at = self.at.saturating_sub(1);
                self.error("expected a name here")
            }
        }
    }

    /// The end of a line, and any comment before it.
    fn end_line(&mut self) -> Read<()> {
        while let Kind::Comment(text) = self.peek() {
            self.comments.push(text.clone());
            self.next();
        }
        if *self.peek() == Kind::Newline {
            self.next();
            Ok(())
        } else {
            self.error("this line should have ended here")
        }
    }

    /// Gathers comments standing on lines of their own.
    fn gather_comments(&mut self) {
        while let Kind::Comment(text) = self.peek() {
            self.comments.push(text.clone());
            self.next();
        }
    }

    /// The comments gathered so far, as one.
    fn comment(&mut self) -> Option<String> {
        let comments = std::mem::take(&mut self.comments);
        (!comments.is_empty()).then(|| comments.join("\n"))
    }

    fn deeper<T>(&mut self, read: impl FnOnce(&mut Self) -> Read<T>) -> Read<T> {
        if self.depth == MAX_DEPTH {
            return self.error("this is nested too deeply; give a part of it a name of its own");
        }
        self.depth += 1;
        let done = read(self);
        self.depth -= 1;
        done
    }

    fn file(&mut self) -> Read<StrategyFile> {
        self.gather_comments();
        if !self.is_word("strategy") {
            return self
                .error("start with strategy(\"name\", candle=\"15m\", holding=\"intraday\")");
        }
        let mut file = self.header()?;
        let mut seen = Vec::new();
        loop {
            self.gather_comments();
            let once = ["exits", "test", "def"]
                .into_iter()
                .find(|word| self.is_word(word));
            if let Some(word) = once {
                if seen.contains(&word) {
                    return self.error("this is written twice");
                }
                seen.push(word);
            }
            match once {
                Some("exits") => self.exits(&mut file)?,
                Some("test") => self.test(&mut file)?,
                Some(_) => self.rules(&mut file)?,
                None if *self.peek() == Kind::End => break,
                None if seen.contains(&"def") => {
                    return self
                        .error("nothing comes after the rules; indent this to add it to them");
                }
                None => self.assignment(&mut file)?,
            }
        }
        if !seen.contains(&"def") {
            return self.error("the rules are missing: add def on_candle():");
        }
        if let Some(text) = self.comment() {
            add_note(&mut file.rules, text);
        }
        Ok(file)
    }

    fn header(&mut self) -> Read<StrategyFile> {
        for part in ["/name", "/comment", "/prices"] {
            self.starts(part, self.line());
        }
        let mut inputs = self.call()?;
        let line = inputs.line;
        let name = match inputs.unnamed(1)?.pop() {
            Some(given) => into_text(given)?,
            None => return Err(problem(line, "give the strategy a name first")),
        };
        let candle = inputs
            .word(
                "candle",
                CandleSize::from_code,
                "a candle such as \"15m\" or \"1d\"",
            )?
            .ok_or_else(|| problem(line, "say which candles it uses, such as candle=\"15m\""))?;
        let mut file = StrategyFile::new(&name, candle);
        let holding = |word: &str| match word {
            "intraday" => Some(Holding::Intraday),
            "overnight" => Some(Holding::Overnight),
            _ => None,
        };
        file.prices.holding = inputs
            .word("holding", holding, "\"intraday\" or \"overnight\"")?
            .ok_or_else(|| problem(line, "say holding=\"intraday\" or holding=\"overnight\""))?;
        file.prices.instrument = inputs
            .text("instrument")?
            .map(|code| InstrumentRef::from_code(&code))
            .transpose()
            .map_err(|message| problem(line, message))?;
        inputs.done()?;
        self.end_line()?;
        file.comment = self.comment();
        Ok(file)
    }

    fn exits(&mut self, file: &mut StrategyFile) -> Read<()> {
        self.starts("/exits", self.line());
        let mut inputs = self.call()?;
        let exits = &mut file.exits;
        exits.protection = inputs.protection()?;
        exits.square_off =
            inputs.word("square_off", Clock::from_code, "a time such as \"15:15\"")?;
        exits.last_entry =
            inputs.word("last_entry", Clock::from_code, "a time such as \"14:30\"")?;
        exits.entries_per_day = inputs.count("entries_per_day")?;
        exits.day_loss = inputs.loss("day_loss")?;
        exits.drawdown = inputs.loss("drawdown")?;
        exits.orders_per_day = inputs.expr("orders_per_day")?;
        exits.losing_days = inputs.expr("losing_days")?;
        exits.open_entries = inputs.count("open_entries")?.unwrap_or(exits.open_entries);
        inputs.done()?;
        self.end_line()?;
        exits.comment = self.comment();
        Ok(())
    }

    fn test(&mut self, file: &mut StrategyFile) -> Read<()> {
        self.starts("/test", self.line());
        let mut inputs = self.call()?;
        let test = &mut file.test;
        let fill = "\"next_open\" or \"same_close\"";
        test.fill = inputs
            .word("fill", FillTime::from_code, fill)?
            .unwrap_or(test.fill);
        let path = "\"worst_first\" or \"nearest_first\"";
        test.path = inputs
            .word("path", PricePath::from_code, path)?
            .unwrap_or(test.path);
        let start = "\"average\" or \"first_value\"";
        test.ema_start = inputs
            .word("ema_start", EmaStart::from_code, start)?
            .unwrap_or(test.ema_start);
        if let Some(given) = inputs.take("tick") {
            let Input::Number(number) = &given.value else {
                return Err(problem(given.line, "tick must be a number such as 0.05"));
            };
            let tick = Decimal::from_str(number)
                .map_err(|_| problem(given.line, format!("{number} can't be a price step")))?;
            test.tick = Some(tick);
        }
        test.slippage = inputs.count("slippage")?;
        let reversal = "\"when_filled\" or \"when_placed\"";
        test.reversal = inputs
            .word("reversal", Reversal::from_code, reversal)?
            .unwrap_or(test.reversal);
        inputs.done()?;
        self.end_line()?;
        test.comment = self.comment();
        Ok(())
    }

    fn rules(&mut self, file: &mut StrategyFile) -> Read<()> {
        self.starts("/rules_comment", self.line());
        self.word("def")?;
        self.word("on_candle")?;
        self.mark("(")?;
        self.mark(")")?;
        self.block_header()?;
        file.rules_comment = self.comment();
        file.rules = self.within("/rules", Self::block)?;
        Ok(())
    }

    /// A setting, a calculation or a remembered value.
    fn assignment(&mut self, file: &mut StrategyFile) -> Read<()> {
        let written = self.line();
        let name = self.name()?;
        if !self.is_mark("=") {
            return self.error("only named values go here; put rules under def on_candle():");
        }
        self.mark("=")?;
        if self.is_word("setting") {
            let kind_and_label = self.setting()?;
            self.end_line()?;
            let (kind, label) = kind_and_label;
            self.starts(&format!("/settings/{}", file.settings.len()), written);
            file.settings.push(Setting {
                name,
                label,
                comment: self.comment(),
                kind,
            });
        } else if self.is_word("remember") {
            let mut inputs = self.call()?;
            let line = inputs.line;
            let start = match inputs.unnamed(1)?.pop() {
                Some(given) => given.value.into_expr(given.line)?,
                None => return Err(problem(line, "say what it starts as, such as remember(0)")),
            };
            inputs.done()?;
            self.end_line()?;
            self.starts(&format!("/remembered/{}", file.remembered.len()), written);
            file.remembered.push(Remembered {
                name,
                comment: self.comment(),
                start,
            });
        } else if self.is_word("list") {
            let mut inputs = self.call()?;
            let line = inputs.line;
            let of = inputs.unnamed(1)?.pop().map(into_text).transpose()?;
            let of = of.and_then(|word| Item::from_code(&word)).ok_or_else(|| {
                problem(
                    line,
                    "say what it holds: \"number\", \"yes_no\", \"word\" or \"time\"",
                )
            })?;
            inputs.done()?;
            self.end_line()?;
            self.starts(&format!("/lists/{}", file.lists.len()), written);
            file.lists.push(List {
                name,
                comment: self.comment(),
                of,
            });
        } else {
            let (larger, value) = if self.is_word("larger") || self.is_word("other") {
                let (larger, value) = self.larger()?;
                (Some(larger), value)
            } else {
                (None, self.expr()?)
            };
            self.end_line()?;
            self.starts(
                &format!("/calculations/{}", file.calculations.len()),
                written,
            );
            file.calculations.push(Calculation {
                name,
                comment: self.comment(),
                larger,
                value,
            });
        }
        Ok(())
    }

    /// A calculation on larger candles.
    fn larger(&mut self) -> Read<(Larger, Expr)> {
        let is_other = self.is_word("other");
        let mut inputs = self.call()?;
        let line = inputs.line;
        let mut given = inputs.unnamed(if is_other { 3 } else { 2 })?.into_iter();
        let of = if is_other { given.next() } else { None };
        let (Some(size), Some(value)) = (given.next(), given.next()) else {
            return Err(problem(
                line,
                if is_other {
                    "other needs a symbol, a candle size and a value, such as other(\"NSE:TCS\", \"1d\", close)"
                } else {
                    "larger needs a candle size and a value, such as larger(\"1d\", close)"
                },
            ));
        };
        let of = of
            .map(|of| SymbolRef::from_code(&into_text(of)?).map_err(|why| problem(line, &why)))
            .transpose()?;
        let candle = into_text(size)
            .ok()
            .and_then(|code| CandleSize::from_code(&code))
            .ok_or_else(|| {
                problem(
                    line,
                    "the size is a candle such as \"60m\", \"1d\" or \"1mo\"",
                )
            })?;
        let value = value.value.into_expr(value.line)?;
        let previous = match inputs.expr("previous")? {
            None => false,
            Some(Expr::Truth(previous)) => previous,
            Some(_) => return Err(problem(line, "previous must be True or False")),
        };
        inputs.done()?;
        let larger = Larger {
            candle,
            of,
            previous,
        };
        Ok((larger, value))
    }

    fn setting(&mut self) -> Read<(SettingKind, Option<String>)> {
        let mut inputs = self.call()?;
        let line = inputs.line;
        let Some(first) = inputs.unnamed(1)?.pop() else {
            return Err(problem(line, "give the setting a value first"));
        };
        let kind = match first.value {
            Input::Number(value) => {
                let mut bound = |name: &str| -> Read<Option<(String, usize)>> {
                    match inputs.take(name) {
                        None => Ok(None),
                        Some(Given {
                            value: Input::Number(number),
                            line,
                            ..
                        }) => Ok(Some((number, line))),
                        Some(given) => Err(problem(given.line, format!("{name} must be a number"))),
                    }
                };
                let bounds = [bound("min")?, bound("max")?, bound("step")?];
                let whole = value.parse::<i64>();
                let as_whole = |bound: &Option<(String, usize)>| match bound {
                    None => Some(None),
                    Some((number, _)) => number.parse::<i64>().ok().map(Some),
                };
                let wholes = [&bounds[0], &bounds[1], &bounds[2]].map(as_whole);
                if let (Ok(value), [Some(min), Some(max), Some(step)]) = (whole, wholes) {
                    SettingKind::Whole {
                        value,
                        min,
                        max,
                        step,
                    }
                } else {
                    let number = |bound: &Option<(String, usize)>| {
                        bound
                            .as_ref()
                            .map(|(number, line)| read_number(number, *line))
                            .transpose()
                    };
                    SettingKind::Number {
                        value: read_number(&value, line)?,
                        min: number(&bounds[0])?,
                        max: number(&bounds[1])?,
                        step: number(&bounds[2])?,
                    }
                }
            }
            Input::Value(Expr::Truth(value)) => SettingKind::YesNo { value },
            Input::Value(Expr::Clock(value)) => SettingKind::Clock { value },
            Input::Value(Expr::Text(value)) => {
                let Some(Given {
                    value: Input::List(options),
                    ..
                }) = inputs.take("options")
                else {
                    return Err(problem(
                        line,
                        "list its choices, such as options=[\"a\", \"b\"]",
                    ));
                };
                let options = options
                    .into_iter()
                    .map(|option| match option {
                        Expr::Text(text) => Ok(text),
                        Expr::Clock(clock) => Ok(clock.to_string()),
                        _ => Err(problem(line, "each choice is text in quotes")),
                    })
                    .collect::<Read<Vec<String>>>()?;
                SettingKind::Choice { value, options }
            }
            _ => {
                return Err(problem(
                    line,
                    "a setting is a number, True or False, a time or text",
                ));
            }
        };
        let label = inputs.text("label")?;
        inputs.done()?;
        Ok((kind, label))
    }

    /// The `:` that starts a block, and the end of its line.
    fn block_header(&mut self) -> Read<()> {
        self.mark(":")?;
        self.end_line()
    }

    fn block(&mut self) -> Read<Vec<Step>> {
        self.deeper(|reader| {
            if *reader.peek() != Kind::Indent {
                return reader.error("indent the lines that belong here, or write pass");
            }
            reader.next();
            let mut steps = Vec::new();
            loop {
                reader.gather_comments();
                match reader.peek() {
                    Kind::Dedent => {
                        reader.next();
                        break;
                    }
                    Kind::Indent => return reader.error("this line is indented too far"),
                    _ => {
                        let line = reader.line();
                        let place = format!("/{}", steps.len());
                        if let Some(step) = reader.within(&place, Self::step)? {
                            reader.starts(&place, line);
                            steps.push(step);
                        }
                    }
                }
            }
            // The comments before the dedent are this block's.
            if let Some(text) = reader.comment() {
                add_note(&mut steps, text);
            }
            Ok(steps)
        })
    }

    fn step(&mut self) -> Read<Option<Step>> {
        let line = self.line();
        let Kind::Name(word) = self.peek().clone() else {
            return self.error("a rule starts with a word such as if or buy");
        };
        let action = match word.as_str() {
            "pass" => {
                self.next();
                self.end_line()?;
                return Ok(None);
            }
            "if" => {
                self.next();
                let when = self.expr()?;
                self.block_header()?;
                let comment = self.comment();
                let action = self.if_blocks(when)?;
                return Ok(Some(Step { comment, action }));
            }
            "for" => {
                self.next();
                let counter = self.name()?;
                self.word("in")?;
                if !self.is_word("range") {
                    return self.error("repeat over range(from, to)");
                }
                let mut inputs = self.call()?;
                let mut bounds = inputs.unnamed(2)?;
                inputs.done()?;
                let Some(to) = bounds.pop() else {
                    return Err(problem(line, "range needs a number to stop before"));
                };
                let to = to.value.into_expr(to.line)?;
                let from = match bounds.pop() {
                    Some(from) => from.value.into_expr(from.line)?,
                    None => Expr::Number(0.0),
                };
                self.block_header()?;
                let comment = self.comment();
                let body = self.within("/action/repeat/do", Self::block)?;
                let action = Action::Repeat {
                    counter,
                    from,
                    to,
                    body,
                };
                return Ok(Some(Step { comment, action }));
            }
            "break" => {
                self.next();
                Action::Leave
            }
            "buy" => self.enter(Side::Buy)?,
            "sell" => self.enter(Side::Sell)?,
            "protect" => {
                let mut inputs = self.call()?;
                let id = inputs.text("id")?;
                let name = inputs.text("name")?;
                let part = inputs.part()?;
                let protection = inputs.protection()?;
                inputs.done()?;
                Action::Protect {
                    id,
                    name,
                    part,
                    protection,
                }
            }
            "close_position" => {
                let (mut inputs, id) = self.id_first()?;
                let part = inputs.part()?;
                inputs.done()?;
                Action::Close { id, part }
            }
            "cancel" => Action::Cancel {
                id: self.only_id()?,
            },
            "not_converted" => {
                let mut inputs = self.call()?;
                let source = inputs.unnamed(1)?.pop().map(into_text).transpose()?;
                let (Some(source), Some(reason)) = (source, inputs.text("reason")?) else {
                    return Err(problem(line, "not_converted takes the line and a reason"));
                };
                inputs.done()?;
                Action::NotConverted { source, reason }
            }
            "elif" | "else" => return self.error(format!("there is no if for this {word}")),
            "while" => return self.error("repeat with for i in range(from, to)"),
            _ => {
                self.next();
                if self.take_mark(".") {
                    Action::Change {
                        list: word,
                        how: self.change()?,
                    }
                } else {
                    if !self.is_mark("=") {
                        return self.error(format!("{word} is not a rule; rules are buy, sell, protect, close_position, cancel, if, for and name = value"));
                    }
                    self.next();
                    Action::Set {
                        name: word,
                        value: self.expr()?,
                    }
                }
            }
        };
        self.end_line()?;
        Ok(Some(Step {
            comment: self.comment(),
            action,
        }))
    }

    /// What to do with a list, after its name and the point.
    fn change(&mut self) -> Read<Change> {
        let Kind::Name(word) = self.peek().clone() else {
            return self.error("say what to do with the list, such as add(close)");
        };
        let (least, most) = match word.as_str() {
            "clear" | "sort" | "reverse" => (0, 0),
            "add" | "remove" => (1, 1),
            "insert" | "replace" | "fill" => (2, 2),
            "copy" => (2, 3),
            _ => {
                return self.error(format!("a list has no {word}; it has add, insert, replace, remove, clear, fill, copy, sort and reverse"));
            }
        };
        let mut inputs = self.call()?;
        let line = inputs.line;
        let given = inputs.unnamed(most)?;
        if given.len() < least {
            return Err(problem(line, format!("{word} needs {least} inputs")));
        }
        let mut given = given
            .into_iter()
            .map(|given| given.value.into_expr(given.line))
            .collect::<Read<Vec<Expr>>>()?
            .into_iter();
        let mut next = || given.next().unwrap_or(Expr::Missing);
        let how = match word.as_str() {
            "add" => Change::Add(next()),
            "remove" => Change::Remove(next()),
            "insert" => Change::Insert {
                at: next(),
                value: next(),
            },
            "replace" => Change::Replace {
                at: next(),
                value: next(),
            },
            "fill" => Change::Fill {
                times: next(),
                value: next(),
            },
            "copy" => {
                let Expr::Name(of) = next() else {
                    return Err(problem(line, "copy starts with the name of a list"));
                };
                Change::Copy {
                    of,
                    from: next(),
                    to: given.next(),
                }
            }
            "sort" => Change::Sort {
                down: match inputs.expr("down")? {
                    None => false,
                    Some(Expr::Truth(down)) => down,
                    Some(_) => return Err(problem(line, "down must be True or False")),
                },
            },
            "clear" => Change::Clear,
            _ => Change::Reverse,
        };
        inputs.done()?;
        Ok(how)
    }

    /// The blocks of an `if` whose question has been read.
    fn if_blocks(&mut self, when: Expr) -> Read<Action> {
        let then = self.within("/action/if/do", Self::block)?;
        let mut otherwise_if = Vec::new();
        let mut otherwise = Vec::new();
        loop {
            // Comments here belong to the elif or else, if one follows, and
            // to the next step if not.
            self.gather_comments();
            let line = self.line();
            if self.take_word("elif") {
                let when = self.expr()?;
                self.block_header()?;
                let comment = self.comment();
                let place = format!("/action/if/otherwise_if/{}", otherwise_if.len());
                self.starts(&place, line);
                let then = self.within(&format!("{place}/do"), Self::block)?;
                otherwise_if.push(Branch {
                    comment,
                    when,
                    then,
                });
                continue;
            }
            if self.take_word("else") {
                self.block_header()?;
                // An else has no comment of its own; its first step takes it.
                self.starts("/action/if/otherwise", line);
                otherwise = self.within("/action/if/otherwise", Self::block)?;
            }
            break;
        }
        Ok(Action::If {
            when,
            then,
            otherwise_if,
            otherwise,
        })
    }

    fn enter(&mut self, side: Side) -> Read<Action> {
        let mut inputs = self.call()?;
        let mut size = None;
        for (name, kind) in [
            ("lots", Size::Lots as fn(Expr) -> Size),
            ("units", Size::Units),
            ("money", Size::Money),
            ("equity_percent", Size::EquityPercent),
        ] {
            if let Some(value) = inputs.expr(name)?
                && size.replace(kind(value)).is_some()
            {
                return Err(problem(inputs.line, "give the size only one way"));
            }
        }
        let Some(size) = size else {
            return Err(problem(inputs.line, "say how much, such as lots=1"));
        };
        let entry = Entry {
            side,
            size,
            limit: inputs.expr("limit")?,
            trigger: inputs.expr("trigger")?,
            id: inputs.text("id")?,
            group: inputs.text("group")?,
            option: inputs.option()?,
            protection: inputs.protection()?,
        };
        inputs.done()?;
        Ok(Action::Enter(Box::new(entry)))
    }

    /// The name in a call that takes at most that.
    fn only_id(&mut self) -> Read<Option<String>> {
        let (inputs, id) = self.id_first()?;
        inputs.done()?;
        Ok(id)
    }

    /// The inputs of a call whose first may be a name.
    fn id_first(&mut self) -> Read<(Inputs, Option<String>)> {
        let mut inputs = self.call()?;
        let id = inputs.unnamed(1)?.pop().map(into_text).transpose()?;
        let id = match id {
            Some(id) => Some(id),
            None => inputs.text("id")?,
        };
        Ok((inputs, id))
    }

    /// A word and the inputs in brackets after it.
    fn call(&mut self) -> Read<Inputs> {
        let line = self.line();
        let of = self.name()?;
        self.mark("(")?;
        let mut given: Vec<Given> = Vec::new();
        while !self.take_mark(")") {
            let line = self.line();
            let named = matches!(self.peek(), Kind::Name(_))
                && matches!(
                    self.tokens.get(self.at + 1).map(|token| &token.kind),
                    Some(Kind::Mark("="))
                );
            let name = if named {
                let name = self.name()?;
                self.mark("=")?;
                Some(name)
            } else if given.last().is_some_and(|last| last.name.is_some()) {
                return self.error("inputs without a name go first");
            } else {
                None
            };
            let value = self.input()?;
            given.push(Given { name, value, line });
            if !self.is_mark(")") {
                self.mark(",")?;
            }
        }
        Ok(Inputs { of, given, line })
    }

    fn input(&mut self) -> Read<Input> {
        if self.take_mark("[") {
            let mut list = Vec::new();
            while !self.take_mark("]") {
                list.push(self.expr()?);
                if !self.is_mark("]") {
                    self.mark(",")?;
                }
            }
            return Ok(Input::List(list));
        }
        // A number on its own is kept as written: 9 and 9.0 are different
        // settings, and 0.05 is an exact price step.
        let (minus, at) = if self.is_mark("-") {
            ("-", self.at + 1)
        } else {
            ("", self.at)
        };
        if let Some(Kind::Number(number)) = self.tokens.get(at).map(|token| &token.kind)
            && let Some(Kind::Mark("," | ")")) = self.tokens.get(at + 1).map(|token| &token.kind)
        {
            let number = format!("{minus}{number}");
            self.at = at + 1;
            return Ok(Input::Number(number));
        }
        self.expr().map(Input::Value)
    }

    fn expr(&mut self) -> Read<Expr> {
        self.deeper(|reader| {
            let then = reader.any()?;
            if !reader.take_word("if") {
                return Ok(then);
            }
            let when = reader.any()?;
            reader.word("else")?;
            let otherwise = reader.expr()?;
            Ok(Expr::Choose {
                when: Box::new(when),
                then: Box::new(then),
                otherwise: Box::new(otherwise),
            })
        })
    }

    fn joined(
        &mut self,
        word: &str,
        part: fn(&mut Self) -> Read<Expr>,
        join: fn(Vec<Expr>) -> Expr,
    ) -> Read<Expr> {
        let first = part(self)?;
        if !self.is_word(word) {
            return Ok(first);
        }
        let mut parts = vec![first];
        while self.take_word(word) {
            parts.push(part(self)?);
        }
        Ok(join(parts))
    }

    fn any(&mut self) -> Read<Expr> {
        self.joined("or", Self::all, Expr::Any)
    }

    fn all(&mut self) -> Read<Expr> {
        self.joined("and", Self::not, Expr::All)
    }

    fn not(&mut self) -> Read<Expr> {
        if self.take_word("not") {
            return self.deeper(|reader| Ok(Expr::Not(Box::new(reader.not()?))));
        }
        let left = self.sum()?;
        let Some(op) = self.compare_op() else {
            return Ok(left);
        };
        self.next();
        let right = self.sum()?;
        if self.compare_op().is_some() {
            return self.error("compare two values at a time, joined with and");
        }
        Ok(Expr::Compare {
            op,
            left: Box::new(left),
            right: Box::new(right),
        })
    }

    fn compare_op(&self) -> Option<CompareOp> {
        match self.peek() {
            Kind::Mark(mark) => CompareOp::from_code(mark),
            _ => None,
        }
    }

    fn chain(&mut self, part: fn(&mut Self) -> Read<Expr>, ops: &[MathOp]) -> Read<Expr> {
        let mut left = part(self)?;
        for _ in 0..MAX_CHAIN {
            let op = match self.peek() {
                Kind::Mark(mark) => MathOp::from_code(mark).filter(|op| ops.contains(op)),
                _ => None,
            };
            let Some(op) = op else { return Ok(left) };
            self.next();
            let right = part(self)?;
            left = Expr::Math {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        self.error("this is too long; give a part of it a name of its own")
    }

    fn sum(&mut self) -> Read<Expr> {
        self.chain(Self::product, &[MathOp::Add, MathOp::Subtract])
    }

    fn product(&mut self) -> Read<Expr> {
        let ops = &[MathOp::Multiply, MathOp::Divide, MathOp::Remainder];
        self.chain(Self::minus, ops)
    }

    fn minus(&mut self) -> Read<Expr> {
        if !self.take_mark("-") {
            return self.past();
        }
        let line = self.line();
        // As in Python, `-1[2]` is the opposite of `1[2]`.
        let looks_back = matches!(
            self.tokens.get(self.at + 1).map(|token| &token.kind),
            Some(Kind::Mark("["))
        );
        if let Kind::Number(number) = self.peek().clone()
            && !looks_back
        {
            self.next();
            return Ok(Expr::Number(-read_number(&number, line)?));
        }
        self.deeper(|reader| Ok(Expr::Minus(Box::new(reader.minus()?))))
    }

    fn past(&mut self) -> Read<Expr> {
        let mut value = self.whole()?;
        for _ in 0..MAX_DEPTH {
            if !self.take_mark("[") {
                return Ok(value);
            }
            let back = self.expr()?;
            self.mark("]")?;
            value = Expr::Past {
                of: Box::new(value),
                back: Box::new(back),
            };
        }
        self.error("too many [ ] in a row")
    }

    fn whole(&mut self) -> Read<Expr> {
        let line = self.line();
        match self.peek().clone() {
            Kind::Number(number) => {
                self.next();
                Ok(Expr::Number(read_number(&number, line)?))
            }
            Kind::Text(text) => {
                self.next();
                Ok(Clock::from_code(&text).map_or(Expr::Text(text), Expr::Clock))
            }
            Kind::Mark("(") => {
                self.next();
                let value = self.expr()?;
                self.mark(")")?;
                Ok(value)
            }
            Kind::Name(name) => match name.as_str() {
                "True" | "False" => {
                    self.next();
                    Ok(Expr::Truth(name == "True"))
                }
                "None" => {
                    self.next();
                    Ok(Expr::Missing)
                }
                _ if name == "larger" || name == "other" => {
                    self.error(format!("give {name}(...) a name of its own"))
                }
                _ if matches!(
                    self.tokens.get(self.at + 1).map(|token| &token.kind),
                    Some(Kind::Mark("("))
                ) =>
                {
                    self.function()
                }
                _ if words::RESERVED.contains(&name.as_str()) => {
                    self.error(format!("{name} can't be used as a value"))
                }
                _ => {
                    self.next();
                    Ok(Expr::Name(name))
                }
            },
            _ => self.error("expected a value here"),
        }
    }

    /// A built-in calculation. Named inputs are put in their places.
    fn function(&mut self) -> Read<Expr> {
        let mut inputs = self.call()?;
        let name = inputs.of.clone();
        let Some(word) = words::find_call(&name) else {
            // An entry's option is written as a calculation. Anywhere else
            // the check refuses it.
            if [Right::Call, Right::Put].map(Right::code).contains(&&*name) {
                let given = inputs.unnamed(2)?.into_iter();
                let given = given.map(|given| given.value.into_expr(given.line));
                let values = given.collect::<Read<_>>()?;
                inputs.done()?;
                return Ok(Expr::Call {
                    name,
                    inputs: values,
                });
            }
            return Err(problem(
                inputs.line,
                format!("there is no calculation called {name}"),
            ));
        };
        let mut values = Vec::new();
        for given in inputs.unnamed(word.inputs.len())? {
            values.push(given.value.into_expr(given.line)?);
        }
        for (index, input) in word.inputs.iter().enumerate().skip(values.len()) {
            if inputs.given.is_empty() {
                break;
            }
            let value = match (inputs.expr(input.name)?, input.default) {
                (Some(value), _) => value,
                (None, Some(default)) => Expr::Number(default),
                (None, None) => {
                    return Err(problem(
                        inputs.line,
                        format!("{name} needs {}", word.inputs[index].name),
                    ));
                }
            };
            values.push(value);
        }
        inputs.done()?;
        Ok(Expr::Call {
            name,
            inputs: values,
        })
    }
}

/// Puts a comment at the end of a block.
fn add_note(steps: &mut Vec<Step>, text: String) {
    if let Some(Step {
        action: Action::Note(note),
        ..
    }) = steps.last_mut()
    {
        note.push('\n');
        note.push_str(&text);
    } else {
        steps.push(Action::Note(text).into());
    }
}
