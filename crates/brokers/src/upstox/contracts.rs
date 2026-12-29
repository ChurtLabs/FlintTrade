//! The contracts an index's live prices are read from.
//!
//! The options come from Upstox's option contracts for the index and the
//! future from its instrument search, kept only when it names the same
//! index. A missing or mixed lot size, two contracts in one place or a page
//! that went missing is refused, never guessed: an order is a whole number
//! of these lots.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive as _;
use serde_json::{Map, Value};
use time::Date;

use super::{UpstoxAccount, mapping};
use crate::account::{
    Call, FutureContract, IndexContracts, InstrumentKey, MarketReads, OptionContract, OptionExpiry,
    ReadError,
};
use crate::number::parse_decimal;
use crate::signin::BrokerSession;

const OPTIONS_PATH: &str = "/v2/option/contract";
const SEARCH_PATH: &str = "/v2/instruments/search";
/// Rows on a page, the most Upstox gives.
const PAGE_ROWS: u64 = 30;
const MOST_PAGES: u64 = 100;

/// The indices served, by FlintTrade's name, with Upstox's key.
const INDICES: &[(&str, &str)] = &[("NIFTY", "NSE_INDEX|Nifty 50")];

struct Contract {
    key: String,
    kind: String,
    expiry: Date,
    lot_size: Option<u32>,
    strike: Option<Decimal>,
}

impl Contract {
    /// A current NSE contract on `index`; `None` for any other row.
    fn read(row: &Map<String, Value>, index: &str, today: Date) -> Option<Self> {
        let text = |name: &str| row.get(name).and_then(Value::as_str).map(str::trim);
        let number = |name: &str| match row.get(name)? {
            Value::Number(number) => parse_decimal(&number.to_string()),
            Value::String(text) => parse_decimal(text),
            _ => None,
        };
        let key = text("instrument_key")?;
        let token = key.strip_prefix("NSE_FO|")?;
        let format = time::macros::format_description!("[year]-[month]-[day]");
        let expiry = Date::parse(text("expiry")?.get(..10)?, format).ok()?;
        (!token.is_empty() && text("underlying_key") == Some(index) && expiry >= today).then(|| {
            Self {
                key: key.to_owned(),
                kind: text("instrument_type").unwrap_or_default().to_uppercase(),
                expiry,
                lot_size: number("lot_size")
                    .filter(|lot| lot.is_integer())
                    .and_then(|lot| lot.to_u32())
                    .filter(|lot| *lot > 0),
                strike: number("strike_price"),
            }
        })
    }
}

/// The contracts of the nearest expiry, and their one lot size.
fn nearest(contracts: Vec<Contract>) -> Result<(Date, u32, Vec<Contract>), ReadError> {
    let expiry = contracts
        .iter()
        .map(|contract| contract.expiry)
        .min()
        .ok_or(ReadError::Unreadable)?;
    let kept: Vec<Contract> = contracts
        .into_iter()
        .filter(|contract| contract.expiry == expiry)
        .collect();
    let lot = kept[0].lot_size.ok_or(ReadError::Unreadable)?;
    if kept.iter().any(|contract| contract.lot_size != Some(lot)) {
        return Err(ReadError::Unreadable);
    }
    Ok((expiry, lot, kept))
}

fn options(contracts: Vec<Contract>) -> Result<OptionExpiry, ReadError> {
    let (expiry, lot_size, kept) = nearest(contracts)?;
    let mut places = BTreeMap::new();
    for contract in kept {
        let kind = if contract.kind == "CE" { "CE" } else { "PE" };
        let Some(strike) = contract
            .strike
            .filter(|strike| strike.is_integer() && *strike > Decimal::ZERO)
        else {
            continue;
        };
        let old = places.insert((strike, kind), contract.key.clone());
        if old.is_some_and(|old| old != contract.key) {
            return Err(ReadError::Unreadable);
        }
    }
    Ok(OptionExpiry {
        expiry: expiry.to_string(),
        lot_size,
        contracts: places
            .into_iter()
            .map(|((strike, kind), instrument_key)| OptionContract {
                strike: strike.normalize().to_string(),
                kind,
                instrument_key,
            })
            .collect(),
    })
}

fn future(contracts: Vec<Contract>) -> Result<FutureContract, ReadError> {
    let (expiry, lot_size, kept) = nearest(contracts)?;
    if kept.iter().any(|contract| contract.key != kept[0].key) {
        return Err(ReadError::Unreadable);
    }
    Ok(FutureContract {
        instrument_key: kept[0].key.clone(),
        expiry: expiry.to_string(),
        lot_size,
    })
}

fn rows(answer: &Value) -> Result<impl Iterator<Item = &Map<String, Value>>, ReadError> {
    mapping::rows(answer)
        .map(|rows| rows.iter().filter_map(Value::as_object))
        .map_err(|_| ReadError::Unreadable)
}

impl UpstoxAccount {
    /// Every page of the search for the index's futures.
    async fn futures(
        &self,
        session: &BrokerSession,
        name: &str,
        index: &str,
        today: Date,
    ) -> Result<Vec<Contract>, ReadError> {
        let mut found = Vec::new();
        let mut seen = 0;
        for page in 1..=MOST_PAGES {
            let query = vec![
                ("query", name.to_owned()),
                ("exchanges", "NSE".to_owned()),
                ("segments", "FO".to_owned()),
                ("instrument_types", "FUT".to_owned()),
                ("page_number", page.to_string()),
                ("records", PAGE_ROWS.to_string()),
            ];
            let answer = self.ask(&session.token, SEARCH_PATH, query).await?;
            let count = |name: &str| {
                answer
                    .pointer(&format!("/meta_data/page/{name}"))
                    .and_then(Value::as_u64)
                    .ok_or(ReadError::Unreadable)
            };
            if count("page_number")? != page {
                return Err(ReadError::Unreadable);
            }
            for row in rows(&answer)? {
                seen += 1;
                found.extend(
                    Contract::read(row, index, today).filter(|contract| contract.kind == "FUT"),
                );
            }
            if page >= count("total_pages")? {
                return if seen == count("total_records")? {
                    Ok(found)
                } else {
                    Err(ReadError::Unreadable)
                };
            }
        }
        Err(ReadError::Unreadable)
    }
}

impl MarketReads for UpstoxAccount {
    fn index_contracts<'a>(
        &'a self,
        session: &'a BrokerSession,
        underlying: &'a str,
        today: Date,
    ) -> Call<'a, IndexContracts, ReadError> {
        Box::pin(async move {
            let (name, index) = INDICES
                .iter()
                .find(|(name, _)| *name == underlying)
                .ok_or(ReadError::Unsupported)?;
            let query = vec![("instrument_key", (*index).to_owned())];
            let answer = self.ask(&session.token, OPTIONS_PATH, query).await?;
            let listed = rows(&answer)?
                .filter_map(|row| Contract::read(row, index, today))
                .filter(|contract| matches!(contract.kind.as_str(), "CE" | "PE"))
                .collect();
            let options = options(listed)?;
            let future = future(self.futures(session, name, index, today).await?)?;
            Ok(IndexContracts {
                underlying: (*name).to_owned(),
                index: InstrumentKey {
                    instrument_key: (*index).to_owned(),
                },
                future,
                options,
            })
        })
    }
}
