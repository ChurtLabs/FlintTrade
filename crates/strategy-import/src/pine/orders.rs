//! Orders: the `strategy(...)` line and everything that places one.

use flinttrade_core::Decimal;
use flinttrade_strategy::file::{
    Action, CompareOp, Entry, Expr, FillTime, Level, Loss, Part, Protection, Side, Size, Trail,
};
use pinewasm_syntax::ast::{CallArg, Expr as Pine, StrategyDecl};

use super::inputs::plain;
use flinttrade_strategy::words::Kind;

use super::value::{self, Val, above, add, below, both, call, choose, equal, mul, name, num, sub};
use super::{Block, Place, Read, Reader, shown};

/// What a size without a quantity of its own counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeUnit {
    Units,
    Money,
    EquityPercent,
}

/// An exit the script gave an entry.
#[derive(Debug, Clone)]
pub struct OwnExit {
    id: String,
    is_named: bool,
    takes_all: bool,
}

/// What a candle's `strategy.order` calls add up to, as units to buy, and the
/// names they gave their buys and sells.
#[derive(Debug, Clone)]
pub struct Net {
    name: String,
    ids: [Option<String>; 2],
    line: usize,
}

/// The inputs of `strategy(...)`, in order.
const STRATEGY: &[&str] = &[
    "title",
    "shorttitle",
    "overlay",
    "format",
    "precision",
    "scale",
    "pyramiding",
    "calc_on_order_fills",
    "calc_on_every_tick",
    "max_bars_back",
    "backtest_fill_limits_assumption",
    "default_qty_type",
    "default_qty_value",
    "initial_capital",
    "currency",
    "slippage",
    "commission_type",
    "commission_value",
    "process_orders_on_close",
];

/// Finds an order's inputs by name or place. Unlike other calls, one it does
/// not know is refused only when it could matter.
struct Args<'p> {
    of: &'p str,
    given: Vec<(&'p str, &'p Pine)>,
}

impl<'p> Args<'p> {
    fn new(of: &'p str, args: &'p [CallArg], inputs: &[&'p str]) -> Read<Self> {
        let mut given = Vec::new();
        for (index, arg) in args.iter().enumerate() {
            let name = match &arg.name {
                Some(name) => name.name.as_str(),
                None => inputs
                    .get(index)
                    .copied()
                    .ok_or_else(|| format!("{of} is given too many inputs"))?,
            };
            given.push((name, &arg.value));
        }
        Ok(Self { of, given })
    }

    fn take(&mut self, name: &str) -> Option<&'p Pine> {
        let index = self.given.iter().position(|(known, _)| *known == name)?;
        Some(self.given.remove(index).1)
    }

    fn need(&mut self, name: &str) -> Read<&'p Pine> {
        self.take(name)
            .ok_or_else(|| format!("{} is missing its {name}", self.of))
    }

    /// Refuses what is left, except words for people and alerts.
    fn done(self) -> Read<()> {
        for (name, _) in &self.given {
            if !name.contains("comment") && !name.contains("alert") {
                return Err(format!("{} uses {name}, which FlintTrade has not", self.of));
            }
        }
        Ok(())
    }
}

impl Reader<'_> {
    /// The `strategy(...)` line.
    pub fn declaration(&mut self, declaration: &StrategyDecl) -> Read<()> {
        self.named_at.insert("strategy".to_owned(), self.line);
        let mut args = Args::new("strategy", &declaration.args, STRATEGY)?;
        if let Some(title) = args.take("title") {
            let title = self.value(title)?;
            if let Val::Expr(Expr::Text(title)) = title {
                let title: String = shown(&title).trim().chars().take(200).collect();
                if !title.is_empty() {
                    self.file.name = title;
                }
            }
        }
        if let Some(most) = args.take("pyramiding") {
            let most = self.plain_number(most, "pyramiding")?;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // held in range
            let most = most.clamp(1.0, 1000.0) as u32;
            self.file.exits.open_entries = most;
        }
        if let Some(money) = args.take("initial_capital") {
            let money = self.plain_number(money, "initial_capital")?;
            self.start_money = Decimal::from_str_exact(&format!("{money:.2}"))
                .map_err(|_| "the starting money is too large".to_owned())?
                .normalize();
        }
        if let Some(unit) = args.take("default_qty_type") {
            // Pine's words for these stand for plain text.
            let unit = match unit {
                Pine::Ident(unit) => unit.name.trim_start_matches("strategy."),
                Pine::Str { value, .. } => value.as_str(),
                _ => return Err("its kind of size is not written out".to_owned()),
            };
            self.default_size = match unit {
                "fixed" => SizeUnit::Units,
                "cash" => SizeUnit::Money,
                "percent_of_equity" => SizeUnit::EquityPercent,
                other => return Err(format!("{other} is not a kind of size")),
            };
            if self.default_size != SizeUnit::Units {
                self.note("sizes are rounded down to whole lots");
            }
        }
        if let Some(quantity) = args.take("default_qty_value") {
            self.default_quantity = num(self.plain_number(quantity, "default_qty_value")?);
        }
        let mut on = |reader: &mut Self, name: &str| -> Read<bool> {
            match args.take(name) {
                None => Ok(false),
                Some(value) => match reader.value(value)? {
                    Val::Expr(Expr::Truth(on)) => Ok(on),
                    _ => Err(format!("{name} is not true or false")),
                },
            }
        };
        if on(self, "process_orders_on_close")? {
            self.file.test.fill = FillTime::SameClose;
            self.note("its test fills at the close of the candle that asked, a price nobody could trade at");
        }
        if on(self, "calc_on_every_tick")? {
            self.note("its rules run once, when a candle has finished, not on every price");
        }
        if on(self, "use_bar_magnifier")? {
            self.note("its test reads one candle at a time, not the smaller candles inside");
        }
        if on(self, "calc_on_order_fills")? {
            return Err(
                "its rules run again after each fill; FlintTrade's run when a candle has finished"
                    .to_owned(),
            );
        }
        if let Some(steps) = args.take("slippage") {
            let steps = self.plain_number(steps, "slippage")?;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // held in range
            let steps = steps.clamp(0.0, 1e6) as u32;
            self.file.test.slippage = (steps > 0).then_some(steps);
        }
        for name in ["commission_type", "commission_value"] {
            if let Some(value) = args.take(name)
                && !matches!(value, Pine::Int { value: 0, .. })
            {
                self.note(
                    "FlintTrade uses the broker's and exchange's own charges, not the script's",
                );
            }
        }
        if let Some(rule) = args.take("close_entries_rule")
            && matches!(rule, Pine::Str { value, .. } if value == "ANY")
        {
            // This is how FlintTrade closes entries anyway.
        } else if self.file.exits.open_entries > 1 {
            self.note("closing one entry closes that entry, not the oldest one");
        }
        Ok(())
    }

    fn plain_number(&mut self, value: &Pine, name: &str) -> Read<f64> {
        let value = self.number(value)?;
        plain(&value).ok_or_else(|| format!("{name} is not a plain number"))
    }

    /// Adds the step for an order call.
    pub fn order(&mut self, callee: &str, args: &[CallArg], out: &mut Block) -> Read<()> {
        let inputs: &[&str] = match callee {
            "strategy.entry" if self.version < 5 => &[
                "id",
                "direction",
                "qty",
                "limit",
                "stop",
                "oca_name",
                "oca_type",
                "comment",
                "when",
                "alert_message",
            ],
            "strategy.entry" => &[
                "id",
                "direction",
                "qty",
                "limit",
                "stop",
                "oca_name",
                "oca_type",
                "comment",
                "alert_message",
                "disable_alert",
            ],
            "strategy.order" => &[
                "id",
                "direction",
                "qty",
                "limit",
                "stop",
                "oca_name",
                "oca_type",
                "comment",
                "alert_message",
                "disable_alert",
            ],
            "strategy.exit" => &[
                "id",
                "from_entry",
                "qty",
                "qty_percent",
                "profit",
                "limit",
                "loss",
                "stop",
                "trail_price",
                "trail_points",
                "trail_offset",
                "oca_name",
                "comment",
            ],
            "strategy.close" if self.version < 5 => &[
                "id",
                "when",
                "comment",
                "qty",
                "qty_percent",
                "alert_message",
            ],
            "strategy.close" => &[
                "id",
                "comment",
                "qty",
                "qty_percent",
                "alert_message",
                "immediately",
                "disable_alert",
            ],
            "strategy.close_all" if self.version < 5 => &["when", "comment"],
            "strategy.close_all" => &["comment", "alert_message", "immediately", "disable_alert"],
            "strategy.cancel" => &["id", "when"],
            "strategy.cancel_all" => &["when"],
            "strategy.risk.allow_entry_in" => return self.allow(args),
            "strategy.risk.max_intraday_loss"
            | "strategy.risk.max_drawdown"
            | "strategy.risk.max_cons_loss_days"
            | "strategy.risk.max_position_size"
            | "strategy.risk.max_intraday_filled_orders" => return self.limit(callee, args),
            _ if callee.starts_with("strategy.risk.") => {
                return Err(format!(
                    "{callee} has no match; set FlintTrade's own limits instead"
                ));
            }
            _ => {
                return Err(format!(
                    "{callee} has no match in FlintTrade; use an entry or a close"
                ));
            }
        };
        if let Some((when, ways)) = self.names_by_choice(args, inputs)? {
            let [then, otherwise] = ways.map(|args| {
                let mut block = Block::default();
                self.order(callee, &args, &mut block).map(|()| block)
            });
            self.push_if(vec![(when, None, then?)], otherwise?, out);
            return Ok(());
        }
        let mut args = Args::new(callee, args, inputs)?;
        let when = match args.take("when") {
            None => None,
            Some(when) => match self.question(when)? {
                Expr::Truth(true) => None,
                when => Some(when),
            },
        };
        let mut steps = Block::default();
        match callee {
            "strategy.entry" => self.entry(args, &mut steps)?,
            "strategy.order" => self.net_order(args, &mut steps)?,
            "strategy.exit" => self.exit(args, &mut steps)?,
            "strategy.close" | "strategy.close_all" => {
                let id = args.take("id").map(|id| self.id(id)).transpose()?;
                let part = self.part(&mut args)?;
                if let Some(now) = args.take("immediately")
                    && !matches!(now, Pine::Bool { value: false, .. })
                {
                    self.note("it closes at the next price after the candle, not at its close");
                }
                args.done()?;
                if self.is_sent(id.as_ref()) {
                    steps.push(self.line, Action::Close { id, part });
                }
            }
            _ => {
                let id = args.take("id").map(|id| self.id(id)).transpose()?;
                args.done()?;
                if self.is_sent(id.as_ref()) {
                    steps.push(self.line, Action::Cancel { id });
                }
            }
        }
        match when {
            Some(when) => self.push_if(vec![(when, None, steps)], Block::default(), out),
            None => {
                out.steps.extend(steps.steps);
                out.origins.extend(steps.origins);
            }
        }
        Ok(())
    }

    /// The question that chooses an order's name, and the call each way, when
    /// the script chooses between two names.
    fn names_by_choice(
        &mut self,
        args: &[CallArg],
        inputs: &[&str],
    ) -> Read<Option<(Expr, [Vec<CallArg>; 2])>> {
        for (index, arg) in args.iter().enumerate() {
            let named = arg.name.as_ref().map(|name| name.name.as_str());
            let named = named.or_else(|| inputs.get(index).copied());
            if !matches!(named, Some("id" | "from_entry"))
                || !matches!(
                    arg.value,
                    Pine::Ident(_) | Pine::Ternary { .. } | Pine::Group { .. }
                )
            {
                continue;
            }
            let Expr::Choose {
                when,
                then,
                otherwise,
            } = self.number(&arg.value)?
            else {
                continue;
            };
            let (Expr::Text(then), Expr::Text(otherwise)) = (*then, *otherwise) else {
                continue;
            };
            let ways = [then, otherwise].map(|value| {
                let mut args = args.to_vec();
                args[index].value = Pine::Str {
                    value,
                    span: arg.value.span(),
                };
                args
            });
            return Ok(Some((*when, ways)));
        }
        Ok(None)
    }

    /// Lets entries take one side only. An entry the other way closes what is
    /// open and goes no further.
    fn allow(&mut self, args: &[CallArg]) -> Read<()> {
        let mut args = Args::new("strategy.risk.allow_entry_in", args, &["value"])?;
        let Val::Sides(buys, sells) = self.value(args.need("value")?)? else {
            return Err("it is not clear which side it allows".to_owned());
        };
        args.done()?;
        if self.conditions > 0 || self.calls > 0 || self.entered {
            return Err("it limits entries to one side after others were allowed".to_owned());
        }
        if !self.is_fixed(&buys) || !self.is_fixed(&sells) {
            return Err("the side it allows changes while the strategy runs".to_owned());
        }
        for (allowed, more) in self.allowed.iter_mut().zip([*buys, *sells]) {
            *allowed = match (std::mem::replace(allowed, Expr::Missing), more) {
                (Expr::Truth(true), other) | (other, Expr::Truth(true)) => other,
                (Expr::Truth(false), _) | (_, Expr::Truth(false)) => Expr::Truth(false),
                (allowed, more) => both(allowed, more),
            };
        }
        if self.allowed == [Expr::Truth(false), Expr::Truth(false)] {
            return Err("it allows entries on neither side".to_owned());
        }
        Ok(())
    }

    /// A limit that ends the day or the strategy.
    fn limit(&mut self, callee: &str, args: &[CallArg]) -> Read<()> {
        let inputs: &[&str] = match callee {
            "strategy.risk.max_position_size" => &["contracts"],
            "strategy.risk.max_cons_loss_days" | "strategy.risk.max_intraday_filled_orders" => {
                &["count", "alert_message"]
            }
            _ => &["value", "type", "alert_message"],
        };
        let counts = inputs[0] != "value";
        let mut args = Args::new(callee, args, inputs)?;
        let most = self.number(args.need(inputs[0])?)?;
        let unit = if counts {
            None
        } else {
            Some(args.need("type")?)
        };
        args.done()?;
        if self.conditions > 0 || self.calls > 0 {
            return Err("it sets a limit only sometimes".to_owned());
        }
        if !self.is_fixed(&most) {
            return Err("its limit changes while the strategy runs".to_owned());
        }
        let again = || Err("it sets the same limit twice".to_owned());
        if let Some(unit) = unit {
            let loss = match unit {
                Pine::Ident(unit) if unit.name == "strategy.cash" => Loss::Money(most),
                Pine::Ident(unit) if unit.name == "strategy.percent_of_equity" => {
                    Loss::Percent(most)
                }
                _ => return Err("its limit is neither money nor a percentage".to_owned()),
            };
            let limit = if callee == "strategy.risk.max_drawdown" {
                &mut self.file.exits.drawdown
            } else {
                self.note("a day's loss counts from what the day before ended with");
                &mut self.file.exits.day_loss
            };
            if limit.is_some() {
                return again();
            }
            *limit = Some(loss);
        } else {
            let limit = match callee {
                "strategy.risk.max_position_size" => {
                    return self.most_held(most);
                }
                "strategy.risk.max_cons_loss_days" => {
                    self.note(
                        "a day counts as lost when it ends with less money than the day before",
                    );
                    &mut self.file.exits.losing_days
                }
                _ => &mut self.file.exits.orders_per_day,
            };
            if limit.is_some() {
                return again();
            }
            *limit = Some(most);
        }
        self.note("it is checked when a candle has finished, and then closes at the next price; Pine checks inside the candle and closes at once");
        Ok(())
    }

    /// The most units entries may open. With one entry open at a time, that is
    /// the most each may buy or sell.
    fn most_held(&mut self, most: Expr) -> Read<()> {
        if self.entered {
            return Err("it limits the size of entries after others were sent".to_owned());
        }
        if self.file.exits.open_entries > 1 {
            return Err(
                "it limits what several entries hold together, which FlintTrade can't check when each is sent"
                    .to_owned(),
            );
        }
        self.most_held = Some(match self.most_held.take() {
            Some(known) => call("min", [known, most]),
            None => most,
        });
        Ok(())
    }

    /// An order's name, which must be the same on every candle.
    fn id(&mut self, id: &Pine) -> Read<String> {
        let id = self.value(id)?;
        let id = self.expr(id)?;
        self.fixed_text(&id)
            .map(|id| shown(&id))
            .ok_or_else(|| "the entry's name changes from candle to candle".to_owned())
    }

    /// How much of an entry an exit closes; `None` for all of it.
    fn part(&mut self, args: &mut Args<'_>) -> Read<Option<Part>> {
        let percent = args.take("qty_percent");
        if let Some(units) = args.take("qty") {
            let units = self.number(units)?;
            if units != Expr::Missing {
                return Ok(Some(Part::Units(units)));
            }
        }
        let Some(percent) = percent else {
            return Ok(None);
        };
        let percent = self.number(percent)?;
        let is_all = percent == Expr::Missing || plain(&percent).is_some_and(|p| p >= 100.0);
        Ok((!is_all).then_some(Part::Percent(percent)))
    }

    /// The entry's group, of which only one may fill.
    fn group(&mut self, args: &mut Args<'_>) -> Read<Option<String>> {
        let name = args.take("oca_name");
        let kind = match args.take("oca_type") {
            None => "none",
            Some(Pine::Ident(kind)) => kind.name.trim_start_matches("strategy.oca."),
            Some(_) => return Err("the kind of its order group is not written out".to_owned()),
        };
        match (kind, name) {
            ("none", _) | (_, None) => Ok(None),
            ("cancel", Some(name)) => self.id(name).map(Some),
            _ => {
                Err("its order group makes the others smaller, which FlintTrade has not".to_owned())
            }
        }
    }

    fn price(&mut self, args: &mut Args<'_>, name: &str) -> Read<Option<Expr>> {
        let Some(price) = args.take(name) else {
            return Ok(None);
        };
        let price = self.number(price)?;
        Ok((price != Expr::Missing).then_some(price))
    }

    fn direction(&mut self, args: &mut Args<'_>) -> Read<Val> {
        let way = match args.take("direction") {
            Some(way) => way,
            None => args.need("long")?,
        };
        Ok(match self.value(way)? {
            // Version 2 wrote true for long and false for short.
            Val::Expr(Expr::Truth(true)) => Val::Side(Side::Buy),
            Val::Expr(Expr::Truth(false)) => Val::Side(Side::Sell),
            Val::Expr(Expr::Number(way)) if self.version < 5 => {
                Val::Side(if way == 0.0 { Side::Sell } else { Side::Buy })
            }
            Val::Expr(way) if self.version < 5 => {
                let buys = self.truth(way.into())?;
                if self.kind(&buys) != Kind::Truth {
                    return Err("it is not clear whether it buys or sells".to_owned());
                }
                Val::SideIf(Box::new(buys), Side::Buy, Side::Sell)
            }
            way => way,
        })
    }

    fn size(&mut self, args: &mut Args<'_>) -> Read<Size> {
        let quantity = match args.take("qty") {
            Some(quantity) => Some(self.number(quantity)?).filter(|q| *q != Expr::Missing),
            None => None,
        };
        Ok(match quantity {
            Some(quantity) if self.is_whole(&quantity) => Size::Units(quantity),
            Some(quantity) => {
                self.note("the quantity is rounded down to whole units");
                Size::Units(call("floor", [quantity]))
            }
            None => {
                let quantity = self.default_quantity.clone();
                match self.default_size {
                    SizeUnit::Units => Size::Units(quantity),
                    SizeUnit::Money => Size::Money(quantity),
                    SizeUnit::EquityPercent => Size::EquityPercent(quantity),
                }
            }
        })
    }

    /// `strategy.order`, which adds to what is held or takes from it. Those
    /// of one candle all fill at one price, so they are added up and sent as
    /// one order after the rules.
    fn net_order(&mut self, mut args: Args<'_>, out: &mut Block) -> Read<()> {
        let id = args.need("id")?;
        let id = self.id(id)?;
        let way = self.direction(&mut args)?;
        let Size::Units(units) = self.size(&mut args)? else {
            return Err("the size of strategy.order is money, not a number of units".to_owned());
        };
        if self.price(&mut args, "limit")?.is_some() || self.price(&mut args, "stop")?.is_some() {
            return Err(
                "strategy.order waits for a price; FlintTrade's entries do that".to_owned(),
            );
        }
        if self.group(&mut args)?.is_some() {
            return Err("strategy.order is in an order group".to_owned());
        }
        args.done()?;
        let others = self.live.orders.iter().any(|order| {
            !matches!(
                order.as_str(),
                "strategy.order"
                    | "strategy.exit"
                    | "strategy.risk.max_drawdown"
                    | "strategy.risk.max_intraday_loss"
                    | "strategy.risk.max_cons_loss_days"
            )
        });
        if others {
            return Err(
                "it uses strategy.order beside other orders, and what both do on one candle may differ"
                    .to_owned(),
            );
        }
        let sides = match &way {
            Val::Side(side) => vec![*side],
            Val::SideIf(_, first, second) => vec![*first, *second],
            _ => return Err("it is not clear whether it buys or sells".to_owned()),
        };
        let mut net = self.net.clone().unwrap_or_else(|| {
            let name = self.fresh("to_buy");
            self.remember_name(&name, Kind::Number, Place::Rules);
            Net {
                name,
                ids: [None, None],
                line: self.line,
            }
        });
        for side in &sides {
            let known = net.ids[usize::from(*side == Side::Sell)].get_or_insert(id.clone());
            if *known != id && self.live.orders.contains("strategy.exit") {
                return Err("its exits can't tell its orders apart".to_owned());
            }
        }
        // It takes no notice of how many entries may be open.
        self.file.exits.open_entries = 1000;
        self.entered = true;
        self.note("strategy.order calls on one candle are added up and sent as one order");
        let signed = |side| match side {
            Side::Buy => units.clone(),
            Side::Sell => Expr::Minus(Box::new(units.clone())),
        };
        let change = match way {
            Val::SideIf(when, first, second) => choose(*when, signed(first), signed(second)),
            _ => signed(sides[0]),
        };
        let set = Action::Set {
            name: net.name.clone(),
            value: match change {
                Expr::Minus(units) => sub(name(&net.name), *units),
                change => add(name(&net.name), change),
            },
        };
        out.push(self.line, set);
        self.net = Some(net);
        Ok(())
    }

    /// Sends what `strategy.order` added up to, after all the rules.
    pub fn send_net(&self, rules: &mut Block) {
        let Some(Net {
            name: net,
            ids,
            line,
        }) = self.net.clone()
        else {
            return;
        };
        let set = Action::Set {
            name: net.clone(),
            value: num(0.0),
        };
        let mut start = Block::default();
        start.push(line, set);
        rules.put_before(0, start);
        for (side, id) in [Side::Buy, Side::Sell].into_iter().zip(ids) {
            // Units to trade this way, and units held the other way.
            let (units, other) = if side == Side::Buy {
                (name(&net), Expr::Minus(Box::new(name("position"))))
            } else {
                (Expr::Minus(Box::new(name(&net))), name("position"))
            };
            let enter = |size| {
                let entry = Entry {
                    option: None,
                    side,
                    size: Size::Units(size),
                    limit: None,
                    trigger: None,
                    id: id.clone(),
                    group: None,
                    protection: Protection::default(),
                };
                let mut block = Block::default();
                block.push(line, Action::Enter(Box::new(entry)));
                block
            };
            let close = |part| {
                let mut block = Block::default();
                block.push(line, Action::Close { id: None, part });
                block
            };
            let questions = vec![
                (
                    value::compare(CompareOp::AtMost, other.clone(), num(0.0)),
                    None,
                    enter(units.clone()),
                ),
                (
                    below(units.clone(), other.clone()),
                    None,
                    close(Some(Part::TotalUnits(units.clone()))),
                ),
                (equal(units.clone(), other.clone()), None, close(None)),
            ];
            let mut inner = Block::default();
            self.push_if(questions, enter(sub(units.clone(), other)), &mut inner);
            self.push_if(
                vec![(above(units, num(0.0)), None, inner)],
                Block::default(),
                rules,
            );
        }
    }

    fn entry(&mut self, mut args: Args<'_>, out: &mut Block) -> Read<()> {
        let id = args.need("id")?;
        let id = self.id(id)?;
        let group = self.group(&mut args)?;
        let way = self.direction(&mut args)?;
        let size = self.size(&mut args)?;
        let size = match (self.most_held.clone(), size) {
            (None, size) => size,
            (Some(most), Size::Units(quantity)) => {
                let most = if self.is_whole(&most) {
                    most
                } else {
                    call("floor", [most])
                };
                Size::Units(call("min", [quantity, most]))
            }
            (Some(_), _) => {
                return Err(
                    "its size is money, and strategy.risk.max_position_size limits it in units"
                        .to_owned(),
                );
            }
        };
        let limit = self.price(&mut args, "limit")?;
        let trigger = self.price(&mut args, "stop")?;
        args.done()?;
        if [&limit, &trigger]
            .into_iter()
            .flatten()
            .any(|price| !self.is_always_known(price))
        {
            self.note("on a candle where its price can't be worked out, such as the first few, it waits; Pine sends a market order");
        }
        self.entered = true;
        let waits = limit.is_some() || trigger.is_some();
        let enter = |side| {
            Action::Enter(Box::new(Entry {
                option: None,
                side,
                size: size.clone(),
                limit: limit.clone(),
                trigger: trigger.clone(),
                id: Some(id.clone()),
                group: group.clone(),
                protection: Protection::default(),
            }))
        };
        // The step for one side, which the script may not allow.
        let order = |reader: &mut Self, side| -> Read<Block> {
            let mut out = Block::default();
            let allowed = reader.allowed[usize::from(side == Side::Sell)].clone();
            if allowed == Expr::Truth(true) {
                out.push(reader.line, enter(side));
                return Ok(out);
            }
            if waits {
                let reason = "it waits for a price on a side strategy.risk.allow_entry_in refuses";
                reader.keep(&allowed, true, (), reason.to_owned())?;
                out.push(reader.line, enter(side));
                return Ok(out);
            }
            reader
                .note("an entry on a side this script does not allow closes the position instead");
            let close = Action::Close {
                id: None,
                part: None,
            };
            if allowed == Expr::Truth(false) {
                out.push(reader.line, close);
                return Ok(out);
            }
            let mut blocks = [Block::default(), Block::default()];
            blocks[0].push(reader.line, enter(side));
            blocks[1].push(reader.line, close);
            let [then, otherwise] = blocks;
            reader.push_if(vec![(allowed, None, then)], otherwise, &mut out);
            Ok(out)
        };
        match way {
            Val::Side(side) => {
                let steps = order(self, side)?;
                out.steps.extend(steps.steps);
                out.origins.extend(steps.origins);
            }
            Val::SideIf(when, first, second) => {
                let then = order(self, first)?;
                let otherwise = order(self, second)?;
                self.push_if(vec![(*when, None, then)], otherwise, out);
            }
            _ => return Err("it is not clear whether it buys or sells".to_owned()),
        }
        Ok(())
    }

    /// Whether any line sends the entry called `id`. Where none does, Pine
    /// does nothing with it.
    fn is_sent(&mut self, id: Option<&String>) -> bool {
        let Some(id) = id else {
            return true;
        };
        self.asked.insert(id.clone());
        let nobody = self.nobody.contains(id);
        if nobody {
            self.note(format!(
                "no entry is called {id:?}, so as in Pine it does nothing"
            ));
        }
        !nobody
    }

    fn exit(&mut self, mut args: Args<'_>, out: &mut Block) -> Read<()> {
        let id = args.need("id")?;
        let id = self.id(id)?;
        let from = match args.take("from_entry") {
            Some(Pine::Str { value, .. }) if value.is_empty() => None,
            Some(from) => Some(self.id(from)?),
            None => None,
        };
        // An exit without a quantity takes the whole entry, so one after it
        // waits for nothing. That is rarely what was meant.
        let others = self.exits.get(&from).map_or(&[][..], Vec::as_slice);
        if let Some(first) = others
            .iter()
            .take_while(|e| e.id != id)
            .find(|e| e.takes_all)
        {
            let first = first.id.clone();
            self.note(format!(
                "the exit {first:?} already closes this entry, so as in Pine this one waits until that is gone; to use both, put both prices in one exit"
            ));
        }
        let part = self.part(&mut args)?;
        let ticks = |reader: &mut Self, args: &mut Args<'_>, name: &str| -> Read<Option<Level>> {
            let Some(ticks) = reader.price(args, name)? else {
                return Ok(None);
            };
            Ok(Some(Level::Points(mul(ticks, reader.tick()?))))
        };
        let target = ticks(self, &mut args, "profit")?;
        let limit = self.price(&mut args, "limit")?.map(Level::Price);
        let loss = ticks(self, &mut args, "loss")?;
        let stop = self.price(&mut args, "stop")?.map(Level::Price);
        if self.version >= 6
            && (target.is_some() && limit.is_some() || loss.is_some() && stop.is_some())
        {
            return Err("it gives one exit in two ways, a price and a number of ticks".to_owned());
        }
        let after_price = self.price(&mut args, "trail_price")?.map(Level::Price);
        let after = ticks(self, &mut args, "trail_points")?;
        let by = ticks(self, &mut args, "trail_offset")?;
        args.done()?;
        let by = by.filter(|by| *by != Level::Points(num(0.0)));
        let mut target = limit.or(target);
        let trail = match (by, after_price.or(after)) {
            (Some(by), after @ Some(_)) => Some(Trail { by, after }),
            (None, None) => None,
            (Some(_), None) => {
                self.note("its trailing stop has no price to start at, so it never does");
                None
            }
            // It sells where the price turns after this point, which is at
            // the point itself when it follows with no distance.
            (None, Some(after)) => {
                if target.is_some() {
                    return Err(
                        "it has a target and a trailing stop that follows at no distance"
                            .to_owned(),
                    );
                }
                self.note("its trailing stop follows at no distance, so it is a target at the price where it starts");
                target = Some(after);
                None
            }
        };
        let protection = Protection {
            // Before version 6 a price won over a number of ticks.
            stop: stop.or(loss),
            target,
            trail,
        };
        if protection.is_empty() {
            return Err("it has no price to exit at".to_owned());
        }
        if !self.is_sent(from.as_ref()) {
            return Ok(());
        }
        if part.is_some() {
            self.note("once it has filled, this exit does not work again for the same entry");
        }
        let others = self.exits.entry(from.clone()).or_default();
        let is_named = match others.iter_mut().find(|other| other.id == id) {
            Some(own) => {
                own.takes_all = part.is_none();
                own.is_named
            }
            None => {
                let is_named = part.is_some() || !others.is_empty();
                others.push(OwnExit {
                    id: id.clone(),
                    is_named,
                    takes_all: part.is_none(),
                });
                is_named
            }
        };
        out.push(
            self.line,
            Action::Protect {
                id: from,
                name: is_named.then_some(id),
                part,
                protection,
            },
        );
        Ok(())
    }
}
