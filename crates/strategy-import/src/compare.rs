//! Compares an import's trades with the trade list of the platform it came
//! from, trade by trade. Total profit is never used: different trades can add
//! up to the same profit.

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_strategy::file::{FillTime, Side};
use flinttrade_strategy::orders::{Candle, OrderUpdate};
use flinttrade_strategy::plain::trades;
use serde::Serialize;
use time::{Date, Month, Time};

/// India's distance from UTC, for a chart set to Indian time.
pub const IST_MINUTES: i32 = 330;
/// The largest trade list read, in bytes.
pub const MAX_LIST_BYTES: usize = 32 * 1024 * 1024;

/// A closed trade, or a part of one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedTrade {
    /// Buy for long, sell for short.
    pub side: Side,
    /// Units.
    pub units: Decimal,
    /// When its entry's candle opened.
    pub entry_time: IstDateTime,
    /// The entry's price.
    pub entry_price: Decimal,
    /// When its exit's candle opened.
    pub exit_time: IstDateTime,
    /// The exit's price.
    pub exit_price: Decimal,
}

/// A trade list from another platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TradeList {
    /// The closed trades, by their number.
    pub trades: Vec<ListedTrade>,
    /// Trades still open when the list was made, which are left out.
    pub still_open: usize,
}

/// Why a file could not be read as a trade list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListError {
    /// The line, counted from 1, when one is to blame.
    pub line: Option<usize>,
    /// What is wrong, in plain words.
    pub message: String,
}

impl fmt::Display for ListError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(line) = self.line {
            write!(f, "line {line}: ")?;
        }
        f.write_str(&self.message)
    }
}

impl std::error::Error for ListError {}

fn problem(line: Option<usize>, message: impl Into<String>) -> ListError {
    ListError {
        line,
        message: message.into(),
    }
}

/// One side of a trade as the file has it.
struct Leg {
    side: Side,
    time: IstDateTime,
    price: Decimal,
    units: Decimal,
}

/// Reads the list of trades TradingView's strategy tester exports as CSV: a
/// row for each entry and each exit, joined by the trade's number.
///
/// Columns are found by their names, whatever their order and currency.
/// `zone_minutes` is how far the chart's time zone is ahead of UTC, as the
/// file does not say: [`IST_MINUTES`] for India.
///
/// # Errors
///
/// [`ListError`] naming the line and what is wrong with it.
pub fn read_trade_list(text: &str, zone_minutes: i32) -> Result<TradeList, ListError> {
    if text.len() > MAX_LIST_BYTES {
        return Err(problem(None, "the file is too large for a trade list"));
    }
    let rows = rows(text.trim_start_matches('\u{feff}'));
    let mut rows = rows.into_iter();
    let Some((_, header)) = rows.next() else {
        return Err(problem(None, "the file is empty"));
    };
    let columns = Columns::find(&header)?;
    let mut legs: BTreeMap<u64, [Option<Leg>; 2]> = BTreeMap::new();
    let mut open = Vec::new();
    for (line, row) in rows {
        let cell = |column: usize| row.get(column).map_or("", |cell| cell.trim());
        let wrong = |cell: &str, what: &str| problem(Some(line), format!("{cell:?} is not {what}"));
        let number = cell(columns.number);
        let number: u64 = number
            .parse()
            .map_err(|_| wrong(number, "a trade's number"))?;
        let kind = cell(columns.kind).to_lowercase();
        let is_exit = match (kind.contains("entry"), kind.contains("exit")) {
            (true, false) => false,
            (false, true) => true,
            _ => return Err(wrong(cell(columns.kind), "an entry or an exit")),
        };
        let side = match (kind.contains("long"), kind.contains("short")) {
            (true, false) => Side::Buy,
            (false, true) => Side::Sell,
            _ => return Err(wrong(cell(columns.kind), "long or short")),
        };
        let signal = columns.signal.map_or("", cell);
        let date = cell(columns.date);
        if is_exit && (date.is_empty() || signal.eq_ignore_ascii_case("open")) {
            open.push(number);
            continue;
        }
        let units = cell(columns.units);
        let units = match read_number(units) {
            Some(units) => units.abs(),
            // An older list gives no size for a trade that is still open.
            None if units.is_empty() && !is_exit => Decimal::ZERO,
            None => return Err(wrong(units, "a number")),
        };
        let leg = Leg {
            side,
            time: read_time(date, zone_minutes)
                .ok_or_else(|| wrong(date, "a date such as 2026-01-31 09:15"))?,
            price: read_number(cell(columns.price))
                .ok_or_else(|| wrong(cell(columns.price), "a number"))?,
            units,
        };
        let place = &mut legs.entry(number).or_default()[usize::from(is_exit)];
        if place.replace(leg).is_some() {
            return Err(problem(
                Some(line),
                format!("trade {number} is listed twice"),
            ));
        }
    }
    let mut list = TradeList {
        trades: Vec::new(),
        still_open: 0,
    };
    for (number, [entry, exit]) in legs {
        let Some(entry) = entry else {
            return Err(problem(None, format!("trade {number} has no entry")));
        };
        match exit {
            Some(exit) if !open.contains(&number) => list.trades.push(ListedTrade {
                side: entry.side,
                units: exit.units,
                entry_time: entry.time,
                entry_price: entry.price,
                exit_time: exit.time,
                exit_price: exit.price,
            }),
            _ => list.still_open += 1,
        }
    }
    Ok(list)
}

/// Where each column is.
struct Columns {
    number: usize,
    kind: usize,
    signal: Option<usize>,
    date: usize,
    price: usize,
    units: usize,
}

impl Columns {
    fn find(header: &[String]) -> Result<Self, ListError> {
        let names: Vec<String> = header.iter().map(|n| n.trim().to_lowercase()).collect();
        // The first name that fits wins, so "position size (qty)" goes
        // before "position size (value)".
        let find = |starts: &[&str]| {
            starts
                .iter()
                .find_map(|start| names.iter().position(|name| name.starts_with(start)))
        };
        let need = |what: &str, starts: &[&str]| {
            let message = format!("there is no column for {what}; is this a list of trades?");
            find(starts).ok_or_else(|| problem(Some(1), message))
        };
        Ok(Self {
            number: need("the trade's number", &["trade #", "trade number", "trade"])?,
            kind: need("the type", &["type"])?,
            signal: find(&["signal"]),
            date: need("the date", &["date"])?,
            price: need("the price", &["price"])?,
            units: need(
                "the quantity",
                &[
                    "position size (qty)",
                    "size (qty)",
                    "quantity",
                    "qty",
                    "contracts",
                ],
            )?,
        })
    }
}

/// The filled rows of a CSV file, each with its line number.
fn rows(text: &str) -> Vec<(usize, Vec<String>)> {
    let first = text.lines().next().unwrap_or_default();
    let separator = [',', ';', '\t']
        .into_iter()
        .max_by_key(|mark| (first.matches(*mark).count(), *mark == ','))
        .unwrap_or(',');
    let mut rows = Vec::new();
    let mut row = vec![String::new()];
    let (mut line, mut started, mut quoted) = (1, 1, false);
    let mut chars = text.chars().chain(['\n']).peekable();
    while let Some(c) = chars.next() {
        let cell = row.len() - 1;
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                row[cell].push('"');
            }
            '"' => quoted = !quoted,
            '\n' if !quoted => {
                line += 1;
                let done = std::mem::replace(&mut row, vec![String::new()]);
                if done.iter().any(|cell| !cell.trim().is_empty()) {
                    rows.push((started, done));
                }
                started = line;
            }
            c if c == separator && !quoted => row.push(String::new()),
            c => {
                line += usize::from(c == '\n');
                row[cell].push(c);
            }
        }
    }
    rows
}

fn read_number(text: &str) -> Option<Decimal> {
    // A comma groups digits only when three follow it.
    let mut groups = text.split(',');
    let first = groups.next()?;
    let mut plain = first.replace('\u{2212}', "-");
    let mut groups = groups.peekable();
    while let Some(group) = groups.next() {
        let digits = if groups.peek().is_none() {
            group.split('.').next()?
        } else {
            group
        };
        // Indian grouping has two digits before the last three.
        let length = digits.len() == 3 || (digits.len() == 2 && groups.peek().is_some());
        if !length || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        plain.push_str(group);
    }
    Decimal::from_str_exact(&plain).ok()
}

/// Reads `2026-01-31`, `2026-01-31 09:15` or `2026-01-31T09:15:00` on a clock
/// `zone_minutes` ahead of UTC, or on the one it names, as `+05:30` or `-0500`
/// at its end.
fn read_time(text: &str, zone_minutes: i32) -> Option<IstDateTime> {
    let (date, clock) = text
        .split_once([' ', 'T'])
        .map_or((text, None), |(date, clock)| (date, Some(clock)));
    let mut parts = date.split('-');
    let year: i32 = parts.next().filter(|y| y.len() == 4)?.parse().ok()?;
    let month: u8 = parts.next()?.parse().ok()?;
    let day: u8 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let date = Date::from_calendar_date(year, Month::try_from(month).ok()?, day).ok()?;
    let Some(clock) = clock else {
        // A day has no time zone to change.
        return Some(IstDateTime::new(date, Time::MIDNIGHT));
    };
    let clock = clock.trim();
    let (clock, zone_minutes) = match clock.find(['+', '-', 'Z']) {
        Some(end) => (&clock[..end], read_zone(&clock[end..])?),
        None => (clock, zone_minutes),
    };
    let mut parts = clock.split(':');
    let hour: u8 = parts.next()?.parse().ok()?;
    let minute: u8 = parts.next()?.parse().ok()?;
    let second: u8 = parts.next().map_or(Some(0), |s| s.parse().ok())?;
    if parts.next().is_some() {
        return None;
    }
    let clock = Time::from_hms(hour, minute, second).ok()?;
    let shift = i64::from(IST_MINUTES - zone_minutes) * 60_000;
    IstDateTime::from_unix_millis(IstDateTime::new(date, clock).unix_millis() + shift)
}

/// The minutes ahead of UTC that `+05:30`, `-0500` or `Z` stands for.
fn read_zone(text: &str) -> Option<i32> {
    if text == "Z" {
        return Some(0);
    }
    let digits: String = text.get(1..)?.replace(':', "");
    if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (hours, minutes) = digits.split_at(2);
    let (hours, minutes): (i32, i32) = (hours.parse().ok()?, minutes.parse().ok()?);
    let ahead = hours * 60 + minutes;
    (hours <= 14 && minutes < 60).then_some(if text.starts_with('-') { -ahead } else { ahead })
}

/// The trades of a run, each side at the opening time of its candle, as trade
/// lists show them.
#[must_use]
pub fn our_trades(updates: &[OrderUpdate], candles: &[Candle], fill: FillTime) -> Vec<ListedTrade> {
    let at = |time: IstDateTime| {
        let after = candles.partition_point(|candle| candle.open_time <= time);
        let mut index = after.saturating_sub(1);
        // A fill at a close belongs to the candle that closed.
        if fill == FillTime::SameClose
            && index > 0
            && candles[index].open_time == time
            && candles[index - 1].close_time == time
        {
            index -= 1;
        }
        candles.get(index).map_or(time, |candle| candle.open_time)
    };
    trades(updates)
        .into_iter()
        .map(|trade| ListedTrade {
            side: trade.entry.side,
            units: trade.entry.units,
            entry_time: at(trade.entry.time),
            entry_price: trade.entry.price,
            exit_time: at(trade.exit.time),
            exit_price: trade.exit.price,
        })
        .collect()
}

/// What a comparison says about an import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Label {
    /// Every trade is the same.
    Matches,
    /// At least nine in ten are; the others are listed.
    MatchesExcept,
    /// Fewer are.
    DoesNotMatch,
    /// There was nothing to compare.
    NotCompared,
}

/// What differs about a trade: the first of these that does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DifferenceKind {
    /// Only the other platform made it.
    OnlyTheirs,
    /// Only FlintTrade made it.
    OnlyOurs,
    /// Its entry is one candle apart.
    EntryTime,
    /// Its entry's price.
    EntryPrice,
    /// Its exit is on another candle.
    ExitTime,
    /// Its exit's price.
    ExitPrice,
    /// Its size.
    Units,
}

/// A trade that differs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Difference {
    /// What differs.
    pub kind: DifferenceKind,
    /// The other platform's trade.
    pub theirs: Option<ListedTrade>,
    /// FlintTrade's.
    pub ours: Option<ListedTrade>,
}

impl Difference {
    fn time(&self) -> Option<IstDateTime> {
        self.theirs
            .as_ref()
            .or(self.ours.as_ref())
            .map(|t| t.entry_time)
    }
}

/// The likely reason trades differ. It is a guess for the user to check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// The list's times are in another time zone.
    TimeZone {
        /// How many minutes later FlintTrade's times are.
        minutes: i32,
    },
    /// Orders fill at the next candle's open on one and at the same candle's
    /// close on the other.
    OneCandleApart,
    /// Only trades before the first equal one differ, so averages started
    /// from different candles or in a different way.
    Start,
    /// The trades are the same but their prices are not, so the two used
    /// prices from different sources.
    Prices,
    /// Sizes differ: they come from the account's money, its charges or its
    /// lots.
    Size,
    /// Exits differ: the two assume another path inside a candle, or their
    /// highs and lows differ.
    InsideCandle,
}

impl Reason {
    /// The reason in a sentence.
    #[must_use]
    pub fn sentence(self) -> String {
        match self {
            Self::TimeZone { minutes } => format!(
                "The times are {minutes} minutes apart, so the chart was probably set to another time zone."
            ),
            Self::OneCandleApart => "Nearly every trade is one candle apart: one fills orders at the next candle's open and the other at the same candle's close.".to_owned(),
            Self::Start => "Only the first trades differ: averages probably started from different candles.".to_owned(),
            Self::Prices => "The trades are the same but the prices are not: the two used prices from different sources.".to_owned(),
            Self::Size => "The sizes differ: check the starting money, charges and lot size.".to_owned(),
            Self::InsideCandle => "The exits differ: the two may assume a different path inside a candle, or have different highs and lows.".to_owned(),
        }
    }
}

/// What a comparison found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comparison {
    /// The verdict.
    pub label: Label,
    /// Trades that are the same.
    pub same: usize,
    /// The other platform's trades that were compared.
    pub theirs: usize,
    /// FlintTrade's.
    pub ours: usize,
    /// The other platform's trades before the first candle or after the
    /// last, which were not compared.
    pub outside: usize,
    /// Every trade that differs, the first first.
    pub differences: Vec<Difference>,
    /// The likely reason.
    pub reason: Option<Reason>,
}

/// A trade and the candles it is on.
type Placed<'a> = (&'a ListedTrade, Option<usize>, Option<usize>);

/// Compares two lists of trades made on the same candles. Prices up to one
/// `price_step` apart are the same.
#[must_use]
pub fn compare(
    theirs: &[ListedTrade],
    ours: &[ListedTrade],
    candles: &[Candle],
    price_step: Decimal,
) -> Comparison {
    let inside = |trade: &&ListedTrade| {
        let (Some(first), Some(last)) = (candles.first(), candles.last()) else {
            return false;
        };
        // A date without a time is its day's midnight.
        let entry = if trade.entry_time.time() == Time::MIDNIGHT {
            trade.entry_time.date() >= first.open_time.date()
        } else {
            trade.entry_time >= first.open_time
        };
        entry && trade.exit_time < last.close_time
    };
    let their_rows: Vec<_> = theirs
        .iter()
        .filter(inside)
        .map(|trade| place(trade, candles))
        .collect();
    let our_rows: Vec<_> = ours.iter().map(|trade| place(trade, candles)).collect();
    let compared = (their_rows.len(), our_rows.len());
    let (same, differences) = pair(their_rows, our_rows, price_step);

    let most = compared.0.max(compared.1);
    let label = if compared.0 == 0 {
        Label::NotCompared
    } else if differences.is_empty() {
        Label::Matches
    } else if same.len() * 10 >= most * 9 {
        Label::MatchesExcept
    } else {
        Label::DoesNotMatch
    };
    let reason = if label == Label::Matches {
        None
    } else {
        reason(theirs, ours, &same, &differences, most)
    };
    Comparison {
        label,
        same: same.len(),
        theirs: compared.0,
        ours: compared.1,
        outside: theirs.len() - compared.0,
        differences,
        reason,
    }
}

fn place<'a>(trade: &'a ListedTrade, candles: &[Candle]) -> Placed<'a> {
    let entry = candle_at(candles, trade.entry_time);
    (trade, entry, candle_at(candles, trade.exit_time))
}

/// The candle a moment is in; the day's first for a date without a time.
fn candle_at(candles: &[Candle], time: IstDateTime) -> Option<usize> {
    let after = candles.partition_point(|candle| candle.open_time <= time);
    let known = after
        .checked_sub(1)
        .filter(|&index| time < candles[index].close_time);
    known.or_else(|| {
        let next = candles.get(after)?;
        (time.time() == Time::MIDNIGHT && next.open_time.date() == time.date()).then_some(after)
    })
}

/// The entry times of the trades that are the same, and the others.
fn pair(
    theirs: Vec<Placed<'_>>,
    ours: Vec<Placed<'_>>,
    price_step: Decimal,
) -> (Vec<IstDateTime>, Vec<Difference>) {
    let near = |a: Decimal, b: Decimal| (a - b).abs() <= price_step;
    let differs = |a: &Placed<'_>, b: &Placed<'_>| {
        if a.1 != b.1 {
            Some(DifferenceKind::EntryTime)
        } else if !near(a.0.entry_price, b.0.entry_price) {
            Some(DifferenceKind::EntryPrice)
        } else if a.2 != b.2 {
            Some(DifferenceKind::ExitTime)
        } else if !near(a.0.exit_price, b.0.exit_price) {
            Some(DifferenceKind::ExitPrice)
        } else if a.0.units != b.0.units {
            Some(DifferenceKind::Units)
        } else {
            None
        }
    };
    // Ours by their entry's candle and side, in the order they were made.
    let mut left: BTreeMap<(Option<usize>, bool), Vec<Placed<'_>>> = BTreeMap::new();
    let key = |entry, trade: &ListedTrade| (entry, trade.side == Side::Buy);
    for placed in ours {
        left.entry(key(placed.1, placed.0))
            .or_default()
            .push(placed);
    }
    let mut same = Vec::new();
    let mut differences = Vec::new();
    let mut rest = Vec::new();
    for placed in theirs {
        let group = placed.1.and(left.get_mut(&key(placed.1, placed.0)));
        let equal = group.and_then(|group| {
            let index = group
                .iter()
                .position(|other| differs(&placed, other).is_none())?;
            Some(group.remove(index))
        });
        if equal.is_some() {
            same.push(placed.0.entry_time);
        } else {
            rest.push(placed);
        }
    }
    for apart in [false, true] {
        for placed in std::mem::take(&mut rest) {
            let entries = match placed.1 {
                Some(entry) if apart => vec![entry + 1, entry.saturating_sub(1)],
                Some(entry) => vec![entry],
                None => Vec::new(),
            };
            let other = entries.into_iter().find_map(|entry| {
                let group = left.get_mut(&key(Some(entry), placed.0))?;
                (!group.is_empty()).then(|| group.remove(0))
            });
            match other {
                Some(other) => differences.push(Difference {
                    kind: differs(&placed, &other).unwrap_or(DifferenceKind::EntryTime),
                    theirs: Some(placed.0.clone()),
                    ours: Some(other.0.clone()),
                }),
                None => rest.push(placed),
            }
        }
    }
    differences.extend(rest.into_iter().map(|placed| Difference {
        kind: DifferenceKind::OnlyTheirs,
        theirs: Some(placed.0.clone()),
        ours: None,
    }));
    differences.extend(left.into_values().flatten().map(|placed| Difference {
        kind: DifferenceKind::OnlyOurs,
        theirs: None,
        ours: Some(placed.0.clone()),
    }));
    differences.sort_by_key(Difference::time);
    (same, differences)
}

/// The likely reason, from the kind of difference most trades have or, when
/// only a few differ, the first one.
fn reason(
    theirs: &[ListedTrade],
    ours: &[ListedTrade],
    same: &[IstDateTime],
    differences: &[Difference],
    most: usize,
) -> Option<Reason> {
    let is_most = |count: usize| count * 10 >= most * 8 && count > 1;
    let count = |kind| differences.iter().filter(|d| d.kind == kind).count();
    if is_most(count(DifferenceKind::EntryTime)) {
        return Some(Reason::OneCandleApart);
    }
    if is_most(count(DifferenceKind::EntryPrice)) {
        return Some(Reason::Prices);
    }
    if same.len() * 2 < theirs.len()
        && let Some(minutes) = zone_apart(theirs, ours)
    {
        return Some(Reason::TimeZone { minutes });
    }
    let first_same = same.iter().min()?;
    if differences
        .iter()
        .all(|d| d.time().is_some_and(|time| time < *first_same))
    {
        return Some(Reason::Start);
    }
    match differences.first()?.kind {
        DifferenceKind::Units => Some(Reason::Size),
        DifferenceKind::ExitPrice | DifferenceKind::ExitTime => Some(Reason::InsideCandle),
        DifferenceKind::EntryPrice => Some(Reason::Prices),
        _ => None,
    }
}

/// How many minutes later ours are, when one time zone's shift makes most
/// entries equal. Zones are whole quarters of an hour apart.
fn zone_apart(theirs: &[ListedTrade], ours: &[ListedTrade]) -> Option<i32> {
    let entry = |trade: &ListedTrade| (trade.entry_time.unix_millis(), trade.side == Side::Buy);
    let ours: HashSet<_> = ours.iter().map(entry).collect();
    (-56..=56)
        .filter(|quarters| *quarters != 0)
        .find_map(|quarters| {
            let minutes = quarters * 15;
            let shifted = theirs
                .iter()
                .map(entry)
                .filter(|(time, side)| ours.contains(&(time + i64::from(minutes) * 60_000, *side)));
            (theirs.len() > 1 && shifted.count() * 10 >= theirs.len() * 8).then_some(minutes)
        })
}
