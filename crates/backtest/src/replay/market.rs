//! The market's side of a replay: money, the day's rules and what trading
//! costs.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Product, Side};
use flinttrade_core::instrument::{InstrumentKind, LotTerms, SettlementKind};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::brokerage::{
    BrokerSegment, Channel, Extra, Fee, Liquidity, broker_rate, delta_fee, extra_charge,
};
use flinttrade_core::orders::charges::{
    ChargeExchange, Component, RateSide, Segment, calculate_leg, lookup_rate, option_exercise_stt,
};
use time::Date;

use super::book::Book;
use super::fill::Slip;
use super::loan::Loan;
use super::{Brokerage, Candle, Cause, Fill, Margin, PlayError, Setup};
use crate::money;

/// A fill, and what slippage cost in it.
pub(super) struct Done {
    pub fill: Fill,
    pub slippage: Decimal,
}

pub(super) struct Market<'a> {
    pub setup: &'a Setup,
    pub slip: Slip,
    pub book: Book,
    pub assumed_worst: usize,
    pub estimated_charges: usize,
    pub untraded_closes: usize,
    pub brokerage_left_out: usize,
    pub later_brokerage: usize,
    pub hidden_candles: usize,
    /// Who charges what; `None` on a perpetual, where only the exchange does.
    charge: Option<(ChargeExchange, Segment)>,
    fee: Option<Fee>,
    fee_from: Option<Date>,
    demat_paid: Option<Date>,
    loan: Option<Loan>,
    /// Up to when funding has been paid.
    funded: Option<IstDateTime>,
}

/// The broker's price for an order, and the day it was read when it is a
/// published one.
fn price_of(setup: &Setup, segment: Segment) -> Result<(Option<Fee>, Option<Date>), PlayError> {
    let (broker, plan) = match &setup.brokerage {
        Brokerage::LeftOut => return Ok((None, None)),
        Brokerage::Own(fee) => return Ok((Some(*fee), None)),
        Brokerage::Published { broker, plan } => (broker, plan.as_deref()),
    };
    let Some(segment) = BrokerSegment::of(segment, setup.product.code()) else {
        return Ok((None, None));
    };
    let rate = broker_rate(broker, plan, segment, Channel::Api).map_err(PlayError::NoCharges)?;
    Ok((rate.map(|rate| rate.fee), rate.map(|rate| rate.read_on)))
}

impl<'a> Market<'a> {
    pub fn new(
        setup: &'a Setup,
        charge: Option<(ChargeExchange, Segment)>,
    ) -> Result<Self, PlayError> {
        let (fee, fee_from) = match charge {
            Some((_, segment)) => price_of(setup, segment)?,
            None => (None, None),
        };
        Ok(Self {
            setup,
            slip: Slip {
                slippage: setup.slippage,
                multiple: setup.cost_multiple,
                tick: setup.instrument.tick_size,
                positive: !setup.instrument.price_sign().allows(Decimal::ZERO),
            },
            book: Book::new(setup.capital),
            assumed_worst: 0,
            estimated_charges: 0,
            untraded_closes: 0,
            brokerage_left_out: 0,
            later_brokerage: 0,
            hidden_candles: 0,
            charge,
            fee,
            fee_from,
            demat_paid: None,
            loan: Loan::of(setup)?,
            funded: None,
        })
    }

    pub fn lots(&self, day: Date) -> Option<&LotTerms> {
        self.setup.instrument.lot_terms(self.rules(day))
    }

    /// The day whose rules apply to a trade on `day`.
    fn rules(&self, day: Date) -> Date {
        self.setup.rules_on.unwrap_or(day)
    }

    /// What one unit is worth for each rupee of price. Before the first lot
    /// size nothing can be held, so the answer is not used.
    pub fn per_unit(&self, day: Date) -> Result<Decimal, PlayError> {
        self.lots(day).map_or(Ok(Decimal::ONE), |terms| {
            terms
                .price_units_per_lot
                .checked_div(Decimal::from(terms.lot_size))
                .ok_or(PlayError::Overflow)
        })
    }

    /// A candle begins: a loan has cost its nights since the last, and a
    /// perpetual paid the funding in between.
    pub fn begin(&mut self, candle: &Candle) -> Result<(), PlayError> {
        let day = candle.open_at.date();
        self.fund(candle.open_at, candle.bar.open)?;
        let cost = self.book.cost(self.per_unit(day)?)?;
        let rules = self.rules(day);
        let Some(loan) = &mut self.loan else {
            return Ok(());
        };
        let cost = loan.until(day, cost, rules)?;
        let cost = self.times(cost)?;
        self.book.carry(cost)
    }

    /// Pays the funding due since the last time, up to `to`.
    pub fn fund(&mut self, to: IstDateTime, price: Decimal) -> Result<(), PlayError> {
        let setup = self.setup;
        let (Some(perpetual), Some(from)) = (&setup.perpetual, self.funded.replace(to)) else {
            return Ok(());
        };
        let Some(position) = self.book.position() else {
            return Ok(());
        };
        let notional = money::mul(price, Decimal::from(position.units))
            .and_then(|value| money::mul(value, self.per_unit(to.date()).ok()?))
            .ok_or(PlayError::Overflow)?;
        self.book
            .carry(perpetual.paid((from, to), position.side, notional)?)
    }

    /// Ends a perpetual's position whose margin these prices have used up.
    /// The exchange keeps the margin, and charges nothing more.
    pub fn take_over(
        &mut self,
        at: IstDateTime,
        range: (Decimal, Decimal),
    ) -> Result<Option<Done>, PlayError> {
        let (Some(perpetual), Margin::Fraction(own), Some(position)) = (
            &self.setup.perpetual,
            self.setup.margin,
            self.book.position(),
        ) else {
            return Ok(None);
        };
        let Some(price) = perpetual.taken_over(position, own, range) else {
            return Ok(None);
        };
        let fill = Fill {
            order: String::new(),
            cause: Cause::Liquidation,
            at,
            side: position.side.opposite(),
            units: position.units,
            price,
            charges: Decimal::ZERO,
        };
        self.fill(fill, price, at.date()).map(Some)
    }

    /// Whether the money covers the position this fill would leave. Making a
    /// position smaller is always allowed.
    pub fn can_pay(
        &self,
        side: Side,
        units: u64,
        price: Decimal,
        charges: Decimal,
        day: Date,
    ) -> Result<bool, PlayError> {
        let held = self.book.signed();
        let after = held + i128::from(side.sign()) * i128::from(units);
        if after == 0 || (after.signum() == held.signum() && after.abs() < held.abs()) {
            return Ok(true);
        }
        let after = u64::try_from(after.unsigned_abs()).map_err(|_| PlayError::Overflow)?;
        let per_unit = self.per_unit(day)?;
        let value = || {
            money::mul(price.abs(), Decimal::from(after))
                .and_then(|value| money::mul(value, per_unit))
                .ok_or(PlayError::Overflow)
        };
        let needed = match self.setup.margin {
            Margin::Full => value()?,
            Margin::Fraction(fraction) => {
                money::mul(value()?, fraction).ok_or(PlayError::Overflow)?
            }
            Margin::PerLot(rupees) => {
                let lot = self.lots(day).map_or(1, |terms| terms.lot_size);
                money::mul(rupees, Decimal::from(after.div_ceil(lot))).ok_or(PlayError::Overflow)?
            }
        };
        let needed = money::add(needed, charges).ok_or(PlayError::Overflow)?;
        Ok(needed <= self.book.equity(price, per_unit)?)
    }

    /// Whether shares are taken into the demat account, so that none can be
    /// sold that are not there.
    pub fn delivers(&self) -> bool {
        matches!(self.setup.product, Product::Cnc | Product::Mtf)
    }

    /// Charges and brokerage for a fill, at the day's rates.
    pub fn charges(
        &self,
        price: Decimal,
        units: u64,
        side: Side,
        day: Date,
    ) -> Result<Decimal, PlayError> {
        let value = money::mul(price.abs(), Decimal::from(units))
            .and_then(|value| money::mul(value, self.per_unit(day).ok()?))
            .ok_or(PlayError::Overflow)?;
        let Some((exchange, segment)) = self.charge else {
            // A resting order pays less, but whether it rested is not known.
            let fee = delta_fee(None, Liquidity::Taker, value).map_err(PlayError::NoCharges)?;
            return self.times(fee);
        };
        let lots = units / self.lots(day).map_or(1, |terms| terms.lot_size);
        let brokerage = match self.fee {
            Some(fee) => fee.amount(value, lots).map_err(PlayError::NoCharges)?,
            None => Decimal::ZERO,
        };
        let leg = calculate_leg(
            exchange,
            segment,
            value,
            side,
            self.rules(day),
            brokerage,
            lots,
        )
        .map_err(PlayError::NoCharges)?;
        let sold_shares = self.delivers() && side == Side::Sell;
        let extra = if sold_shares && self.demat_paid != Some(day) {
            self.extra(Extra::DematSale, day)?
        } else {
            Decimal::ZERO
        };
        let release = match &self.loan {
            Some(loan) if sold_shares => loan.release(units, day, self.rules(day))?,
            _ => Decimal::ZERO,
        };
        let all = money::add(leg.total, extra).and_then(|all| money::add(all, release));
        self.times(all.ok_or(PlayError::Overflow)?)
    }

    /// A published broker's other charge; zero when it publishes none.
    fn extra(&self, kind: Extra, day: Date) -> Result<Decimal, PlayError> {
        let Brokerage::Published { broker, plan } = &self.setup.brokerage else {
            return Ok(Decimal::ZERO);
        };
        extra_charge(broker, plan.as_deref(), kind, self.rules(day))
            .map(Option::unwrap_or_default)
            .map_err(PlayError::NoCharges)
    }

    fn times(&self, cost: Decimal) -> Result<Decimal, PlayError> {
        money::mul(cost, Decimal::from(self.setup.cost_multiple)).ok_or(PlayError::Overflow)
    }

    /// Whether the table's rates for this day start later than the day.
    fn is_estimate(&self, side: Side, day: Date) -> Result<bool, PlayError> {
        let Some((exchange, segment)) = self.charge else {
            return Ok(false);
        };
        let day = self.rules(day);
        let side = match side {
            Side::Buy => RateSide::Buy,
            Side::Sell => RateSide::Sell,
        };
        for &component in Component::ALL {
            let rate = lookup_rate(exchange, segment, component, side, day)
                .map_err(PlayError::NoCharges)?;
            if rate.is_some_and(|rate| rate.effective_from > day) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn fill(&mut self, fill: Fill, from: Decimal, day: Date) -> Result<Done, PlayError> {
        if self.charge.is_some() && fill.cause != Cause::Expiry {
            self.estimated_charges += usize::from(self.is_estimate(fill.side, day)?);
            let unknown_pledge = self
                .loan
                .as_ref()
                .is_some_and(|of| !of.is_pledge_known(self.rules(day)));
            self.brokerage_left_out += usize::from(self.fee.is_none() || unknown_pledge);
            self.later_brokerage += usize::from(self.fee_from.is_some_and(|from| day < from));
            if self.delivers() && fill.side == Side::Sell {
                self.demat_paid = Some(day);
            }
            if let Some(loan) = &mut self.loan {
                match fill.side {
                    Side::Buy => loan.buy(fill.units, day),
                    Side::Sell => loan.sell(fill.units, day),
                }
            }
        }
        let per_unit = self.per_unit(day)?;
        let before = self.book.slippage;
        self.book.take(fill.clone(), from, per_unit)?;
        let slippage = money::sub(self.book.slippage, before).ok_or(PlayError::Overflow)?;
        Ok(Done { fill, slippage })
    }

    /// Closes whatever is held at the market, whatever the candle's volume:
    /// the broker does this, not the strategy.
    pub fn flatten(
        &mut self,
        at: IstDateTime,
        market: Decimal,
        cause: Cause,
    ) -> Result<Option<Done>, PlayError> {
        let Some(position) = self.book.position() else {
            return Ok(None);
        };
        let day = at.date();
        let side = position.side.opposite();
        let price = self.slip.apply(market, side)?;
        let mut charges = self.charges(price, position.units, side, day)?;
        if cause == Cause::DayEnd {
            // Nobody closed it at the square-off time, so the broker did.
            let extra = self.times(self.extra(Extra::AutoSquareOff, day)?)?;
            charges = money::add(charges, extra).ok_or(PlayError::Overflow)?;
        }
        let fill = Fill {
            order: String::new(),
            cause,
            at,
            side,
            units: position.units,
            price,
            charges,
        };
        self.fill(fill, market, day).map(Some)
    }

    /// Settles whatever is held when the contract expires.
    pub fn expire(&mut self, at: IstDateTime) -> Result<Option<Done>, PlayError> {
        let Some(position) = self.book.position() else {
            return Ok(None);
        };
        let instrument = &self.setup.instrument;
        if instrument.settlement != Some(SettlementKind::Cash) {
            return Err(PlayError::DeliverySettlement);
        }
        let day = at.date();
        let side = position.side.opposite();
        let final_price = self
            .setup
            .settlement_price
            .ok_or(PlayError::NoSettlementPrice)?;
        let strike = instrument.strike.unwrap_or_default();
        let gap = money::sub(final_price, strike).ok_or(PlayError::Overflow)?;
        let (price, charges) = match instrument.kind {
            InstrumentKind::Call | InstrumentKind::Put => {
                let worth = if instrument.kind == InstrumentKind::Call {
                    gap
                } else {
                    -gap
                }
                .max(Decimal::ZERO);
                // The buyer pays tax when the option is exercised. Settling
                // is not a trade, so nothing else is charged.
                let charges = if let Some((exchange, segment)) = self.charge
                    && position.side == Side::Buy
                    && worth > Decimal::ZERO
                {
                    // On a commodity the tax is on the strike price, and
                    // elsewhere on what the option is worth.
                    let taxed = if segment == Segment::CommodityOptions {
                        strike
                    } else {
                        worth
                    };
                    let value = money::mul(taxed, Decimal::from(position.units))
                        .and_then(|value| money::mul(value, self.per_unit(day).ok()?))
                        .ok_or(PlayError::Overflow)?;
                    let tax = option_exercise_stt(exchange, segment, value, self.rules(day))
                        .map_err(PlayError::NoCharges)?;
                    self.times(tax)?
                } else {
                    Decimal::ZERO
                };
                (worth, charges)
            }
            // A future is charged as an ordinary closing trade, which is the
            // most it could cost.
            _ => (
                final_price,
                self.charges(final_price, position.units, side, day)?,
            ),
        };
        let fill = Fill {
            order: String::new(),
            cause: Cause::Expiry,
            at,
            side,
            units: position.units,
            price,
            charges,
        };
        self.fill(fill, price, day).map(Some)
    }
}
