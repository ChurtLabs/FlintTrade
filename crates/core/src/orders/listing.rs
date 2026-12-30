//! Each contract's lot size, freeze and price step, from the broker's daily
//! contract file.
//!
//! [`ContractListing::from_upstox`] reads Upstox's instrument file for one
//! exchange (`NSE.json`, `BSE.json`) and keeps the lot size and the quantity
//! freeze of every equity and index future and option in it. An order's
//! quantity is checked against these terms and never against a lot size or a
//! freeze the order itself names.
//!
//! [`ContractListing::from_zerodha`] and [`ContractListing::from_tradesmart`]
//! read Zerodha's and TradeSmart's, for the names their orders and positions
//! carry.
//!
//! Only `NSE_FO` and `BSE_FO` rows are read. Whether the file, or an order,
//! counts a commodity or a currency contract in lots or in units is not
//! proven, so no terms are given for one and an order on it is refused.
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

use crate::codes::Exchange;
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
        Some((
            Key {
                exchange,
                underlying,
                kind,
                strike,
                expiry: expiry_date(&self.expiry)?,
            },
            ContractTerms {
                lot_size: whole(&self.lot_size)?,
                freeze: whole(&self.freeze_quantity),
            },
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

/// One line of Kite's file.
struct KiteRow {
    exchange: String,
    segment: String,
    symbol: String,
    name: String,
    expiry: String,
    strike: String,
    kind: String,
    lot: String,
}

impl KiteRow {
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
fn kite_rows(csv: &[u8]) -> Option<impl Iterator<Item = KiteRow>> {
    let rows = columns(csv, KITE_COLUMNS)?;
    Some(rows.map(
        |[exchange, segment, symbol, name, expiry, strike, kind, lot]| KiteRow {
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
            // The file gives it in paise.
            let step = positive(&row.tick_size).map(|paise| paise / Decimal::ONE_HUNDRED);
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

    /// What an order calls the instrument under the broker's `key`; `None`
    /// when it is not known, or orders take the key itself.
    #[must_use]
    pub fn trading_symbol(&self, key: &str) -> Option<&str> {
        self.traded.get(key)?.as_deref()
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
    fn commodity_and_currency_rows_give_no_terms() {
        let listing = listing(&[
            row("NSE_FO", "FUT", "NIFTY", DEC_29, 65),
            row("MCX_FO", "FUT", "CRUDEOIL", DEC_29, 100),
            row("NCD_FO", "FUT", "USDINR", DEC_29, 1),
        ]);
        assert_eq!(listing.len(), 1);
        assert_eq!(listing.terms("MCX", "CRUDEOIL29DEC26FUT"), None);
        assert_eq!(listing.terms("CDS", "USDINR29DEC26FUT"), None);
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
}
