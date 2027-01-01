//! The money: cash, the position, its charges and the finished trades.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;

use super::{Fill, PlayError, Position, Trade};
use crate::money;

fn add(a: Decimal, b: Decimal) -> Result<Decimal, PlayError> {
    money::add(a, b).ok_or(PlayError::Overflow)
}

fn sub(a: Decimal, b: Decimal) -> Result<Decimal, PlayError> {
    money::sub(a, b).ok_or(PlayError::Overflow)
}

fn mul(a: Decimal, b: Decimal) -> Result<Decimal, PlayError> {
    money::mul(a, b).ok_or(PlayError::Overflow)
}

/// The trade that is open.
#[derive(Debug, Clone)]
struct Running {
    opened_at: IstDateTime,
    side: Side,
    /// Units held now.
    held: u64,
    /// Price times units of what is held now, at the average entry.
    cost: Decimal,
    entered: u64,
    entered_cost: Decimal,
    exited: u64,
    exited_cost: Decimal,
    /// Money in less money out, before charges.
    flow: Decimal,
    charges: Decimal,
}

#[derive(Debug)]
pub(super) struct Book {
    cash: Decimal,
    running: Option<Running>,
    pub charges: Decimal,
    pub slippage: Decimal,
    pub fills: Vec<Fill>,
    pub trades: Vec<Trade>,
}

impl Book {
    pub fn new(capital: Decimal) -> Self {
        Self {
            cash: capital,
            running: None,
            charges: Decimal::ZERO,
            slippage: Decimal::ZERO,
            fills: Vec::new(),
            trades: Vec::new(),
        }
    }

    pub fn position(&self) -> Option<Position> {
        self.running.as_ref().map(|running| Position {
            side: running.side,
            units: running.held,
            average: average(running.cost, running.held),
        })
    }

    /// What the units held now were bought for.
    pub fn cost(&self, per_unit: Decimal) -> Result<Decimal, PlayError> {
        let cost = self.running.as_ref().map_or(Decimal::ZERO, |of| of.cost);
        cost.checked_mul(per_unit).ok_or(PlayError::Overflow)
    }

    /// Takes a cost of holding the position, which belongs to its trade.
    pub fn carry(&mut self, cost: Decimal) -> Result<(), PlayError> {
        if let Some(running) = &mut self.running {
            running.charges = add(running.charges, cost)?;
            self.charges = add(self.charges, cost)?;
            self.cash = sub(self.cash, cost)?;
        }
        Ok(())
    }

    /// The open trade as if what is held had been sold at `price` at `at`,
    /// without the cost of selling it.
    pub fn unfinished(
        &self,
        price: Decimal,
        at: IstDateTime,
        per_unit: Decimal,
    ) -> Result<Option<Trade>, PlayError> {
        let Some(running) = &self.running else {
            return Ok(None);
        };
        let left = mul(price, Decimal::from(running.held))?;
        let value = mul(left, per_unit)?;
        let gross = match running.side {
            Side::Buy => add(running.flow, value)?,
            Side::Sell => sub(running.flow, value)?,
        };
        Ok(Some(Trade {
            side: running.side,
            units: running.entered,
            opened_at: running.opened_at,
            closed_at: at,
            entry: average(running.entered_cost, running.entered),
            exit: average(add(running.exited_cost, left)?, running.entered),
            gross,
            charges: running.charges,
            net: sub(gross, running.charges)?,
        }))
    }

    /// Units held: above zero when long, below when short.
    pub fn signed(&self) -> i128 {
        self.running.as_ref().map_or(0, |running| {
            i128::from(running.side.sign()) * i128::from(running.held)
        })
    }

    /// Cash and the position at `price`, a unit being worth `per_unit` times
    /// the price.
    pub fn equity(&self, price: Decimal, per_unit: Decimal) -> Result<Decimal, PlayError> {
        let Some(running) = &self.running else {
            return Ok(self.cash);
        };
        let value = mul(mul(price, Decimal::from(running.held))?, per_unit)?;
        match running.side {
            Side::Buy => add(self.cash, value),
            Side::Sell => sub(self.cash, value),
        }
    }

    /// Records a fill. `without_slippage` is the price it would have had.
    pub fn take(
        &mut self,
        fill: Fill,
        without_slippage: Decimal,
        per_unit: Decimal,
    ) -> Result<(), PlayError> {
        self.charges = add(self.charges, fill.charges)?;
        let slipped = sub(fill.price, without_slippage)?.abs();
        self.slippage = add(
            self.slippage,
            mul(mul(slipped, Decimal::from(fill.units))?, per_unit)?,
        )?;
        self.cash = sub(self.cash, fill.charges)?;

        let closing = match &self.running {
            Some(running) if running.side != fill.side => running.held.min(fill.units),
            _ => 0,
        };
        let opening = fill.units - closing;
        // A fill that closes one trade and opens another shares its charges
        // by quantity; the opening part takes what rounding leaves.
        let closing_charges = if opening == 0 {
            fill.charges
        } else {
            fill.charges
                .checked_mul(Decimal::from(closing))
                .and_then(|share| share.checked_div(Decimal::from(fill.units)))
                .ok_or(PlayError::Overflow)?
                .round_dp(2)
        };
        if closing > 0 {
            self.close(&fill, closing, closing_charges, per_unit)?;
        }
        if opening > 0 {
            let charges = sub(fill.charges, closing_charges)?;
            self.open(&fill, opening, charges, per_unit)?;
        }
        self.fills.push(fill);
        Ok(())
    }

    /// Money that moves when `units` trade: in for a sale, out for a buy.
    fn flow(&mut self, fill: &Fill, units: u64, per_unit: Decimal) -> Result<Decimal, PlayError> {
        let value = mul(mul(fill.price, Decimal::from(units))?, per_unit)?;
        let flow = match fill.side {
            Side::Buy => sub(Decimal::ZERO, value)?,
            Side::Sell => value,
        };
        self.cash = add(self.cash, flow)?;
        Ok(flow)
    }

    fn open(
        &mut self,
        fill: &Fill,
        units: u64,
        charges: Decimal,
        per_unit: Decimal,
    ) -> Result<(), PlayError> {
        let flow = self.flow(fill, units, per_unit)?;
        let cost = mul(fill.price, Decimal::from(units))?;
        let running = self.running.get_or_insert(Running {
            opened_at: fill.at,
            side: fill.side,
            held: 0,
            cost: Decimal::ZERO,
            entered: 0,
            entered_cost: Decimal::ZERO,
            exited: 0,
            exited_cost: Decimal::ZERO,
            flow: Decimal::ZERO,
            charges: Decimal::ZERO,
        });
        running.held = running.held.checked_add(units).ok_or(PlayError::Overflow)?;
        running.entered = running
            .entered
            .checked_add(units)
            .ok_or(PlayError::Overflow)?;
        // The average may be a rounded division, so its sum may be too.
        running.cost = running.cost.checked_add(cost).ok_or(PlayError::Overflow)?;
        running.entered_cost = add(running.entered_cost, cost)?;
        running.flow = add(running.flow, flow)?;
        running.charges = add(running.charges, charges)?;
        Ok(())
    }

    fn close(
        &mut self,
        fill: &Fill,
        units: u64,
        charges: Decimal,
        per_unit: Decimal,
    ) -> Result<(), PlayError> {
        let flow = self.flow(fill, units, per_unit)?;
        let Some(running) = &mut self.running else {
            return Ok(());
        };
        let left = running.held - units;
        running.cost = average(running.cost, running.held)
            .checked_mul(Decimal::from(left))
            .ok_or(PlayError::Overflow)?;
        running.held = left;
        running.exited += units;
        running.exited_cost = add(running.exited_cost, mul(fill.price, Decimal::from(units))?)?;
        running.flow = add(running.flow, flow)?;
        running.charges = add(running.charges, charges)?;
        if left == 0 {
            self.trades.push(Trade {
                side: running.side,
                units: running.entered,
                opened_at: running.opened_at,
                closed_at: fill.at,
                entry: average(running.entered_cost, running.entered),
                exit: average(running.exited_cost, running.exited),
                gross: running.flow,
                charges: running.charges,
                net: sub(running.flow, running.charges)?,
            });
            self.running = None;
        }
        Ok(())
    }
}

/// An average price, for showing: a division, so it may be rounded.
fn average(cost: Decimal, units: u64) -> Decimal {
    cost.checked_div(Decimal::from(units))
        .unwrap_or_default()
        .normalize()
}
