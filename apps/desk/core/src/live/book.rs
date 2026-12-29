//! Which FlintTrade instrument id stands for which of the desk's
//! instruments.
//!
//! The engine resolves the ids (`GET /api/v1/prices/instruments`, see
//! [`flinttrade_view::engine::PriceInstruments`]): the NIFTY index, the
//! nearest NIFTY future, and every strike's call and put on the nearest
//! option expiry, each as FlintTrade names it (`NFO:49229`). The desk's
//! [`Instrument::Future`] is that future, and [`Instrument::Call`] and
//! [`Instrument::Put`] at a strike are that expiry's contracts. A share's id
//! and company come from `GET /api/v1/prices/shares`
//! ([`IdBook::take_shares`]). No broker's own key reaches the desk.
//!
//! The same answer carries the lot size of the future and of the option
//! expiry, as the broker lists the contracts, so [`IdBook::contract`] can
//! name an instrument's contract for a Practice order: FlintTrade's own
//! symbol for it (`NIFTY29DEC26FUT`, `NIFTY22DEC2624000CE`), its exchange
//! and its lot. An instrument with no id, a lot the engine did not give, and
//! a share for now, has no contract, and no order is made for it.

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_core::Decimal;
use flinttrade_core::codes::OptionKind;
use flinttrade_core::instrument::expiry::format_day_month_year;
use flinttrade_core::instrument::symbol::{format_future_symbol, format_option_symbol};
use flinttrade_feed::model::{Detail, InstrumentId};
use flinttrade_view::engine::route::PRICE_STREAM_MOST;
use flinttrade_view::engine::{PriceInstruments, PriceShares};
use time::Date;

use crate::instrument::Instrument;
use crate::share::{Listed, Share};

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
    /// FlintTrade's id for its live prices, which the engine fills it from.
    pub instrument: InstrumentId,
}

/// What the desk shows, for the price stream.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Shown {
    /// What the open charts show. These come first when the stream cannot
    /// take everything, so a chart always has its price.
    pub charts: BTreeSet<Instrument>,
    /// What the depth widgets show: streamed at [`Detail::Depth`], five
    /// levels a side, right after the charts.
    pub depth: BTreeSet<Instrument>,
    /// The calls and puts the option chains show: streamed at
    /// [`Detail::Greeks`] (volume, open interest, IV, the Greeks and the
    /// best bid and ask), after the depth widgets'.
    pub greeks: BTreeSet<Instrument>,
    /// Everything the desk shows, those above among them. What is in none
    /// of them is streamed at [`Detail::Last`].
    pub all: BTreeSet<Instrument>,
}

impl FromIterator<Instrument> for Shown {
    /// Instruments the desk shows at the last price, none of them on a
    /// chart.
    fn from_iter<I: IntoIterator<Item = Instrument>>(iter: I) -> Self {
        Self {
            all: iter.into_iter().collect(),
            ..Self::default()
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
    /// Each share's id and company, as the engine named them.
    shares: BTreeMap<Share, (InstrumentId, String)>,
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

    /// Takes the shares the engine named. One whose exchange, code or id
    /// does not read is left out.
    pub fn take_shares(&mut self, read: &PriceShares) {
        for row in &read.shares {
            let share = Listed::from_code(&row.exchange).and_then(|on| Share::new(on, &row.symbol));
            let (Some(share), Ok(id)) = (share, row.instrument.parse::<InstrumentId>()) else {
                continue;
            };
            self.targets
                .insert(id.clone(), Target::Instrument(Instrument::Share(share)));
            self.shares.insert(share, (id, row.company.clone()));
        }
    }

    /// `share`'s company, when the engine named it.
    #[must_use]
    pub fn company(&self, share: Share) -> Option<&str> {
        self.shares
            .get(&share)
            .map(|(_, company)| company.as_str())
            .filter(|company| !company.is_empty())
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
            Instrument::Share(share) => self.shares.get(&share).map(|(id, _)| id),
        }
    }

    /// The contract `instrument` stands for: the future, or an option
    /// listed on the options' expiry. `None` for a share, an
    /// instrument with no id, or a lot or expiry the engine did not give.
    #[must_use]
    pub fn contract(&self, instrument: Instrument, underlying: &str) -> Option<Contract> {
        let id = self.id(instrument)?.clone();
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
            instrument: id,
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

    /// The strikes listed on the options' expiry, lowest first, each with
    /// a call, a put or both.
    #[must_use]
    pub fn strikes(&self) -> Vec<u32> {
        let strikes: BTreeSet<u32> = self.options.keys().map(|&(_, strike)| strike).collect();
        strikes.into_iter().collect()
    }

    /// The ids to stream, each at its detail: the index, the future and
    /// those of `shown` that have an id, at most [`PRICE_STREAM_MOST`].
    ///
    /// The index and the future come first, then what every chart shows,
    /// then what the depth widgets show, then the option chains' strikes,
    /// then the rest in the desk's order, so a long option watchlist never
    /// crowds out a chart or a widget that needs more than the last price.
    /// What a depth widget shows is wanted at [`Detail::Depth`], a chain's
    /// strike at [`Detail::Greeks`], everything else at [`Detail::Last`].
    #[must_use]
    pub fn wanted(&self, shown: &Shown) -> BTreeMap<InstrumentId, Detail> {
        let detail = |instrument: &Instrument| {
            if shown.depth.contains(instrument) {
                Detail::Depth
            } else if shown.greeks.contains(instrument) {
                Detail::Greeks
            } else {
                Detail::Last
            }
        };
        let mut wanted = BTreeMap::new();
        let fixed = self.index.iter().map(|id| (id, Detail::Last)).chain(
            self.future
                .iter()
                .map(|id| (id, detail(&Instrument::Future))),
        );
        let shown_ids = shown
            .charts
            .iter()
            .chain(&shown.depth)
            .chain(&shown.greeks)
            .chain(&shown.all)
            .filter_map(|instrument| Some((self.id(*instrument)?, detail(instrument))));
        for (id, at) in fixed.chain(shown_ids) {
            if wanted.contains_key(id) {
                continue;
            }
            if wanted.len() >= PRICE_STREAM_MOST {
                break;
            }
            wanted.insert(id.clone(), at);
        }
        wanted
    }
}

/// Test data for this crate's tests and, with the `testing` feature, the
/// desk's.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use flinttrade_view::engine::{
        PriceContract, PriceFuture, PriceInstrument, PriceInstruments, PriceOptions,
    };
    use time::{Date, Month};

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
}

#[cfg(test)]
mod tests {
    use super::testing::engine_answer;
    use super::*;
    use flinttrade_view::engine::PriceContract;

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
        assert_eq!(book.id(Instrument::test_share(0)), None);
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
                instrument: id("NFO:49229"),
            })
        );
        assert_eq!(
            book.contract(Instrument::Call { strike: 25_950 }, "NIFTY"),
            Some(Contract {
                symbol: "NIFTY22DEC2625950CE".to_owned(),
                exchange: "NFO",
                lot_size: 65,
                option: true,
                instrument: id("NFO:50110"),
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
        assert_eq!(book.contract(Instrument::test_share(0), "NIFTY"), None);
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
            Instrument::test_share(2),
        ]
        .into_iter()
        .collect();
        let wanted: Vec<(String, Detail)> = book
            .wanted(&watch)
            .iter()
            .map(|(id, detail)| (id.to_string(), *detail))
            .collect();
        assert_eq!(
            wanted,
            [
                ("NFO:49229".to_owned(), Detail::Last),
                ("NFO:50112".to_owned(), Detail::Last),
                ("NSE_INDEX:Nifty 50".to_owned(), Detail::Last),
            ]
        );
        assert!(IdBook::default().wanted(&watch).is_empty());
    }

    #[test]
    fn the_chain_gets_greeks_and_a_depth_widget_five_levels() {
        let book = IdBook::from_engine(&engine_answer());
        let (call, put) = (
            Instrument::Call { strike: 26_000 },
            Instrument::Put { strike: 26_000 },
        );
        let lower = Instrument::Put { strike: 25_950 };
        let shown = Shown {
            charts: BTreeSet::from([Instrument::Future]),
            // The depth widget shows the call the chain shows too: the most
            // detail wins.
            depth: BTreeSet::from([call]),
            greeks: BTreeSet::from([call, put]),
            all: BTreeSet::from([Instrument::Future, call, put, lower]),
        };
        let wanted = book.wanted(&shown);
        let at = |instrument| wanted.get(book.id(instrument).expect("id")).copied();
        assert_eq!(at(call), Some(Detail::Depth));
        assert_eq!(at(put), Some(Detail::Greeks));
        assert_eq!(at(lower), Some(Detail::Last));
        assert_eq!(at(Instrument::Future), Some(Detail::Last));
        assert_eq!(wanted.get(&id("NSE_INDEX:Nifty 50")), Some(&Detail::Last));
        assert_eq!(wanted.len(), 5);
        // A depth widget on the future streams it in full.
        let on_future = Shown {
            depth: BTreeSet::from([Instrument::Future]),
            all: BTreeSet::from([Instrument::Future]),
            ..Shown::default()
        };
        assert_eq!(
            book.wanted(&on_future)
                .get(book.id(Instrument::Future).expect("id")),
            Some(&Detail::Depth)
        );
        // The strikes the book lists, each once, lowest first.
        assert_eq!(book.strikes(), [25_950, 26_000]);
        assert!(IdBook::default().strikes().is_empty());
    }

    #[test]
    fn one_stream_stays_within_upstoxs_limits_in_every_mode() {
        use flinttrade_feed::subscribe::Mode;
        // One stream never holds more than the fewest keys a connection
        // holds in any mode beside others, so the desk alone never breaks
        // a per-mode limit; the engine refuses a stream that would, with
        // other streams on the account (and the desk tries again later).
        for detail in Detail::ALL {
            assert!(PRICE_STREAM_MOST <= Mode::for_detail(detail).limit(false));
        }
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
        // A depth widget and a chain near the top as well.
        let deep = Instrument::Call {
            strike: strikes[strikes.len() - 1],
        };
        let chained = Instrument::Call {
            strike: strikes[strikes.len() - 2],
        };
        shown.depth.insert(deep);
        shown.greeks.insert(chained);
        let wanted = book.wanted(&shown);
        assert_eq!(wanted.len(), PRICE_STREAM_MOST);
        let id_of = |instrument| book.id(instrument).expect("id");
        assert!(wanted.contains_key(id_of(charted)), "the chart's pick");
        assert!(wanted.contains_key(id_of(Instrument::Future)));
        assert!(wanted.contains_key(&id("NSE_INDEX:Nifty 50")));
        assert_eq!(wanted.get(id_of(deep)), Some(&Detail::Depth));
        assert_eq!(wanted.get(id_of(chained)), Some(&Detail::Greeks));
        // The rest fill up in the desk's order: the lowest call is in, the
        // put just below the chart's is not.
        assert!(wanted.contains_key(id_of(Instrument::Call { strike: 20_000 })));
        assert!(!wanted.contains_key(id_of(Instrument::Put {
            strike: strikes[strikes.len() - 2],
        })));
    }
}
