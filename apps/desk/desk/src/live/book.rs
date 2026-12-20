//! Which FlintTrade instrument id stands for which of the desk's
//! instruments.
//!
//! The engine resolves the ids (`GET /api/v1/prices/instruments`, see
//! [`flinttrade_view::engine::PriceInstruments`]): the NIFTY index, the
//! nearest NIFTY future, and every strike's call and put on the nearest
//! option expiry, each as FlintTrade names it (`NFO:49229`). The desk's
//! [`Instrument::Future`] is that future, and [`Instrument::Call`] and
//! [`Instrument::Put`] at a strike are that expiry's contracts. The test
//! market's made-up stocks have no id, so they get no live price. No
//! broker's own key reaches the desk.

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_core::codes::OptionKind;
use flinttrade_feed::model::InstrumentId;
use flinttrade_view::engine::PriceInstruments;
use flinttrade_view::engine::route::PRICE_STREAM_MOST;
use time::Date;

use crate::instrument::Instrument;

/// What an id stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Target {
    /// The index itself (NIFTY 50), which the desk has no instrument for.
    Index,
    /// One of the desk's instruments.
    Instrument(Instrument),
}

/// The ids for one day.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IdBook {
    index: Option<InstrumentId>,
    future: Option<InstrumentId>,
    /// The future's expiry.
    pub future_expiry: Option<Date>,
    /// The options' expiry.
    pub option_expiry: Option<Date>,
    options: BTreeMap<(OptionKind, u32), InstrumentId>,
    targets: BTreeMap<InstrumentId, Target>,
}

impl IdBook {
    /// The book from the engine's answer. An id that does not read as
    /// `EXCHANGE:TOKEN`, a strike that is not whole rupees and a contract
    /// of another kind are left out.
    #[must_use]
    pub fn from_engine(read: &PriceInstruments) -> Self {
        let id = |text: &str| text.parse::<InstrumentId>().ok();
        let mut book = Self {
            index: id(&read.index.instrument),
            future: id(&read.future.instrument),
            future_expiry: Some(read.future.expiry),
            option_expiry: Some(read.options.expiry),
            ..Self::default()
        };
        if let Some(index) = &book.index {
            book.targets.insert(index.clone(), Target::Index);
        }
        if let Some(future) = &book.future {
            book.targets
                .insert(future.clone(), Target::Instrument(Instrument::Future));
        }
        for contract in &read.options.contracts {
            let kind = match contract.kind.as_str() {
                "CE" => OptionKind::Call,
                "PE" => OptionKind::Put,
                _ => continue,
            };
            let Some(strike) = contract.strike.parse::<u32>().ok().filter(|&s| s > 0) else {
                continue;
            };
            let Some(instrument) = id(&contract.instrument) else {
                continue;
            };
            book.options.insert((kind, strike), instrument.clone());
            book.targets.insert(
                instrument,
                Target::Instrument(Instrument::option(kind, strike)),
            );
        }
        book
    }

    /// The id for `instrument`, when it has one.
    #[must_use]
    pub fn id(&self, instrument: Instrument) -> Option<&InstrumentId> {
        match instrument {
            Instrument::Future => self.future.as_ref(),
            Instrument::Call { strike } | Instrument::Put { strike } => {
                let (kind, _) = instrument.as_option()?;
                self.options.get(&(kind, strike))
            }
            Instrument::Stock { .. } => None,
        }
    }

    /// The id `target` stands for today, when it has one.
    #[must_use]
    pub fn id_of(&self, target: Target) -> Option<&InstrumentId> {
        match target {
            Target::Index => self.index.as_ref(),
            Target::Instrument(instrument) => self.id(instrument),
        }
    }

    /// What `id` stands for.
    #[must_use]
    pub fn target(&self, id: &InstrumentId) -> Option<Target> {
        self.targets.get(id).copied()
    }

    /// The ids to stream: the index, the future and those of `watch` that
    /// have an id, at most [`PRICE_STREAM_MOST`] (the index and the future
    /// first, then the watched ones in the desk's order).
    #[must_use]
    pub fn wanted(&self, watch: &BTreeSet<Instrument>) -> BTreeSet<InstrumentId> {
        let mut wanted: BTreeSet<InstrumentId> =
            self.index.iter().chain(&self.future).cloned().collect();
        for &instrument in watch {
            if wanted.len() >= PRICE_STREAM_MOST {
                break;
            }
            if let Some(id) = self.id(instrument) {
                wanted.insert(id.clone());
            }
        }
        wanted
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use flinttrade_view::engine::{PriceContract, PriceFuture, PriceInstrument, PriceOptions};
    use time::Month;

    /// The engine's answer in
    /// `crates/view/tests/vectors/engine/price_instruments.json`, with a
    /// half-rupee strike, a contract of another kind and an id that does
    /// not read, which are left out.
    pub fn engine_answer() -> PriceInstruments {
        let contract = |strike: &str, kind: &str, id: &str| PriceContract {
            strike: strike.to_owned(),
            kind: kind.to_owned(),
            instrument: id.to_owned(),
        };
        PriceInstruments {
            underlying: "NIFTY".to_owned(),
            index: PriceInstrument {
                instrument: "NSE_INDEX:Nifty 50".to_owned(),
            },
            future: PriceFuture {
                instrument: "NFO:49229".to_owned(),
                expiry: Date::from_calendar_date(2026, Month::December, 29).expect("day"),
            },
            options: PriceOptions {
                expiry: Date::from_calendar_date(2026, Month::December, 22).expect("day"),
                contracts: vec![
                    contract("25950", "CE", "NFO:50110"),
                    contract("25950", "PE", "NFO:50111"),
                    contract("26000", "CE", "NFO:50112"),
                    contract("26000", "PE", "NFO:50113"),
                    contract("26000.5", "CE", "NFO:99"),
                    contract("26050", "FUT", "NFO:98"),
                    contract("26100", "CE", "not an id"),
                ],
            },
        }
    }

    fn id(text: &str) -> InstrumentId {
        text.parse().expect("id")
    }

    #[test]
    fn the_recorded_answer_reads_the_same() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../crates/view/tests/vectors/engine/price_instruments.json");
        let text = std::fs::read_to_string(path).expect("vector");
        let value: serde_json::Value = serde_json::from_str(&text).expect("json");
        let recorded: PriceInstruments =
            serde_json::from_value(value["body"]["data"].clone()).expect("instruments");
        let mut ours = engine_answer();
        ours.options.contracts.truncate(4);
        assert_eq!(recorded, ours);
    }

    #[test]
    fn each_instrument_has_its_id_and_back() {
        let book = IdBook::from_engine(&engine_answer());
        assert_eq!(book.id(Instrument::Future), Some(&id("NFO:49229")));
        assert_eq!(
            book.id(Instrument::Call { strike: 25_950 }),
            Some(&id("NFO:50110"))
        );
        assert_eq!(
            book.id(Instrument::Put { strike: 26_000 }),
            Some(&id("NFO:50113"))
        );
        // Not listed, an id that does not read, and a test stock: no id.
        assert_eq!(book.id(Instrument::Call { strike: 26_050 }), None);
        assert_eq!(book.id(Instrument::Call { strike: 26_100 }), None);
        assert_eq!(book.id(Instrument::Stock { index: 0 }), None);
        assert_eq!(book.target(&id("NSE_INDEX:Nifty 50")), Some(Target::Index));
        assert_eq!(
            book.target(&id("NFO:50111")),
            Some(Target::Instrument(Instrument::Put { strike: 25_950 }))
        );
        // Half a rupee and another kind are left out.
        assert_eq!(book.target(&id("NFO:99")), None);
        assert_eq!(book.target(&id("NFO:98")), None);
    }

    #[test]
    fn it_wants_the_index_the_future_and_what_the_desk_shows() {
        let book = IdBook::from_engine(&engine_answer());
        let watch: BTreeSet<Instrument> = [
            Instrument::Future,
            Instrument::Call { strike: 26_000 },
            Instrument::Call { strike: 30_000 },
            Instrument::Stock { index: 2 },
        ]
        .into_iter()
        .collect();
        let wanted: Vec<String> = book
            .wanted(&watch)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(wanted, ["NFO:49229", "NFO:50112", "NSE_INDEX:Nifty 50"]);
        assert!(IdBook::default().wanted(&watch).is_empty());
    }
}
