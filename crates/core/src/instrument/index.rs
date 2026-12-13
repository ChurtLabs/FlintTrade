//! The one table of index names.
//!
//! Every index FlintTrade knows has one code here: the compact name the
//! exchanges use for its derivatives and quotes (`NIFTY`, `BANKNIFTY`,
//! `SENSEX`). Exchange and broker spellings of the same index, such as
//! `NIFTY 50` or `NIFTY BANK`, are aliases of that code. Before this table,
//! the backend kept several partial lists that did not agree; they are listed
//! in the known-failures register in `docs/RUST.md`.

use crate::codes::Exchange;

/// One index: its code, where it is quoted and where its derivatives trade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexEntry {
    /// The compact code, such as `BANKNIFTY`.
    pub code: &'static str,
    /// The quote-only segment the index is published on.
    pub exchange: Exchange,
    /// The segment its futures and options trade on, if any.
    pub derivatives: Option<Exchange>,
    /// Other spellings in use, such as the exchange's own index name.
    pub aliases: &'static [&'static str],
}

const fn nse(code: &'static str) -> IndexEntry {
    IndexEntry {
        code,
        exchange: Exchange::NseIndex,
        derivatives: None,
        aliases: &[],
    }
}

const fn bse(code: &'static str) -> IndexEntry {
    IndexEntry {
        code,
        exchange: Exchange::BseIndex,
        derivatives: None,
        aliases: &[],
    }
}

const fn named(mut entry: IndexEntry, aliases: &'static [&'static str]) -> IndexEntry {
    entry.aliases = aliases;
    entry
}

const fn traded(mut entry: IndexEntry, segment: Exchange) -> IndexEntry {
    entry.derivatives = Some(segment);
    entry
}

/// Every index, in code order.
pub const INDICES: &[IndexEntry] = &[
    traded(
        named(bse("BANKEX"), &["BSE BANKEX", "S&P BSE BANKEX"]),
        Exchange::Bfo,
    ),
    traded(
        named(nse("BANKNIFTY"), &["NIFTY BANK", "BANK NIFTY"]),
        Exchange::Nfo,
    ),
    bse("BSE100"),
    bse("BSE150MIDCAPINDEX"),
    bse("BSE200"),
    bse("BSE250LARGEMIDCAPINDEX"),
    bse("BSE400MIDSMALLCAPINDEX"),
    bse("BSE500"),
    bse("BSEAUTO"),
    bse("BSECAPITALGOODS"),
    bse("BSECARBONEX"),
    bse("BSECONSUMERDURABLES"),
    bse("BSECPSE"),
    bse("BSEDOLLEX100"),
    bse("BSEDOLLEX200"),
    bse("BSEDOLLEX30"),
    bse("BSEENERGY"),
    bse("BSEFASTMOVINGCONSUMERGOODS"),
    bse("BSEFINANCIALSERVICES"),
    bse("BSEGREENEX"),
    bse("BSEHEALTHCARE"),
    bse("BSEINDIAINFRASTRUCTUREINDEX"),
    bse("BSEINDUSTRIALS"),
    bse("BSEINFORMATIONTECHNOLOGY"),
    bse("BSEIPO"),
    bse("BSELARGECAP"),
    bse("BSEMETAL"),
    bse("BSEMIDCAP"),
    bse("BSEMIDCAPSELECTINDEX"),
    bse("BSEOIL&GAS"),
    bse("BSEPOWER"),
    bse("BSEPSU"),
    bse("BSEREALTY"),
    bse("BSESENSEXNEXT50"),
    bse("BSESMALLCAP"),
    bse("BSESMALLCAPSELECTINDEX"),
    bse("BSESMEIPO"),
    bse("BSETECK"),
    bse("BSETELECOM"),
    traded(
        named(
            nse("FINNIFTY"),
            &["NIFTY FIN SERVICE", "NIFTY FINANCIAL SERVICES"],
        ),
        Exchange::Nfo,
    ),
    nse("HANGSENGBEESNAV"),
    named(nse("INDIAVIX"), &["INDIA VIX"]),
    traded(
        named(
            nse("MIDCPNIFTY"),
            &["NIFTY MID SELECT", "NIFTY MIDCAP SELECT"],
        ),
        Exchange::Nfo,
    ),
    traded(named(nse("NIFTY"), &["NIFTY 50"]), Exchange::Nfo),
    named(nse("NIFTY100"), &["NIFTY 100"]),
    nse("NIFTY100EQLWGT"),
    nse("NIFTY100LIQ15"),
    nse("NIFTY100LOWVOL30"),
    nse("NIFTY100QUALTY30"),
    named(nse("NIFTY200"), &["NIFTY 200"]),
    nse("NIFTY200QUALTY30"),
    named(nse("NIFTY500"), &["NIFTY 500"]),
    nse("NIFTY50DIVPOINT"),
    nse("NIFTY50EQLWGT"),
    nse("NIFTY50PR1XINV"),
    nse("NIFTY50PR2XLEV"),
    nse("NIFTY50TR1XINV"),
    nse("NIFTY50TR2XLEV"),
    nse("NIFTY50VALUE20"),
    nse("NIFTYALPHA50"),
    named(nse("NIFTYAUTO"), &["NIFTY AUTO"]),
    nse("NIFTYCOMMODITIES"),
    nse("NIFTYCONSUMPTION"),
    named(nse("NIFTYCPSE"), &["NIFTY CPSE"]),
    nse("NIFTYDIVOPPS50"),
    named(nse("NIFTYENERGY"), &["NIFTY ENERGY"]),
    named(nse("NIFTYFMCG"), &["NIFTY FMCG"]),
    nse("NIFTYFPI"),
    nse("NIFTYGROWSECT15"),
    nse("NIFTYGS10YR"),
    nse("NIFTYGS10YRCLN"),
    nse("NIFTYGS1115YR"),
    nse("NIFTYGS15YRPLUS"),
    nse("NIFTYGS48YR"),
    nse("NIFTYGS813YR"),
    nse("NIFTYGSCOMPSITE"),
    named(nse("NIFTYINFRA"), &["NIFTY INFRA"]),
    named(nse("NIFTYIT"), &["NIFTY IT"]),
    named(nse("NIFTYMEDIA"), &["NIFTY MEDIA"]),
    named(nse("NIFTYMETAL"), &["NIFTY METAL"]),
    named(nse("NIFTYMIDCAP100"), &["NIFTY MIDCAP 100"]),
    nse("NIFTYMIDCAP150"),
    nse("NIFTYMIDCAP50"),
    nse("NIFTYMIDLIQ15"),
    nse("NIFTYMIDSML400"),
    nse("NIFTYMNC"),
    traded(named(nse("NIFTYNXT50"), &["NIFTY NEXT 50"]), Exchange::Nfo),
    named(nse("NIFTYPHARMA"), &["NIFTY PHARMA"]),
    named(nse("NIFTYPSE"), &["NIFTY PSE"]),
    named(nse("NIFTYPSUBANK"), &["NIFTY PSU BANK"]),
    nse("NIFTYPVTBANK"),
    named(nse("NIFTYREALTY"), &["NIFTY REALTY"]),
    nse("NIFTYSERVSECTOR"),
    nse("NIFTYSMLCAP100"),
    nse("NIFTYSMLCAP250"),
    nse("NIFTYSMLCAP50"),
    traded(
        named(bse("SENSEX"), &["BSE SENSEX", "S&P BSE SENSEX"]),
        Exchange::Bfo,
    ),
    traded(bse("SENSEX50"), Exchange::Bfo),
];

/// Upper-cases, trims and collapses runs of whitespace to one space.
fn spelling(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase()
}

/// Removes the separators people put inside index names.
fn compact(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, ' ' | '_' | '-'))
        .collect()
}

/// The entry whose code is exactly `code`.
#[must_use]
pub fn index_by_code(code: &str) -> Option<&'static IndexEntry> {
    INDICES.iter().find(|entry| entry.code == code)
}

/// Finds an index by its code or any alias, ignoring case, surrounding
/// spaces and the separators ` `, `_` and `-`.
///
/// `NIFTY 50`, `nifty-50`, `NIFTY_BANK` and `Bank Nifty` all resolve.
/// An equity symbol, or any name not in [`INDICES`], gives `None`.
#[must_use]
pub fn resolve_index(name: &str) -> Option<&'static IndexEntry> {
    let spelt = spelling(name);
    if spelt.is_empty() {
        return None;
    }
    let exact = INDICES
        .iter()
        .find(|entry| entry.code == spelt || entry.aliases.contains(&spelt.as_str()));
    if exact.is_some() {
        return exact;
    }
    let key = compact(&spelt);
    INDICES
        .iter()
        .find(|entry| entry.code == key || entry.aliases.iter().any(|alias| compact(alias) == key))
}

/// Whether `code` is exactly an index code (no alias, no case folding).
#[must_use]
pub fn is_index_code(code: &str) -> bool {
    index_by_code(code).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_unique_sorted_and_compact() {
        for pair in INDICES.windows(2) {
            assert!(
                pair[0].code < pair[1].code,
                "{} then {}",
                pair[0].code,
                pair[1].code
            );
        }
        for entry in INDICES {
            assert_eq!(compact(entry.code), entry.code);
            assert_eq!(spelling(entry.code), entry.code);
            assert!(entry.exchange.is_quote_only());
        }
    }

    #[test]
    fn no_alias_resolves_to_two_indices() {
        let mut seen = std::collections::BTreeMap::new();
        for entry in INDICES {
            for alias in entry.aliases {
                assert_eq!(spelling(alias), *alias, "aliases are written upper-case");
                for key in [alias.to_string(), compact(alias)] {
                    if let Some(code) = index_by_code(&key) {
                        assert_eq!(code.code, entry.code, "{alias} names another code");
                    }
                    let previous = seen.insert(key.clone(), entry.code);
                    assert!(
                        previous.is_none_or(|code| code == entry.code),
                        "{key} names two indices"
                    );
                }
            }
        }
    }

    #[test]
    fn exchange_names_resolve_to_codes() {
        for (name, code) in [
            ("NIFTY 50", "NIFTY"),
            ("nifty-50", "NIFTY"),
            ("NIFTY50", "NIFTY"),
            ("  Nifty   Bank ", "BANKNIFTY"),
            ("NIFTY_BANK", "BANKNIFTY"),
            ("BANK_NIFTY", "BANKNIFTY"),
            ("NIFTY FIN SERVICE", "FINNIFTY"),
            ("NIFTY MID SELECT", "MIDCPNIFTY"),
            ("INDIA VIX", "INDIAVIX"),
            ("S&P BSE SENSEX", "SENSEX"),
            ("BSEOIL&GAS", "BSEOIL&GAS"),
        ] {
            assert_eq!(
                resolve_index(name).map(|entry| entry.code),
                Some(code),
                "{name}"
            );
        }
        for name in ["", "RELIANCE", "NIFTYBEES", "BSE", "NIFTY 51"] {
            assert!(resolve_index(name).is_none(), "{name}");
        }
    }

    #[test]
    fn derivative_indices() {
        let nfo: Vec<_> = INDICES
            .iter()
            .filter(|entry| entry.derivatives == Some(Exchange::Nfo))
            .map(|entry| entry.code)
            .collect();
        assert_eq!(
            nfo,
            ["BANKNIFTY", "FINNIFTY", "MIDCPNIFTY", "NIFTY", "NIFTYNXT50"]
        );
        let bfo: Vec<_> = INDICES
            .iter()
            .filter(|entry| entry.derivatives == Some(Exchange::Bfo))
            .map(|entry| entry.code)
            .collect();
        assert_eq!(bfo, ["BANKEX", "SENSEX", "SENSEX50"]);
    }
}
