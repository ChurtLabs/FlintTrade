//! Each exchange's holidays for the engine's market calendar, from the
//! host's list ([`crate::holidays`]).
//!
//! While no list for the year is held, the exchange reads as closed
//! ([`flinttrade_engine::market::LoadedMarket`]).

use std::sync::Arc;

use flinttrade_engine::market::{Exchange, LoadedMarket};

use crate::holidays::{Holidays, LOOK};
use crate::prices::hub::Clock;

/// Keeps `market` on `holidays`, forever.
pub async fn keep_loaded(
    holidays: Arc<Holidays>,
    market: Arc<LoadedMarket>,
    clock: Arc<dyn Clock>,
) {
    let mut read = holidays.when_read();
    loop {
        let year = clock.now().date().year();
        for exchange in Exchange::ALL {
            // A list it refuses drops the one held.
            match holidays.days(exchange.code(), year) {
                Some(days) => drop(market.load(exchange, year, &days)),
                None => market.forget(exchange),
            }
        }
        // Looked at in between too: the list held may have run out.
        let _ = tokio::time::timeout(LOOK, read.changed()).await;
    }
}
