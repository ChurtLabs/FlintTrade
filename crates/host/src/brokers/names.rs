//! What each broker calls a contract, from its own daily file.
//!
//! FlintTrade's names stand between them: an order's symbol becomes the
//! broker's key here, and a key in the broker's books becomes a symbol. Lot
//! sizes and the exchange's freeze come from Upstox's files for every broker,
//! as they are the exchange's own.

use std::sync::Arc;

use flinttrade_brokers::broker::InstrumentResolver;
use flinttrade_core::brokers::Broker;
use flinttrade_core::brokers::zerodha::from_zerodha_key;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::contracts::{ContractListings as _, LoadedListings};

/// The contract files of the brokers a Live order can go to.
#[derive(Debug, Clone, Default)]
pub struct Names {
    /// Upstox's, which also give each contract's lot size and freeze.
    pub upstox: Arc<LoadedListings>,
    /// Zerodha's.
    pub zerodha: Arc<LoadedListings>,
}

impl Names {
    /// `broker`'s; `None` for one whose names are not read here yet.
    pub(super) const fn of(&self, broker: Broker) -> Option<&Arc<LoadedListings>> {
        match broker {
            Broker::Upstox => Some(&self.upstox),
            Broker::Zerodha => Some(&self.zerodha),
            _ => None,
        }
    }
}

/// Upstox's keys for FlintTrade's symbols, at a moment.
pub(super) struct UpstoxKeys<'a> {
    pub(super) names: &'a Names,
    pub(super) at: IstDateTime,
}

impl InstrumentResolver for UpstoxKeys<'_> {
    fn instrument_key(&self, symbol: &str, exchange: &str) -> Option<String> {
        self.names.upstox.key(exchange, symbol, self.at)
    }
}

/// Kite's keys for FlintTrade's symbols, at a moment.
pub(super) struct KiteKeys<'a> {
    pub(super) names: &'a Names,
    pub(super) at: IstDateTime,
}

impl InstrumentResolver for KiteKeys<'_> {
    fn instrument_key(&self, symbol: &str, exchange: &str) -> Option<String> {
        self.names.zerodha.key(exchange, symbol, self.at)
    }

    fn most_per_order(&self, key: &str) -> Option<u64> {
        let (exchange, _) = from_zerodha_key(key).ok()?;
        let symbol = self.names.zerodha.symbol(exchange.code(), key, self.at)?;
        let terms = self.names.upstox.terms(exchange.code(), &symbol, self.at)?;
        let lots = terms.freeze?.checked_div(terms.lot_size)?;
        lots.checked_mul(terms.lot_size).filter(|most| *most > 0)
    }
}

#[cfg(test)]
mod tests {
    use flinttrade_core::codes::Exchange as Code;
    use flinttrade_core::orders::listing::ContractListing;
    use flinttrade_engine::market::Exchange;
    use serde_json::json;
    use time::macros::{date, datetime, time};

    use super::*;

    #[test]
    fn the_most_in_one_order_is_the_exchanges_freeze_in_whole_lots() {
        let names = Names::default();
        let expiry = datetime!(2026-12-29 23:59:59 +5:30).unix_timestamp() * 1_000;
        let row = |kind: &str, freeze: u64| {
            json!({"segment": "NSE_FO", "instrument_type": kind, "underlying_symbol": "NIFTY",
                "expiry": expiry, "strike_price": 24500.0, "lot_size": 65,
                "freeze_quantity": freeze, "instrument_key": format!("NSE_FO|{kind}")})
        };
        let upstox = json!([row("CE", 1_800), row("PE", 60)]).to_string();
        let upstox = ContractListing::from_upstox(upstox.as_bytes()).expect("upstox");
        let day = date!(2026 - 12 - 29);
        names.upstox.load(Exchange::Nse, day, upstox);
        let kite = "exchange,segment,tradingsymbol,name,expiry,strike,lot_size,instrument_type\n\
            NFO,NFO-OPT,NIFTY26DEC24500CE,NIFTY,2026-12-29,24500,65,CE\n\
            NFO,NFO-OPT,NIFTY26DEC24500PE,NIFTY,2026-12-29,24500,65,PE\n\
            NFO,NFO-FUT,NIFTY26DECFUT,NIFTY,2026-12-29,0,65,FUT\n";
        let kite = ContractListing::from_zerodha(Code::Nse, kite.as_bytes()).expect("kite");
        names.zerodha.load(Exchange::Nse, day, kite);
        let keys = KiteKeys {
            names: &names,
            at: IstDateTime::new(day, time!(10:00)),
        };
        assert_eq!(keys.most_per_order("NFO:NIFTY26DEC24500CE"), Some(1_755));
        assert_eq!(
            keys.most_per_order("NFO:NIFTY26DEC24500PE"),
            None,
            "under a lot"
        );
        assert_eq!(keys.most_per_order("NFO:NIFTY26DECFUT"), None, "not known");
        assert_eq!(keys.most_per_order("NSE:SBIN"), None);
    }
}
