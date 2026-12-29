//! The live scanner's ranked lists: gainers, losers, gaps, unusual volume and
//! shares near a high or low.
//!
//! [`ranked`] orders snapshots of live prices by one figure. It leaves out a
//! price that is too old and a share whose figure cannot be worked out, and
//! says how many, so a short list is never mistaken for a quiet market. A
//! pre-open list is the same call with the indicative price as `last` and
//! `open`.

use std::cmp::Ordering;

use rust_decimal::Decimal;
use time::Duration;

use crate::instrument::InstrumentId;
use crate::ist::IstDateTime;

/// What is known about one contract now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The contract.
    pub id: InstrumentId,
    /// When `last` traded or was sent.
    pub at: IstDateTime,
    /// The last price.
    pub last: Decimal,
    /// The exchange's base price for the day: the previous close, already
    /// adjusted for a bonus, split or special dividend that applies today.
    /// The raw previous close would show such a share as a large loser.
    pub base: Option<Decimal>,
    /// The day's open.
    pub open: Option<Decimal>,
    /// The day's high.
    pub high: Option<Decimal>,
    /// The day's low.
    pub low: Option<Decimal>,
    /// Units traded today.
    pub volume: Option<u64>,
    /// Units usually traded by this time of day.
    pub usual_volume: Option<Decimal>,
    /// The highest price in a year, adjusted as `base` is.
    pub year_high: Option<Decimal>,
    /// The lowest price in a year, adjusted as `base` is.
    pub year_low: Option<Decimal>,
}

/// What a list is ordered by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ranking {
    /// Up most on the day, in percent of the base price.
    Gainers,
    /// Down most on the day.
    Losers,
    /// Opened most above the base price, in percent.
    GapUp,
    /// Opened most below the base price.
    GapDown,
    /// Volume as a multiple of the usual volume by now.
    UnusualVolume,
    /// Rupees traded, at the last price.
    Turnover,
    /// Closest to the day's high, in percent of it.
    NearDayHigh,
    /// Closest to the day's low, in percent of it.
    NearDayLow,
    /// Closest to the year's high, in percent of it.
    NearYearHigh,
    /// Closest to the year's low, in percent of it.
    NearYearLow,
}

impl Ranking {
    /// Every ranking, in the order a scanner lists them.
    pub const ALL: &'static [Self] = &[
        Self::Gainers,
        Self::Losers,
        Self::GapUp,
        Self::GapDown,
        Self::UnusualVolume,
        Self::Turnover,
        Self::NearDayHigh,
        Self::NearDayLow,
        Self::NearYearHigh,
        Self::NearYearLow,
    ];

    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Gainers => "gainers",
            Self::Losers => "losers",
            Self::GapUp => "gap_up",
            Self::GapDown => "gap_down",
            Self::UnusualVolume => "unusual_volume",
            Self::Turnover => "turnover",
            Self::NearDayHigh => "near_day_high",
            Self::NearDayLow => "near_day_low",
            Self::NearYearHigh => "near_year_high",
            Self::NearYearLow => "near_year_low",
        }
    }

    /// The ranking a code names, exactly as written.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|r| r.code() == code)
    }

    /// The figure a snapshot is ordered by, or `None` when it cannot be
    /// worked out.
    fn figure(self, of: &Snapshot) -> Option<Decimal> {
        // How far the last price has yet to go, and zero once it is there.
        let below = |high: Option<Decimal>| {
            percent(high?, of.last, high?).map(|gap| gap.max(Decimal::ZERO))
        };
        let above =
            |low: Option<Decimal>| percent(of.last, low?, low?).map(|gap| gap.max(Decimal::ZERO));
        match self {
            Self::Gainers | Self::Losers => percent(of.last, of.base?, of.base?),
            Self::GapUp | Self::GapDown => percent(of.open?, of.base?, of.base?),
            Self::UnusualVolume => {
                let usual = of.usual_volume.filter(|usual| *usual > Decimal::ZERO)?;
                Decimal::from(of.volume?).checked_div(usual)
            }
            Self::Turnover => turnover(of),
            Self::NearDayHigh => below(of.high),
            Self::NearDayLow => above(of.low),
            Self::NearYearHigh => below(of.year_high),
            Self::NearYearLow => above(of.year_low),
        }
    }

    /// Whether a figure belongs in this list at all: a share that fell is
    /// not a small gainer.
    fn takes(self, figure: Decimal) -> bool {
        match self {
            Self::Gainers | Self::GapUp => figure > Decimal::ZERO,
            Self::Losers | Self::GapDown => figure < Decimal::ZERO,
            _ => true,
        }
    }

    const fn largest_first(self) -> bool {
        matches!(
            self,
            Self::Gainers | Self::GapUp | Self::UnusualVolume | Self::Turnover
        )
    }
}

/// `(one - other) / of`, in percent, for an `of` above zero.
fn percent(one: Decimal, other: Decimal, of: Decimal) -> Option<Decimal> {
    if of <= Decimal::ZERO {
        return None;
    }
    one.checked_sub(other)?
        .checked_mul(Decimal::ONE_HUNDRED)?
        .checked_div(of)
}

fn turnover(of: &Snapshot) -> Option<Decimal> {
    of.last.checked_mul(Decimal::from(of.volume?))
}

/// Which snapshots may be listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Filter {
    /// The oldest price accepted, a minute at first. A price stamped further
    /// than this in the future is refused too.
    pub oldest: Duration,
    /// The lowest price.
    pub lowest_price: Option<Decimal>,
    /// The highest price.
    pub highest_price: Option<Decimal>,
    /// The least money traded today, in rupees.
    pub least_turnover: Option<Decimal>,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            oldest: Duration::MINUTE,
            lowest_price: None,
            highest_price: None,
            least_turnover: None,
        }
    }
}

/// One line of a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The contract.
    pub id: InstrumentId,
    /// The figure it was ordered by, not rounded.
    pub figure: Decimal,
}

/// How many snapshots are not in the list, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LeftOut {
    /// Their price was too old.
    pub stale: usize,
    /// Something the list needs was not known.
    pub unknown: usize,
    /// The filter kept them out.
    pub filtered: usize,
}

/// A ranked list.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct List {
    /// The best first; equal figures by contract.
    pub rows: Vec<Row>,
    /// What is missing from it.
    pub left_out: LeftOut,
}

/// The first `limit` snapshots by `ranking`, as things stand at `now`.
#[must_use]
pub fn ranked(
    snapshots: &[Snapshot],
    ranking: Ranking,
    filter: &Filter,
    now: IstDateTime,
    limit: usize,
) -> List {
    let mut left_out = LeftOut::default();
    let mut rows = Vec::new();
    for snapshot in snapshots {
        if (now.as_offset() - snapshot.at.as_offset()).abs() > filter.oldest {
            left_out.stale += 1;
            continue;
        }
        let priced_in = filter.lowest_price.is_none_or(|low| snapshot.last >= low)
            && filter
                .highest_price
                .is_none_or(|high| snapshot.last <= high);
        if !priced_in {
            left_out.filtered += 1;
            continue;
        }
        if let Some(least) = filter.least_turnover {
            match turnover(snapshot) {
                None => {
                    left_out.unknown += 1;
                    continue;
                }
                Some(traded) if traded < least => {
                    left_out.filtered += 1;
                    continue;
                }
                Some(_) => {}
            }
        }
        match ranking.figure(snapshot) {
            None => left_out.unknown += 1,
            Some(figure) if ranking.takes(figure) => rows.push(Row {
                id: snapshot.id.clone(),
                figure,
            }),
            Some(_) => {}
        }
    }
    rows.sort_by(|a, b| {
        let by_figure = if ranking.largest_first() {
            b.figure.cmp(&a.figure)
        } else {
            a.figure.cmp(&b.figure)
        };
        by_figure.then_with(|| by_id(&a.id, &b.id))
    });
    rows.truncate(limit);
    List { rows, left_out }
}

fn by_id(a: &InstrumentId, b: &InstrumentId) -> Ordering {
    (a.exchange().code(), a.token()).cmp(&(b.exchange().code(), b.token()))
}
