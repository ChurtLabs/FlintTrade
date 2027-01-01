//! What an exchange lists today, by FlintTrade's ids: its shares, to name or
//! find, and each underlying's futures and options.
//!
//! Read from Upstox's daily instrument file for one exchange (`NSE.json`,
//! `BSE.json`, `MCX.json`; NSE's has the currency contracts), which needs no sign-in. A token names a contract only while
//! it lives and is used again after its expiry, so a day's tokens are read
//! with that day's file.

use std::collections::{BTreeMap, HashMap};
use std::str::FromStr as _;

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::instrument::commodity::{commodity, in_tables};
use flinttrade_core::instrument::index::resolve_index;
use flinttrade_core::ist::IstDateTime;
use serde::Deserialize;
use serde_json::Value;
use time::Date;

use crate::model::InstrumentId;
use crate::subscribe::instrument_for;

/// The most shares one search gives.
pub const FOUND_MOST: usize = 20;

/// One listed share, fund or trust that trades like one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Share {
    /// Its code: `RELIANCE`.
    pub symbol: String,
    /// The company's name, as the file writes it.
    pub company: String,
    /// Its id for live prices, `NSE:INE002A01018`.
    pub instrument: InstrumentId,
    /// The step in rupees its prices move in; `None` when not known.
    pub price_step: Option<Decimal>,
}

/// A future.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Future {
    /// Its id.
    pub instrument: InstrumentId,
    /// Its expiry.
    pub expiry: Date,
    /// Its units in a lot; 0 when not known.
    pub lot_size: u32,
    /// The step in rupees its prices move in; `None` when not known.
    pub price_step: Option<Decimal>,
}

/// One strike's call or put.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionContract {
    /// The strike, in rupees, with no trailing zeros.
    pub strike: Decimal,
    /// Whether it is the call.
    pub call: bool,
    /// Its id.
    pub instrument: InstrumentId,
    /// The step in rupees its prices move in; `None` when not known.
    pub price_step: Option<Decimal>,
}

/// One expiry's options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionExpiry {
    /// The units in a lot; 0 when not known or not the same for all.
    pub lot_size: u32,
    /// The contracts, by strike, each call before its put.
    pub contracts: Vec<OptionContract>,
}

/// An index or share with futures or options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Underlying {
    /// The index's or share's own id. A commodity has no price of its own, so
    /// it is the nearest future's.
    pub spot: InstrumentId,
    /// The futures, nearest expiry first.
    pub futures: Vec<Future>,
    /// The options, by expiry.
    pub options: BTreeMap<Date, OptionExpiry>,
}

impl Underlying {
    /// The nearest future on or after `today`, and the options that expire
    /// on `expiry`, or on the nearest day where none is named. `None` unless
    /// there are both.
    #[must_use]
    pub fn contracts(
        &self,
        today: Date,
        expiry: Option<Date>,
    ) -> Option<(&Future, Date, &OptionExpiry)> {
        let future = self.future(today)?;
        let mut listed = self.options.range(today..);
        let (day, options) = listed.find(|(day, _)| expiry.is_none_or(|on| on == **day))?;
        Some((future, *day, options))
    }

    /// The nearest future that expires on or after `day`.
    #[must_use]
    pub fn future(&self, day: Date) -> Option<&Future> {
        self.futures.iter().find(|future| future.expiry >= day)
    }

    /// The days its options expire on from `today`, nearest first.
    pub fn expiries(&self, today: Date) -> impl Iterator<Item = Date> + '_ {
        self.options.range(today..).map(|(day, _)| *day)
    }
}

/// One exchange's file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listed {
    shares: Vec<Share>,
    by_symbol: HashMap<String, usize>,
    underlyings: HashMap<String, Underlying>,
    /// The exchange's indices, by FlintTrade's code.
    indices: HashMap<&'static str, InstrumentId>,
}

/// One row, with only the fields read here. Each is read on its own, so a
/// row with one of the wrong type is left out without losing the file.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Row {
    segment: Value,
    name: Value,
    isin: Value,
    instrument_key: Value,
    trading_symbol: Value,
    instrument_type: Value,
    underlying_symbol: Value,
    underlying_key: Value,
    expiry: Value,
    strike_price: Value,
    lot_size: Value,
    tick_size: Value,
}

/// Whether an ISIN is of something that trades as a share does: equity
/// (type 01), an investment trust (23), a real estate trust (25) or an
/// exchange-traded fund (`INF`). Bonds, bills and rights are not.
fn trades_as_a_share(isin: &str) -> bool {
    isin.len() == 12
        && isin.is_ascii()
        && (isin.starts_with("INF")
            || (isin.starts_with("IN") && matches!(&isin[7..9], "01" | "23" | "25")))
}

fn number(value: &Value) -> Option<Decimal> {
    let Value::Number(number) = value else {
        return None;
    };
    let text = number.to_string();
    Decimal::from_str(&text)
        .or_else(|_| Decimal::from_scientific(&text))
        .ok()
}

impl Row {
    fn id(&self) -> Option<InstrumentId> {
        instrument_for(self.instrument_key.as_str()?).ok()
    }

    fn share(&self) -> Option<Share> {
        let instrument = self.id()?;
        let isin = self.isin.as_str()?;
        let symbol = self.trading_symbol.as_str()?.trim().to_uppercase();
        let company = self.name.as_str()?.trim();
        let shown = !symbol.is_empty() && !symbol.contains("NSETEST");
        (shown && trades_as_a_share(isin)).then(|| Share {
            symbol,
            company: company.to_owned(),
            instrument,
            price_step: self.step(),
        })
    }

    fn index(&self) -> Option<(&'static str, InstrumentId)> {
        let instrument = self.id()?;
        let index = [&self.trading_symbol, &self.name]
            .into_iter()
            .filter_map(Value::as_str)
            .find_map(resolve_index)?;
        (index.exchange == instrument.exchange()).then_some((index.code, instrument))
    }

    fn expiry(&self) -> Option<Date> {
        IstDateTime::from_unix_millis(self.expiry.as_i64()?).map(IstDateTime::date)
    }

    /// The file gives it in paise.
    fn step(&self) -> Option<Decimal> {
        number(&self.tick_size)
            .filter(|paise| *paise > Decimal::ZERO)
            .map(|paise| (paise / Decimal::ONE_HUNDRED).normalize())
    }

    fn lot(&self) -> u32 {
        number(&self.lot_size)
            .filter(|lot| lot.fract().is_zero())
            .and_then(|lot| u32::try_from(lot).ok())
            .unwrap_or(0)
    }
}

impl Listed {
    /// Reads Upstox's unpacked instrument file. `None` when it does not read
    /// as one or lists no share: a file that says nothing must not replace
    /// one that does.
    #[must_use]
    pub fn from_upstox(json: &[u8]) -> Option<Self> {
        let rows: Vec<Row> = serde_json::from_slice(json).ok()?;
        let mut listed = Self::default();
        // A warrant or a partly paid share can carry its share's own code,
        // which then names the share, in the series ordinary shares trade in.
        let ordinary = |row: &&Row| row.instrument_type.as_str() == Some("EQ");
        let (first, rest): (Vec<_>, Vec<_>) = rows.iter().partition(ordinary);
        for row in first.into_iter().chain(rest) {
            match row.segment.as_str() {
                Some("NSE_EQ" | "BSE_EQ") => {
                    if let Some(share) = row.share()
                        && !listed.by_symbol.contains_key(&share.symbol)
                    {
                        listed
                            .by_symbol
                            .insert(share.symbol.clone(), listed.shares.len());
                        listed.shares.push(share);
                    }
                }
                Some("NSE_FO" | "BSE_FO" | "MCX_FO" | "NCD_FO") => {
                    let _ = listed.contract(row);
                }
                Some("NSE_INDEX" | "BSE_INDEX") => {
                    if let Some((code, instrument)) = row.index() {
                        listed.indices.entry(code).or_insert(instrument);
                    }
                }
                _ => {}
            }
        }
        // MCX lists no shares, and what its and the currency contracts are on
        // has no price of its own: the nearest future's stands for it.
        let commodities = |underlying: &Underlying| in_tables(underlying.spot.exchange().code());
        if listed.shares.is_empty() && !listed.underlyings.values().any(commodities) {
            return None;
        }
        for underlying in listed.underlyings.values_mut() {
            underlying.futures.sort_by_key(|future| future.expiry);
            if commodities(underlying)
                && let Some(nearest) = underlying.futures.first()
            {
                underlying.spot = nearest.instrument.clone();
            }
            for expiry in underlying.options.values_mut() {
                expiry.contracts.sort_by_key(|c| (c.strike, !c.call));
            }
        }
        Some(listed)
    }

    fn contract(&mut self, row: &Row) -> Option<()> {
        let instrument = row.id()?;
        let symbol = row.underlying_symbol.as_str()?.trim().to_uppercase();
        let sized = in_tables(instrument.exchange().code());
        let size = commodity(&symbol).filter(|one| instrument.exchange() == one.exchange);
        let (spot, lot_size) = match size {
            Some(size) => (instrument.clone(), size.price_units),
            // One whose size is not known has no money to work out.
            None if sized => return None,
            None => (
                instrument_for(row.underlying_key.as_str()?).ok()?,
                row.lot(),
            ),
        };
        let expiry = row.expiry()?;
        let call = match row.instrument_type.as_str()? {
            "FUT" => None,
            "CE" => Some(true),
            "PE" => Some(false),
            _ => return None,
        };
        let price_step = match size {
            // The file's step for a commodity option is not proven.
            Some(size) => {
                (call.is_none() || size.exchange == Exchange::Cds).then(|| size.price_step())
            }
            None => row.step(),
        };
        let strike = match call {
            Some(_) => number(&row.strike_price)
                .filter(|strike| *strike > Decimal::ZERO)?
                .normalize(),
            None => Decimal::ZERO,
        };
        let underlying = self
            .underlyings
            .entry(symbol)
            .or_insert_with(|| Underlying {
                spot,
                futures: Vec::new(),
                options: BTreeMap::new(),
            });
        if let Some(call) = call {
            let options = underlying
                .options
                .entry(expiry)
                .or_insert_with(|| OptionExpiry {
                    lot_size,
                    contracts: Vec::new(),
                });
            if options.lot_size != lot_size {
                options.lot_size = 0;
            }
            options.contracts.push(OptionContract {
                strike,
                call,
                instrument,
                price_step,
            });
        } else {
            underlying.futures.push(Future {
                instrument,
                expiry,
                lot_size,
                price_step,
            });
        }
        Some(())
    }

    /// Every share.
    pub fn shares(&self) -> impl Iterator<Item = &Share> {
        self.shares.iter()
    }

    /// The share with the code `symbol`, written in any case.
    #[must_use]
    pub fn share(&self, symbol: &str) -> Option<&Share> {
        self.by_symbol
            .get(&symbol.trim().to_uppercase())
            .and_then(|at| self.shares.get(*at))
    }

    /// The exchange's index with FlintTrade's `code`: `NIFTYIT`.
    #[must_use]
    pub fn index(&self, code: &str) -> Option<&InstrumentId> {
        self.indices.get(code)
    }

    /// The futures and options on `symbol`: an index's name (`BANKNIFTY`)
    /// or a share's code.
    #[must_use]
    pub fn underlying(&self, symbol: &str) -> Option<&Underlying> {
        self.underlyings.get(&symbol.trim().to_uppercase())
    }

    /// What has options on the index or share `spot`, with its symbol.
    #[must_use]
    pub fn options_on(&self, spot: &InstrumentId) -> Option<(&str, &Underlying)> {
        self.underlyings
            .iter()
            .find(|(_, on)| on.spot == *spot && !on.options.is_empty())
            .map(|(symbol, on)| (symbol.as_str(), on))
    }

    /// The step in rupees that prices of `instrument`, a share, a future or
    /// an option, move in; `None` when the file does not say.
    #[must_use]
    pub fn price_step(&self, instrument: &InstrumentId) -> Option<Decimal> {
        if let Some(share) = self.shares().find(|share| share.instrument == *instrument) {
            return share.price_step;
        }
        self.underlyings.values().find_map(|underlying| {
            let futures = underlying.futures.iter();
            let options = underlying.options.values().flat_map(|e| &e.contracts);
            futures
                .map(|future| (&future.instrument, future.price_step))
                .chain(options.map(|option| (&option.instrument, option.price_step)))
                .find(|(listed, _)| *listed == instrument)?
                .1
        })
    }

    /// What the option `instrument` is on, and the options that expire with
    /// it. One on a commodity is on the future that expires with it or next;
    /// `None` when `instrument` is not an option of this file.
    #[must_use]
    pub fn chain(&self, instrument: &InstrumentId) -> Option<(&InstrumentId, Date, &OptionExpiry)> {
        self.underlyings.values().find_map(|underlying| {
            let (expiry, options) = underlying.options.iter().find(|(_, options)| {
                let mut contracts = options.contracts.iter();
                contracts.any(|option| option.instrument == *instrument)
            })?;
            let on = if in_tables(underlying.spot.exchange().code()) {
                &underlying.future(*expiry)?.instrument
            } else {
                &underlying.spot
            };
            Some((on, *expiry, options))
        })
    }

    /// A name for the future or option `instrument` that never comes to mean
    /// another contract, as its token does after its expiry:
    /// `NFO:NIFTY:2026-12-29:26000:CE`.
    #[must_use]
    pub fn contract_name(&self, instrument: &InstrumentId) -> Option<String> {
        let exchange = instrument.exchange().code();
        self.underlyings.iter().find_map(|(symbol, underlying)| {
            let future = underlying
                .futures
                .iter()
                .find(|future| future.instrument == *instrument)
                .map(|future| format!("{exchange}:{symbol}:{}:FUT", future.expiry));
            future.or_else(|| {
                underlying.options.iter().find_map(|(expiry, options)| {
                    let option = options
                        .contracts
                        .iter()
                        .find(|option| option.instrument == *instrument)?;
                    let kind = if option.call { "CE" } else { "PE" };
                    Some(format!(
                        "{exchange}:{symbol}:{expiry}:{}:{kind}",
                        option.strike
                    ))
                })
            })
        })
    }
}

/// How well a share answers a search, least first; `None` when it does not.
fn rank(share: &Share, text: &str, words: &[&str]) -> Option<u8> {
    let company = share.company.to_uppercase();
    let starts = |word: &&str| {
        share.symbol.starts_with(word)
            || company
                .split(|c: char| !c.is_alphanumeric() && c != '&')
                .any(|part| part.starts_with(word))
    };
    if share.symbol == text || share.instrument.token() == text {
        Some(0)
    } else if share.symbol.starts_with(text) {
        Some(1)
    } else if company.starts_with(text) {
        Some(2)
    } else if words.iter().all(starts) {
        Some(3)
    } else if share.symbol.contains(text) || company.contains(text) {
        Some(4)
    } else {
        None
    }
}

/// The shares on `lists` whose code, company or ISIN `text` finds, best first, at
/// most [`FOUND_MOST`]; NSE's before BSE's where they are as good.
#[must_use]
pub fn find<'a>(lists: impl IntoIterator<Item = &'a Listed>, text: &str) -> Vec<&'a Share> {
    let text = text.trim().to_uppercase();
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<_> = lists
        .into_iter()
        .flat_map(|listed| &listed.shares)
        .filter_map(|share| rank(share, &text, &words).map(|rank| (rank, share)))
        .collect();
    found.sort_by_key(|(rank, share)| {
        (
            *rank,
            share.symbol.len(),
            &share.symbol,
            share.instrument.exchange() != Exchange::Nse,
        )
    });
    found.truncate(FOUND_MOST);
    found.into_iter().map(|(_, share)| share).collect()
}
