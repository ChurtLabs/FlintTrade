//! The trade review: what the journal's recorded fills add up to.
//!
//! The engine records each fill it journals (time, symbol, side, quantity,
//! price, charges, and on a closing leg its realised P&L). This module is
//! the maths the terminal's Trade Review tool did in TypeScript
//! (`lib/journalAnalytics.ts` and the Fills table's footer), so the desk's
//! Journal screen and the web client read the same figures. It never sends
//! an order and reads no file: the caller passes the fills in.
//!
//! The rules are the terminal's:
//!
//! - A fill is **closed** when it carries a realised P&L that is not zero.
//!   Opening legs and manual fills with no P&L count in no figure but the
//!   fill list and the charges, which every fill of the range adds to.
//! - A fill restored from a Practice backup (strategy
//!   [`RESTORED_FROM_BACKUP`]) counts in every P&L total, never in a win
//!   rate, a streak or a strategy's track record.
//! - Days, weeks, months and weekdays are the IST calendar's. The engine's
//!   trade store keeps each fill time as UTC with no offset
//!   (`flinttrade_data.storage`), and its journal route sends it that way,
//!   so a time with no offset is read as UTC.
//!
//! Money is exact: each amount arrives as a decimal, read from the wire
//! through its float's shortest text ([`super::money::wire`]), so
//! `0.1 + 0.2` is `0.3`. Sums saturate rather than overflow.

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use time::{Date, Month, PrimitiveDateTime, Time, UtcOffset, Weekday};

use super::isotime;
use crate::ist::IstDateTime;

/// The strategy the engine writes on a fill restored from a Practice backup.
pub const RESTORED_FROM_BACKUP: &str = "Restored from backup";

/// The strategy name for a fill that has none.
pub const NO_STRATEGY: &str = "Unknown";

/// How many symbols the P&L-by-symbol list keeps.
pub const TOP_SYMBOLS: usize = 10;

/// How many days the best and worst day lists keep.
pub const TOP_DAYS: usize = 5;

/// BUY or SELL. Anything that is not `SELL` reads as a buy, as the terminal
/// read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    /// A buy.
    Buy,
    /// A sell.
    Sell,
}

impl Side {
    /// The side an action code names.
    #[must_use]
    pub fn of(action: &str) -> Self {
        if action.trim().eq_ignore_ascii_case("SELL") {
            Self::Sell
        } else {
            Self::Buy
        }
    }
}

/// One journalled fill, as the review reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fill {
    /// When it filled, in IST; `None` when the time does not read.
    pub at: Option<IstDateTime>,
    /// The broker's order id, when recorded.
    pub order_id: Option<String>,
    /// The symbol as the exchange writes it.
    pub symbol: String,
    /// The exchange segment.
    pub exchange: String,
    /// Buy or sell.
    pub side: Side,
    /// Units.
    pub quantity: i64,
    /// The fill price.
    pub price: Decimal,
    /// The entry price, on a closing leg (`None` when not above zero).
    pub entry: Option<Decimal>,
    /// The exit price, on a closing leg (`None` when not above zero).
    pub exit: Option<Decimal>,
    /// The realised P&L; `None` on an opening leg.
    pub pnl: Option<Decimal>,
    /// Charges (`None` when not above zero).
    pub fees: Option<Decimal>,
    /// The strategy, or empty.
    pub strategy: String,
}

impl Fill {
    /// Builds a fill from the values the engine sends, its amounts already
    /// read exactly ([`super::money::wire`]). Prices and charges at or below
    /// zero are left out, as the terminal left them out.
    #[must_use]
    #[allow(clippy::too_many_arguments)] // one argument per recorded column
    pub fn read(
        timestamp: &str,
        order_id: Option<&str>,
        symbol: &str,
        exchange: &str,
        action: &str,
        quantity: i64,
        price: Decimal,
        entry: Option<Decimal>,
        exit: Option<Decimal>,
        pnl: Option<Decimal>,
        fees: Option<Decimal>,
        strategy: Option<&str>,
    ) -> Self {
        let positive = |value: Option<Decimal>| value.filter(|v| *v > Decimal::ZERO);
        Self {
            at: fill_time(timestamp),
            order_id: order_id.filter(|id| !id.is_empty()).map(str::to_owned),
            symbol: symbol.trim().to_uppercase(),
            exchange: exchange.trim().to_owned(),
            side: Side::of(action),
            quantity,
            price,
            entry: positive(entry),
            exit: positive(exit),
            pnl,
            fees: positive(fees),
            strategy: strategy.unwrap_or_default().to_owned(),
        }
    }

    /// Quantity times price.
    #[must_use]
    pub fn value(&self) -> Decimal {
        Decimal::from(self.quantity).saturating_mul(self.price)
    }

    /// Whether the fill was restored from a Practice backup.
    #[must_use]
    pub fn restored(&self) -> bool {
        self.strategy == RESTORED_FROM_BACKUP
    }

    /// The realised P&L when the fill is closed: present and not zero.
    #[must_use]
    pub fn closed_pnl(&self) -> Option<Decimal> {
        self.pnl.filter(|p| !p.is_zero())
    }

    /// The IST date it filled on.
    #[must_use]
    pub fn day(&self) -> Option<Date> {
        self.at.map(IstDateTime::date)
    }
}

/// A fill time as the engine sends it, in IST: ISO 8601, with an offset, or
/// UTC when it has none, as the trade store keeps it
/// (`2026-12-14T04:35:12` is 10:05:12 IST).
#[must_use]
pub fn fill_time(text: &str) -> Option<IstDateTime> {
    let parsed = isotime::fromisoformat(text.trim())?;
    let date =
        Date::from_calendar_date(parsed.year, Month::try_from(parsed.month).ok()?, parsed.day)
            .ok()?;
    let time = Time::from_hms_micro(
        parsed.hour,
        parsed.minute,
        parsed.second,
        parsed.microsecond,
    )
    .ok()?;
    let seconds = i32::try_from(parsed.offset_us.unwrap_or(0) / 1_000_000).ok()?;
    let offset = UtcOffset::from_whole_seconds(seconds).ok()?;
    Some(IstDateTime::from_offset(
        PrimitiveDateTime::new(date, time).assume_offset(offset),
    ))
}

fn sum(values: impl IntoIterator<Item = Decimal>) -> Decimal {
    values
        .into_iter()
        .fold(Decimal::ZERO, Decimal::saturating_add)
}

fn mean(values: &[Decimal]) -> Decimal {
    if values.is_empty() {
        return Decimal::ZERO;
    }
    sum(values.iter().copied())
        .checked_div(Decimal::from(values.len()))
        .unwrap_or_default()
}

/// `part` of `whole` in percent; zero when there is no whole.
#[must_use]
pub fn percent_of(part: usize, whole: usize) -> Decimal {
    if whole == 0 {
        return Decimal::ZERO;
    }
    (Decimal::from(part) * Decimal::ONE_HUNDRED)
        .checked_div(Decimal::from(whole))
        .unwrap_or_default()
}

/// Closed fills, as given.
fn closed(fills: &[Fill]) -> Vec<&Fill> {
    fills.iter().filter(|f| f.closed_pnl().is_some()).collect()
}

/// Closed fills that may score: restored fills left out.
fn scored(fills: &[Fill]) -> Vec<&Fill> {
    fills
        .iter()
        .filter(|f| f.closed_pnl().is_some() && !f.restored())
        .collect()
}

/// In time order; fills whose time does not read go first, in the order
/// given (the sort is stable).
fn chronological(mut fills: Vec<&Fill>) -> Vec<&Fill> {
    fills.sort_by_key(|f| f.at);
    fills
}

fn pnl(fill: &Fill) -> Decimal {
    fill.closed_pnl().unwrap_or_default()
}

/// A profit factor: gross wins over gross losses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ratio {
    /// A number.
    Finite(Decimal),
    /// Wins and no losses.
    Infinite,
}

/// A run of wins or losses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Streak {
    /// Wins (`true`) or losses.
    pub wins: bool,
    /// How many in a row.
    pub length: usize,
}

/// One weekday's P&L.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeekdayPnl {
    /// Monday to Friday.
    pub day: Weekday,
    /// The P&L of closed fills that day of the week.
    pub pnl: Decimal,
    /// How many.
    pub count: usize,
}

/// One symbol's, strategy's or other group's P&L.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupPnl {
    /// The symbol or strategy.
    pub name: String,
    /// Its P&L.
    pub pnl: Decimal,
    /// Closed fills in it.
    pub trades: usize,
}

/// The headline figures over a set of fills.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    /// Closed fills that score (restored fills left out).
    pub trades: usize,
    /// Of those, in profit.
    pub wins: usize,
    /// Of those, at a loss.
    pub losses: usize,
    /// Wins as a percentage of [`Self::trades`].
    pub win_rate: Decimal,
    /// The P&L of every closed fill, restored ones included.
    pub gross: Decimal,
    /// Charges on the closed fills.
    pub charges: Decimal,
    /// [`Self::gross`] less [`Self::charges`].
    pub net: Decimal,
    /// The mean winning P&L.
    pub average_win: Decimal,
    /// The mean losing P&L, below zero.
    pub average_loss: Decimal,
    /// Gross wins over gross losses.
    pub profit_factor: Ratio,
    /// What a trade is worth on average: win rate times average win, less
    /// loss rate times the average loss's size.
    pub expectancy: Decimal,
    /// The average win over the average loss's size; zero with no losses.
    pub reward_to_risk: Decimal,
    /// The best closed fill's P&L; zero with none.
    pub best: Decimal,
    /// The worst closed fill's P&L; zero with none.
    pub worst: Decimal,
    /// The run the latest scored fills are on.
    pub streak: Option<Streak>,
    /// The longest run of wins.
    pub longest_wins: usize,
    /// The longest run of losses.
    pub longest_losses: usize,
    /// The deepest fall of the running P&L from its high, as a positive
    /// amount.
    pub max_drawdown: Decimal,
    /// P&L by weekday, Monday to Friday.
    pub by_weekday: [WeekdayPnl; 5],
    /// P&L by symbol, largest move first, at most [`TOP_SYMBOLS`].
    pub by_symbol: Vec<GroupPnl>,
    /// Each strategy's track record, largest move first; restored fills
    /// left out.
    pub by_strategy: Vec<GroupPnl>,
    /// Fills restored from a backup among all the fills given.
    pub restored: usize,
}

/// The headline figures over `fills`.
#[must_use]
pub fn summary(fills: &[Fill]) -> Summary {
    let all_closed = closed(fills);
    let scored = scored(fills);
    let wins: Vec<Decimal> = scored
        .iter()
        .map(|f| pnl(f))
        .filter(|p| *p > Decimal::ZERO)
        .collect();
    let losses: Vec<Decimal> = scored
        .iter()
        .map(|f| pnl(f))
        .filter(|p| *p <= Decimal::ZERO)
        .collect();
    let gross = sum(all_closed.iter().map(|f| pnl(f)));
    // An opening leg costs money too, though it has made or lost none yet.
    let charges = sum(fills.iter().filter_map(|f| f.fees));
    let gross_win = sum(wins.iter().copied());
    let gross_loss = sum(losses.iter().copied()).abs();
    let profit_factor = if gross_loss > Decimal::ZERO {
        Ratio::Finite(gross_win.checked_div(gross_loss).unwrap_or_default())
    } else if gross_win > Decimal::ZERO {
        Ratio::Infinite
    } else {
        Ratio::Finite(Decimal::ZERO)
    };
    let average_win = mean(&wins);
    let average_loss = mean(&losses);
    let win_rate = percent_of(wins.len(), scored.len());
    let loss_size = average_loss.abs();
    let reward_to_risk = if loss_size > Decimal::ZERO {
        average_win.checked_div(loss_size).unwrap_or_default()
    } else {
        Decimal::ZERO
    };
    let hundred = Decimal::ONE_HUNDRED;
    let expectancy = (win_rate / hundred)
        .saturating_mul(average_win)
        .saturating_sub(((hundred - win_rate) / hundred).saturating_mul(loss_size));
    let closed_pnls: Vec<Decimal> = all_closed.iter().map(|f| pnl(f)).collect();
    let best = closed_pnls.iter().copied().max().unwrap_or_default();
    let worst = closed_pnls.iter().copied().min().unwrap_or_default();
    let runs = streaks(fills);
    let longest = |wins: bool| {
        runs.iter()
            .filter(|s| s.wins == wins)
            .map(|s| s.length)
            .max()
            .unwrap_or(0)
    };
    let equity = equity(fills);
    Summary {
        trades: scored.len(),
        wins: wins.len(),
        losses: losses.len(),
        win_rate,
        gross,
        charges,
        net: gross.saturating_sub(charges),
        average_win,
        average_loss,
        profit_factor,
        expectancy,
        reward_to_risk,
        best,
        worst,
        streak: runs.last().copied(),
        longest_wins: longest(true),
        longest_losses: longest(false),
        max_drawdown: max_drawdown(&equity),
        by_weekday: by_weekday(&all_closed),
        by_symbol: by_symbol(&all_closed),
        by_strategy: by_strategy(&scored),
        restored: fills.iter().filter(|f| f.restored()).count(),
    }
}

fn by_weekday(closed: &[&Fill]) -> [WeekdayPnl; 5] {
    let mut days = [
        Weekday::Monday,
        Weekday::Tuesday,
        Weekday::Wednesday,
        Weekday::Thursday,
        Weekday::Friday,
    ]
    .map(|day| WeekdayPnl {
        day,
        pnl: Decimal::ZERO,
        count: 0,
    });
    for fill in closed {
        let Some(day) = fill.day() else { continue };
        let index = usize::from(day.weekday().number_days_from_monday());
        if let Some(slot) = days.get_mut(index) {
            slot.pnl = slot.pnl.saturating_add(pnl(fill));
            slot.count += 1;
        }
    }
    days
}

/// Sums by `key` in first-seen order.
fn grouped<'a>(fills: &[&'a Fill], key: impl Fn(&'a Fill) -> String) -> Vec<GroupPnl> {
    let mut groups: Vec<GroupPnl> = Vec::new();
    for fill in fills {
        let name = key(fill);
        match groups.iter_mut().find(|g| g.name == name) {
            Some(group) => {
                group.pnl = group.pnl.saturating_add(pnl(fill));
                group.trades += 1;
            }
            None => groups.push(GroupPnl {
                name,
                pnl: pnl(fill),
                trades: 1,
            }),
        }
    }
    groups
}

fn by_symbol(closed: &[&Fill]) -> Vec<GroupPnl> {
    let mut groups = grouped(closed, |f| f.symbol.clone());
    groups.sort_by_key(|g| std::cmp::Reverse(g.pnl.abs()));
    groups.truncate(TOP_SYMBOLS);
    groups
}

fn by_strategy(scored: &[&Fill]) -> Vec<GroupPnl> {
    let mut groups = grouped(scored, |f| {
        if f.strategy.is_empty() {
            NO_STRATEGY.to_owned()
        } else {
            f.strategy.clone()
        }
    });
    groups.sort_by_key(|g| std::cmp::Reverse(g.pnl.abs()));
    groups
}

/// The running P&L of the closed fills in time order, from zero.
#[must_use]
pub fn equity(fills: &[Fill]) -> Vec<Decimal> {
    let mut running = Decimal::ZERO;
    let mut curve = vec![running];
    for fill in chronological(closed(fills)) {
        running = running.saturating_add(pnl(fill));
        curve.push(running);
    }
    curve
}

/// The deepest fall of `equity` from its high so far, as a positive amount.
#[must_use]
pub fn max_drawdown(equity: &[Decimal]) -> Decimal {
    let mut peak = Decimal::ZERO;
    let mut deepest = Decimal::ZERO;
    for &value in equity {
        peak = peak.max(value);
        deepest = deepest.max(peak.saturating_sub(value));
    }
    deepest
}

/// Every run of wins and losses among the scored fills, in time order.
#[must_use]
pub fn streaks(fills: &[Fill]) -> Vec<Streak> {
    let mut runs: Vec<Streak> = Vec::new();
    for fill in chronological(scored(fills)) {
        let wins = pnl(fill) > Decimal::ZERO;
        match runs.last_mut() {
            Some(run) if run.wins == wins => run.length += 1,
            _ => runs.push(Streak { wins, length: 1 }),
        }
    }
    runs
}

/// A calendar month.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct YearMonth {
    /// The year.
    pub year: i32,
    /// The month.
    pub month: Month,
}

impl YearMonth {
    /// The month `date` falls in.
    #[must_use]
    pub const fn of(date: Date) -> Self {
        Self {
            year: date.year(),
            month: date.month(),
        }
    }

    /// The month before.
    #[must_use]
    pub const fn previous(self) -> Self {
        match self.month {
            Month::January => Self {
                year: self.year - 1,
                month: Month::December,
            },
            month => Self {
                year: self.year,
                month: month.previous(),
            },
        }
    }

    /// The month after.
    #[must_use]
    pub const fn next(self) -> Self {
        match self.month {
            Month::December => Self {
                year: self.year + 1,
                month: Month::January,
            },
            month => Self {
                year: self.year,
                month: month.next(),
            },
        }
    }

    /// Its first day.
    #[must_use]
    pub fn first(self) -> Option<Date> {
        Date::from_calendar_date(self.year, self.month, 1).ok()
    }

    /// Its last day.
    #[must_use]
    pub fn last(self) -> Option<Date> {
        Date::from_calendar_date(self.year, self.month, self.month.length(self.year)).ok()
    }
}

/// The P&L of closed fills by calendar month, oldest first.
#[must_use]
pub fn monthly(fills: &[Fill]) -> Vec<(YearMonth, Decimal)> {
    let mut months: BTreeMap<YearMonth, Decimal> = BTreeMap::new();
    for fill in closed(fills) {
        let Some(day) = fill.day() else { continue };
        let slot = months.entry(YearMonth::of(day)).or_default();
        *slot = slot.saturating_add(pnl(fill));
    }
    months.into_iter().collect()
}

/// Wins and losses in one week or month.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WinRate<K> {
    /// The ISO week (year, week) or the month.
    pub period: K,
    /// Wins.
    pub wins: usize,
    /// Losses.
    pub losses: usize,
    /// Wins as a percentage.
    pub rate: Decimal,
}

fn win_rates<K: Ord + Copy>(fills: &[Fill], key: impl Fn(Date) -> K) -> Vec<WinRate<K>> {
    let mut periods: BTreeMap<K, (usize, usize)> = BTreeMap::new();
    for fill in scored(fills) {
        let Some(day) = fill.day() else { continue };
        let slot = periods.entry(key(day)).or_default();
        if pnl(fill) > Decimal::ZERO {
            slot.0 += 1;
        } else {
            slot.1 += 1;
        }
    }
    periods
        .into_iter()
        .map(|(period, (wins, losses))| WinRate {
            period,
            wins,
            losses,
            rate: percent_of(wins, wins + losses),
        })
        .collect()
}

/// The win rate by ISO week (year, week), oldest first.
#[must_use]
pub fn weekly_win_rate(fills: &[Fill]) -> Vec<WinRate<(i32, u8)>> {
    win_rates(fills, |day| {
        let (year, week, _) = day.to_iso_week_date();
        (year, week)
    })
}

/// The win rate by month, oldest first.
#[must_use]
pub fn monthly_win_rate(fills: &[Fill]) -> Vec<WinRate<YearMonth>> {
    win_rates(fills, YearMonth::of)
}

/// The mean P&L of a closed fill; zero with none.
#[must_use]
pub fn average_per_trade(fills: &[Fill]) -> Decimal {
    let pnls: Vec<Decimal> = closed(fills).into_iter().map(pnl).collect();
    mean(&pnls)
}

/// One IST day's P&L.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayPnl {
    /// The day.
    pub date: Date,
    /// Its closed fills' P&L.
    pub pnl: Decimal,
    /// How many closed fills.
    pub trades: usize,
}

/// The P&L of closed fills by IST day, oldest first.
#[must_use]
pub fn days(fills: &[Fill]) -> Vec<DayPnl> {
    let mut by_day: BTreeMap<Date, (Decimal, usize)> = BTreeMap::new();
    for fill in closed(fills) {
        let Some(day) = fill.day() else { continue };
        let slot = by_day.entry(day).or_default();
        slot.0 = slot.0.saturating_add(pnl(fill));
        slot.1 += 1;
    }
    by_day
        .into_iter()
        .map(|(date, (pnl, trades))| DayPnl { date, pnl, trades })
        .collect()
}

/// The `count` best days, best first.
#[must_use]
pub fn best_days(days: &[DayPnl], count: usize) -> Vec<DayPnl> {
    let mut sorted = days.to_vec();
    sorted.sort_by_key(|d| std::cmp::Reverse(d.pnl));
    sorted.truncate(count);
    sorted
}

/// The `count` worst days, worst first.
#[must_use]
pub fn worst_days(days: &[DayPnl], count: usize) -> Vec<DayPnl> {
    let mut sorted = days.to_vec();
    sorted.sort_by_key(|d| d.pnl);
    sorted.truncate(count);
    sorted
}

/// Every symbol's P&L over closed fills, most profitable first.
#[must_use]
pub fn instruments(fills: &[Fill]) -> Vec<GroupPnl> {
    let mut groups = grouped(&closed(fills), |f| f.symbol.clone());
    groups.sort_by_key(|g| std::cmp::Reverse(g.pnl));
    groups
}

/// How long positions were held, in minutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Holding {
    /// Positions measured.
    pub measured: usize,
    /// The mean.
    pub average: Decimal,
    /// The median.
    pub median: Decimal,
    /// The shortest.
    pub shortest: Decimal,
    /// The longest.
    pub longest: Decimal,
}

/// Holding time, estimated as the terminal did: the closed fills of one
/// symbol on one IST day are one position, held from the first to the last.
/// A group of one fill, or with no time between, is not measured.
#[must_use]
pub fn holding(fills: &[Fill]) -> Holding {
    let mut groups: BTreeMap<(String, Date), Vec<i64>> = BTreeMap::new();
    for fill in closed(fills) {
        let Some(at) = fill.at else { continue };
        groups
            .entry((fill.symbol.clone(), at.date()))
            .or_default()
            .push(at.unix_millis());
    }
    let mut minutes: Vec<Decimal> = groups
        .into_values()
        .filter_map(|times| {
            let first = times.iter().min()?;
            let last = times.iter().max()?;
            let held = Decimal::from(last - first) / Decimal::from(60_000);
            (held > Decimal::ZERO).then_some(held)
        })
        .collect();
    if minutes.is_empty() {
        return Holding::default();
    }
    minutes.sort();
    let middle = minutes.len() / 2;
    let median = if minutes.len().is_multiple_of(2) {
        (minutes[middle - 1] + minutes[middle]) / Decimal::TWO
    } else {
        minutes[middle]
    };
    Holding {
        measured: minutes.len(),
        average: mean(&minutes),
        median,
        shortest: minutes[0],
        longest: minutes[minutes.len() - 1],
    }
}

/// The edges of the reward-to-risk buckets, in multiples of the average
/// loss: 0 to 0.5, 0.5 to 1, and so on, then 3 and over.
pub const REWARD_EDGES: [(u32, Option<u32>); 7] = [
    (0, Some(5)),
    (5, Some(10)),
    (10, Some(15)),
    (15, Some(20)),
    (20, Some(25)),
    (25, Some(30)),
    (30, None),
];

/// How many winning fills made each multiple of the average loss, one count
/// per [`REWARD_EDGES`] bucket (edges in tenths). Empty when there is no
/// loss to measure by.
#[must_use]
pub fn reward_spread(fills: &[Fill]) -> Vec<usize> {
    let all = closed(fills);
    let losses: Vec<Decimal> = all
        .iter()
        .map(|f| pnl(f))
        .filter(|p| *p < Decimal::ZERO)
        .collect();
    let unit = mean(&losses).abs();
    if unit.is_zero() {
        return Vec::new();
    }
    let ratios: Vec<Decimal> = all
        .iter()
        .map(|f| pnl(f))
        .filter(|p| *p > Decimal::ZERO)
        .filter_map(|p| p.checked_div(unit))
        .collect();
    let tenth = Decimal::new(1, 1);
    REWARD_EDGES
        .iter()
        .map(|&(low, high)| {
            let low = Decimal::from(low) * tenth;
            let high = high.map(|h| Decimal::from(h) * tenth);
            ratios
                .iter()
                .filter(|r| **r >= low && high.is_none_or(|h| **r < h))
                .count()
        })
        .collect()
}

/// The fill list's footer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FillTotals {
    /// Fills listed.
    pub fills: usize,
    /// Buys among them.
    pub buys: usize,
    /// Sells among them.
    pub sells: usize,
    /// The sum of their realised P&L (only closing legs carry one).
    pub realised: Decimal,
    /// The sum of their charges; `None` when none carries any.
    pub charges: Option<Decimal>,
}

/// The footer over the fills listed.
#[must_use]
pub fn fill_totals<'a>(fills: impl IntoIterator<Item = &'a Fill>) -> FillTotals {
    let mut totals = FillTotals {
        fills: 0,
        buys: 0,
        sells: 0,
        realised: Decimal::ZERO,
        charges: None,
    };
    for fill in fills {
        totals.fills += 1;
        match fill.side {
            Side::Buy => totals.buys += 1,
            Side::Sell => totals.sells += 1,
        }
        if let Some(p) = fill.pnl {
            totals.realised = totals.realised.saturating_add(p);
        }
        if let Some(fees) = fill.fees {
            totals.charges = Some(totals.charges.unwrap_or_default().saturating_add(fees));
        }
    }
    totals
}

/// Fills newest first, as the fill list shows them.
#[must_use]
pub fn newest_first(fills: &[Fill]) -> Vec<&Fill> {
    let mut sorted: Vec<&Fill> = fills.iter().collect();
    sorted.sort_by_key(|f| std::cmp::Reverse(f.at));
    sorted
}

/// The three months ending at `anchor`, oldest first, as the calendar
/// shows them.
#[must_use]
pub fn quarter_ending(anchor: YearMonth) -> [YearMonth; 3] {
    let middle = anchor.previous();
    [middle.previous(), middle, anchor]
}

/// One CSV field: quoted when it holds a comma, a quote or a line break.
#[must_use]
pub fn csv_field(text: &str) -> String {
    if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::{date, time};

    fn at(day: Date, clock: Time) -> Option<IstDateTime> {
        Some(IstDateTime::new(day, clock))
    }

    fn fill(when: Option<IstDateTime>, symbol: &str, pnl: Option<&str>) -> Fill {
        Fill {
            at: when,
            order_id: None,
            symbol: symbol.to_owned(),
            exchange: "NFO".to_owned(),
            side: Side::Sell,
            quantity: 75,
            price: Decimal::new(11235, 2),
            entry: None,
            exit: None,
            pnl: pnl.map(|p| p.parse().expect("decimal")),
            fees: None,
            strategy: String::new(),
        }
    }

    fn d(text: &str) -> Decimal {
        text.parse().expect("decimal")
    }

    #[test]
    fn times_without_an_offset_are_utc_as_the_store_keeps_them() {
        let naive = fill_time("2026-12-14T04:35:12").expect("time");
        assert_eq!(
            (naive.date(), naive.time()),
            (date!(2026 - 12 - 14), time!(10:05:12))
        );
        let ist = fill_time("2026-12-14T10:05:12+05:30").expect("time");
        assert_eq!(ist, naive);
        let utc = fill_time("2026-12-14T23:00:00+00:00").expect("time");
        // Half past four in the morning of the 15th in India.
        assert_eq!(
            (utc.date(), utc.time()),
            (date!(2026 - 12 - 15), time!(04:30))
        );
        let fractional = fill_time("2026-12-14 04:35:00.250000").expect("time");
        assert_eq!(fractional.time(), time!(10:05:00.25));
        assert_eq!(fill_time("yesterday"), None);
        assert_eq!(fill_time(""), None);
    }

    #[test]
    fn odd_amounts_are_left_out() {
        let read = Fill::read(
            "2026-12-14T04:35:00",
            Some(""),
            " nifty26dec24000ce ",
            "NFO",
            "sell",
            75,
            d("0.1"),
            Some(Decimal::ZERO),
            Some(d("112.35")),
            Some(d("0.30000000000000004")),
            Some(d("-2")),
            None,
        );
        assert_eq!(read.symbol, "NIFTY26DEC24000CE");
        assert_eq!(read.side, Side::Sell);
        assert_eq!(read.order_id, None);
        assert_eq!(read.price, d("0.1"));
        assert_eq!(read.entry, None);
        assert_eq!(read.exit, Some(d("112.35")));
        assert_eq!(read.pnl, Some(d("0.30000000000000004")));
        assert_eq!(read.fees, None);
        assert_eq!(Side::of("BUY"), Side::Buy);
        assert_eq!(Side::of("anything"), Side::Buy);
    }

    #[test]
    fn the_summary_follows_the_terminal() {
        let monday = date!(2026 - 12 - 14);
        let tuesday = date!(2026 - 12 - 15);
        let mut restored = fill(at(tuesday, time!(11:00)), "BANKNIFTY", Some("500"));
        restored.strategy = RESTORED_FROM_BACKUP.to_owned();
        let mut charged = fill(at(monday, time!(10:40)), "NIFTY", Some("-400"));
        charged.fees = Some(d("40"));
        charged.strategy = "Breakout".to_owned();
        let mut opening = fill(at(monday, time!(11:10)), "NIFTY", None);
        opening.fees = Some(d("10"));
        let fills = vec![
            fill(at(monday, time!(10:05)), "NIFTY", Some("1000")),
            charged,
            opening,
            fill(at(tuesday, time!(10:20)), "SENSEX", Some("-200")),
            restored,
            fill(at(tuesday, time!(12:00)), "SENSEX", Some("300")),
        ];
        let s = summary(&fills);
        assert_eq!((s.trades, s.wins, s.losses), (4, 2, 2));
        assert_eq!(s.win_rate, d("50"));
        // Restored P&L counts in the totals, not in the scores.
        assert_eq!(s.gross, d("1200"));
        // Every fill's charges count, an opening leg's too.
        assert_eq!(s.charges, d("50"));
        assert_eq!(s.net, d("1150"));
        assert_eq!(s.average_win, d("650"));
        assert_eq!(s.average_loss, d("-300"));
        assert_eq!(s.profit_factor, Ratio::Finite(d("1300") / d("600")));
        assert_eq!(s.expectancy, d("175"));
        assert_eq!(s.best, d("1000"));
        assert_eq!(s.worst, d("-400"));
        // Win, loss, loss, win: the latest run is one win.
        assert_eq!(
            s.streak,
            Some(Streak {
                wins: true,
                length: 1
            })
        );
        assert_eq!((s.longest_wins, s.longest_losses), (1, 2));
        // 0, 1000, 600, 400, 900, 1200: the deepest fall is 600.
        assert_eq!(s.max_drawdown, d("600"));
        assert_eq!(s.by_weekday[0].pnl, d("600"));
        assert_eq!(s.by_weekday[1].count, 3);
        assert_eq!(s.by_symbol[0].name, "NIFTY");
        assert_eq!(s.by_strategy.len(), 2);
        assert!(s.by_strategy.iter().all(|g| g.name != RESTORED_FROM_BACKUP));
        assert!(s.by_strategy.iter().any(|g| g.name == NO_STRATEGY));
        assert_eq!(s.restored, 1);
    }

    #[test]
    fn wins_with_no_loss_have_no_finite_profit_factor() {
        let one = vec![fill(
            at(date!(2026 - 12 - 14), time!(10:05)),
            "NIFTY",
            Some("10"),
        )];
        assert_eq!(summary(&one).profit_factor, Ratio::Infinite);
        assert_eq!(summary(&one).reward_to_risk, Decimal::ZERO);
        let none: Vec<Fill> = Vec::new();
        let empty = summary(&none);
        assert_eq!(empty.profit_factor, Ratio::Finite(Decimal::ZERO));
        assert_eq!(
            (empty.best, empty.worst, empty.win_rate),
            (Decimal::ZERO, Decimal::ZERO, Decimal::ZERO)
        );
        assert_eq!(empty.streak, None);
        assert_eq!(equity(&none), vec![Decimal::ZERO]);
    }

    #[test]
    fn days_weeks_and_months_are_the_ist_calendars() {
        let fills = vec![
            fill(fill_time("2026-12-31T19:00:00+00:00"), "NIFTY", Some("100")),
            fill(
                at(date!(2026 - 12 - 31), time!(14:00)),
                "NIFTY",
                Some("-50"),
            ),
            fill(at(date!(2026 - 12 - 31), time!(10:00)), "NIFTY", Some("20")),
        ];
        let by_day = days(&fills);
        assert_eq!(by_day.len(), 2);
        assert_eq!(by_day[0].date, date!(2026 - 12 - 31));
        assert_eq!(by_day[0].pnl, d("-30"));
        assert_eq!(by_day[1].date, date!(2027 - 01 - 01));
        let months = monthly(&fills);
        assert_eq!(months.len(), 2);
        let weeks = weekly_win_rate(&fills);
        // 31 Dec 2026 is a Thursday in ISO week 53 of 2026; 1 Jan 2027 too.
        assert_eq!(weeks.len(), 1);
        assert_eq!(weeks[0].period, (2026, 53));
        assert_eq!((weeks[0].wins, weeks[0].losses), (2, 1));
        assert_eq!(monthly_win_rate(&fills).len(), 2);
        assert_eq!(best_days(&by_day, 1)[0].pnl, d("100"));
        assert_eq!(worst_days(&by_day, 1)[0].pnl, d("-30"));
    }

    #[test]
    fn holding_time_spans_a_symbols_closed_fills_in_a_day() {
        let day = date!(2026 - 12 - 14);
        let fills = vec![
            fill(at(day, time!(10:00)), "NIFTY", Some("10")),
            fill(at(day, time!(10:30)), "NIFTY", Some("-5")),
            fill(at(day, time!(11:00)), "SENSEX", Some("7")),
            fill(at(day, time!(11:10)), "SENSEX", Some("8")),
            fill(at(day, time!(12:00)), "BANKNIFTY", Some("8")),
        ];
        let held = holding(&fills);
        assert_eq!(held.measured, 2);
        assert_eq!((held.shortest, held.longest), (d("10"), d("30")));
        assert_eq!((held.average, held.median), (d("20"), d("20")));
        assert_eq!(holding(&[]), Holding::default());
    }

    #[test]
    fn reward_spread_buckets_wins_by_the_average_loss() {
        let day = date!(2026 - 12 - 14);
        let fills = vec![
            fill(at(day, time!(10:00)), "A", Some("-100")),
            fill(at(day, time!(10:01)), "A", Some("40")),
            fill(at(day, time!(10:02)), "A", Some("50")),
            fill(at(day, time!(10:03)), "A", Some("100")),
            fill(at(day, time!(10:04)), "A", Some("350")),
        ];
        assert_eq!(reward_spread(&fills), vec![1, 1, 1, 0, 0, 0, 1]);
        assert!(reward_spread(&fills[1..]).is_empty());
    }

    #[test]
    fn the_footer_sums_what_is_listed() {
        let day = date!(2026 - 12 - 14);
        let mut buy = fill(at(day, time!(10:00)), "A", None);
        buy.side = Side::Buy;
        let mut sell = fill(at(day, time!(10:30)), "A", Some("120.5"));
        sell.fees = Some(d("20.25"));
        let totals = fill_totals([&buy, &sell]);
        assert_eq!((totals.fills, totals.buys, totals.sells), (2, 1, 1));
        assert_eq!(totals.realised, d("120.5"));
        assert_eq!(totals.charges, Some(d("20.25")));
        assert_eq!(fill_totals([&buy]).charges, None);
        assert_eq!(newest_first(&[buy.clone(), sell.clone()])[0], &sell);
    }

    #[test]
    fn months_step_across_years() {
        let january = YearMonth::of(date!(2027 - 01 - 20));
        assert_eq!(
            quarter_ending(january),
            [
                YearMonth {
                    year: 2026,
                    month: Month::November
                },
                YearMonth {
                    year: 2026,
                    month: Month::December
                },
                january,
            ]
        );
        assert_eq!(january.previous().next(), january);
        assert_eq!(january.last(), Some(date!(2027 - 01 - 31)));
        let leap = YearMonth {
            year: 2028,
            month: Month::February,
        };
        assert_eq!(leap.last(), Some(date!(2028 - 02 - 29)));
    }

    #[test]
    fn csv_fields_are_quoted_when_they_must_be() {
        assert_eq!(csv_field("plain"), "plain");
        assert_eq!(csv_field("a,b"), "\"a,b\"");
        assert_eq!(csv_field("say \"hi\""), "\"say \"\"hi\"\"\"");
    }
}
