//! A test of an option strategy of several legs, or of the wheel, on the
//! one-minute candles of options that have expired.
//!
//! The options are those Upstox lists for each expiry, so a strike that was
//! never listed is never picked. An expiry settles at the exchange's own
//! level or, until 6 December 2026, at the index's close.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use flinttrade_backtest::replay::spread::{
    Away, Chain, Contract, Costs, Leave, Plan, Round, Rounds, Shape, Skipped, play,
};
use flinttrade_backtest::replay::wheel::{Turned, Wheel, turn};
use flinttrade_backtest::replay::{Brokerage, Candle, PlayError, Slippage};
use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::instrument::{
    Instrument, InstrumentId as RulesInstrument, InstrumentKind, LotSchedule, LotTerms,
    SettlementKind,
};
use flinttrade_core::orders::expiry_history::{Cycle, index_settles_at_its_close};
use flinttrade_engine::settlement::FinalLevel;
use flinttrade_feed::history::Length;
use flinttrade_feed::model::InstrumentId;
use serde::Deserialize;
use serde_json::{Value, json};
use time::format_description::well_known::Iso8601;
use time::macros::format_description;
use time::{Date, Duration, Time};
use tokio::runtime::Handle;

use super::ask::{Refused, wrong};
use super::{Shared, State, Test};
use crate::history::History;
use crate::history::expired::{PastOption, Underlying};
use crate::nse_days::DailyRoutes;

/// The most days of one test. Upstox keeps about six months of them.
const DAYS: i64 = 200;
/// Options are quoted in steps of five paise.
const TICK: Decimal = Decimal::from_parts(5, 0, 0, false, 2);
const INVALID: &str = "test_invalid";

/// How far a strike is out of the money.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Distance {
    Strikes(i32),
    Percent(Decimal),
}

impl Distance {
    fn away(self) -> Away {
        match self {
            Self::Strikes(strikes) => Away::Strikes(strikes),
            Self::Percent(percent) => Away::Fraction(percent / Decimal::ONE_HUNDRED),
        }
    }

    /// Whether it is further out than `near`. Two of another unit can't be
    /// told apart before the price is known.
    fn is_past(self, near: Self) -> bool {
        match (self, near) {
            (Self::Strikes(far), Self::Strikes(near)) => far > near,
            (Self::Percent(far), Self::Percent(near)) => far > near,
            _ => true,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    underlying: String,
    from: String,
    to: String,
    shape: String,
    near: Option<Distance>,
    far: Option<Distance>,
    lots: Option<u32>,
    /// `weekly` or `monthly`.
    expiry: Option<String>,
    days_left: Option<i64>,
    enter: String,
    /// A time, or `expiry`.
    leave: String,
    stop_percent: Option<Decimal>,
    target_percent: Option<Decimal>,
    trail_percent: Option<Decimal>,
    slippage_percent: Option<Decimal>,
    broker: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AskedWheel {
    share: String,
    from: String,
    to: String,
    money: Decimal,
    put_percent: Option<Decimal>,
    call_percent: Option<Decimal>,
    days_left: Option<i64>,
    enter: Option<String>,
    least_premium_percent: Option<Decimal>,
    /// How many times its price an option may reach.
    stop_times: Option<Decimal>,
    slippage_percent: Option<Decimal>,
    broker: Option<String>,
}

/// What is tested.
#[derive(Debug)]
enum What {
    Legs(Shape, Plan),
    Wheel(Box<Wheel>),
}

/// One test, checked.
#[derive(Debug)]
pub(super) struct OptionsAsk {
    on: Underlying,
    days: (Date, Date),
    cycle: Cycle,
    what: What,
    costs: Costs,
}

fn invalid(message: &str) -> Refused {
    wrong(INVALID, message)
}

fn underlying(text: &str) -> Result<Underlying, Refused> {
    Underlying::parse(text)
        .ok_or_else(|| invalid("Name what the options are on, such as NFO:NIFTY."))
}

fn days(from: &str, to: &str, today: Date) -> Result<(Date, Date), Refused> {
    let day =
        |text: &str| Date::parse(text, &Iso8601::DATE).map_err(|_| invalid("A day is not a date."));
    let days = (day(from)?, day(to)?);
    if days.0 > days.1 || days.1 >= today || (days.1 - days.0).whole_days() >= DAYS {
        return Err(wrong(
            "bad_days",
            format!("Choose up to {DAYS} days, all before today."),
        ));
    }
    Ok(days)
}

fn clock(text: &str) -> Result<Time, Refused> {
    Time::parse(text, format_description!("[hour]:[minute]"))
        .map_err(|_| invalid("A time is written as 09:20."))
}

fn part(percent: Decimal) -> Decimal {
    percent / Decimal::ONE_HUNDRED
}

fn costs(slippage: Option<Decimal>, broker: Option<String>) -> Result<Costs, Refused> {
    let slippage = slippage.unwrap_or(Decimal::new(5, 1));
    if slippage < Decimal::ZERO || slippage > Decimal::from(50) {
        return Err(invalid("The slippage is from 0 to 50 percent."));
    }
    Ok(Costs {
        brokerage: broker.map_or(Brokerage::LeftOut, |broker| Brokerage::Published {
            broker,
            plan: None,
        }),
        slippage: Slippage {
            fraction: part(slippage),
            ticks: 1,
        },
        multiple: 1,
    })
}

impl OptionsAsk {
    pub(super) fn read(body: &[u8], today: Date) -> Result<Self, Refused> {
        let asked: Asked =
            serde_json::from_slice(body).map_err(|error| invalid(&error.to_string()))?;
        let shape = Shape::from_code(&asked.shape)
            .ok_or_else(|| invalid("The option strategy is not known."))?;
        let near = asked.near.unwrap_or(Distance::Strikes(2));
        let far = asked.far.unwrap_or(Distance::Strikes(4));
        if !far.is_past(near) {
            return Err(invalid(
                "The far strike must be further out than the near one.",
            ));
        }
        let plan = Plan {
            legs: shape.legs(near.away(), far.away(), asked.lots.unwrap_or(1)),
            days_left: asked.days_left.unwrap_or(0),
            enter: clock(&asked.enter)?,
            leave: if asked.leave == "expiry" {
                Leave::Expiry
            } else {
                Leave::At(clock(&asked.leave)?)
            },
            stop: asked.stop_percent.map(part),
            target: asked.target_percent.map(part),
            trail: asked.trail_percent.map(part),
        };
        Ok(Self {
            on: underlying(&asked.underlying)?,
            days: days(&asked.from, &asked.to, today)?,
            cycle: match asked.expiry.as_deref() {
                None | Some("weekly") => Cycle::Weekly,
                Some("monthly") => Cycle::Monthly,
                Some(_) => return Err(invalid("The expiry is weekly or monthly.")),
            },
            what: What::Legs(shape, plan),
            costs: costs(asked.slippage_percent, asked.broker)?,
        })
    }

    /// The same, for the wheel on one share.
    pub(super) fn wheel(body: &[u8], today: Date) -> Result<Self, Refused> {
        let asked: AskedWheel =
            serde_json::from_slice(body).map_err(|error| invalid(&error.to_string()))?;
        let on = underlying(&asked.share)?;
        let (venue, symbol) = on.parts();
        let exchange = if venue == "BFO" {
            Exchange::Bse
        } else {
            Exchange::Nse
        };
        let or = |given: Option<Decimal>, percent: i64| {
            part(given.unwrap_or_else(|| Decimal::from(percent)))
        };
        let wheel = Wheel {
            share: Instrument {
                id: RulesInstrument::new(exchange, symbol)
                    .map_err(|_| invalid("The share is not known."))?,
                symbol: symbol.to_owned(),
                underlying: symbol.to_owned(),
                kind: InstrumentKind::Equity,
                expiry: None,
                strike: None,
                tick_size: TICK,
                settlement: Some(SettlementKind::Delivery),
                lots: LotSchedule::fixed(Date::MIN, LotTerms::per_unit(1)),
                broker_quantities: Vec::new(),
            },
            capital: asked.money,
            put_away: or(asked.put_percent, 5),
            call_away: or(asked.call_percent, 5),
            enter: clock(asked.enter.as_deref().unwrap_or("09:30"))?,
            days_left: asked.days_left.unwrap_or(7),
            least_premium: part(asked.least_premium_percent.unwrap_or(Decimal::new(5, 1))),
            stop: asked.stop_times,
        };
        Ok(Self {
            days: days(&asked.from, &asked.to, today)?,
            on,
            cycle: Cycle::Monthly,
            what: What::Wheel(Box::new(wheel)),
            costs: costs(asked.slippage_percent, asked.broker)?,
        })
    }

    /// Whether the options are held until they settle.
    fn settles(&self) -> bool {
        match &self.what {
            What::Legs(_, plan) => plan.leave == Leave::Expiry,
            What::Wheel(_) => true,
        }
    }
}

/// Why a test ended early.
#[derive(Debug)]
enum Failed {
    Stopped,
    /// The code the price history answers with.
    Prices(&'static str),
    Play(PlayError),
}

impl From<PlayError> for Failed {
    fn from(error: PlayError) -> Self {
        Self::Play(error)
    }
}

impl From<&'static str> for Failed {
    fn from(code: &'static str) -> Self {
        Self::Prices(code)
    }
}

impl Failed {
    fn state(self) -> State {
        match self {
            Self::Stopped => State::Stopped,
            Self::Prices(code) => State::Failed(code, None),
            Self::Play(PlayError::NoCandles) => State::Failed("no_history", None),
            Self::Play(error) => State::Failed("strategy_stopped", Some(error.to_string())),
        }
    }
}

/// The options Upstox lists, downloaded as they are picked.
struct Listed<'a> {
    history: &'a History,
    files: &'a DailyRoutes,
    test: &'a Test,
    runtime: &'a Handle,
    on: &'a Underlying,
    index: &'a InstrumentId,
    /// Whether the options are held until they settle.
    settles: bool,
    /// The days they expired on, of each week or of each month.
    expiries: Vec<Date>,
    prices: Vec<Candle>,
    options: BTreeMap<Date, Vec<PastOption>>,
    settled: BTreeMap<Date, Option<Decimal>>,
}

impl Listed<'_> {
    fn options(&mut self, expiry: Date) -> Result<&[PastOption], Failed> {
        if !self.options.contains_key(&expiry) {
            let asked = self.history.past_options(self.on, expiry);
            self.options.insert(expiry, self.runtime.block_on(asked)?);
        }
        Ok(self.options.get(&expiry).map_or(&[], Vec::as_slice))
    }

    fn is_index(&self) -> bool {
        matches!(
            self.index.exchange(),
            Exchange::NseIndex | Exchange::BseIndex
        )
    }

    /// What the options that expired on `expiry` settled at.
    fn settled(&mut self, expiry: Date) -> Result<Option<Decimal>, Failed> {
        if let Some(known) = self.settled.get(&expiry) {
            return Ok(*known);
        }
        let (venue, symbol) = self.on.parts();
        let told = self.files.final_level(venue, symbol, expiry);
        let level = match self.runtime.block_on(told) {
            FinalLevel::Known(level) => Some(level),
            _ if self.is_index() && index_settles_at_its_close(expiry) => {
                let read = async {
                    let days = (expiry, expiry);
                    self.history.fetch(self.index, Length::Day, days).await?;
                    let interval = Length::Day.interval();
                    self.history.as_seen(self.index, interval, days).await
                };
                let (seen, _) = self.runtime.block_on(read)?;
                seen.candles.last().map(|day| day.bar.close)
            }
            _ => None,
        };
        self.settled.insert(expiry, level);
        Ok(level)
    }
}

impl Chain for Listed<'_> {
    type Error = Failed;

    fn prices(&self) -> &[Candle] {
        &self.prices
    }

    fn expiry(&mut self, on: Date, days_left: i64) -> Result<Option<Date>, Failed> {
        if self.test.is_stopped() {
            return Err(Failed::Stopped);
        }
        let done = self.prices.partition_point(|c| c.open_at.date() < on);
        self.test.done.store(done, Ordering::Relaxed);
        let from = on.checked_add(Duration::days(days_left));
        Ok(from.and_then(|from| self.expiries.iter().find(|day| **day >= from).copied()))
    }

    fn strike(
        &mut self,
        _on: Date,
        expiry: Date,
        near: Decimal,
        up: i32,
    ) -> Result<Option<Decimal>, Failed> {
        let mut strikes: Vec<_> = self.options(expiry)?.iter().map(|of| of.strike).collect();
        strikes.sort_unstable();
        strikes.dedup();
        let nearest = (0..strikes.len()).min_by_key(|at| (strikes[*at] - near).abs());
        Ok(nearest
            .and_then(|at| at.checked_add_signed(isize::try_from(up).ok()?))
            .and_then(|at| strikes.get(at).copied()))
    }

    fn contract(
        &mut self,
        days: (Date, Date),
        expiry: Date,
        strike: Decimal,
        kind: InstrumentKind,
    ) -> Result<Option<Contract>, Failed> {
        let put = kind == InstrumentKind::Put;
        let found = self
            .options(expiry)?
            .iter()
            .find(|option| option.strike == strike && option.put == put)
            .copied();
        let Some(option) = found else {
            return Ok(None);
        };
        let read = self.history.past_minutes(self.on, expiry, option, days);
        let Some(seen) = self.runtime.block_on(read)? else {
            return Ok(None);
        };
        let settled = if self.settles {
            self.settled(expiry)?
        } else {
            None
        };
        let (venue, symbol) = self.on.parts();
        let side = if put { "PE" } else { "CE" };
        let exchange = Exchange::from_code(venue).map_err(|_| "no_history")?;
        let id = RulesInstrument::new(exchange, &format!("{symbol}:{expiry}:{strike}:{side}"))
            .map_err(PlayError::from)?;
        let month = &expiry.month().to_string()[..3].to_uppercase();
        let (day, year) = (expiry.day(), expiry.year() % 100);
        Ok(Some(Contract {
            instrument: Instrument {
                id,
                symbol: format!("{symbol}{day:02}{month}{year:02}{strike}{side}"),
                underlying: symbol.to_owned(),
                kind,
                expiry: Some(expiry),
                strike: Some(strike),
                tick_size: TICK,
                settlement: Some(if self.is_index() {
                    SettlementKind::Cash
                } else {
                    SettlementKind::Delivery
                }),
                lots: LotSchedule::fixed(days.0, LotTerms::per_unit(option.lot_size.into())),
                broker_quantities: Vec::new(),
            },
            candles: seen.candles,
            settled,
        }))
    }
}

/// The last expiry of each month.
fn monthly(expiries: &[Date]) -> Vec<Date> {
    expiries
        .chunk_by(|a, b| (a.year(), a.month()) == (b.year(), b.month()))
        .filter_map(<[Date]>::last)
        .copied()
        .collect()
}

/// Runs one test to its end.
pub(super) async fn run(shared: Arc<Shared>, test: Arc<Test>, ask: OptionsAsk) -> State {
    match tried(shared, test, ask).await {
        Ok(result) => State::Done(result),
        Err(failed) => failed.state(),
    }
}

async fn tried(shared: Arc<Shared>, test: Arc<Test>, ask: OptionsAsk) -> Result<Value, Failed> {
    let history = &shared.history;
    let index = ask.on.instrument(&shared.book).ok_or("no_history")?;
    let mut expiries = history.past_expiries(&ask.on).await?;
    if ask.cycle == Cycle::Monthly {
        expiries = monthly(&expiries);
    }
    let parts = History::parts(Length::Minute, ask.days);
    test.stage(State::Prices, parts.len());
    for days in parts {
        if test.is_stopped() {
            return Err(Failed::Stopped);
        }
        history.fetch(&index, Length::Minute, days).await?;
        test.done.fetch_add(1, Ordering::Relaxed);
    }
    let interval = Length::Minute.interval();
    let (seen, as_of) = history.as_seen(&index, interval, ask.days).await?;
    test.stage(State::Running, seen.candles.len());
    let runtime = Handle::current();
    let work = tokio::task::spawn_blocking(move || {
        let mut chain = Listed {
            history: &shared.history,
            files: &shared.files,
            test: &test,
            runtime: &runtime,
            on: &ask.on,
            index: &index,
            settles: ask.settles(),
            expiries,
            prices: seen.candles,
            options: BTreeMap::new(),
            settled: BTreeMap::new(),
        };
        let mut shown = match &ask.what {
            What::Legs(shape, plan) => {
                let mut shown = rounds(&play(plan, &ask.costs, &mut chain)?);
                shown["shape"] = json!(shape.code());
                shown
            }
            What::Wheel(wheel) => turned(&turn(wheel, &ask.costs, &mut chain)?),
        };
        shown["as_of"] = json!(as_of);
        Ok(shown)
    });
    work.await.unwrap_or(Err(Failed::Prices("test_failed")))
}

fn counted(skipped: &BTreeMap<Skipped, usize>) -> BTreeMap<&'static str, usize> {
    let count = |(why, days): (&Skipped, &usize)| (why.code(), *days);
    skipped.iter().map(count).collect()
}

fn turned(turned: &Turned) -> Value {
    let steps: Vec<_> = turned
        .steps
        .iter()
        .map(|done| {
            json!({
                "at": done.at,
                "step": done.step.code(),
                "symbol": done.symbol,
                "price": done.price,
                "units": done.units,
            })
        })
        .collect();
    json!({
        "kind": "wheel",
        "net": turned.net,
        "charges": turned.charges,
        "holding": turned.holding,
        "shares": turned.shares,
        "skipped": counted(&turned.skipped),
        "brokerage_left_out": turned.brokerage_left_out,
        "later_brokerage": turned.later_brokerage,
        "estimated_charges": turned.estimated_charges,
        "steps": steps,
    })
}

fn rounds(played: &Rounds) -> Value {
    let charges: Decimal = played.rounds.iter().map(|round| round.charges).sum();
    let won = played
        .rounds
        .iter()
        .filter(|round| round.net > Decimal::ZERO);
    let worst = played.rounds.iter().map(|round| round.net).min();
    json!({
        "kind": "options",
        "net": played.net(),
        "charges": charges,
        "slippage": played.slippage,
        "won": won.count(),
        "worst": worst,
        "luck": played.luck(),
        "skipped": counted(&played.skipped),
        "untraded_closes": played.untraded_closes,
        "brokerage_left_out": played.brokerage_left_out,
        "later_brokerage": played.later_brokerage,
        "estimated_charges": played.estimated_charges,
        "rounds": played.rounds.iter().map(round).collect::<Vec<_>>(),
    })
}

fn round(round: &Round) -> Value {
    let legs: Vec<_> = round
        .legs
        .iter()
        .map(|leg| {
            json!({
                "symbol": leg.symbol,
                "side": leg.side.code(),
                "units": leg.units,
                "entry": leg.entry,
                "exit": leg.exit,
                "net": leg.net,
            })
        })
        .collect();
    json!({
        "opened_at": round.opened_at,
        "closed_at": round.closed_at,
        "expiry": round.expiry.to_string(),
        "ended": round.ended.code(),
        "premium": round.premium,
        "gross": round.gross,
        "charges": round.charges,
        "net": round.net,
        "legs": legs,
    })
}
