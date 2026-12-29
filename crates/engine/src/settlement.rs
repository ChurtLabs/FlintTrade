//! Practice's options and futures after their expiry day.
//!
//! The host calls [`Engine::settle_practice_expiry`] from time to time. Once
//! a contract's expiry day is over it settles at its underlying's closing
//! price that day ([`PracticeBook::settle_expired`]). While that price is not
//! known the contract stays open and the next call asks again.
//!
//! [`PracticeBook::settle_expired`]: flinttrade_core::practice::PracticeBook::settle_expired

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_core::brokers::upstox::from_upstox_instrument_key;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::{Expired, Settlement};
use time::Date;

use crate::Engine;
use crate::practice::{PracticeDesk, work};

/// The daily closing prices of indexes and shares.
pub trait ClosingPrices: Send + Sync {
    /// The close of the instrument the broker names `key` on the last trading
    /// day up to `expiry`, asked on `today`; `None` when it is not known yet.
    /// It may take a while, so the engine lets its state go meanwhile.
    fn close_on(&self, key: &str, expiry: Date, today: Date) -> Option<Decimal>;
}

/// No source bound: no closing price is known.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoCloses;

impl ClosingPrices for NoCloses {
    fn close_on(&self, _key: &str, _expiry: Date, _today: Date) -> Option<Decimal> {
        None
    }
}

/// FlintTrade's id for the prices the broker names `key`.
fn instrument(key: &str) -> Option<String> {
    let (exchange, token) = from_upstox_instrument_key(key).ok()?;
    Some(format!("{}:{token}", exchange.code()))
}

impl PracticeDesk {
    /// The expiries to settle; `None` when nothing has expired or the account
    /// cannot be read.
    fn expired(&mut self, now: IstDateTime) -> Option<Vec<Expired>> {
        self.synced(now).ok()?;
        let today = now.date();
        let due = self.book.expired(today);
        (!due.is_empty() || self.book.rests_on_expired(today)).then_some(due)
    }

    fn settle(&mut self, prices: &BTreeMap<Expired, Decimal>, now: IstDateTime) -> Settlement {
        work(&mut self.store, &mut self.book, now, None, |book, _| {
            book.settle_expired(prices, now.date(), now)
                .unwrap_or_default()
        })
        .unwrap_or_default()
    }
}

impl Engine {
    /// Settles the Practice account's options and futures whose expiry day is
    /// over, and cancels the orders still resting on one.
    pub fn settle_practice_expiry(&self) -> Settlement {
        let now = self.services.clock.now();
        let Some(due) = self.with_state(|state| state.practice.expired(now)) else {
            return Settlement::default();
        };
        let mut keys = BTreeMap::new();
        let mut prices = BTreeMap::new();
        for group in due {
            let Some(key) = self
                .services
                .contracts
                .underlying_key(&group.exchange, &group.underlying)
            else {
                continue;
            };
            if let Some(price) = self
                .services
                .closes
                .close_on(&key, group.expiry, now.date())
                .filter(|price| *price > Decimal::ZERO)
            {
                keys.insert(group.underlying.clone(), key);
                prices.insert(group, price);
            }
        }
        let now = self.services.clock.now();
        self.with_state(|state| {
            let done = state.practice.settle(&prices, now);
            for shares in &done.delivered {
                // So the shares are marked at live prices from now on.
                let id = keys.get(&shares.symbol).and_then(|key| instrument(key));
                if let (Some(store), Some(id)) = (&mut state.practice.store, id) {
                    let _ =
                        store.watch(&state.practice.book, &shares.exchange, &shares.symbol, &id);
                }
            }
            if !done.settled.is_empty() {
                let _ = state.keep_practice_guard(now);
            }
            done
        })
    }
}
