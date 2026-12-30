//! Each exchange's holidays for the engine's market calendar, from the
//! host's list ([`crate::holidays`]). MCX and NSE's currency contracts get
//! their announced sessions too: on most of the shares' holidays MCX trades in
//! the evening only.
//!
//! While no list for the year is held, the exchange reads as closed
//! ([`flinttrade_engine::market::LoadedMarket`]).

use std::sync::Arc;

use flinttrade_core::session::Venue;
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
                Some(days) => {
                    let announced = match exchange {
                        Exchange::Mcx => holidays.announced_for(Venue::Mcx),
                        Exchange::Cds => holidays.announced_for(Venue::Cds),
                        Exchange::Nse | Exchange::Bse => Vec::new(),
                    };
                    let _ = market.load_with(exchange, year, &days, &announced);
                }
                None => market.forget(exchange),
            }
        }
        // Looked at in between too: the list held may have run out.
        let _ = tokio::time::timeout(LOOK, read.changed()).await;
    }
}
