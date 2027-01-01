//! Contracts that have expired, as the engine lists them
//! ([`crate::engine::route::PRICE_EXPIRED`]), and their names read and
//! worded: an expired contract is named by what it was, as its token names
//! another one later.

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use serde::Deserialize;
use time::{Date, format_description::well_known::Iso8601};

use crate::en_in;
use crate::words::past as w;

/// The days an index's or share's contracts expired on.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ExpiredDays {
    /// `NFO:NIFTY`.
    pub underlying: String,
    /// `2026-11-24`, oldest first.
    pub expiries: Vec<String>,
}

impl ExpiredDays {
    /// The days, newest first.
    #[must_use]
    pub fn newest_first(&self) -> Vec<Date> {
        let mut days: Vec<Date> = self
            .expiries
            .iter()
            .filter_map(|day| read_day(day))
            .collect();
        days.sort_unstable();
        days.dedup();
        days.reverse();
        days
    }
}

/// The contracts of one of them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ExpiredContracts {
    /// `NFO:NIFTY`.
    pub underlying: String,
    /// Each by what it was.
    pub contracts: Vec<ExpiredContract>,
}

/// One of them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ExpiredContract {
    /// `NFO:NIFTY:2026-11-24:26000:CE`, or `NFO:NIFTY:2026-11-24:FUT`.
    pub contract: String,
}

/// What an expired contract was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Was {
    /// What it was written on: `NIFTY`.
    pub symbol: String,
    /// The day it expired.
    pub expiry: Date,
    /// An option's strike, and whether it was a call; a future has none.
    pub option: Option<(Decimal, bool)>,
}

fn read_day(text: &str) -> Option<Date> {
    Date::parse(text, &Iso8601::DATE).ok()
}

impl Was {
    /// Reads a contract's name.
    #[must_use]
    pub fn read(contract: &str) -> Option<Self> {
        let parts: Vec<&str> = contract.split(':').collect();
        let (symbol, day, option) = match parts.as_slice() {
            [_, symbol, day, "FUT"] => (*symbol, *day, None),
            [_, symbol, day, strike, side @ ("CE" | "PE")] => {
                (*symbol, *day, Some((strike.parse().ok()?, *side == "CE")))
            }
            _ => return None,
        };
        Some(Self {
            symbol: (!symbol.is_empty()).then(|| symbol.to_owned())?,
            expiry: read_day(day)?,
            option,
        })
    }

    /// `NIFTY 24 Nov 2026 26,000 call`.
    #[must_use]
    pub fn words(&self) -> String {
        let day = en_in::date(self.expiry);
        match self.option {
            None => format!("{} {day} {}", self.symbol, w::A_FUTURE),
            Some((strike, call)) => format!(
                "{} {day} {} {}",
                self.symbol,
                strike_words(strike),
                if call { w::A_CALL } else { w::A_PUT }
            ),
        }
    }
}

/// A strike, with paise only where it has them.
#[must_use]
pub fn strike_words(strike: Decimal) -> String {
    en_in::number(strike, if strike.fract().is_zero() { 0 } else { 2 })
}

/// An expiry's contracts as a table reads them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ladder {
    /// The future's name, when there was one.
    pub future: Option<String>,
    /// Each strike with its call's and its put's names, lowest first.
    pub strikes: Vec<(Decimal, Option<String>, Option<String>)>,
}

impl Ladder {
    /// Sorts `contracts`; one whose name cannot be read is left out.
    #[must_use]
    pub fn of(contracts: &[ExpiredContract]) -> Self {
        let mut future = None;
        let mut strikes: BTreeMap<Decimal, (Option<String>, Option<String>)> = BTreeMap::new();
        for one in contracts {
            let name = one.contract.clone();
            match Was::read(&name).map(|was| was.option) {
                Some(None) => future = Some(name),
                Some(Some((strike, true))) => strikes.entry(strike).or_default().0 = Some(name),
                Some(Some((strike, false))) => strikes.entry(strike).or_default().1 = Some(name),
                None => {}
            }
        }
        Self {
            future,
            strikes: strikes
                .into_iter()
                .map(|(strike, (call, put))| (strike, call, put))
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(contract: &str) -> ExpiredContract {
        ExpiredContract {
            contract: contract.to_owned(),
        }
    }

    #[test]
    fn a_contract_says_what_it_was() {
        let words = |contract| Was::read(contract).map(|was| was.words());
        assert_eq!(
            words("NFO:NIFTY:2026-11-24:26000:CE").as_deref(),
            Some("NIFTY 24 Nov 2026 26,000 call")
        );
        assert_eq!(
            words("NFO:ITC:2026-11-24:412.5:PE").as_deref(),
            Some("ITC 24 Nov 2026 412.50 put")
        );
        assert_eq!(
            words("BFO:SENSEX:2026-11-26:FUT").as_deref(),
            Some("SENSEX 26 Nov 2026 future")
        );
        for bad in [
            "",
            "NFO:NIFTY",
            "NFO:NIFTY:soon:FUT",
            "NFO:NIFTY:2026-11-24:x:CE",
        ] {
            assert_eq!(words(bad), None, "{bad}");
        }
    }

    #[test]
    fn an_expirys_contracts_are_sorted_by_strike() {
        let ladder = Ladder::of(&[
            one("NFO:NIFTY:2026-11-24:26050:CE"),
            one("NFO:NIFTY:2026-11-24:26000:PE"),
            one("NFO:NIFTY:2026-11-24:FUT"),
            one("NFO:NIFTY:2026-11-24:26000:CE"),
            one("what"),
        ]);
        assert_eq!(ladder.future.as_deref(), Some("NFO:NIFTY:2026-11-24:FUT"));
        assert_eq!(ladder.strikes.len(), 2);
        assert_eq!(ladder.strikes[0].0, Decimal::from(26_000));
        assert!(ladder.strikes[0].1.is_some() && ladder.strikes[0].2.is_some());
        assert!(ladder.strikes[1].1.is_some() && ladder.strikes[1].2.is_none());
    }

    #[test]
    fn the_days_come_newest_first() {
        let days: ExpiredDays = serde_json::from_str(
            r#"{"underlying":"NFO:NIFTY","expiries":["2026-11-17","2026-11-24","?"]}"#,
        )
        .expect("days");
        let first = days.newest_first();
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].to_string(), "2026-11-24");
    }
}
