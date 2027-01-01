//! Which FlintTrade instrument id stands for which of the desk's
//! instruments.
//!
//! The engine resolves the ids (`GET /api/v1/prices/instruments`, see
//! [`flinttrade_view::engine::PriceInstruments`]) for one underlying at a
//! time: the index or the share itself (for a commodity, the future its
//! options turn into), its nearest future and the later ones, and every
//! strike's call and put on the nearest option expiry, each as FlintTrade
//! names it (`NFO:49229`). The desk's [`Instrument::Future`] is that future, or
//! the later one whose day it names, and [`Instrument::Call`] and
//! [`Instrument::Put`] at a strike are that expiry's contracts. A share's id
//! and company come from `GET /api/v1/prices/shares`
//! ([`IdBook::take_shares`]). No broker's own key reaches the desk.
//!
//! The same answer carries the lot size of the future and of the option
//! expiry, as the broker lists the contracts, so [`IdBook::contract`] can
//! name an instrument's contract for a Practice order: FlintTrade's own
//! symbol for it (`NIFTY29DEC26FUT`, `NIFTY22DEC2624000CE`), its exchange
//! its lot and the step its prices move in. A share is ordered by its code, one
//! share at a time. An instrument with no id, or a lot the engine did not
//! give, has no contract, and no order is made for it.

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Exchange, OptionKind};
use flinttrade_core::instrument::expiry::format_day_month_year;
use flinttrade_core::instrument::symbol::{format_future_symbol, format_option_symbol};
use flinttrade_feed::model::{Detail, InstrumentId};
use flinttrade_view::engine::route::PRICE_STREAM_MOST;
use flinttrade_view::engine::{PriceInstruments, PriceShares};
use time::Date;

use crate::instrument::Instrument;
use crate::share::{Listed, Share};
use crate::underlying::{Strike, Underlying};

/// What an id stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Target {
    /// An index itself (NIFTY 50), which the desk has no instrument for, or
    /// the future a commodity's options turn into when the engine names it
    /// as nothing else.
    Index(Underlying),
    /// One of the desk's instruments.
    Instrument(Instrument),
}

/// The contract an instrument stands for, as a Practice order names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contract {
    /// FlintTrade's own symbol: `NIFTY29DEC26FUT`, `NIFTY22DEC2624000CE`.
    pub symbol: String,
    /// The exchange segment, as the engine's id names it: `NFO`, `BFO`,
    /// `NSE`.
    pub exchange: &'static str,
    /// Units in one lot, as the broker lists the contract; 1 for a share.
    pub lot_size: u32,
    /// Whether it is an option, which trades only at a limit price.
    pub option: bool,
    /// FlintTrade's id for its live prices, which the engine fills it from.
    pub instrument: InstrumentId,
    /// The step its prices move in, in rupees; `None` when the engine did
    /// not say.
    pub price_step: Option<Decimal>,
}

/// A price step as the engine writes it, when it is one.
fn step_of(text: Option<&str>) -> Option<Decimal> {
    text?
        .parse()
        .ok()
        .filter(|step: &Decimal| *step > Decimal::ZERO)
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

impl Shown {
    /// What the futures and options shown are written on, NIFTY first
    /// whether or not one of its is shown.
    #[must_use]
    pub fn underlyings(&self) -> Vec<Underlying> {
        let others: BTreeSet<Underlying> = self
            .all
            .iter()
            .filter_map(|instrument| instrument.written_on())
            .filter(|&on| on != Underlying::NIFTY)
            .collect();
        std::iter::once(Underlying::NIFTY).chain(others).collect()
    }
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

/// The options of one expiry: each one's id and the step its prices move
/// in.
type Options = BTreeMap<(OptionKind, Strike), (InstrumentId, Option<Decimal>)>;

/// The strikes with a call, a put or both in `options`, lowest first.
fn strikes_of(options: &Options) -> Vec<Strike> {
    let strikes: BTreeSet<Strike> = options.keys().map(|&(_, strike)| strike).collect();
    strikes.into_iter().collect()
}

/// The options of an expiry after the nearest.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Later {
    lot: Option<u32>,
    options: Options,
}

/// A future as the engine named it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Future {
    id: InstrumentId,
    lot: Option<u32>,
    step: Option<Decimal>,
}

/// One underlying's contracts for one day: its spot, its futures, its nearest option expiry, and the later ones the desk asked for.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Chain {
    spot: Option<InstrumentId>,
    future: Option<InstrumentId>,
    /// The future's expiry.
    pub future_expiry: Option<Date>,
    /// The options' expiry.
    pub option_expiry: Option<Date>,
    /// Units in one lot of the future; `None` when the engine gave none.
    pub future_lot: Option<u32>,
    /// Units in one lot of the options; `None` when the engine gave none.
    pub option_lot: Option<u32>,
    /// The step the future's prices move in.
    future_step: Option<Decimal>,
    /// The futures after the nearest, by the day each expires.
    later_futures: BTreeMap<Date, Future>,
    options: Options,
    /// Every option expiry listed, nearest first. Empty from an engine that
    /// names only the nearest.
    expiries: Vec<Date>,
    later: BTreeMap<Date, Later>,
}

impl Chain {
    /// The strikes listed on the options' expiry, lowest first, each with
    /// a call, a put or both.
    #[must_use]
    pub fn strikes(&self) -> Vec<Strike> {
        strikes_of(&self.options)
    }

    /// The option expiries the desk may show, nearest first.
    #[must_use]
    pub fn expiries(&self) -> Vec<Date> {
        let nearest = self.option_expiry;
        let later = self.expiries.iter().copied();
        nearest
            .into_iter()
            .chain(later.filter(|&day| nearest.is_some_and(|near| day > near)))
            .collect()
    }

    /// `expiry` as an instrument names it: `None` for the nearest's day.
    #[must_use]
    pub fn named(&self, expiry: Date) -> Option<Date> {
        (self.option_expiry != Some(expiry)).then_some(expiry)
    }

    /// The strikes listed on `expiry`, or on the nearest where that is
    /// `None`; none before the engine has named that expiry's options.
    #[must_use]
    pub fn strikes_on(&self, expiry: Option<Date>) -> Vec<Strike> {
        self.on(expiry)
            .map(|(_, _, options)| strikes_of(options))
            .unwrap_or_default()
    }

    /// Units in one lot of the options of `expiry`, or of the nearest where
    /// that is `None`.
    #[must_use]
    pub fn lot_on(&self, expiry: Option<Date>) -> Option<u32> {
        self.on(expiry)?.1
    }

    /// The day, the lot and the options of `expiry`, or of the nearest where
    /// that is `None`.
    fn on(&self, expiry: Option<Date>) -> Option<(Date, Option<u32>, &Options)> {
        match expiry.and_then(|day| self.named(day)) {
            None => Some((self.option_expiry?, self.option_lot, &self.options)),
            Some(day) => {
                let later = self.later.get(&day)?;
                Some((day, later.lot, &later.options))
            }
        }
    }
}

/// One share as the engine named it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Named {
    id: InstrumentId,
    company: String,
    price_step: Option<Decimal>,
}

/// The ids for one day.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct IdBook {
    chains: BTreeMap<Underlying, Chain>,
    /// The shares the engine named.
    shares: BTreeMap<Share, Named>,
    targets: BTreeMap<InstrumentId, Target>,
}

impl IdBook {
    /// The book with the contracts of the engine's answer.
    #[must_use]
    pub fn from_engine(read: &PriceInstruments) -> Self {
        let mut book = Self::default();
        book.take_contracts(read);
        book
    }

    /// Takes one underlying's contracts from the engine's answer. An id
    /// that does not read as `EXCHANGE:TOKEN`, a strike that is not in
    /// whole paise and a contract of another kind are left out, and so is
    /// an answer whose underlying does not read.
    pub fn take_contracts(&mut self, read: &PriceInstruments) {
        let id = |text: &str| text.parse::<InstrumentId>().ok();
        let Some(underlying) = Underlying::new(&read.underlying) else {
            return;
        };
        let mut chain = Chain {
            spot: id(&read.index.instrument),
            future: id(&read.future.instrument),
            future_expiry: Some(read.future.expiry),
            // A commodity can have futures and no options.
            option_expiry: (!read.options.contracts.is_empty()).then_some(read.options.expiry),
            future_lot: Some(read.future.lot_size).filter(|&lot| lot > 0),
            option_lot: Some(read.options.lot_size).filter(|&lot| lot > 0),
            future_step: step_of(read.future.price_step.as_deref()),
            later_futures: read
                .later_futures
                .iter()
                .filter(|later| later.expiry > read.future.expiry)
                .filter_map(|later| {
                    let future = Future {
                        id: id(&later.instrument)?,
                        lot: Some(later.lot_size).filter(|&lot| lot > 0),
                        step: step_of(later.price_step.as_deref()),
                    };
                    Some((later.expiry, future))
                })
                .collect(),
            options: BTreeMap::new(),
            expiries: read.options.expiries.iter().map(|day| day.0).collect(),
            later: BTreeMap::new(),
        };
        if let Some(spot) = &chain.spot {
            let target = match underlying.share() {
                Some(share) => {
                    self.shares.entry(share).or_insert_with(|| Named {
                        id: spot.clone(),
                        company: String::new(),
                        price_step: None,
                    });
                    Target::Instrument(Instrument::Share(share))
                }
                None => Target::Index(underlying),
            };
            self.targets.insert(spot.clone(), target);
        }
        if let Some(future) = &chain.future {
            self.targets.insert(
                future.clone(),
                Target::Instrument(Instrument::future(underlying)),
            );
        }
        for (day, future) in &chain.later_futures {
            self.targets.insert(
                future.id.clone(),
                Target::Instrument(Instrument::future_on(underlying, Some(*day))),
            );
        }
        chain.options = self.take_options(underlying, read, None);
        self.chains.insert(underlying, chain);
    }

    /// Takes the options of a later expiry from the engine's answer for it.
    /// `false`, with nothing taken, when the answer is for another day than
    /// `expiry`, as an engine that names only the nearest gives, or its
    /// underlying is not named yet.
    pub fn take_later(&mut self, read: &PriceInstruments, expiry: Date) -> bool {
        let Some(underlying) = Underlying::new(&read.underlying) else {
            return false;
        };
        let nearest = self.chain(underlying).and_then(|chain| chain.option_expiry);
        if read.options.expiry != expiry || nearest.is_none_or(|near| expiry <= near) {
            return false;
        }
        let later = Later {
            lot: Some(read.options.lot_size).filter(|&lot| lot > 0),
            options: self.take_options(underlying, read, Some(expiry)),
        };
        if let Some(chain) = self.chains.get_mut(&underlying) {
            chain.later.insert(expiry, later);
        }
        true
    }

    /// The options of an answer, each noted as what its id stands for.
    fn take_options(
        &mut self,
        underlying: Underlying,
        read: &PriceInstruments,
        expiry: Option<Date>,
    ) -> Options {
        let mut options = Options::new();
        for contract in &read.options.contracts {
            let kind = match contract.kind.as_str() {
                "CE" => OptionKind::Call,
                "PE" => OptionKind::Put,
                _ => continue,
            };
            let Some(strike) = contract.strike.parse().ok().and_then(Strike::new) else {
                continue;
            };
            let Ok(instrument) = contract.instrument.parse::<InstrumentId>() else {
                continue;
            };
            let step = step_of(contract.price_step.as_deref());
            options.insert((kind, strike), (instrument.clone(), step));
            self.targets.insert(
                instrument,
                Target::Instrument(Instrument::option_on(underlying, kind, strike, expiry)),
            );
        }
        options
    }

    /// `instrument` as this book names it: a future or an option whose day
    /// is the nearest one's is that one, so that one contract has one name.
    #[must_use]
    pub fn named(&self, instrument: Instrument) -> Instrument {
        let nearest = instrument.expiry().is_some_and(|day| {
            let on = instrument.written_on().and_then(|on| self.chain(on));
            on.is_some_and(|chain| match instrument {
                Instrument::Future { .. } => chain.future_expiry == Some(day),
                _ => chain.named(day).is_none(),
            })
        });
        if nearest {
            instrument.nearest()
        } else {
            instrument
        }
    }

    /// `underlying`'s contracts, once the engine has named them.
    #[must_use]
    pub fn chain(&self, underlying: Underlying) -> Option<&Chain> {
        self.chains.get(&underlying)
    }

    /// Whether it has contracts of `exchange`'s that keep other hours than
    /// the shares': MCX's trade into the night, currencies until 17:00.
    #[must_use]
    pub fn has_of(&self, exchange: Exchange) -> bool {
        let mut on = self.chains.keys().filter_map(|on| on.commodity());
        on.any(|one| one.exchange == exchange)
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
            let named = Named {
                id,
                company: row.company.clone(),
                price_step: step_of(row.price_step.as_deref()),
            };
            self.shares.insert(share, named);
        }
    }

    /// `share`'s company, when the engine named it.
    #[must_use]
    pub fn company(&self, share: Share) -> Option<&str> {
        self.shares
            .get(&share)
            .map(|named| named.company.as_str())
            .filter(|company| !company.is_empty())
    }

    /// The id for `instrument`, when it has one.
    #[must_use]
    pub fn id(&self, instrument: Instrument) -> Option<&InstrumentId> {
        match instrument {
            Instrument::Future { underlying, .. } => {
                let chain = self.chain(underlying)?;
                match self.named(instrument).expiry() {
                    None => chain.future.as_ref(),
                    Some(day) => chain.later_futures.get(&day).map(|future| &future.id),
                }
            }
            Instrument::Call { underlying, .. } | Instrument::Put { underlying, .. } => self
                .chain(underlying)?
                .on(instrument.expiry())?
                .2
                .get(&instrument.as_option()?)
                .map(|(id, _)| id),
            Instrument::Share(share) => self.shares.get(&share).map(|named| &named.id),
        }
    }

    /// The contract `instrument` stands for: an underlying's nearest future
    /// or option expiry, the later one it names, or a share. `None` for an instrument with no id, or a lot or expiry the engine did not
    /// give.
    #[must_use]
    pub fn contract(&self, instrument: Instrument) -> Option<Contract> {
        let id = self.id(instrument)?.clone();
        let (symbol, lot_size, price_step) = match instrument {
            Instrument::Share(share) => (
                share.symbol.as_str().to_owned(),
                1,
                self.shares.get(&share)?.price_step,
            ),
            Instrument::Future { underlying, .. } => {
                let chain = self.chain(underlying)?;
                let (day, lot, step) = match self.named(instrument).expiry() {
                    None => (chain.future_expiry?, chain.future_lot, chain.future_step),
                    Some(day) => {
                        let future = chain.later_futures.get(&day)?;
                        (day, future.lot, future.step)
                    }
                };
                let expiry = format_day_month_year(day);
                (
                    format_future_symbol(underlying.as_str(), &expiry),
                    lot?,
                    step,
                )
            }
            Instrument::Call {
                underlying, strike, ..
            }
            | Instrument::Put {
                underlying, strike, ..
            } => {
                let (day, lot, options) = self.chain(underlying)?.on(instrument.expiry())?;
                let expiry = format_day_month_year(day);
                let (kind, _) = instrument.as_option()?;
                (
                    format_option_symbol(underlying.as_str(), &expiry, strike.price(), kind),
                    lot?,
                    options.get(&(kind, strike))?.1,
                )
            }
        };
        Some(Contract {
            symbol,
            exchange: id.exchange().code(),
            lot_size,
            option: instrument.as_option().is_some(),
            instrument: id,
            price_step,
        })
    }

    /// The id `target` stands for today, when it has one.
    #[must_use]
    pub fn id_of(&self, target: Target) -> Option<&InstrumentId> {
        match target {
            Target::Index(underlying) => self.chain(underlying)?.spot.as_ref(),
            Target::Instrument(instrument) => self.id(instrument),
        }
    }

    /// What `id` stands for.
    #[must_use]
    pub fn target(&self, id: &InstrumentId) -> Option<Target> {
        self.targets.get(id).copied()
    }

    /// The ids to stream, each at its detail: the spot and the future of
    /// NIFTY and of every other underlying shown, and those of `shown` that
    /// have an id, at most [`PRICE_STREAM_MOST`].
    ///
    /// NIFTY's spot and future come first, then the other underlyings',
    /// which the strikes nearest the money follow, then what every chart
    /// shows,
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
        let fixed = shown.underlyings().into_iter().flat_map(|underlying| {
            let chain = self.chain(underlying);
            let spot = chain.and_then(|c| c.spot.as_ref());
            // A share's own id, or a commodity's later future.
            let at = match spot.and_then(|id| self.target(id)) {
                Some(Target::Instrument(instrument)) => detail(&instrument),
                _ => Detail::Last,
            };
            let future = chain.and_then(|c| c.future.as_ref());
            spot.map(|id| (id, at))
                .into_iter()
                .chain(future.map(|id| (id, detail(&Instrument::future(underlying)))))
        });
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

    /// An answer for `underlying`: its spot `spot`, its future `NFO:<from>`
    /// and, from there on, a call and a put at each of `strikes`, in lots
    /// of `lot`.
    pub fn answer_for(
        underlying: &str,
        spot: &str,
        from: u32,
        strikes: &[&str],
        lot: u32,
    ) -> PriceInstruments {
        let mut answer = engine_answer();
        underlying.clone_into(&mut answer.underlying);
        spot.clone_into(&mut answer.index.instrument);
        answer.future.instrument = format!("NFO:{from}");
        answer.future.lot_size = lot;
        answer.options.lot_size = lot;
        answer.options.contracts = strikes
            .iter()
            .flat_map(|strike| ["CE", "PE"].map(|kind| (strike, kind)))
            .zip(from + 1..)
            .map(|((strike, kind), id)| PriceContract {
                strike: (*strike).to_owned(),
                kind: kind.to_owned(),
                instrument: format!("NFO:{id}"),
                price_step: Some("0.05".to_owned()),
            })
            .collect();
        answer
    }

    /// [`engine_answer`]'s book with NIFTY's options of 29 December listed
    /// too, and taken when `read`: 26,000 alone, 75 units in a lot.
    #[must_use]
    pub fn later_book(read: bool) -> super::IdBook {
        use flinttrade_view::engine::ListedDay;
        let mut answer = engine_answer();
        let near = answer.options.expiry;
        let far = Date::from_calendar_date(2026, Month::December, 29).expect("day");
        answer.options.expiries = vec![ListedDay(near), ListedDay(far)];
        let mut book = super::IdBook::from_engine(&answer);
        if read {
            assert!(book.take_later(&later_answer(), far));
        }
        book
    }

    /// The engine's answer for NIFTY's options of 29 December.
    #[must_use]
    pub fn later_answer() -> PriceInstruments {
        let mut later = answer_for("NIFTY", "NSE_INDEX:Nifty 50", 49_229, &["26000"], 75);
        later.options.expiry = Date::from_calendar_date(2026, Month::December, 29).expect("day");
        later
    }

    /// [`engine_answer`]'s book with NIFTY's future of 26 January too.
    #[must_use]
    pub fn later_futures_book() -> super::IdBook {
        let mut answer = engine_answer();
        answer.later_futures = vec![PriceFuture {
            instrument: "NFO:49300".to_owned(),
            expiry: Date::from_calendar_date(2027, time::Month::January, 26).expect("day"),
            lot_size: 65,
            price_step: Some("0.10".to_owned()),
        }];
        super::IdBook::from_engine(&answer)
    }

    /// The engine's answer for crude oil: its nearest future, and options
    /// that turn into the one after.
    #[must_use]
    pub fn crude_answer() -> PriceInstruments {
        let mut answer = answer_for("CRUDEOIL", "MCX:71", 70, &["6000"], 100);
        answer.future.instrument = "MCX:70".to_owned();
        answer.future.expiry = Date::from_calendar_date(2026, Month::December, 18).expect("day");
        answer.future.price_step = Some("1".to_owned());
        for contract in &mut answer.options.contracts {
            contract.instrument = contract.instrument.replace("NFO:", "MCX:1");
        }
        answer
    }

    /// The engine's answer in
    /// `crates/view/tests/vectors/engine/price_instruments.json`, with a
    /// strike finer than a paisa, a contract of another kind and an id that does
    /// not read, which are left out.
    pub fn engine_answer() -> PriceInstruments {
        let contract = |strike: &str, kind: &str, id: &str| PriceContract {
            strike: strike.to_owned(),
            kind: kind.to_owned(),
            instrument: id.to_owned(),
            price_step: Some("0.05".to_owned()),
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
                price_step: Some("0.10".to_owned()),
            },
            later_futures: Vec::new(),
            options: PriceOptions {
                expiry: Date::from_calendar_date(2026, Month::December, 22).expect("day"),
                lot_size: 65,
                expiries: Vec::new(),
                contracts: vec![
                    contract("25950", "CE", "NFO:50110"),
                    contract("25950", "PE", "NFO:50111"),
                    contract("26000", "CE", "NFO:50112"),
                    contract("26000", "PE", "NFO:50113"),
                    contract("26000.505", "CE", "NFO:99"),
                    contract("26050", "FUT", "NFO:98"),
                    contract("26100", "CE", "not an id"),
                ],
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{
        answer_for, crude_answer, engine_answer, later_answer, later_book, later_futures_book,
    };
    use super::*;
    use flinttrade_view::engine::{PriceContract, PriceFuture};

    fn id(text: &str) -> InstrumentId {
        text.parse().expect("id")
    }

    #[test]
    fn a_later_future_is_another_contract() {
        let book = later_futures_book();
        let on = |day| Instrument::future_on(Underlying::NIFTY, Some(day));
        let january = on(Date::from_calendar_date(2027, time::Month::January, 26).expect("day"));
        let contract = book.contract(january).expect("contract");
        assert_eq!(contract.symbol, "NIFTY26JAN27FUT");
        assert_eq!((contract.exchange, contract.lot_size), ("NFO", 65));
        assert_eq!(contract.price_step, Some(Decimal::new(1, 1)));
        assert_eq!(
            book.target(&contract.instrument),
            Some(Target::Instrument(january))
        );
        // The nearest has one name, with its day or without.
        assert_eq!(book.named(on(day(29))), Instrument::NIFTY_FUT);
        assert_eq!(
            book.contract(on(day(29))),
            book.contract(Instrument::NIFTY_FUT)
        );
        assert_eq!(book.contract(on(day(30))), None);
        // Streamed only while it is shown.
        let wanted = |shown: &[Instrument]| {
            let shown = shown.iter().copied().collect();
            book.wanted(&shown).contains_key(&contract.instrument)
        };
        assert!(wanted(&[january]) && !wanted(&[Instrument::NIFTY_FUT]));
    }

    #[test]
    fn the_future_a_commoditys_options_turn_into_is_one_of_its_later_ones() {
        let mut answer = crude_answer();
        answer.later_futures = vec![PriceFuture {
            instrument: "MCX:71".to_owned(),
            expiry: Date::from_calendar_date(2027, time::Month::January, 19).expect("day"),
            lot_size: 100,
            price_step: None,
        }];
        let book = IdBook::from_engine(&answer);
        let crude = Underlying::new("CRUDEOIL").expect("crude oil");
        let january = Instrument::future_on(crude, Some(answer.later_futures[0].expiry));
        assert_eq!(
            book.target(&id("MCX:71")),
            Some(Target::Instrument(january))
        );
        assert_eq!(book.id_of(Target::Index(crude)), Some(&id("MCX:71")));
        let shown = Shown {
            depth: BTreeSet::from([january]),
            all: BTreeSet::from([january]),
            ..Shown::default()
        };
        assert_eq!(book.wanted(&shown).get(&id("MCX:71")), Some(&Detail::Depth));
    }

    #[test]
    fn a_later_expirys_options_are_other_contracts() {
        let (near, far) = (day(22), day(29));
        let call = Instrument::nifty_call(26_000);
        let on = |day| {
            let (kind, strike) = call.as_option().expect("option");
            Instrument::option_on(Underlying::NIFTY, kind, strike, Some(day))
        };
        let mut book = later_book(false);
        let chain = book.chain(Underlying::NIFTY).expect("chain");
        assert_eq!(chain.expiries(), [near, far]);
        assert_eq!((chain.named(near), chain.named(far)), (None, Some(far)));
        assert!(chain.strikes_on(Some(far)).is_empty());
        assert_eq!(book.contract(on(far)), None);
        // An engine that names only the nearest answers with that.
        assert!(!book.take_later(&engine_answer(), far));
        assert!(!book.take_later(&engine_answer(), near));
        assert!(book.take_later(&later_answer(), far));
        assert_eq!(book, later_book(true));

        let later = book.contract(on(far)).expect("contract");
        assert_eq!(
            (later.symbol.as_str(), later.lot_size),
            ("NIFTY29DEC2626000CE", 75)
        );
        assert_eq!(later.instrument, id("NFO:49230"));
        assert_eq!(
            book.target(&later.instrument),
            Some(Target::Instrument(on(far)))
        );
        // The nearest's stay as they were, by either name.
        let nearest = book.contract(call).expect("contract");
        assert_eq!(
            (nearest.symbol.as_str(), nearest.lot_size),
            ("NIFTY22DEC2626000CE", 65)
        );
        assert_eq!(book.contract(on(near)), Some(nearest));
        assert_eq!((book.named(on(near)), book.named(on(far))), (call, on(far)));
    }

    fn day(day: u8) -> Date {
        Date::from_calendar_date(2026, time::Month::December, day).expect("day")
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
        // Recorded before the engine gave the price steps.
        ours.future.price_step = None;
        for contract in &mut ours.options.contracts {
            contract.price_step = None;
        }
        assert_eq!(recorded, ours);
    }

    #[test]
    fn each_instrument_has_its_id_and_back() {
        let book = IdBook::from_engine(&engine_answer());
        assert_eq!(book.id(Instrument::NIFTY_FUT), Some(&id("NFO:49229")));
        assert_eq!(
            book.id(Instrument::nifty_call(25_950)),
            Some(&id("NFO:50110"))
        );
        assert_eq!(
            book.id(Instrument::nifty_put(26_000)),
            Some(&id("NFO:50113"))
        );
        // Not listed, an id that does not read, and a test stock: no id.
        assert_eq!(book.id(Instrument::nifty_call(26_050)), None);
        assert_eq!(book.id(Instrument::nifty_call(26_100)), None);
        assert_eq!(book.id(Instrument::test_share(0)), None);
        assert_eq!(
            book.target(&id("NSE_INDEX:Nifty 50")),
            Some(Target::Index(Underlying::NIFTY))
        );
        assert_eq!(
            book.target(&id("NFO:50111")),
            Some(Target::Instrument(Instrument::nifty_put(25_950)))
        );
        // Half a paisa and another kind are left out.
        assert_eq!(book.target(&id("NFO:99")), None);
        assert_eq!(book.target(&id("NFO:98")), None);
    }

    #[test]
    fn each_listed_instrument_names_its_contract() {
        let book = IdBook::from_engine(&engine_answer());
        assert_eq!(
            book.contract(Instrument::NIFTY_FUT),
            Some(Contract {
                symbol: "NIFTY29DEC26FUT".to_owned(),
                exchange: "NFO",
                lot_size: 65,
                option: false,
                instrument: id("NFO:49229"),
                price_step: "0.10".parse().ok(),
            })
        );
        assert_eq!(
            book.contract(Instrument::nifty_call(25_950)),
            Some(Contract {
                symbol: "NIFTY22DEC2625950CE".to_owned(),
                exchange: "NFO",
                lot_size: 65,
                option: true,
                instrument: id("NFO:50110"),
                price_step: "0.05".parse().ok(),
            })
        );
        assert_eq!(
            book.contract(Instrument::nifty_put(26_000))
                .map(|c| c.symbol),
            Some("NIFTY22DEC2626000PE".to_owned())
        );
        // Not listed, a test stock, an empty book: no contract.
        assert_eq!(book.contract(Instrument::nifty_call(26_050)), None);
        assert_eq!(book.contract(Instrument::test_share(0)), None);
        assert_eq!(IdBook::default().contract(Instrument::NIFTY_FUT), None);
        // A lot the engine did not give is no contract, never a guess.
        let mut no_lot = engine_answer();
        no_lot.future.lot_size = 0;
        no_lot.options.lot_size = 0;
        let book = IdBook::from_engine(&no_lot);
        assert_eq!(book.contract(Instrument::NIFTY_FUT), None);
        assert_eq!(book.contract(Instrument::nifty_call(25_950)), None);
    }

    #[test]
    fn a_book_holds_the_contracts_of_several_underlyings() {
        let share = Share::new(Listed::Nse, "ITC").expect("share");
        let (itc, bank) = (
            Underlying::of_share(share).expect("NSE share"),
            Underlying::new("BANKNIFTY").expect("index"),
        );
        let mut book = IdBook::from_engine(&engine_answer());
        book.take_contracts(&answer_for(
            "BANKNIFTY",
            "NSE_INDEX:Nifty Bank",
            60_000,
            &["55900", "56000"],
            30,
        ));
        book.take_contracts(&answer_for(
            "ITC",
            "NSE:INE154A01025",
            70_000,
            &["262.5", "265.00"],
            1_600,
        ));
        // Each underlying keeps its own strikes and lot.
        let strikes = |on| book.chain(on).expect("chain").strikes();
        assert_eq!(strikes(bank), [55_900, 56_000].map(Strike::rupees));
        assert_eq!(
            strikes(itc).iter().map(|s| s.label()).collect::<Vec<_>>(),
            ["262.50", "265"]
        );
        assert_eq!(book.chain(itc).expect("chain").option_lot, Some(1_600));
        assert_eq!(
            book.chain(Underlying::NIFTY).expect("chain").option_lot,
            Some(65)
        );
        // Ids go both ways, a strike with paise included.
        let call = Instrument::option(itc, OptionKind::Call, strikes(itc)[0]);
        assert_eq!(book.id(call), Some(&id("NFO:70001")));
        assert_eq!(
            book.target(&id("NFO:70001")),
            Some(Target::Instrument(call))
        );
        assert_eq!(book.id(Instrument::future(bank)), Some(&id("NFO:60000")));
        // An index's spot is its own; a share's is the share.
        assert_eq!(
            book.target(&id("NSE_INDEX:Nifty Bank")),
            Some(Target::Index(bank))
        );
        assert_eq!(
            book.target(&id("NSE:INE154A01025")),
            Some(Target::Instrument(Instrument::Share(share)))
        );
        // Each can be ordered, in its own lot.
        let named = |instrument| {
            let contract = book.contract(instrument).expect("a contract");
            (contract.symbol, contract.exchange, contract.lot_size)
        };
        assert_eq!(named(call), ("ITC22DEC26262.5CE".to_owned(), "NFO", 1_600));
        assert_eq!(
            named(Instrument::future(bank)),
            ("BANKNIFTY29DEC26FUT".to_owned(), "NFO", 30)
        );
        assert_eq!(
            named(Instrument::Share(share)),
            ("ITC".to_owned(), "NSE", 1)
        );
        // Showing one option streams its underlying's spot and future too.
        let shown: Shown = [call].into_iter().collect();
        let wanted: Vec<String> = book
            .wanted(&shown)
            .keys()
            .map(ToString::to_string)
            .collect();
        for needed in ["NSE:INE154A01025", "NFO:70000", "NFO:70001"] {
            assert!(wanted.contains(&needed.to_owned()), "{needed}: {wanted:?}");
        }
        assert!(!wanted.contains(&"NFO:60000".to_owned()));
    }

    #[test]
    fn each_contract_keeps_its_exchange_and_its_own_price_step() {
        let step = |book: &IdBook, instrument| {
            book.contract(instrument)
                .expect("a contract")
                .price_step
                .map(|step| step.to_string())
        };
        // Two contracts of one underlying can move in different steps.
        let mut book = IdBook::from_engine(&engine_answer());
        let call = Instrument::nifty_call(26_000);
        assert_eq!(step(&book, Instrument::NIFTY_FUT).as_deref(), Some("0.10"));
        assert_eq!(step(&book, call).as_deref(), Some("0.05"));
        // BSE's contracts are ordered on BSE's segment.
        let mut sensex = answer_for("SENSEX", "BSE_INDEX:SENSEX", 800_000, &["85000"], 20);
        for contract in &mut sensex.options.contracts {
            contract.instrument = contract.instrument.replace("NFO", "BFO");
        }
        book.take_contracts(&sensex);
        let on = Underlying::new("SENSEX").expect("index");
        let put = Instrument::option(on, OptionKind::Put, Strike::rupees(85_000));
        let contract = book.contract(put).expect("a contract");
        assert_eq!(
            (contract.symbol.as_str(), contract.exchange),
            ("SENSEX22DEC2685000PE", "BFO")
        );
        // A step the engine did not give, or one that is no step, is not
        // made up.
        for given in [None, Some("0"), Some("-0.05"), Some("x")] {
            let mut answer = engine_answer();
            answer.future.price_step = given.map(str::to_owned);
            let book = IdBook::from_engine(&answer);
            assert_eq!(step(&book, Instrument::NIFTY_FUT), None, "{given:?}");
        }
        // A share's comes with its name.
        let share = Share::new(Listed::Bse, "ITC").expect("share");
        book.take_shares(&PriceShares {
            shares: vec![flinttrade_view::engine::PriceShare {
                exchange: "BSE".to_owned(),
                symbol: "ITC".to_owned(),
                company: "ITC Limited".to_owned(),
                instrument: "BSE:INE154A01025".to_owned(),
                price_step: Some("0.05".to_owned()),
                band: None,
                surveillance: None,
            }],
        });
        let contract = book.contract(Instrument::Share(share)).expect("a contract");
        assert_eq!(
            (contract.symbol.as_str(), contract.exchange),
            ("ITC", "BSE")
        );
        assert_eq!((contract.lot_size, contract.option), (1, false));
        assert_eq!(contract.price_step, "0.05".parse().ok());
    }

    #[test]
    fn it_wants_the_index_the_future_and_what_the_desk_shows() {
        let book = IdBook::from_engine(&engine_answer());
        let watch: Shown = [
            Instrument::NIFTY_FUT,
            Instrument::nifty_call(26_000),
            Instrument::nifty_call(30_000),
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
            Instrument::nifty_call(26_000),
            Instrument::nifty_put(26_000),
        );
        let lower = Instrument::nifty_put(25_950);
        let shown = Shown {
            charts: BTreeSet::from([Instrument::NIFTY_FUT]),
            // The depth widget shows the call the chain shows too: the most
            // detail wins.
            depth: BTreeSet::from([call]),
            greeks: BTreeSet::from([call, put]),
            all: BTreeSet::from([Instrument::NIFTY_FUT, call, put, lower]),
        };
        let wanted = book.wanted(&shown);
        let at = |instrument| wanted.get(book.id(instrument).expect("id")).copied();
        assert_eq!(at(call), Some(Detail::Depth));
        assert_eq!(at(put), Some(Detail::Greeks));
        assert_eq!(at(lower), Some(Detail::Last));
        assert_eq!(at(Instrument::NIFTY_FUT), Some(Detail::Last));
        assert_eq!(wanted.get(&id("NSE_INDEX:Nifty 50")), Some(&Detail::Last));
        assert_eq!(wanted.len(), 5);
        // A depth widget on the future streams it in full.
        let on_future = Shown {
            depth: BTreeSet::from([Instrument::NIFTY_FUT]),
            all: BTreeSet::from([Instrument::NIFTY_FUT]),
            ..Shown::default()
        };
        assert_eq!(
            book.wanted(&on_future)
                .get(book.id(Instrument::NIFTY_FUT).expect("id")),
            Some(&Detail::Depth)
        );
        // The strikes the book lists, each once, lowest first.
        let chain = book.chain(Underlying::NIFTY).expect("chain");
        assert_eq!(chain.strikes(), [25_950, 26_000].map(Strike::rupees));
        assert_eq!(IdBook::default().chain(Underlying::NIFTY), None);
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
                    price_step: None,
                })
            })
            .collect();
        let book = IdBook::from_engine(&answer);
        let mut shown: Shown = strikes
            .iter()
            .flat_map(|&strike| {
                [
                    Instrument::nifty_call(strike),
                    Instrument::nifty_put(strike),
                ]
            })
            .chain([Instrument::NIFTY_FUT])
            .collect();
        assert!(shown.all.len() > PRICE_STREAM_MOST);
        // The chart shows the put at the top strike, which sorts last.
        let charted = Instrument::nifty_put(strikes[strikes.len() - 1]);
        assert_eq!(shown.all.last(), Some(&charted));
        shown.charts.insert(charted);
        // A depth widget and a chain near the top as well.
        let deep = Instrument::nifty_call(strikes[strikes.len() - 1]);
        let chained = Instrument::nifty_call(strikes[strikes.len() - 2]);
        shown.depth.insert(deep);
        shown.greeks.insert(chained);
        let wanted = book.wanted(&shown);
        assert_eq!(wanted.len(), PRICE_STREAM_MOST);
        let id_of = |instrument| book.id(instrument).expect("id");
        assert!(wanted.contains_key(id_of(charted)), "the chart's pick");
        assert!(wanted.contains_key(id_of(Instrument::NIFTY_FUT)));
        assert!(wanted.contains_key(&id("NSE_INDEX:Nifty 50")));
        assert_eq!(wanted.get(id_of(deep)), Some(&Detail::Depth));
        assert_eq!(wanted.get(id_of(chained)), Some(&Detail::Greeks));
        // The rest fill up in the desk's order: the lowest call is in, the
        // put just below the chart's is not.
        assert!(wanted.contains_key(id_of(Instrument::nifty_call(20_000))));
        assert!(!wanted.contains_key(id_of(Instrument::nifty_put(strikes[strikes.len() - 2]))));
    }
}
