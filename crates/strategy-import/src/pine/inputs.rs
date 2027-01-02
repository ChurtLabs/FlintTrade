//! `input(...)`: the values a script lets its user change.

use flinttrade_strategy::file::{CompareOp, Expr, SettingKind};
use pinewasm_syntax::ast::{CallArg, Expr as Pine, UnaryOp};

use super::calls::by_name;
use super::value::{self, Moment, Val};
use super::{Read, Reader, dates};

type Inputs<'p> = Vec<(&'static str, Option<&'p Pine>)>;

fn input<'p>(given: &Inputs<'p>, name: &str) -> Option<&'p Pine> {
    given
        .iter()
        .find(|(known, _)| *known == name)
        .and_then(|(_, value)| *value)
}

impl Reader<'_> {
    pub fn input(&mut self, callee: &str, args: &[CallArg]) -> Read<Val> {
        let legacy = callee == "input" && self.version < 5;
        let names: &[&'static str] = if legacy {
            &[
                "defval", "title", "type", "minval", "maxval", "confirm", "step", "options",
                "tooltip", "inline", "group",
            ]
        } else if matches!(callee, "input.int" | "input.float") {
            // With choices instead of bounds, they come third.
            let choices = matches!(
                args.get(2),
                Some(CallArg {
                    name: None,
                    value: Pine::Tuple { .. },
                    ..
                })
            );
            if choices {
                &[
                    "defval", "title", "options", "tooltip", "inline", "group", "confirm",
                    "display", "active",
                ]
            } else {
                &[
                    "defval", "title", "minval", "maxval", "step", "tooltip", "inline", "group",
                    "confirm", "display", "options", "active",
                ]
            }
        } else if matches!(
            callee,
            "input.string" | "input.enum" | "input.timeframe" | "input.session"
        ) {
            &[
                "defval", "title", "options", "tooltip", "inline", "group", "confirm", "display",
                "active",
            ]
        } else {
            &[
                "defval", "title", "tooltip", "inline", "group", "confirm", "display", "active",
            ]
        };
        let given = by_name(callee, args, names)?;
        let default = input(&given, "defval").ok_or("this setting has no value of its own")?;
        let label = match input(&given, "title") {
            Some(Pine::Str { value, .. }) => Some(value.clone()),
            _ => None,
        };
        // Older scripts name the kind; a plain input goes by its value.
        let kind = match callee.strip_prefix("input.") {
            Some(kind) => kind.to_owned(),
            None => match input(&given, "type") {
                Some(Pine::Ident(kind)) => kind.name.trim_start_matches("input.").to_owned(),
                _ => String::new(),
            },
        };
        match kind.as_str() {
            "source" => {
                self.naming = None;
                self.note("the price it reads can be changed in the code, not as a setting");
                return self.value(default);
            }
            "session" => {
                let naming = self.naming.take();
                let value = self.value(default)?;
                let Val::Expr(Expr::Text(hours)) = value else {
                    return Err("its session is not written out".to_owned());
                };
                let (from, to) = dates::read_session(&hours)?;
                let mut half = |clock: Expr, end: &str| {
                    let Expr::Clock(value) = clock else {
                        return clock;
                    };
                    let base = naming.as_ref().map_or("session", |(name, _)| name.as_str());
                    let comment = naming.as_ref().and_then(|(_, comment)| comment.clone());
                    self.naming = Some((format!("{base}_{end}"), comment));
                    let label = label.as_ref().map(|label| format!("{label}: {end}"));
                    self.setting(SettingKind::Clock { value }, label)
                };
                let (from, to) = (half(from, "from"), half(to, "to"));
                self.note("the session is now two settings, from and to");
                return Ok(Val::Hours(from, to));
            }
            "time" => {
                let naming = self.naming.take();
                let value = self.value(default)?;
                let Val::Moment(Moment::At(date, time)) = value else {
                    return Err("its date is not written out".to_owned());
                };
                let Expr::Number(date) = *date else {
                    return Err("its date is not written out".to_owned());
                };
                self.naming = naming;
                #[allow(clippy::cast_possible_truncation)] // eight digits
                let kind = whole(date as i64);
                let setting = self.setting(kind, label);
                self.note("the date is now written as year, month and day in one number");
                return Ok(Val::Moment(Moment::At(Box::new(setting), time)));
            }
            "color" => {
                self.naming = None;
                return self.value(default);
            }
            "symbol" | "text_area" => {
                self.naming = None;
                self.note("its text can be changed in the code, not as a setting");
                return self.value(default);
            }
            _ => {}
        }
        // A plain `input(close)` is a price.
        if !matches!(
            kind.as_str(),
            "integer" | "int" | "float" | "bool" | "string"
        ) && let Pine::Ident(word) = default
            && matches!(
                word.name.as_str(),
                "open" | "high" | "low" | "close" | "volume" | "hl2" | "hlc3" | "ohlc4" | "hlcc4"
            )
        {
            self.naming = None;
            self.note("the price it reads can be changed in the code, not as a setting");
            return self.value(default);
        }
        let naming = self.naming.take();
        let value = self.value(default)?;
        if let Val::Sides(..) = value {
            self.naming = naming;
            return self.sides_setting(default, input(&given, "options"), label);
        }
        let value = self.expr(value)?;
        let mut bound = |name: &str| -> Read<Option<f64>> {
            let Some(bound) = input(&given, name) else {
                return Ok(None);
            };
            let bound = self.number(bound)?;
            match plain(&bound) {
                Some(bound) => Ok(Some(bound)),
                None => Err(format!("the setting's {name} is not a plain number")),
            }
        };
        let (min, max, step) = (bound("minval")?, bound("maxval")?, bound("step")?);
        let kind = match value {
            Expr::Truth(value) => SettingKind::YesNo { value },
            Expr::Text(value) => {
                let mut options = Vec::new();
                if let Some(Pine::Tuple { elements, .. }) = input(&given, "options") {
                    for option in elements {
                        match self.value(option)? {
                            Val::Expr(Expr::Text(option)) => options.push(option),
                            _ => return Err("one of its choices is not a word".to_owned()),
                        }
                    }
                } else if kind == "enum" {
                    options = self.members_of(default);
                }
                if options.is_empty() {
                    options.push(value.clone());
                }
                SettingKind::Choice { value, options }
            }
            value => {
                let Some(number) = plain(&value) else {
                    return Err("the setting's value is not written out".to_owned());
                };
                if input(&given, "options").is_some() {
                    self.note("the setting now takes any number, not only its choices");
                }
                let is_whole = matches!(kind.as_str(), "integer" | "int")
                    || (kind.is_empty() && is_whole(default));
                #[allow(clippy::cast_possible_truncation)] // a setting this large is refused
                let cut = |bound: Option<f64>| bound.map(|bound| bound as i64);
                if is_whole && number.fract() == 0.0 {
                    SettingKind::Whole {
                        value: cut(Some(number)).unwrap_or_default(),
                        min: cut(min.map(f64::ceil)),
                        max: cut(max.map(f64::floor)),
                        step: cut(step).filter(|step| *step > 0),
                    }
                } else {
                    SettingKind::Number {
                        value: number,
                        min,
                        max,
                        step,
                    }
                }
            }
        };
        self.naming = naming;
        Ok(self.setting(kind, label).into())
    }

    /// A setting for the sides entries may take, in Pine's own words.
    fn sides_setting(
        &mut self,
        default: &Pine,
        options: Option<&Pine>,
        label: Option<String>,
    ) -> Read<Val> {
        let word = |of: &Pine| {
            match of {
                Pine::Ident(word) => word.name.strip_prefix("strategy.direction."),
                _ => None,
            }
            .map(str::to_owned)
            .ok_or_else(|| "one of its choices is not a direction".to_owned())
        };
        let value = word(default)?;
        let options = match options {
            Some(Pine::Tuple { elements, .. }) => {
                elements.iter().map(word).collect::<Read<Vec<_>>>()?
            }
            _ => ["long", "short", "all"].map(str::to_owned).to_vec(),
        };
        let setting = self.setting(SettingKind::Choice { value, options }, label);
        let is_not = |word: &str| {
            let word = Expr::Text(word.to_owned());
            Box::new(value::compare(CompareOp::NotEqual, setting.clone(), word))
        };
        Ok(Val::Sides(is_not("short"), is_not("long")))
    }

    fn members_of(&self, default: &Pine) -> Vec<String> {
        let Pine::Ident(word) = default else {
            return Vec::new();
        };
        let own = word.name.split('.').next().unwrap_or_default();
        self.enums.get(own).map_or_else(Vec::new, |kinds| {
            kinds.variants.iter().map(|v| v.name.name.clone()).collect()
        })
    }
}

const fn whole(value: i64) -> SettingKind {
    SettingKind::Whole {
        value,
        min: None,
        max: None,
        step: None,
    }
}

/// The number an expression is, if it is one.
pub fn plain(expr: &Expr) -> Option<f64> {
    match expr {
        Expr::Number(number) => Some(*number),
        Expr::Minus(inner) => plain(inner).map(|number| -number),
        _ => None,
    }
}

fn is_whole(expr: &Pine) -> bool {
    match expr {
        Pine::Int { .. } => true,
        Pine::Unary {
            op: UnaryOp::Neg,
            operand,
            ..
        } => is_whole(operand),
        _ => false,
    }
}
