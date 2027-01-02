//! Values: words, operators and the shapes a value can take.

use flinttrade_strategy::file::{
    CandleSize, Clock, CompareOp, Expr, MathOp, Setting, SettingKind, Side,
};
use flinttrade_strategy::words::Kind;
use pinewasm_syntax::ast::{BinaryOp, Expr as Pine, ForStmt, IfExpr, Stmt, SwitchStmt, UnaryOp};

use super::value::{self, Moment, Unit, Val, name, num};
use super::{Bound, MOST_PARTS, Read, Reader, dates, names, steps};

/// The most turns of a function's loop that are written out.
pub const MOST_TURNS: i64 = 200;
/// How long a value may grow inside such a loop before it gets a name.
const MOST_IN_TURNS: usize = 1_000;

/// The sides entries may take.
fn sides(buys: bool, sells: bool) -> Val {
    Val::Sides(Box::new(Expr::Truth(buys)), Box::new(Expr::Truth(sells)))
}

impl Reader<'_> {
    /// Converts a value.
    pub fn value(&mut self, expr: &Pine) -> Read<Val> {
        // Only the whole value of an assignment gives a setting its name.
        let naming = self.naming.take();
        if let Pine::Call { callee, args, .. } = expr {
            let callee = names::modern(&callee.name, self.version);
            if callee == "input" || callee.starts_with("input.") {
                self.naming = naming;
                return self.input(&callee, args);
            }
        }
        match expr {
            Pine::Group { inner, .. } => {
                self.naming = naming;
                self.value(inner)
            }
            #[allow(clippy::cast_precision_loss)] // Pine's own numbers are doubles
            Pine::Int { value, .. } => Ok(num(*value as f64).into()),
            Pine::Float { value, .. } => Ok(num(*value).into()),
            Pine::Bool { value, .. } => Ok(Expr::Truth(*value).into()),
            Pine::Na { .. } => Ok(Expr::Missing.into()),
            Pine::Str { value, .. } => Ok(Expr::Text(value.clone()).into()),
            Pine::Color { r, g, b, t, .. } => {
                let rgb = [r, g, b]
                    .into_iter()
                    .fold(0_u32, |all, part| all << 8 | u32::from(*part));
                Ok(colour(f64::from(rgb), *t).into())
            }
            Pine::Ident(word) => self.word(&word.name),
            Pine::Unary { op, operand, .. } => match op {
                UnaryOp::Not => {
                    let value = self.value(operand)?;
                    Ok(value::not(self.truth(value)?).into())
                }
                UnaryOp::Pos => self.value(operand),
                UnaryOp::Neg => Ok(match self.number(operand)? {
                    Expr::Number(number) => value::negative(-number),
                    Expr::Minus(inner) => *inner,
                    inner => Expr::Minus(Box::new(inner)),
                }
                .into()),
            },
            Pine::Binary { op, lhs, rhs, .. } => self.binary(*op, lhs, rhs),
            Pine::Ternary {
                cond,
                then_e,
                else_e,
                ..
            } => {
                let when = self.question(cond)?;
                let then = self.way(&when, |reader| reader.value(then_e));
                let otherwise = self.way(&when, |reader| reader.value(else_e));
                match (then, otherwise) {
                    (Ok(then), Ok(otherwise)) => self.choose(&when, then, otherwise),
                    (Ok(then), Err(reason)) => self.keep(&when, true, then, reason),
                    (Err(reason), Ok(otherwise)) => self.keep(&when, false, otherwise, reason),
                    (Err(reason), Err(_)) => Err(reason),
                }
            }
            Pine::Call {
                callee,
                args,
                type_args,
                ..
            } => self.any_call(callee, args, type_args, true),
            Pine::History { target, offset, .. } => self.history(target, offset),
            Pine::Tuple { elements, .. } => Ok(Val::Tuple(
                elements
                    .iter()
                    .map(|element| self.value(element))
                    .collect::<Read<_>>()?,
            )),
            Pine::If(choice) => self.if_value(choice),
            Pine::Switch(choice) => self.switch_value(choice),
            Pine::MethodCall {
                receiver,
                method,
                args,
                ..
            } => self.method_call(receiver, &method.name, args, true),
            Pine::FieldAccess {
                receiver, field, ..
            } => {
                let of = self.value(receiver)?;
                self.field(of, &field.name)
            }
            Pine::Loop(_) => Err("it takes its value from a loop".to_owned()),
        }
    }

    /// Reads something Pine does not always reach.
    pub fn maybe<T>(&mut self, read: impl FnOnce(&mut Self) -> Read<T>) -> Read<T> {
        self.conditions += 1;
        let done = read(self);
        self.conditions -= 1;
        done
    }

    /// Reads one of the two ways a question can go. Settings give the same
    /// answer on every candle.
    fn way(&mut self, when: &Expr, read: impl FnOnce(&mut Self) -> Read<Val>) -> Read<Val> {
        let notes = self.notes.len();
        let done = if self.is_fixed(when) {
            self.ways += 1;
            let done = read(self);
            self.ways -= 1;
            done
        } else {
            self.maybe(read)
        };
        if done.is_err() {
            self.notes.truncate(notes);
        }
        done
    }

    /// The value as an expression the file can hold.
    pub fn expr(&mut self, value: Val) -> Read<Expr> {
        let expr = match value {
            Val::Expr(expr) => expr,
            Val::Weekday => pine_weekday(),
            Val::Flag(_) | Val::Start(..) => {
                return Err("it uses the start of a day, week or month as a number".to_owned());
            }
            // Pine counts milliseconds.
            Val::Moment(Moment::Open) => value::mul(name("opened_at"), num(60_000.0)),
            Val::Moment(Moment::At(date, time)) => match (*date, *time) {
                (Expr::Number(date), Expr::Number(time)) => {
                    dates::millis(date, time).ok_or_else(|| "a date is out of range".to_owned())?
                }
                _ => return Err("it works with a date from a setting as a number".to_owned()),
            },
            Val::Session(_) | Val::Hours(..) => {
                return Err("it uses a date or a session as a number".to_owned());
            }
            Val::Side(_) | Val::SideIf(..) | Val::Sides(..) => {
                return Err("it uses a direction as a number".to_owned());
            }
            Val::List(_) => return Err("it uses a whole list as one value".to_owned()),
            Val::Object(_) => {
                return Err("it uses an object of its own type as one value".to_owned());
            }
            Val::Tuple(_) => return Err("it uses several values as one".to_owned()),
            Val::ChartCandle if let CandleSize::Minutes(minutes) = self.options.candle => {
                Expr::Text(minutes.to_string())
            }
            Val::ChartCandle | Val::ChartInstrument | Val::HeikinAshi => {
                return Err("it uses the chart's own candle or name as a value".to_owned());
            }
            Val::Style => return Err("it uses a drawing or a style as a value".to_owned()),
        };
        self.parts += value::size(&expr);
        if self.parts > MOST_PARTS {
            return Err("the script's values are too long once written out".to_owned());
        }
        Ok(expr)
    }

    pub fn number(&mut self, expr: &Pine) -> Read<Expr> {
        let value = self.value(expr)?;
        self.expr(value)
    }

    /// A value used as a yes or no.
    pub fn truth(&mut self, value: Val) -> Read<Expr> {
        match value {
            Val::Session(on) | Val::Flag(on) => Ok(on),
            value => {
                let expr = self.expr(value)?;
                // Before version 6 any number but 0 was a yes.
                if self.version < 6 && self.kind(&expr) == Kind::Number {
                    return Ok(value::compare(CompareOp::NotEqual, expr, num(0.0)));
                }
                Ok(expr)
            }
        }
    }

    pub fn question(&mut self, expr: &Pine) -> Read<Expr> {
        let value = self.value(expr)?;
        self.truth(value)
    }

    fn word(&mut self, word: &str) -> Read<Val> {
        match self.look_up(word) {
            Some(Bound::Value(value)) => return Ok(value.clone()),
            Some(Bound::Changing(name)) => return Ok(value::name(name).into()),
            Some(Bound::Lost) => return Err(steps::lost(word)),
            Some(Bound::Gone) => return Err(super::lists::GONE.to_owned()),
            None => {}
        }
        if let Some((head, member)) = word.split_once('.') {
            if self
                .enums
                .get(head)
                .is_some_and(|kinds| kinds.variants.iter().any(|v| v.name.name == member))
            {
                return Ok(Expr::Text(member.to_owned()).into());
            }
            if let Some(value) = self.path(word) {
                return value;
            }
        }
        self.built_in(&names::modern(word, self.version))
    }

    fn built_in(&mut self, word: &str) -> Read<Val> {
        let average = |words: &[&str]| {
            let sum = words.iter().map(|word| name(word)).reduce(value::add);
            #[allow(clippy::cast_precision_loss)] // at most four words
            sum.map_or(Expr::Missing, |sum| {
                value::div(sum, num(words.len() as f64))
            })
        };
        let expr = match word {
            "open" | "high" | "low" | "close" | "volume" | "year" | "month" | "hour" | "minute" => {
                name(word)
            }
            "hl2" => average(&["high", "low"]),
            "hlc3" => average(&["high", "low", "close"]),
            "ohlc4" => average(&["open", "high", "low", "close"]),
            "hlcc4" => average(&["high", "low", "close", "close"]),
            "dayofmonth" => name("day_of_month"),
            "bar_index" => name("candle_number"),
            "ta.tr" => self.true_range(false),
            "ta.obv" => value::call("obv", []),
            "ta.vwap" => value::call("vwap", []),
            "ta.accdist" | "ta.iii" | "ta.wvad" => {
                let height = value::sub(name("high"), name("low"));
                let twice = value::mul(num(2.0), name("close"));
                let place = value::sub(value::sub(twice, name("low")), name("high"));
                match word {
                    "ta.iii" => value::div(place, value::mul(height, name("volume"))),
                    "ta.wvad" => {
                        let rise = value::sub(name("close"), name("open"));
                        value::mul(value::div(rise, height), name("volume"))
                    }
                    _ => {
                        let flat = value::equal(name("high"), name("low"));
                        let part = value::mul(value::div(place, height), name("volume"));
                        value::call("total_so_far", [value::choose(flat, num(0.0), part)])
                    }
                }
            }
            "ta.pvt" | "ta.pvi" | "ta.nvi" => {
                let last = value::before(name("close"));
                if word == "ta.pvt" {
                    let change = value::div(value::call("change", [name("close")]), last);
                    let part = value::mul(change, name("volume"));
                    value::call("total_so_far", [part])
                } else {
                    // It is multiplied by the price's move on some candles,
                    // which is adding up logarithms.
                    let op = if word == "ta.pvi" {
                        CompareOp::Above
                    } else {
                        CompareOp::Below
                    };
                    let counts = value::compare(op, name("volume"), value::before(name("volume")));
                    let change = value::call("log", [value::div(name("close"), last)]);
                    let part = value::choose(counts, change, num(0.0));
                    value::call("exp", [value::call("total_so_far", [part])])
                }
            }
            "ta.wad" => {
                let last = value::before(name("close"));
                let gain = |edge, word| {
                    value::sub(name("close"), value::call(edge, [name(word), last.clone()]))
                };
                let part = value::choose(
                    value::above(name("close"), last.clone()),
                    gain("min", "low"),
                    value::choose(
                        value::below(name("close"), last.clone()),
                        gain("max", "high"),
                        num(0.0),
                    ),
                );
                value::call("total_so_far", [part])
            }
            "math.pi" => num(std::f64::consts::PI),
            "math.e" => num(std::f64::consts::E),
            "dayofweek" => return Ok(Val::Weekday),
            "dayofweek.sunday" => num(1.0),
            "dayofweek.monday" => num(2.0),
            "dayofweek.tuesday" => num(3.0),
            "dayofweek.wednesday" => num(4.0),
            "dayofweek.thursday" => num(5.0),
            "dayofweek.friday" => num(6.0),
            "dayofweek.saturday" => num(7.0),
            "time" => return Ok(Val::Moment(Moment::Open)),
            "timeframe.period" => return Ok(Val::ChartCandle),
            "syminfo.tickerid" | "syminfo.ticker" => return Ok(Val::ChartInstrument),
            "syminfo.timezone" => Expr::Text("Asia/Kolkata".to_owned()),
            "timeframe.isintraday" | "timeframe.isminutes" => Expr::Truth(matches!(
                self.options.candle,
                flinttrade_strategy::file::CandleSize::Minutes(_)
            )),
            "timeframe.isdaily" => {
                Expr::Truth(self.options.candle == flinttrade_strategy::file::CandleSize::Day)
            }
            "timeframe.isweekly" => {
                Expr::Truth(self.options.candle == flinttrade_strategy::file::CandleSize::Week)
            }
            "timeframe.ismonthly" => Expr::Truth(matches!(
                self.options.candle,
                flinttrade_strategy::file::CandleSize::Months(_)
            )),
            // The rules only run on finished candles.
            "barstate.isconfirmed" | "barstate.isnew" | "session.ismarket" => Expr::Truth(true),
            "barstate.isfirst" => self.first_run(),
            "session.isfirstbar" | "session.isfirstbar_regular" => name("new_day"),
            "session.islastbar" | "session.islastbar_regular"
                if !matches!(self.options.candle, CandleSize::Minutes(_)) =>
            {
                Expr::Truth(true)
            }
            "session.islastbar" | "session.islastbar_regular" => {
                let closes = self.market_closes()?;
                value::compare(CompareOp::AtLeast, name("close_time"), closes)
            }
            "syminfo.mintick" => self.tick()?,
            "syminfo.pointvalue" => {
                self.note("a move of one point is worth one rupee for each unit");
                num(1.0)
            }
            "timeframe.multiplier" => num(f64::from(match self.options.candle {
                CandleSize::Minutes(minutes) => minutes,
                CandleSize::Months(months) => months.into(),
                CandleSize::Day | CandleSize::Week => 1,
            })),
            "strategy.long" => return Ok(Val::Side(Side::Buy)),
            "strategy.short" => return Ok(Val::Side(Side::Sell)),
            "strategy.direction.all" => return Ok(sides(true, true)),
            "strategy.direction.long" => return Ok(sides(true, false)),
            "strategy.direction.short" => return Ok(sides(false, true)),
            "strategy.position_size" => name("position"),
            "strategy.position_avg_price" => name("entry_price"),
            "strategy.equity" => name("equity"),
            "strategy.closedtrades" => name("closed_trades"),
            "strategy.wintrades" => name("won_trades"),
            "strategy.losstrades" => name("lost_trades"),
            "strategy.netprofit" => name("closed_profit"),
            "strategy.initial_capital" => {
                self.note(
                    "it stays the script's own starting money, whatever the strategy is given",
                );
                let money = self.start_money.to_string().parse();
                num(money.map_err(|_| "the starting money is not a number".to_owned())?)
            }
            "strategy.openprofit" => value::call("or_else", [name("open_profit"), num(0.0)]),
            "strategy.opentrades" => {
                if self.file.exits.open_entries > 1 {
                    return Ok(name("open_trades").into());
                }
                let holds = value::compare(CompareOp::NotEqual, name("position"), num(0.0));
                value::choose(holds, num(1.0), num(0.0))
            }
            _ if names::colour(word).is_some() => {
                colour(names::colour(word).unwrap_or_default(), 0.0)
            }
            _ if names::is_style(word) => return Ok(Val::Style),
            _ => return Err(self.unknown(word)),
        };
        Ok(expr.into())
    }

    /// The setting for when the day's last candle ends.
    fn market_closes(&mut self) -> Read<Expr> {
        const LABEL: &str = "Market closes";
        self.note("the day's last candle is the one that ends at 15:30, or at the time you set");
        let made = |s: &&Setting| s.label.as_deref() == Some(LABEL);
        if let Some(setting) = self.file.settings.iter().find(made) {
            return Ok(name(&setting.name));
        }
        let value = Clock::from_minutes(15 * 60 + 30).ok_or("no such time")?;
        self.naming = Some(("market_closes".to_owned(), None));
        Ok(self.setting(SettingKind::Clock { value }, Some(LABEL.to_owned())))
    }

    /// Why a word can't be used.
    pub fn unknown(&self, word: &str) -> String {
        let family = word.split('.').next().unwrap_or(word);
        if matches!(family, "map" | "matrix") {
            super::lists::NO_MAPS.to_owned()
        } else if word.contains('.') {
            format!("FlintTrade's strategies have no {word} yet")
        } else {
            format!("nothing called {word} is known")
        }
    }

    fn binary(&mut self, op: BinaryOp, left: &Pine, right: &Pine) -> Read<Val> {
        if let BinaryOp::And | BinaryOp::Or = op {
            let left = self.question(left)?;
            // Version 6 stops at the first answer that settles it.
            let right = if self.version >= 6 {
                self.maybe(|reader| reader.question(right))?
            } else {
                self.question(right)?
            };
            return Ok(match (op, left, right) {
                (BinaryOp::And, Expr::Truth(true), other)
                | (BinaryOp::And, other, Expr::Truth(true))
                | (BinaryOp::Or, Expr::Truth(false), other)
                | (BinaryOp::Or, other, Expr::Truth(false)) => other,
                (BinaryOp::And, left, right) => value::both(left, right),
                (_, left, right) => value::either(left, right),
            }
            .into());
        }
        let whole = |expr: &Pine| matches!(expr, Pine::Int { .. });
        let whole_division = op == BinaryOp::Div && self.version < 6 && whole(left) && whole(right);
        let (left, right) = (self.value(left)?, self.value(right)?);
        // The hours of a session with its days written after them.
        if let (BinaryOp::Add, Val::Hours(..), Val::Expr(Expr::Text(days))) = (op, &left, &right) {
            dates::read_session(&format!("0000-0000{days}"))?;
            return Ok(left);
        }
        let math = match op {
            BinaryOp::Add => MathOp::Add,
            BinaryOp::Sub => MathOp::Subtract,
            BinaryOp::Mul => MathOp::Multiply,
            BinaryOp::Div => MathOp::Divide,
            BinaryOp::Rem => MathOp::Remainder,
            _ => {
                let op = match op {
                    BinaryOp::Lt => CompareOp::Below,
                    BinaryOp::Le => CompareOp::AtMost,
                    BinaryOp::Gt => CompareOp::Above,
                    BinaryOp::Ge => CompareOp::AtLeast,
                    BinaryOp::Eq => CompareOp::Equal,
                    _ => CompareOp::NotEqual,
                };
                return self.compared(op, left, right);
            }
        };
        let (left, right) = (self.expr(left)?, self.expr(right)?);
        if let (BinaryOp::Add, Expr::Text(a), Expr::Text(b)) = (op, &left, &right) {
            return Ok(Expr::Text(format!("{a}{b}")).into());
        }
        if math == MathOp::Remainder && !never_negative(&left) {
            self.note("the remainder of a number below zero has the other sign here");
        }
        let answer = value::math(math, left, right);
        Ok(match answer {
            // Two whole numbers gave a whole number before version 6.
            Expr::Number(answer) if whole_division => num(answer.trunc()),
            answer => answer,
        }
        .into())
    }

    /// A comparison, dates and days included.
    pub fn compared(&mut self, op: CompareOp, left: Val, right: Val) -> Read<Val> {
        let flipped = match op {
            CompareOp::Above => CompareOp::Below,
            CompareOp::Below => CompareOp::Above,
            CompareOp::AtLeast => CompareOp::AtMost,
            CompareOp::AtMost => CompareOp::AtLeast,
            same => same,
        };
        let differs = op == CompareOp::NotEqual;
        let expr = match (left, right) {
            (Val::Moment(Moment::Open), Val::Moment(Moment::At(date, time))) => {
                self.compared_with_date(op, *date, *time)
            }
            (Val::Moment(Moment::At(date, time)), Val::Moment(Moment::Open)) => {
                self.compared_with_date(flipped, *date, *time)
            }
            (Val::Weekday, Val::Expr(Expr::Number(day)))
            | (Val::Expr(Expr::Number(day)), Val::Weekday)
                if matches!(op, CompareOp::Equal | CompareOp::NotEqual) =>
            {
                // Pine counts from Sunday, FlintTrade from Monday.
                let day = if day == 1.0 { 7.0 } else { day - 1.0 };
                value::compare(op, name("weekday"), num(day))
            }
            (Val::Start(unit, a), Val::Start(other, b))
                if unit == other
                    && a != b
                    && matches!(op, CompareOp::Equal | CompareOp::NotEqual) =>
            {
                let starts = started(unit);
                if differs { starts } else { value::not(starts) }
            }
            (Val::Flag(on), Val::Expr(Expr::Number(0.0)))
                if matches!(op, CompareOp::NotEqual | CompareOp::Above) =>
            {
                on
            }
            (Val::Flag(on), Val::Expr(Expr::Number(0.0))) if op == CompareOp::Equal => {
                value::not(on)
            }
            (Val::ChartCandle, Val::Expr(Expr::Text(code)))
            | (Val::Expr(Expr::Text(code)), Val::ChartCandle)
                if matches!(op, CompareOp::Equal | CompareOp::NotEqual) =>
            {
                Expr::Truth(self.is_chart_candle(&code) != differs)
            }
            (Val::Side(a), Val::Side(b)) => Expr::Truth((a == b) != differs),
            (left, right) => {
                let (mut left, mut right) = (self.expr(left)?, self.expr(right)?);
                // Older versions take a yes for 1 and a no for 0.
                if self.version < 6 {
                    let kinds = (self.kind(&left), self.kind(&right));
                    let counted = |yes: Expr| value::choose(yes, num(1.0), num(0.0));
                    match kinds {
                        (Kind::Truth, Kind::Number) => left = counted(left),
                        (Kind::Number, Kind::Truth) => right = counted(right),
                        _ => {}
                    }
                }
                if let (Expr::Text(a), Expr::Text(b)) = (&left, &right) {
                    Expr::Truth((a == b) != differs)
                } else {
                    value::compare(op, left, right)
                }
            }
        };
        Ok(expr.into())
    }

    /// One value or the other.
    pub fn choose(&mut self, when: &Expr, then: Val, otherwise: Val) -> Read<Val> {
        if then == otherwise {
            return Ok(then);
        }
        match when {
            Expr::Truth(true) => return Ok(then),
            Expr::Truth(false) => return Ok(otherwise),
            _ => {}
        }
        Ok(match (then, otherwise) {
            (Val::Tuple(then), Val::Tuple(otherwise)) if then.len() == otherwise.len() => {
                Val::Tuple(
                    then.into_iter()
                        .zip(otherwise)
                        .map(|(then, otherwise)| self.choose(when, then, otherwise))
                        .collect::<Read<_>>()?,
                )
            }
            (Val::Side(then), Val::Side(otherwise)) => {
                Val::SideIf(Box::new(when.clone()), then, otherwise)
            }
            (Val::Sides(buys, sells), Val::Sides(or_buys, or_sells)) => Val::Sides(
                Box::new(value::choose_truth(when, *buys, *or_buys)),
                Box::new(value::choose_truth(when, *sells, *or_sells)),
            ),
            (Val::Object(then), Val::Object(otherwise)) => {
                return self.choose_object(when, then, otherwise);
            }
            (Val::Object(then), Val::Expr(Expr::Missing)) => {
                let absent = self.absent_like(&then)?;
                return self.choose_object(when, then, absent);
            }
            (Val::Expr(Expr::Missing), Val::Object(otherwise)) => {
                let absent = self.absent_like(&otherwise)?;
                return self.choose_object(when, absent, otherwise);
            }
            (Val::Style, _) | (_, Val::Style) => Val::Style,
            (then, otherwise) => {
                let (then, otherwise) = (self.expr(then)?, self.expr(otherwise)?);
                value::choose(when.clone(), then, otherwise).into()
            }
        })
    }

    /// Keeps the one of two ways that could be converted, where the settings
    /// as they stand take it, and takes away the choice of the other.
    pub fn keep<T>(&mut self, when: &Expr, goes: bool, kept: T, reason: String) -> Read<T> {
        if self.as_it_stands(when) != Some(goes) {
            return Err(reason);
        }
        if let Expr::Compare {
            op: CompareOp::Equal,
            left,
            right,
        } = when
            && let (Expr::Name(setting), Expr::Text(word)) | (Expr::Text(word), Expr::Name(setting)) =
                (&**left, &**right)
            && !goes
            && let Some(options) = self.options_of(setting)
        {
            options.retain(|option| option != word);
            self.note(format!(
                "the choice {word:?} of {setting} was left out: {reason}"
            ));
            return Ok(kept);
        }
        let mut names = Vec::new();
        value::each(when, &mut |part| {
            if let Expr::Name(name) = part
                && !names.contains(name)
            {
                names.push(name.clone());
            }
        });
        let stay = if names.len() == 1 { "stays" } else { "stay" };
        let it = if names.len() == 1 {
            "it is"
        } else {
            "they are"
        };
        self.note(format!(
            "only the way it goes while {} {stay} as {it} was converted: {reason}",
            names.join(" and ")
        ));
        self.spent.extend(names);
        Ok(kept)
    }

    fn options_of(&mut self, setting: &str) -> Option<&mut Vec<String>> {
        let found = self.file.settings.iter_mut().find(|s| s.name == setting)?;
        match &mut found.kind {
            SettingKind::Choice { options, .. } => Some(options),
            _ => None,
        }
    }

    /// The answer to a question about settings only, at their own values.
    fn as_it_stands(&self, when: &Expr) -> Option<bool> {
        let kind = |name: &str| {
            let setting = self.file.settings.iter().find(|s| s.name == name)?;
            Some(&setting.kind)
        };
        match when {
            Expr::Truth(answer) => Some(*answer),
            Expr::Name(name) => match kind(name)? {
                SettingKind::YesNo { value } => Some(*value),
                _ => None,
            },
            Expr::Not(inner) => self.as_it_stands(inner).map(|answer| !answer),
            Expr::Compare { op, left, right } => {
                let ((Expr::Name(name), Expr::Text(word)) | (Expr::Text(word), Expr::Name(name))) =
                    (&**left, &**right)
                else {
                    return None;
                };
                let SettingKind::Choice { value, .. } = kind(name)? else {
                    return None;
                };
                match op {
                    CompareOp::Equal => Some(value == word),
                    CompareOp::NotEqual => Some(value != word),
                    _ => None,
                }
            }
            Expr::All(parts) => parts
                .iter()
                .map(|part| self.as_it_stands(part))
                .try_fold(true, |all, part| Some(all && part?)),
            Expr::Any(parts) => parts
                .iter()
                .map(|part| self.as_it_stands(part))
                .try_fold(false, |any, part| Some(any || part?)),
            _ => None,
        }
    }

    pub fn history(&mut self, target: &Pine, offset: &Pine) -> Read<Val> {
        let target = self.value(target)?;
        let back = match self.number(offset)? {
            Expr::Number(back) => num(back.trunc()),
            back if self.is_fixed(&back) && !self.is_whole(&back) => value::call("floor", [back]),
            back => back,
        };
        if back == num(0.0) {
            return Ok(target);
        }
        match target {
            Val::Start(unit, false) if back == num(1.0) => Ok(Val::Start(unit, true)),
            Val::Session(on) | Val::Flag(on) => Ok(Val::Flag(value::past(on, back))),
            target => {
                let target = self.expr(target)?;
                let target = self.settle(target)?;
                Ok(value::past(target, back).into())
            }
        }
    }

    fn if_value(&mut self, choice: &IfExpr) -> Read<Val> {
        let when = self.question(&choice.cond)?;
        self.branches(
            &when,
            |reader| reader.body(&choice.then_branch),
            |reader| match &choice.else_branch {
                Some(statements) => reader.body(statements),
                None => Ok(Expr::Missing.into()),
            },
        )
    }

    fn switch_value(&mut self, choice: &SwitchStmt) -> Read<Val> {
        let subject = choice.subject.as_ref();
        let subject = subject.map(|subject| self.value(subject)).transpose()?;
        self.arms(subject.as_ref(), &choice.arms)
    }

    fn arms(
        &mut self,
        subject: Option<&Val>,
        arms: &[pinewasm_syntax::ast::SwitchArm],
    ) -> Read<Val> {
        let Some((arm, rest)) = arms.split_first() else {
            return Ok(Expr::Missing.into());
        };
        match self.arm_question(subject, arm.label.as_ref())? {
            None => self.body(&arm.body),
            Some(when) => self.branches(
                &when,
                |reader| reader.body(&arm.body),
                |reader| reader.arms(subject, rest),
            ),
        }
    }

    /// Reads two ways a script can go, and joins what they give and what
    /// they change.
    fn branches(
        &mut self,
        when: &Expr,
        then: impl FnOnce(&mut Self) -> Read<Val>,
        otherwise: impl FnOnce(&mut Self) -> Read<Val>,
    ) -> Read<Val> {
        let before = self.scopes.clone();
        let first = self.way(when, then);
        let after = std::mem::replace(&mut self.scopes, before.clone());
        let second = self.way(when, otherwise);
        let (first, second) = match (first, second) {
            (Ok(first), Ok(second)) => (first, second),
            (Ok(first), Err(reason)) => {
                self.scopes = after;
                return self.keep(when, true, first, reason);
            }
            (Err(reason), Ok(second)) => return self.keep(when, false, second, reason),
            (Err(reason), Err(_)) => {
                self.scopes = before;
                return Err(reason);
            }
        };
        for (index, scope) in after.into_iter().enumerate() {
            for (name, bound) in scope {
                let now = self.scopes[index].get(&name);
                let (Bound::Value(then), Some(Bound::Value(now))) = (bound, now) else {
                    continue;
                };
                if then != *now {
                    let now = now.clone();
                    let joined = self.choose(when, then, now)?;
                    self.scopes[index].insert(name, Bound::Value(joined));
                }
            }
        }
        // A block that ends by drawing has no value anyone reads.
        Ok(self.choose(when, first, second).unwrap_or(Val::Style))
    }

    /// What a block of statements gives: its last value. It may only change
    /// names of its own function.
    pub fn body(&mut self, statements: &[Stmt]) -> Read<Val> {
        self.scopes.push(std::collections::HashMap::new());
        let mut last = Ok(Expr::Missing.into());
        for statement in statements {
            last = self.body_statement(statement);
            if last.is_err() {
                break;
            }
        }
        self.scopes.pop();
        last
    }

    fn body_statement(&mut self, statement: &Stmt) -> Read<Val> {
        match statement {
            Stmt::Assign {
                name,
                value,
                is_var: false,
                is_varip: false,
                ..
            } => {
                let value = self.value(value)?;
                let value = self.tidy(&name.name, value);
                self.put(&name.name, Bound::Value(value.clone()));
                Ok(value)
            }
            Stmt::Reassign { name, value, .. } => {
                let value = self.value(value)?;
                let value = self.tidy(&name.name, value);
                let own = self.base.max(1)..self.scopes.len();
                let scope = own
                    .rev()
                    .find(|&index| {
                        matches!(self.scopes[index].get(&name.name), Some(Bound::Value(_)))
                    })
                    .ok_or("a value is changed inside another value")?;
                self.scopes[scope].insert(name.name.clone(), Bound::Value(value.clone()));
                Ok(value)
            }
            Stmt::Destructure { targets, value, .. } => {
                let value = self.value(value)?;
                match &value {
                    Val::Tuple(values) if values.len() == targets.len() => {
                        for (target, value) in targets.iter().zip(values) {
                            let value = self.tidy(&target.name, value.clone());
                            self.put(&target.name, Bound::Value(value));
                        }
                        Ok(value)
                    }
                    _ => Err("it takes several values from one".to_owned()),
                }
            }
            Stmt::Expr { expr, .. } => match expr {
                Pine::Call { callee, .. } if names::is_drawing(&callee.name) => Ok(Val::Style),
                expr => self.value(expr),
            },
            Stmt::If(choice) => {
                let when = self.question(&choice.cond)?;
                self.branches(
                    &when,
                    |reader| reader.body(&choice.then_branch),
                    |reader| match &choice.else_branch {
                        Some(statements) => reader.body(statements),
                        None => Ok(Expr::Missing.into()),
                    },
                )
            }
            Stmt::Switch(choice) => self.switch_value(choice),
            Stmt::Assign { .. } | Stmt::Once(_) => {
                Err("a function keeps a value from candle to candle".to_owned())
            }
            Stmt::For(repeat) => self.turns(repeat),
            Stmt::While(_) | Stmt::Break { .. } | Stmt::Continue { .. } => {
                Err("a function works out its value in a loop that may stop early".to_owned())
            }
            Stmt::ForIn(_) => Err("a function goes through a list where it can't".to_owned()),
        }
    }

    /// Writes out a loop inside a function, turn by turn. How often it goes
    /// round must be known.
    fn turns(&mut self, repeat: &ForStmt) -> Read<Val> {
        let from = self.number(&repeat.start)?;
        let to = self.number(&repeat.end)?;
        let from = self.whole_as_it_stands(&from)?;
        let to = self.whole_as_it_stands(&to)?;
        let step = match &repeat.step {
            Some(step) => {
                let step = self.number(step)?;
                self.whole_as_it_stands(&step)?.abs()
            }
            None => 1,
        };
        if step == 0 || (to - from).abs() / step >= MOST_TURNS {
            return Err(format!("its loop goes round more than {MOST_TURNS} times"));
        }
        let step = if from <= to { step } else { -step };
        let mut last = Expr::Missing.into();
        let mut at = from;
        self.turns += 1;
        while (from <= to && at <= to) || (from > to && at >= to) {
            #[allow(clippy::cast_precision_loss)] // small
            let counter = Bound::Value(value::negative(at as f64).into());
            self.scopes
                .push([(repeat.counter.name.clone(), counter)].into());
            let turn = self.body(&repeat.body);
            self.scopes.pop();
            match turn {
                Ok(value) => last = value,
                Err(reason) => {
                    self.turns -= 1;
                    return Err(reason);
                }
            }
            at += step;
        }
        self.turns -= 1;
        // What the loop left is used from here on, so it gets its name.
        if self.turns == 0 {
            let mut changed = std::collections::HashSet::new();
            super::note_reassigned(&repeat.body, &mut changed);
            let mut changed: Vec<_> = changed.into_iter().collect();
            changed.sort();
            for name in changed {
                let own = self.base.max(1)..self.scopes.len();
                for scope in own.rev() {
                    if let Some(Bound::Value(value)) = self.scopes[scope].get(&name).cloned() {
                        let value = self.tidy(&name, value);
                        self.scopes[scope].insert(name, Bound::Value(value));
                        break;
                    }
                }
            }
        }
        Ok(last)
    }

    /// A whole number made of settings, with the settings as they are now.
    pub fn whole_as_it_stands(&mut self, expr: &Expr) -> Read<i64> {
        const CHANGES: &str = "how often its loop goes round changes from candle to candle";
        if !self.is_fixed(expr) {
            return Err(CHANGES.to_owned());
        }
        let number = self.number_as_it_stands(expr).ok_or(CHANGES)?;
        if number.fract() != 0.0 || number.abs() > 1e6 {
            return Err("its loop does not count in whole numbers".to_owned());
        }
        let counts = &mut self.counts;
        value::each(expr, &mut |part| {
            if let Expr::Name(name) = part {
                counts.insert(name.clone());
            }
        });
        #[allow(clippy::cast_possible_truncation)] // checked above
        Ok(number as i64)
    }

    /// A number made of settings, with the settings as they are now.
    fn number_as_it_stands(&self, expr: &Expr) -> Option<f64> {
        let of = |expr: &Expr| self.number_as_it_stands(expr);
        Some(match expr {
            Expr::Number(number) => *number,
            Expr::Minus(inner) => -of(inner)?,
            Expr::Name(name) => {
                let setting = self.file.settings.iter().find(|s| s.name == *name)?;
                match &setting.kind {
                    #[allow(clippy::cast_precision_loss)] // Pine's numbers are doubles
                    SettingKind::Whole { value, .. } => *value as f64,
                    SettingKind::Number { value, .. } => *value,
                    _ => return None,
                }
            }
            Expr::Math { op, left, right } => {
                let (left, right) = (of(left)?, of(right)?);
                match op {
                    MathOp::Add => left + right,
                    MathOp::Subtract => left - right,
                    MathOp::Multiply => left * right,
                    MathOp::Divide => left / right,
                    MathOp::Remainder => return None,
                }
            }
            Expr::Call { name, inputs } => {
                let first = of(inputs.first()?)?;
                match (name.as_str(), inputs.get(1)) {
                    ("floor", None) => first.floor(),
                    ("ceil", None) => first.ceil(),
                    ("round", None) => first.round(),
                    ("sqrt", None) => first.sqrt(),
                    ("abs", None) => first.abs(),
                    ("min", Some(second)) => first.min(of(second)?),
                    ("max", Some(second)) => first.max(of(second)?),
                    _ => return None,
                }
            }
            _ => return None,
        })
    }

    /// Names a long value inside a function, so it is written once.
    fn tidy(&mut self, name: &str, value: Val) -> Val {
        match value {
            Val::Expr(expr)
                if value::size(&expr) > if self.turns > 0 { MOST_IN_TURNS } else { 6 }
                    && !self.is_fixed(&expr) =>
            {
                self.helper(name, expr).into()
            }
            value => value,
        }
    }

    /// The largest move of the candle, from the close before if that is
    /// further. Missing on the first candle unless `first` is set.
    pub fn true_range(&mut self, first: bool) -> Expr {
        let gap = |word| {
            value::call(
                "abs",
                [value::sub(name(word), value::before(name("close")))],
            )
        };
        let height = value::sub(name("high"), name("low"));
        let further = value::call("max", [gap("high"), gap("low")]);
        let range = value::call("max", [height.clone(), further]);
        if first {
            self.helper("true_range", value::call("or_else", [range, height]))
        } else {
            self.helper("true_range", range)
        }
    }

    /// The instrument's price step.
    pub fn tick(&self) -> Read<Expr> {
        let tick = self.options.tick.and_then(|t| t.to_string().parse().ok());
        tick.map(num)
            .ok_or_else(|| "it counts in ticks, so it needs the instrument's price step".to_owned())
    }

    /// Whether `code` is the chart's own candle, as Pine writes it.
    pub fn is_chart_candle(&self, code: &str) -> bool {
        use flinttrade_strategy::file::CandleSize;
        match self.options.candle {
            CandleSize::Minutes(minutes) => code == minutes.to_string(),
            CandleSize::Day => matches!(code, "D" | "1D"),
            CandleSize::Week => matches!(code, "W" | "1W"),
            CandleSize::Months(months) => super::larger::months(code) == Some(months),
        }
    }
}

/// Whether the day, week or month began with this candle, as Pine finds it:
/// by comparing with the candle before, so never on the first.
pub fn started(unit: Unit) -> Expr {
    match unit {
        Unit::Day => value::both(
            name("new_day"),
            value::above(name("candle_number"), num(0.0)),
        ),
        Unit::Week => value::below(name("weekday"), value::before(name("weekday"))),
        Unit::Month => value::compare(
            CompareOp::NotEqual,
            name("month"),
            value::before(name("month")),
        ),
    }
}

/// The day of the week counted from 1 for Sunday.
/// A colour as one number, so that scripts can compare colours.
pub fn colour(rgb: f64, transparency: f64) -> Expr {
    num(rgb + transparency.round() * f64::from(1_u32 << 24))
}

fn pine_weekday() -> Expr {
    let after = value::math(MathOp::Remainder, name("weekday"), num(7.0));
    value::add(after, num(1.0))
}

fn never_negative(expr: &Expr) -> bool {
    match expr {
        Expr::Number(number) => *number >= 0.0,
        Expr::Name(name) => matches!(
            name.as_str(),
            "candle_number"
                | "hour"
                | "minute"
                | "day_of_month"
                | "month"
                | "year"
                | "weekday"
                | "open"
                | "high"
                | "low"
                | "close"
                | "volume"
        ),
        Expr::Math { op, left, right } => {
            !matches!(op, MathOp::Subtract) && never_negative(left) && never_negative(right)
        }
        _ => false,
    }
}
