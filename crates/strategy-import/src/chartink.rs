//! Reads Chartink scans.
//!
//! A scan is one long question about a share. [`convert`] turns it into an
//! entry rule: buy when the answer becomes yes. It has no orders and does not
//! say when to get out, so the strategy can't start until the user adds that.
//!
//! Chartink describes its formulas only by examples. This reads the formula
//! itself, as in `( {cash} ( latest close > latest sma( close,20 ) ) )`, and
//! the list of filters as copied from a scan's page. Whatever is not known by
//! name is refused by name.

mod words;

use flinttrade_strategy::StrategyFile;
use flinttrade_strategy::file::{
    Action, Calculation, CandleSize, CompareOp, Entry, Expr, Holding, Larger, Protection, Side,
    Size, Step,
};

use self::words::{Token, tokens};
use crate::pine::value::{
    above, add, below, call, choose, compare, div, equal, mul, name, not, num, past, sub,
};
use crate::report::{Line, Report};
use crate::{Import, Mark};

type Read<T> = Result<T, String>;

const FORMING: &str = "Chartink reads this larger candle while it is still being formed; here it is the last finished one";
const NO_EXIT: &str = "a scan does not say when to get out; add a stop, a target or a rule of your own, and then take this line away";
const ALONE: &str = "Chartink looks for shares that pass; here you pick the instrument, and the strategy buys one unit when it passes. Change the size to suit you.";
const UNCHECKED: &str = "Chartink publishes no full description of its formulas, so this was read from its examples. Compare a few days with the scan before you rely on it.";

/// A candle size and how many candles back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum When {
    Back(CandleSize, u32),
    /// So many candles from the day's first, which is 0.
    OfDay(CandleSize, u32),
    /// The last candle of the day before.
    DayBefore(CandleSize),
}

impl When {
    const fn candle(self) -> CandleSize {
        match self {
            Self::Back(candle, _) | Self::OfDay(candle, _) | Self::DayBefore(candle) => candle,
        }
    }
}

#[derive(Debug, Clone)]
enum Node {
    Number(f64),
    Measure(Option<When>, words::Measure, Vec<Node>),
    Math(char, Box<Node>, Box<Node>),
    Compare(CompareOp, Box<Node>, Box<Node>),
    /// The first goes over the second, or under it.
    Cross(bool, Box<Node>, Box<Node>),
    All(Vec<Node>),
    Any(Vec<Node>),
    Not(Box<Node>),
    /// One condition, by its place in the report.
    Condition(usize, Box<Node>),
    Failed(String),
}

/// Converts a Chartink scan: its formula, or its filters one on each line.
///
/// The answer always has a report, with a line for each condition. The
/// strategy, when there is one, always passes [`StrategyFile::check`].
#[must_use]
pub fn convert(source: &str) -> Import {
    let nothing = |note: &str| Import {
        strategy: None,
        report: Report {
            lines: source
                .lines()
                .enumerate()
                .map(|(index, line)| report_line(index, line, Mark::LeftOut))
                .collect(),
            notes: vec![note.to_owned()],
            is_strategy: false,
            is_draft: false,
            runs_as_is: false,
        },
        start_money: None,
    };
    let (text, joined) = match formula(source) {
        Ok(found) => found,
        Err(note) => return nothing(&note),
    };
    let mut parser = Parser {
        text: &text,
        tokens: tokens(&text),
        at: 0,
        conditions: Vec::new(),
        depth: 0,
    };
    let node = match parser.whole(joined) {
        Ok(node) => node,
        Err(problem) => {
            return nothing(&format!(
                "This is not a Chartink scan that can be read: {problem}."
            ));
        }
    };
    let mut lines: Vec<Line> = parser
        .conditions
        .iter()
        .enumerate()
        .map(|(index, text)| report_line(index, text, Mark::Converted))
        .collect();
    if lines.is_empty() {
        return nothing("There is no condition in this scan.");
    }

    let mut candles = Vec::new();
    sizes(&node, &mut candles);
    let minutes = |candle: &CandleSize| match candle {
        CandleSize::Minutes(minutes) => u32::from(*minutes),
        CandleSize::Day => 10_000,
        CandleSize::Week => 100_000,
        CandleSize::Months(months) => 1_000_000 * u32::from(*months),
    };
    candles.sort_by_key(minutes);
    let base = candles.first().copied().unwrap_or(CandleSize::Day);
    let mut file = StrategyFile::new("Scan", base);
    file.prices.holding = Holding::Overnight;
    let mut writer = Writer {
        file,
        base,
        lines: &mut lines,
        at: 0,
    };
    let passes = writer.question(&node).unwrap_or(Expr::Truth(false));
    let mut file = writer.file;
    if passes == Expr::Truth(true) {
        let mut import = nothing("No condition of this scan could be read.");
        import.report.lines = lines;
        return import;
    }
    let mut enter: Vec<Step> = lines
        .iter()
        .filter(|line| line.mark == Mark::NotConverted)
        .map(|line| {
            not_converted(
                &line.source,
                line.reasons.first().map_or("", String::as_str),
            )
        })
        .collect();
    let exit = "when to get out";
    let mut last = report_line(lines.len(), exit, Mark::NotConverted);
    last.reasons.push(NO_EXIT.to_owned());
    lines.push(last);
    let passes = match passes {
        long @ (Expr::All(_) | Expr::Any(_)) => {
            file.calculations.push(Calculation {
                name: "passes".to_owned(),
                comment: None,
                larger: None,
                value: long,
            });
            name("passes")
        }
        short => short,
    };
    let buy = Action::Enter(Box::new(Entry {
        option: None,
        side: Side::Buy,
        size: Size::Units(num(1.0)),
        limit: None,
        trigger: None,
        id: None,
        group: None,
        protection: Protection::default(),
    }));
    enter.push(
        Action::If {
            when: passes,
            then: vec![buy.into()],
            otherwise_if: Vec::new(),
            otherwise: Vec::new(),
        }
        .into(),
    );
    file.rules = vec![
        Action::If {
            when: equal(name("position"), num(0.0)),
            then: enter,
            otherwise_if: Vec::new(),
            otherwise: vec![not_converted(exit, NO_EXIT)],
        }
        .into(),
    ];
    if let Err(problems) = file.check() {
        let problem = problems.first().map(ToString::to_string);
        return nothing(&format!(
            "This scan could not be turned into a strategy: {}",
            problem.unwrap_or_default()
        ));
    }
    Import {
        strategy: Some(file),
        report: Report {
            lines,
            notes: vec![ALONE.to_owned(), UNCHECKED.to_owned()],
            is_strategy: true,
            is_draft: false,
            runs_as_is: false,
        },
        start_money: None,
    }
}

fn report_line(index: usize, source: &str, mark: Mark) -> Line {
    Line {
        number: index + 1,
        source: source.to_owned(),
        mark,
        reasons: Vec::new(),
    }
}

fn not_converted(source: &str, reason: &str) -> Step {
    Action::NotConverted {
        source: source.to_owned(),
        reason: reason.to_owned(),
    }
    .into()
}

/// The text to read, and how its lines belong together when it is a list of
/// filters.
fn formula(source: &str) -> Read<(String, Option<bool>)> {
    let is_heading = |line: &str| {
        let line = line.to_ascii_lowercase();
        line.contains("of the below filters")
    };
    let headings: Vec<&str> = source.lines().filter(|line| is_heading(line)).collect();
    let [heading] = headings.as_slice() else {
        return if headings.is_empty() {
            Ok((source.to_owned(), None))
        } else {
            Err("This scan has groups of filters inside each other, and a copied list does not show where a group ends. Copy the scan's formula instead.".to_owned())
        };
    };
    let is_any = heading.to_ascii_lowercase().contains("any of the below");
    let lines = source.lines().filter(|line| !is_heading(line));
    let lines: Vec<&str> = lines.filter(|line| !line.trim().is_empty()).collect();
    Ok((lines.join("\n"), Some(is_any)))
}

fn sizes(node: &Node, found: &mut Vec<CandleSize>) {
    match node {
        Node::Number(_) | Node::Failed(_) => {}
        Node::Measure(when, _, inputs) => {
            // What it reads inside is on candles of the same size.
            found.push(when.map_or(CandleSize::Day, When::candle));
            let _ = inputs;
        }
        Node::Math(_, a, b) | Node::Compare(_, a, b) | Node::Cross(_, a, b) => {
            sizes(a, found);
            sizes(b, found);
        }
        Node::All(parts) | Node::Any(parts) => parts.iter().for_each(|part| sizes(part, found)),
        Node::Not(inner) | Node::Condition(_, inner) => sizes(inner, found),
    }
}

struct Parser<'t> {
    text: &'t str,
    tokens: Vec<(Token, usize, usize)>,
    at: usize,
    conditions: Vec<String>,
    depth: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at).map(|(token, ..)| token)
    }

    fn is(&self, symbol: char) -> bool {
        self.peek() == Some(&Token::Symbol(symbol))
    }

    fn take(&mut self, symbol: char) -> bool {
        let is = self.is(symbol);
        self.at += usize::from(is);
        is
    }

    /// Takes these words when they come next.
    fn words(&mut self, all: &str) -> bool {
        let count = all.split(' ').count();
        let next = self.tokens.iter().skip(self.at).take(count);
        let is = next.len() == count
            && next
                .zip(all.split(' '))
                .all(|((token, ..), word)| matches!(token, Token::Word(own) if own == word));
        self.at += if is { count } else { 0 };
        is
    }

    fn number(&mut self) -> Option<f64> {
        let Some(Token::Number(number)) = self.peek() else {
            return None;
        };
        let number = *number;
        self.at += 1;
        Some(number)
    }

    fn whole(&mut self, joined: Option<bool>) -> Read<Node> {
        let node = match joined {
            None => self.any()?,
            Some(is_any) => {
                let mut parts = Vec::new();
                while self.peek().is_some() {
                    self.take_breaks();
                    let start = self.at;
                    if self.peek().is_some() {
                        parts.push(self.condition());
                    }
                    // A bracket that closes nothing, or an `and` by itself.
                    if self.at == start {
                        break;
                    }
                }
                if is_any {
                    Node::Any(parts)
                } else {
                    Node::All(parts)
                }
            }
        };
        self.take_breaks();
        if self.peek().is_some() {
            return Err("it has a bracket too many or too few".to_owned());
        }
        Ok(node)
    }

    fn take_breaks(&mut self) {
        while self.take('\n') {}
    }

    fn any(&mut self) -> Read<Node> {
        let mut parts = vec![self.all()?];
        while self.words("or") {
            parts.push(self.all()?);
        }
        Ok(match parts.pop() {
            Some(only) if parts.is_empty() => only,
            last => Node::Any(parts.into_iter().chain(last).collect()),
        })
    }

    fn all(&mut self) -> Read<Node> {
        let mut parts = vec![self.part()?];
        while self.words("and") {
            parts.push(self.part()?);
        }
        Ok(match parts.pop() {
            Some(only) if parts.is_empty() => only,
            last => Node::All(parts.into_iter().chain(last).collect()),
        })
    }

    fn part(&mut self) -> Read<Node> {
        if self.words("not") {
            let first = self.conditions.len();
            let inner = self.part()?;
            for condition in &mut self.conditions[first..] {
                condition.insert_str(0, "not ");
            }
            return Ok(Node::Not(Box::new(inner)));
        }
        // `{33619}` is the list of shares it looks through.
        if self.take('{') {
            while !self.take('}') {
                self.at += 1;
                if self.at > self.tokens.len() {
                    return Err("its list of shares has no end".to_owned());
                }
            }
        }
        if self.is('(') && self.is_group() {
            self.depth += 1;
            if self.depth > 40 {
                return Err("its groups are too deep".to_owned());
            }
            self.at += 1;
            let inner = self.any()?;
            self.depth -= 1;
            if !self.take(')') {
                return Err("a bracket has no end".to_owned());
            }
            return Ok(inner);
        }
        Ok(self.condition())
    }

    /// Whether the bracket here holds conditions, not a sum.
    fn is_group(&self) -> bool {
        let (mut depth, mut in_call) = (0_usize, None);
        for (index, (token, ..)) in self.tokens.iter().enumerate().skip(self.at) {
            match token {
                Token::Symbol('(') => {
                    depth += 1;
                    let is_call = index > self.at
                        && matches!(&self.tokens[index - 1].0, Token::Word(own)
                            if !matches!(own.as_str(), "and" | "or" | "not"));
                    if is_call && in_call.is_none() {
                        in_call = Some(depth);
                    }
                }
                Token::Symbol(')') => {
                    if in_call == Some(depth) {
                        in_call = None;
                    }
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return false;
                    }
                }
                Token::Symbol('<' | '>' | '=' | '!' | '{') if in_call.is_none() => return true,
                Token::Word(own)
                    if in_call.is_none()
                        && matches!(
                            own.as_str(),
                            "and"
                                | "or"
                                | "not"
                                | "greater"
                                | "less"
                                | "crossed"
                                | "crosses"
                                | "equals"
                                | "equal"
                        ) =>
                {
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    /// One comparison. What can't be read of it is passed over.
    fn condition(&mut self) -> Node {
        let start = self.at;
        let node = self.comparison().and_then(|node| {
            let ends = match self.peek() {
                None | Some(Token::Symbol(')' | '\n')) => true,
                Some(Token::Word(word)) => word == "and" || word == "or",
                _ => false,
            };
            if ends {
                Ok(node)
            } else {
                Err("something after it can't be read".to_owned())
            }
        });
        let node = node.unwrap_or_else(|reason| {
            self.at = start;
            self.pass_over();
            Node::Failed(reason)
        });
        let from = self.tokens.get(start).map_or(self.text.len(), |own| own.1);
        let to = self
            .at
            .checked_sub(1)
            .and_then(|last| self.tokens.get(last));
        let to = to.map_or(from, |own| own.2.max(from));
        let text = self.text[from..to].split_whitespace().collect::<Vec<_>>();
        self.conditions.push(text.join(" "));
        Node::Condition(self.conditions.len() - 1, Box::new(node))
    }

    fn pass_over(&mut self) {
        let mut depth = 0;
        while let Some(token) = self.peek() {
            match token {
                Token::Symbol('(') => depth += 1,
                Token::Symbol(')') if depth == 0 => return,
                Token::Symbol(')') => depth -= 1,
                Token::Symbol('\n') if depth == 0 => return,
                Token::Word(word) if depth == 0 && (word == "and" || word == "or") => return,
                _ => {}
            }
            self.at += 1;
        }
    }

    fn comparison(&mut self) -> Read<Node> {
        let left = Box::new(self.sum()?);
        for (own, is_up) in [
            ("crossed above", true),
            ("crosses above", true),
            ("crossed below", false),
            ("crosses below", false),
        ] {
            if self.words(own) {
                return Ok(Node::Cross(is_up, left, Box::new(self.sum()?)));
            }
        }
        let op = self.compare_op()?;
        Ok(Node::Compare(op, left, Box::new(self.sum()?)))
    }

    fn compare_op(&mut self) -> Read<CompareOp> {
        for (own, op) in [
            ("greater than or equal to", CompareOp::AtLeast),
            ("greater than equal to", CompareOp::AtLeast),
            ("greater than", CompareOp::Above),
            ("less than or equal to", CompareOp::AtMost),
            ("less than equal to", CompareOp::AtMost),
            ("less than", CompareOp::Below),
            ("not equal to", CompareOp::NotEqual),
            ("not equals", CompareOp::NotEqual),
            ("equal to", CompareOp::Equal),
            ("equals", CompareOp::Equal),
        ] {
            if self.words(own) {
                return Ok(op);
            }
        }
        let first = match self.peek() {
            Some(Token::Symbol(first @ ('<' | '>' | '=' | '!'))) => *first,
            _ => return Err("it compares nothing that can be read".to_owned()),
        };
        self.at += 1;
        let has_equal = self.take('=');
        Ok(match (first, has_equal) {
            ('>', true) => CompareOp::AtLeast,
            ('>', false) => CompareOp::Above,
            ('<', true) => CompareOp::AtMost,
            ('<', false) if self.take('>') => CompareOp::NotEqual,
            ('<', false) => CompareOp::Below,
            ('!', _) => CompareOp::NotEqual,
            _ => CompareOp::Equal,
        })
    }

    fn sum(&mut self) -> Read<Node> {
        let mut left = self.product()?;
        while let Some(Token::Symbol(op @ ('+' | '-'))) = self.peek() {
            let op = *op;
            self.at += 1;
            left = Node::Math(op, Box::new(left), Box::new(self.product()?));
        }
        Ok(left)
    }

    fn product(&mut self) -> Read<Node> {
        let mut left = self.value()?;
        while let Some(Token::Symbol(op @ ('*' | '/'))) = self.peek() {
            let op = *op;
            self.at += 1;
            left = Node::Math(op, Box::new(left), Box::new(self.value()?));
        }
        Ok(left)
    }

    fn value(&mut self) -> Read<Node> {
        self.depth += 1;
        if self.depth > 60 {
            return Err("it is too deep".to_owned());
        }
        let value = self.one_value();
        self.depth -= 1;
        value
    }

    fn one_value(&mut self) -> Read<Node> {
        if self.take('-') {
            let zero = Box::new(Node::Number(0.0));
            return Ok(Node::Math('-', zero, Box::new(self.value()?)));
        }
        if self.take('(') {
            let inner = self.sum()?;
            return if self.take(')') {
                Ok(inner)
            } else {
                Err("a bracket has no end".to_owned())
            };
        }
        // `Number 60` in a copied list.
        self.words("number");
        let when = self.when()?;
        if when.is_none()
            && let Some(number) = self.number()
        {
            return Ok(Node::Number(number));
        }
        let (measure, count) = {
            let words = self.tokens[self.at..]
                .iter()
                .map_while(|(token, ..)| match token {
                    Token::Word(word) => Some(word.as_str()),
                    _ => None,
                });
            words::find(&words.collect::<Vec<_>>())?
        };
        self.at += count;
        let mut inputs = Vec::new();
        if self.take('(') {
            while !self.take(')') {
                let input = self.sum()?;
                // `count( 5, 1 where close > open )`
                inputs.push(if self.words("where") {
                    self.comparison()?
                } else {
                    input
                });
                if !self.take(',') && !self.is(')') {
                    return Err("what is in its brackets can't be read".to_owned());
                }
            }
        }
        Ok(Node::Measure(when, measure, inputs))
    }

    /// `latest`, `1 day ago`, `[-1] 15 minute` and so on.
    fn when(&mut self) -> Read<Option<When>> {
        if self.words("latest") || self.words("daily") {
            return Ok(Some(When::Back(CandleSize::Day, 0)));
        }
        if self.words("weekly") {
            return Ok(Some(When::Back(CandleSize::Week, 0)));
        }
        for (word, months) in [("monthly", 1), ("quarterly", 3), ("yearly", 12)] {
            if self.words(word) {
                return Ok(Some(When::Back(CandleSize::Months(months), 0)));
            }
        }
        if self.take('[') {
            let is_of_day = self.take('=');
            let is_back = self.take('-');
            let count = self.number().ok_or("which candle it means can't be read")?;
            if !self.take(']') {
                return Err("which candle it means can't be read".to_owned());
            }
            let count = whole(count, 5000).ok_or("which candle it means can't be read")?;
            let candle = self.candle()?;
            return Ok(Some(match (is_of_day, is_back, count) {
                (false, true, count) | (false, false, count @ 0) => When::Back(candle, count),
                (true, false, count @ 1..) => When::OfDay(candle, count - 1),
                (true, true, 1) => When::DayBefore(candle),
                _ => return Err("which candle it means isn't read yet".to_owned()),
            }));
        }
        // `1 day ago`
        let start = self.at;
        if let Some(count) = self.number() {
            for (word, candle) in [
                ("day", CandleSize::Day),
                ("days", CandleSize::Day),
                ("week", CandleSize::Week),
                ("weeks", CandleSize::Week),
                ("month", CandleSize::Months(1)),
                ("months", CandleSize::Months(1)),
                ("quarter", CandleSize::Months(3)),
                ("quarters", CandleSize::Months(3)),
                ("year", CandleSize::Months(12)),
                ("years", CandleSize::Months(12)),
            ] {
                if self.words(&format!("{word} ago")) {
                    let count = whole(count, 5000).ok_or("how far back it looks can't be read")?;
                    return Ok(Some(When::Back(candle, count)));
                }
            }
        }
        self.at = start;
        Ok(None)
    }

    fn candle(&mut self) -> Read<CandleSize> {
        if self.words("daily") || self.words("day") {
            return Ok(CandleSize::Day);
        }
        if self.words("weekly") || self.words("week") {
            return Ok(CandleSize::Week);
        }
        for (own, other, months) in [
            ("monthly", "month", 1),
            ("quarterly", "quarter", 3),
            ("yearly", "year", 12),
        ] {
            if self.words(own) || self.words(other) {
                return Ok(CandleSize::Months(months));
            }
        }
        let count = self.number().ok_or("its candle size can't be read")?;
        let each = if self.words("minute") || self.words("minutes") {
            1
        } else if self.words("hour") || self.words("hours") {
            60
        } else {
            return Err("its candle size can't be read".to_owned());
        };
        whole(count, 1440)
            .and_then(|count| u16::try_from(count * each).ok())
            .filter(|minutes| (1..=1440).contains(minutes))
            .map(CandleSize::Minutes)
            .ok_or_else(|| "its candle size can't be read".to_owned())
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // checked
fn whole(number: f64, most: u32) -> Option<u32> {
    (number.fract() == 0.0 && (0.0..=f64::from(most)).contains(&number)).then_some(number as u32)
}

struct Writer<'l> {
    file: StrategyFile,
    base: CandleSize,
    lines: &'l mut Vec<Line>,
    /// The condition being written.
    at: usize,
}

impl Writer<'_> {
    /// A question as the rules ask it, or nothing when it can't be asked.
    fn question(&mut self, node: &Node) -> Read<Expr> {
        Ok(match node {
            Node::Condition(at, inner) => {
                self.at = *at;
                match self.question(inner) {
                    Ok(expr) => expr,
                    Err(reason) => {
                        let line = &mut self.lines[*at];
                        line.mark = Mark::NotConverted;
                        line.reasons = vec![reason];
                        Expr::Truth(true)
                    }
                }
            }
            Node::Failed(reason) => return Err(reason.clone()),
            Node::All(parts) | Node::Any(parts) => {
                let mut asks = Vec::new();
                for part in parts {
                    let ask = self.question(part)?;
                    // One that is missing says nothing; the file can't run.
                    if ask != Expr::Truth(true) {
                        asks.push(ask);
                    }
                }
                match (node, asks.len()) {
                    (_, 0) => Expr::Truth(true),
                    (_, 1) => asks.remove(0),
                    (Node::All(_), _) => Expr::All(asks),
                    _ => Expr::Any(asks),
                }
            }
            Node::Not(inner) => match self.question(inner)? {
                Expr::Truth(true) => Expr::Truth(true),
                ask => not(ask),
            },
            Node::Compare(op, a, b) => {
                let (a, b) = (self.value(a, 0)?, self.value(b, 0)?);
                compare(*op, a, b)
            }
            Node::Cross(is_up, a, b) => self.cross(*is_up, a, b)?,
            _ => return Err("it is a number, not a question".to_owned()),
        })
    }

    /// Over on this candle and not on the one before, each on its own size.
    fn cross(&mut self, is_up: bool, a: &Node, b: &Node) -> Read<Expr> {
        let mut candles = Vec::new();
        sizes(a, &mut candles);
        sizes(b, &mut candles);
        let is_plain = candles.iter().all(|own| *own == self.base);
        let now = (self.value(a, 0)?, self.value(b, 0)?);
        if is_plain {
            let word = if is_up {
                "crosses_above"
            } else {
                "crosses_below"
            };
            return Ok(call(word, [now.0, now.1]));
        }
        let before = (self.value(a, 1)?, self.value(b, 1)?);
        Ok(if is_up {
            Expr::All(vec![
                compare(CompareOp::AtMost, before.0, before.1),
                above(now.0, now.1),
            ])
        } else {
            Expr::All(vec![
                compare(CompareOp::AtLeast, before.0, before.1),
                below(now.0, now.1),
            ])
        })
    }

    /// A number on the strategy's own candles, or so many of the measure's
    /// candles earlier.
    fn value(&mut self, node: &Node, earlier: u32) -> Read<Expr> {
        match node {
            Node::Number(number) => Ok(num(*number)),
            Node::Math(op, a, b) => {
                let (a, b) = (self.value(a, earlier)?, self.value(b, earlier)?);
                Ok(math(*op, a, b))
            }
            Node::Measure(when, measure, inputs) => {
                let when = when.unwrap_or_else(|| {
                    // `abs( … )` and its like say nothing about the candle.
                    When::Back(CandleSize::Day, 0)
                });
                if measure.is_of_numbers() {
                    let inputs = inputs.iter().map(|input| self.value(input, earlier));
                    let inputs = inputs.collect::<Read<Vec<_>>>()?;
                    return measure.of_numbers(inputs);
                }
                let expr = self.measure(measure, inputs, when.candle())?;
                self.place(expr, measure, when, earlier)
            }
            _ => Err("it uses a question as a number".to_owned()),
        }
    }

    /// Puts a value worked out on candles of its own size on the strategy's.
    fn place(
        &mut self,
        expr: Expr,
        measure: &words::Measure,
        when: When,
        earlier: u32,
    ) -> Read<Expr> {
        let candle = when.candle();
        match when {
            When::Back(_, back) if candle == self.base => Ok(ago(expr, back + earlier)),
            When::Back(_, back) => {
                let back = back + earlier;
                // The price now is the price of every candle being formed.
                if back == 0 && expr == name("close") {
                    return Ok(expr);
                }
                if back == 0 && expr == name("open") && candle == CandleSize::Day {
                    return Ok(call("value_when", [name("new_day"), expr]));
                }
                // The month's own first price, known from its first candle on.
                if back == 0
                    && expr == name("open")
                    && let CandleSize::Months(months) = candle
                {
                    let part = |month: Expr| match months {
                        1 => month,
                        _ => call("ceil", [div(month, num(f64::from(months)))]),
                    };
                    let word = if months == 12 { "year" } else { "month" };
                    let now = || {
                        if months == 12 {
                            name(word)
                        } else {
                            part(name(word))
                        }
                    };
                    let is_new = compare(CompareOp::NotEqual, now(), past(now(), num(1.0)));
                    return Ok(call("value_when", [is_new, expr]));
                }
                let size = match candle {
                    CandleSize::Day => "day".to_owned(),
                    CandleSize::Week => "week".to_owned(),
                    CandleSize::Months(1) => "month".to_owned(),
                    CandleSize::Months(3) => "quarter".to_owned(),
                    CandleSize::Months(12) => "year".to_owned(),
                    CandleSize::Months(months) => format!("months_{months}"),
                    CandleSize::Minutes(minutes) => format!("minutes_{minutes}"),
                };
                let larger = Larger {
                    candle,
                    of: None,
                    previous: back > 0,
                };
                if back == 0 {
                    self.changed(FORMING);
                }
                let own = self.calculation(&format!("{size}_{}", measure.own_name()), larger, expr);
                Ok(ago(own, back.saturating_sub(1)))
            }
            When::OfDay(..) | When::DayBefore(_) if candle != self.base => {
                Err("it picks a candle of the day on larger candles than the rest, which isn't read yet".to_owned())
            }
            When::OfDay(_, 0) => Ok(ago(call("value_when", [name("new_day"), expr]), earlier)),
            When::OfDay(_, back) => {
                let count = f64::from(back);
                let when = past(name("new_day"), num(count));
                Ok(ago(call("value_when", [when, expr]), earlier))
            }
            When::DayBefore(_) => {
                let expr = ago(expr, 1);
                Ok(ago(call("value_when", [name("new_day"), expr]), earlier))
            }
        }
    }

    fn changed(&mut self, reason: &str) {
        let line = &mut self.lines[self.at];
        line.mark = Mark::Changed;
        if !line.reasons.iter().any(|known| known == reason) {
            line.reasons.push(reason.to_owned());
        }
    }

    fn calculation(&mut self, wanted: &str, larger: Larger, value: Expr) -> Expr {
        let known = self
            .file
            .calculations
            .iter()
            .find(|own| own.larger.as_ref() == Some(&larger) && own.value == value);
        if let Some(known) = known {
            return name(&known.name);
        }
        let is_free = |own: &str| self.file.calculations.iter().all(|known| known.name != own);
        let own = std::iter::once(wanted.to_owned())
            .chain((2..).map(|count| format!("{wanted}_{count}")))
            .find(|own| is_free(own))
            .unwrap_or_default();
        self.file.calculations.push(Calculation {
            name: own.clone(),
            comment: None,
            larger: Some(larger),
            value,
        });
        Expr::Name(own)
    }

    /// A measure on candles of its own size.
    fn measure(
        &mut self,
        measure: &words::Measure,
        inputs: &[Node],
        candle: CandleSize,
    ) -> Read<Expr> {
        if candle != self.base && measure.is_since_open() {
            return Err("it adds up a day on larger candles, which isn't read yet".to_owned());
        }
        let inputs = inputs.iter().map(|input| self.inside(input, candle));
        measure.write(inputs.collect::<Read<Vec<_>>>()?)
    }

    /// What stands in a measure's brackets, on candles of the same size.
    fn inside(&mut self, node: &Node, candle: CandleSize) -> Read<Expr> {
        Ok(match node {
            Node::Number(number) => num(*number),
            Node::Math(op, a, b) => math(*op, self.inside(a, candle)?, self.inside(b, candle)?),
            Node::Compare(op, a, b) => {
                let ask = compare(*op, self.inside(a, candle)?, self.inside(b, candle)?);
                choose(ask, num(1.0), num(0.0))
            }
            Node::Cross(is_up, a, b) => {
                let word = if *is_up {
                    "crosses_above"
                } else {
                    "crosses_below"
                };
                let ask = call(word, [self.inside(a, candle)?, self.inside(b, candle)?]);
                choose(ask, num(1.0), num(0.0))
            }
            Node::Measure(when, measure, inputs) => {
                let inputs = inputs.iter().map(|input| self.inside(input, candle));
                let inputs = inputs.collect::<Read<Vec<_>>>()?;
                let expr = if measure.is_of_numbers() {
                    measure.of_numbers(inputs)?
                } else {
                    measure.write(inputs)?
                };
                match when {
                    None => expr,
                    Some(When::Back(own, back)) if *own == candle => ago(expr, *back),
                    Some(_) => {
                        return Err(
                            "it reads candles of one size inside another, which isn't read yet"
                                .to_owned(),
                        );
                    }
                }
            }
            Node::Failed(reason) => return Err(reason.clone()),
            _ => return Err("what is in its brackets can't be read".to_owned()),
        })
    }
}

fn ago(of: Expr, back: u32) -> Expr {
    if back == 0 {
        of
    } else {
        past(of, num(f64::from(back)))
    }
}

fn math(op: char, a: Expr, b: Expr) -> Expr {
    match op {
        '+' => add(a, b),
        '-' => sub(a, b),
        '*' => mul(a, b),
        _ => div(a, b),
    }
}
