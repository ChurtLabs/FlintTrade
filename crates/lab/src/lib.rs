//! Backtests and model tests on the workspace's own prices.
//!
//! [`Lab`] reads what the host downloaded and hands it to
//! `flinttrade_backtest` and `flinttrade_agent` as [`Candle`]s. A run reads
//! everything as of one moment, so running it again as of that moment gives
//! the same answer whatever was downloaded since.
//!
//! The prices need care in four places:
//!
//! - **Splits.** After a split or bonus the source divides a share's older
//!   prices, and the host downloads those days again. The new prices are the
//!   old ones on another scale, so they are used as if known at the time.
//!   Quantities, and charges for each share, are then on that scale too.
//! - **Corrections.** A candle that changed in any other way was corrected
//!   later. A trader saw the first one, so that is the one used.
//! - **Falls that are not losses.** The source does not adjust for dividends,
//!   rights or demergers. [`Lab::breaks`] names those days.
//! - **The closing auction.** Since August 2026 a share's day can end with a
//!   minute that holds the auction's one price, after minutes of nothing. No
//!   trade at the market or stop could have been filled there, and older days
//!   have no such minute, so candles shorter than a day leave it out. An
//!   index's figure stands still in those minutes, so it leaves them out too.

mod options;
mod rescale;

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;

use flinttrade_backtest::replay::{Candle, KnownSeries, PlayError};
use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::data::bar::Bar;
use flinttrade_core::data::nse_events::{EventKind, Term, Terms};
use flinttrade_core::data::time::{BarInterval, bar_end};
use flinttrade_core::history::aggregate::group_bars;
use flinttrade_core::instrument::{InstrumentError, LotRevision, LotSchedule, LotTerms};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::OrderError;
use flinttrade_store::candles::{Candles, CandlesError, Series};
use flinttrade_store::delivery::Deliveries;
use flinttrade_store::events::Events;
use flinttrade_store::settlement::Settlements;
use thiserror::Error;
use time::macros::time;
use time::{Date, Time};

pub use options::{IndexChain, IndexOptions, LevelFrom, Pick, PickedOption};

/// Where the host downloads price history from.
const SOURCE: &str = "upstox";
const MINUTE: BarInterval = match BarInterval::from_seconds(60) {
    Some(minute) => minute,
    None => panic!("a minute is an interval"),
};
/// The grid larger candles start on. MCX opens at 09:00, which is on it for
/// every length that divides 15 minutes.
const SESSION_OPEN: Time = time!(09:15);
/// When shares have stopped trading continuously on every date, and when the
/// auction and the session after it are over. A special evening session is
/// later than both.
const AFTER_CLOSE: Range<Time> = time!(15:30)..time!(16:00);

/// Why the prices could not be used.
#[derive(Debug, Error)]
pub enum LabError {
    /// The workspace's files could not be read.
    #[error(transparent)]
    Store(#[from] CandlesError),
    /// A day's file gives a lot that is not a size.
    #[error(transparent)]
    Lots(#[from] InstrumentError),
    /// A figure is marked known before its day.
    #[error(transparent)]
    Fact(#[from] PlayError),
    /// Some days were never downloaded. A test that skipped them silently
    /// would look better or worse than it is.
    #[error("the prices from {from} to {to} are not downloaded")]
    NotDownloaded {
        /// The first such day.
        from: Date,
        /// The last day of that stretch.
        to: Date,
    },
    /// Candles are made from minutes or days, so of whole minutes only.
    #[error("candles of this length can't be made from the kept ones")]
    Interval,
    /// The table of past expiry days could not be read.
    #[error(transparent)]
    Expiries(#[from] OrderError),
    /// Only a call or a put of NSE's or BSE's is an index option.
    #[error("only a call or a put on an NSE or BSE index can be picked")]
    NotAnIndexOption,
}

/// Which prices to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ask<'a> {
    /// The contract's lasting name, as the price history has it: such as
    /// `NFO:NIFTY:2026-12-29:26000:CE`, or the share's.
    pub contract: &'a str,
    /// The candles' length: a day, or whole minutes. Never mix the two in
    /// one run, since a day's candle comes from another count of trades.
    pub interval: BarInterval,
    /// The first and the last day.
    pub days: (Date, Date),
    /// The moment to read as of. Use one for a whole run.
    pub as_of: IstDateTime,
}

/// A contract's candles, ready to test on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct History {
    /// The candles, in order.
    pub candles: Vec<Candle>,
    /// How many kept candles are on a later split's or bonus's scale.
    pub rescaled: usize,
    /// How many were corrected later, and are used as first told.
    pub corrected: usize,
    /// How many opened or closed outside their own high and low, which were
    /// stretched to hold both prices.
    pub stretched: usize,
}

/// The prices of one workspace.
#[derive(Debug)]
pub struct Lab {
    candles: Candles,
    nse: Settlements,
    bse: Settlements,
    deliveries: Deliveries,
    events: Events,
}

impl Lab {
    /// Opens the prices of the workspace at `workspace`.
    ///
    /// Not in a program that has one of its files open already: the two would
    /// not see each other's changes. Read with [`history`] and [`breaks`] there.
    ///
    /// # Errors
    ///
    /// When they cannot be opened.
    pub fn open(workspace: &Path) -> Result<Self, LabError> {
        Ok(Self {
            candles: Candles::open(workspace)?,
            nse: Settlements::open(workspace)?,
            bse: Settlements::open_bse(workspace)?,
            deliveries: Deliveries::open(workspace)?,
            events: Events::open(workspace)?,
        })
    }

    /// The candles of one contract.
    ///
    /// # Errors
    ///
    /// [`LabError::NotDownloaded`] when a day is missing that was over by
    /// `as_of`; otherwise when the files cannot be read.
    pub fn history(&self, ask: Ask<'_>) -> Result<History, LabError> {
        history(&self.candles, ask)
    }

    /// The level NSE or BSE finally settled an expired future or option at,
    /// for [`Setup::settlement_price`](flinttrade_backtest::replay::Setup).
    /// It is not the last price, nor the underlying's close. `None` when that
    /// day's file has not come.
    ///
    /// # Errors
    ///
    /// When the files cannot be read.
    pub fn final_level(
        &self,
        contract: &str,
        expiry: Date,
        as_of: IstDateTime,
    ) -> Result<Option<Decimal>, LabError> {
        let days = self
            .settlements(contract)
            .read(contract, (expiry, expiry), as_of)?;
        Ok(days.last().and_then(|day| day.final_level))
    }

    /// The lot sizes a future or option had over `days`, for its
    /// [`Instrument`](flinttrade_core::instrument::Instrument). Empty when no
    /// file of those days names it.
    ///
    /// # Errors
    ///
    /// When the files cannot be read, or give a lot of nothing.
    pub fn lots(
        &self,
        contract: &str,
        days: (Date, Date),
        as_of: IstDateTime,
    ) -> Result<LotSchedule, LabError> {
        let settled = self.settlements(contract).read(contract, days, as_of)?;
        let revisions = settled
            .chunk_by(|a, b| a.lot == b.lot)
            .map(|same| LotRevision {
                effective_from: same[0].day,
                terms: LotTerms::per_unit(same[0].lot.into()),
            })
            .collect();
        Ok(LotSchedule::new(revisions)?)
    }

    fn settlements(&self, contract: &str) -> &Settlements {
        let on_bse = contract
            .strip_prefix(Exchange::Bfo.code())
            .is_some_and(|rest| rest.starts_with(':'));
        if on_bse { &self.bse } else { &self.nse }
    }

    /// The share of each day's trading in `symbol` that was delivered, from 0
    /// to 1, as a fact for a strategy: each figure from when NSE's file of
    /// that evening could be read, and a corrected one from its correction.
    ///
    /// # Errors
    ///
    /// When the files cannot be read.
    pub fn delivered(
        &self,
        symbol: &str,
        days: (Date, Date),
        as_of: IstDateTime,
    ) -> Result<KnownSeries, LabError> {
        let mut series = KnownSeries::new();
        for figure in self.deliveries.versions(symbol, days, as_of)? {
            if figure.series != "EQ" {
                continue;
            }
            let share = figure
                .delivered
                .and_then(|shares| Decimal::from(shares).checked_div(figure.traded.into()));
            if let Some(share) = share {
                let day = IstDateTime::new(figure.day, Time::MIDNIGHT);
                series.add(day, figure.known_at, share.round_dp(6))?;
            }
        }
        Ok(series)
    }

    /// The days on which the price of `symbol`, as NSE writes it, falls or
    /// jumps for a reason that is no trader's loss or gain and that the
    /// candles are not adjusted for, with what NSE wrote. A position held
    /// into one is judged wrongly by the price alone.
    ///
    /// # Errors
    ///
    /// When the files cannot be read.
    pub fn breaks(
        &self,
        symbol: &str,
        days: (Date, Date),
        as_of: IstDateTime,
    ) -> Result<BTreeMap<Date, Vec<String>>, LabError> {
        breaks(&self.events, symbol, days, as_of)
    }
}

/// The candles of one contract in `candles`, as [`Lab::history`] gives them.
///
/// # Errors
///
/// As [`Lab::history`].
pub fn history(candles: &Candles, ask: Ask<'_>) -> Result<History, LabError> {
    let kept = if ask.interval.is_daily() {
        BarInterval::DAY
    } else if ask.interval.seconds().is_multiple_of(60) {
        MINUTE
    } else {
        return Err(LabError::Interval);
    };
    let series = Series {
        contract: ask.contract,
        interval: kept,
        source: SOURCE,
    };
    let (from, to) = ask.days;
    let over = ask
        .as_of
        .date()
        .previous_day()
        .map_or(to, |day| to.min(day));
    if from <= over
        && let Some(&(from, to)) = candles.missing(series, (from, over))?.first()
    {
        return Err(LabError::NotDownloaded { from, to });
    }
    let end = to.next_day().unwrap_or(Date::MAX);
    let range = (
        IstDateTime::new(from, Time::MIDNIGHT),
        IstDateTime::new(end, Time::MIDNIGHT),
    );
    let mut versions = candles.versions(series, range, ask.as_of)?;
    if kept == MINUTE && closes_early(ask.contract) {
        versions.retain(|minute| !AFTER_CLOSE.contains(&minute.open_at.time()));
    }
    let mut history = rescale::on_one_scale(&versions);
    if ask.interval != kept {
        history.candles = merge(&history.candles, ask.interval, ask.as_of);
    }
    Ok(history)
}

/// Whether a contract, by its lasting name, is a share, or an index, whose
/// figure stands still once its shares have closed.
fn closes_early(contract: &str) -> bool {
    [
        Exchange::Nse,
        Exchange::Bse,
        Exchange::NseIndex,
        Exchange::BseIndex,
    ]
    .iter()
    .any(|exchange| {
        contract
            .strip_prefix(exchange.code())
            .is_some_and(|rest| rest.starts_with(':'))
    })
}

/// The days in `events` on which the price of `symbol` moves for no trader's
/// loss or gain, as [`Lab::breaks`] gives them.
///
/// # Errors
///
/// As [`Lab::breaks`].
pub fn breaks(
    events: &Events,
    symbol: &str,
    days: (Date, Date),
    as_of: IstDateTime,
) -> Result<BTreeMap<Date, Vec<String>>, LabError> {
    let mut breaks: BTreeMap<Date, Vec<String>> = BTreeMap::new();
    for told in events.read(symbol, days, as_of)? {
        let event = told.event;
        let Some(day) = event.day.filter(|day| *day >= days.0 && *day <= days.1) else {
            continue;
        };
        if event.kind == EventKind::Action && !told.replaced && moves_price(&event.purpose) {
            breaks.entry(day).or_default().push(event.purpose);
        }
    }
    Ok(breaks)
}

/// Whether an action moves the price in a way the source leaves in. A text
/// that names nothing known may be one.
fn moves_price(purpose: &str) -> bool {
    let does = Terms::read(purpose).does;
    does.is_empty()
        || does.iter().any(|term| match term {
            Term::Dividend
            | Term::Distribution
            | Term::Rights
            | Term::CapitalReduction
            | Term::Consolidation
            | Term::Restructure => true,
            Term::Split | Term::Bonus | Term::BuyBack | Term::ShareholdersMeeting => false,
        })
}

/// Minutes made into longer candles, known when the last minute in them was.
/// One still running at `as_of` is left out.
fn merge(minutes: &[Candle], interval: BarInterval, as_of: IstDateTime) -> Vec<Candle> {
    let times: Vec<IstDateTime> = minutes.iter().map(|minute| minute.open_at).collect();
    group_bars(&times, interval, SESSION_OPEN)
        .into_iter()
        .filter_map(|(open_at, members)| {
            let group = || members.iter().map(|at| &minutes[*at]);
            let (first, last) = (group().next()?, group().next_back()?);
            let end_at = bar_end(open_at, interval, SESSION_OPEN, None);
            (end_at <= as_of).then_some(Candle {
                open_at,
                end_at,
                known_at: end_at.max(last.known_at),
                bar: Bar {
                    open: first.bar.open,
                    high: group().map(|c| c.bar.high).max()?,
                    low: group().map(|c| c.bar.low).min()?,
                    close: last.bar.close,
                    volume: group().map(|c| c.bar.volume).sum(),
                    oi: last.bar.oi,
                },
            })
        })
        .collect()
}
