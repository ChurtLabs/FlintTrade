//! Names of instruments on other platforms.

use flinttrade_core::codes::Exchange;
use flinttrade_core::instrument::index::{IndexEntry, resolve_index};
use flinttrade_strategy::file::SymbolRef;

/// TradingView's names of indices that are not the exchange's own.
const INDICES: &[(&str, &str)] = &[
    ("CNXFINANCE", "FINNIFTY"),
    ("CNXMIDCAP", "NIFTYMIDCAP100"),
    ("CNXSMALLCAP", "NIFTYSMLCAP100"),
    ("NIFTY_MID_SELECT", "MIDCPNIFTY"),
];

fn index(name: &str) -> Option<&'static IndexEntry> {
    let known = INDICES.iter().find(|(own, _)| *own == name);
    let name = known.map_or(name, |(_, code)| code);
    resolve_index(name).or_else(|| resolve_index(&format!("NIFTY{}", name.strip_prefix("CNX")?)))
}

/// The instrument another platform calls `text`: `NSE:INFY`, `NSE:NIFTY`,
/// `NIFTY-NSE_INDEX`, `RELIANCE.NS` or a name alone.
///
/// # Errors
///
/// Why it can't be read, in plain words.
pub fn named(text: &str) -> Result<SymbolRef, String> {
    let text = text.trim().to_uppercase();
    let codes = |code: &str| match code {
        "NS" => Some(Exchange::Nse),
        "BO" => Some(Exchange::Bse),
        "IDX" => None,
        _ => Exchange::from_code(code).ok(),
    };
    let (exchange, name) = if let Some((exchange, name)) = text.split_once(':') {
        let exchange = codes(exchange).ok_or_else(|| {
            format!("it reads {text}, and FlintTrade has no prices of {exchange}")
        })?;
        (Some(exchange), name)
    } else if let Some((name, exchange)) = text
        .rsplit_once(['-', '.'])
        .and_then(|(name, code)| Some((name, codes(code)?)))
    {
        (Some(exchange), name)
    } else {
        (None, &*text)
    };
    if name.is_empty() || name.contains(['!', '/', '*', '+', ' ', '"', '\\', ':']) {
        return Err(format!(
            "it reads {text}, which is not one share or index FlintTrade knows"
        ));
    }
    let is_open = |on: Exchange| match exchange {
        None | Some(Exchange::NseIndex | Exchange::BseIndex) => true,
        Some(Exchange::Nse) => on == Exchange::NseIndex,
        Some(Exchange::Bse) => on == Exchange::BseIndex,
        Some(_) => false,
    };
    if let Some(index) = index(name).filter(|index| is_open(index.exchange)) {
        return Ok(SymbolRef {
            exchange: index.exchange,
            symbol: index.code.to_owned(),
        });
    }
    match exchange.unwrap_or(Exchange::Nse) {
        exchange @ (Exchange::Nse | Exchange::Bse) => Ok(SymbolRef {
            exchange,
            // TradingView has no & or - in its names, and writes _.
            symbol: match name {
                "M_M" => "M&M".to_owned(),
                "M_MFIN" => "M&MFIN".to_owned(),
                "J_KBANK" => "J&KBANK".to_owned(),
                _ => name.replace('_', "-"),
            },
        }),
        _ => Err(format!(
            "it reads {text}; only shares and indices of NSE and BSE can be read beside what a strategy trades"
        )),
    }
}

/// A short name for what is read from `of`, such as `nifty`.
pub fn short(of: &SymbolRef) -> String {
    let plain = |c: char| if c.is_ascii_alphanumeric() { c } else { '_' };
    let name: String = of.symbol.to_lowercase().chars().map(plain).collect();
    if name.starts_with(|c: char| c.is_ascii_digit()) {
        format!("of_{name}")
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_platforms_names_are_read() {
        for (text, expected) in [
            ("NSE:INFY", "NSE:INFY"),
            ("NSE:NIFTY", "NSE_INDEX:NIFTY"),
            ("NSE:BANKNIFTY", "NSE_INDEX:BANKNIFTY"),
            ("NSE:CNXIT", "NSE_INDEX:NIFTYIT"),
            ("NSE:CNXFINANCE", "NSE_INDEX:FINNIFTY"),
            ("NSE:NIFTY_MID_SELECT", "NSE_INDEX:MIDCPNIFTY"),
            ("BSE:SENSEX", "BSE_INDEX:SENSEX"),
            ("INDIAVIX", "NSE_INDEX:INDIAVIX"),
            ("NIFTY-NSE_INDEX", "NSE_INDEX:NIFTY"),
            ("reliance.ns", "NSE:RELIANCE"),
            ("INFY-NSE", "NSE:INFY"),
            ("BAJAJ-AUTO", "NSE:BAJAJ-AUTO"),
            ("NSE:BAJAJ_AUTO", "NSE:BAJAJ-AUTO"),
            ("NSE:M_M", "NSE:M&M"),
            ("TCS", "NSE:TCS"),
        ] {
            assert_eq!(
                named(text).map(|of| of.to_string()).as_deref(),
                Ok(expected)
            );
        }
        for (text, why) in [
            ("NASDAQ:AAPL", "no prices of NASDAQ"),
            ("NSE:NIFTY1!", "not one share or index"),
            ("NSE:INFY/NSE:TCS", "not one share or index"),
            ("MCX:GOLD", "only shares and indices"),
            ("", "not one share or index"),
        ] {
            assert!(named(text).unwrap_err().contains(why), "{text}");
        }
    }
}
