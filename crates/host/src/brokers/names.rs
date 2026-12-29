//! What each broker calls a contract, from its own daily file.
//!
//! FlintTrade's names stand between them: an order's symbol becomes the
//! broker's key here, and a key in the broker's books becomes a symbol. Lot
//! sizes and the exchange's freeze come from Upstox's files for every broker,
//! as they are the exchange's own.

use std::sync::Arc;

use flinttrade_brokers::broker::InstrumentResolver;
use flinttrade_core::brokers::Broker;
use flinttrade_core::brokers::tradesmart::from_tradesmart_key;
use flinttrade_core::brokers::zerodha::from_zerodha_key;
use flinttrade_core::codes::Exchange;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::contracts::{ContractListings as _, LoadedListings};

/// The contract files of the brokers a Live order can go to.
#[derive(Debug, Clone, Default)]
pub struct Names {
    /// Upstox's, which also give each contract's lot size and freeze.
    pub upstox: Arc<LoadedListings>,
    /// Zerodha's.
    pub zerodha: Arc<LoadedListings>,
    /// TradeSmart's.
    pub tradesmart: Arc<LoadedListings>,
}

impl Names {
    /// `broker`'s; `None` for one whose names are not read here yet.
    pub(super) fn of(&self, broker: Broker) -> Option<Called> {
        let file = match broker {
            Broker::Upstox => &self.upstox,
            Broker::Zerodha => &self.zerodha,
            Broker::TradeSmart => &self.tradesmart,
            Broker::Delta => return Some(Called::Itself),
            _ => return None,
        };
        Some(Called::File(Arc::clone(file)))
    }

    /// The most units of `key` in one order, as `theirs` names it: the
    /// exchange's freeze in whole lots.
    fn most(
        &self,
        theirs: &LoadedListings,
        exchange: Exchange,
        key: &str,
        at: IstDateTime,
    ) -> Option<u64> {
        let symbol = theirs.symbol(exchange.code(), key, at)?;
        let terms = self.upstox.terms(exchange.code(), &symbol, at)?;
        let lots = terms.freeze?.checked_div(terms.lot_size)?;
        lots.checked_mul(terms.lot_size).filter(|most| *most > 0)
    }
}

/// What one broker calls a contract.
#[derive(Debug, Clone)]
pub(super) enum Called {
    /// As its own daily file says.
    File(Arc<LoadedListings>),
    /// By FlintTrade's symbol: Delta Exchange, which lists its own contracts
    /// under `CRYPTO`.
    Itself,
}

impl Called {
    /// The broker's key for FlintTrade's `symbol`.
    pub(super) fn key(&self, exchange: &str, symbol: &str, at: IstDateTime) -> Option<String> {
        match self {
            Self::File(names) => names.key(exchange, symbol, at),
            Self::Itself => (exchange == Exchange::Crypto.code()).then(|| symbol.to_owned()),
        }
    }

    /// FlintTrade's symbol for the broker's `key`.
    pub(super) fn symbol(&self, exchange: &str, key: &str, at: IstDateTime) -> Option<String> {
        match self {
            Self::File(names) => names.symbol(exchange, key, at),
            Self::Itself => (exchange == Exchange::Crypto.code()).then(|| key.to_owned()),
        }
    }

    /// The broker's key for what an index or share option is on.
    pub(super) fn underlying_key(&self, exchange: &str, underlying: &str) -> Option<String> {
        match self {
            Self::File(names) => names.underlying_key(exchange, underlying),
            Self::Itself => None,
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
        self.names.most(&self.names.zerodha, exchange, key, self.at)
    }
}

/// TradeSmart's keys and trading symbols for FlintTrade's symbols, at a
/// moment.
pub(super) struct TradeSmartKeys<'a> {
    pub(super) names: &'a Names,
    pub(super) at: IstDateTime,
}

impl InstrumentResolver for TradeSmartKeys<'_> {
    fn instrument_key(&self, symbol: &str, exchange: &str) -> Option<String> {
        self.names.tradesmart.key(exchange, symbol, self.at)
    }

    fn trading_symbol(&self, key: &str) -> Option<String> {
        let (exchange, _) = from_tradesmart_key(key).ok()?;
        self.names
            .tradesmart
            .trading_symbol(exchange.code(), key, self.at)
    }

    fn most_per_order(&self, key: &str) -> Option<u64> {
        let (exchange, _) = from_tradesmart_key(key).ok()?;
        self.names
            .most(&self.names.tradesmart, exchange, key, self.at)
    }
}

#[cfg(test)]
mod tests {
    use flinttrade_core::codes::Exchange as Code;
    use flinttrade_core::orders::listing::ContractListing;
    use flinttrade_engine::market::Exchange;
    use serde_json::json;
    use time::macros::{date, datetime, time};

    use super::{InstrumentResolver as _, IstDateTime, KiteKeys, Names, TradeSmartKeys};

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
        let shares = "Exchange,Token,LotSize,Symbol,TradingSymbol,Instrument,TickSize,\n\
            NSE,3045,1,SBIN,SBIN-EQ,EQ,0.05,\n";
        let smart = "Exchange,Token,LotSize,Symbol,TradingSymbol,Expiry,Instrument,OptionType,\
            StrikePrice,TickSize,\n\
            NFO,1,65,NIFTY,NIFTY29DEC26C24500,29-DEC-2026,OPTIDX,CE,24500,0.05,\n\
            NFO,2,65,NIFTY,NIFTY29DEC26P24500,29-DEC-2026,OPTIDX,PE,24500,0.05,\n";
        let smart =
            ContractListing::from_tradesmart(Code::Nse, shares.as_bytes(), smart.as_bytes());
        let smart = smart.expect("tradesmart");
        names.tradesmart.load(Exchange::Nse, day, smart);
        let at = IstDateTime::new(day, time!(10:00));
        let keys = KiteKeys { names: &names, at };
        assert_eq!(keys.most_per_order("NFO:NIFTY26DEC24500CE"), Some(1_755));
        assert_eq!(
            keys.most_per_order("NFO:NIFTY26DEC24500PE"),
            None,
            "under a lot"
        );
        assert_eq!(keys.most_per_order("NFO:NIFTY26DECFUT"), None, "not known");
        assert_eq!(keys.most_per_order("NSE:SBIN"), None);
        let keys = TradeSmartKeys { names: &names, at };
        assert_eq!(keys.most_per_order("NFO|1"), Some(1_755));
        assert_eq!(keys.most_per_order("NFO|2"), None, "under a lot");
        assert_eq!(keys.most_per_order("NSE|3045"), None);
        let key = keys.instrument_key("NIFTY29DEC2624500CE", "NFO");
        assert_eq!(key.as_deref(), Some("NFO|1"));
        let traded = keys.trading_symbol("NFO|1");
        assert_eq!(traded.as_deref(), Some("NIFTY29DEC26C24500"));
        assert_eq!(keys.trading_symbol("NFO|9"), None);
    }
}
