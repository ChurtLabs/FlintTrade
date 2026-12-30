//! What becomes of an option or a future after its expiry day.
//!
//! The exchange settles every contract at its underlying's closing price on
//! the last trading day. An option closes at what it is worth at that price
//! and a future at the price itself. The holder of an option that is worth
//! something pays the tax on an exercised option; no other charge is made.
//!
//! A stock's contracts then end in shares. Long futures, bought calls and
//! sold puts take shares, and short futures, sold calls and bought puts give
//! them; what one expiry of one stock takes and gives is netted off first.
//! The shares move at the settlement price, for delivery (CNC), with a
//! delivery trade's charges: with the option closed at its worth, that costs
//! or brings the strike. Shares the account cannot pay for, or does not
//! hold, are left out, and that part stays settled in cash. A real account
//! would owe the money, or an auction penalty.

use std::collections::{BTreeMap, BTreeSet};

use rust_decimal::{Decimal, RoundingStrategy};
use time::Date;

use super::{Charging, clean, estimate_margin, price_in_range};
use crate::codes::{Product, Side};
use crate::instrument::commodity::in_tables;
use crate::ist::IstDateTime;
use crate::orders::charges::{ChargeBreakdown, classify_fill, option_exercise_stt};
use crate::orders::expiry::contract_expiry_date;
use crate::orders::freeze::{ContractUnderlying, contract_underlying};
use crate::orders::symbol::{parse_future_symbol, parse_option_symbol};
use crate::practice::{EXPIRY_STRATEGY, FillCharges, PracticeBook, PracticeStatus, Refusal};

/// One expiry of one underlying, which settles at one price.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Expired {
    /// The contracts' exchange (`NFO`).
    pub exchange: String,
    /// The underlying (`NIFTY`).
    pub underlying: String,
    /// The expiry the contracts' symbols give. A month's code gives the last
    /// expiry weekday of the month, so the last trading day may be earlier.
    pub expiry: Date,
}

/// One contract closed at expiry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settled {
    /// Contract symbol.
    pub symbol: String,
    /// Exchange.
    pub exchange: String,
    /// Product.
    pub product: Product,
    /// The signed quantity that was open.
    pub quantity: i64,
    /// The contract's expiry date.
    pub expiry: Date,
    /// The underlying's settlement price.
    pub settlement_price: Decimal,
    /// The per-unit value it closed at.
    pub value: Decimal,
}

/// Shares a stock's expired contracts took or gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delivery {
    /// The share.
    pub symbol: String,
    /// Its exchange.
    pub exchange: String,
    /// Buy for shares taken, sell for shares given.
    pub side: Side,
    /// Shares.
    pub quantity: u64,
    /// The settlement price.
    pub price: Decimal,
}

/// What an expiry settlement did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settlement {
    /// Contracts closed, in exchange, symbol and product order.
    pub settled: Vec<Settled>,
    /// Shares taken and given.
    pub delivered: Vec<Delivery>,
    /// Shares due that the account could not pay for or did not hold.
    pub paid_in_cash: Vec<Delivery>,
    /// The orders cancelled because their contract has expired.
    pub cancelled: Vec<u64>,
    /// Underlyings with an expired contract but no settlement price, sorted.
    pub needs_price: Vec<String>,
}

/// What a contract is worth at its underlying's settlement price.
enum Kind {
    Call(Decimal),
    Put(Decimal),
    Future,
}

struct Contract {
    group: Expired,
    kind: Kind,
}

impl Contract {
    /// The option or future `symbol` names; `None` for anything else. A
    /// future is read on the exchanges whose final price is known to be the
    /// underlying's close.
    fn read(symbol: &str, exchange: &str) -> Option<Self> {
        // Closed before they end: `PracticeBook::leave_commodities`.
        if in_tables(exchange) {
            return None;
        }
        let (underlying, code, kind) = if let Some(option) = parse_option_symbol(symbol) {
            let strike = option.strike.parse().ok()?;
            let kind = if option.option_type == "CE" {
                Kind::Call(strike)
            } else {
                Kind::Put(strike)
            };
            (option.underlying, option.expiry, kind)
        } else if matches!(exchange, "NFO" | "BFO") {
            let future = parse_future_symbol(symbol)?;
            (future.underlying, future.expiry, Kind::Future)
        } else {
            return None;
        };
        let expiry = contract_expiry_date(&code, exchange).ok()??;
        let group = Expired {
            exchange: exchange.to_owned(),
            underlying,
            expiry,
        };
        Some(Self { group, kind })
    }

    /// The contract, when its expiry day is before `today`.
    fn expired(symbol: &str, exchange: &str, today: Date) -> Option<Self> {
        Self::read(symbol, exchange).filter(|contract| contract.group.expiry < today)
    }

    fn worth(&self, price: Decimal) -> Decimal {
        match self.kind {
            Kind::Call(strike) => price - strike,
            Kind::Put(strike) => strike - price,
            Kind::Future => price,
        }
        .max(Decimal::ZERO)
        .round_dp_with_strategy(2, RoundingStrategy::MidpointNearestEven)
    }

    /// The shares `net` units take (positive) or give (negative).
    fn shares(&self, net: i64, worth: Decimal) -> i64 {
        match self.kind {
            Kind::Future => net,
            _ if worth.is_zero() => 0,
            Kind::Call(_) => net,
            Kind::Put(_) => net.saturating_neg(),
        }
    }
}

/// The tax on an option exercised, for its holder; nothing otherwise.
fn exercise_charges(settled: &Settled, kind: &Kind) -> FillCharges {
    if matches!(kind, Kind::Future) || settled.quantity <= 0 || settled.value.is_zero() {
        return FillCharges::NotEstimated;
    }
    let value = settled.value * Decimal::from(settled.quantity);
    let tax = classify_fill(&settled.symbol, &settled.exchange, settled.product.code()).and_then(
        |(exchange, segment)| {
            option_exercise_stt(exchange, segment, value, settled.expiry).map(|stt| (exchange, stt))
        },
    );
    match tax {
        Ok((exchange, stt)) => FillCharges::Estimated(ChargeBreakdown {
            stt,
            exchange_charges: Decimal::ZERO,
            exchange,
            sebi_fee: Decimal::ZERO,
            stamp_duty: Decimal::ZERO,
            gst: Decimal::ZERO,
            brokerage: Decimal::ZERO,
            total: stt,
        }),
        Err(refused) => FillCharges::Unavailable(refused.code()),
    }
}

impl PracticeBook {
    /// The expiries with an open contract whose expiry day is before `today`,
    /// each of which needs its underlying's settlement price.
    #[must_use]
    pub fn expired(&self, today: Date) -> Vec<Expired> {
        let groups: BTreeSet<Expired> = self
            .positions
            .iter()
            .filter(|position| position.net_qty != 0)
            .filter_map(|position| Contract::expired(&position.symbol, &position.exchange, today))
            .map(|contract| contract.group)
            .collect();
        groups.into_iter().collect()
    }

    /// Whether an order still rests on a contract whose expiry day is before
    /// `today`.
    #[must_use]
    pub fn rests_on_expired(&self, today: Date) -> bool {
        self.orders.iter().any(|order| {
            order.status == PracticeStatus::Pending
                && Contract::expired(&order.symbol, &order.exchange, today).is_some()
        })
    }

    /// Settles every option and future whose expiry day is before `today`, as
    /// the exchange does: in cash for an index, in shares for a stock. A
    /// contract whose underlying has no price stays open and its underlying is
    /// listed under `needs_price`. Every order resting on an expired contract
    /// is cancelled.
    ///
    /// # Errors
    ///
    /// [`Refusal::SettlementPriceNotPositive`] for a price that is not
    /// positive; the book is unchanged.
    pub fn settle_expired(
        &mut self,
        prices: &BTreeMap<Expired, Decimal>,
        today: Date,
        now: IstDateTime,
    ) -> Result<Settlement, Refusal> {
        if let Some((group, _)) = prices
            .iter()
            .find(|(_, price)| **price <= Decimal::ZERO || !price_in_range(**price))
        {
            return Err(Refusal::SettlementPriceNotPositive(clean(
                &group.underlying,
            )));
        }
        let mut outcome = Settlement::default();
        for order in &mut self.orders {
            if order.status == PracticeStatus::Pending
                && Contract::expired(&order.symbol, &order.exchange, today).is_some()
            {
                order.status = PracticeStatus::Cancelled;
                order.updated_at = now;
                outcome.cancelled.push(order.id);
            }
        }
        let mut owed: BTreeMap<Expired, i64> = BTreeMap::new();
        for (contract, due) in self.due(prices, today, &mut outcome.needs_price) {
            if contract_underlying(&due.symbol) == Ok(ContractUnderlying::Stock) {
                let shares = contract.shares(due.quantity, due.value);
                let owed = owed.entry(contract.group).or_default();
                *owed = owed.saturating_add(shares);
            }
            self.close_position(
                &due.exchange,
                &due.symbol,
                due.product,
                due.quantity,
                due.value,
                EXPIRY_STRATEGY,
                None,
                Charging::Set(exercise_charges(&due, &contract.kind)),
                now,
            );
            outcome.settled.push(due);
        }
        for (group, shares) in owed {
            self.deliver(&group, shares, prices[&group], now, &mut outcome);
        }
        if !outcome.settled.is_empty() || !outcome.cancelled.is_empty() {
            self.refresh_used_margin();
            self.record_daily_pnl(now);
        }
        Ok(outcome)
    }

    /// The open contracts that have expired and have a price, with what each
    /// is worth, in exchange, symbol and product order.
    fn due(
        &self,
        prices: &BTreeMap<Expired, Decimal>,
        today: Date,
        needs_price: &mut Vec<String>,
    ) -> Vec<(Contract, Settled)> {
        let mut due = Vec::new();
        for position in self.positions.iter().filter(|p| p.net_qty != 0) {
            let Some(contract) = Contract::expired(&position.symbol, &position.exchange, today)
            else {
                continue;
            };
            let Some(price) = prices.get(&contract.group).copied() else {
                needs_price.push(contract.group.underlying);
                continue;
            };
            let settled = Settled {
                symbol: position.symbol.clone(),
                exchange: position.exchange.clone(),
                product: position.product,
                quantity: position.net_qty,
                expiry: contract.group.expiry,
                settlement_price: price,
                value: contract.worth(price),
            };
            due.push((contract, settled));
        }
        needs_price.sort();
        needs_price.dedup();
        due.sort_by(|(_, a), (_, b)| {
            (&a.exchange, &a.symbol, a.product.code()).cmp(&(
                &b.exchange,
                &b.symbol,
                b.product.code(),
            ))
        });
        due
    }

    /// Takes (positive) or gives (negative) `shares` of a stock at `price`, as
    /// far as the account can pay for them or holds them.
    fn deliver(
        &mut self,
        group: &Expired,
        shares: i64,
        price: Decimal,
        now: IstDateTime,
        outcome: &mut Settlement,
    ) {
        if shares == 0 {
            return;
        }
        let exchange = if group.exchange == "BFO" {
            "BSE"
        } else {
            "NSE"
        };
        let symbol = group.underlying.as_str();
        let due = shares.unsigned_abs();
        let (side, moved) = if shares > 0 {
            self.refresh_used_margin();
            let cost = estimate_margin(
                &self.config,
                due,
                price,
                symbol,
                exchange,
                Side::Buy,
                Product::Cnc,
            );
            let affordable = cost <= self.capital.current - self.capital.used_margin;
            (Side::Buy, if affordable { due } else { 0 })
        } else {
            let held = self
                .positions
                .iter()
                .filter(|p| p.symbol == symbol && p.exchange == exchange)
                .filter(|p| p.product == Product::Cnc && p.net_qty > 0)
                .map(|p| p.net_qty.unsigned_abs())
                .sum();
            (Side::Sell, due.min(held))
        };
        let delivery = |quantity| Delivery {
            symbol: symbol.to_owned(),
            exchange: exchange.to_owned(),
            side,
            quantity,
            price,
        };
        if moved > 0 {
            let units = i64::try_from(moved).unwrap_or(i64::MAX);
            self.close_position(
                exchange,
                symbol,
                Product::Cnc,
                if side == Side::Buy { -units } else { units },
                price,
                EXPIRY_STRATEGY,
                None,
                Charging::Estimate,
                now,
            );
            outcome.delivered.push(delivery(moved));
        }
        if moved < due {
            outcome.paid_in_cash.push(delivery(due - moved));
        }
    }
}
