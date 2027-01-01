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
        Broker::Dhan => Some(format!("{}|{token}", to_dhan_exchange(exchange).ok()?)),
        Broker::KotakNeo => Some(format!("{}|{token}", to_kotakneo_exchange(exchange).ok()?)),
        _ => None,
    }
}
