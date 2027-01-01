//! Shares bought with the broker's money (MTF): the loan's interest and the
//! pledge.
//!
//! The brokers charge a day's interest from the day after a buy until the
//! day after the sale, when its money arrives. That is a day for each night
//! the shares are held, weekends and holidays included. The shares are
//! pledged to the broker the evening they are bought.

use flinttrade_core::Decimal;
use flinttrade_core::accounts::loan::{LoanRate, lent, pledge_fee};
use flinttrade_core::brokers::Broker;
use flinttrade_core::codes::Product;
use time::Date;

use super::{Brokerage, Margin, PlayError, Setup};
use crate::money;

/// What was bought on one day.
#[derive(Debug, Clone, Copy)]
struct Bought {
    on: Date,
    units: u64,
    /// The last day a part of it came off pledge; one fee covers a day.
    released: Option<Date>,
}

#[derive(Debug)]
pub(super) struct Loan {
    broker: Broker,
    rate: LoanRate,
    /// The part of the price the person pays.
    own: Decimal,
    /// Oldest first, as they are sold.
    bought: Vec<Bought>,
    /// The last day seen.
    day: Option<Date>,
}

impl Loan {
    /// The loan of a run on borrowed money; `None` for any other.
    pub fn of(setup: &Setup) -> Result<Option<Self>, PlayError> {
        if setup.product != Product::Mtf {
            return Ok(None);
        }
        let Margin::Fraction(own) = setup.margin else {
            return Err(PlayError::Setting(
                "MTF needs the part of the price the person pays",
            ));
        };
        if own > Decimal::ONE {
            return Err(PlayError::Setting(
                "the part the person pays cannot be above the price",
            ));
        }
        let Brokerage::Published { broker, .. } = &setup.brokerage else {
            return Err(PlayError::NoLoanRate);
        };
        let broker = Broker::from_code(broker).ok_or(PlayError::NoLoanRate)?;
        Ok(Some(Self {
            broker,
            rate: LoanRate::of(broker).ok_or(PlayError::NoLoanRate)?,
            own,
            bought: Vec::new(),
            day: None,
        }))
    }

    /// What the nights since the last day cost, for shares bought at `cost`
    /// in all. `rules` is the day whose taxes apply.
    pub fn until(&mut self, day: Date, cost: Decimal, rules: Date) -> Result<Decimal, PlayError> {
        let Some(last) = self.day.replace(day).filter(|last| *last != day) else {
            return Ok(Decimal::ZERO);
        };
        let paid = cost.checked_mul(self.own).ok_or(PlayError::Overflow)?;
        let night = lent(cost, paid)
            .ok_or(PlayError::Overflow)
            .and_then(|loan| self.rate.a_day(loan).ok_or(PlayError::NoLoanRate))?;
        let nights = Decimal::from((day - last).whole_days());
        let interest = money::mul(night, nights).ok_or(PlayError::Overflow)?;
        let pledged = self.bought.iter().any(|bought| bought.on == last);
        let pledge = self.fees(usize::from(pledged), rules)?;
        money::add(interest, pledge).ok_or(PlayError::Overflow)
    }

    /// What taking `units` sold on `day` off pledge costs: a fee for each
    /// earlier day they were bought on, once a day.
    pub fn release(&self, units: u64, day: Date, rules: Date) -> Result<Decimal, PlayError> {
        let mut left = units;
        let mut days = 0;
        for bought in &self.bought {
            if left == 0 {
                break;
            }
            left -= left.min(bought.units);
            days += usize::from(bought.on != day && bought.released != Some(day));
        }
        self.fees(days, rules)
    }

    fn fees(&self, count: usize, rules: Date) -> Result<Decimal, PlayError> {
        if count == 0 {
            return Ok(Decimal::ZERO);
        }
        let fee = pledge_fee(self.broker, rules).map_err(PlayError::NoCharges)?;
        money::mul(fee.unwrap_or_default(), Decimal::from(count)).ok_or(PlayError::Overflow)
    }

    /// Whether the broker names what a pledge costs.
    pub fn is_pledge_known(&self, day: Date) -> bool {
        pledge_fee(self.broker, day).is_ok_and(|fee| fee.is_some())
    }

    pub fn buy(&mut self, units: u64, day: Date) {
        match self.bought.last_mut() {
            Some(last) if last.on == day => last.units += units,
            _ => self.bought.push(Bought {
                on: day,
                units,
                released: None,
            }),
        }
    }

    pub fn sell(&mut self, units: u64, day: Date) {
        let mut left = units;
        for bought in &mut self.bought {
            if left == 0 {
                break;
            }
            let sold = left.min(bought.units);
            bought.units -= sold;
            bought.released = Some(day);
            left -= sold;
        }
        self.bought.retain(|bought| bought.units > 0);
    }
}
