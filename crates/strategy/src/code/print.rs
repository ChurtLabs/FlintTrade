//! Writes a strategy as code.

use std::fmt::Write as _;

use crate::file::{
    Action, Change, Entry, Exits, Expr, Level, Loss, Part, Protection, Reversal, Setting,
    SettingKind, Size, Step, StrategyFile, TestRules,
};

/// The strategy as code.
///
/// Any strategy that passes [`StrategyFile::check`] comes back the same from
/// [`super::read`].
#[must_use]
pub fn write(file: &StrategyFile) -> String {
    let mut out = String::new();
    comment(&mut out, 0, file.comment.as_ref());
    let mut args = vec![
        text(&file.name),
        format!("candle=\"{}\"", file.prices.candle),
        format!(
            "holding=\"{}\"",
            match file.prices.holding {
                crate::file::Holding::Intraday => "intraday",
                crate::file::Holding::Overnight => "overnight",
            }
        ),
    ];
    if let Some(instrument) = &file.prices.instrument {
        args.push(format!("instrument={}", text(&instrument.to_string())));
    }
    line(&mut out, 0, &format!("strategy({})", args.join(", ")));

    let section = |out: &mut String, empty: bool| {
        if !empty {
            out.push('\n');
        }
    };
    section(&mut out, file.settings.is_empty());
    for item in &file.settings {
        comment(&mut out, 0, item.comment.as_ref());
        line(&mut out, 0, &setting(item));
    }
    section(&mut out, file.calculations.is_empty());
    for item in &file.calculations {
        comment(&mut out, 0, item.comment.as_ref());
        let mut value = expr(&item.value, 0);
        if let Some(larger) = &item.larger {
            let previous = if larger.previous {
                ", previous=True"
            } else {
                ""
            };
            let size = text(&larger.candle.to_string());
            value = match &larger.of {
                Some(of) => {
                    let of = text(&of.to_string());
                    format!("other({of}, {size}, {value}{previous})")
                }
                None => format!("larger({size}, {value}{previous})"),
            };
        }
        line(&mut out, 0, &format!("{} = {value}", item.name));
    }
    section(&mut out, file.remembered.is_empty());
    for item in &file.remembered {
        comment(&mut out, 0, item.comment.as_ref());
        let start = expr(&item.start, 0);
        line(&mut out, 0, &format!("{} = remember({start})", item.name));
    }
    section(&mut out, file.lists.is_empty());
    for item in &file.lists {
        comment(&mut out, 0, item.comment.as_ref());
        let of = item.of.code();
        line(&mut out, 0, &format!("{} = list(\"{of}\")", item.name));
    }
    if file.exits != Exits::default() {
        out.push('\n');
        comment(&mut out, 0, file.exits.comment.as_ref());
        line(&mut out, 0, &exits(&file.exits));
    }
    if file.test != TestRules::default() {
        out.push('\n');
        comment(&mut out, 0, file.test.comment.as_ref());
        line(&mut out, 0, &test(&file.test));
    }
    out.push('\n');
    comment(&mut out, 0, file.rules_comment.as_ref());
    line(&mut out, 0, "def on_candle():");
    block(&mut out, 1, &file.rules);
    out
}

fn line(out: &mut String, indent: usize, text: &str) {
    for _ in 0..indent {
        out.push_str("    ");
    }
    out.push_str(text);
    out.push('\n');
}

fn comment(out: &mut String, indent: usize, comment: Option<&String>) {
    for part in comment.iter().flat_map(|text| text.split('\n')) {
        if part.is_empty() {
            line(out, indent, "#");
        } else {
            line(out, indent, &format!("# {part}"));
        }
    }
}

fn text(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

fn setting(setting: &Setting) -> String {
    let mut args = Vec::new();
    fn bound<T>(args: &mut Vec<String>, name: &str, value: Option<T>, show: impl Fn(T) -> String) {
        if let Some(value) = value {
            args.push(format!("{name}={}", show(value)));
        }
    }
    match &setting.kind {
        SettingKind::Whole {
            value,
            min,
            max,
            step,
        } => {
            args.push(value.to_string());
            for (name, value) in [("min", min), ("max", max), ("step", step)] {
                bound(&mut args, name, *value, |v| v.to_string());
            }
        }
        // `{:?}` always writes a point or an exponent, which is what tells a
        // number from a whole number.
        SettingKind::Number {
            value,
            min,
            max,
            step,
        } => {
            args.push(format!("{value:?}"));
            for (name, value) in [("min", min), ("max", max), ("step", step)] {
                bound(&mut args, name, *value, |v| format!("{v:?}"));
            }
        }
        SettingKind::YesNo { value } => args.push(truth(*value).to_owned()),
        SettingKind::Choice { value, options } => {
            args.push(text(value));
            let options: Vec<String> = options.iter().map(|option| text(option)).collect();
            args.push(format!("options=[{}]", options.join(", ")));
        }
        SettingKind::Clock { value } => args.push(format!("\"{value}\"")),
    }
    bound(&mut args, "label", setting.label.as_ref(), |label| {
        text(label)
    });
    format!("{} = setting({})", setting.name, args.join(", "))
}

const fn truth(value: bool) -> &'static str {
    if value { "True" } else { "False" }
}

fn exits(exits: &Exits) -> String {
    let mut args = Vec::new();
    protection(&mut args, &exits.protection);
    if let Some(clock) = exits.square_off {
        args.push(format!("square_off=\"{clock}\""));
    }
    if let Some(clock) = exits.last_entry {
        args.push(format!("last_entry=\"{clock}\""));
    }
    if let Some(most) = exits.entries_per_day {
        args.push(format!("entries_per_day={most}"));
    }
    for (name, loss) in [("day_loss", &exits.day_loss), ("drawdown", &exits.drawdown)] {
        match loss {
            None => {}
            Some(Loss::Money(most)) => args.push(format!("{name}={}", expr(most, 0))),
            Some(Loss::Percent(most)) => args.push(format!("{name}_percent={}", expr(most, 0))),
        }
    }
    if let Some(most) = &exits.orders_per_day {
        args.push(format!("orders_per_day={}", expr(most, 0)));
    }
    if let Some(most) = &exits.losing_days {
        args.push(format!("losing_days={}", expr(most, 0)));
    }
    if exits.open_entries != Exits::default().open_entries {
        args.push(format!("open_entries={}", exits.open_entries));
    }
    format!("exits({})", args.join(", "))
}

fn test(test: &TestRules) -> String {
    let mut args = vec![
        format!("fill=\"{}\"", test.fill.code()),
        format!("path=\"{}\"", test.path.code()),
        format!("ema_start=\"{}\"", test.ema_start.code()),
    ];
    if let Some(tick) = test.tick {
        args.push(format!("tick={tick}"));
    }
    if let Some(steps) = test.slippage {
        args.push(format!("slippage={steps}"));
    }
    if test.reversal != Reversal::WhenFilled {
        args.push(format!("reversal=\"{}\"", test.reversal.code()));
    }
    format!("test({})", args.join(", "))
}

fn protection(args: &mut Vec<String>, protection: &Protection) {
    let mut level = |name: &str, level: &Level| {
        let (suffix, value) = match level {
            Level::Points(value) => ("", value),
            Level::Percent(value) => ("_percent", value),
            Level::Price(value) => ("_price", value),
        };
        args.push(format!("{name}{suffix}={}", expr(value, 0)));
    };
    if let Some(stop) = &protection.stop {
        level("stop", stop);
    }
    if let Some(target) = &protection.target {
        level("target", target);
    }
    if let Some(trail) = &protection.trail {
        level("trail", &trail.by);
        if let Some(after) = &trail.after {
            level("trail_after", after);
        }
    }
}

fn block(out: &mut String, indent: usize, steps: &[Step]) {
    if !steps
        .iter()
        .any(|step| !matches!(step.action, Action::Note(_)))
    {
        line(out, indent, "pass");
    }
    for step in steps {
        comment(out, indent, step.comment.as_ref());
        action(out, indent, &step.action);
    }
}

fn action(out: &mut String, indent: usize, action: &Action) {
    match action {
        Action::Set { name, value } => {
            line(out, indent, &format!("{name} = {}", expr(value, 0)));
        }
        Action::Change { list, how } => {
            line(out, indent, &format!("{list}.{}", change(how)));
        }
        Action::If {
            when,
            then,
            otherwise_if,
            otherwise,
        } => {
            line(out, indent, &format!("if {}:", expr(when, 0)));
            block(out, indent + 1, then);
            for branch in otherwise_if {
                comment(out, indent, branch.comment.as_ref());
                line(out, indent, &format!("elif {}:", expr(&branch.when, 0)));
                block(out, indent + 1, &branch.then);
            }
            if !otherwise.is_empty() {
                line(out, indent, "else:");
                block(out, indent + 1, otherwise);
            }
        }
        Action::Repeat {
            counter,
            from,
            to,
            body,
        } => {
            let range = format!("range({}, {})", expr(from, 0), expr(to, 0));
            line(out, indent, &format!("for {counter} in {range}:"));
            block(out, indent + 1, body);
        }
        Action::Leave => line(out, indent, "break"),
        Action::Enter(entry) => line(out, indent, &enter(entry)),
        Action::Protect {
            id,
            name,
            part: size,
            protection: p,
        } => {
            let mut args = Vec::new();
            protection(&mut args, p);
            if let Some(id) = id {
                args.push(format!("id={}", text(id)));
            }
            args.extend(size.as_ref().map(part));
            if let Some(name) = name {
                args.push(format!("name={}", text(name)));
            }
            line(out, indent, &format!("protect({})", args.join(", ")));
        }
        Action::Close { id, part: size } => {
            let mut args: Vec<_> = id.iter().map(|id| text(id)).collect();
            args.extend(size.as_ref().map(part));
            line(out, indent, &format!("close_position({})", args.join(", ")));
        }
        Action::Cancel { id } => {
            let id = id.as_ref().map(|id| text(id)).unwrap_or_default();
            line(out, indent, &format!("cancel({id})"));
        }
        Action::NotConverted { source, reason } => {
            let (source, reason) = (text(source), text(reason));
            line(
                out,
                indent,
                &format!("not_converted({source}, reason={reason})"),
            );
        }
        Action::Note(text) => comment(out, indent, Some(text)),
    }
}

fn change(how: &Change) -> String {
    let value = |value: &Expr| expr(value, 0);
    match how {
        Change::Add(new) => format!("add({})", value(new)),
        Change::Insert { at, value: new } => format!("insert({}, {})", value(at), value(new)),
        Change::Replace { at, value: new } => format!("replace({}, {})", value(at), value(new)),
        Change::Remove(at) => format!("remove({})", value(at)),
        Change::Clear => "clear()".to_owned(),
        Change::Fill { times, value: new } => format!("fill({}, {})", value(times), value(new)),
        Change::Copy { of, from, to } => {
            let to = to.as_ref().map(|to| format!(", {}", value(to)));
            format!("copy({of}, {}{})", value(from), to.unwrap_or_default())
        }
        Change::Sort { down: false } => "sort()".to_owned(),
        Change::Sort { down: true } => "sort(down=True)".to_owned(),
        Change::Reverse => "reverse()".to_owned(),
    }
}

fn part(part: &Part) -> String {
    let (name, size) = match part {
        Part::Percent(size) => ("percent", size),
        Part::Units(size) => ("units", size),
        Part::Lots(size) => ("lots", size),
        Part::TotalUnits(size) => ("total_units", size),
    };
    format!("{name}={}", expr(size, 0))
}

fn enter(entry: &Entry) -> String {
    let (name, size) = match &entry.size {
        Size::Lots(size) => ("lots", size),
        Size::Units(size) => ("units", size),
        Size::Money(size) => ("money", size),
        Size::EquityPercent(size) => ("equity_percent", size),
    };
    let mut args = vec![format!("{name}={}", expr(size, 0))];
    if let Some(limit) = &entry.limit {
        args.push(format!("limit={}", expr(limit, 0)));
    }
    if let Some(trigger) = &entry.trigger {
        args.push(format!("trigger={}", expr(trigger, 0)));
    }
    if let Some(option) = &entry.option {
        args.push(format!(
            "option={}({}, {})",
            option.right.code(),
            expr(&option.strikes, 0),
            text(option.expiry.code())
        ));
    }
    protection(&mut args, &entry.protection);
    if let Some(id) = &entry.id {
        args.push(format!("id={}", text(id)));
    }
    if let Some(group) = &entry.group {
        args.push(format!("group={}", text(group)));
    }
    format!("{}({})", entry.side.code(), args.join(", "))
}

/// How tightly each kind of value holds together, loosest first. The reader
/// uses the same order.
pub mod strength {
    pub const CHOOSE: u8 = 0;
    pub const ANY: u8 = 1;
    pub const ALL: u8 = 2;
    pub const NOT: u8 = 3;
    pub const COMPARE: u8 = 4;
    pub const SUM: u8 = 5;
    pub const PRODUCT: u8 = 6;
    pub const MINUS: u8 = 7;
    pub const WHOLE: u8 = 8;
}

/// One value as code, which [`super::read_value`] reads back.
#[must_use]
pub fn write_value(value: &Expr) -> String {
    expr(value, 0)
}

/// The value as code, in brackets when it is looser than `needed`.
fn expr(value: &Expr, needed: u8) -> String {
    use strength::{ALL, ANY, CHOOSE, COMPARE, MINUS, NOT, PRODUCT, SUM, WHOLE};

    use crate::file::MathOp;
    let join = |parts: &[Expr], word: &str, strength: u8| {
        let parts: Vec<String> = parts.iter().map(|part| expr(part, strength + 1)).collect();
        (parts.join(word), strength)
    };
    let (code, strength) = match value {
        Expr::Number(number) => (
            number.to_string(),
            if number.is_sign_negative() {
                MINUS
            } else {
                WHOLE
            },
        ),
        Expr::Truth(value) => (truth(*value).to_owned(), WHOLE),
        Expr::Text(value) => (text(value), WHOLE),
        Expr::Clock(clock) => (format!("\"{clock}\""), WHOLE),
        Expr::Missing => ("None".to_owned(), WHOLE),
        Expr::Name(name) => (name.clone(), WHOLE),
        Expr::Past { of, back } => (format!("{}[{}]", expr(of, WHOLE), expr(back, 0)), WHOLE),
        Expr::Not(inner) => (format!("not {}", expr(inner, NOT)), NOT),
        Expr::Minus(inner) => {
            // `-1` is a number of its own, so the opposite of 1 is `-(1)`.
            let bare = matches!(**inner, Expr::Number(_));
            let inner = expr(inner, MINUS);
            let code = if bare {
                format!("-({inner})")
            } else {
                format!("-{inner}")
            };
            (code, MINUS)
        }
        Expr::Math { op, left, right } => {
            let strength = match op {
                MathOp::Add | MathOp::Subtract => SUM,
                MathOp::Multiply | MathOp::Divide | MathOp::Remainder => PRODUCT,
            };
            let (left, right) = (expr(left, strength), expr(right, strength + 1));
            (format!("{left} {} {right}", op.code()), strength)
        }
        Expr::Compare { op, left, right } => {
            let (left, right) = (expr(left, SUM), expr(right, SUM));
            (format!("{left} {} {right}", op.code()), COMPARE)
        }
        Expr::All(parts) => join(parts, " and ", ALL),
        Expr::Any(parts) => join(parts, " or ", ANY),
        Expr::Choose {
            when,
            then,
            otherwise,
        } => {
            let (then, when) = (expr(then, ANY), expr(when, ANY));
            let otherwise = expr(otherwise, CHOOSE);
            (format!("{then} if {when} else {otherwise}"), CHOOSE)
        }
        Expr::Call { name, inputs } => {
            let mut code = format!("{name}(");
            for (index, input) in inputs.iter().enumerate() {
                let comma = if index == 0 { "" } else { ", " };
                let _ = write!(code, "{comma}{}", expr(input, 0));
            }
            code.push(')');
            (code, WHOLE)
        }
    };
    if strength < needed {
        format!("({code})")
    } else {
        code
    }
}
