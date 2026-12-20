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
//!
//! The same answer carries the lot size of the future and of the option
//! expiry, as the broker lists the contracts, so [`IdBook::contract`] can
//! name an instrument's contract for a Practice order: FlintTrade's own
//! symbol for it (`NIFTY29DEC26FUT`, `NIFTY22DEC2624000CE`), its exchange
//! and its lot. An instrument with no id, or a lot the engine did not give,
//! has no contract, and no order is made for it.

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_core::Decimal;
use flinttrade_core::codes::OptionKind;
use flinttrade_core::instrument::expiry::format_day_month_year;
use flinttrade_core::instrument::symbol::{format_future_symbol, format_option_symbol};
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

/// The exchange segment every contract here trades on.
pub const EXCHANGE: &str = "NFO";

/// The contract an instrument stands for, as a Practice order names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contract {
    /// FlintTrade's own symbol: `NIFTY29DEC26FUT`, `NIFTY22DEC2624000CE`.
    pub symbol: String,
    /// The exchange segment: [`EXCHANGE`].
    pub exchange: &'static str,
    /// Units in one lot, as the broker lists the contract.
    pub lot_size: u32,
    /// Whether it is an option, which trades only at a limit price.
    pub option: bool,
}

/// What the desk shows, for the price stream.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Shown {
    /// What the open charts show. These come first when the stream cannot
    /// take everything, so a chart always has its price.
    pub charts: BTreeSet<Instrument>,
    /// Everything the desk shows, the charts' instruments among them.
    pub all: BTreeSet<Instrument>,
}

impl FromIterator<Instrument> for Shown {
    /// Instruments the desk shows, none of them on a chart.
    fn from_iter<I: IntoIterator<Item = Instrument>>(iter: I) -> Self {
        Self {
            charts: BTreeSet::new(),
            all: iter.into_iter().collect(),
        }
    }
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
    /// Units in one lot of the future; `None` when the engine gave none.
    pub future_lot: Option<u32>,
    /// Units in one lot of the options; `None` when the engine gave none.
    pub option_lot: Option<u32>,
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
            future_lot: Some(read.future.lot_size).filter(|&lot| lot > 0),
            option_lot: Some(read.options.lot_size).filter(|&lot| lot > 0),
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

    /// The contract `instrument` stands for: the future, or an option
    /// listed on the options' expiry. `None` for a test stock, an
    /// instrument with no id, or a lot or expiry the engine did not give.
    #[must_use]
    pub fn contract(&self, instrument: Instrument, underlying: &str) -> Option<Contract> {
        self.id(instrument)?;
        let (symbol, lot_size, option) = match instrument.as_option() {
            None if instrument == Instrument::Future => {
                let expiry = format_day_month_year(self.future_expiry?);
                (
                    format_future_symbol(underlying, &expiry),
                    self.future_lot?,
                    false,
                )
            }
            None => return None,
            Some((kind, strike)) => {
                let expiry = format_day_month_year(self.option_expiry?);
                (
                    format_option_symbol(underlying, &expiry, Decimal::from(strike), kind),
                    self.option_lot?,
                    true,
                )
            }
        };
        Some(Contract {
            symbol,
            exchange: EXCHANGE,
            lot_size,
            option,
        })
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

    /// The ids to stream: the index, the future and those of `shown` that
    /// have an id, at most [`PRICE_STREAM_MOST`]. The index and the future
    /// come first, then what every chart shows, then the rest in the
    /// desk's order, so a long option watchlist never crowds out a chart.
    #[must_use]
    pub fn wanted(&self, shown: &Shown) -> BTreeSet<InstrumentId> {
        let mut wanted = BTreeSet::new();
        let ids = self.index.iter().chain(&self.future).chain(
            shown
                .charts
                .iter()
                .chain(&shown.all)
                .filter_map(|&instrument| self.id(instrument)),
        );
        for id in ids {
            if wanted.len() >= PRICE_STREAM_MOST {
                break;
            }
            wanted.insert(id.clone());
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
                lot_size: 65,
            },
            options: PriceOptions {
                expiry: Date::from_calendar_date(2026, Month::December, 22).expect("day"),
                lot_size: 65,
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
    fn each_listed_instrument_names_its_contract() {
        let book = IdBook::from_engine(&engine_answer());
        assert_eq!(
            book.contract(Instrument::Future, "NIFTY"),
            Some(Contract {
                symbol: "NIFTY29DEC26FUT".to_owned(),
                exchange: "NFO",
                lot_size: 65,
                option: false,
            })
        );
        assert_eq!(
            book.contract(Instrument::Call { strike: 25_950 }, "NIFTY"),
            Some(Contract {
                symbol: "NIFTY22DEC2625950CE".to_owned(),
                exchange: "NFO",
                lot_size: 65,
                option: true,
            })
        );
        assert_eq!(
            book.contract(Instrument::Put { strike: 26_000 }, "NIFTY")
                .map(|c| c.symbol),
            Some("NIFTY22DEC2626000PE".to_owned())
        );
        // Not listed, a test stock, an empty book: no contract.
        assert_eq!(
            book.contract(Instrument::Call { strike: 26_050 }, "NIFTY"),
            None
        );
        assert_eq!(book.contract(Instrument::Stock { index: 0 }, "NIFTY"), None);
        assert_eq!(
            IdBook::default().contract(Instrument::Future, "NIFTY"),
            None
        );
        // A lot the engine did not give is no contract, never a guess.
        let mut no_lot = engine_answer();
        no_lot.future.lot_size = 0;
        no_lot.options.lot_size = 0;
        let book = IdBook::from_engine(&no_lot);
        assert_eq!(book.contract(Instrument::Future, "NIFTY"), None);
        assert_eq!(
            book.contract(Instrument::Call { strike: 25_950 }, "NIFTY"),
            None
        );
    }

    #[test]
    fn it_wants_the_index_the_future_and_what_the_desk_shows() {
        let book = IdBook::from_engine(&engine_answer());
        let watch: Shown = [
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

    #[test]
    fn a_charts_pick_is_streamed_ahead_of_a_long_watchlist() {
        let strikes: Vec<u32> = (0..300).map(|i| 20_000 + 50 * i).collect();
        let mut answer = engine_answer();
        answer.options.contracts = strikes
            .iter()
            .flat_map(|strike| {
                [("CE", 0), ("PE", 1)].map(|(kind, n)| PriceContract {
                    strike: strike.to_string(),
                    kind: kind.to_owned(),
                    instrument: format!("NFO:{}", 100_000 + strike * 2 + n),
                })
            })
            .collect();
        let book = IdBook::from_engine(&answer);
        let mut shown: Shown = strikes
            .iter()
            .flat_map(|&strike| [Instrument::Call { strike }, Instrument::Put { strike }])
            .chain([Instrument::Future])
            .collect();
        assert!(shown.all.len() > PRICE_STREAM_MOST);
        // The chart shows the put at the top strike, which sorts last.
        let charted = Instrument::Put {
            strike: strikes[strikes.len() - 1],
        };
        assert_eq!(shown.all.last(), Some(&charted));
        shown.charts.insert(charted);
        let wanted = book.wanted(&shown);
        assert_eq!(wanted.len(), PRICE_STREAM_MOST);
        let id_of = |instrument| book.id(instrument).expect("id");
        assert!(wanted.contains(id_of(charted)), "the chart's pick");
        assert!(wanted.contains(id_of(Instrument::Future)));
        assert!(wanted.contains(&id("NSE_INDEX:Nifty 50")));
        // The rest fill up in the desk's order: the lowest call is in, the
        // put just below the chart's is not.
        assert!(wanted.contains(id_of(Instrument::Call { strike: 20_000 })));
        assert!(!wanted.contains(id_of(Instrument::Put {
            strike: strikes[strikes.len() - 2],
        })));
    }
}
