//! The Company widget's view model: a share's results, what NSE told of its
//! company, how much of its trading was delivered, and what the exchange
//! says of it today (its price band and the surveillance it is under).
//!
//! The figures are the engine's answers ([`crate::engine::route`]):
//! [`CompanyResults`], [`CompanyEvents`], [`DeliveryDays`], and the
//! [`PriceBand`] and [`Surveillance`] of a
//! [`PriceShare`](crate::engine::PriceShare). A figure that was not given
//! is `None`, which a client says and never shows as zero.

use flinttrade_core::Decimal;
use serde::{Deserialize, Serialize};
use time::{Date, Month};

use crate::{en_in, words::company as w};

/// How long each period of a company's results is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Every {
    /// Three months.
    #[default]
    Quarter,
    /// A financial year.
    Year,
}

impl Every {
    /// The engine's code for it.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Quarter => "quarter",
            Self::Year => "year",
        }
    }
}

/// How large each company on NSE is and its sector.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Companies {
    /// The day the sizes are of, `2026-12-28`.
    #[serde(default)]
    pub as_of: Option<String>,
    /// Every company either is known of, by its code.
    pub companies: Vec<Placed>,
}

/// One company of [`Companies`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placed {
    /// Its code.
    pub symbol: String,
    /// What NSE says it does, such as Financial Services.
    #[serde(default)]
    pub sector: Option<String>,
    /// What all its shares are worth, in rupees.
    #[serde(default)]
    pub size: Option<Decimal>,
}

/// A share's price band for one day, from NSE's list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceBand {
    /// The session the list was made after, `2026-12-28`.
    pub day: String,
    /// How far it may move from the previous close, in percent. `None` when
    /// it has no fixed band, as a share with futures and options.
    #[serde(default)]
    pub percent: Option<u32>,
}

/// The surveillance measures a share is under, each by its stage; `None`
/// for one it is not under.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Surveillance {
    /// The session the list was made after, `2026-12-28`.
    pub day: String,
    /// Graded surveillance.
    #[serde(default)]
    pub gsm: Option<u8>,
    /// Long-term additional surveillance.
    #[serde(default)]
    pub long_term_asm: Option<u8>,
    /// Short-term additional surveillance.
    #[serde(default)]
    pub short_term_asm: Option<u8>,
    /// Enhanced surveillance of small companies.
    #[serde(default)]
    pub esm: Option<u8>,
    /// Insolvency: 0 announced, else its stage.
    #[serde(default)]
    pub insolvency: Option<u8>,
    /// It settles by delivery only: no intraday trades.
    #[serde(default)]
    pub delivery_only: bool,
}

impl Surveillance {
    /// The measures it is under, each in words.
    #[must_use]
    pub fn measures(&self) -> Vec<String> {
        let mut measures: Vec<String> = [
            (w::GSM, self.gsm),
            (w::LONG_TERM_ASM, self.long_term_asm),
            (w::SHORT_TERM_ASM, self.short_term_asm),
            (w::ESM, self.esm),
        ]
        .into_iter()
        .filter_map(|(name, stage)| Some(w::at_stage(name, stage?)))
        .collect();
        measures.extend(self.insolvency.map(|stage| match stage {
            0 => w::INSOLVENCY_ANNOUNCED.to_owned(),
            stage => w::at_stage(w::INSOLVENCY, stage),
        }));
        measures
    }
}

/// [`crate::engine::route::PRICE_RESULTS`]'s answer, inside an
/// [`Answer`](crate::engine::Answer).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CompanyResults {
    /// The company's name.
    pub company: String,
    /// `consolidated` (with its subsidiaries) or `standalone`.
    pub statement: String,
    /// What the figures are in: `crore` of rupees.
    pub unit: String,
    /// Its periods, the oldest first.
    pub results: Vec<PeriodResult>,
}

/// One period's results.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PeriodResult {
    /// The month it ended in, `2026-09`.
    pub ended: String,
    /// Sales.
    #[serde(default)]
    pub revenue: Option<Decimal>,
    /// Profit from running the business.
    #[serde(default)]
    pub operating_profit: Option<Decimal>,
    /// What was left at the end; below zero, a loss.
    #[serde(default)]
    pub net_profit: Option<Decimal>,
}

/// A month as the engine writes it, `2026-09`.
fn month(text: &str) -> Option<(i32, Month)> {
    let (year, month) = text.split_once('-')?;
    let month = Month::try_from(month.parse::<u8>().ok()?).ok()?;
    Some((year.parse().ok()?, month))
}

impl PeriodResult {
    /// The month it ended in: `Sep 2026`; the engine's text when it does not
    /// read as one.
    #[must_use]
    pub fn period(&self) -> String {
        period(&self.ended)
    }
}

/// `Sep 2026` for `2026-09`, or `ended` itself.
fn period(ended: &str) -> String {
    month(ended)
        .and_then(|(year, month)| Date::from_calendar_date(year, month, 1).ok())
        .map_or_else(
            || ended.to_owned(),
            |day| {
                let text = en_in::date(day);
                text.split_once(' ')
                    .map_or(text.clone(), |(_, rest)| rest.to_owned())
            },
        )
}

impl CompanyResults {
    /// The period a year before `period`, when it is here.
    #[must_use]
    pub fn year_before(&self, period: &PeriodResult) -> Option<&PeriodResult> {
        let (year, this) = month(&period.ended)?;
        self.results
            .iter()
            .find(|r| month(&r.ended) == Some((year - 1, this)))
    }
}

/// How far `now` is from `before`, in percent. `None` when either is not
/// known, or `before` is no profit to measure from.
#[must_use]
pub fn grown(now: Option<Decimal>, before: Option<Decimal>) -> Option<Decimal> {
    let (now, before) = (now?, before?);
    if before <= Decimal::ZERO {
        return None;
    }
    now.checked_sub(before)?
        .checked_div(before)?
        .checked_mul(Decimal::ONE_HUNDRED)
}

/// An amount in crore: whole from a hundred up, else with two decimals.
#[must_use]
pub fn crore(amount: Option<Decimal>) -> String {
    amount.map_or_else(
        || w::NOT_GIVEN.to_owned(),
        |a| {
            en_in::number(
                a,
                if a.abs() >= Decimal::ONE_HUNDRED {
                    0
                } else {
                    2
                },
            )
        },
    )
}

/// [`crate::engine::route::PRICE_EVENTS`]'s answer, inside an
/// [`Answer`](crate::engine::Answer).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct CompanyEvents {
    /// What stands, by the day it happens; those with no day last.
    pub events: Vec<CompanyEvent>,
    /// What NSE changed or took back. Never counted with the others.
    #[serde(default)]
    pub replaced: Vec<CompanyEvent>,
    /// The days whose file is not in, `2026-12-29`.
    #[serde(default)]
    pub missing: Vec<String>,
}

/// One thing NSE told of a company.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct CompanyEvent {
    /// `action`, `meeting` or `results`.
    pub kind: String,
    /// The day it happens (an action's ex-day), `2026-12-29`.
    #[serde(default)]
    pub day: Option<String>,
    /// NSE's own words for it.
    #[serde(default)]
    pub purpose: String,
    /// An action's record day.
    #[serde(default)]
    pub record_day: Option<String>,
    /// What an action does, by code: `dividend`, `split`.
    #[serde(default)]
    pub does: Vec<String>,
    /// The rupees an action pays for one share, when it could be read.
    #[serde(default)]
    pub pays: Option<Decimal>,
    /// What an action turns shares into, when it could be read.
    #[serde(default)]
    pub shares: Option<ShareChange>,
    /// The day a meeting was moved from.
    #[serde(default)]
    pub moved_from: Option<String>,
    /// Whether a meeting is for results.
    #[serde(default)]
    pub for_results: bool,
}

/// `before` shares become `after`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ShareChange {
    /// Held before.
    pub before: Decimal,
    /// Held after.
    pub after: Decimal,
}

/// A day as the engine writes it, `2026-12-29`.
#[must_use]
pub fn day(text: &str) -> Option<Date> {
    let (year, rest) = text.split_once('-')?;
    let (month, day) = rest.split_once('-')?;
    let month = Month::try_from(month.parse::<u8>().ok()?).ok()?;
    Date::from_calendar_date(year.parse().ok()?, month, day.parse().ok()?).ok()
}

impl CompanyEvent {
    /// The day it happens.
    #[must_use]
    pub fn on(&self) -> Option<Date> {
        self.day.as_deref().and_then(day)
    }

    /// What it is: `Dividend`, `Bonus shares`, `Board meeting`.
    #[must_use]
    pub fn title(&self) -> String {
        match self.kind.as_str() {
            "meeting" if self.for_results => w::MEETING_FOR_RESULTS.to_owned(),
            "meeting" => w::MEETING.to_owned(),
            "results" => w::RESULTS_SENT.to_owned(),
            _ => {
                let does: Vec<&str> = self.does.iter().filter_map(|code| w::does(code)).collect();
                if does.is_empty() {
                    w::ACTION.to_owned()
                } else {
                    does.join(w::AND)
                }
            }
        }
    }

    /// What it means for a holder, else NSE's own words.
    #[must_use]
    pub fn detail(&self) -> String {
        let mut parts = Vec::new();
        if let Some(pays) = self.pays {
            parts.push(w::pays(pays));
        }
        if let Some(change) = &self.shares {
            parts.push(w::become_shares(change.before, change.after));
        }
        if parts.is_empty() && !self.purpose.trim().is_empty() {
            parts.push(self.purpose.trim().to_owned());
        }
        if let Some(day) = self.record_day.as_deref().and_then(day) {
            parts.push(w::record_day(day));
        }
        if let Some(day) = self.moved_from.as_deref().and_then(day) {
            parts.push(w::moved_from(day));
        }
        parts.join(w::JOIN)
    }
}

/// A company's events around a day.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Around<'a> {
    /// That day and after, the nearest first.
    pub coming: Vec<&'a CompanyEvent>,
    /// Before it, the newest first.
    pub past: Vec<&'a CompanyEvent>,
    /// With no day.
    pub undated: Vec<&'a CompanyEvent>,
}

impl CompanyEvents {
    /// The events that stand, sorted around `today`.
    #[must_use]
    pub fn around(&self, today: Date) -> Around<'_> {
        let mut around = Around::default();
        for event in &self.events {
            match event.on() {
                None => around.undated.push(event),
                Some(day) if day >= today => around.coming.push(event),
                Some(_) => around.past.push(event),
            }
        }
        around.coming.sort_by_key(|e| e.on());
        around.past.sort_by_key(|e| std::cmp::Reverse(e.on()));
        around
    }
}

/// [`crate::engine::route::PRICE_DELIVERY`]'s answer, inside an
/// [`Answer`](crate::engine::Answer).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct DeliveryDays {
    /// The days it traded, the oldest first.
    pub days: Vec<DeliveryDay>,
    /// The days whose file is not in, `2026-12-29`.
    #[serde(default)]
    pub missing: Vec<String>,
}

/// One day's trading in a share, and how much of it was delivered.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DeliveryDay {
    /// The day, `2026-12-28`.
    pub day: String,
    /// NSE's series: `EQ`, `BE`.
    #[serde(default)]
    pub series: String,
    /// Shares traded.
    pub traded: i64,
    /// Those delivered. `None` when NSE gives no figure.
    #[serde(default)]
    pub delivered: Option<i64>,
}

impl DeliveryDay {
    /// How much of the day's trading was delivered, in percent.
    #[must_use]
    pub fn percent(&self) -> Option<Decimal> {
        percent(self.delivered?, self.traded)
    }
}

fn percent(delivered: i64, traded: i64) -> Option<Decimal> {
    (traded > 0).then(|| Decimal::from(delivered) * Decimal::ONE_HUNDRED / Decimal::from(traded))
}

impl DeliveryDays {
    /// Of everything traded on the days with a figure, how much was
    /// delivered, in percent.
    #[must_use]
    pub fn overall(&self) -> Option<Decimal> {
        let (delivered, traded) = self
            .days
            .iter()
            .filter_map(|d| Some((d.delivered?, d.traded)))
            .fold((0_i64, 0_i64), |(a, b), (d, t)| {
                (a.saturating_add(d), b.saturating_add(t))
            });
        percent(delivered, traded)
    }
}

/// A line naming the days in `missing`, or counting them when they are many.
#[must_use]
pub fn missing_line(missing: &[String]) -> Option<String> {
    const NAMED: usize = 3;
    let days: Vec<Date> = missing.iter().filter_map(|d| day(d)).collect();
    match days.len() {
        0 => None,
        1..=NAMED => {
            let names: Vec<String> = days.iter().map(|&d| en_in::day_month(d)).collect();
            Some(w::missing_days(&names.join(", ")))
        }
        many => Some(w::missing_count(many)),
    }
}

/// [`crate::engine::route::PRICE_HOLDERS`]'s answer, inside an
/// [`Answer`](crate::engine::Answer): who owns a company.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Owners {
    /// The quarters, the oldest first.
    pub quarters: Vec<OwnersQuarter>,
}

/// Who owned a company at a quarter's end, in percent of its shares.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct OwnersQuarter {
    /// The month it ended in, `2026-09`.
    pub ended: String,
    /// Those who started or control it.
    pub promoters: Option<Decimal>,
    /// Foreign funds.
    pub foreign_funds: Option<Decimal>,
    /// Indian mutual funds.
    pub mutual_funds: Option<Decimal>,
    /// Insurers, banks and other Indian funds.
    pub other_indian_funds: Option<Decimal>,
    /// Everyone else.
    pub public: Option<Decimal>,
}

impl OwnersQuarter {
    /// The month it ended in, as [`PeriodResult::period`].
    #[must_use]
    pub fn period(&self) -> String {
        period(&self.ended)
    }

    /// Each kind of owner, in the order of [`Self`]'s fields.
    #[must_use]
    pub const fn shares(&self) -> [Option<Decimal>; 5] {
        [
            self.promoters,
            self.foreign_funds,
            self.mutual_funds,
            self.other_indian_funds,
            self.public,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dec(text: &str) -> Decimal {
        text.parse().expect("decimal")
    }

    fn on(day: u8) -> Date {
        Date::from_calendar_date(2026, Month::December, day).expect("day")
    }

    #[test]
    fn results_read_with_what_was_not_given_left_out() {
        let read: CompanyResults = serde_json::from_str(
            r#"{"exchange":"NSE","symbol":"DUNE","company":"Dune Mills","statement":"consolidated",
            "every":"quarter","unit":"crore","results":[
            {"ended":"2025-09","revenue":"100","operating_profit":"20","net_profit":"10"},
            {"ended":"2026-09","revenue":"20350.25","operating_profit":null,"net_profit":"-12.5"}]}"#,
        )
        .expect("results");
        let last = &read.results[1];
        assert_eq!(last.period(), "Sep 2026");
        assert_eq!(crore(last.revenue), "20,350");
        assert_eq!(crore(last.operating_profit), w::NOT_GIVEN);
        assert_eq!(crore(last.net_profit), "-12.50");
        let before = read.year_before(last).expect("a year before");
        assert_eq!(before.ended, "2025-09");
        assert_eq!(read.year_before(before), None);
        assert_eq!(
            PeriodResult {
                ended: "soon".into(),
                ..last.clone()
            }
            .period(),
            "soon"
        );
    }

    #[test]
    fn growth_is_never_measured_from_a_loss() {
        assert_eq!(grown(Some(dec("150")), Some(dec("100"))), Some(dec("50")));
        assert_eq!(grown(Some(dec("-50")), Some(dec("100"))), Some(dec("-150")));
        assert_eq!(grown(Some(dec("50")), Some(dec("-100"))), None);
        assert_eq!(grown(Some(dec("50")), Some(dec("0"))), None);
        assert_eq!(grown(None, Some(dec("100"))), None);
    }

    fn events() -> CompanyEvents {
        serde_json::from_str(
            r#"{"symbol":"DUNE","events":[
            {"kind":"results","day":"2026-12-02","purpose":"Results","told_first":"2026-12-02","told_last":"2026-12-02"},
            {"kind":"action","day":"2026-12-10","purpose":"DIV - RS 5 PER SH","told_first":"2026-12-01","told_last":"2026-12-09",
             "record_day":"2026-12-10","does":["dividend"],"pays":"5","shares":null},
            {"kind":"action","day":"2026-12-30","purpose":"SPLIT","does":["split","bonus"],"pays":null,
             "shares":{"before":"2","after":"10"}},
            {"kind":"action","day":null,"purpose":"SCHEME OF X","does":[],"pays":null,"shares":null},
            {"kind":"meeting","day":"2027-01-20","purpose":"Financial Results","moved_from":"2027-01-18","for_results":true}],
            "replaced":[{"kind":"action","day":"2026-12-10","purpose":"DIV - RS 4 PER SH","does":["dividend"],"pays":"4","shares":null}],
            "missing":["2026-12-29"]}"#,
        )
        .expect("events")
    }

    #[test]
    fn events_sort_around_today_and_say_what_they_do() {
        let read = events();
        let around = read.around(on(30));
        let titles = |list: &[&CompanyEvent]| list.iter().map(|e| e.title()).collect::<Vec<_>>();
        assert_eq!(
            titles(&around.coming),
            ["Split and Bonus shares", w::MEETING_FOR_RESULTS]
        );
        assert_eq!(titles(&around.past), ["Dividend", w::RESULTS_SENT]);
        assert_eq!(titles(&around.undated), [w::ACTION]);
        assert_eq!(around.coming[0].detail(), "2 shares become 10");
        assert_eq!(
            around.coming[1].detail(),
            "Financial Results, moved from 18 Jan 2027"
        );
        assert_eq!(
            around.past[0].detail(),
            "₹5.00 a share, record day 10 Dec 2026"
        );
        assert_eq!(around.undated[0].detail(), "SCHEME OF X");
    }

    #[test]
    fn delivery_counts_only_days_with_a_figure() {
        let read: DeliveryDays = serde_json::from_str(
            r#"{"symbol":"DUNE","days":[
            {"day":"2026-12-24","series":"EQ","traded":100,"delivered":62},
            {"day":"2026-12-28","series":"EQ","traded":300,"delivered":100},
            {"day":"2026-12-29","series":"EQ","traded":900,"delivered":null}],"missing":[]}"#,
        )
        .expect("delivery");
        assert_eq!(read.days[0].percent(), Some(dec("62")));
        assert_eq!(read.days[2].percent(), None);
        assert_eq!(read.overall(), Some(dec("40.5")));
        assert_eq!(DeliveryDays::default().overall(), None);
        let idle = DeliveryDay {
            traded: 0,
            delivered: Some(0),
            ..read.days[0].clone()
        };
        assert_eq!(idle.percent(), None);
    }

    #[test]
    fn missing_days_are_named_until_they_are_many() {
        let days = |n: u8| {
            (1..=n)
                .map(|d| format!("2026-12-{d:02}"))
                .collect::<Vec<_>>()
        };
        assert_eq!(missing_line(&[]), None);
        assert!(
            missing_line(&days(2))
                .expect("line")
                .contains("1 Dec, 2 Dec")
        );
        assert!(missing_line(&days(9)).expect("line").contains('9'));
    }

    #[test]
    fn surveillance_names_only_the_measures_a_share_is_under() {
        let read: Surveillance = serde_json::from_str(
            r#"{"day":"2026-12-28","gsm":null,"long_term_asm":2,"short_term_asm":null,"esm":null,
            "insolvency":0,"delivery_only":true}"#,
        )
        .expect("surveillance");
        assert_eq!(
            read.measures(),
            [
                w::at_stage(w::LONG_TERM_ASM, 2),
                w::INSOLVENCY_ANNOUNCED.to_owned()
            ]
        );
        assert!(Surveillance::default().measures().is_empty());
    }
}
