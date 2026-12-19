//! Which Upstox instrument key stands for which of the desk's instruments.
//!
//! The engine resolves the keys (`GET .../feed-instruments`, see
//! [`flinttrade_view::engine::FeedInstruments`]): the NIFTY index, the
//! nearest NIFTY future, and every strike's call and put on the nearest
//! option expiry. The desk's [`Instrument::Future`] is that future, and
//! [`Instrument::Call`] and [`Instrument::Put`] at a strike are that
//! expiry's contracts. The test market's made-up stocks have no key, so
//! they get no live price.

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_core::codes::OptionKind;
use flinttrade_feed::subscribe::Mode;
use flinttrade_view::engine::FeedInstruments;
use time::Date;

use crate::instrument::Instrument;

/// What a key stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Target {
    /// The index itself (NIFTY 50), which the desk has no instrument for.
    Index,
    /// One of the desk's instruments.
    Instrument(Instrument),
}

/// The keys for one day.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KeyBook {
    index: String,
    future: String,
    /// The future's expiry.
    pub future_expiry: Option<Date>,
    /// The options' expiry.
    pub option_expiry: Option<Date>,
    options: BTreeMap<(OptionKind, u32), String>,
    targets: BTreeMap<String, Target>,
}

impl KeyBook {
    /// The book from the engine's answer. Contracts at a strike that is not
    /// whole rupees, or of another kind, are left out.
    #[must_use]
    pub fn from_engine(read: &FeedInstruments) -> Self {
        let mut book = Self {
            index: read.index.instrument_key.clone(),
            future: read.future.instrument_key.clone(),
            future_expiry: Some(read.future.expiry),
            option_expiry: Some(read.options.expiry),
            ..Self::default()
        };
        book.targets.insert(book.index.clone(), Target::Index);
        book.targets
            .insert(book.future.clone(), Target::Instrument(Instrument::Future));
        for contract in &read.options.contracts {
            let kind = match contract.kind.as_str() {
                "CE" => OptionKind::Call,
                "PE" => OptionKind::Put,
                _ => continue,
            };
            let Some(strike) = contract.strike_rupees().filter(|&s| s > 0) else {
                continue;
            };
            book.options
                .insert((kind, strike), contract.instrument_key.clone());
            book.targets.insert(
                contract.instrument_key.clone(),
                Target::Instrument(Instrument::option(kind, strike)),
            );
        }
        book
    }

    /// The key for `instrument`, when it has one.
    #[must_use]
    pub fn key(&self, instrument: Instrument) -> Option<&str> {
        match instrument {
            Instrument::Future => Some(self.future.as_str()).filter(|k| !k.is_empty()),
            Instrument::Call { strike } | Instrument::Put { strike } => {
                let (kind, _) = instrument.as_option()?;
                self.options.get(&(kind, strike)).map(String::as_str)
            }
            Instrument::Stock { .. } => None,
        }
    }

    /// What `key` stands for.
    #[must_use]
    pub fn target(&self, key: &str) -> Option<Target> {
        self.targets.get(key).copied()
    }

    /// The index's key, for its own tick size.
    #[must_use]
    pub fn index_keys(&self) -> Vec<String> {
        if self.index.is_empty() {
            Vec::new()
        } else {
            vec![self.index.clone()]
        }
    }

    /// The keys to subscribe to, all in `ltpc` mode: the index, the future
    /// and those of `watch` that have a key.
    #[must_use]
    pub fn wanted(&self, watch: &BTreeSet<Instrument>) -> BTreeMap<String, Mode> {
        let mut wanted = BTreeMap::new();
        for key in [&self.index, &self.future] {
            if !key.is_empty() {
                wanted.insert(key.clone(), Mode::Ltpc);
            }
        }
        for &instrument in watch {
            if let Some(key) = self.key(instrument) {
                wanted.insert(key.to_owned(), Mode::Ltpc);
            }
        }
        wanted
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use flinttrade_view::engine::{FeedContract, FeedFuture, FeedKey, FeedOptions};
    use time::Month;

    /// The engine's answer in `crates/view/tests/vectors/engine/feed_instruments.json`.
    pub fn engine_answer() -> FeedInstruments {
        let contract = |strike: &str, kind: &str, key: &str| FeedContract {
            strike: strike.to_owned(),
            kind: kind.to_owned(),
            instrument_key: key.to_owned(),
        };
        FeedInstruments {
            underlying: "NIFTY".to_owned(),
            index: FeedKey {
                instrument_key: "NSE_INDEX|Nifty 50".to_owned(),
            },
            future: FeedFuture {
                instrument_key: "NSE_FO|49229".to_owned(),
                expiry: Date::from_calendar_date(2026, Month::December, 29).expect("day"),
            },
            options: FeedOptions {
                expiry: Date::from_calendar_date(2026, Month::December, 22).expect("day"),
                contracts: vec![
                    contract("25950", "CE", "NSE_FO|50110"),
                    contract("25950", "PE", "NSE_FO|50111"),
                    contract("26000", "CE", "NSE_FO|50112"),
                    contract("26000", "PE", "NSE_FO|50113"),
                    contract("26000.5", "CE", "NSE_FO|99"),
                    contract("26050", "FUT", "NSE_FO|98"),
                ],
            },
        }
    }

    #[test]
    fn each_instrument_has_its_key_and_back() {
        let book = KeyBook::from_engine(&engine_answer());
        assert_eq!(book.key(Instrument::Future), Some("NSE_FO|49229"));
        assert_eq!(
            book.key(Instrument::Call { strike: 25_950 }),
            Some("NSE_FO|50110")
        );
        assert_eq!(
            book.key(Instrument::Put { strike: 26_000 }),
            Some("NSE_FO|50113")
        );
        // Not listed, and a test stock: no key.
        assert_eq!(book.key(Instrument::Call { strike: 26_050 }), None);
        assert_eq!(book.key(Instrument::Stock { index: 0 }), None);
        assert_eq!(book.target("NSE_INDEX|Nifty 50"), Some(Target::Index));
        assert_eq!(
            book.target("NSE_FO|50111"),
            Some(Target::Instrument(Instrument::Put { strike: 25_950 }))
        );
        // Half a rupee and another kind are left out.
        assert_eq!(book.target("NSE_FO|99"), None);
        assert_eq!(book.target("NSE_FO|98"), None);
    }

    #[test]
    fn it_wants_the_index_the_future_and_what_the_desk_shows() {
        let book = KeyBook::from_engine(&engine_answer());
        let watch: BTreeSet<Instrument> = [
            Instrument::Future,
            Instrument::Call { strike: 26_000 },
            Instrument::Call { strike: 30_000 },
            Instrument::Stock { index: 2 },
        ]
        .into_iter()
        .collect();
        let wanted = book.wanted(&watch);
        assert_eq!(
            wanted.keys().map(String::as_str).collect::<Vec<_>>(),
            ["NSE_FO|49229", "NSE_FO|50112", "NSE_INDEX|Nifty 50"]
        );
        assert!(wanted.values().all(|mode| *mode == Mode::Ltpc));
        assert_eq!(KeyBook::default().wanted(&watch), BTreeMap::new());
    }
}
