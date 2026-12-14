//! Reading and writing contract symbols.
//!
//! Two spellings are in use, and a symbol's spelling is never guessed:
//!
//! - **Canonical**, FlintTrade's own: underlying, expiry as `DDMMMYY`, then
//!   the strike and `CE`/`PE`, or `FUT`. `NIFTY28MAR2420800CE`,
//!   `NIFTY28MAR24FUT`, `USDINR28MAR2485.5CE`. Today's Python reads and
//!   writes this one.
//! - **Exchange**, the trading symbols NSE, BSE and MCX list: a monthly
//!   contract is `YYMMM` (`NIFTY25APR24500CE`, `CRUDEOIL25APRFUT`), a weekly
//!   option is `YY`, one month character (`1`-`9`, `O`, `N`, `D`) and `DD`
//!   (`NIFTY2541724500CE`). Futures are always monthly.
//!
//! The same characters can mean different contracts in the two spellings
//! (`NIFTY25APR24500CE` is the April 2025 24500 call on the exchange, and
//! 25 April 2024's 500 call in the canonical spelling), so callers say
//! which one they hold.
//!
//! On the NSE and BSE cash segments every symbol is equity, even one that
//! ends in `CE` or `PE`: those segments list no options.

use rust_decimal::Decimal;
use time::{Date, Month};

use super::InstrumentError;
use super::expiry::{day_month_year, month_abbreviation, month_from_abbreviation};
use super::index::{INDICES, is_index_code, resolve_index};
use super::{InstrumentKind, SymbolStyle};
use crate::codes::{Exchange, OptionKind};

crate::codes::codes! {
    /// What a bare symbol looks like, read without its exchange. Kept for the
    /// callers of today's Python `detect_instrument_type`, whose codes these
    /// are; [`parse_symbol`] is the reading that knows the exchange.
    SymbolClass, "symbol class" {
        /// Anything else.
        Equity => "equity",
        /// A canonical option spelling.
        Option => "option",
        /// A canonical futures spelling.
        Future => "future",
        /// An index code or alias.
        Index => "index",
        /// A currency pair underlying.
        Currency => "currency",
        /// A commodity underlying.
        Commodity => "commodity",
    }
}

crate::codes::codes! {
    /// Which trading-hours class a commodity underlying belongs to.
    ///
    /// SEBI sets commodity trading hours by class (SEBI/HO/CDMRD/DMP/CIR/P/2018/146),
    /// and the exchanges' circulars name the class, not the contracts: NSE's
    /// winter hours (NSE/COM/76446) are for "internationally reference-able
    /// non-agri commodities".
    CommodityClass, "commodity class" {
        /// Bullion, base metals and energy: non-agricultural, priced against
        /// international benchmarks.
        NonAgri => "NON_AGRI",
        /// Agricultural.
        Agri => "AGRI",
    }
}

const CURRENCIES: &[&str] = &["USDINR", "EURINR", "GBPINR", "JPYINR", "USDCHF", "EURUSD"];

/// The commodity underlyings FlintTrade knows, with their class.
const COMMODITIES: &[(&str, CommodityClass)] = &[
    ("GOLD", CommodityClass::NonAgri),
    ("SILVER", CommodityClass::NonAgri),
    ("CRUDE", CommodityClass::NonAgri),
    ("CRUDEOIL", CommodityClass::NonAgri),
    ("COPPER", CommodityClass::NonAgri),
    ("ZINC", CommodityClass::NonAgri),
    ("LEAD", CommodityClass::NonAgri),
    ("ALUMINIUM", CommodityClass::NonAgri),
    ("NATURALGAS", CommodityClass::NonAgri),
    ("COTTON", CommodityClass::Agri),
    ("PEPPER", CommodityClass::Agri),
];

/// The class of a commodity underlying (`GOLD`, `CRUDEOIL`), read the way
/// [`classify_symbol`] reads a bare name; `None` for anything that is not a
/// commodity FlintTrade knows. A caller must not guess a class for an
/// unknown commodity.
#[must_use]
pub fn commodity_class(underlying: &str) -> Option<CommodityClass> {
    let value = normalise_symbol(underlying);
    COMMODITIES
        .iter()
        .find(|(name, _)| *name == value)
        .map(|&(_, class)| class)
}

/// When a contract expires, as far as its symbol says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContractExpiry {
    /// The symbol names the day.
    Date(Date),
    /// The symbol names only the month: the exchange's monthly expiry, whose
    /// day comes from the exchange calendar.
    Month {
        /// The calendar year.
        year: i32,
        /// The month.
        month: Month,
    },
    /// The symbol's expiry cannot be placed in a year (a canonical `24APR`
    /// or `APR`): the instrument master is needed.
    Unresolved,
}

/// A contract read from its symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContractSymbol {
    /// The underlying's code, such as `NIFTY` or `BAJAJ-AUTO`.
    pub underlying: String,
    /// The expiry characters as written, such as `24APR25`, `25APR` or `25417`.
    pub expiry_token: String,
    /// What the expiry characters mean.
    pub expiry: ContractExpiry,
    /// [`InstrumentKind::Future`], [`InstrumentKind::Call`] or
    /// [`InstrumentKind::Put`].
    pub kind: InstrumentKind,
    /// The strike, for an option.
    pub strike: Option<Decimal>,
}

/// A symbol read on a given exchange.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSymbol {
    /// What it is.
    pub kind: InstrumentKind,
    /// The equity symbol, index code or contract underlying.
    pub underlying: String,
    /// The contract fields, for a future or an option.
    pub contract: Option<ContractSymbol>,
}

fn upper(symbol: &str) -> String {
    symbol.trim().to_uppercase()
}

/// Today's Python index spelling: drops `_` and `-`, maps `NIFTY50` to
/// `NIFTY`, and returns an index code when the result is one. Anything else
/// comes back upper-cased with its punctuation.
fn index_spelling(symbol: &str) -> String {
    let value = upper(symbol);
    let compact: String = value.chars().filter(|c| !matches!(c, '_' | '-')).collect();
    if compact == "NIFTY50" {
        return "NIFTY".to_owned();
    }
    if is_index_code(&compact) {
        compact
    } else {
        value
    }
}

/// An underlying or equity symbol in FlintTrade's spelling.
///
/// Upper-cases and trims. An index code or any of its aliases in the index
/// table (`NIFTY 50`, `NIFTY_BANK`, `Bank Nifty`) becomes the code; every
/// other symbol keeps its punctuation (`BAJAJ-AUTO`, `M&M`).
#[must_use]
pub fn normalise_symbol(symbol: &str) -> String {
    match resolve_index(symbol) {
        Some(entry) => entry.code.to_owned(),
        None => index_spelling(symbol),
    }
}

/// Whether `name` can be an underlying in a contract symbol: letters, `&`
/// and inner hyphens.
fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
        && name
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b == b'&' || b == b'-')
}

fn is_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// The longest index code `prefix` starts with, and the day that follows it.
fn named_index_day(prefix: &str) -> Option<(&'static str, &str)> {
    let name = INDICES
        .iter()
        .map(|entry| entry.code)
        .filter(|code| prefix.starts_with(code))
        .max_by_key(|code| code.len())?;
    let day = &prefix[name.len()..];
    if day.len() > 2 || !(day.is_empty() || is_digits(day)) {
        return None;
    }
    Some((name, day))
}

/// The ways a canonical body splits into underlying, day and month, and the
/// rest, best first.
///
/// A month abbreviation inside an index name (`SEP` in `BSEPOWER`) stays with
/// the name: a known index comes before any generic split. Today's Python
/// tries only the first generic split, so it cannot read a stock whose name
/// holds a month (`INDIAMART`); the later splits here can.
fn month_splits(value: &str) -> Vec<(String, String, String)> {
    let mut splits = Vec::new();
    if !value.is_ascii() || value.len() < 4 {
        return splits;
    }
    let mut named = None;
    for offset in 1..=value.len() - 3 {
        let month = &value[offset..offset + 3];
        if month_from_abbreviation(month).is_none() {
            continue;
        }
        let prefix = &value[..offset];
        let rest = value[offset + 3..].to_owned();
        if let Some((name, day)) = named_index_day(prefix) {
            if named.is_none() {
                named = Some((name.to_owned(), format!("{day}{month}"), rest));
            }
            continue;
        }
        let name_end = prefix.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        let (name, day) = prefix.split_at(name_end);
        if !plain_name(name) || day.len() > 2 {
            continue;
        }
        splits.push((index_spelling(name), format!("{day}{month}"), rest));
    }
    if let Some(named) = named {
        splits.insert(0, named);
    }
    splits
}

/// A strike written as digits with an optional decimal part, above zero.
fn strike(text: &str) -> Option<Decimal> {
    let (integer, fraction) = match text.split_once('.') {
        Some((integer, fraction)) => (integer, Some(fraction)),
        None => (text, None),
    };
    if !is_digits(integer) || fraction.is_some_and(|f| !is_digits(f)) {
        return None;
    }
    let value: Decimal = text.parse().ok()?;
    (value > Decimal::ZERO).then(|| value.normalize())
}

fn option_kind(kind: &str) -> Option<OptionKind> {
    OptionKind::from_code(kind).ok()
}

/// What a canonical expiry token means: `24APR25` is a date, `APR25` a
/// month, `24APR` and `APR` cannot be placed.
fn canonical_expiry(token: &str) -> Option<ContractExpiry> {
    let year_at = token.len().checked_sub(2)?;
    let (head, year) = token.split_at(year_at);
    if is_digits(year) && head.len() >= 3 {
        let month_at = head.len() - 3;
        let (day, month) = head.split_at(month_at);
        if let Some(month) = month_from_abbreviation(month) {
            if day.is_empty() {
                let year = 2000 + i32::try_from(year.parse::<u32>().ok()?).ok()?;
                return Some(ContractExpiry::Month { year, month });
            }
            return day_month_year(token).map(ContractExpiry::Date);
        }
    }
    Some(ContractExpiry::Unresolved)
}

/// Reads a canonical option symbol such as `NIFTY28MAR2420800CE`.
///
/// Returns `None` when the symbol is not one, including a written date that
/// does not exist (`31FEB25`) and a zero strike.
#[must_use]
pub fn parse_canonical_option(symbol: &str) -> Option<ContractSymbol> {
    let value = upper(symbol);
    let kind = option_kind(value.get(value.len().checked_sub(2)?..)?)?;
    month_splits(&value[..value.len() - 2])
        .into_iter()
        .find_map(|(underlying, expiry, rest)| {
            if rest.len() < 3 || !is_digits(&rest[..2]) {
                return None;
            }
            let (year, strike_text) = rest.split_at(2);
            let strike = strike(strike_text)?;
            let token = format!("{expiry}{year}");
            Some(ContractSymbol {
                underlying,
                expiry: canonical_expiry(&token)?,
                expiry_token: token,
                kind: InstrumentKind::from(kind),
                strike: Some(strike),
            })
        })
}

/// Reads a canonical futures symbol such as `NIFTY28MAR24FUT`; the year may
/// be left out (`NIFTY24APRFUT`, `NIFTYAPRFUT`).
#[must_use]
pub fn parse_canonical_future(symbol: &str) -> Option<ContractSymbol> {
    let value = upper(symbol);
    let body = value.strip_suffix("FUT")?;
    month_splits(body)
        .into_iter()
        .find_map(|(underlying, expiry, year)| {
            if !year.is_empty() && (year.len() != 2 || !is_digits(&year)) {
                return None;
            }
            let token = format!("{expiry}{year}");
            Some(ContractSymbol {
                underlying,
                expiry: canonical_expiry(&token)?,
                expiry_token: token,
                kind: InstrumentKind::Future,
                strike: None,
            })
        })
}

/// The underlyings an exchange body may start with: index codes first,
/// longest first, then the plain name before the first digit after a letter.
fn exchange_underlyings(body: &str) -> Vec<&str> {
    let mut names: Vec<&str> = INDICES
        .iter()
        .map(|entry| entry.code)
        .filter(|code| body.starts_with(code))
        .collect();
    names.sort_by_key(|code| std::cmp::Reverse(code.len()));
    // A stock may start with digits (360ONE); its name ends before the first
    // digit that follows a letter.
    let lead = body.len() - body.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let tail = body[lead..]
        .find(|c: char| c.is_ascii_digit())
        .map_or(body.len(), |at| lead + at);
    let name = &body[..tail];
    if tail > lead && plain_name(&body[lead..tail]) && !names.contains(&name) {
        names.push(name);
    }
    names
}

fn two_digit_year(text: &str) -> Option<i32> {
    is_digits(text)
        .then(|| text.parse::<i32>().ok())
        .flatten()
        .map(|year| 2000 + year)
}

fn weekly_month(code: u8) -> Option<Month> {
    let number = match code {
        b'1'..=b'9' => code - b'0',
        b'O' => 10,
        b'N' => 11,
        b'D' => 12,
        _ => return None,
    };
    Month::try_from(number).ok()
}

fn weekly_code(month: Month) -> char {
    match u8::from(month) {
        10 => 'O',
        11 => 'N',
        12 => 'D',
        number => char::from(b'0' + number),
    }
}

/// Reads an exchange trading symbol: `NIFTY25APR24500CE` (monthly option),
/// `NIFTY2541724500CE` (weekly option), `CRUDEOIL25APRFUT` (future).
#[must_use]
pub fn parse_exchange_contract(symbol: &str) -> Option<ContractSymbol> {
    let value = upper(symbol);
    if !value.is_ascii() {
        return None;
    }
    if let Some(body) = value.strip_suffix("FUT") {
        return exchange_underlyings(body).into_iter().find_map(|name| {
            let rest = &body[name.len()..];
            if rest.len() != 5 {
                return None;
            }
            let year = two_digit_year(&rest[..2])?;
            let month = month_from_abbreviation(&rest[2..])?;
            Some(ContractSymbol {
                underlying: name.to_owned(),
                expiry_token: rest.to_owned(),
                expiry: ContractExpiry::Month { year, month },
                kind: InstrumentKind::Future,
                strike: None,
            })
        });
    }
    let kind = option_kind(value.get(value.len().checked_sub(2)?..)?)?;
    let body = &value[..value.len() - 2];
    exchange_underlyings(body).into_iter().find_map(|name| {
        let rest = &body[name.len()..];
        if rest.len() < 6 {
            return None;
        }
        let year = two_digit_year(&rest[..2])?;
        let (token, expiry, strike_text) = if let Some(month) = month_from_abbreviation(&rest[2..5])
        {
            (
                &rest[..5],
                ContractExpiry::Month { year, month },
                &rest[5..],
            )
        } else {
            let month = weekly_month(rest.as_bytes()[2])?;
            let day = &rest[3..5];
            if !is_digits(day) {
                return None;
            }
            let date = Date::from_calendar_date(year, month, day.parse().ok()?).ok()?;
            (&rest[..5], ContractExpiry::Date(date), &rest[5..])
        };
        Some(ContractSymbol {
            underlying: name.to_owned(),
            expiry_token: token.to_owned(),
            expiry,
            kind: InstrumentKind::from(kind),
            strike: Some(strike(strike_text)?),
        })
    })
}

/// Reads a contract symbol in the given spelling.
#[must_use]
pub fn parse_contract(style: SymbolStyle, symbol: &str) -> Option<ContractSymbol> {
    match style {
        SymbolStyle::Canonical => {
            parse_canonical_option(symbol).or_else(|| parse_canonical_future(symbol))
        }
        SymbolStyle::Exchange => parse_exchange_contract(symbol),
    }
}

/// Reads `symbol` as listed on `exchange`.
///
/// - NSE and BSE cash: always equity, whatever the symbol ends with.
/// - Index segments: an index, by its code where the index table knows it.
/// - Derivative segments: a future or option in the given spelling.
///
/// # Errors
///
/// [`InstrumentError::BadSymbol`] for an empty symbol, or a derivative
/// segment symbol that is not a contract in `style`.
pub fn parse_symbol(
    exchange: Exchange,
    symbol: &str,
    style: SymbolStyle,
) -> Result<ParsedSymbol, InstrumentError> {
    let bad = || InstrumentError::BadSymbol {
        style,
        symbol: symbol.to_owned(),
    };
    let value = upper(symbol);
    if value.is_empty() || value.chars().any(char::is_control) {
        return Err(bad());
    }
    match exchange {
        Exchange::Nse | Exchange::Bse => Ok(ParsedSymbol {
            kind: InstrumentKind::Equity,
            underlying: value,
            contract: None,
        }),
        _ if exchange.is_quote_only() => Ok(ParsedSymbol {
            kind: InstrumentKind::Index,
            underlying: normalise_symbol(&value),
            contract: None,
        }),
        _ => {
            let contract = parse_contract(style, &value).ok_or_else(bad)?;
            Ok(ParsedSymbol {
                kind: contract.kind,
                underlying: contract.underlying.clone(),
                contract: Some(contract),
            })
        }
    }
}

/// What a bare symbol looks like, without its exchange.
///
/// Prefer [`parse_symbol`], which knows that NSE and BSE cash list no
/// options.
#[must_use]
pub fn classify_symbol(symbol: &str) -> SymbolClass {
    if parse_canonical_option(symbol).is_some() {
        return SymbolClass::Option;
    }
    if parse_canonical_future(symbol).is_some() {
        return SymbolClass::Future;
    }
    let value = normalise_symbol(symbol);
    if is_index_code(&value) {
        SymbolClass::Index
    } else if CURRENCIES.contains(&value.as_str()) {
        SymbolClass::Currency
    } else if COMMODITIES.iter().any(|(name, _)| *name == value) {
        SymbolClass::Commodity
    } else {
        SymbolClass::Equity
    }
}

/// A strike as symbols write it: no trailing zeros, no exponent.
#[must_use]
pub fn strike_text(strike: Decimal) -> String {
    strike.normalize().to_string()
}

/// Joins canonical option parts, upper-cased: `NIFTY` + `24APR25` +
/// `22000` + `CE`.
#[must_use]
pub fn format_option_symbol(
    underlying: &str,
    expiry: &str,
    strike: Decimal,
    kind: OptionKind,
) -> String {
    format!(
        "{}{}{}{}",
        underlying.to_uppercase(),
        expiry.to_uppercase(),
        strike_text(strike),
        kind.code()
    )
}

/// Joins canonical futures parts, upper-cased: `NIFTY` + `24APR25` + `FUT`.
#[must_use]
pub fn format_future_symbol(underlying: &str, expiry: &str) -> String {
    format!("{}{}FUT", underlying.to_uppercase(), expiry.to_uppercase())
}

/// Writes a contract in the given spelling.
///
/// Canonical needs a day or a month; exchange futures need a month (they are
/// always monthly), and an exchange option with a day is written weekly.
///
/// # Errors
///
/// [`InstrumentError::Invalid`] when the spelling cannot express the contract,
/// or an option has no strike.
pub fn format_contract(
    style: SymbolStyle,
    contract: &ContractSymbol,
) -> Result<String, InstrumentError> {
    let invalid = |reason| InstrumentError::Invalid {
        field: "contract",
        reason,
    };
    let expiry = match (style, contract.expiry, contract.kind) {
        (SymbolStyle::Canonical, ContractExpiry::Date(date), _) => {
            super::expiry::format_day_month_year(date)
        }
        (SymbolStyle::Canonical, ContractExpiry::Month { year, month }, _) => {
            format!("{}{:02}", month_abbreviation(month), year.rem_euclid(100))
        }
        (SymbolStyle::Exchange, ContractExpiry::Month { year, month }, _) => {
            format!("{:02}{}", year.rem_euclid(100), month_abbreviation(month))
        }
        (SymbolStyle::Exchange, ContractExpiry::Date(date), kind)
            if kind != InstrumentKind::Future =>
        {
            format!(
                "{:02}{}{:02}",
                date.year().rem_euclid(100),
                weekly_code(date.month()),
                date.day()
            )
        }
        (SymbolStyle::Exchange, ContractExpiry::Date(_), _) => {
            return Err(invalid("exchange futures are monthly"));
        }
        (_, ContractExpiry::Unresolved, _) => return Err(invalid("the expiry has no year")),
    };
    match contract.kind.option_kind() {
        Some(kind) => {
            let strike = contract
                .strike
                .ok_or_else(|| invalid("an option needs a strike"))?;
            Ok(format_option_symbol(
                &contract.underlying,
                &expiry,
                strike,
                kind,
            ))
        }
        None if contract.kind == InstrumentKind::Future => {
            Ok(format_future_symbol(&contract.underlying, &expiry))
        }
        None => Err(invalid("only futures and options have contract symbols")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    fn dec(text: &str) -> Decimal {
        text.parse().unwrap()
    }

    #[test]
    fn commodity_classes() {
        for name in [
            "GOLD",
            "silver",
            "CRUDEOIL",
            "NATURALGAS",
            "COPPER",
            "ALUMINIUM",
        ] {
            assert_eq!(
                commodity_class(name),
                Some(CommodityClass::NonAgri),
                "{name}"
            );
            assert_eq!(classify_symbol(name), SymbolClass::Commodity, "{name}");
        }
        for name in ["COTTON", "PEPPER"] {
            assert_eq!(commodity_class(name), Some(CommodityClass::Agri), "{name}");
        }
        for name in ["RELIANCE", "NIFTY", "USDINR", "ELECMBL", ""] {
            assert_eq!(commodity_class(name), None, "{name}");
        }
        for class in CommodityClass::ALL {
            assert_eq!(CommodityClass::from_code(class.code()), Ok(*class));
        }
    }

    #[test]
    fn exchange_monthly_and_weekly_options() {
        let monthly = parse_exchange_contract("NIFTY25APR24500CE").unwrap();
        assert_eq!(monthly.underlying, "NIFTY");
        assert_eq!(
            monthly.expiry,
            ContractExpiry::Month {
                year: 2025,
                month: Month::April
            }
        );
        assert_eq!(monthly.strike, Some(dec("24500")));
        assert_eq!(monthly.kind, InstrumentKind::Call);

        let weekly = parse_exchange_contract("NIFTY2541724500PE").unwrap();
        assert_eq!(weekly.expiry, ContractExpiry::Date(date!(2025 - 04 - 17)));
        assert_eq!(weekly.strike, Some(dec("24500")));
        assert_eq!(weekly.kind, InstrumentKind::Put);

        let october = parse_exchange_contract("BANKNIFTY25O0855000CE").unwrap();
        assert_eq!(october.expiry, ContractExpiry::Date(date!(2025 - 10 - 08)));

        let sensex = parse_exchange_contract("SENSEX2541580000CE").unwrap();
        assert_eq!(sensex.underlying, "SENSEX");
        assert_eq!(sensex.expiry, ContractExpiry::Date(date!(2025 - 04 - 15)));
        let sensex50 = parse_exchange_contract("SENSEX502541525000CE").unwrap();
        assert_eq!(sensex50.underlying, "SENSEX50");
        assert_eq!(sensex50.strike, Some(dec("25000")));
    }

    #[test]
    fn exchange_futures_and_commodities() {
        for (symbol, underlying) in [
            ("NIFTY25APRFUT", "NIFTY"),
            ("CRUDEOIL25APRFUT", "CRUDEOIL"),
            ("GOLDM25JUNFUT", "GOLDM"),
            ("BAJAJ-AUTO25APRFUT", "BAJAJ-AUTO"),
            ("M&M25APRFUT", "M&M"),
            ("360ONE25APRFUT", "360ONE"),
        ] {
            let parsed = parse_exchange_contract(symbol).unwrap();
            assert_eq!(parsed.underlying, underlying, "{symbol}");
            assert_eq!(parsed.kind, InstrumentKind::Future);
        }
        let crude = parse_exchange_contract("CRUDEOIL25APR5000CE").unwrap();
        assert_eq!(crude.strike, Some(dec("5000")));
        let usd = parse_exchange_contract("USDINR25APR83.25PE").unwrap();
        assert_eq!(usd.strike, Some(dec("83.25")));
    }

    #[test]
    fn exchange_refuses_what_is_not_listed() {
        for symbol in [
            "NIFTY2541724500FUT",
            "NIFTY2523024500CE",
            "NIFTY25P1724500CE",
            "NIFTY25APR0CE",
            "NIFTY25APRCE",
            "NIFTY25AP",
            "RELIANCE",
            "ACE",
        ] {
            assert!(parse_exchange_contract(symbol).is_none(), "{symbol}");
        }
    }

    #[test]
    fn cash_segments_never_hold_options() {
        for symbol in ["ACE", "SPACE", "NIFTY24APR2522000CE", "NIFTY2541724500CE"] {
            for exchange in [Exchange::Nse, Exchange::Bse] {
                for style in SymbolStyle::ALL {
                    let parsed = parse_symbol(exchange, symbol, *style).unwrap();
                    assert_eq!(parsed.kind, InstrumentKind::Equity, "{symbol}");
                    assert!(parsed.contract.is_none());
                }
            }
        }
        assert!(parse_symbol(Exchange::Nfo, "ACE", SymbolStyle::Canonical).is_err());
        assert!(parse_symbol(Exchange::Nse, "  ", SymbolStyle::Canonical).is_err());
    }

    #[test]
    fn index_segments_hold_index_codes() {
        let parsed = parse_symbol(Exchange::NseIndex, "Nifty Bank", SymbolStyle::Exchange).unwrap();
        assert_eq!(parsed.kind, InstrumentKind::Index);
        assert_eq!(parsed.underlying, "BANKNIFTY");
    }

    #[test]
    fn canonical_refuses_impossible_contracts() {
        assert!(parse_canonical_option("NIFTY31FEB2522000CE").is_none());
        assert!(parse_canonical_option("NIFTY24APR22000CE").is_none());
        assert!(parse_canonical_future("NIFTY31FEB25FUT").is_none());
        let fut = parse_canonical_future("NIFTY24APRFUT").unwrap();
        assert_eq!(fut.expiry, ContractExpiry::Unresolved);
        let month = parse_canonical_future("NIFTYSEP24FUT").unwrap();
        assert_eq!(
            month.expiry,
            ContractExpiry::Month {
                year: 2024,
                month: Month::September
            }
        );
    }

    #[test]
    fn formats_each_spelling() {
        let weekly = parse_exchange_contract("NIFTY25D1124500CE").unwrap();
        assert_eq!(
            format_contract(SymbolStyle::Exchange, &weekly).unwrap(),
            "NIFTY25D1124500CE"
        );
        assert_eq!(
            format_contract(SymbolStyle::Canonical, &weekly).unwrap(),
            "NIFTY11DEC2524500CE"
        );
        let future = parse_exchange_contract("CRUDEOIL25APRFUT").unwrap();
        assert_eq!(
            format_contract(SymbolStyle::Canonical, &future).unwrap(),
            "CRUDEOILAPR25FUT"
        );
        let unresolved = parse_canonical_future("NIFTY24APRFUT").unwrap();
        assert!(format_contract(SymbolStyle::Canonical, &unresolved).is_err());
        let dated = parse_canonical_future("NIFTY24APR25FUT").unwrap();
        assert!(format_contract(SymbolStyle::Exchange, &dated).is_err());
    }

    #[test]
    fn normalises_through_the_index_table() {
        assert_eq!(normalise_symbol(" nifty 50 "), "NIFTY");
        assert_eq!(normalise_symbol("NIFTY_BANK"), "BANKNIFTY");
        assert_eq!(normalise_symbol("bajaj-auto"), "BAJAJ-AUTO");
        assert_eq!(normalise_symbol("M&M"), "M&M");
    }
}
