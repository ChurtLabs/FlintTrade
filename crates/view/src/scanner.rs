//! The Scanner widget's view model: NSE's shares ranked by their live
//! prices ([`crate::engine::route::price_scan`]).
//!
//! The engine ranks; this names the lists in pairs ([`Kind`] and [`Way`]),
//! reads the filters a person types ([`Filters`]) and words the answer
//! ([`ScanList`]). A figure that is not known is `None`, which a client says
//! and never shows as zero.

use flinttrade_core::{Decimal, ist::IstDateTime, scan::list::Ranking};
use serde::{Deserialize, Serialize};
use time::Date;

use crate::{company::day, en_in, words::scanner as w};

/// The rows asked for at first.
pub const ROWS: usize = 50;
/// The most the engine gives.
pub const ROWS_MOST: usize = 200;

/// What a list is about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// The day's change.
    #[default]
    Movers,
    /// The open against the previous close.
    Gaps,
    /// More traded than usual.
    Volume,
    /// Rupees traded.
    Turnover,
    /// Near the day's high or low.
    Day,
    /// Near the year's high or low.
    Year,
}

/// Which end of a list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// Gainers, gaps up, highs.
    #[default]
    Up,
    /// Losers, gaps down, lows.
    Down,
}

impl Kind {
    /// Every kind, in the order the widget lists them.
    pub const ALL: [Self; 6] = [
        Self::Movers,
        Self::Gaps,
        Self::Volume,
        Self::Turnover,
        Self::Day,
        Self::Year,
    ];

    /// Its tab.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Movers => w::MOVERS,
            Self::Gaps => w::GAPS,
            Self::Volume => w::VOLUME,
            Self::Turnover => w::TURNOVER,
            Self::Day => w::DAY_RANGE,
            Self::Year => w::YEAR_RANGE,
        }
    }

    /// The names of its two ends; `None` for a list with one.
    #[must_use]
    pub const fn ways(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Movers => Some((w::GAINERS, w::LOSERS)),
            Self::Gaps => Some((w::GAP_UP, w::GAP_DOWN)),
            Self::Day => Some((w::NEAR_DAY_HIGH, w::NEAR_DAY_LOW)),
            Self::Year => Some((w::NEAR_YEAR_HIGH, w::NEAR_YEAR_LOW)),
            Self::Volume | Self::Turnover => None,
        }
    }

    /// The engine's list at this end.
    #[must_use]
    pub const fn ranking(self, way: Way) -> Ranking {
        match (self, way) {
            (Self::Movers, Way::Up) => Ranking::Gainers,
            (Self::Movers, Way::Down) => Ranking::Losers,
            (Self::Gaps, Way::Up) => Ranking::GapUp,
            (Self::Gaps, Way::Down) => Ranking::GapDown,
            (Self::Volume, _) => Ranking::UnusualVolume,
            (Self::Turnover, _) => Ranking::Turnover,
            (Self::Day, Way::Up) => Ranking::NearDayHigh,
            (Self::Day, Way::Down) => Ranking::NearDayLow,
            (Self::Year, Way::Up) => Ranking::NearYearHigh,
            (Self::Year, Way::Down) => Ranking::NearYearLow,
        }
    }

    /// The column of the figure the list is ordered by, where the price and
    /// the change do not already show it.
    #[must_use]
    pub const fn figure(self, way: Way) -> Option<&'static str> {
        match (self, way) {
            (Self::Movers, _) => None,
            (Self::Gaps, _) => Some(w::GAP),
            (Self::Volume, _) => Some(w::USUAL_DAYS),
            (Self::Turnover, _) => Some(w::TURNOVER),
            (Self::Day | Self::Year, Way::Up) => Some(w::BELOW_HIGH),
            (Self::Day | Self::Year, Way::Down) => Some(w::ABOVE_LOW),
        }
    }

    /// The figure, in words.
    #[must_use]
    pub fn worded(self, figure: Decimal) -> String {
        match self {
            Self::Movers | Self::Gaps => format!("{}%", en_in::signed(figure, 2)),
            Self::Volume => format!("{}×", en_in::number(figure, 1)),
            Self::Turnover => en_in::lakh_crore(figure, 1),
            Self::Day | Self::Year if figure.is_zero() => w::AT_IT.to_owned(),
            Self::Day | Self::Year => en_in::percent(figure, 2),
        }
    }
}

/// What a person typed in the filters' boxes; empty for no such filter.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Filters {
    /// The lowest price, in rupees.
    pub lowest: String,
    /// The highest price, in rupees.
    pub highest: String,
    /// The least traded today, in crore rupees.
    pub crore: String,
}

/// The filters as the engine takes them, in rupees.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Limits {
    /// The lowest price.
    pub lowest: Option<Decimal>,
    /// The highest price.
    pub highest: Option<Decimal>,
    /// The least turnover.
    pub turnover: Option<Decimal>,
}

/// Which of the boxes does not read, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unread {
    /// The lowest price.
    Lowest,
    /// The highest price.
    Highest,
    /// It is below the lowest.
    Crossed,
    /// The turnover.
    Crore,
}

impl Filters {
    /// The filters as numbers. Commas and a rupee sign are taken as typed.
    ///
    /// # Errors
    ///
    /// The first box that does not read.
    pub fn read(&self) -> Result<Limits, Unread> {
        let number = |text: &str| -> Option<Option<Decimal>> {
            let text: String = text
                .chars()
                .filter(|c| !matches!(c, ',' | '₹') && !c.is_whitespace())
                .collect();
            if text.is_empty() {
                return Some(None);
            }
            let value: Decimal = text.parse().ok()?;
            (value >= Decimal::ZERO).then(|| Some(value.normalize()).filter(|v| !v.is_zero()))
        };
        let lowest = number(&self.lowest).ok_or(Unread::Lowest)?;
        let highest = number(&self.highest).ok_or(Unread::Highest)?;
        if lowest.zip(highest).is_some_and(|(low, high)| high < low) {
            return Err(Unread::Crossed);
        }
        let turnover = match number(&self.crore).ok_or(Unread::Crore)? {
            None => None,
            Some(crore) => Some(
                crore
                    .checked_mul(Decimal::from(10_000_000))
                    .ok_or(Unread::Crore)?
                    .normalize(),
            ),
        };
        Ok(Limits {
            lowest,
            highest,
            turnover,
        })
    }
}

impl Limits {
    /// The filters in words; `None` for none.
    #[must_use]
    pub fn worded(&self) -> Option<String> {
        let price = |p: Decimal| en_in::rupees(p, p.scale().min(2));
        let mut parts = Vec::new();
        match (self.lowest, self.highest) {
            (Some(low), Some(high)) => parts.push(w::between(&price(low), &price(high))),
            (Some(low), None) => parts.push(w::from_price(&price(low))),
            (None, Some(high)) => parts.push(w::up_to(&price(high))),
            (None, None) => {}
        }
        if let Some(least) = self.turnover {
            parts.push(w::traded_least(&en_in::lakh_crore(least, 1)));
        }
        (!parts.is_empty()).then(|| parts.join(w::JOIN))
    }
}

/// What the engine is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanAsk {
    /// The list.
    pub list: Ranking,
    /// Only shares with futures and options.
    pub derivatives: bool,
    /// The filters.
    pub limits: Limits,
    /// The rows, at most [`ROWS_MOST`].
    pub rows: usize,
}

/// The engine's answer.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ScanList {
    /// The day the prices are of, `2026-12-30`: the last one any share
    /// traded on.
    pub day: String,
    /// When they were read.
    pub as_of: IstDateTime,
    /// The shares looked at.
    pub shares: u64,
    /// The list, best first.
    pub rows: Vec<ScanRow>,
    /// The shares not ranked, by why.
    pub left_out: LeftOut,
    /// The session the year's range is of.
    #[serde(default)]
    pub year_range_for: Option<String>,
    /// What could not be had: `corporate_actions`, `year_range` or
    /// `usual_volume`.
    #[serde(default)]
    pub missing: Vec<String>,
}

/// How many shares a list leaves out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct LeftOut {
    /// They did not trade that day.
    pub untraded: u64,
    /// Their figure is not known.
    pub unknown: u64,
    /// The filters leave them out.
    pub filtered: u64,
}

/// One share of a list.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ScanRow {
    /// `NSE`.
    pub exchange: String,
    /// Its code.
    pub symbol: String,
    /// Its company.
    pub company: String,
    /// What the list is ordered by.
    pub figure: Decimal,
    /// The last price.
    pub last: Decimal,
    /// The day's change in percent.
    #[serde(default)]
    pub change_percent: Option<Decimal>,
    /// Shares traded.
    #[serde(default)]
    pub volume: Option<i64>,
    /// The lowest price allowed that day.
    #[serde(default)]
    pub lower_limit: Option<Decimal>,
    /// The highest price allowed that day.
    #[serde(default)]
    pub upper_limit: Option<Decimal>,
}

impl ScanRow {
    /// The words for a price at the day's limit, where nobody may be left to
    /// trade with.
    #[must_use]
    pub fn at_limit(&self) -> Option<&'static str> {
        if self.upper_limit.is_some_and(|limit| self.last >= limit) {
            Some(w::AT_UPPER)
        } else if self.lower_limit.is_some_and(|limit| self.last <= limit) {
            Some(w::AT_LOWER)
        } else {
            None
        }
    }
}

impl ScanList {
    /// When the prices are from: a time today, else their day.
    #[must_use]
    pub fn when(&self, today: Date) -> String {
        match day(&self.day) {
            Some(of) if of != today => w::of_day(&en_in::date(of)),
            _ => w::at_time(&en_in::clock(self.as_of)),
        }
    }

    /// The shares left out, in words; `None` when every one was ranked.
    #[must_use]
    pub fn left_out(&self) -> Option<String> {
        let parts: Vec<String> = [
            (self.left_out.untraded, w::untraded as fn(&str) -> String),
            (self.left_out.unknown, w::unknown),
            (self.left_out.filtered, w::filtered),
        ]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, words)| words(&en_in::quantity(i64::try_from(count).unwrap_or(i64::MAX))))
        .collect();
        (!parts.is_empty()).then(|| w::left_out(&parts.join(w::JOIN)))
    }

    /// What to know of the list because something could not be read.
    #[must_use]
    pub fn warnings(&self) -> Vec<&'static str> {
        self.missing
            .iter()
            .filter_map(|what| w::missing(what))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::Month;

    fn typed(lowest: &str, highest: &str, crore: &str) -> Filters {
        Filters {
            lowest: lowest.into(),
            highest: highest.into(),
            crore: crore.into(),
        }
    }

    fn list(json: &str) -> ScanList {
        serde_json::from_str(json).expect("list")
    }

    const ANSWER: &str = r#"{"list":"gainers","day":"2026-12-30",
        "as_of":"2026-12-30T10:30:00+05:30","shares":2400,"year_range_for":null,
        "missing":["corporate_actions","something_new"],
        "left_out":{"untraded":1200,"unknown":1,"filtered":0},
        "rows":[{"exchange":"NSE","symbol":"DUNE","company":"Dune Mills","instrument":"NSE:X",
        "figure":"5","last":"105","change_percent":"5","previous_close":"100","open":null,
        "high":null,"low":null,"volume":null,"lower_limit":"95","upper_limit":"105"}]}"#;

    #[test]
    fn every_list_of_the_engine_is_one_kind_and_way() {
        let mut codes: Vec<&str> = Vec::new();
        for kind in Kind::ALL {
            codes.push(kind.ranking(Way::Up).code());
            if kind.ways().is_some() {
                codes.push(kind.ranking(Way::Down).code());
            } else {
                assert_eq!(kind.ranking(Way::Up), kind.ranking(Way::Down));
            }
        }
        let all: Vec<&str> = Ranking::ALL.iter().map(|r| r.code()).collect();
        assert_eq!(codes, all);
    }

    #[test]
    fn a_figure_is_worded_as_its_list_means_it() {
        let of = |kind: Kind, figure: &str| kind.worded(figure.parse().expect("figure"));
        assert_eq!(of(Kind::Gaps, "3.456"), "+3.46%");
        assert_eq!(of(Kind::Gaps, "-3"), "-3.00%");
        assert_eq!(of(Kind::Volume, "4.25"), "4.3×");
        assert_eq!(of(Kind::Turnover, "123456789"), "12.3 Cr");
        assert_eq!(of(Kind::Day, "0"), w::AT_IT);
        assert_eq!(of(Kind::Year, "1.5"), "1.50%");
    }

    #[test]
    fn filters_read_as_typed_and_say_which_box_does_not() {
        let read = typed(" 1,000 ", "₹2500.50", "0.5").read().expect("read");
        assert_eq!(read.lowest, Some(1000.into()));
        assert_eq!(read.turnover, Some(5_000_000.into()));
        assert_eq!(
            read.worded().as_deref(),
            Some("from ₹1,000 to ₹2,500.5, with at least 50.0 L traded")
        );
        assert_eq!(typed("", " ", "0").read(), Ok(Limits::default()));
        assert_eq!(Limits::default().worded(), None);
        assert_eq!(typed("x", "", "").read(), Err(Unread::Lowest));
        assert_eq!(typed("", "-1", "").read(), Err(Unread::Highest));
        assert_eq!(typed("10", "9", "").read(), Err(Unread::Crossed));
        assert_eq!(
            typed("", "", "79228162514264337593543950335").read(),
            Err(Unread::Crore)
        );
    }

    #[test]
    fn an_answer_says_its_day_what_it_leaves_out_and_what_it_lacks() {
        let list = list(ANSWER);
        let day = |day| Date::from_calendar_date(2026, Month::December, day).expect("day");
        assert_eq!(list.when(day(30)), w::at_time("10:30:00 IST"));
        assert_eq!(list.when(day(31)), w::of_day("30 Dec 2026"));
        let left_out = list.left_out().expect("words");
        assert!(left_out.contains("1,200") && !left_out.contains("filter"));
        assert_eq!(list.warnings(), [w::NO_ACTIONS]);
        assert_eq!(list.rows[0].volume, None);
        assert_eq!(list.rows[0].at_limit(), Some(w::AT_UPPER));
    }
}
