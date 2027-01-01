//! What each broker calls a contract, from its own daily file.
//!
//! FlintTrade's names stand between them: an order's symbol becomes the
//! broker's key here, and a key in the broker's books becomes a symbol. Lot
//! sizes and the exchange's freeze come from Upstox's files for every broker,
//! as they are the exchange's own.

use std::sync::Arc;

use flinttrade_brokers::broker::InstrumentResolver;
use flinttrade_core::brokers::Broker;
use flinttrade_core::brokers::dhan::from_dhan_exchange;
use flinttrade_core::brokers::groww::from_groww_exchange;
use flinttrade_core::brokers::indmoney::from_indmoney_scrip_code;
use flinttrade_core::brokers::kotakneo::from_kotakneo_exchange;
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
    /// Dhan's.
    pub dhan: Arc<LoadedListings>,
    /// Groww's.
    pub groww: Arc<LoadedListings>,
    /// INDmoney's.
    pub indmoney: Arc<LoadedListings>,
    /// Kotak Neo's.
    pub kotakneo: Arc<LoadedListings>,
}

impl Names {
    /// `broker`'s.
    pub(crate) fn of(&self, broker: Broker) -> Called {
        let file = match broker {
            Broker::Upstox => &self.upstox,
            Broker::Zerodha => &self.zerodha,
            Broker::TradeSmart => &self.tradesmart,
            Broker::Dhan => &self.dhan,
            Broker::Groww => &self.groww,
            Broker::IndMoney => &self.indmoney,
            Broker::KotakNeo => &self.kotakneo,
            Broker::Delta => return Called::Itself,
        };
        Called::File(Arc::clone(file))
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
pub(crate) enum Called {
    /// As its own daily file says.
    File(Arc<LoadedListings>),
    /// By FlintTrade's symbol: Delta Exchange, which lists its own contracts
    /// under `CRYPTO`.
    Itself,
}

impl Called {
    /// The broker's key for FlintTrade's `symbol`.
    pub(crate) fn key(&self, exchange: &str, symbol: &str, at: IstDateTime) -> Option<String> {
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
    pub(crate) fn underlying_key(&self, exchange: &str, underlying: &str) -> Option<String> {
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

/// Dhan's keys for FlintTrade's symbols, at a moment.
pub(super) struct DhanKeys<'a> {
    pub(super) names: &'a Names,
    pub(super) at: IstDateTime,
}

impl InstrumentResolver for DhanKeys<'_> {
    fn instrument_key(&self, symbol: &str, exchange: &str) -> Option<String> {
        self.names.dhan.key(exchange, symbol, self.at)
    }

    fn most_per_order(&self, key: &str) -> Option<u64> {
        let (segment, _) = key.split_once('|')?;
        let exchange = from_dhan_exchange(segment).ok()?;
        self.names.most(&self.names.dhan, exchange, key, self.at)
    }
}

/// Groww's keys for FlintTrade's symbols, at a moment.
pub(super) struct GrowwKeys<'a> {
    pub(super) names: &'a Names,
    pub(super) at: IstDateTime,
}

impl InstrumentResolver for GrowwKeys<'_> {
    fn instrument_key(&self, symbol: &str, exchange: &str) -> Option<String> {
        self.names.groww.key(exchange, symbol, self.at)
    }

    fn most_per_order(&self, key: &str) -> Option<u64> {
        let (market, _) = key.split_once('|')?;
        let (exchange, segment) = market.split_once('_')?;
        let exchange = from_groww_exchange(exchange, segment).ok()?;
        self.names.most(&self.names.groww, exchange, key, self.at)
    }
}

/// INDmoney's keys for FlintTrade's symbols, at a moment.
pub(super) struct IndMoneyKeys<'a> {
    pub(super) names: &'a Names,
    pub(super) at: IstDateTime,
}

impl InstrumentResolver for IndMoneyKeys<'_> {
    fn instrument_key(&self, symbol: &str, exchange: &str) -> Option<String> {
        self.names.indmoney.key(exchange, symbol, self.at)
    }

    fn most_per_order(&self, key: &str) -> Option<u64> {
        let (exchange, _) = from_indmoney_scrip_code(key).ok()?;
        self.names
            .most(&self.names.indmoney, exchange, key, self.at)
    }
}

/// Kotak Neo's keys and trading symbols for FlintTrade's symbols, at a
/// moment.
pub(super) struct KotakNeoKeys<'a> {
    pub(super) names: &'a Names,
    pub(super) at: IstDateTime,
}

impl InstrumentResolver for KotakNeoKeys<'_> {
    fn instrument_key(&self, symbol: &str, exchange: &str) -> Option<String> {
        self.names.kotakneo.key(exchange, symbol, self.at)
    }

    fn trading_symbol(&self, key: &str) -> Option<String> {
        let (segment, _) = key.split_once('|')?;
        let exchange = from_kotakneo_exchange(segment).ok()?;
        self.names
            .kotakneo
            .trading_symbol(exchange.code(), key, self.at)
    }

    fn most_per_order(&self, key: &str) -> Option<u64> {
        let (segment, _) = key.split_once('|')?;
        let exchange = from_kotakneo_exchange(segment).ok()?;
        self.names
            .most(&self.names.kotakneo, exchange, key, self.at)
    }
}

#[cfg(test)]
mod tests {
    use flinttrade_core::codes::Exchange as Code;
    use flinttrade_core::orders::listing::ContractListing;
    use flinttrade_engine::market::Exchange;
    use serde_json::json;
    use time::macros::{date, datetime, time};

    use super::{
        DhanKeys, GrowwKeys, IndMoneyKeys, InstrumentResolver as _, IstDateTime, KiteKeys,
        KotakNeoKeys, Names, TradeSmartKeys,
    };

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
        let dhan = "SEM_EXM_EXCH_ID,SEM_SEGMENT,SEM_SMST_SECURITY_ID,SEM_INSTRUMENT_NAME,\
            SEM_TRADING_SYMBOL,SEM_LOT_UNITS,SEM_EXPIRY_DATE,SEM_STRIKE_PRICE,SEM_OPTION_TYPE,\
            SEM_EXCH_INSTRUMENT_TYPE,SEM_SERIES\n\
            NSE,D,1,OPTIDX,NIFTY-Dec2026-24500-CE,65,2026-12-29,24500,CE,OP,NA\n\
            NSE,D,2,OPTIDX,NIFTY-Dec2026-24500-PE,65,2026-12-29,24500,PE,OP,NA\n";
        let dhan = ContractListing::from_dhan(Code::Nse, dhan.as_bytes()).expect("dhan");
        names.dhan.load(Exchange::Nse, day, dhan);
        let groww = "exchange,segment,trading_symbol,underlying_symbol,expiry_date,strike_price,\
            instrument_type,lot_size,series\n\
            NSE,FNO,NIFTY26DEC24500CE,NIFTY,2026-12-29,24500,CE,65,\n\
            NSE,FNO,NIFTY26DEC24500PE,NIFTY,2026-12-29,24500,PE,65,\n";
        let groww = ContractListing::from_groww(Code::Nse, groww.as_bytes()).expect("groww");
        names.groww.load(Exchange::Nse, day, groww);
        let shares = "EXCH,SEGMENT,SECURITY_ID,TRADING_SYMBOL,SERIES\n";
        let indices = "EXCH,SEGMENT,SECURITY_ID\n";
        let contracts = "EXCH,SEGMENT,SECURITY_ID,INSTRUMENT_NAME,TRADING_SYMBOL,SYMBOL_NAME,\
            EXPIRY_DATE,STRIKE_PRICE,OPTION_TYPE,LOT_UNITS\n\
            NSE,FNO,1,OPTIDX,NIFTY26DEC24500CE,NIFTY,2026-12-29,24500,CE,65\n\
            NSE,FNO,2,OPTIDX,NIFTY26DEC24500PE,NIFTY,2026-12-29,24500,PE,65\n";
        let [shares, contracts, indices] = [shares, contracts, indices].map(str::as_bytes);
        let indmoney = ContractListing::from_indmoney(Code::Nse, shares, contracts, indices);
        names
            .indmoney
            .load(Exchange::Nse, day, indmoney.expect("indmoney"));
        let shares = "pExchSeg,pSymbol,pTrdSymbol,pGroup\nnse_cm,3045,SBIN-EQ,EQ\n";
        let contracts = "pExchSeg,pSymbol,pTrdSymbol,pSymbolName,pOptionType,lExpiryDate,\
            dStrikePrice;,lLotSize\n\
            nse_fo,1,NIFTY26DEC24500CE,NIFTY,CE,1483025400,2450000,65\n\
            nse_fo,2,NIFTY26DEC24500PE,NIFTY,PE,1483025400,2450000,65\n";
        let [shares, contracts] = [shares, contracts].map(str::as_bytes);
        let kotak = ContractListing::from_kotakneo(Code::Nse, shares, contracts).expect("kotak");
        names.kotakneo.load(Exchange::Nse, day, kotak);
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
        let keys = DhanKeys { names: &names, at };
        assert_eq!(keys.most_per_order("NSE_FNO|1"), Some(1_755));
        assert_eq!(keys.most_per_order("NSE_FNO|2"), None, "under a lot");
        assert_eq!(keys.most_per_order("NSE_EQ|3045"), None);
        let key = keys.instrument_key("NIFTY29DEC2624500CE", "NFO");
        assert_eq!(key.as_deref(), Some("NSE_FNO|1"));
        let keys = GrowwKeys { names: &names, at };
        let key = keys.instrument_key("NIFTY29DEC2624500CE", "NFO");
        let key = key.expect("groww's name");
        assert_eq!(key, "NSE_FNO|NIFTY26DEC24500CE");
        assert_eq!(keys.most_per_order(&key), Some(1_755));
        assert_eq!(keys.most_per_order("NSE_FNO|NIFTY26DEC24500PE"), None);
        assert_eq!(keys.most_per_order("NSE_CASH|SBIN"), None);
        let keys = IndMoneyKeys { names: &names, at };
        assert_eq!(keys.most_per_order("NFO_1"), Some(1_755));
        assert_eq!(keys.most_per_order("NFO_2"), None);
        assert_eq!(keys.most_per_order("NSE_3045"), None);
        let key = keys.instrument_key("NIFTY29DEC2624500CE", "NFO");
        assert_eq!(key.as_deref(), Some("NFO_1"));
        let keys = KotakNeoKeys { names: &names, at };
        assert_eq!(keys.most_per_order("nse_fo|1"), Some(1_755));
        assert_eq!(keys.most_per_order("nse_fo|2"), None, "under a lot");
        assert_eq!(keys.most_per_order("nse_cm|3045"), None);
        let key = keys.instrument_key("NIFTY29DEC2624500CE", "NFO");
        assert_eq!(key.as_deref(), Some("nse_fo|1"));
        let traded = |key| keys.trading_symbol(key);
        assert_eq!(traded("nse_fo|1").as_deref(), Some("NIFTY26DEC24500CE"));
        assert_eq!(traded("nse_cm|3045").as_deref(), Some("SBIN-EQ"));
        assert_eq!(traded("nse_fo|9"), None);
    }
}
