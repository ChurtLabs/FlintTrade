//! The wheel: sells a put the money covers, takes the shares when the share
//! falls through its strike, then sells calls on them until they are called
//! away, and begins again.
//!
//! It earns small premiums often and keeps the whole fall of the share, so
//! [`Turned::holding`] says what simply buying the same shares would have
//! made. Charges for taking or giving shares at an expiry are the ones of an
//! ordinary delivery trade at the strike; many brokers charge more.
//! Dividends, splits and bonuses are not counted: leave out the periods
//! around a split or a bonus.

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Product, Side};
use flinttrade_core::instrument::{Instrument, InstrumentKind};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::charges::classify_fill;
use time::macros::time;
use time::{Date, Time};

use super::market::Market;
use super::run::check;
use super::spread::{Chain, Costs, Skipped, away_from, known_price, trades};
use super::{Candle, Cause, Fill, PlayError, Setup};
use crate::money;

/// How the wheel is run. Options are looked for once on each day that begins
/// with none sold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wheel {
    /// The share.
    pub share: Instrument,
    /// Rupees to begin with. A put is sold only when they cover its shares.
    pub capital: Decimal,
    /// How far below the price the put's strike is, as a fraction.
    pub put_away: Decimal,
    /// How far above the price the call's strike is, as a fraction. It is
    /// never below what the shares cost.
    pub call_away: Decimal,
    /// Sells at the first candle that opens at this time or later. A day's own
    /// candle opens at midnight.
    pub enter: Time,
    /// Uses the nearest expiry at least this many days ahead.
    pub days_left: i64,
    /// The smallest premium to sell for, as a fraction of the strike.
    pub least_premium: Decimal,
    /// Buys the option back once its price is this many times what it was
    /// sold for.
    pub stop: Option<Decimal>,
}

/// What happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// A put was sold.
    SoldPut,
    /// The put was bought back at the stop.
    BoughtPut,
    /// The put was exercised: the shares came in at its strike.
    TookShares,
    /// A call was sold on the shares.
    SoldCall,
    /// The call was bought back at the stop.
    BoughtCall,
    /// The call was exercised: the shares went out at its strike.
    GaveShares,
    /// The option expired worthless.
    Expired,
}

/// One step of the wheel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    /// When.
    pub at: IstDateTime,
    /// What.
    pub step: Step,
    /// The option.
    pub symbol: String,
    /// The option's price, or the strike when shares moved.
    pub price: Decimal,
    /// Units.
    pub units: u64,
}

/// The result of [`turn`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Turned {
    /// Every step, in order.
    pub steps: Vec<Done>,
    /// Shares held at the end, counted in `net` at the last close.
    pub shares: u64,
    /// Profit after charges. An option still sold at the end counts at its
    /// last known price.
    pub net: Decimal,
    /// Charges and brokerage.
    pub charges: Decimal,
    /// What as many shares as the first put was sold for would have made,
    /// bought when it was sold and sold at the last close.
    pub holding: Decimal,
    /// Days on which no option could be sold, by why.
    pub skipped: BTreeMap<Skipped, usize>,
    /// As in [`Replay`](super::Replay).
    pub estimated_charges: usize,
    /// As in [`Replay`](super::Replay).
    pub brokerage_left_out: usize,
    /// As in [`Replay`](super::Replay).
    pub later_brokerage: usize,
}

/// The option that is sold.
struct Sold {
    setup: Setup,
    candles: Vec<Candle>,
    kind: InstrumentKind,
    strike: Decimal,
    expiry: Date,
    settled: Option<Decimal>,
    units: u64,
    price: Decimal,
    mark: Decimal,
}

struct Shares {
    units: u64,
    /// What one cost.
    cost: Decimal,
}

struct Turning<'a> {
    wheel: &'a Wheel,
    costs: &'a Costs,
    cash: Decimal,
    shares: Option<Shares>,
    result: Turned,
}

fn value(price: Decimal, units: u64) -> Result<Decimal, PlayError> {
    money::mul(price, Decimal::from(units)).ok_or(PlayError::Overflow)
}

fn plus(a: Decimal, b: Decimal) -> Result<Decimal, PlayError> {
    money::add(a, b).ok_or(PlayError::Overflow)
}

impl Step {
    /// Its name in answers.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::SoldPut => "sold_put",
            Self::BoughtPut => "bought_put",
            Self::TookShares => "took_shares",
            Self::SoldCall => "sold_call",
            Self::BoughtCall => "bought_call",
            Self::GaveShares => "gave_shares",
            Self::Expired => "expired",
        }
    }
}

impl Turning<'_> {
    /// Trades `units` at `price` before slippage, and returns the price it
    /// got. Shares that move at an expiry move at the strike itself.
    fn trade(
        &mut self,
        setup: &Setup,
        side: Side,
        (price, units): (Decimal, u64),
        at: IstDateTime,
        step: (Step, &str),
    ) -> Result<Decimal, PlayError> {
        let day = at.date();
        let charge = classify_fill(
            &setup.instrument.symbol,
            setup.instrument.id.exchange().code(),
            setup.product.code(),
        )
        .map_err(PlayError::NoCharges)?;
        let mut market = Market::new(setup, Some(charge))?;
        let got = if setup.product == Product::Cnc {
            price
        } else {
            market.slip.apply(price, side)?
        };
        let charges = market.charges(got, units, side, day)?;
        let fill = Fill {
            order: String::new(),
            cause: Cause::Order,
            at,
            side,
            units,
            price: got,
            charges,
        };
        market.fill(fill, price, day)?;
        let moved = value(got, units)?;
        let moved = match side {
            Side::Buy => -moved,
            Side::Sell => moved,
        };
        self.cash = plus(plus(self.cash, moved)?, -charges)?;
        self.result.charges = plus(self.result.charges, charges)?;
        self.result.estimated_charges += market.estimated_charges;
        self.result.brokerage_left_out += market.brokerage_left_out;
        self.result.later_brokerage += market.later_brokerage;
        self.note(at, step, got, units);
        Ok(got)
    }

    fn note(&mut self, at: IstDateTime, step: (Step, &str), price: Decimal, units: u64) {
        self.result.steps.push(Done {
            at,
            step: step.0,
            symbol: step.1.to_owned(),
            price,
            units,
        });
    }

    fn share(&self) -> Setup {
        self.costs.setup(self.wheel.share.clone(), Product::Cnc)
    }

    /// The option ended with the share at its settlement level.
    fn expire(&mut self, sold: &Sold) -> Result<(), PlayError> {
        let level = sold.settled.ok_or(PlayError::NoSettlementPrice)?;
        let at = IstDateTime::new(sold.expiry, time!(15:30));
        let symbol = &sold.setup.instrument.symbol;
        let terms = (sold.strike, sold.units);
        if sold.kind == InstrumentKind::Put && level < sold.strike {
            self.trade(
                &self.share(),
                Side::Buy,
                terms,
                at,
                (Step::TookShares, symbol),
            )?;
            self.shares = Some(Shares {
                units: sold.units,
                cost: sold.strike,
            });
        } else if sold.kind == InstrumentKind::Call && level > sold.strike {
            self.trade(
                &self.share(),
                Side::Sell,
                terms,
                at,
                (Step::GaveShares, symbol),
            )?;
            // A lot that has shrunk since leaves some behind.
            self.shares = self.shares.take().and_then(|held| {
                let units = held.units.saturating_sub(sold.units);
                (units > 0).then_some(Shares { units, ..held })
            });
        } else {
            self.note(at, (Step::Expired, symbol), Decimal::ZERO, sold.units);
        }
        Ok(())
    }

    /// Looks for the next option and sells it at `at`.
    fn sell<C: Chain>(
        &mut self,
        chain: &mut C,
        at: IstDateTime,
        price: Decimal,
        last_day: Date,
    ) -> Result<Result<Sold, Skipped>, C::Error> {
        let day = at.date();
        let Some(expiry) = chain.expiry(day, self.wheel.days_left)? else {
            return Ok(Err(Skipped::NoExpiry));
        };
        let (kind, near) = match &self.shares {
            None => (
                InstrumentKind::Put,
                away_from(price, self.wheel.put_away, -1)?,
            ),
            Some(shares) => (
                InstrumentKind::Call,
                away_from(price, self.wheel.call_away, 1)?.max(shares.cost),
            ),
        };
        let mut strike = chain.strike(day, expiry, near, 0)?;
        if let (Some(found), Some(shares)) = (strike, &self.shares)
            && found < shares.cost
        {
            // The nearest one lies below what the shares cost.
            strike = chain.strike(day, expiry, near, 1)?;
        }
        let Some(strike) = strike else {
            return Ok(Err(Skipped::NoContract));
        };
        let Some(contract) = chain.contract((day, expiry.min(last_day)), expiry, strike, kind)?
        else {
            return Ok(Err(Skipped::NoContract));
        };
        if expiry <= last_day && contract.settled.is_none() {
            return Ok(Err(Skipped::NoSettlement));
        }
        if contract.candles.is_empty() {
            return Ok(Err(Skipped::NoPrice));
        }
        let setup = self.costs.setup(contract.instrument, Product::Nrml);
        check(&setup, &contract.candles)?;
        let Some(terms) = setup.instrument.lot_terms(day) else {
            return Ok(Err(Skipped::NoContract));
        };
        let units = terms.lot_size;
        match &self.shares {
            None if value(strike, units)? > self.cash => return Ok(Err(Skipped::NoMoney)),
            // A lot that has grown since would sell shares that are not there.
            Some(shares) if units > shares.units => return Ok(Err(Skipped::NoMoney)),
            _ => {}
        }
        let opens = contract
            .candles
            .iter()
            .find(|candle| candle.open_at == at)
            .filter(|candle| trades(candle, units))
            .map(|candle| candle.bar.open);
        let Some(open) = opens else {
            return Ok(Err(Skipped::NoPrice));
        };
        let least = money::mul(strike, self.wheel.least_premium).ok_or(PlayError::Overflow)?;
        if open < least {
            return Ok(Err(Skipped::SmallPremium));
        }
        let step = if kind == InstrumentKind::Put {
            Step::SoldPut
        } else {
            Step::SoldCall
        };
        let symbol = setup.instrument.symbol.clone();
        let got = self.trade(&setup, Side::Sell, (open, units), at, (step, &symbol))?;
        Ok(Ok(Sold {
            setup,
            candles: contract.candles,
            kind,
            strike,
            expiry,
            settled: contract.settled,
            units,
            price: got,
            mark: got,
        }))
    }

    /// Buys the option back at `at` when its last known price is past the
    /// stop. Whether it did.
    fn stop(&mut self, sold: &mut Sold, at: IstDateTime) -> Result<bool, PlayError> {
        if let Some(mark) = known_price(&sold.candles, at) {
            sold.mark = mark;
        }
        let Some(stop) = self.wheel.stop else {
            return Ok(false);
        };
        let limit = money::mul(sold.price, stop).ok_or(PlayError::Overflow)?;
        let open = sold
            .candles
            .iter()
            .find(|candle| candle.open_at == at)
            .filter(|candle| trades(candle, sold.units))
            .map(|candle| candle.bar.open);
        let (true, Some(open)) = (sold.mark >= limit, open) else {
            return Ok(false);
        };
        let step = if sold.kind == InstrumentKind::Put {
            Step::BoughtPut
        } else {
            Step::BoughtCall
        };
        let symbol = sold.setup.instrument.symbol.clone();
        let terms = (open, sold.units);
        self.trade(&sold.setup, Side::Buy, terms, at, (step, &symbol))?;
        Ok(true)
    }
}

/// Turns the wheel over every day of `chain`.
///
/// # Errors
///
/// [`PlayError`] for settings or prices a test cannot be honest about, and
/// whatever `chain` could not read.
pub fn turn<C: Chain>(wheel: &Wheel, costs: &Costs, chain: &mut C) -> Result<Turned, C::Error> {
    let negative = [wheel.put_away, wheel.call_away, wheel.least_premium]
        .into_iter()
        .any(|part| part < Decimal::ZERO || part >= Decimal::ONE);
    if negative || wheel.days_left < 1 || wheel.capital <= Decimal::ZERO {
        return Err(PlayError::Setting(
            "the wheel needs money, a day to the expiry and distances from 0 to 1",
        )
        .into());
    }
    if wheel.stop.is_some_and(|stop| stop <= Decimal::ONE) {
        return Err(PlayError::Setting("the wheel's stop must be above 1").into());
    }
    let prices = chain.prices().to_vec();
    let mut turning = Turning {
        wheel,
        costs,
        cash: wheel.capital,
        shares: None,
        result: Turned::default(),
    };
    check(&turning.share(), &prices)?;
    let Some(last) = prices.last() else {
        return Err(PlayError::NoCandles.into());
    };
    let last_day = last.open_at.date();
    let mut sold: Option<Sold> = None;
    let mut before: Option<Date> = None;
    let mut first: Option<(&Candle, u64)> = None;
    for candle in &prices {
        let day = candle.open_at.date();
        if let Some(ended) = sold.take_if(|sold| day > sold.expiry) {
            turning.expire(&ended)?;
        }
        if let Some(held) = &mut sold
            && turning.stop(held, candle.open_at)?
        {
            sold = None;
            // Nothing new is sold on the day of a stop.
            before = Some(day);
            continue;
        }
        if candle.open_at.time() < wheel.enter || before.replace(day) == Some(day) || sold.is_some()
        {
            continue;
        }
        let outcome = match known_price(&prices, candle.open_at) {
            Some(price) => turning.sell(chain, candle.open_at, price, last_day)?,
            None => Err(Skipped::NoEntry),
        };
        match outcome {
            Ok(new) => {
                first.get_or_insert((candle, new.units));
                sold = Some(new);
            }
            Err(why) => *turning.result.skipped.entry(why).or_default() += 1,
        }
    }
    if let Some(ended) = sold.take_if(|sold| last_day >= sold.expiry) {
        turning.expire(&ended)?;
    }

    let mut worth = turning.cash;
    if let Some(held) = &sold {
        let mark = known_price(&held.candles, last.end_at).unwrap_or(held.mark);
        worth = plus(worth, -value(mark, held.units)?)?;
    }
    if let Some(shares) = &turning.shares {
        worth = plus(worth, value(last.bar.close, shares.units)?)?;
        turning.result.shares = shares.units;
    }
    let share = turning.share();
    let mut result = turning.result;
    result.net = plus(worth, -wheel.capital)?;
    if let Some((bought, units)) = first {
        result.holding = held_instead(&share, bought, last, units)?;
    }
    Ok(result)
}

/// What buying `units` at one candle's opening and selling them at another's
/// close made.
fn held_instead(
    share: &Setup,
    bought: &Candle,
    sold: &Candle,
    units: u64,
) -> Result<Decimal, PlayError> {
    let charge = check(share, &[*bought])?;
    let market = Market::new(share, charge)?;
    let (from, to) = (bought.bar.open, sold.bar.close);
    let costs = plus(
        market.charges(from, units, Side::Buy, bought.open_at.date())?,
        market.charges(to, units, Side::Sell, sold.open_at.date())?,
    )?;
    plus(value(plus(to, -from)?, units)?, -costs)
}
