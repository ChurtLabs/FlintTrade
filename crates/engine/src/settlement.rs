//! Practice's options and futures after their expiry day.
//!
//! The host calls [`Engine::settle_practice_expiry`] from time to time. Once
//! a contract's expiry day is over it settles at the level the exchange itself
//! finally settled it at ([`ClosingPrices::final_level`]), or, where the
//! exchange gives none, at its underlying's closing price that day
//! ([`PracticeBook::settle_expired`]). While neither is known the contract
//! stays open and the next call asks again.
//!
//! [`PracticeBook::settle_expired`]: flinttrade_core::practice::PracticeBook::settle_expired

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::{Expired, Settlement};
use time::Date;

use crate::Engine;
use crate::contracts::instrument_of;
use crate::practice::{PracticeDesk, work};

/// What the exchange says it finally settled expired contracts at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinalLevel {
    /// The level of the index or share.
    Known(Decimal),
    /// It is not out yet, so the contracts wait.
    Later,
    /// The exchange's level cannot be had; the closing price stands in.
    Unavailable,
}

/// What expired contracts settle at. Either answer may take a while, so the
/// engine lets its state go meanwhile.
pub trait ClosingPrices: Send + Sync {
    /// The exchange's own final level for the `expired` contracts, asked on
    /// `today`. It can differ from the close: a share's is an average.
    fn final_level(&self, _expired: &Expired, _today: Date) -> FinalLevel {
        FinalLevel::Unavailable
    }
    /// The close of the instrument the broker names `key` on the last trading
    /// day up to `expiry`, asked on `today`; `None` when it is not known yet.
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
            let key = self
                .services
                .contracts
                .underlying_key(&group.exchange, &group.underlying);
            let closes = &self.services.closes;
            let price = match closes.final_level(&group, now.date()) {
                FinalLevel::Known(level) => Some(level),
                FinalLevel::Later => None,
                FinalLevel::Unavailable => key
                    .as_ref()
                    .and_then(|key| closes.close_on(key, group.expiry, now.date())),
            };
            let Some(price) = price.filter(|price| *price > Decimal::ZERO) else {
                continue;
            };
            if let Some(key) = key {
                keys.insert(group.underlying.clone(), key);
            }
            prices.insert(group, price);
        }
        let now = self.services.clock.now();
        self.with_state(|state| {
            let done = state.practice.settle(&prices, now);
            for shares in &done.delivered {
                // So the shares are marked at live prices from now on.
                let id = keys.get(&shares.symbol).and_then(|key| instrument_of(key));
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
