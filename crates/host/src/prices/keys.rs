//! What a broker's price feed calls each of FlintTrade's instruments.
//!
//! FlintTrade names a share by its ISIN, an index by its name and a contract
//! by the exchange's own token. A broker's feed takes its own names, which
//! are in its daily file, so an instrument goes from Upstox's file to
//! FlintTrade's symbol and from there to the broker's file. The files cover
//! NSE and BSE. A commodity or a currency contract is not in them and goes by
//! the exchange's token, which is what those feeds are addressed by.
//!
//! The files load after the app starts, so an instrument can have no name
//! yet; a connection asks again until it has one.

use std::sync::Arc;

use flinttrade_core::brokers::Broker;
use flinttrade_core::brokers::dhan::to_dhan_exchange;
use flinttrade_core::brokers::kotakneo::to_kotakneo_exchange;
use flinttrade_core::brokers::tradesmart::EXCHANGES as TRADESMART_EXCHANGES;
use flinttrade_core::codes::Exchange;
use flinttrade_core::instrument::symbol::normalise_symbol;
use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::model::InstrumentId;
use flinttrade_feed::subscribe::key_for;

use crate::brokers::names::Names;

/// The name a broker's feed takes for an instrument, at a moment; `None`
/// while it is not known.
pub type FeedNames = Arc<dyn Fn(&InstrumentId, IstDateTime) -> Option<String> + Send + Sync>;

/// Kite's number for each exchange, the low byte of its instrument tokens.
const KITE_SEGMENTS: [(Exchange, u32); 7] = [
    (Exchange::Nse, 1),
    (Exchange::Nfo, 2),
    (Exchange::Cds, 3),
    (Exchange::Bse, 4),
    (Exchange::Bfo, 5),
    (Exchange::Bcd, 6),
    (Exchange::Mcx, 7),
];

/// `broker`'s names, from the day's files in `names`.
#[must_use]
pub fn feed_names(names: Names, broker: Broker) -> FeedNames {
    Arc::new(move |instrument, at| name(&names, broker, instrument, at))
}

fn name(
    names: &Names,
    broker: Broker,
    instrument: &InstrumentId,
    at: IstDateTime,
) -> Option<String> {
    let exchange = instrument.exchange();
    let key = match exchange {
        Exchange::NseIndex | Exchange::BseIndex => {
            let derivatives = if exchange == Exchange::NseIndex {
                Exchange::Nfo
            } else {
                Exchange::Bfo
            };
            let index = normalise_symbol(instrument.token());
            names
                .of(broker)
                .underlying_key(derivatives.code(), &index)?
        }
        Exchange::Nse | Exchange::Bse | Exchange::Nfo | Exchange::Bfo => {
            let upstox = key_for(instrument).ok()?;
            let symbol = names.upstox.symbol(exchange.code(), &upstox, at)?;
            names.of(broker).key(exchange.code(), &symbol, at)?
        }
        _ => return by_token(broker, instrument),
    };
    match broker {
        Broker::Zerodha => names.zerodha.feed_name(listed_in(exchange), &key, at),
        Broker::Groww => {
            let number = names.groww.feed_name(listed_in(exchange), &key, at)?;
            let (market, _) = key.split_once('|')?;
            Some(format!("{market}|{number}"))
        }
        // Its orders call it `NFO_35000`, its feed `NFO:35000`.
        Broker::IndMoney => Some(key.replacen('_', ":", 1)),
        _ => Some(key),
    }
}

/// The exchange whose file an instrument on `exchange` is in.
const fn listed_in(exchange: Exchange) -> &'static str {
    match exchange {
        Exchange::NseIndex => Exchange::Nse.code(),
        Exchange::BseIndex => Exchange::Bse.code(),
        other => other.code(),
    }
}

/// A contract's name where the exchange's token makes it.
fn by_token(broker: Broker, instrument: &InstrumentId) -> Option<String> {
    let (exchange, token) = (instrument.exchange(), instrument.token());
    if broker == Broker::Delta {
        return (exchange == Exchange::Crypto).then(|| token.to_owned());
    }
    if !token.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    match broker {
        Broker::Zerodha => {
            let (_, segment) = KITE_SEGMENTS.iter().find(|(on, _)| *on == exchange)?;
            let token: u32 = token.parse().ok()?;
            Some((token.checked_mul(256)? | segment).to_string())
        }
        Broker::TradeSmart => {
            let (_, on) = TRADESMART_EXCHANGES
                .iter()
                .find(|(on, _)| *on == exchange)?;
            Some(format!("{on}|{token}"))
        }
        Broker::IndMoney => (exchange == Exchange::Mcx).then(|| format!("MCX:{token}")),
        Broker::Dhan => Some(format!("{}|{token}", to_dhan_exchange(exchange).ok()?)),
        Broker::KotakNeo => Some(format!("{}|{token}", to_kotakneo_exchange(exchange).ok()?)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use flinttrade_core::orders::listing::ContractListing;
    use flinttrade_engine::market::Exchange as Market;
    use time::macros::{date, datetime, time};

    use super::*;

    const DAY: time::Date = date!(2026 - 12 - 29);

    /// The day's files of the brokers whose feeds are addressed by name, each
    /// with one Nifty call and, where the file has them, the index.
    fn names() -> Names {
        let names = Names::default();
        let expiry = datetime!(2026-12-29 23:59:59 +5:30).unix_timestamp() * 1_000;
        let upstox = serde_json::json!([{
            "segment": "NSE_FO", "instrument_type": "CE", "underlying_symbol": "NIFTY",
            "expiry": expiry, "strike_price": 24500.0, "lot_size": 65,
            "instrument_key": "NSE_FO|35000",
        }]);
        let upstox = ContractListing::from_upstox(upstox.to_string().as_bytes());
        names.upstox.load(Market::Nse, DAY, upstox.expect("upstox"));
        let dhan = "SEM_EXM_EXCH_ID,SEM_SEGMENT,SEM_SMST_SECURITY_ID,SEM_INSTRUMENT_NAME,\
            SEM_TRADING_SYMBOL,SEM_LOT_UNITS,SEM_EXPIRY_DATE,SEM_STRIKE_PRICE,SEM_OPTION_TYPE,\
            SEM_EXCH_INSTRUMENT_TYPE,SEM_SERIES\n\
            NSE,I,13,INDEX,NIFTY,1,,,,INDEX,X\n\
            NSE,D,35000,OPTIDX,NIFTY-Dec2026-24500-CE,65,2026-12-29,24500,CE,OP,NA\n";
        let dhan = ContractListing::from_dhan(Exchange::Nse, dhan.as_bytes());
        names.dhan.load(Market::Nse, DAY, dhan.expect("dhan"));
        let groww = "exchange,exchange_token,segment,trading_symbol,underlying_symbol,\
            expiry_date,strike_price,instrument_type,lot_size,series\n\
            NSE,NIFTY,CASH,NIFTY,,,,IDX,1,\n\
            NSE,35000,FNO,NIFTY26DEC24500CE,NIFTY,2026-12-29,24500,CE,65,\n";
        let groww = ContractListing::from_groww(Exchange::Nse, groww.as_bytes());
        names.groww.load(Market::Nse, DAY, groww.expect("groww"));
        let indmoney = ContractListing::from_indmoney(
            Exchange::Nse,
            b"EXCH,SEGMENT,SECURITY_ID,TRADING_SYMBOL,SERIES\n",
            b"EXCH,SEGMENT,SECURITY_ID,INSTRUMENT_NAME,TRADING_SYMBOL,SYMBOL_NAME,\
              EXPIRY_DATE,STRIKE_PRICE,OPTION_TYPE,LOT_UNITS\n\
              NSE,FNO,35000,OPTIDX,NIFTY26DEC24500CE,NIFTY,2026-12-29,24500,CE,65\n",
            b"EXCH,SEGMENT,SECURITY_ID\nNSE,NIFTY,40000001\n",
        );
        names
            .indmoney
            .load(Market::Nse, DAY, indmoney.expect("indmoney"));
        let kotak = ContractListing::from_kotakneo(
            Exchange::Nse,
            b"pExchSeg,pSymbol,pTrdSymbol,pGroup\nnse_cm,3045,SBIN-EQ,EQ\n",
            b"pExchSeg,pSymbol,pTrdSymbol,pSymbolName,pOptionType,lExpiryDate,\
              dStrikePrice;,lLotSize\n\
              nse_fo,35000,NIFTY26DEC24500CE,NIFTY,CE,1483025400,2450000,65\n",
        );
        names.kotakneo.load(Market::Nse, DAY, kotak.expect("kotak"));
        names
    }

    #[test]
    fn each_feed_is_asked_in_its_own_names() {
        let names = names();
        let at = IstDateTime::new(DAY, time!(10:00));
        let asked = |broker, id: &str| name(&names, broker, &id.parse().expect("id"), at);
        for (broker, option, index, crude) in [
            (
                Broker::Dhan,
                "NSE_FNO|35000",
                "IDX_I|13",
                Some("MCX_COMM|466000"),
            ),
            (Broker::Groww, "NSE_FNO|35000", "NSE_CASH|NIFTY", None),
            (
                Broker::IndMoney,
                "NFO:35000",
                "NIDX:40000001",
                Some("MCX:466000"),
            ),
            (
                Broker::KotakNeo,
                "nse_fo|35000",
                "nse_cm|Nifty 50",
                Some("mcx_fo|466000"),
            ),
        ] {
            assert_eq!(asked(broker, "NFO:35000").as_deref(), Some(option));
            let level = asked(broker, "NSE_INDEX:Nifty 50");
            assert_eq!(level.as_deref(), Some(index));
            assert_eq!(asked(broker, "MCX:466000").as_deref(), crude);
            assert_eq!(asked(broker, "NFO:35001"), None, "in no file");
        }
    }
}
