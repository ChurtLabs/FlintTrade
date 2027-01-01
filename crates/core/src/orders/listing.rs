//! Each contract's lot size, freeze and price step, from the broker's daily
//! contract file.
//!
//! [`ContractListing::from_upstox`] reads Upstox's instrument file for one
//! exchange (`NSE.json`, `BSE.json`, `MCX.json`) and keeps the lot size and the quantity
//! freeze of every equity and index future and option in it. An order's
//! quantity is checked against these terms and never against a lot size or a
//! freeze the order itself names.
//!
//! [`ContractListing::from_zerodha`], [`ContractListing::from_tradesmart`],
//! [`ContractListing::from_dhan`], [`ContractListing::from_groww`],
//! [`ContractListing::from_indmoney`] and [`ContractListing::from_kotakneo`]
//! read Zerodha's, TradeSmart's, Dhan's, Groww's, INDmoney's and Kotak Neo's,
//! for the names their orders and positions carry.
//!
//! Whether the file, or an order at a broker, counts a commodity or a
//! currency contract in lots or in units is not proven. So a currency
//! contract is left out, and an MCX one from Upstox's file (`MCX.json`) has
//! its lot and its price step from FlintTrade's own table
//! ([`crate::instrument::commodity`]) and no freeze. Those terms are for
//! Practice: an order in one still goes to no broker.
//!
//! Everything unclear is unknown: a contract the file does not list, one
//! listed twice with different terms, and a month's spelling
//! (`NIFTYDEC2626000CE`) whose contracts of that month differ.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::str::FromStr;

use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::Value;
use time::{Date, OffsetDateTime, UtcOffset};

use crate::brokers::dhan::{from_dhan_master_exchange, to_dhan_exchange};
use crate::brokers::indmoney::{to_indmoney_exchange, to_indmoney_scrip_code};
use crate::brokers::kotakneo::{to_kotakneo_exchange, to_kotakneo_token};
use crate::codes::Exchange;
use crate::instrument::commodity::{Commodity, commodity, in_tables};
use crate::instrument::symbol::{
    ContractExpiry, ContractSymbol, format_contract, normalise_symbol,
    parse_contract as parse_symbol,
};
use crate::instrument::{InstrumentKind, SymbolStyle};

/// India's offset from UTC.
const IST: UtcOffset = time::macros::offset!(+5:30);

/// The units in one lot of a contract, and its freeze.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContractTerms {
    /// Units in one lot.
    pub lot_size: u64,
    /// The most units one order may carry, when the file gives it.
    pub freeze: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    exchange: Exchange,
    underlying: String,
    kind: InstrumentKind,
    strike: Option<Decimal>,
    expiry: Date,
}

/// Why a contract file was refused whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListingFault {
    /// It is not the JSON the broker publishes.
    Unreadable,
    /// It lists no future or option.
    NoContracts,
}

impl ListingFault {
    /// A stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Unreadable => "unreadable",
            Self::NoContracts => "no_contracts",
        }
    }
}

/// The contracts one file lists, by exchange, underlying, kind, strike and
/// expiry, and the broker's key and the price step of each contract and share.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ContractListing {
    /// `None` marks a contract listed twice with different terms.
    contracts: HashMap<Key, Option<ContractTerms>>,
    /// The broker's key for each underlying's own price, by exchange and
    /// name; `None` for one the file gives two of.
    underlyings: HashMap<(Exchange, String), Option<String>>,
    /// The broker's key of each contract and share. `None` marks one listed
    /// under two keys.
    keys: HashMap<Listed, Option<String>>,
    /// The step in rupees that prices of each contract and share move in.
    /// `None` marks one listed with two.
    steps: HashMap<Listed, Option<Decimal>>,
    /// The same as `keys`, the other way. `None` marks a key on two
    /// instruments.
    names: HashMap<String, Option<Listed>>,
    /// What an order calls the instrument under a key, for a broker whose
    /// orders take another name. `None` marks a key with two.
    traded: HashMap<String, Option<String>>,
    /// The number a price feed calls the instrument under a key, for a broker
    /// whose feed takes another name. `None` marks a key with two.
    feeds: HashMap<String, Option<String>>,
}

/// A contract, or a share by its exchange and symbol.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Listed {
    Contract(Key),
    Share(Exchange, String),
}

/// One row, with only the fields read here. Each is read on its own, so a row
/// with one of the wrong type is left out without losing the file.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Row {
    segment: Value,
    instrument_type: Value,
    underlying_symbol: Value,
    underlying_key: Value,
    expiry: Value,
    strike_price: Value,
    lot_size: Value,
    freeze_quantity: Value,
    tick_size: Value,
    instrument_key: Value,
    trading_symbol: Value,
}

/// A positive number, exactly as the file writes it.
fn positive(value: &Value) -> Option<Decimal> {
    let Value::Number(number) = value else {
        return None;
    };
    let text = number.to_string();
    Decimal::from_str(&text)
        .or_else(|_| Decimal::from_scientific(&text))
        .ok()
        .filter(|value| *value > Decimal::ZERO)
}

/// A positive whole number.
fn whole(value: &Value) -> Option<u64> {
    let value = positive(value)?;
    value
        .fract()
        .is_zero()
        .then(|| u64::try_from(value).ok())
        .flatten()
}

fn expiry_date(value: &Value) -> Option<Date> {
    let millis = value.as_i64()?;
    OffsetDateTime::from_unix_timestamp(millis.div_euclid(1_000))
        .ok()
        .map(|at| at.to_offset(IST).date())
}

impl Row {
    /// Whether it is in the series ordinary shares trade in.
    fn is_ordinary(&self) -> bool {
        self.instrument_type.as_str() == Some("EQ")
    }

    /// A share, by the symbol it trades under.
    fn share(&self) -> Option<Listed> {
        let exchange = match self.segment.as_str()? {
            "NSE_EQ" => Exchange::Nse,
            "BSE_EQ" => Exchange::Bse,
            _ => return None,
        };
        let symbol = normalise_symbol(self.trading_symbol.as_str()?);
        (!symbol.is_empty()).then_some(Listed::Share(exchange, symbol))
    }

    fn contract(&self) -> Option<(Key, ContractTerms)> {
        let exchange = match self.segment.as_str()? {
            "NSE_FO" => Exchange::Nfo,
            "BSE_FO" => Exchange::Bfo,
            "MCX_FO" => Exchange::Mcx,
            "NCD_FO" => Exchange::Cds,
            _ => return None,
        };
        let kind = match self.instrument_type.as_str()? {
            "FUT" => InstrumentKind::Future,
            "CE" => InstrumentKind::Call,
            "PE" => InstrumentKind::Put,
            _ => return None,
        };
        let strike = if kind == InstrumentKind::Future {
            None
        } else {
            Some(positive(&self.strike_price)?.normalize())
        };
        let underlying = normalise_symbol(self.underlying_symbol.as_str()?);
        if underlying.is_empty() {
            return None;
        }
        let terms = if in_tables(exchange.code()) {
            let one = commodity(&underlying).filter(|one| one.exchange == exchange)?;
            ContractTerms {
                lot_size: one.price_units.into(),
                freeze: None,
            }
        } else {
            ContractTerms {
                lot_size: whole(&self.lot_size)?,
                freeze: whole(&self.freeze_quantity),
            }
        };
        Some((
            Key {
                exchange,
                underlying,
                kind,
                strike,
                expiry: expiry_date(&self.expiry)?,
            },
            terms,
        ))
    }
}

/// The columns read of Kite's file, by its heading.
const KITE_COLUMNS: [&str; 8] = [
    "exchange",
    "segment",
    "tradingsymbol",
    "name",
    "expiry",
    "strike",
    "instrument_type",
    "lot_size",
];

/// The columns of Kite's file that say what its price feed calls a row.
const KITE_FEED: [&str; 3] = ["exchange", "tradingsymbol", "instrument_token"];
/// The same of Groww's.
const GROWW_FEED: [&str; 4] = ["exchange", "segment", "trading_symbol", "exchange_token"];

/// What a broker adds to the symbol of a share outside the main series:
/// traded for delivery only, or a small company's.
const OTHER_SERIES: [&str; 5] = ["-BE", "-BZ", "-SM", "-ST", "-SZ"];

/// The fields of one line of a comma-separated file. A quoted field may hold
/// commas, and `""` for a quote.
fn fields(line: &str) -> Vec<String> {
    let mut fields = vec![String::new()];
    let mut quoted = false;
    let mut letters = line.chars().peekable();
    while let Some(letter) = letters.next() {
        match letter {
            '"' if quoted && letters.peek() == Some(&'"') => {
                letters.next();
                if let Some(field) = fields.last_mut() {
                    field.push('"');
                }
            }
            '"' => quoted = !quoted,
            ',' if !quoted => fields.push(String::new()),
            letter => {
                if let Some(field) = fields.last_mut() {
                    field.push(letter);
                }
            }
        }
    }
    fields
}

/// One line of a file that keeps each figure in a column of its own: Kite's
/// or Groww's.
struct PlainRow {
    exchange: String,
    segment: String,
    symbol: String,
    name: String,
    expiry: String,
    strike: String,
    kind: String,
    lot: String,
}

impl PlainRow {
    fn key(&self) -> String {
        format!("{}:{}", self.exchange, self.symbol)
    }

    fn contract(&self, exchange: Exchange) -> Option<(Key, ContractTerms)> {
        let kind = match self.kind.as_str() {
            "FUT" => InstrumentKind::Future,
            "CE" => InstrumentKind::Call,
            "PE" => InstrumentKind::Put,
            _ => return None,
        };
        let strike = if kind == InstrumentKind::Future {
            None
        } else {
            let strike = Decimal::from_str(&self.strike).ok()?;
            Some(strike.normalize()).filter(|strike| *strike > Decimal::ZERO)
        };
        if kind != InstrumentKind::Future && strike.is_none() {
            return None;
        }
        let day = time::macros::format_description!("[year]-[month]-[day]");
        let underlying = normalise_symbol(&self.name);
        (!underlying.is_empty()).then_some((
            Key {
                exchange,
                underlying,
                kind,
                strike,
                expiry: Date::parse(&self.expiry, day).ok()?,
            },
            ContractTerms {
                lot_size: self.lot.parse().ok().filter(|lot| *lot > 0)?,
                freeze: None,
            },
        ))
    }
}

/// The `names` columns of each line of a file with a heading; `None` when
/// the heading has not got them all. A line with too few fields is left out.
fn columns<const N: usize>(
    csv: &[u8],
    names: [&str; N],
) -> Option<impl Iterator<Item = [String; N]>> {
    let mut lines = std::str::from_utf8(csv).ok()?.lines();
    let heading = fields(lines.next()?.trim_start_matches('\u{feff}'));
    let mut places = [0; N];
    for (place, name) in places.iter_mut().zip(names) {
        *place = heading.iter().position(|column| column.trim() == name)?;
    }
    Some(lines.filter_map(move |line| {
        let mut row = fields(line);
        let mut taken = [const { String::new() }; N];
        for (field, place) in taken.iter_mut().zip(places) {
            *field = std::mem::take(row.get_mut(place)?);
        }
        Some(taken)
    }))
}

/// The rows of Kite's file; `None` when it has not Kite's columns.
fn kite_rows(csv: &[u8]) -> Option<impl Iterator<Item = PlainRow>> {
    let rows = columns(csv, KITE_COLUMNS)?;
    Some(rows.map(
        |[exchange, segment, symbol, name, expiry, strike, kind, lot]| PlainRow {
            exchange,
            segment,
            symbol,
            name,
            expiry,
            strike,
            kind,
            lot,
        },
    ))
}

/// The columns every file of TradeSmart's has.
const TRADESMART_SHARES: [&str; 5] = ["Exchange", "Token", "Symbol", "TradingSymbol", "Instrument"];
/// The columns read of its futures and options.
const TRADESMART_CONTRACTS: [&str; 9] = [
    "Exchange",
    "Token",
    "Symbol",
    "TradingSymbol",
    "Instrument",
    "Expiry",
    "OptionType",
    "StrikePrice",
    "LotSize",
];

/// BSE's own codes for the indices it trades futures and options on.
const BSE_CODES: [(&str, &str); 4] = [
    ("BSXFUT", "SENSEX"),
    ("BSXOPT", "SENSEX"),
    ("BKXFUT", "BANKEX"),
    ("BKXOPT", "BANKEX"),
];

/// A day as TradeSmart writes it, `29-DEC-2026`.
fn tradesmart_day(text: &str) -> Option<Date> {
    let day =
        time::macros::format_description!("[day]-[month repr:short case_sensitive:false]-[year]");
    Date::parse(text.trim(), day).ok()
}

/// One line of TradeSmart's futures and options, and its trading symbol.
fn tradesmart_contract(
    exchange: Exchange,
    row: [String; 9],
) -> Option<(Key, ContractTerms, String, String)> {
    let [
        on,
        token,
        name,
        symbol,
        instrument,
        expiry,
        option,
        strike,
        lot,
    ] = row.map(|field| field.trim().to_owned());
    if on != exchange.code() {
        return None;
    }
    let kind = match (instrument.to_uppercase().as_str(), option.as_str()) {
        ("FUTIDX" | "FUTSTK", _) => InstrumentKind::Future,
        ("OPTIDX" | "OPTSTK", "CE") => InstrumentKind::Call,
        ("OPTIDX" | "OPTSTK", "PE") => InstrumentKind::Put,
        _ => return None,
    };
    let coded = BSE_CODES
        .iter()
        .find(|(code, _)| exchange == Exchange::Bfo && *code == name);
    let underlying = normalise_symbol(coded.map_or(name.as_str(), |(_, index)| index));
    // An index under a code FlintTrade does not know is not guessed at.
    if underlying.is_empty() || !symbol.starts_with(&underlying) {
        return None;
    }
    let strike = if kind == InstrumentKind::Future {
        None
    } else {
        let strike = Decimal::from_str(&strike).ok()?;
        Some(strike.normalize()).filter(|strike| *strike > Decimal::ZERO)
    };
    if kind != InstrumentKind::Future && strike.is_none() {
        return None;
    }
    let is_token = !token.is_empty() && token.bytes().all(|byte| byte.is_ascii_digit());
    is_token.then_some((
        Key {
            exchange,
            underlying,
            kind,
            strike,
            expiry: tradesmart_day(&expiry)?,
        },
        ContractTerms {
            lot_size: lot.parse().ok().filter(|lot| *lot > 0)?,
            freeze: None,
        },
        format!("{}|{token}", exchange.code()),
        symbol,
    ))
}

/// The columns read of Dhan's file.
const DHAN_COLUMNS: [&str; 11] = [
    "SEM_EXM_EXCH_ID",
    "SEM_SEGMENT",
    "SEM_SMST_SECURITY_ID",
    "SEM_INSTRUMENT_NAME",
    "SEM_TRADING_SYMBOL",
    "SEM_LOT_UNITS",
    "SEM_EXPIRY_DATE",
    "SEM_STRIKE_PRICE",
    "SEM_OPTION_TYPE",
    "SEM_EXCH_INSTRUMENT_TYPE",
    "SEM_SERIES",
];

/// One line of Dhan's file.
struct DhanRow {
    exchange: Exchange,
    id: String,
    instrument: String,
    symbol: String,
    lot: String,
    expiry: String,
    strike: String,
    option: String,
    /// `ES` for a share, `ETF`, or a bond's or fund's own.
    kind: String,
    series: String,
}

impl DhanRow {
    /// `None` for a row of an exchange Dhan's documents do not name, or with
    /// no security id.
    fn new(row: [String; 11]) -> Option<Self> {
        let [
            exchange,
            segment,
            id,
            instrument,
            symbol,
            lot,
            expiry,
            strike,
            option,
            kind,
            series,
        ] = row.map(|field| field.trim().to_owned());
        let is_id = !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit());
        is_id.then_some(Self {
            exchange: from_dhan_master_exchange(&exchange, &segment).ok()?,
            id,
            instrument,
            symbol,
            lot,
            expiry,
            strike,
            option,
            kind,
            series,
        })
    }

    fn key(&self) -> Option<String> {
        let segment = to_dhan_exchange(self.exchange).ok()?;
        Some(format!("{segment}|{}", self.id))
    }

    /// Dhan's symbol says the contract over again
    /// (`NIFTY-Dec2026-24500-CE`), and one that disagrees with its own row is
    /// left out.
    fn contract(&self) -> Option<(Key, ContractTerms)> {
        let kind = match (self.instrument.as_str(), self.option.as_str()) {
            ("FUTIDX" | "FUTSTK", _) => InstrumentKind::Future,
            ("OPTIDX" | "OPTSTK", "CE") => InstrumentKind::Call,
            ("OPTIDX" | "OPTSTK", "PE") => InstrumentKind::Put,
            _ => return None,
        };
        let above_zero = |text: &str| {
            let number = Decimal::from_str(text).ok()?;
            Some(number.normalize()).filter(|number| *number > Decimal::ZERO)
        };
        let (named, strike) = if kind == InstrumentKind::Future {
            (self.symbol.strip_suffix("-FUT")?, None)
        } else {
            let strike = above_zero(&self.strike)?;
            let named = self.symbol.strip_suffix(&self.option)?.strip_suffix('-')?;
            let (named, said) = named.rsplit_once('-')?;
            if above_zero(said) != Some(strike) {
                return None;
            }
            (named, Some(strike))
        };
        let day = time::macros::format_description!("[year]-[month]-[day]");
        let expiry = Date::parse(self.expiry.get(..10)?, day).ok()?;
        let month = time::macros::format_description!("-[month repr:short][year]");
        let underlying = named.strip_suffix(&expiry.format(month).ok()?)?;
        let underlying = normalise_symbol(underlying);
        let lot_size = above_zero(&self.lot).filter(|lot| lot.fract().is_zero())?;
        (!underlying.is_empty()).then_some((
            Key {
                exchange: self.exchange,
                underlying,
                kind,
                strike,
                expiry,
            },
            ContractTerms {
                lot_size: lot_size.try_into().ok()?,
                freeze: None,
            },
        ))
    }
}

/// The columns read of Groww's file: a line of [`PlainRow`], and its series.
const GROWW_COLUMNS: [&str; 9] = [
    "exchange",
    "segment",
    "trading_symbol",
    "underlying_symbol",
    "expiry_date",
    "strike_price",
    "instrument_type",
    "lot_size",
    "series",
];

/// The columns every file of INDmoney's has. In its indices' file the segment
/// is the index's name.
const INDMONEY_COLUMNS: [&str; 3] = ["EXCH", "SEGMENT", "SECURITY_ID"];
/// The columns read of its shares.
const INDMONEY_SHARES: [&str; 5] = ["EXCH", "SEGMENT", "SECURITY_ID", "TRADING_SYMBOL", "SERIES"];
/// The columns read of its futures and options.
const INDMONEY_CONTRACTS: [&str; 10] = [
    "EXCH",
    "SEGMENT",
    "SECURITY_ID",
    "INSTRUMENT_NAME",
    "TRADING_SYMBOL",
    "SYMBOL_NAME",
    "EXPIRY_DATE",
    "STRIKE_PRICE",
    "OPTION_TYPE",
    "LOT_UNITS",
];

/// The day a contract of INDmoney's ends. Its documents say only that this is
/// as the exchange writes it, so each way that can be read in one way only is
/// taken, and with strokes the way its other files and its positions have it,
/// `12/29/2026 14:30`.
///
/// # Errors
///
/// [`ListingFault::Unreadable`] for strokes that are not month first: the
/// whole file may then be day first, and its other days be taken wrongly.
fn indmoney_day(text: &str) -> Result<Option<Date>, ListingFault> {
    use time::macros::format_description as as_in;
    let day = text.split([' ', 'T']).next().unwrap_or_default();
    if day.contains('/') {
        let strokes = as_in!("[month]/[day]/[year]");
        let day = Date::parse(day, strokes).map_err(|_| ListingFault::Unreadable)?;
        return Ok(Some(day));
    }
    let named = as_in!("[day]-[month repr:short case_sensitive:false]-[year]");
    let joined = as_in!("[day][month repr:short case_sensitive:false][year]");
    let day = Date::parse(day, as_in!("[year]-[month]-[day]"))
        .or_else(|_| Date::parse(day, named))
        .or_else(|_| Date::parse(day, joined));
    Ok(day.ok())
}

/// One line of INDmoney's futures and options, and its key; `None` for one
/// that is not `exchange`'s, or whose symbol disagrees with its own row.
fn indmoney_contract(
    exchange: Exchange,
    row: [String; 10],
) -> Result<Option<(Key, ContractTerms, String)>, ListingFault> {
    let [
        on,
        segment,
        id,
        instrument,
        symbol,
        name,
        expiry,
        strike,
        option,
        lot,
    ] = row.map(|field| field.trim().to_owned());
    if segment != "FNO" || Some((on.as_str(), "DERIVATIVE")) != to_indmoney_exchange(exchange).ok()
    {
        return Ok(None);
    }
    let Some(expiry) = indmoney_day(&expiry)? else {
        return Ok(None);
    };
    let read = || {
        let kind = match option.as_str() {
            "CE" => InstrumentKind::Call,
            "PE" => InstrumentKind::Put,
            _ if instrument.to_uppercase().starts_with("FUT") => InstrumentKind::Future,
            _ => return None,
        };
        let above_zero = |text: &str| {
            let number = Decimal::from_str(text).ok()?;
            Some(number.normalize()).filter(|number| *number > Decimal::ZERO)
        };
        let strike = match kind {
            InstrumentKind::Future => None,
            _ => Some(above_zero(&strike)?),
        };
        // It may be written `NIFTY26DEC24500CE` or `NIFTY 29 Dec 24500 CE`.
        let said = symbol.replace([' ', '-'], "").to_uppercase();
        let named = name.replace([' ', '-'], "").to_uppercase();
        let end = strike.map(|strike| format!("{strike}{option}"));
        if !said.starts_with(&named) || !said.ends_with(end.as_deref().unwrap_or("")) {
            return None;
        }
        let underlying = normalise_symbol(&name);
        let lot_size = above_zero(&lot).filter(|lot| lot.fract().is_zero())?;
        (!underlying.is_empty()).then_some((
            Key {
                exchange,
                underlying,
                kind,
                strike,
                expiry,
            },
            ContractTerms {
                lot_size: lot_size.try_into().ok()?,
                freeze: None,
            },
            to_indmoney_scrip_code(exchange, &id).ok()?,
        ))
    };
    Ok(read())
}

/// The columns read of Kotak Neo's shares.
const KOTAKNEO_SHARES: [&str; 4] = ["pExchSeg", "pSymbol", "pTrdSymbol", "pGroup"];
/// The columns read of its futures and options. The strike's heading ends in
/// a semicolon.
const KOTAKNEO_CONTRACTS: [&str; 8] = [
    "pExchSeg",
    "pSymbol",
    "pTrdSymbol",
    "pSymbolName",
    "pOptionType",
    "lExpiryDate",
    "dStrikePrice;",
    "lLotSize",
];
/// The indices Kotak Neo documents a name for: it prices one by its name, and
/// lists none in its files.
const KOTAKNEO_INDICES: [(Exchange, &str); 4] = [
    (Exchange::Nse, "Nifty 50"),
    (Exchange::Nse, "Nifty Bank"),
    (Exchange::Bse, "SENSEX"),
    (Exchange::Bse, "BANKEX"),
];
/// What Kotak Neo's own documents add to an expiry on NSE, which it counts
/// from about 1980.
const FROM_1980: i64 = 315_511_200;

/// The day a contract of Kotak Neo's ends: of the two ways its seconds can be
/// read, the one in the year its symbol says, which are ten years apart.
fn kotakneo_day(seconds: &str, year: i32) -> Option<Date> {
    let seconds: i64 = seconds.parse().ok()?;
    let india = UtcOffset::from_hms(5, 30, 0).ok()?;
    [0, FROM_1980].into_iter().find_map(|more| {
        let at = OffsetDateTime::from_unix_timestamp(seconds.checked_add(more)?).ok()?;
        let day = at.to_offset(india).date();
        (day.year() == year).then_some(day)
    })
}

/// One line of Kotak Neo's futures and options, its key and its trading
/// symbol; `None` for one that is not `exchange`'s, or whose symbol disagrees
/// with its own row.
fn kotakneo_contract(
    exchange: Exchange,
    row: [String; 8],
) -> Option<(Key, ContractTerms, String, String)> {
    let [segment, token, symbol, name, option, expiry, strike, lot] =
        row.map(|field| field.trim().to_owned());
    if segment != to_kotakneo_exchange(exchange).ok()? {
        return None;
    }
    let kind = match option.as_str() {
        "CE" => InstrumentKind::Call,
        "PE" => InstrumentKind::Put,
        _ if symbol.ends_with("FUT") => InstrumentKind::Future,
        _ => return None,
    };
    // It is given in hundredths.
    let strike = match kind {
        InstrumentKind::Future => None,
        _ => Some(
            Decimal::from_str(&strike)
                .ok()?
                .checked_div(Decimal::ONE_HUNDRED)
                .filter(|strike| *strike > Decimal::ZERO)?
                .normalize(),
        ),
    };
    // `NIFTY26DEC26000CE`: the name, the year, the day in one of two ways,
    // and the strike.
    let said = symbol.strip_prefix(&name)?;
    let year: i32 = said.get(..2)?.parse().ok()?;
    let end = strike.map(|strike| format!("{strike}{option}"));
    if !said.ends_with(end.as_deref().unwrap_or("")) {
        return None;
    }
    let underlying = normalise_symbol(&name);
    (!underlying.is_empty()).then_some((
        Key {
            exchange,
            underlying,
            kind,
            strike,
            expiry: kotakneo_day(&expiry, 2_000 + year)?,
        },
        ContractTerms {
            lot_size: lot.parse().ok().filter(|lot| *lot > 0)?,
            freeze: None,
        },
        format!("{segment}|{}", to_kotakneo_token(&token).ok()?),
        symbol,
    ))
}

/// Keeps `value` for `key`, or `None` once it has had two values.
fn once<K: Eq + std::hash::Hash, V: PartialEq>(map: &mut HashMap<K, Option<V>>, key: K, value: V) {
    match map.entry(key) {
        Entry::Vacant(slot) => {
            slot.insert(Some(value));
        }
        Entry::Occupied(mut slot) => {
            if slot.get().as_ref() != Some(&value) {
                slot.insert(None);
            }
        }
    }
}

/// The contract or share FlintTrade spells `symbol` on `exchange`.
fn listed(exchange: &str, symbol: &str) -> Option<Listed> {
    let exchange = Exchange::from_code(exchange).ok()?;
    if matches!(exchange, Exchange::Nse | Exchange::Bse) {
        return Some(Listed::Share(exchange, normalise_symbol(symbol)));
    }
    let contract = parse_symbol(SymbolStyle::Canonical, symbol)?;
    let ContractExpiry::Date(expiry) = contract.expiry else {
        return None;
    };
    Some(Listed::Contract(Key {
        exchange,
        underlying: normalise_symbol(&contract.underlying),
        kind: contract.kind,
        strike: contract.strike.map(|strike| strike.normalize()),
        expiry,
    }))
}

impl ContractListing {
    /// Reads Upstox's instrument file for one exchange: a JSON array with
    /// one object per instrument. Rows that are not equity or index futures
    /// and options, and rows with no readable lot size, expiry or strike,
    /// are left out.
    ///
    /// # Errors
    ///
    /// [`ListingFault`]; nothing of a refused file is kept.
    pub fn from_upstox(json: &[u8]) -> Result<Self, ListingFault> {
        let rows: Vec<Row> = serde_json::from_slice(json).map_err(|_| ListingFault::Unreadable)?;
        let mut listing = Self::default();
        // A warrant or a partly paid share can carry its share's own symbol,
        // which then names the share.
        let shares: HashSet<Listed> = rows
            .iter()
            .filter(|row| row.is_ordinary())
            .filter_map(Row::share)
            .collect();
        for row in &rows {
            let contract = row.contract();
            let listed = match &contract {
                Some((key, _)) => Some(Listed::Contract(key.clone())),
                None => row
                    .share()
                    .filter(|share| row.is_ordinary() || !shares.contains(share)),
            };
            let step = match &contract {
                // The file's unit is not proven here.
                Some((key, _)) if in_tables(key.exchange.code()) => commodity(&key.underlying)
                    .filter(|one| {
                        key.kind == InstrumentKind::Future || one.exchange == Exchange::Cds
                    })
                    .map(Commodity::price_step),
                // The file gives it in paise.
                _ => positive(&row.tick_size).map(|paise| paise / Decimal::ONE_HUNDRED),
            };
            if let (Some(listed), Some(step)) = (&listed, step) {
                once(&mut listing.steps, listed.clone(), step);
            }
            let key = row.instrument_key.as_str().filter(|key| !key.is_empty());
            if let (Some(listed), Some(key)) = (listed, key) {
                listing.name(listed, key);
            }
            let Some((key, terms)) = contract else {
                continue;
            };
            if let Some(price) = row.underlying_key.as_str().filter(|key| !key.is_empty()) {
                let name = (key.exchange, key.underlying.clone());
                once(&mut listing.underlyings, name, price.to_owned());
            }
            once(&mut listing.contracts, key, terms);
        }
        listing.some()
    }

    /// Reads Zerodha's instrument file, which holds every exchange in one, for
    /// the shares, futures and options of `exchange` (NSE or BSE). A key is
    /// Kite's exchange and symbol, `NFO:NIFTY26DECFUT`. The file gives no
    /// freeze.
    ///
    /// # Errors
    ///
    /// [`ListingFault`]; nothing of a refused file is kept.
    pub fn from_zerodha(exchange: Exchange, csv: &[u8]) -> Result<Self, ListingFault> {
        let derivatives = match exchange {
            Exchange::Nse => Exchange::Nfo,
            Exchange::Bse => Exchange::Bfo,
            _ => return Err(ListingFault::NoContracts),
        };
        let (futures, options) = (
            format!("{}-FUT", derivatives.code()),
            format!("{}-OPT", derivatives.code()),
        );
        let mut listing = Self::default();
        let mut series = Vec::new();
        for row in kite_rows(csv).ok_or(ListingFault::Unreadable)? {
            if row.exchange == exchange.code() && row.segment == "INDICES" {
                let name = (derivatives, normalise_symbol(&row.symbol));
                once(&mut listing.underlyings, name, row.key());
            } else if row.exchange == exchange.code() && row.segment == exchange.code() {
                let cut = OTHER_SERIES
                    .iter()
                    .find_map(|series| row.symbol.strip_suffix(series));
                if let Some(plain) = cut {
                    series.push((normalise_symbol(plain), row.key(), row.symbol));
                } else if !row.symbol.is_empty() {
                    let share = Listed::Share(exchange, normalise_symbol(&row.symbol));
                    listing.name(share, &row.key());
                }
            } else if (row.segment == futures || row.segment == options)
                && let Some((key, terms)) = row.contract(derivatives)
            {
                listing.name(Listed::Contract(key.clone()), &row.key());
                once(&mut listing.contracts, key, terms);
            }
        }
        for [on, symbol, number] in columns(csv, KITE_FEED).into_iter().flatten() {
            if on == exchange.code() || on == derivatives.code() {
                listing.feeds_as(format!("{on}:{symbol}"), number);
            }
        }
        listing.name_series(exchange, series);
        listing.stocks_price_their_own(exchange, derivatives);
        listing.some()
    }

    /// Reads TradeSmart's symbol files of `exchange` (NSE or BSE): its
    /// `shares`, and the futures and options on them in `contracts`. A key is
    /// TradeSmart's exchange and token, `NFO|43210`; an order takes the
    /// trading symbol instead ([`Self::trading_symbol`]). The files give no
    /// freeze.
    ///
    /// # Errors
    ///
    /// [`ListingFault`]; nothing of a refused file is kept.
    pub fn from_tradesmart(
        exchange: Exchange,
        shares: &[u8],
        contracts: &[u8],
    ) -> Result<Self, ListingFault> {
        let derivatives = match exchange {
            Exchange::Nse => Exchange::Nfo,
            Exchange::Bse => Exchange::Bfo,
            _ => return Err(ListingFault::NoContracts),
        };
        let mut listing = Self::default();
        let mut series = Vec::new();
        let rows = columns(shares, TRADESMART_SHARES).ok_or(ListingFault::Unreadable)?;
        for row in rows {
            let [on, token, name, symbol, instrument] = row.map(|field| field.trim().to_owned());
            if on != exchange.code()
                || symbol.is_empty()
                || token.is_empty()
                || !token.bytes().all(|b| b.is_ascii_digit())
            {
                continue;
            }
            let key = format!("{}|{token}", exchange.code());
            if instrument.eq_ignore_ascii_case("INDEX") {
                let name = (derivatives, normalise_symbol(&name));
                once(&mut listing.underlyings, name, key);
                continue;
            }
            // On NSE every share says its series; BSE has none.
            let main = match exchange {
                Exchange::Nse => symbol.strip_suffix("-EQ"),
                _ => Some(symbol.as_str()),
            };
            let other = OTHER_SERIES
                .iter()
                .find_map(|series| symbol.strip_suffix(series));
            once(&mut listing.traded, key.clone(), symbol.clone());
            if let Some(main) = main {
                listing.name(Listed::Share(exchange, normalise_symbol(main)), &key);
            } else if let Some(plain) = other {
                series.push((normalise_symbol(plain), key, symbol));
            }
        }
        listing.name_series(exchange, series);
        let rows = columns(contracts, TRADESMART_CONTRACTS).ok_or(ListingFault::Unreadable)?;
        for (contract, terms, key, symbol) in
            rows.filter_map(|row| tradesmart_contract(derivatives, row))
        {
            once(&mut listing.traded, key.clone(), symbol);
            listing.name(Listed::Contract(contract.clone()), &key);
            once(&mut listing.contracts, contract, terms);
        }
        listing.stocks_price_their_own(exchange, derivatives);
        listing.some()
    }

    /// Reads Dhan's compact instrument file, which holds every exchange in
    /// one, for the shares, futures and options of `exchange` (NSE or BSE). A
    /// key is Dhan's segment and security id, `NSE_FNO|43210`. The file gives
    /// no freeze.
    ///
    /// Bonds and rights carry their company's symbol in it, so only what the
    /// row calls a share or an exchange-traded fund is one.
    ///
    /// # Errors
    ///
    /// [`ListingFault`]; nothing of a refused file is kept.
    pub fn from_dhan(exchange: Exchange, csv: &[u8]) -> Result<Self, ListingFault> {
        let (index, derivatives) = match exchange {
            Exchange::Nse => (Exchange::NseIndex, Exchange::Nfo),
            Exchange::Bse => (Exchange::BseIndex, Exchange::Bfo),
            _ => return Err(ListingFault::NoContracts),
        };
        let mut listing = Self::default();
        let mut series = Vec::new();
        let rows = columns(csv, DHAN_COLUMNS).ok_or(ListingFault::Unreadable)?;
        for row in rows.filter_map(DhanRow::new) {
            let Some(key) = row.key().filter(|_| !row.symbol.is_empty()) else {
                continue;
            };
            if row.exchange == index {
                let name = (derivatives, normalise_symbol(&row.symbol));
                once(&mut listing.underlyings, name, key);
            } else if row.exchange == exchange {
                if row.instrument != "EQUITY" || !matches!(row.kind.as_str(), "ES" | "ETF") {
                    continue;
                }
                let other = OTHER_SERIES
                    .iter()
                    .find(|other| other.strip_prefix('-') == Some(row.series.as_str()));
                // BSE's series are groups of shares, not other listings.
                if exchange == Exchange::Bse || row.series == "EQ" {
                    let share = Listed::Share(exchange, normalise_symbol(&row.symbol));
                    listing.name(share, &key);
                } else if let Some(other) = other {
                    let plain = row.symbol.strip_suffix(other).unwrap_or(&row.symbol);
                    let whole = format!("{plain}{other}");
                    series.push((normalise_symbol(plain), key, whole));
                }
            } else if row.exchange == derivatives
                && let Some((contract, terms)) = row.contract()
            {
                listing.name(Listed::Contract(contract.clone()), &key);
                once(&mut listing.contracts, contract, terms);
            }
        }
        listing.name_series(exchange, series);
        listing.stocks_price_their_own(exchange, derivatives);
        listing.some()
    }

    /// Reads Groww's instrument file, which holds every exchange in one, for
    /// the shares, futures and options of `exchange` (NSE or BSE). A key is
    /// Groww's exchange, segment and trading symbol,
    /// `NSE_FNO|NIFTY26DEC26000CE`, the names its books use. The freeze it
    /// gives is not read: the exchange's own stands for every broker.
    ///
    /// # Errors
    ///
    /// [`ListingFault`]; nothing of a refused file is kept.
    pub fn from_groww(exchange: Exchange, csv: &[u8]) -> Result<Self, ListingFault> {
        let derivatives = match exchange {
            Exchange::Nse => Exchange::Nfo,
            Exchange::Bse => Exchange::Bfo,
            _ => return Err(ListingFault::NoContracts),
        };
        let mut listing = Self::default();
        let mut series = Vec::new();
        for row in columns(csv, GROWW_COLUMNS).ok_or(ListingFault::Unreadable)? {
            let [on, segment, symbol, name, expiry, strike, kind, lot, of] =
                row.map(|field| field.trim().to_owned());
            if on != exchange.code() || symbol.is_empty() {
                continue;
            }
            let key = format!("{on}_{segment}|{symbol}");
            match (segment.as_str(), kind.as_str()) {
                ("CASH", "IDX") => {
                    let name = (derivatives, normalise_symbol(&symbol));
                    once(&mut listing.underlyings, name, key);
                }
                ("CASH", "EQ") => {
                    let other = OTHER_SERIES
                        .iter()
                        .find(|other| other.strip_prefix('-') == Some(of.as_str()));
                    // BSE's series are groups of shares, not other listings.
                    if exchange == Exchange::Bse || of == "EQ" {
                        let share = Listed::Share(exchange, normalise_symbol(&symbol));
                        listing.name(share, &key);
                    } else if let Some(other) = other {
                        let plain = symbol.strip_suffix(other).unwrap_or(&symbol);
                        let whole = format!("{plain}{other}");
                        series.push((normalise_symbol(plain), key, whole));
                    }
                }
                ("FNO", _) => {
                    let row = PlainRow {
                        exchange: on,
                        segment,
                        symbol,
                        name,
                        expiry,
                        strike,
                        kind,
                        lot,
                    };
                    let Some((contract, terms)) = row.contract(derivatives) else {
                        continue;
                    };
                    // One whose symbol says another strike or kind is not
                    // guessed at.
                    let strike = contract.strike.map(|strike| strike.to_string());
                    let end = format!("{}{}", strike.unwrap_or_default(), row.kind);
                    if row.symbol.starts_with(&row.name) && row.symbol.ends_with(&end) {
                        listing.name(Listed::Contract(contract.clone()), &key);
                        once(&mut listing.contracts, contract, terms);
                    }
                }
                _ => {}
            }
        }
        for [on, segment, symbol, number] in columns(csv, GROWW_FEED).into_iter().flatten() {
            if on == exchange.code() {
                listing.feeds_as(format!("{on}_{segment}|{symbol}"), number);
            }
        }
        listing.name_series(exchange, series);
        listing.stocks_price_their_own(exchange, derivatives);
        listing.some()
    }

    /// Reads INDmoney's instrument files, its `equity`, `fno` and `index`
    /// ones, for the shares, futures and options of `exchange` (NSE or BSE).
    /// A key is INDmoney's scrip code, `NFO_43210`. The freeze it gives is not
    /// read: the exchange's own stands for every broker.
    ///
    /// # Errors
    ///
    /// [`ListingFault`]; nothing of refused files is kept.
    pub fn from_indmoney(
        exchange: Exchange,
        shares: &[u8],
        contracts: &[u8],
        indices: &[u8],
    ) -> Result<Self, ListingFault> {
        let (index, derivatives) = match exchange {
            Exchange::Nse => (Exchange::NseIndex, Exchange::Nfo),
            Exchange::Bse => (Exchange::BseIndex, Exchange::Bfo),
            _ => return Err(ListingFault::NoContracts),
        };
        let mut listing = Self::default();
        for row in columns(indices, INDMONEY_COLUMNS).ok_or(ListingFault::Unreadable)? {
            let [on, name, id] = row.map(|field| field.trim().to_owned());
            if on == exchange.code()
                && !name.is_empty()
                && let Ok(key) = to_indmoney_scrip_code(index, &id)
            {
                let name = (derivatives, normalise_symbol(&name));
                once(&mut listing.underlyings, name, key);
            }
        }
        let mut found = Vec::new();
        for row in columns(shares, INDMONEY_SHARES).ok_or(ListingFault::Unreadable)? {
            let [on, segment, id, symbol, of] = row.map(|field| field.trim().to_owned());
            if on == exchange.code()
                && segment == "E"
                && !symbol.is_empty()
                && let Ok(key) = to_indmoney_scrip_code(exchange, &id)
            {
                found.push((key, symbol, of));
            }
        }
        listing.name_shares(exchange, found);
        for row in columns(contracts, INDMONEY_CONTRACTS).ok_or(ListingFault::Unreadable)? {
            if let Some((contract, terms, key)) = indmoney_contract(derivatives, row)? {
                listing.name(Listed::Contract(contract.clone()), &key);
                once(&mut listing.contracts, contract, terms);
            }
        }
        listing.stocks_price_their_own(exchange, derivatives);
        listing.some()
    }

    /// Reads Kotak Neo's instrument files of `exchange` (NSE or BSE): its
    /// `shares`, and the futures and options on them in `contracts`. A key is
    /// Kotak's segment and token, `nse_fo|43210`; an order takes the trading
    /// symbol instead ([`Self::trading_symbol`]). The freeze it gives is not
    /// read: the exchange's own stands for every broker.
    ///
    /// # Errors
    ///
    /// [`ListingFault`]; nothing of refused files is kept.
    pub fn from_kotakneo(
        exchange: Exchange,
        shares: &[u8],
        contracts: &[u8],
    ) -> Result<Self, ListingFault> {
        let (segment, derivatives) = match exchange {
            Exchange::Nse => ("nse_cm", Exchange::Nfo),
            Exchange::Bse => ("bse_cm", Exchange::Bfo),
            _ => return Err(ListingFault::NoContracts),
        };
        let mut listing = Self::default();
        for (_, index) in KOTAKNEO_INDICES.iter().filter(|(on, _)| *on == exchange) {
            let name = (derivatives, normalise_symbol(index));
            once(&mut listing.underlyings, name, format!("{segment}|{index}"));
        }
        let mut found = Vec::new();
        for row in columns(shares, KOTAKNEO_SHARES).ok_or(ListingFault::Unreadable)? {
            let [on, token, symbol, of] = row.map(|field| field.trim().to_owned());
            if on == segment
                && !symbol.is_empty()
                && let Ok(token) = to_kotakneo_token(&token)
            {
                let key = format!("{segment}|{token}");
                once(&mut listing.traded, key.clone(), symbol.clone());
                found.push((key, symbol, of));
            }
        }
        listing.name_shares(exchange, found);
        let rows = columns(contracts, KOTAKNEO_CONTRACTS).ok_or(ListingFault::Unreadable)?;
        for (contract, terms, key, symbol) in
            rows.filter_map(|row| kotakneo_contract(derivatives, row))
        {
            once(&mut listing.traded, key.clone(), symbol);
            listing.name(Listed::Contract(contract.clone()), &key);
            once(&mut listing.contracts, contract, terms);
        }
        listing.stocks_price_their_own(exchange, derivatives);
        listing.some()
    }

    /// Names `exchange`'s shares, each by its key, symbol and series.
    fn name_shares(&mut self, exchange: Exchange, shares: Vec<(String, String, String)>) {
        let mut series = Vec::new();
        for (key, symbol, of) in shares {
            let end = format!("-{of}");
            let plain = symbol.strip_suffix(&end).unwrap_or(&symbol);
            // BSE's series are groups of shares, not other listings.
            if exchange == Exchange::Bse || of == "EQ" {
                self.name(Listed::Share(exchange, normalise_symbol(plain)), &key);
            } else if OTHER_SERIES.contains(&end.as_str()) {
                series.push((normalise_symbol(plain), key, format!("{plain}{end}")));
            }
        }
        self.name_series(exchange, series);
    }

    /// Names the shares of another series, each by its plain symbol, its key
    /// and its whole symbol: under the plain one, unless that names another
    /// share.
    fn name_series(&mut self, exchange: Exchange, series: Vec<(String, String, String)>) {
        for (plain, key, symbol) in series {
            let plain = Listed::Share(exchange, plain);
            let share = if self.keys.contains_key(&plain) {
                Listed::Share(exchange, symbol)
            } else {
                plain
            };
            self.name(share, &key);
        }
    }

    /// A stock's futures and options settle at the share's own price.
    fn stocks_price_their_own(&mut self, exchange: Exchange, derivatives: Exchange) {
        let stocks: Vec<(String, String)> = self
            .contracts
            .keys()
            .filter_map(|contract| {
                let share = Listed::Share(exchange, contract.underlying.clone());
                let key = self.keys.get(&share)?.clone()?;
                Some((contract.underlying.clone(), key))
            })
            .collect();
        for (stock, key) in stocks {
            once(&mut self.underlyings, (derivatives, stock), key);
        }
    }

    /// Keeps what a price feed calls `key`, where the file gives a number.
    fn feeds_as(&mut self, key: String, number: String) {
        if !number.is_empty() {
            once(&mut self.feeds, key, number);
        }
    }

    fn name(&mut self, listed: Listed, key: &str) {
        once(&mut self.keys, listed.clone(), key.to_owned());
        once(&mut self.names, key.to_owned(), listed);
    }

    /// The listing, unless it holds no contract.
    fn some(self) -> Result<Self, ListingFault> {
        if self.contracts.is_empty() {
            return Err(ListingFault::NoContracts);
        }
        Ok(self)
    }

    /// The broker's key for `symbol` on `exchange`, by FlintTrade's names;
    /// `None` when it is not known. A contract is named by its day, never by
    /// a month alone.
    #[must_use]
    pub fn key(&self, exchange: &str, symbol: &str) -> Option<&str> {
        let key = self.keys.get(&listed(exchange, symbol)?)?.as_deref()?;
        // One that names two instruments names neither.
        self.names.get(key)?.as_ref()?;
        Some(key)
    }

    /// The step in rupees that prices of `symbol` on `exchange` move in;
    /// `None` when it is not known. A contract is named as for [`Self::key`].
    #[must_use]
    pub fn price_step(&self, exchange: &str, symbol: &str) -> Option<Decimal> {
        self.steps.get(&listed(exchange, symbol)?).copied()?
    }

    /// FlintTrade's exchange and symbol for the broker's `key`; `None` when
    /// it is not known.
    #[must_use]
    pub fn named(&self, key: &str) -> Option<(Exchange, String)> {
        let listed = self.names.get(key)?.as_ref()?;
        self.keys.get(listed)?.as_ref()?;
        match listed {
            Listed::Share(exchange, symbol) => Some((*exchange, symbol.clone())),
            Listed::Contract(contract) => {
                let symbol = ContractSymbol {
                    underlying: contract.underlying.clone(),
                    expiry_token: String::new(),
                    expiry: ContractExpiry::Date(contract.expiry),
                    strike: contract.strike,
                    kind: contract.kind,
                };
                let symbol = format_contract(SymbolStyle::Canonical, &symbol).ok()?;
                Some((contract.exchange, symbol))
            }
        }
    }

    /// The contracts like `symbol` on `exchange` that expire after it: the
    /// same underlying, kind and strike, the soonest first. Empty when the
    /// symbol is no contract or none is listed.
    #[must_use]
    pub fn later(&self, exchange: &str, symbol: &str) -> Vec<(Date, String)> {
        let (Ok(exchange), Some(mut contract)) = (
            Exchange::from_code(exchange),
            parse_symbol(SymbolStyle::Canonical, symbol),
        ) else {
            return Vec::new();
        };
        let after = match contract.expiry {
            ContractExpiry::Date(expiry) => Some(expiry),
            ContractExpiry::Month { year, month } => {
                Date::from_calendar_date(year, month, month.length(year)).ok()
            }
            ContractExpiry::Unresolved => None,
        };
        let Some(after) = after else {
            return Vec::new();
        };
        let underlying = normalise_symbol(&contract.underlying);
        let strike = contract.strike.map(|strike| strike.normalize());
        let mut expiries: Vec<Date> = self
            .contracts
            .iter()
            .filter(|(key, terms)| {
                terms.is_some()
                    && key.exchange == exchange
                    && key.underlying == underlying
                    && key.kind == contract.kind
                    && key.strike == strike
                    && key.expiry > after
            })
            .map(|(key, _)| key.expiry)
            .collect();
        expiries.sort_unstable();
        contract.expiry_token.clear();
        let named = expiries.into_iter().filter_map(|expiry| {
            contract.expiry = ContractExpiry::Date(expiry);
            let symbol = format_contract(SymbolStyle::Canonical, &contract).ok()?;
            Some((expiry, symbol))
        });
        named.collect()
    }

    /// What an order calls the instrument under the broker's `key`; `None`
    /// when it is not known, or orders take the key itself.
    #[must_use]
    pub fn trading_symbol(&self, key: &str) -> Option<&str> {
        self.traded.get(key)?.as_deref()
    }

    /// The name the broker's price feed takes for the instrument under its
    /// `key`: Kite's instrument token, Groww's exchange token. `None` when it
    /// is not known, or the feed takes the key itself.
    #[must_use]
    pub fn feed_name(&self, key: &str) -> Option<&str> {
        self.feeds.get(key)?.as_deref()
    }

    /// How many contracts it lists.
    #[must_use]
    pub fn len(&self) -> usize {
        self.contracts.len()
    }

    /// Whether it lists none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.contracts.is_empty()
    }

    /// The broker's key for the price `underlying`'s contracts on `exchange`
    /// settle at (`NSE_INDEX|Nifty 50`); `None` when the file does not give
    /// one.
    #[must_use]
    pub fn underlying_key(&self, exchange: &str, underlying: &str) -> Option<&str> {
        let exchange = Exchange::from_code(exchange).ok()?;
        self.underlyings
            .get(&(exchange, normalise_symbol(underlying)))?
            .as_deref()
    }

    /// The terms of the contract FlintTrade spells `symbol` on `exchange`
    /// (`NFO`, `NIFTY29DEC2626000CE`); `None` when they are not known.
    #[must_use]
    pub fn terms(&self, exchange: &str, symbol: &str) -> Option<ContractTerms> {
        let exchange = Exchange::from_code(exchange).ok()?;
        let contract = parse_symbol(SymbolStyle::Canonical, symbol)?;
        let mut key = Key {
            exchange,
            underlying: normalise_symbol(&contract.underlying),
            kind: contract.kind,
            strike: contract.strike.map(|strike| strike.normalize()),
            expiry: Date::MIN,
        };
        match contract.expiry {
            ContractExpiry::Date(expiry) => {
                key.expiry = expiry;
                self.contracts.get(&key).copied().flatten()
            }
            ContractExpiry::Month { year, month } => {
                let mut found: Option<ContractTerms> = None;
                for day in 1..=month.length(year) {
                    key.expiry = Date::from_calendar_date(year, month, day).ok()?;
                    let Some(held) = self.contracts.get(&key) else {
                        continue;
                    };
                    let terms = (*held)?;
                    if found.is_some_and(|earlier| earlier != terms) {
                        return None;
                    }
                    found = Some(terms);
                }
                found
            }
            ContractExpiry::Unresolved => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use time::macros::datetime;

    use super::*;

    fn row(segment: &str, kind: &str, underlying: &str, expiry: Date, lot: u64) -> Value {
        let at = expiry
            .with_hms(23, 59, 59)
            .expect("time")
            .assume_offset(IST);
        json!({
            "segment": segment, "instrument_type": kind, "underlying_symbol": underlying,
            "expiry": at.unix_timestamp() * 1_000, "strike_price": 26000.0, "lot_size": lot,
            "freeze_quantity": 1800.0, "name": "ignored", "weekly": false
        })
    }

    fn listing(rows: &[Value]) -> ContractListing {
        ContractListing::from_upstox(json!(rows).to_string().as_bytes()).expect("listing")
    }

    #[test]
    fn an_underlyings_own_key_is_kept_unless_the_file_gives_two() {
        let expiry = Date::from_calendar_date(2026, time::Month::December, 29).expect("date");
        let keyed = |underlying: &str, key: &str| {
            let mut row = row("NSE_FO", "CE", underlying, expiry, 65);
            row["underlying_key"] = json!(key);
            row
        };
        let file = listing(&[
            keyed("NIFTY", "NSE_INDEX|Nifty 50"),
            keyed("NIFTY", "NSE_INDEX|Nifty 50"),
            keyed("SBIN", "NSE_EQ|INE062A01020"),
            keyed("SBIN", "NSE_EQ|other"),
            row("NSE_FO", "CE", "TCS", expiry, 175),
        ]);
        assert_eq!(
            file.underlying_key("NFO", "NIFTY"),
            Some("NSE_INDEX|Nifty 50")
        );
        for (exchange, name) in [("NFO", "SBIN"), ("NFO", "TCS"), ("BFO", "NIFTY")] {
            assert_eq!(file.underlying_key(exchange, name), None, "{name}");
        }
    }

    fn terms(lot_size: u64) -> Option<ContractTerms> {
        Some(ContractTerms {
            lot_size,
            freeze: Some(1_800),
        })
    }

    const DEC_22: Date = datetime!(2026-12-22 0:00).date();
    const DEC_29: Date = datetime!(2026-12-29 0:00).date();

    #[test]
    fn a_contract_is_found_by_its_own_expiry_strike_and_kind() {
        let listing = listing(&[
            row("NSE_FO", "CE", "NIFTY", DEC_22, 75),
            row("NSE_FO", "CE", "NIFTY", DEC_29, 65),
            row("NSE_FO", "FUT", "NIFTY", DEC_29, 65),
        ]);
        assert_eq!(listing.terms("NFO", "NIFTY22DEC2626000CE"), terms(75));
        assert_eq!(listing.terms("NFO", "NIFTY29DEC2626000CE"), terms(65));
        assert_eq!(listing.terms("NFO", "NIFTY29DEC26FUT"), terms(65));
        for unknown in [
            "NIFTY29DEC2626000PE",
            "NIFTY29DEC2626050CE",
            "NIFTY28DEC2626000CE",
            "BANKNIFTY29DEC2626000CE",
            "NIFTY",
            "",
        ] {
            assert_eq!(listing.terms("NFO", unknown), None, "{unknown}");
        }
        assert_eq!(listing.terms("BFO", "NIFTY29DEC2626000CE"), None);
    }

    #[test]
    fn the_later_expiries_of_a_contract_are_its_own_soonest_first() {
        let (jan, feb) = (
            datetime!(2027-01-26 0:00).date(),
            datetime!(2027-02-23 0:00).date(),
        );
        let listing = listing(&[
            row("NSE_FO", "FUT", "NIFTY", feb, 65),
            row("NSE_FO", "FUT", "NIFTY", DEC_29, 65),
            row("NSE_FO", "FUT", "NIFTY", jan, 65),
            row("NSE_FO", "FUT", "BANKNIFTY", jan, 30),
            row("NSE_FO", "CE", "NIFTY", DEC_22, 65),
            row("NSE_FO", "CE", "NIFTY", DEC_29, 65),
            row("NSE_FO", "PE", "NIFTY", jan, 65),
        ]);
        let named = |day: Date, symbol: &str| (day, symbol.to_owned());
        let after = vec![named(jan, "NIFTY26JAN27FUT"), named(feb, "NIFTY23FEB27FUT")];
        assert_eq!(listing.later("NFO", "NIFTY29DEC26FUT"), after);
        assert_eq!(listing.later("NFO", "NIFTYDEC26FUT"), after);
        assert_eq!(
            listing.later("NFO", "NIFTY22DEC2626000CE"),
            vec![named(DEC_29, "NIFTY29DEC2626000CE")]
        );
        for (exchange, symbol) in [
            ("NFO", "NIFTY22DEC2626050CE"),
            ("NFO", "NIFTY23FEB27FUT"),
            ("BFO", "NIFTY29DEC26FUT"),
            ("NSE", "RELIANCE"),
        ] {
            assert_eq!(listing.later(exchange, symbol), Vec::new(), "{symbol}");
        }
    }

    #[test]
    fn a_month_is_known_only_when_its_contracts_agree() {
        let same = listing(&[
            row("NSE_FO", "CE", "NIFTY", DEC_22, 65),
            row("NSE_FO", "CE", "NIFTY", DEC_29, 65),
        ]);
        assert_eq!(same.terms("NFO", "NIFTYDEC2626000CE"), terms(65));
        let differ = listing(&[
            row("NSE_FO", "CE", "NIFTY", DEC_22, 75),
            row("NSE_FO", "CE", "NIFTY", DEC_29, 65),
        ]);
        assert_eq!(differ.terms("NFO", "NIFTYDEC2626000CE"), None);
    }

    #[test]
    fn a_contract_and_a_share_are_known_by_the_brokers_key_both_ways() {
        let mut call = row("NSE_FO", "CE", "NIFTY", DEC_29, 65);
        call["instrument_key"] = json!("NSE_FO|50110");
        let mut future = row("BSE_FO", "FUT", "SENSEX", DEC_29, 20);
        future["instrument_key"] = json!("BSE_FO|7");
        let share = json!({
            "segment": "NSE_EQ", "instrument_type": "EQ", "trading_symbol": "SBIN",
            "instrument_key": "NSE_EQ|INE062A01020"
        });
        let listing = listing(&[call, future, share]);
        for (exchange, symbol, key) in [
            (Exchange::Nfo, "NIFTY29DEC2626000CE", "NSE_FO|50110"),
            (Exchange::Bfo, "SENSEX29DEC26FUT", "BSE_FO|7"),
            (Exchange::Nse, "SBIN", "NSE_EQ|INE062A01020"),
        ] {
            assert_eq!(listing.key(exchange.code(), symbol), Some(key), "{symbol}");
            assert_eq!(listing.named(key), Some((exchange, symbol.to_owned())));
        }
        assert_eq!(listing.key("NSE", "NOTLISTED"), None);
        assert_eq!(listing.key("NFO", "NIFTY29DEC2626000PE"), None);
        assert_eq!(listing.named("NSE_FO|1"), None);
        assert_eq!(listing.len(), 2, "a share is no contract");
    }

    #[test]
    fn a_price_step_is_read_in_rupees_from_the_files_paise() {
        let stepped = |mut row: Value, step: Value| {
            row["tick_size"] = step;
            row
        };
        let share = |symbol: &str| json!({"segment": "NSE_EQ", "instrument_type": "EQ", "trading_symbol": symbol});
        let listing = listing(&[
            stepped(row("NSE_FO", "CE", "NIFTY", DEC_29, 65), json!(5.0)),
            stepped(row("NSE_FO", "FUT", "NIFTY", DEC_29, 65), json!(10)),
            stepped(row("NSE_FO", "FUT", "SBIN", DEC_29, 0), json!(5.0)),
            stepped(share("RELIANCE"), json!(10.0)),
            stepped(share("IDEA"), json!(1.0)),
            stepped(share("ZERO"), json!(0.0)),
            stepped(share("TEXT"), json!("5.0")),
            share("NONE"),
            stepped(share("TWICE"), json!(1.0)),
            stepped(share("TWICE"), json!(5.0)),
        ]);
        let step = |text: &str| Some(text.parse::<Decimal>().expect("decimal"));
        for (exchange, symbol, wanted) in [
            ("NFO", "NIFTY29DEC2626000CE", step("0.05")),
            ("NFO", "NIFTY29DEC26FUT", step("0.10")),
            ("NSE", "RELIANCE", step("0.10")),
            ("NSE", "IDEA", step("0.01")),
            ("NFO", "NIFTY29DEC2626000PE", None),
            ("NFO", "SBIN29DEC26FUT", None),
            ("BSE", "RELIANCE", None),
            ("NSE", "ZERO", None),
            ("NSE", "TEXT", None),
            ("NSE", "NONE", None),
            ("NSE", "TWICE", None),
        ] {
            assert_eq!(listing.price_step(exchange, symbol), wanted, "{symbol}");
        }
    }

    #[test]
    fn a_share_is_told_from_a_warrant_of_the_same_symbol() {
        let share = |series: &str, key: &str, step: f64| {
            json!({"segment": "NSE_EQ", "instrument_type": series, "tick_size": step,
                   "trading_symbol": "MOTHERSON", "instrument_key": key})
        };
        let (own, other) = (share("EQ", "NSE_EQ|1", 1.0), share("D1", "NSE_EQ|2", 5.0));
        let future = row("NSE_FO", "FUT", "NIFTY", DEC_29, 65);
        for rows in [
            [own.clone(), other.clone(), future.clone()],
            [other, own, future],
        ] {
            let listing = listing(&rows);
            assert_eq!(listing.key("NSE", "MOTHERSON"), Some("NSE_EQ|1"));
            assert_eq!(
                listing.price_step("NSE", "MOTHERSON"),
                Some(Decimal::new(1, 2))
            );
            assert_eq!(listing.named("NSE_EQ|2"), None);
        }
    }

    #[test]
    fn a_contract_or_key_listed_twice_differently_has_no_key() {
        let keyed = |kind: &str, key: &str| {
            let mut row = row("NSE_FO", kind, "NIFTY", DEC_29, 65);
            row["instrument_key"] = json!(key);
            row
        };
        let listing = listing(&[
            keyed("CE", "NSE_FO|1"),
            keyed("CE", "NSE_FO|2"),
            keyed("PE", "NSE_FO|3"),
            keyed("FUT", "NSE_FO|3"),
        ]);
        assert_eq!(listing.key("NFO", "NIFTY29DEC2626000CE"), None);
        assert_eq!(listing.named("NSE_FO|1"), None);
        assert_eq!(listing.named("NSE_FO|3"), None);
        assert_eq!(listing.terms("NFO", "NIFTY29DEC2626000CE"), terms(65));
    }

    #[test]
    fn a_commoditys_and_a_currencys_lot_is_our_own() {
        let listing = listing(&[
            row("NSE_FO", "FUT", "NIFTY", DEC_29, 65),
            // Whatever the file counts its lot in.
            row("MCX_FO", "FUT", "GOLD", DEC_29, 1),
            row("MCX_FO", "CE", "GOLD", DEC_29, 1),
            row("MCX_FO", "FUT", "CARDAMOM", DEC_29, 1),
            row("NCD_FO", "FUT", "USDINR", DEC_29, 1),
            row("NCD_FO", "FUT", "EURUSD", DEC_29, 1),
        ]);
        assert_eq!(listing.len(), 4);
        let gold = Some(ContractTerms {
            lot_size: 100,
            freeze: None,
        });
        assert_eq!(listing.terms("MCX", "GOLD29DEC26FUT"), gold);
        assert_eq!(listing.terms("MCX", "GOLD29DEC2626000CE"), gold);
        assert_eq!(
            listing.price_step("MCX", "GOLD29DEC26FUT"),
            Some(Decimal::ONE)
        );
        assert_eq!(listing.price_step("MCX", "GOLD29DEC2626000CE"), None);
        assert_eq!(listing.terms("MCX", "CARDAMOM29DEC26FUT"), None);
        let dollar = Some(ContractTerms {
            lot_size: 1_000,
            freeze: None,
        });
        assert_eq!(listing.terms("CDS", "USDINR29DEC26FUT"), dollar);
        assert_eq!(
            listing.price_step("CDS", "USDINR29DEC26FUT"),
            Some(Decimal::new(25, 4))
        );
        assert_eq!(listing.terms("CDS", "EURUSD29DEC26FUT"), None);
    }

    #[test]
    fn an_unclear_row_is_unknown() {
        let mut no_lot = row("NSE_FO", "FUT", "BANKNIFTY", DEC_29, 0);
        no_lot["freeze_quantity"] = Value::Null;
        let mut part_lot = row("NSE_FO", "FUT", "FINNIFTY", DEC_29, 1);
        part_lot["lot_size"] = json!(60.5);
        let mut no_freeze = row("NSE_FO", "FUT", "MIDCPNIFTY", DEC_29, 120);
        no_freeze["freeze_quantity"] = Value::Null;
        let listing = listing(&[
            row("NSE_FO", "FUT", "NIFTY", DEC_29, 65),
            row("NSE_FO", "FUT", "NIFTY", DEC_29, 75),
            no_lot,
            part_lot,
            no_freeze,
        ]);
        assert_eq!(listing.terms("NFO", "NIFTY29DEC26FUT"), None, "two lots");
        assert_eq!(listing.terms("NFO", "BANKNIFTY29DEC26FUT"), None);
        assert_eq!(listing.terms("NFO", "FINNIFTY29DEC26FUT"), None);
        assert_eq!(
            listing.terms("NFO", "MIDCPNIFTY29DEC26FUT"),
            Some(ContractTerms {
                lot_size: 120,
                freeze: None
            })
        );
    }

    #[test]
    fn one_badly_typed_row_does_not_lose_the_others() {
        let mut text_lot = row("NSE_FO", "FUT", "BANKNIFTY", DEC_29, 30);
        text_lot["lot_size"] = json!("30");
        let mut nameless = row("NSE_FO", "FUT", "FINNIFTY", DEC_29, 60);
        nameless["underlying_symbol"] = Value::Null;
        let listing = listing(&[
            text_lot,
            nameless,
            row("NSE_FO", "FUT", "NIFTY", DEC_29, 65),
        ]);
        assert_eq!(listing.len(), 1);
        assert_eq!(listing.terms("NFO", "NIFTY29DEC26FUT"), terms(65));
    }

    #[test]
    fn a_file_that_does_not_read_or_lists_nothing_is_refused() {
        assert_eq!(
            ContractListing::from_upstox(b"<html>"),
            Err(ListingFault::Unreadable)
        );
        assert_eq!(
            ContractListing::from_upstox(b"[]"),
            Err(ListingFault::NoContracts)
        );
        assert_eq!(
            ContractListing::from_upstox(br#"[{"segment":"NSE_EQ","lot_size":1}]"#),
            Err(ListingFault::NoContracts)
        );
    }

    const KITE: &str = "\
instrument_token,exchange_token,tradingsymbol,name,last_price,expiry,strike,tick_size,lot_size,instrument_type,segment,exchange
256265,1001,NIFTY 50,NIFTY 50,0,,0,0,0,EQ,INDICES,NSE
779521,3045,SBIN,\"STATE BANK OF INDIA, LTD\",0,,0,0.05,1,EQ,NSE,NSE
1,1,OLD-BE,OLD MILLS,0,,0,0.05,1,EQ,NSE,NSE
2,2,BOTH,BOTH,0,,0,0.05,1,EQ,NSE,NSE
3,3,BOTH-BE,BOTH,0,,0,0.05,1,EQ,NSE,NSE
6,6,M&M,MAHINDRA,0,,0,0.05,1,EQ,NSE,NSE
4,4,BAJAJ-AUTO,BAJAJ AUTO,0,,0,0.05,1,EQ,NSE,NSE
11,35000,NIFTY26DEC26000CE,\"NIFTY\",0,2026-12-29,26000,0.05,65,CE,NFO-OPT,NFO
12,35001,NIFTY26D2226000.5PE,NIFTY,0,2026-12-22,26000.5,0.05,65,PE,NFO-OPT,NFO
13,35002,M&M26DECFUT,M&M,0,2026-12-29,0,0.05,200,FUT,NFO-FUT,NFO
14,35003,SENSEX26DECFUT,SENSEX,0,2026-12-31,0,0.05,20,FUT,BFO-FUT,BFO
265,1,SENSEX,SENSEX,0,,0,0,0,EQ,INDICES,BSE
15,35004,CRUDEOIL26DECFUT,CRUDEOIL,0,2026-12-18,0,1,1,FUT,MCX-FUT,MCX
16,35005,USDINR26DECFUT,USDINR,0,2026-12-29,0,0.0025,1,FUT,CDS-FUT,CDS
17,broken
";

    #[test]
    fn kites_file_names_shares_and_contracts_as_kite_does() {
        let nse = ContractListing::from_zerodha(Exchange::Nse, KITE.as_bytes()).expect("nse");
        let bse = ContractListing::from_zerodha(Exchange::Bse, KITE.as_bytes()).expect("bse");
        let both = [
            ("NSE", "SBIN", "NSE:SBIN"),
            ("NSE", "BAJAJ-AUTO", "NSE:BAJAJ-AUTO"),
            // Traded for delivery only: Kite adds the series to the symbol.
            ("NSE", "OLD", "NSE:OLD-BE"),
            ("NSE", "BOTH", "NSE:BOTH"),
            ("NFO", "NIFTY29DEC2626000CE", "NFO:NIFTY26DEC26000CE"),
            ("NFO", "NIFTY22DEC2626000.5PE", "NFO:NIFTY26D2226000.5PE"),
            ("NFO", "M&M29DEC26FUT", "NFO:M&M26DECFUT"),
            ("BFO", "SENSEX31DEC26FUT", "BFO:SENSEX26DECFUT"),
        ];
        for (exchange, symbol, key) in both {
            let file = if exchange == "BFO" { &bse } else { &nse };
            assert_eq!(file.key(exchange, symbol), Some(key));
            let (named, back) = file.named(key).expect(key);
            assert_eq!((named.code(), back.as_str()), (exchange, symbol));
        }
        assert_eq!(
            nse.named("NSE:BOTH-BE"),
            Some((Exchange::Nse, "BOTH-BE".to_owned()))
        );
        assert_eq!(nse.key("NSE", "NIFTY"), None, "an index is not a share");
        assert_eq!(nse.key("MCX", "CRUDEOIL18DEC26FUT"), None);
        assert_eq!(nse.named("CDS:USDINR26DECFUT"), None);
        assert_eq!(nse.underlying_key("NFO", "NIFTY"), Some("NSE:NIFTY 50"));
        assert_eq!(bse.underlying_key("BFO", "SENSEX"), Some("BSE:SENSEX"));
        assert_eq!(nse.underlying_key("NFO", "M&M"), Some("NSE:M&M"));
        // What its price feed calls them.
        let fed = [
            ("NFO:NIFTY26DEC26000CE", Some("11")),
            ("NSE:NIFTY 50", Some("256265")),
            ("MCX:CRUDEOIL26DECFUT", None),
            ("NFO:NOTHING", None),
        ];
        for (key, number) in fed {
            assert_eq!(nse.feed_name(key), number, "{key}");
        }
        let terms = nse.terms("NFO", "M&M29DEC26FUT").expect("terms");
        assert_eq!(bse.key("NFO", "M&M29DEC26FUT"), None, "in the other file");
        assert_eq!((terms.lot_size, terms.freeze), (200, None));
    }

    #[test]
    fn a_file_kite_did_not_write_is_refused() {
        let read = |text: &str| ContractListing::from_zerodha(Exchange::Nse, text.as_bytes());
        assert_eq!(read("<html>").err(), Some(ListingFault::Unreadable));
        assert_eq!(read("").err(), Some(ListingFault::Unreadable));
        let heading = KITE.lines().next().expect("heading");
        assert_eq!(read(heading).err(), Some(ListingFault::NoContracts));
        // Its columns may move.
        let moved = "exchange,segment,tradingsymbol,name,expiry,strike,lot_size,instrument_type\nNFO,NFO-FUT,M&M26DECFUT,M&M,2026-12-29,0,200,FUT\n";
        let file = read(moved).expect("listing");
        assert_eq!(file.key("NFO", "M&M29DEC26FUT"), Some("NFO:M&M26DECFUT"));
    }

    #[test]
    fn a_contract_kite_lists_twice_has_no_name() {
        let mut twice = KITE.to_owned();
        twice.push_str("18,9,NIFTY26DECX26000CE,NIFTY,0,2026-12-29,26000,0.05,65,CE,NFO-OPT,NFO\n");
        let file = ContractListing::from_zerodha(Exchange::Nse, twice.as_bytes()).expect("listing");
        assert_eq!(file.key("NFO", "NIFTY29DEC2626000CE"), None);
        assert_eq!(file.named("NFO:NIFTY26DEC26000CE"), None);
    }

    const NSE_SYMBOLS: &str = "\
Exchange,Token,LotSize,Symbol,TradingSymbol,Instrument,TickSize,
NSE,26000,1,Nifty 50,NIFTY INDEX,INDEX,0.05,
NSE,3045,1,SBIN,SBIN-EQ,EQ,0.05,
NSE,2031,1,M&M,M&M-EQ,EQ,0.05,
NSE,9,1,OLD,OLD-BE,BE,0.05,
NSE,10,1,BOTH,BOTH-EQ,EQ,0.05,
NSE,11,1,BOTH,BOTH-BE,BE,0.05,
NSE,12,1,BOND,BOND-N1,N1,0.05,
NSE,x,1,BAD,BAD-EQ,EQ,0.05,
BSE,13,1,ELSE,ELSE-EQ,EQ,0.05,
";
    const NFO_SYMBOLS: &str = "\
Exchange,Token,LotSize,Symbol,TradingSymbol,Expiry,Instrument,OptionType,StrikePrice,TickSize,
NFO,43210,65,NIFTY,NIFTY29DEC26C26000,29-DEC-2026,OPTIDX,CE,26000,0.05,
NFO,43211,65,NIFTY,NIFTY22DEC26P26000.50,22-Dec-2026,OPTIDX,PE,26000.50,0.05,
NFO,43212,200,M&M,M&M29DEC26F,29-DEC-2026,FUTSTK,XX,-1,0.05,
NFO,43213,65,NIFTY,NIFTY29DEC26C0,29-DEC-2026,OPTIDX,CE,0,0.05,
";

    #[test]
    fn tradesmarts_files_name_shares_and_contracts_by_token_and_symbol() {
        let bse = "Exchange,Token,LotSize,Symbol,TradingSymbol,Instrument,TickSize,\n\
            BSE,500112,1,SBIN,SBIN,A,0.05,\n";
        let bfo = "\
Exchange,Token,LotSize,Symbol,TradingSymbol,Expiry,Instrument,OptionType,StrikePrice,TickSize,
BFO,861,20,BSXOPT,SENSEX31DEC81400CE,31-DEC-2026,OPTIDX,CE,81400,0.05,
BFO,862,20,BSXFUT,SENSEX26DECFUT,31-DEC-2026,FUTIDX,XX,0,0.05,
BFO,863,75,SX50OPT,SENSEX5031DEC25000CE,31-DEC-2026,OPTIDX,CE,25000,0.05,
";
        let read = |exchange, shares: &str, contracts: &str| {
            ContractListing::from_tradesmart(exchange, shares.as_bytes(), contracts.as_bytes())
                .expect("listing")
        };
        let nse = read(Exchange::Nse, NSE_SYMBOLS, NFO_SYMBOLS);
        let bse = read(Exchange::Bse, bse, bfo);
        for (exchange, symbol, key, traded) in [
            ("NSE", "SBIN", "NSE|3045", "SBIN-EQ"),
            ("NSE", "OLD", "NSE|9", "OLD-BE"),
            ("NSE", "BOTH", "NSE|10", "BOTH-EQ"),
            ("NSE", "BOTH-BE", "NSE|11", "BOTH-BE"),
            (
                "NFO",
                "NIFTY29DEC2626000CE",
                "NFO|43210",
                "NIFTY29DEC26C26000",
            ),
            (
                "NFO",
                "NIFTY22DEC2626000.5PE",
                "NFO|43211",
                "NIFTY22DEC26P26000.50",
            ),
            ("NFO", "M&M29DEC26FUT", "NFO|43212", "M&M29DEC26F"),
            ("BSE", "SBIN", "BSE|500112", "SBIN"),
            (
                "BFO",
                "SENSEX31DEC2681400CE",
                "BFO|861",
                "SENSEX31DEC81400CE",
            ),
            ("BFO", "SENSEX31DEC26FUT", "BFO|862", "SENSEX26DECFUT"),
        ] {
            let file = if exchange.starts_with('B') {
                &bse
            } else {
                &nse
            };
            assert_eq!(file.key(exchange, symbol), Some(key), "{symbol}");
            assert_eq!(file.trading_symbol(key), Some(traded));
            let (named, back) = file.named(key).expect(key);
            assert_eq!((named.code(), back.as_str()), (exchange, symbol));
        }
        // A bond, a strike of nothing, and an index BSE codes otherwise.
        for key in ["NSE|12", "NSE|13", "NFO|43213", "BFO|863"] {
            assert!(
                nse.named(key).is_none() && bse.named(key).is_none(),
                "{key}"
            );
        }
        assert_eq!(nse.underlying_key("NFO", "NIFTY"), Some("NSE|26000"));
        assert_eq!(nse.underlying_key("NFO", "M&M"), Some("NSE|2031"));
        assert_eq!(nse.key("NSE", "NIFTY"), None, "an index is not a share");
        let terms = nse.terms("NFO", "M&M29DEC26FUT").expect("terms");
        assert_eq!((terms.lot_size, terms.freeze), (200, None));
    }

    #[test]
    fn files_tradesmart_did_not_write_are_refused() {
        let read = |shares: &str, contracts: &str| {
            ContractListing::from_tradesmart(Exchange::Nse, shares.as_bytes(), contracts.as_bytes())
                .err()
        };
        assert_eq!(read("<html>", NFO_SYMBOLS), Some(ListingFault::Unreadable));
        assert_eq!(read(NSE_SYMBOLS, "<html>"), Some(ListingFault::Unreadable));
        // The two the wrong way round.
        assert_eq!(
            read(NFO_SYMBOLS, NSE_SYMBOLS),
            Some(ListingFault::Unreadable)
        );
        let heading = NFO_SYMBOLS.lines().next().expect("heading");
        assert_eq!(read(NSE_SYMBOLS, heading), Some(ListingFault::NoContracts));
    }

    const DHAN_HEADING: &str = "SEM_EXM_EXCH_ID,SEM_SEGMENT,SEM_SMST_SECURITY_ID,\
        SEM_INSTRUMENT_NAME,SEM_EXPIRY_CODE,SEM_TRADING_SYMBOL,SEM_LOT_UNITS,SEM_CUSTOM_SYMBOL,\
        SEM_EXPIRY_DATE,SEM_STRIKE_PRICE,SEM_OPTION_TYPE,SEM_TICK_SIZE,SEM_EXPIRY_FLAG,\
        SEM_EXCH_INSTRUMENT_TYPE,SEM_SERIES,SM_SYMBOL_NAME";
    const DHAN_ROWS: &str = "\
NSE,I,13,INDEX,0,NIFTY,1.0,Nifty 50,,,,0.05,NA,INDEX,X,NIFTY
BSE,I,51,INDEX,0,SENSEX,1.0,Sensex,,,,0.05,NA,INDEX,X,SENSEX
NSE,E,3045,EQUITY,0,SBIN,1.0,State Bank,,,,0.05,NA,ES,EQ,STATE BANK
NSE,E,603,DEBENTURE,0,SBIN,1.0,SBIN bond,,,,0.05,NA,DBT,N1,STATE BANK
NSE,E,604,EQUITY,0,SBIN,1.0,SBIN bond,,,,0.05,NA,DBT,EQ,STATE BANK
NSE,E,605,EQUITY,0,SBIN,1.0,SBIN block,,,,0.05,NA,ES,BL,STATE BANK
NSE,E,16669,EQUITY,0,BAJAJ-AUTO,1.0,Bajaj Auto,,,,0.05,NA,ES,EQ,BAJAJ AUTO
NSE,E,10576,EQUITY,0,NIFTYBEES,1.0,Nifty fund,,,,0.05,NA,ETF,EQ,NIFTY ETF
NSE,E,9,EQUITY,0,OLD,1.0,Old,,,,0.05,NA,ES,BE,OLD
NSE,E,10,EQUITY,0,BOTH,1.0,Both,,,,0.05,NA,ES,EQ,BOTH
NSE,E,11,EQUITY,0,BOTH-BE,1.0,Both,,,,0.05,NA,ES,BE,BOTH
BSE,E,500112,EQUITY,0,SBIN,1.0,State Bank,,,,0.05,NA,ES,A,STATE BANK
NSE,D,43210,OPTIDX,0,NIFTY-Dec2026-26000-CE,65.0,\"NIFTY 29 DEC, 26000 CALL\",2026-12-29 14:30:00,26000.00000,CE,5.0000,M,OP,NA,
NSE,D,43211,OPTIDX,0,NIFTY-Dec2026-26000.5-PE,65.0,NIFTY PUT,2026-12-22,26000.50000,PE,5.0000,W,OP,NA,
NSE,D,43212,FUTSTK,0,BAJAJ-AUTO-Dec2026-FUT,75.0,BAJAJ-AUTO,2026-12-29 14:30:00,-0.01000,XX,5.0000,M,FUT,NA,
NSE,D,43213,OPTIDX,0,NIFTY-Dec2026-0-CE,65.0,NIFTY,2026-12-29,0,CE,5.0000,M,OP,NA,
NSE,D,43214,OPTIDX,0,NIFTY-Dec2026-26100-CE,65.0,NIFTY,2026-12-29,26200,CE,5.0000,M,OP,NA,
NSE,D,43215,OPTIDX,0,NIFTY-Jan2027-26300-CE,65.0,NIFTY,2026-12-29,26300,CE,5.0000,M,OP,NA,
NSE,D,43216,OPTIDX,0,NIFTY-Dec2026-26400-CE,65.5,NIFTY,2026-12-29,26400,CE,5.0000,M,OP,NA,
NSE,D,x,OPTIDX,0,NIFTY-Dec2026-26500-CE,65.0,NIFTY,2026-12-29,26500,CE,5.0000,M,OP,NA,
BSE,D,861,FUTIDX,0,SENSEX-Dec2026-FUT,20.0,SENSEX,2026-12-31,0,XX,5.0000,M,FUT,NA,
MCX,M,500,FUTCOM,0,CRUDEOIL-Jan2027-FUT,1.0,CRUDEOIL,2027-01-19,0,XX,1.0,M,FUT,NA,
";

    #[test]
    fn dhans_file_names_shares_and_contracts_by_segment_and_id() {
        let file = format!("{DHAN_HEADING}\n{DHAN_ROWS}");
        let read = |exchange| ContractListing::from_dhan(exchange, file.as_bytes()).expect("file");
        let (nse, bse) = (read(Exchange::Nse), read(Exchange::Bse));
        for (exchange, symbol, key) in [
            ("NSE", "SBIN", "NSE_EQ|3045"),
            ("NSE", "BAJAJ-AUTO", "NSE_EQ|16669"),
            ("NSE", "NIFTYBEES", "NSE_EQ|10576"),
            ("NSE", "OLD", "NSE_EQ|9"),
            ("NSE", "BOTH", "NSE_EQ|10"),
            ("NSE", "BOTH-BE", "NSE_EQ|11"),
            ("NFO", "NIFTY29DEC2626000CE", "NSE_FNO|43210"),
            ("NFO", "NIFTY22DEC2626000.5PE", "NSE_FNO|43211"),
            ("NFO", "BAJAJ-AUTO29DEC26FUT", "NSE_FNO|43212"),
            ("BSE", "SBIN", "BSE_EQ|500112"),
            ("BFO", "SENSEX31DEC26FUT", "BSE_FNO|861"),
        ] {
            let file = if exchange.starts_with('B') {
                &bse
            } else {
                &nse
            };
            assert_eq!(file.key(exchange, symbol), Some(key), "{symbol}");
            let (named, back) = file.named(key).expect(key);
            assert_eq!((named.code(), back.as_str()), (exchange, symbol));
        }
        assert_eq!((nse.len(), bse.len()), (3, 1));
        // Bonds, a block deal's line, a strike of nothing, a symbol that
        // says another strike or month than its row, and half a unit.
        for id in ["EQ|603", "EQ|604", "EQ|605"] {
            assert_eq!(nse.named(&format!("NSE_{id}")), None, "{id}");
        }
        for id in 43213..=43216 {
            assert_eq!(nse.named(&format!("NSE_FNO|{id}")), None, "{id}");
        }
        assert_eq!(nse.underlying_key("NFO", "NIFTY"), Some("IDX_I|13"));
        assert_eq!(
            nse.underlying_key("NFO", "BAJAJ-AUTO"),
            Some("NSE_EQ|16669")
        );
        assert_eq!(bse.underlying_key("BFO", "SENSEX"), Some("IDX_I|51"));
        let terms = nse.terms("NFO", "BAJAJ-AUTO29DEC26FUT").expect("terms");
        assert_eq!((terms.lot_size, terms.freeze), (75, None));
    }

    #[test]
    fn a_file_dhan_did_not_write_is_refused() {
        let read = |exchange, file: &str| ContractListing::from_dhan(exchange, file.as_bytes());
        let unreadable = Err(ListingFault::Unreadable);
        assert_eq!(read(Exchange::Nse, "<html>"), unreadable);
        let heading = DHAN_HEADING.replace(",SEM_SERIES", "");
        let file = format!("{heading}\n{DHAN_ROWS}");
        assert_eq!(read(Exchange::Nse, &file), unreadable);
        let none = Err(ListingFault::NoContracts);
        assert_eq!(read(Exchange::Nse, DHAN_HEADING), none);
        let file = format!("{DHAN_HEADING}\n{DHAN_ROWS}");
        assert_eq!(read(Exchange::Mcx, &file), none);
    }

    /// The columns of Groww's documents.
    const GROWW_HEADING: &str = "exchange,exchange_token,trading_symbol,groww_symbol,name,\
        instrument_type,segment,series,isin,underlying_symbol,underlying_exchange_token,\
        expiry_date,strike_price,lot_size,tick_size,freeze_quantity,is_reserved,buy_allowed,\
        sell_allowed";
    const GROWW_ROWS: &str = "\
NSE,NIFTY,NIFTY,NSE-NIFTY,Nifty 50,IDX,CASH,,,,,,,,,,0,0,0
NSE,2885,RELIANCE,NSE-RELIANCE,Reliance Industries,EQ,CASH,EQ,INE002A01018,,,,,1,5,,0,1,1
NSE,9,OLD,NSE-OLD,\"Old, Limited\",EQ,CASH,BE,INE000000001,,,,,1,5,,0,1,1
NSE,10,BOTH,NSE-BOTH,Both,EQ,CASH,EQ,INE000000002,,,,,1,5,,0,1,1
NSE,11,BOTH-BE,NSE-BOTH-BE,Both,EQ,CASH,BE,INE000000002,,,,,1,5,,0,1,1
NSE,12,RELIANCE,NSE-RELIANCE-N1,Reliance bond,EQ,CASH,N1,INE002A07018,,,,,1,5,,0,1,1
NSE,43210,NIFTY26DEC26000CE,NSE-NIFTY-29Dec26-26000-CE,,CE,FNO,,,NIFTY,26000,2026-12-29,26000,65,0.05,1801,1,1,1
NSE,43211,NIFTY26D2226000.5PE,NSE-NIFTY-22Dec26-26000.5-PE,,PE,FNO,,,NIFTY,26000,2026-12-22,26000.50,65,0.05,1801,1,1,1
NSE,43212,RELIANCE26DECFUT,NSE-RELIANCE-29Dec26-FUT,,FUT,FNO,,,RELIANCE,2885,2026-12-29,,500,0.05,30001,1,1,1
NSE,43213,NIFTY26DEC26100CE,NSE-NIFTY-29Dec26-26200-CE,,CE,FNO,,,NIFTY,26000,2026-12-29,26200,65,0.05,1801,1,1,1
NSE,43214,NIFTY26DEC26300CE,NSE-NIFTY-29Dec26-26300-PE,,PE,FNO,,,NIFTY,26000,2026-12-29,26300,65,0.05,1801,1,1,1
BSE,500325,RELIANCE,BSE-RELIANCE,Reliance Industries,EQ,CASH,A,INE002A01018,,,,,1,5,,0,1,1
BSE,861,SENSEX26DECFUT,BSE-SENSEX-31Dec26-FUT,,FUT,FNO,,,SENSEX,1,2026-12-31,,20,0.05,1001,1,1,1
MCX,500,CRUDEOIL27JANFUT,MCX-CRUDEOIL,,FUT,COMMODITY,,,CRUDEOIL,1,2027-01-19,,1,1,,1,1,1
";

    #[test]
    fn growws_file_names_shares_and_contracts_by_its_own_symbols() {
        let file = format!("{GROWW_HEADING}\n{GROWW_ROWS}");
        let read = |exchange| ContractListing::from_groww(exchange, file.as_bytes()).expect("file");
        let (nse, bse) = (read(Exchange::Nse), read(Exchange::Bse));
        for (exchange, symbol, key) in [
            ("NSE", "RELIANCE", "NSE_CASH|RELIANCE"),
            ("NSE", "OLD", "NSE_CASH|OLD"),
            ("NSE", "BOTH", "NSE_CASH|BOTH"),
            ("NSE", "BOTH-BE", "NSE_CASH|BOTH-BE"),
            ("NFO", "NIFTY29DEC2626000CE", "NSE_FNO|NIFTY26DEC26000CE"),
            (
                "NFO",
                "NIFTY22DEC2626000.5PE",
                "NSE_FNO|NIFTY26D2226000.5PE",
            ),
            ("NFO", "RELIANCE29DEC26FUT", "NSE_FNO|RELIANCE26DECFUT"),
            ("BSE", "RELIANCE", "BSE_CASH|RELIANCE"),
            ("BFO", "SENSEX31DEC26FUT", "BSE_FNO|SENSEX26DECFUT"),
        ] {
            let file = if exchange.starts_with('B') {
                &bse
            } else {
                &nse
            };
            assert_eq!(file.key(exchange, symbol), Some(key), "{symbol}");
            let (named, back) = file.named(key).expect(key);
            assert_eq!((named.code(), back.as_str()), (exchange, symbol));
        }
        // A symbol that says another strike, and one that says another kind.
        assert_eq!((nse.len(), bse.len()), (3, 1));
        for (underlying, key) in [
            ("NIFTY", "NSE_CASH|NIFTY"),
            ("RELIANCE", "NSE_CASH|RELIANCE"),
        ] {
            assert_eq!(nse.underlying_key("NFO", underlying), Some(key));
        }
        let terms = nse.terms("NFO", "RELIANCE29DEC26FUT").expect("terms");
        assert_eq!((terms.lot_size, terms.freeze), (500, None));

        let cut = file.replace(",lot_size", ",lots");
        let read = |exchange, file: &str| ContractListing::from_groww(exchange, file.as_bytes());
        assert_eq!(read(Exchange::Nse, &cut), Err(ListingFault::Unreadable));
        assert_eq!(read(Exchange::Mcx, &file), Err(ListingFault::NoContracts));
    }

    const IND_SHARES: &str = "\
EXCH,SEGMENT,SECURITY_ID,INSTRUMENT_NAME,TRADING_SYMBOL,SERIES,SYMBOL_NAME
NSE,E,2885,EQUITY,RELIANCE-EQ,EQ,RELIANCE
NSE,E,9,EQUITY,OLD-BE,BE,OLD
NSE,E,12,EQUITY,RELIANCE-N1,N1,RELIANCE
BSE,E,500325,EQUITY,RELIANCE,A,RELIANCE
";
    const IND_INDICES: &str = "\
EXCH,SEGMENT,SECURITY_ID
NSE,NIFTY 50,40000001
BSE,SENSEX,50000001
";
    const IND_CONTRACTS: &str = "\
EXCH,SEGMENT,SECURITY_ID,INSTRUMENT_NAME,TRADING_SYMBOL,LOT_UNITS,EXPIRY_DATE,STRIKE_PRICE,OPTION_TYPE,SYMBOL_NAME,FREEZE_QTY
NSE,FNO,43210,OPTIDX,NIFTY26DEC26000CE,65,12/29/2026 14:30,26000.00000,CE,NIFTY,1801
NSE,FNO,43211,OPTIDX,NIFTY 22 Dec 26000.5 PE,65,2026-12-22,26000.50000,PE,NIFTY,1801
NSE,FNO,43212,FUTSTK,RELIANCE26DECFUT,500,29-DEC-2026,-0.01000,XX,RELIANCE,30001
NSE,FNO,43213,OPTIDX,NIFTY26DEC26100CE,65,2026-12-29,26200.00000,CE,NIFTY,1801
NSE,FNO,43214,OPTIDX,NIFTY26DEC26300CE,65,1451347200,26300.00000,CE,NIFTY,1801
NSE,FNO,4 5,OPTIDX,NIFTY26DEC26400CE,65,2026-12-29,26400.00000,CE,NIFTY,1801
BSE,FNO,861,FUTIDX,SENSEX26DECFUT,20,31DEC2026,0.00000,,SENSEX,1001
";

    #[test]
    fn indmoneys_files_name_shares_and_contracts_by_their_scrip_codes() {
        let read = |exchange, contracts: &str| {
            ContractListing::from_indmoney(
                exchange,
                IND_SHARES.as_bytes(),
                contracts.as_bytes(),
                IND_INDICES.as_bytes(),
            )
        };
        let nse = read(Exchange::Nse, IND_CONTRACTS).expect("files");
        let bse = read(Exchange::Bse, IND_CONTRACTS).expect("files");
        for (exchange, symbol, key) in [
            ("NSE", "RELIANCE", "NSE_2885"),
            ("NSE", "OLD", "NSE_9"),
            ("NFO", "NIFTY29DEC2626000CE", "NFO_43210"),
            ("NFO", "NIFTY22DEC2626000.5PE", "NFO_43211"),
            ("NFO", "RELIANCE29DEC26FUT", "NFO_43212"),
            ("BSE", "RELIANCE", "BSE_500325"),
            ("BFO", "SENSEX31DEC26FUT", "BFO_861"),
        ] {
            let file = if exchange.starts_with('B') {
                &bse
            } else {
                &nse
            };
            assert_eq!(file.key(exchange, symbol), Some(key), "{symbol}");
            let (named, back) = file.named(key).expect(key);
            assert_eq!((named.code(), back.as_str()), (exchange, symbol));
        }
        // A symbol that says another strike, a day that cannot be read, and
        // an id that is none.
        assert_eq!((nse.len(), bse.len()), (3, 1));
        for (file, exchange, underlying, key) in [
            (&nse, "NFO", "NIFTY", "NIDX_40000001"),
            (&nse, "NFO", "RELIANCE", "NSE_2885"),
            (&bse, "BFO", "SENSEX", "BIDX_50000001"),
        ] {
            assert_eq!(file.underlying_key(exchange, underlying), Some(key));
        }
        let terms = nse.terms("NFO", "RELIANCE29DEC26FUT").expect("terms");
        assert_eq!((terms.lot_size, terms.freeze), (500, None));

        // A day that comes first says the file's other days may too.
        for changed in [
            IND_CONTRACTS.replace("12/29/2026", "29/12/2026"),
            IND_CONTRACTS.replace("LOT_UNITS", "LOTS"),
        ] {
            let refused = read(Exchange::Nse, &changed);
            assert_eq!(refused, Err(ListingFault::Unreadable));
        }
        let none = read(Exchange::Mcx, IND_CONTRACTS);
        assert_eq!(none, Err(ListingFault::NoContracts));
    }

    const KOTAK_SHARES: &str = "\
pSymbol,pGroup,pExchSeg,pInstType,pSymbolName,pTrdSymbol,pOptionType
2885,EQ,nse_cm,,RELIANCE,RELIANCE-EQ,
9,BE,nse_cm,,OLD,OLD-BE,
12,N1,nse_cm,,RELIANCE,RELIANCE-N1,
0,EQ,nse_cm,,NONE,NONE-EQ,
500325,A,bse_cm,,RELIANCE,RELIANCE,
";
    /// NSE's days are counted from about 1980 and BSE's from 1970; the strike
    /// is in hundredths.
    const KOTAK_CONTRACTS: &str = "\
pSymbol,pGroup,pExchSeg,pInstType,pSymbolName,pTrdSymbol,pOptionType,lExpiryDate,dStrikePrice;,lLotSize ,lFreezeQty
43210,XX,nse_fo,OPTIDX,NIFTY,NIFTY26DEC26000CE,CE,1483025400,2600000.0,65,1801
43211,XX,nse_fo,OPTIDX,NIFTY,NIFTY26D2226000.5PE,PE,1482420600,2600050,65,1801
43212,XX,nse_fo,FUTSTK,RELIANCE,RELIANCE26DECFUT,XX,1483025400,-1,500,30001
43213,XX,nse_fo,OPTIDX,NIFTY,NIFTY26DEC26100CE,CE,1483025400,2620000,65,1801
43214,XX,nse_fo,OPTIDX,NIFTY,NIFTY25DEC26300CE,CE,1483025400,2630000,65,1801
4 5,XX,nse_fo,OPTIDX,NIFTY,NIFTY26DEC26400CE,CE,1483025400,2640000,65,1801
43216,XX,nse_fo,OPTIDX,NIFTY,NIFTY26DEC26500CE,CE,1483025400,2650000,0,1801
43217,XX,nse_fo,OPTIDX,NIFTY,BANKNIFTY26DEC26600CE,CE,1483025400,2660000,65,1801
43218,XX,nse_fo,OPTIDX,NIFTY,NIFTY26DEC26700CE,XX,1483025400,2670000,65,1801
861,IO,bse_fo,IO,SENSEX,SENSEX26DEC85000CE,CE,1798707600,8500000,20,1001
";

    #[test]
    fn kotaks_files_name_shares_and_contracts_by_token_and_symbol() {
        let read = |exchange, contracts: &str| {
            ContractListing::from_kotakneo(exchange, KOTAK_SHARES.as_bytes(), contracts.as_bytes())
        };
        let nse = read(Exchange::Nse, KOTAK_CONTRACTS).expect("files");
        let bse = read(Exchange::Bse, KOTAK_CONTRACTS).expect("files");
        for (exchange, symbol, key, traded) in [
            ("NSE", "RELIANCE", "nse_cm|2885", "RELIANCE-EQ"),
            ("NSE", "OLD", "nse_cm|9", "OLD-BE"),
            (
                "NFO",
                "NIFTY29DEC2626000CE",
                "nse_fo|43210",
                "NIFTY26DEC26000CE",
            ),
            (
                "NFO",
                "NIFTY22DEC2626000.5PE",
                "nse_fo|43211",
                "NIFTY26D2226000.5PE",
            ),
            (
                "NFO",
                "RELIANCE29DEC26FUT",
                "nse_fo|43212",
                "RELIANCE26DECFUT",
            ),
            ("BSE", "RELIANCE", "bse_cm|500325", "RELIANCE"),
            (
                "BFO",
                "SENSEX31DEC2685000CE",
                "bse_fo|861",
                "SENSEX26DEC85000CE",
            ),
        ] {
            let file = if exchange.starts_with('B') {
                &bse
            } else {
                &nse
            };
            assert_eq!(file.key(exchange, symbol), Some(key), "{symbol}");
            assert_eq!(file.trading_symbol(key), Some(traded));
            let (named, back) = file.named(key).expect(key);
            assert_eq!((named.code(), back.as_str()), (exchange, symbol));
        }
        // A symbol that says another strike, year, name or kind, a token that
        // is none, and no lot.
        assert_eq!((nse.len(), bse.len()), (3, 1));
        for (file, exchange, underlying, key) in [
            (&nse, "NFO", "NIFTY", "nse_cm|Nifty 50"),
            (&nse, "NFO", "BANKNIFTY", "nse_cm|Nifty Bank"),
            (&nse, "NFO", "RELIANCE", "nse_cm|2885"),
            (&bse, "BFO", "SENSEX", "bse_cm|SENSEX"),
        ] {
            assert_eq!(file.underlying_key(exchange, underlying), Some(key));
        }
        for unknown in ["FINNIFTY", "SENSEX"] {
            assert_eq!(nse.underlying_key("NFO", unknown), None, "{unknown}");
        }
        let terms = nse.terms("NFO", "RELIANCE29DEC26FUT").expect("terms");
        assert_eq!((terms.lot_size, terms.freeze), (500, None));

        let cut = KOTAK_CONTRACTS.replace("dStrikePrice;", "dStrikePrice");
        assert_eq!(read(Exchange::Nse, &cut), Err(ListingFault::Unreadable));
        let none = read(Exchange::Mcx, KOTAK_CONTRACTS);
        assert_eq!(none, Err(ListingFault::NoContracts));
    }
}
