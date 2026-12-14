//! Contract spellings, as the order tables read them.
//!
//! The order rules, charges and freeze tables are keyed by FlintTrade's
//! compact contract spelling: `NIFTY25NOV2624000CE` for an option (underlying,
//! optional day, month, two-digit year, strike, CE or PE) and `NIFTY26DECFUT`
//! for a future. These parsers follow `flinttrade_core.symbol_utils` exactly,
//! including its rule that a month abbreviation inside a known index name
//! (SEP in BSEPOWER) belongs to the name. They give way to the instruments
//! module once that lands, where identity is the exchange segment and token.

/// Compact NSE and BSE index names. Derivative parsing uses this list to tell
/// an index contract from a stock contract.
pub const INDEX_UNDERLYINGS: &[&str] = &[
    "BANKEX",
    "BANKNIFTY",
    "BSE100",
    "BSE150MIDCAPINDEX",
    "BSE200",
    "BSE250LARGEMIDCAPINDEX",
    "BSE400MIDSMALLCAPINDEX",
    "BSE500",
    "BSEAUTO",
    "BSECAPITALGOODS",
    "BSECARBONEX",
    "BSECONSUMERDURABLES",
    "BSECPSE",
    "BSEDOLLEX100",
    "BSEDOLLEX200",
    "BSEDOLLEX30",
    "BSEENERGY",
    "BSEFASTMOVINGCONSUMERGOODS",
    "BSEFINANCIALSERVICES",
    "BSEGREENEX",
    "BSEHEALTHCARE",
    "BSEINDIAINFRASTRUCTUREINDEX",
    "BSEINDUSTRIALS",
    "BSEINFORMATIONTECHNOLOGY",
    "BSEIPO",
    "BSELARGECAP",
    "BSEMETAL",
    "BSEMIDCAP",
    "BSEMIDCAPSELECTINDEX",
    "BSEOIL&GAS",
    "BSEPOWER",
    "BSEPSU",
    "BSEREALTY",
    "BSESENSEXNEXT50",
    "BSESMALLCAP",
    "BSESMALLCAPSELECTINDEX",
    "BSESMEIPO",
    "BSETECK",
    "BSETELECOM",
    "FINNIFTY",
    "HANGSENGBEESNAV",
    "INDIAVIX",
    "MIDCPNIFTY",
    "NIFTY",
    "NIFTY100",
    "NIFTY100EQLWGT",
    "NIFTY100LIQ15",
    "NIFTY100LOWVOL30",
    "NIFTY100QUALTY30",
    "NIFTY200",
    "NIFTY200QUALTY30",
    "NIFTY500",
    "NIFTY50DIVPOINT",
    "NIFTY50EQLWGT",
    "NIFTY50PR1XINV",
    "NIFTY50PR2XLEV",
    "NIFTY50TR1XINV",
    "NIFTY50TR2XLEV",
    "NIFTY50VALUE20",
    "NIFTYALPHA50",
    "NIFTYAUTO",
    "NIFTYCOMMODITIES",
    "NIFTYCONSUMPTION",
    "NIFTYCPSE",
    "NIFTYDIVOPPS50",
    "NIFTYENERGY",
    "NIFTYFMCG",
    "NIFTYFPI",
    "NIFTYGROWSECT15",
    "NIFTYGS10YR",
    "NIFTYGS10YRCLN",
    "NIFTYGS1115YR",
    "NIFTYGS15YRPLUS",
    "NIFTYGS48YR",
    "NIFTYGS813YR",
    "NIFTYGSCOMPSITE",
    "NIFTYINFRA",
    "NIFTYIT",
    "NIFTYMEDIA",
    "NIFTYMETAL",
    "NIFTYMIDCAP100",
    "NIFTYMIDCAP150",
    "NIFTYMIDCAP50",
    "NIFTYMIDLIQ15",
    "NIFTYMIDSML400",
    "NIFTYMNC",
    "NIFTYNXT50",
    "NIFTYPHARMA",
    "NIFTYPSE",
    "NIFTYPSUBANK",
    "NIFTYPVTBANK",
    "NIFTYREALTY",
    "NIFTYSERVSECTOR",
    "NIFTYSMLCAP100",
    "NIFTYSMLCAP250",
    "NIFTYSMLCAP50",
    "SENSEX",
    "SENSEX50",
];

const MONTHS: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];

/// The month number (1 to 12) of a three-letter upper-case abbreviation.
#[must_use]
pub fn month_number(abbreviation: &str) -> Option<u8> {
    MONTHS
        .iter()
        .position(|&month| month == abbreviation)
        .and_then(|index| u8::try_from(index + 1).ok())
}

/// The parts of an option spelling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionParts {
    /// Underlying name, such as `NIFTY`.
    pub underlying: String,
    /// Day (if any), month and two-digit year, such as `25NOV26` or `NOV26`.
    pub expiry: String,
    /// Strike as spelt, such as `24000` or `24500.5`.
    pub strike: String,
    /// `CE` or `PE`.
    pub option_type: String,
}

/// The parts of a futures spelling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FutureParts {
    /// Underlying name.
    pub underlying: String,
    /// Day (if any), month and year (if any), such as `26DEC` or `DEC26`.
    pub expiry: String,
}

fn upper_trim(symbol: &str) -> Vec<char> {
    symbol.trim().to_uppercase().chars().collect()
}

fn text(chars: &[char]) -> String {
    chars.iter().collect()
}

fn all_digits(chars: &[char]) -> bool {
    !chars.is_empty() && chars.iter().all(char::is_ascii_digit)
}

/// Resolves the NIFTY50 alias and index spellings with `_` or `-`, keeping
/// any other symbol as it is (upper-cased and trimmed).
#[must_use]
pub fn normalize_symbol(symbol: &str) -> String {
    let value = symbol.trim().to_uppercase();
    let index: String = value.chars().filter(|&c| c != '_' && c != '-').collect();
    if index == "NIFTY50" {
        return "NIFTY".to_owned();
    }
    if INDEX_UNDERLYINGS.contains(&index.as_str()) {
        index
    } else {
        value
    }
}

/// Splits a known index name from a following day of at most two digits,
/// longest name first.
fn named_index_day(prefix: &[char]) -> Option<(String, Vec<char>)> {
    let prefix_text = text(prefix);
    let matched = INDEX_UNDERLYINGS
        .iter()
        .filter(|name| prefix_text.starts_with(*name))
        .max_by_key(|name| name.len())?;
    let day = &prefix[matched.chars().count()..];
    if day.len() > 2 || (!day.is_empty() && !all_digits(day)) {
        return None;
    }
    Some(((*matched).to_owned(), day.to_vec()))
}

/// Separates a derivative spelling into underlying, day-and-month and the
/// rest. A known index name wins over an earlier generic match.
fn split_month(value: &[char]) -> Option<(String, String, Vec<char>)> {
    let mut generic: Option<(String, String, Vec<char>)> = None;
    let end = value.len().saturating_sub(2);
    for offset in 1..end {
        let month = text(&value[offset..offset + 3]);
        if month_number(&month).is_none() {
            continue;
        }
        let prefix = &value[..offset];
        if let Some((name, day)) = named_index_day(prefix) {
            return Some((name, text(&day) + &month, value[offset + 3..].to_vec()));
        }
        if generic.is_some() {
            continue;
        }
        let mut name_end = prefix.len();
        while name_end > 0 && prefix[name_end - 1].is_ascii_digit() {
            name_end -= 1;
        }
        let (name, day) = prefix.split_at(name_end);
        if name.is_empty() || name.iter().any(|&c| !(c.is_alphabetic() || c == '&')) {
            continue;
        }
        if day.len() > 2 {
            continue;
        }
        generic = Some((
            normalize_symbol(&text(name)),
            text(day) + &month,
            value[offset + 3..].to_vec(),
        ));
    }
    generic
}

/// Decomposes an option spelling: `underlying[day]month-year-strike-CE/PE`.
#[must_use]
pub fn parse_option_symbol(symbol: &str) -> Option<OptionParts> {
    let value = upper_trim(symbol);
    if value.len() < 2 {
        return None;
    }
    let (body, kind) = value.split_at(value.len() - 2);
    let kind = text(kind);
    if kind != "CE" && kind != "PE" {
        return None;
    }
    let (underlying, expiry, remainder) = split_month(body)?;
    if remainder.len() < 2 {
        return None;
    }
    let (year, strike) = remainder.split_at(2);
    if !all_digits(year) || strike.is_empty() {
        return None;
    }
    let strike_text = text(strike);
    let (integer, fraction) = match strike_text.split_once('.') {
        Some((integer, fraction)) => (integer, Some(fraction)),
        None => (strike_text.as_str(), None),
    };
    let digits = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit());
    if !digits(integer) || fraction.is_some_and(|part| !digits(part)) {
        return None;
    }
    Some(OptionParts {
        underlying,
        expiry: expiry + &text(year),
        strike: strike_text,
        option_type: kind,
    })
}

/// Decomposes a futures spelling with an optional two-digit year.
#[must_use]
pub fn parse_future_symbol(symbol: &str) -> Option<FutureParts> {
    let value = upper_trim(symbol);
    if value.len() < 3 || text(&value[value.len() - 3..]) != "FUT" {
        return None;
    }
    let (underlying, expiry, year) = split_month(&value[..value.len() - 3])?;
    if !year.is_empty() && !(year.len() == 2 && all_digits(&year)) {
        return None;
    }
    Some(FutureParts {
        underlying,
        expiry: expiry + &text(&year),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_and_futures_parse() {
        let option = parse_option_symbol("NIFTY25NOV2624000CE").expect("option");
        assert_eq!(option.underlying, "NIFTY");
        assert_eq!(option.expiry, "25NOV26");
        assert_eq!(option.strike, "24000");
        let future = parse_future_symbol("CRUDEOIL26DECFUT").expect("future");
        assert_eq!(future.underlying, "CRUDEOIL");
        assert_eq!(future.expiry, "26DEC");
    }

    #[test]
    fn a_cash_name_ending_in_ce_is_not_an_option() {
        assert_eq!(parse_option_symbol("RELIANCE"), None);
        assert_eq!(parse_option_symbol("TATACONSUMCE"), None);
    }

    #[test]
    fn a_month_inside_an_index_name_stays_with_the_name() {
        let option = parse_option_symbol("BSEPOWER26SEP26500CE").expect("option");
        assert_eq!(option.underlying, "BSEPOWER");
        assert_eq!(option.expiry, "26SEP26");
    }
}
