//! Option strategies of several legs: straddles, strangles, condors, flies
//! and two-legged spreads.
//!
//! [`play`] enters every leg of a [`Plan`] together, again and again, and
//! keeps the same rules as a [`Replay`](super::Replay). The strikes come from
//! a price known at the entry. A stop, a target or a trail is looked at when
//! candles have ended, and trades at each leg's next opening. A day on which
//! a leg has no contract, no price or no settlement is left out and counted
//! in [`Rounds::skipped`]: read that count before the profit.
//!
//! The money the broker blocks for sold options is not worked out, so a
//! result is in rupees and never a return on capital. Share options settle
//! by delivery, so here they must be left before they expire; the
//! [`wheel`](super::wheel) takes delivery.

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Product, Side};
use flinttrade_core::instrument::{Instrument, InstrumentKind};
use flinttrade_core::ist::IstDateTime;
use time::macros::time;
use time::{Date, Time};

use super::market::Market;
use super::run::check;
use super::{Brokerage, Candle, Cause, Fill, Margin, PlayError, Setup, Slippage};
use crate::money;
use crate::proof::luck_of_results;

/// When index and share options stop trading and settle.
const CLOSE: Time = time!(15:30);

/// How far out of the money a strike is: above the price for a call, below
/// it for a put. Less than zero is in the money.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Away {
    /// That many strikes from the one nearest to the price.
    Strikes(i32),
    /// The strike nearest to this fraction of the price away, such as 0.02.
    Fraction(Decimal),
}

impl Away {
    fn other_side(self) -> Self {
        match self {
            Self::Strikes(away) => Self::Strikes(-away),
            Self::Fraction(away) => Self::Fraction(-away),
        }
    }
}

/// One option of a strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Leg {
    /// Bought or sold at the entry.
    pub side: Side,
    /// A call or a put.
    pub kind: InstrumentKind,
    /// Its strike.
    pub away: Away,
    /// Lots.
    pub lots: u32,
}

/// The common strategies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// Sells the call and the put at the money. The loss has no limit.
    ShortStraddle,
    /// Buys both. Loses the premium when the price stays.
    LongStraddle,
    /// Sells a call and a put, each `near` out. The loss has no limit.
    ShortStrangle,
    /// Buys both.
    LongStrangle,
    /// A short strangle at `near`, with options bought at `far` to limit
    /// the loss.
    IronCondor,
    /// A short straddle, with options bought at `far` to limit the loss.
    IronFly,
    /// Sells a put at `near` and buys one at `far`: for a price that holds.
    BullPutSpread,
    /// Sells a call at `near` and buys one at `far`: for a price that does
    /// not rise.
    BearCallSpread,
    /// Buys a call at `near` and sells one at `far`: for a rising price.
    BullCallSpread,
    /// Buys a put at `near` and sells one at `far`: for a falling price.
    BearPutSpread,
    /// Sells a put and a call at `near`, and buys a call at `far`. The loss
    /// is limited only when the price rises.
    JadeLizard,
    /// Buys a call at `near` and sells two at `far`. The loss has no limit
    /// when the price rises far.
    CallRatioSpread,
    /// Buys a put at `near` and sells two at `far`: loses when the price
    /// falls far.
    PutRatioSpread,
    /// Buys a call `near` below the price and one `near` above it, and sells
    /// two at the money: for a price that stays. Loses no more than it paid.
    Butterfly,
}

impl Shape {
    /// Every one of them.
    pub const ALL: [Self; 14] = [
        Self::ShortStraddle,
        Self::LongStraddle,
        Self::ShortStrangle,
        Self::LongStrangle,
        Self::IronCondor,
        Self::IronFly,
        Self::BullPutSpread,
        Self::BearCallSpread,
        Self::BullCallSpread,
        Self::BearPutSpread,
        Self::JadeLizard,
        Self::CallRatioSpread,
        Self::PutRatioSpread,
        Self::Butterfly,
    ];

    /// Its name in files and answers.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::ShortStraddle => "short_straddle",
            Self::LongStraddle => "long_straddle",
            Self::ShortStrangle => "short_strangle",
            Self::LongStrangle => "long_strangle",
            Self::IronCondor => "iron_condor",
            Self::IronFly => "iron_fly",
            Self::BullPutSpread => "bull_put_spread",
            Self::BearCallSpread => "bear_call_spread",
            Self::BullCallSpread => "bull_call_spread",
            Self::BearPutSpread => "bear_put_spread",
            Self::JadeLizard => "jade_lizard",
            Self::CallRatioSpread => "call_ratio_spread",
            Self::PutRatioSpread => "put_ratio_spread",
            Self::Butterfly => "butterfly",
        }
    }

    /// The one named `code`.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|shape| shape.code() == code)
    }

    /// Its options, those bought first. A shape uses only the distances it
    /// names.
    #[must_use]
    pub fn legs(self, near: Away, far: Away, lots: u32) -> Vec<Leg> {
        use InstrumentKind::{Call, Put};
        use Side::{Buy, Sell};
        const AT: Away = Away::Strikes(0);
        let legs = match self {
            Self::ShortStraddle => vec![(Sell, Call, AT), (Sell, Put, AT)],
            Self::LongStraddle => vec![(Buy, Call, AT), (Buy, Put, AT)],
            Self::ShortStrangle => vec![(Sell, Call, near), (Sell, Put, near)],
            Self::LongStrangle => vec![(Buy, Call, near), (Buy, Put, near)],
            Self::IronCondor => vec![
                (Buy, Call, far),
                (Buy, Put, far),
                (Sell, Call, near),
                (Sell, Put, near),
            ],
            Self::IronFly => vec![
                (Buy, Call, far),
                (Buy, Put, far),
                (Sell, Call, AT),
                (Sell, Put, AT),
            ],
            Self::BullPutSpread => vec![(Buy, Put, far), (Sell, Put, near)],
            Self::BearCallSpread => vec![(Buy, Call, far), (Sell, Call, near)],
            Self::BullCallSpread | Self::CallRatioSpread => {
                vec![(Buy, Call, near), (Sell, Call, far)]
            }
            Self::BearPutSpread | Self::PutRatioSpread => {
                vec![(Buy, Put, near), (Sell, Put, far)]
            }
            Self::JadeLizard => vec![(Buy, Call, far), (Sell, Put, near), (Sell, Call, near)],
            Self::Butterfly => vec![
                (Buy, Call, near.other_side()),
                (Buy, Call, near),
                (Sell, Call, AT),
            ],
        };
        let sells_two = matches!(
            self,
            Self::CallRatioSpread | Self::PutRatioSpread | Self::Butterfly
        );
        legs.into_iter()
            .map(|(side, kind, away)| Leg {
                side,
                kind,
                away,
                lots: if sells_two && side == Sell {
                    lots.saturating_mul(2)
                } else {
                    lots
                },
            })
            .collect()
    }
}

/// When a strategy leaves, if nothing made it leave earlier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leave {
    /// The same day, at this time.
    At(Time),
    /// At the expiry, which settles every leg.
    Expiry,
}

/// What to trade and when. The stop, target and trail are fractions of the
/// premium taken in or paid for all legs together, before charges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Its options.
    pub legs: Vec<Leg>,
    /// Uses the nearest expiry at least this many days after the entry.
    pub days_left: i64,
    /// Enters at the first candle that opens at this time or later, on every
    /// day that begins with nothing held. A day's own candle opens at
    /// midnight.
    pub enter: Time,
    /// When to leave.
    pub leave: Leave,
    /// Leaves once this much is lost.
    pub stop: Option<Decimal>,
    /// Leaves once this much is won.
    pub target: Option<Decimal>,
    /// Leaves once the profit is this far below its best. The best begins at
    /// zero, so this is a stop from the start.
    pub trail: Option<Decimal>,
}

/// What trading costs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Costs {
    /// The broker's charges.
    pub brokerage: Brokerage,
    /// Slippage on every trade at the market.
    pub slippage: Slippage,
    /// Multiplies every cost, as [`Setup::cost_multiple`] does.
    pub multiple: u32,
}

impl Costs {
    pub(super) fn setup(&self, instrument: Instrument, product: Product) -> Setup {
        Setup {
            instrument,
            product,
            fund: None,
            // Whether the money covers a leg is not asked here.
            capital: Decimal::ONE,
            margin: Margin::Full,
            brokerage: self.brokerage.clone(),
            slippage: self.slippage,
            square_off: None,
            settlement_price: None,
            cost_multiple: self.multiple,
            late_candles: 0,
            trade_from: None,
            rules_on: None,
            perpetual: None,
            facts: BTreeMap::new(),
        }
    }
}

/// One option's past.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contract {
    /// The option.
    pub instrument: Instrument,
    /// Its candles, oldest first, as far as they are kept.
    pub candles: Vec<Candle>,
    /// What its index or share settled at on the expiry day.
    pub settled: Option<Decimal>,
}

/// Where the prices and the options of each past day come from.
pub trait Chain {
    /// Why something could not be read.
    type Error: From<PlayError>;

    /// The index's or share's own candles, oldest first.
    fn prices(&self) -> &[Candle];

    /// The nearest expiry at least `days_left` days after `on`, by the
    /// expiry days of that time.
    ///
    /// # Errors
    ///
    /// When it cannot be read.
    fn expiry(&mut self, on: Date, days_left: i64) -> Result<Option<Date>, Self::Error>;

    /// The strike that lies `up` strikes above the one nearest to `near`, or
    /// below it for an `up` under zero.
    ///
    /// # Errors
    ///
    /// When it cannot be read.
    fn strike(
        &mut self,
        on: Date,
        expiry: Date,
        near: Decimal,
        up: i32,
    ) -> Result<Option<Decimal>, Self::Error>;

    /// An option with its lots and candles over `days`, the entry day and
    /// the last day it can be held. `None` when they are not all kept.
    ///
    /// # Errors
    ///
    /// When it cannot be read.
    fn contract(
        &mut self,
        days: (Date, Date),
        expiry: Date,
        strike: Decimal,
        kind: InstrumentKind,
    ) -> Result<Option<Contract>, Self::Error>;
}

/// Why nothing was traded on a day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Skipped {
    /// No candle of the index or share at the entry time, or none before it.
    NoEntry,
    /// No expiry that far ahead is known.
    NoExpiry,
    /// An option is not among the ones kept.
    NoContract,
    /// Two legs came to the same option.
    SameStrike,
    /// An option did not trade at the entry, or less than was asked for.
    NoPrice,
    /// What the options settled at is not known.
    NoSettlement,
    /// The option expires after the last day given.
    Unfinished,
    /// The money does not cover the shares (the wheel).
    NoMoney,
    /// The premium is too small (the wheel).
    SmallPremium,
}

impl Skipped {
    /// Its name in answers.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::NoEntry => "no_entry",
            Self::NoExpiry => "no_expiry",
            Self::NoContract => "no_contract",
            Self::SameStrike => "same_strike",
            Self::NoPrice => "no_price",
            Self::NoSettlement => "no_settlement",
            Self::Unfinished => "unfinished",
            Self::NoMoney => "no_money",
            Self::SmallPremium => "small_premium",
        }
    }
}

/// Why a round ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// Its stop.
    Stop,
    /// Its target.
    Target,
    /// Its trail.
    Trail,
    /// The time to leave.
    Time,
    /// The expiry.
    Expiry,
}

impl Ended {
    /// Its name in answers.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Stop => "stop",
            Self::Target => "target",
            Self::Trail => "trail",
            Self::Time => "time",
            Self::Expiry => "expiry",
        }
    }
}

/// One leg of a round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegDone {
    /// The option.
    pub symbol: String,
    /// Bought or sold at the entry.
    pub side: Side,
    /// A call or a put.
    pub kind: InstrumentKind,
    /// Its strike.
    pub strike: Decimal,
    /// Units.
    pub units: u64,
    /// The price it was entered at.
    pub entry: Decimal,
    /// The price it was left at.
    pub exit: Decimal,
    /// Its own profit after charges.
    pub net: Decimal,
}

/// Every leg from the entry until all are closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Round {
    /// The entry.
    pub opened_at: IstDateTime,
    /// When the last leg closed.
    pub closed_at: IstDateTime,
    /// The expiry day of its options.
    pub expiry: Date,
    /// Why it ended.
    pub ended: Ended,
    /// Rupees taken in at the entry; below zero when paid.
    pub premium: Decimal,
    /// Profit before charges, slippage included.
    pub gross: Decimal,
    /// Charges and brokerage.
    pub charges: Decimal,
    /// Profit after charges.
    pub net: Decimal,
    /// Its legs.
    pub legs: Vec<LegDone>,
}

/// The result of [`play`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rounds {
    /// Every finished round, in order.
    pub rounds: Vec<Round>,
    /// Days on which nothing could be traded, by why.
    pub skipped: BTreeMap<Skipped, usize>,
    /// What slippage cost, which is already in the profits.
    pub slippage: Decimal,
    /// Legs closed at their last known price because they no longer traded.
    /// Really, they might not have closed.
    pub untraded_closes: usize,
    /// As in [`Replay`](super::Replay).
    pub estimated_charges: usize,
    /// As in [`Replay`](super::Replay).
    pub brokerage_left_out: usize,
    /// As in [`Replay`](super::Replay).
    pub later_brokerage: usize,
}

impl Rounds {
    /// Profit after charges.
    #[must_use]
    pub fn net(&self) -> Decimal {
        self.rounds.iter().map(|round| round.net).sum()
    }

    /// How often rounds without any edge would do this well, from 0 to 1.
    /// It knows only the days given: sold options win often and lose much
    /// more on a few days, and a past without such a day looks better than
    /// it is.
    #[must_use]
    pub fn luck(&self) -> f64 {
        luck_of_results(self.rounds.iter().map(|round| &round.net))
    }

    fn skip(&mut self, why: Skipped) {
        *self.skipped.entry(why).or_default() += 1;
    }
}

/// Whether `units` could have traded at this candle's opening.
pub(super) fn trades(candle: &Candle, units: u64) -> bool {
    candle
        .bar
        .volume
        .is_none_or(|volume| volume >= Decimal::from(units) && !volume.is_zero())
}

/// The last price known at `at`.
pub(super) fn known_price(prices: &[Candle], at: IstDateTime) -> Option<Decimal> {
    let known = prices.partition_point(|candle| candle.known_at <= at);
    Some(prices[..known].last()?.bar.close)
}

fn total(parts: impl IntoIterator<Item = Option<Decimal>>) -> Result<Decimal, PlayError> {
    parts
        .into_iter()
        .try_fold(Decimal::ZERO, |sum, part| money::add(sum, part?))
        .ok_or(PlayError::Overflow)
}

fn refuse(plan: &Plan) -> Result<(), PlayError> {
    let options = [InstrumentKind::Call, InstrumentKind::Put];
    if plan.legs.is_empty()
        || plan
            .legs
            .iter()
            .any(|leg| leg.lots == 0 || !options.contains(&leg.kind))
    {
        return Err(PlayError::Setting(
            "a plan needs calls or puts of at least one lot",
        ));
    }
    if matches!(plan.leave, Leave::At(at) if at <= plan.enter) {
        return Err(PlayError::Setting("a plan must leave after it enters"));
    }
    if plan.days_left < 0 {
        return Err(PlayError::Setting("days_left cannot be negative"));
    }
    if [plan.stop, plan.target, plan.trail]
        .into_iter()
        .flatten()
        .any(|part| part <= Decimal::ZERO)
    {
        return Err(PlayError::Setting(
            "a stop, a target and a trail must be above zero",
        ));
    }
    Ok(())
}

/// Plays `plan` on every day of `chain`.
///
/// # Errors
///
/// [`PlayError`] for a plan or for prices a test cannot be honest about, and
/// whatever `chain` could not read.
pub fn play<C: Chain>(plan: &Plan, costs: &Costs, chain: &mut C) -> Result<Rounds, C::Error> {
    refuse(plan)?;
    let prices = chain.prices().to_vec();
    let mut done = Rounds::default();
    let Some(last_day) = prices.last().map(|candle| candle.open_at.date()) else {
        return Err(PlayError::NoCandles.into());
    };
    let mut free_from = None;
    for today in prices.chunk_by(|a, b| a.open_at.date() == b.open_at.date()) {
        let day = today[0].open_at.date();
        if free_from.is_some_and(|from| day <= from) {
            continue;
        }
        let entry = today
            .iter()
            .map(|candle| candle.open_at)
            .find(|at| at.time() >= plan.enter)
            .filter(|at| !matches!(plan.leave, Leave::At(leave) if at.time() >= leave));
        let known = entry.and_then(|at| Some((at, known_price(&prices, at)?)));
        let Some((at, price)) = known else {
            done.skip(Skipped::NoEntry);
            continue;
        };
        match pick(plan, chain, at, price)? {
            Err(why) => done.skip(why),
            Ok((expiry, _)) if plan.leave == Leave::Expiry && expiry > last_day => {
                done.skip(Skipped::Unfinished);
            }
            Ok((expiry, contracts)) => {
                match round(plan, costs, (at, expiry), contracts, &mut done)? {
                    Err(why) => done.skip(why),
                    Ok(round) => {
                        free_from = Some(round.closed_at.date());
                        done.rounds.push(round);
                    }
                }
            }
        }
    }
    Ok(done)
}

type Picked = (Date, Vec<Contract>);

/// The options a trader would have picked at `at`, seeing `price`.
fn pick<C: Chain>(
    plan: &Plan,
    chain: &mut C,
    at: IstDateTime,
    price: Decimal,
) -> Result<Result<Picked, Skipped>, C::Error> {
    let day = at.date();
    let Some(expiry) = chain.expiry(day, plan.days_left)? else {
        return Ok(Err(Skipped::NoExpiry));
    };
    let until = match plan.leave {
        Leave::At(_) => day,
        Leave::Expiry => expiry,
    };
    let mut seen = Vec::new();
    let mut contracts = Vec::new();
    for leg in &plan.legs {
        let up = if leg.kind == InstrumentKind::Call {
            1
        } else {
            -1
        };
        let (near, strikes) = match leg.away {
            Away::Strikes(away) => (price, away.saturating_mul(up)),
            Away::Fraction(part) => (away_from(price, part, up)?, 0),
        };
        let Some(strike) = chain.strike(day, expiry, near, strikes)? else {
            return Ok(Err(Skipped::NoContract));
        };
        if seen.contains(&(leg.kind, strike)) {
            return Ok(Err(Skipped::SameStrike));
        }
        seen.push((leg.kind, strike));
        let Some(contract) = chain.contract((day, until), expiry, strike, leg.kind)? else {
            return Ok(Err(Skipped::NoContract));
        };
        if plan.leave == Leave::Expiry && contract.settled.is_none() {
            return Ok(Err(Skipped::NoSettlement));
        }
        contracts.push(contract);
    }
    Ok(Ok((expiry, contracts)))
}

/// `price` moved by a fraction of itself, up for 1 and down for -1.
pub(super) fn away_from(price: Decimal, part: Decimal, up: i32) -> Result<Decimal, PlayError> {
    money::mul(price, part * Decimal::from(up))
        .and_then(|by| money::add(price, by))
        .ok_or(PlayError::Overflow)
}

/// A leg while it is held.
struct Held<'a> {
    leg: Leg,
    market: Market<'a>,
    candles: &'a [Candle],
    units: u64,
    entry: Decimal,
    /// Its last known price.
    mark: Decimal,
    /// The first candle whose end has not been seen.
    next: usize,
}

impl Held<'_> {
    /// Its profit at the last known price, before charges.
    fn profit(&self, day: Date) -> Result<Decimal, PlayError> {
        let gained = money::sub(self.mark, self.entry).ok_or(PlayError::Overflow)?;
        let gained = self.worth(gained, day)?;
        Ok(match self.leg.side {
            Side::Buy => gained,
            Side::Sell => -gained,
        })
    }

    fn worth(&self, price: Decimal, day: Date) -> Result<Decimal, PlayError> {
        money::mul(price, Decimal::from(self.units))
            .and_then(|value| money::mul(value, self.market.per_unit(day).ok()?))
            .ok_or(PlayError::Overflow)
    }

    fn is_open(&self) -> bool {
        self.market.book.position().is_some()
    }

    /// The candle that opens at `at`, when the leg could trade on it.
    fn opening(&self, at: IstDateTime) -> Option<&Candle> {
        let found = self
            .candles
            .binary_search_by(|candle| candle.open_at.cmp(&at))
            .ok()?;
        Some(&self.candles[found]).filter(|candle| trades(candle, self.units))
    }
}

/// Enters every leg at `at` and holds them until the plan leaves.
fn round(
    plan: &Plan,
    costs: &Costs,
    (at, expiry): (IstDateTime, Date),
    contracts: Vec<Contract>,
    done: &mut Rounds,
) -> Result<Result<Round, Skipped>, PlayError> {
    let day = at.date();
    let product = match plan.leave {
        Leave::At(_) => Product::Mis,
        Leave::Expiry => Product::Nrml,
    };
    let parts: Vec<(Setup, Vec<Candle>)> = contracts
        .into_iter()
        .map(|contract| {
            let setup = Setup {
                settlement_price: contract.settled,
                square_off: match plan.leave {
                    Leave::At(time) => Some(time),
                    Leave::Expiry => None,
                },
                ..costs.setup(contract.instrument, product)
            };
            (setup, contract.candles)
        })
        .collect();
    let mut legs = Vec::with_capacity(parts.len());
    for (leg, (setup, candles)) in plan.legs.iter().zip(&parts) {
        if candles.is_empty() {
            return Ok(Err(Skipped::NoPrice));
        }
        let market = Market::new(setup, check(setup, candles)?)?;
        let units = market
            .lots(day)
            .and_then(|terms| terms.lot_size.checked_mul(u64::from(leg.lots)));
        let mut held = Held {
            leg: *leg,
            market,
            candles,
            units: units.unwrap_or_default(),
            entry: Decimal::ZERO,
            mark: Decimal::ZERO,
            next: candles.partition_point(|candle| candle.open_at < at),
        };
        let Some(open) = held.opening(at).map(|candle| candle.bar.open) else {
            return Ok(Err(Skipped::NoPrice));
        };
        if units.is_none() {
            return Ok(Err(Skipped::NoContract));
        }
        held.entry = held.market.slip.apply(open, leg.side)?;
        held.mark = held.entry;
        legs.push(held);
    }
    for held in &mut legs {
        let open = held
            .opening(at)
            .map_or(held.entry, |candle| candle.bar.open);
        let fill = Fill {
            order: String::new(),
            cause: Cause::Order,
            at,
            side: held.leg.side,
            units: held.units,
            price: held.entry,
            charges: held
                .market
                .charges(held.entry, held.units, held.leg.side, day)?,
        };
        held.market.fill(fill, open, day)?;
    }
    let premium = total(legs.iter().map(|held| {
        let value = held.worth(held.entry, day).ok()?;
        Some(match held.leg.side {
            Side::Buy => -value,
            Side::Sell => value,
        })
    }))?;

    let ended = hold(plan, at, premium.abs(), &mut legs)?;
    for held in &mut legs {
        if !held.is_open() {
            continue;
        }
        if ended == Ended::Expiry {
            held.market.expire(IstDateTime::new(expiry, CLOSE))?;
        } else if let Some(last) = held
            .candles
            .iter()
            .rfind(|candle| candle.open_at.date() == day || plan.leave == Leave::Expiry)
        {
            held.market
                .flatten(last.end_at, last.bar.close, Cause::DayEnd)?;
            done.untraded_closes += 1;
        }
    }

    let mut result = Round {
        opened_at: at,
        closed_at: at,
        expiry,
        ended,
        premium,
        gross: Decimal::ZERO,
        charges: Decimal::ZERO,
        net: Decimal::ZERO,
        legs: Vec::with_capacity(legs.len()),
    };
    for held in &legs {
        let market = &held.market;
        let Some(trade) = market.book.trades.first() else {
            continue;
        };
        result.closed_at = result.closed_at.max(trade.closed_at);
        result.gross = total([Some(result.gross), Some(trade.gross)])?;
        result.charges = total([Some(result.charges), Some(trade.charges)])?;
        result.net = total([Some(result.net), Some(trade.net)])?;
        result.legs.push(LegDone {
            symbol: market.setup.instrument.symbol.clone(),
            side: held.leg.side,
            kind: held.leg.kind,
            strike: market.setup.instrument.strike.unwrap_or_default(),
            units: held.units,
            entry: trade.entry,
            exit: trade.exit,
            net: trade.net,
        });
        done.slippage = total([Some(done.slippage), Some(market.book.slippage)])?;
        done.estimated_charges += market.estimated_charges;
        done.brokerage_left_out += market.brokerage_left_out;
        done.later_brokerage += market.later_brokerage;
    }
    Ok(Ok(result))
}

/// Walks the legs' candles after the entry, and closes what the plan says.
/// A leg that does not trade when it should close is closed at its next
/// candle; one with no such candle is still open afterwards.
fn hold(
    plan: &Plan,
    entered: IstDateTime,
    premium: Decimal,
    legs: &mut [Held<'_>],
) -> Result<Ended, PlayError> {
    let day = entered.date();
    let moments: BTreeSet<IstDateTime> = legs
        .iter()
        .flat_map(|held| held.candles)
        .map(|candle| candle.open_at)
        .filter(|&at| at > entered && (plan.leave == Leave::Expiry || at.date() == day))
        .collect();
    let part = |of: Option<Decimal>| {
        of.map(|of| money::mul(premium, of).ok_or(PlayError::Overflow))
            .transpose()
    };
    let (stop, target, trail) = (part(plan.stop)?, part(plan.target)?, part(plan.trail)?);
    let mut best = Decimal::ZERO;
    let mut leaving = None;
    for at in moments {
        if leaving.is_none() {
            for held in legs.iter_mut() {
                while let Some(candle) = held.candles.get(held.next)
                    && candle.known_at <= at
                {
                    held.mark = candle.bar.close;
                    held.next += 1;
                }
            }
            let profit = total(legs.iter().map(|held| held.profit(at.date()).ok()))?;
            best = best.max(profit);
            leaving = if stop.is_some_and(|stop| profit <= -stop) {
                Some(Ended::Stop)
            } else if target.is_some_and(|target| profit >= target) {
                Some(Ended::Target)
            } else if trail.is_some_and(|trail| best - profit >= trail) {
                Some(Ended::Trail)
            } else if matches!(plan.leave, Leave::At(leave) if at.time() >= leave) {
                Some(Ended::Time)
            } else {
                None
            };
        }
        if leaving.is_none() {
            continue;
        }
        for held in legs.iter_mut().filter(|held| held.is_open()) {
            if let Some(open) = held.opening(at).map(|candle| candle.bar.open) {
                held.market.flatten(at, open, Cause::Order)?;
            }
        }
        if !legs.iter().any(Held::is_open) {
            break;
        }
    }
    Ok(match (leaving, plan.leave) {
        // What was left to close until the contracts ended was settled.
        (Some(_), Leave::Expiry) if legs.iter().any(Held::is_open) => Ended::Expiry,
        (Some(why), _) => why,
        (None, Leave::Expiry) => Ended::Expiry,
        (None, Leave::At(_)) => Ended::Time,
    })
}
