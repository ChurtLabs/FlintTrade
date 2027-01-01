//! Strategy schedules: a saved strategy that starts on the Practice account
//! at a time of day and stops at another, on the exchange's trading days.
//!
//! This module holds the rules: [`read`] checks what was asked for, and
//! [`Schedule::next_step`] says what is to be done now. Starting, stopping,
//! the calendar and the clock stay with the caller.
//!
//! A schedule starts its strategy once a day at the most; when a start was
//! left out and its owner then changes it, the new time counts. What the kill
//! switch ended stays ended that day, and so does a strategy that ended by
//! itself. A start that is [`LATE`] or later is missed, not made up for: the
//! market has moved on from what its owner planned.

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_core::codes::Product;
use flinttrade_core::ist::IstDateTime;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::{Date, Duration, Time};

/// How long after its time a start may still be made.
pub const LATE: Duration = Duration::minutes(10);
/// Where a strategy can trade on Practice by a schedule. No calendar here
/// says when BSE's currency contracts trade.
pub const EXCHANGES: [&str; 6] = ["NSE", "BSE", "NFO", "BFO", "MCX", "CDS"];
/// The longest symbol taken.
const LONGEST: usize = 64;

time::serde::format_description!(hm, Time, "[hour]:[minute]");
time::serde::format_description!(ymd, Date, "[year]-[month]-[day]");

/// A day of the week.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[allow(missing_docs, reason = "the days' own names")]
pub enum Weekday {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Weekday {
    /// Every day, Monday first. The exchange's calendar leaves out those it
    /// does not trade on.
    pub const ALL: [Self; 7] = [
        Self::Mon,
        Self::Tue,
        Self::Wed,
        Self::Thu,
        Self::Fri,
        Self::Sat,
        Self::Sun,
    ];

    /// The day `date` is.
    #[must_use]
    pub fn of(date: Date) -> Self {
        Self::ALL[usize::from(date.weekday().number_days_from_monday())]
    }
}

/// What a schedule starts, and when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spec {
    /// The saved strategy. Its newest version starts.
    pub strategy: i64,
    /// The exchange segment.
    pub exchange: String,
    /// The symbol, as the exchange writes it.
    pub symbol: String,
    /// By the strategy's holding when not given.
    #[serde(default)]
    pub product: Option<String>,
    /// The strategy's settings that differ from its own.
    #[serde(default)]
    pub settings: BTreeMap<String, Value>,
    /// The money its sizes are a part of.
    #[serde(default)]
    pub money: Option<Decimal>,
    /// The codes of the warnings its owner has read and accepts. Any other
    /// one stops a start.
    #[serde(default)]
    pub understood: Vec<String>,
    /// When it starts, IST.
    #[serde(with = "hm")]
    pub start: Time,
    /// When it stops, the same day.
    #[serde(with = "hm")]
    pub stop: Time,
    /// Close what it holds as it stops.
    #[serde(default)]
    pub close: bool,
    /// The days of the week it starts on.
    pub days: Vec<Weekday>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    strategy: i64,
    exchange: String,
    symbol: String,
    product: Option<String>,
    #[serde(default)]
    settings: BTreeMap<String, Value>,
    money: Option<Decimal>,
    #[serde(default)]
    understood: Vec<String>,
    start: String,
    stop: String,
    #[serde(default)]
    close: bool,
    days: Option<Vec<Weekday>>,
}

fn time_of_day(text: &str) -> Result<Time, String> {
    let format = time::macros::format_description!("[hour]:[minute]");
    Time::parse(text.trim(), format)
        .map_err(|_| format!("Write the time {text:?} as HH:MM, such as 09:20."))
}

/// Reads a schedule from JSON.
///
/// # Errors
///
/// What is wrong, as a sentence for the user.
pub fn read(body: &Value) -> Result<Spec, String> {
    let asked = Asked::deserialize(body).map_err(|error| format!("Not understood: {error}."))?;
    let exchange = asked.exchange.trim().to_ascii_uppercase();
    if !EXCHANGES.contains(&exchange.as_str()) {
        return Err(format!(
            "Exchange must be one of: {}.",
            EXCHANGES.join(", ")
        ));
    }
    let symbol = asked.symbol.trim().to_ascii_uppercase();
    if symbol.is_empty() || symbol.len() > LONGEST || symbol.chars().any(char::is_control) {
        return Err("Name the symbol it trades.".to_owned());
    }
    let product = asked.product.map(|code| code.trim().to_ascii_uppercase());
    if product
        .as_deref()
        .is_some_and(|code| Product::from_code(code).is_err())
    {
        return Err("The product is not known.".to_owned());
    }
    if asked.money.is_some_and(|money| money <= Decimal::ZERO) {
        return Err("The money must be above zero.".to_owned());
    }
    let (start, stop) = (time_of_day(&asked.start)?, time_of_day(&asked.stop)?);
    if start >= stop {
        return Err("It must start before it stops, on the same day.".to_owned());
    }
    let mut days = asked.days.unwrap_or_else(|| Weekday::ALL.to_vec());
    days.sort_unstable();
    days.dedup();
    if days.is_empty() {
        return Err("Choose at least one day.".to_owned());
    }
    Ok(Spec {
        strategy: asked.strategy,
        exchange,
        symbol,
        product,
        settings: asked.settings,
        money: asked.money,
        understood: asked.understood,
        start,
        stop,
        close: asked.close,
        days,
    })
}

/// What became of a schedule's last start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Last {
    /// The day it was for.
    #[serde(with = "ymd")]
    pub day: Date,
    /// When that was settled.
    pub at: IstDateTime,
    /// Whether it started.
    pub started: bool,
    /// Why it did not start, or how it ended: a code.
    pub reason: Option<String>,
    /// Nothing of it is left to stop.
    pub over: bool,
}

impl Last {
    /// It started at `at`.
    #[must_use]
    pub fn started(at: IstDateTime) -> Self {
        Self {
            day: at.date(),
            at,
            started: true,
            reason: None,
            over: false,
        }
    }

    /// It did not start, because of `reason`.
    #[must_use]
    pub fn skipped(at: IstDateTime, reason: &str) -> Self {
        Self {
            started: false,
            reason: Some(reason.to_owned()),
            over: true,
            ..Self::started(at)
        }
    }
}

/// A schedule as it is kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    /// Its number, never used again.
    pub id: u64,
    /// What it starts, and when.
    #[serde(flatten)]
    pub spec: Spec,
    /// Whether it starts anything.
    pub enabled: bool,
    /// When it was made, changed or switched on. It makes no start that was
    /// due before.
    pub since: IstDateTime,
    /// Its last start.
    #[serde(default)]
    pub last: Option<Last>,
}

/// What is known of the day for one schedule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Day {
    /// Whether its exchange trades today; `None` when no calendar says.
    pub trades: Option<bool>,
    /// The kill switch is on, or was today.
    pub killed: bool,
    /// Its strategy ended by itself today.
    pub ended_itself: bool,
}

/// Why a start is left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// FlintTrade was not running, or the computer slept.
    Missed,
    /// No calendar said whether the exchange trades today.
    NoCalendar,
    /// The kill switch is on, or was today.
    KillSwitch,
    /// The strategy ended by itself today.
    EndedToday,
}

impl Why {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Missed => "missed",
            Self::NoCalendar => "no_calendar",
            Self::KillSwitch => "kill_switch_active",
            Self::EndedToday => "ended_today",
        }
    }
}

/// What a schedule is to do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Start the strategy.
    Start,
    /// Stop what it started.
    Stop,
    /// Leave today's start out, and say why.
    Skip(Why),
}

impl Schedule {
    /// When `time` is on `day`.
    fn on(day: Date, time: Time) -> IstDateTime {
        IstDateTime::new(day, time)
    }

    /// What is to be done at `now`, if anything.
    #[must_use]
    pub fn next_step(&self, now: IstDateTime, today: &Day) -> Option<Step> {
        if let Some(last) = self.last.as_ref().filter(|last| !last.over) {
            let ends = Self::on(last.day, self.spec.stop);
            return (now >= ends).then_some(Step::Stop);
        }
        let day = now.date();
        let starts = Self::on(day, self.spec.start);
        // One that was left out may be tried again once its owner changed it.
        let is_settled = self
            .last
            .as_ref()
            .is_some_and(|last| last.day >= day && (last.started || last.at >= self.since));
        if !self.enabled
            || is_settled
            || now < starts
            || self.since > starts
            || !self.spec.days.contains(&Weekday::of(day))
            || today.trades == Some(false)
        {
            return None;
        }
        let is_late =
            now.as_offset() >= starts.as_offset() + LATE || now >= Self::on(day, self.spec.stop);
        match today.trades {
            None => is_late.then_some(Step::Skip(Why::NoCalendar)),
            _ if is_late => Some(Step::Skip(Why::Missed)),
            _ if today.killed => Some(Step::Skip(Why::KillSwitch)),
            _ if today.ended_itself => Some(Step::Skip(Why::EndedToday)),
            _ => Some(Step::Start),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use time::macros::{date, time};

    use super::*;

    /// Friday 18 December 2026.
    fn at(hour: u8, minute: u8) -> IstDateTime {
        let midnight = IstDateTime::new(date!(2026 - 12 - 18), time!(0:00));
        IstDateTime::from_offset(
            midnight.as_offset() + Duration::minutes(i64::from(hour) * 60 + i64::from(minute)),
        )
    }

    fn body() -> Value {
        json!({"strategy": 3, "exchange": "nse", "symbol": " itc ", "start": "09:20",
            "stop": "15:10", "close": true})
    }

    fn kept() -> Schedule {
        Schedule {
            id: 1,
            spec: read(&body()).expect("valid"),
            enabled: true,
            since: at(8, 0),
            last: None,
        }
    }

    fn day(open: bool) -> Day {
        Day {
            trades: Some(open),
            ..Day::default()
        }
    }

    #[test]
    fn what_was_asked_for_is_read_and_tidied() {
        let spec = read(&body()).expect("valid");
        assert_eq!(
            (spec.exchange.as_str(), spec.symbol.as_str()),
            ("NSE", "ITC")
        );
        assert_eq!((spec.start, spec.stop), (time!(9:20), time!(15:10)));
        assert_eq!(spec.days, Weekday::ALL);
        assert!(spec.close);
        let kept: Spec = serde_json::from_value(json!(spec)).expect("reads back");
        assert_eq!(kept, spec);
    }

    #[test]
    fn a_wrong_one_is_refused_in_words() {
        for (key, value, word) in [
            ("start", json!("15:10"), "before"),
            ("start", json!("9.20"), "HH:MM"),
            ("exchange", json!("CRYPTO"), "Exchange"),
            ("exchange", json!("BCD"), "Exchange"),
            ("symbol", json!(""), "symbol"),
            ("days", json!([]), "day"),
            ("days", json!(["someday"]), "someday"),
            ("money", json!("0"), "above zero"),
            ("product", json!("XYZ"), "product"),
            ("other", json!(1), "other"),
        ] {
            let mut body = body();
            body[key] = value;
            let refused = read(&body).expect_err(key);
            assert!(refused.contains(word), "{key}: {refused}");
        }
    }

    #[test]
    fn it_starts_once_on_a_trading_day_and_stops_at_its_time() {
        let mut one = kept();
        assert_eq!(one.next_step(at(9, 19), &day(true)), None);
        assert_eq!(one.next_step(at(9, 20), &day(true)), Some(Step::Start));
        one.last = Some(Last::started(at(9, 20)));
        assert_eq!(one.next_step(at(9, 21), &day(true)), None);
        assert_eq!(one.next_step(at(15, 10), &day(true)), Some(Step::Stop));
        // Off, it starts no more, but what it started still stops.
        one.enabled = false;
        assert_eq!(one.next_step(at(15, 10), &day(true)), Some(Step::Stop));
        one.last.as_mut().expect("last").over = true;
        assert_eq!(one.next_step(at(15, 11), &day(true)), None);
    }

    #[test]
    fn it_stops_even_when_the_day_has_turned() {
        let mut one = kept();
        one.last = Some(Last::started(at(9, 20)));
        let tomorrow = IstDateTime::new(date!(2026 - 12 - 19), time!(8:00));
        assert_eq!(one.next_step(tomorrow, &day(false)), Some(Step::Stop));
    }

    #[test]
    fn it_does_not_start_on_other_days() {
        let mut one = kept();
        assert_eq!(one.next_step(at(9, 20), &day(false)), None, "a holiday");
        one.spec.days = vec![Weekday::Tue];
        assert_eq!(one.next_step(at(9, 20), &day(true)), None, "a Friday");
        one.spec.days = vec![Weekday::Fri];
        assert_eq!(one.next_step(at(9, 20), &day(true)), Some(Step::Start));
        one.enabled = false;
        assert_eq!(one.next_step(at(9, 20), &day(true)), None, "off");
    }

    #[test]
    fn a_late_start_is_missed_and_said_once() {
        let mut one = kept();
        assert_eq!(one.next_step(at(9, 29), &day(true)), Some(Step::Start));
        let missed = Some(Step::Skip(Why::Missed));
        assert_eq!(one.next_step(at(9, 30), &day(true)), missed);
        one.last = Some(Last::skipped(at(9, 30), "missed"));
        assert_eq!(one.next_step(at(9, 31), &day(true)), None);
        assert_eq!(
            one.next_step(at(15, 10), &day(true)),
            None,
            "nothing to stop"
        );
        // Made or switched on after today's start, it waits for the next day.
        one.last = None;
        one.since = at(9, 25);
        assert_eq!(one.next_step(at(9, 26), &day(true)), None);
        // Nobody knows if it is a trading day: it waits, then says so.
        one.since = at(8, 0);
        let unknown = Day::default();
        assert_eq!(one.next_step(at(9, 21), &unknown), None);
        let why = Some(Step::Skip(Why::NoCalendar));
        assert_eq!(one.next_step(at(9, 30), &unknown), why);
    }

    #[test]
    fn one_changed_after_a_start_that_was_left_out_starts_at_its_new_time_that_day() {
        let mut one = kept();
        one.last = Some(Last::skipped(at(9, 20), "decision_model_down"));
        one.spec.start = time!(9:40);
        assert_eq!(one.next_step(at(9, 40), &day(true)), None, "not changed");
        one.since = at(9, 25);
        assert_eq!(one.next_step(at(9, 40), &day(true)), Some(Step::Start));
        // One that did start has had its day.
        one.last = Some(Last {
            over: true,
            ..Last::started(at(9, 20))
        });
        assert_eq!(one.next_step(at(9, 40), &day(true)), None);
    }

    #[test]
    fn nothing_starts_again_after_the_kill_switch_or_an_end_of_its_own() {
        let one = kept();
        let mut today = day(true);
        today.killed = true;
        let why = Some(Step::Skip(Why::KillSwitch));
        assert_eq!(one.next_step(at(9, 20), &today), why);
        today.killed = false;
        today.ended_itself = true;
        let why = Some(Step::Skip(Why::EndedToday));
        assert_eq!(one.next_step(at(9, 20), &today), why);
    }
}
