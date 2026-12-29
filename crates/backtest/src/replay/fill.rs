//! At what price an order fills on a candle, if it fills.
//!
//! A candle gives four prices and not the path between them, so every rule
//! here takes the answer that does not flatter the strategy.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Side};
use flinttrade_core::data::bar::Bar;
use flinttrade_core::orders::tick::{TickRounding, round_to_tick};

use super::{PlayError, Slippage};
use crate::money;

/// Moves a price against the trader, by the slippage, onto a tick.
#[derive(Debug, Clone, Copy)]
pub(super) struct Slip {
    pub slippage: Slippage,
    pub multiple: u32,
    pub tick: Decimal,
    /// Whether the contract's price must stay above zero.
    pub positive: bool,
}

impl Slip {
    pub fn apply(&self, price: Decimal, side: Side) -> Result<Decimal, PlayError> {
        let part = money::mul(price.abs(), self.slippage.fraction).ok_or(PlayError::Overflow)?;
        let ticks =
            money::mul(self.tick, Decimal::from(self.slippage.ticks)).ok_or(PlayError::Overflow)?;
        let by =
            money::mul(part.max(ticks), Decimal::from(self.multiple)).ok_or(PlayError::Overflow)?;
        let (moved, rounding) = match side {
            Side::Buy => (money::add(price, by), TickRounding::Up),
            Side::Sell => (money::sub(price, by), TickRounding::Down),
        };
        let moved = moved.ok_or(PlayError::Overflow)?;
        let price = round_to_tick(moved, self.tick, rounding).map_err(|_| PlayError::Overflow)?;
        Ok(if self.positive {
            price.max(self.tick)
        } else {
            price
        })
    }
}

/// The prices an order waits for.
#[derive(Debug, Clone, Copy)]
pub(super) struct Terms {
    pub side: Side,
    pub order_type: OrderType,
    pub price: Option<Decimal>,
    pub trigger: Option<Decimal>,
    /// A stop-limit order whose trigger was reached on an earlier candle.
    pub triggered: bool,
}

/// What a candle does to an order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Touch {
    /// Nothing.
    Waits,
    /// Its trigger was reached but its limit was already passed: from the
    /// next candle it is a limit order.
    Triggered,
    /// It trades: at `price`, where a trade without slippage was `from`.
    Fills { price: Decimal, from: Decimal },
}

impl Terms {
    /// Whether `price` is at or past `level` in the direction that suits a
    /// limit: at or below it for a buy.
    fn within(&self, price: Decimal, level: Decimal) -> bool {
        match self.side {
            Side::Buy => price <= level,
            Side::Sell => price >= level,
        }
    }

    /// Whether `price` has reached a stop's trigger: at or above it for a
    /// buy.
    fn reached(&self, price: Decimal, trigger: Decimal) -> bool {
        match self.side {
            Side::Buy => price >= trigger,
            Side::Sell => price <= trigger,
        }
    }

    /// A trade set off at `from`, held to `limit` when there is one.
    fn set_off(
        &self,
        from: Decimal,
        limit: Option<Decimal>,
        slip: &Slip,
    ) -> Result<Touch, PlayError> {
        let price = slip.apply(from, self.side)?;
        Ok(match limit {
            Some(limit) if !self.within(price, limit) => Touch::Triggered,
            _ => Touch::Fills { price, from },
        })
    }

    fn is_limit(&self) -> bool {
        self.order_type == OrderType::Limit
            || (self.order_type == OrderType::StopLimit && self.triggered)
    }

    /// Its stop was reached and could not fill: it stays set off.
    pub fn set_off_for_good(&mut self) {
        match self.order_type {
            OrderType::StopMarket => self.order_type = OrderType::Market,
            OrderType::StopLimit => self.triggered = true,
            OrderType::Market | OrderType::Limit => {}
        }
    }

    /// At the candle's first trade.
    pub fn at_open(&self, open: Decimal, slip: &Slip) -> Result<Touch, PlayError> {
        if self.is_limit() {
            let Some(limit) = self.price.filter(|&limit| self.within(open, limit)) else {
                return Ok(Touch::Waits);
            };
            let price = slip.apply(open, self.side)?;
            let price = if self.within(price, limit) {
                price
            } else {
                limit
            };
            return Ok(Touch::Fills { price, from: open });
        }
        if self.order_type == OrderType::Market {
            return self.set_off(open, None, slip);
        }
        match self.trigger {
            Some(trigger) if self.reached(open, trigger) => self.set_off(open, self.price, slip),
            _ => Ok(Touch::Waits),
        }
    }

    /// After the first trade. A limit needs a trade past it: a price that
    /// only touches it may not have reached this order in the queue.
    pub fn inside(&self, bar: &Bar, slip: &Slip) -> Result<Touch, PlayError> {
        let (best, worst) = match self.side {
            Side::Buy => (bar.low, bar.high),
            Side::Sell => (bar.high, bar.low),
        };
        if self.is_limit() {
            return Ok(match self.price {
                Some(limit) if best != limit && self.within(best, limit) => Touch::Fills {
                    price: limit,
                    from: limit,
                },
                _ => Touch::Waits,
            });
        }
        match self.trigger {
            Some(trigger) if self.reached(worst, trigger) => {
                self.set_off(trigger, self.price, slip)
            }
            _ => Ok(Touch::Waits),
        }
    }
}
