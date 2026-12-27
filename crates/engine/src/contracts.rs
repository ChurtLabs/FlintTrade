//! Each contract's lot size and freeze for the routes, from the broker's
//! daily contract file.
//!
//! An order's own `lot_size` and `freeze_qty` are never read. A contract is
//! known only while its exchange's file is the one for the day
//! ([`file_day`]); with no file, or yesterday's, it is unknown and a new
//! order on it is refused.

use std::sync::{Arc, PoisonError, RwLock};

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::listing::{ContractListing, ContractTerms};
use time::macros::time;
use time::{Date, Time};

use crate::market::Exchange;

/// When the day's file replaces the day before's, in IST. Upstox publishes
/// around 6 AM.
pub const FILE_FROM: Time = time!(6:30);

/// The day whose file is current at `at`.
#[must_use]
pub fn file_day(at: IstDateTime) -> Date {
    let today = at.date();
    if at.time() >= FILE_FROM {
        today
    } else {
        today.previous_day().unwrap_or(today)
    }
}

/// The lot size and freeze of a contract.
pub trait ContractListings: Send + Sync {
    /// The terms of `symbol` on `exchange` at `at`; `None` when not known.
    fn terms(&self, exchange: &str, symbol: &str, at: IstDateTime) -> Option<ContractTerms>;
}

impl<T: ContractListings + ?Sized> ContractListings for Arc<T> {
    fn terms(&self, exchange: &str, symbol: &str, at: IstDateTime) -> Option<ContractTerms> {
        (**self).terms(exchange, symbol, at)
    }
}

/// No file bound: no contract is known.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoListings;

impl ContractListings for NoListings {
    fn terms(&self, _exchange: &str, _symbol: &str, _at: IstDateTime) -> Option<ContractTerms> {
        None
    }
}

#[derive(Debug, Default)]
struct Held {
    nse: Option<(Date, ContractListing)>,
    bse: Option<(Date, ContractListing)>,
}

/// The files read so far, one per exchange, each with the day it is for.
#[derive(Debug, Default)]
pub struct LoadedListings {
    held: RwLock<Held>,
}

impl LoadedListings {
    /// No file: every contract is unknown.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes `listing` as `exchange`'s for `day`, replacing what was held.
    pub fn load(&self, exchange: Exchange, day: Date, listing: ContractListing) {
        let mut held = self.held.write().unwrap_or_else(PoisonError::into_inner);
        let slot = match exchange {
            Exchange::Nse => &mut held.nse,
            Exchange::Bse => &mut held.bse,
        };
        *slot = Some((day, listing));
    }
}

impl ContractListings for LoadedListings {
    fn terms(&self, exchange: &str, symbol: &str, at: IstDateTime) -> Option<ContractTerms> {
        let held = self.held.read().unwrap_or_else(PoisonError::into_inner);
        let (day, listing) = match exchange {
            "NFO" => held.nse.as_ref(),
            "BFO" => held.bse.as_ref(),
            _ => None,
        }?;
        (*day == file_day(at)).then(|| listing.terms(exchange, symbol))?
    }
}
