//! Order execution analytics: fill rate, slippage, speed, rejections, and
//! breakdowns by hour (IST) and by symbol.
//!
//! Orders cross as tagged JSON. Statistics follow NumPy's arithmetic
//! (pairwise means, linear percentiles) so the numbers match the Python.
//! A time without an offset (`2026-04-09T09:15:00`) is the IST wall clock,
//! where Python read it in the computer's own time zone; docs/RUST.md lists
//! this as the `journal-analytics-naive-ist` row.

use serde::Serialize;
use serde_json::{Map, Value, json};

use super::isotime::{self, Timestamp};
use super::{Raise, money, pytext};
use crate::brokers::reads::pyvalue::{Dict, Py, is_py_space, view};
use crate::indicators::numeric;

const FILLED: [&str; 3] = ["complete", "filled", "traded"];
const REJECTED: [&str; 3] = ["rejected", "cancelled_by_exchange", "error"];
const CANCELLED: [&str; 1] = ["cancelled"];

/// The rejection reason key for a rejected order that gives none.
pub const NO_REASON_KEY: &str = "Unknown";
/// The symbol key for an order that names none.
pub const NO_SYMBOL_KEY: &str = "UNKNOWN";
/// The best and worst hour when no order has a time: the market open, 9 IST.
pub const DEFAULT_HOUR: u8 = 9;

type R<T> = Result<T, Raise>;

/// One order, read lazily as Python read it.
struct Order<'a>(Dict<'a>);

impl<'a> Order<'a> {
    fn of(value: &'a Value) -> R<Self> {
        match view(value) {
            Py::Dict(dict) => Ok(Self(dict)),
            _ => Err(Raise::Attribute),
        }
    }

    /// `o.get(a, o.get(b, default))`: the first key present.
    fn get(&self, keys: &[&str]) -> Option<&'a Value> {
        keys.iter().find_map(|key| self.0.get(key))
    }

    fn text_or(&self, keys: &[&str], default: &str) -> R<String> {
        self.get(keys)
            .map_or_else(|| Ok(default.to_owned()), pytext::text)
    }

    fn float_or(&self, keys: &[&str]) -> R<f64> {
        self.get(keys).map_or(Ok(0.0), pytext::float)
    }

    fn status(&self) -> R<String> {
        Ok(pytext::lower(
            self.text_or(&["status"], "")?.trim_matches(is_py_space),
        ))
    }

    fn is_filled(&self) -> R<bool> {
        if FILLED.contains(&self.status()?.as_str()) {
            return Ok(true);
        }
        let quantity = self.float_or(&["quantity"])?;
        let filled = self.float_or(&["filled_quantity", "fill_quantity"])?;
        Ok(quantity > 0.0 && filled >= quantity)
    }

    fn is_rejected(&self) -> R<bool> {
        Ok(REJECTED.contains(&self.status()?.as_str()))
    }

    fn is_cancelled(&self) -> R<bool> {
        Ok(CANCELLED.contains(&self.status()?.as_str()))
    }

    fn slippage_bps(&self) -> R<Option<f64>> {
        let (Some(intended), Some(actual)) = (self.0.get("price"), self.0.get("average_price"))
        else {
            return Ok(None);
        };
        if matches!(view(intended), Py::None) || matches!(view(actual), Py::None) {
            return Ok(None);
        }
        let intended = pytext::float(intended)?;
        let actual = pytext::float(actual)?;
        #[allow(clippy::float_cmp)] // Python's `intended_f == 0.0`
        if intended == 0.0 {
            return Ok(None);
        }
        let action = pytext::upper(&self.text_or(&["action", "transaction_type"], "BUY")?);
        Ok(Some(if action == "BUY" || action == "B" {
            (actual - intended) / intended * 10_000.0
        } else {
            (intended - actual) / intended * 10_000.0
        }))
    }

    fn epoch(&self, key: &str) -> R<Option<f64>> {
        self.0.get(key).map_or(Ok(None), epoch)
    }

    fn execution_ms(&self) -> R<Option<f64>> {
        let (Some(placed), Some(filled)) = (
            self.epoch("order_timestamp")?,
            self.epoch("fill_timestamp")?,
        ) else {
            return Ok(None);
        };
        let delta = filled - placed;
        // A NaN delta is kept, as Python's `if delta < 0: continue` keeps it.
        let negative = delta.partial_cmp(&0.0) == Some(std::cmp::Ordering::Less);
        Ok((!negative).then_some(delta * 1_000.0))
    }

    fn hour(&self) -> R<Option<u8>> {
        for key in ["order_timestamp", "fill_timestamp"] {
            if let Some(epoch) = self.epoch(key)? {
                return Ok(Some(
                    isotime::from_timestamp_ist(Timestamp::Float(epoch))?.hour,
                ));
            }
        }
        Ok(None)
    }
}

/// `_ts_to_epoch`: a number as itself, else text in one of four forms read
/// as the IST wall clock; `None` otherwise.
fn epoch(value: &Value) -> R<Option<f64>> {
    match view(value) {
        Py::None => Ok(None),
        Py::Bool(_) | Py::Int(..) | Py::Float(_) => pytext::float(value).map(Some),
        Py::Str(text) => Ok(naive_epoch(text.trim_matches(is_py_space))),
        _ => Ok(None),
    }
}

// ---------------------------------------------------------------------------
// strptime
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Tok {
    Lit(char),
    Space,
    Year,
    Month,
    Day,
    Hour,
    Minute,
    Second,
    Fraction,
}

const FORMATS: [&[Tok]; 4] = {
    use Tok::{Day, Fraction, Hour, Lit, Minute, Month, Second, Space, Year};
    [
        &[
            Year,
            Lit('-'),
            Month,
            Lit('-'),
            Day,
            Lit('T'),
            Hour,
            Lit(':'),
            Minute,
            Lit(':'),
            Second,
            Lit('.'),
            Fraction,
        ],
        &[
            Year,
            Lit('-'),
            Month,
            Lit('-'),
            Day,
            Lit('T'),
            Hour,
            Lit(':'),
            Minute,
            Lit(':'),
            Second,
        ],
        &[
            Year,
            Lit('-'),
            Month,
            Lit('-'),
            Day,
            Space,
            Hour,
            Lit(':'),
            Minute,
            Lit(':'),
            Second,
            Lit('.'),
            Fraction,
        ],
        &[
            Year,
            Lit('-'),
            Month,
            Lit('-'),
            Day,
            Space,
            Hour,
            Lit(':'),
            Minute,
            Lit(':'),
            Second,
        ],
    ]
};

/// A Unicode decimal digit's value (`\d` in a Python `str` regex).
fn digit(c: char) -> Option<u32> {
    crate::brokers::reads::pyvalue::decimal_digit(c).map(u32::from)
}

/// One alternative of a directive's regex: a test per character.
type Alternative = &'static [fn(char) -> bool];

/// The alternatives of a directive's regex, in order.
fn alternatives(tok: Tok) -> &'static [Alternative] {
    fn d(c: char) -> bool {
        digit(c).is_some()
    }
    fn one(c: char) -> bool {
        c == '1'
    }
    fn two(c: char) -> bool {
        c == '2'
    }
    fn three(c: char) -> bool {
        c == '3'
    }
    fn six(c: char) -> bool {
        c == '6'
    }
    fn zero(c: char) -> bool {
        c == '0'
    }
    fn space(c: char) -> bool {
        c == ' '
    }
    fn r01(c: char) -> bool {
        matches!(c, '0' | '1')
    }
    fn r02(c: char) -> bool {
        matches!(c, '0'..='2')
    }
    fn r03(c: char) -> bool {
        matches!(c, '0'..='3')
    }
    fn r05(c: char) -> bool {
        matches!(c, '0'..='5')
    }
    fn r12(c: char) -> bool {
        matches!(c, '1' | '2')
    }
    fn r19(c: char) -> bool {
        matches!(c, '1'..='9')
    }
    match tok {
        // (?P<Y>\d\d\d\d)
        Tok::Year => &[&[d, d, d, d]],
        // (?P<m>1[0-2]|0[1-9]|[1-9])
        Tok::Month => &[&[one, r02], &[zero, r19], &[r19]],
        // (?P<d>3[0-1]|[1-2]\d|0[1-9]|[1-9]| [1-9])
        Tok::Day => &[
            &[three, r01],
            &[r12, d],
            &[zero, r19],
            &[r19],
            &[space, r19],
        ],
        // (?P<H>2[0-3]|[0-1]\d|\d)
        Tok::Hour => &[&[two, r03], &[r01, d], &[d]],
        // (?P<M>[0-5]\d|\d)
        Tok::Minute => &[&[r05, d], &[d]],
        // (?P<S>6[0-1]|[0-5]\d|\d)
        Tok::Second => &[&[six, r01], &[r05, d], &[d]],
        Tok::Lit(_) | Tok::Space | Tok::Fraction => &[],
    }
}

/// Python's regex `match` of a strptime format from `at`: the first success
/// in backtracking order, with each directive's captured text.
fn match_from(
    chars: &[char],
    toks: &[Tok],
    at: usize,
    caps: &mut Vec<(usize, usize)>,
) -> Option<usize> {
    let Some((&tok, rest)) = toks.split_first() else {
        return Some(at);
    };
    match tok {
        Tok::Lit(c) => {
            let next = *chars.get(at)?;
            (next.to_lowercase().eq(c.to_lowercase())).then_some(())?;
            match_from(chars, rest, at + 1, caps)
        }
        Tok::Space => {
            let mut end = at;
            while chars.get(end).is_some_and(|c| is_py_space(*c)) {
                end += 1;
            }
            let mut stop = end;
            while stop > at {
                if let Some(found) = match_from(chars, rest, stop, caps) {
                    return Some(found);
                }
                stop -= 1;
            }
            None
        }
        Tok::Fraction => {
            let mut end = at;
            while end < at + 6 && chars.get(end).is_some_and(char::is_ascii_digit) {
                end += 1;
            }
            let mut stop = end;
            while stop > at {
                caps.push((at, stop));
                if let Some(found) = match_from(chars, rest, stop, caps) {
                    return Some(found);
                }
                caps.pop();
                stop -= 1;
            }
            None
        }
        _ => {
            for alternative in alternatives(tok) {
                let end = at + alternative.len();
                let fits = alternative
                    .iter()
                    .enumerate()
                    .all(|(i, test)| chars.get(at + i).is_some_and(|c| test(*c)));
                if !fits {
                    continue;
                }
                caps.push((at, end));
                if let Some(found) = match_from(chars, rest, end, caps) {
                    return Some(found);
                }
                caps.pop();
            }
            None
        }
    }
}

fn number(chars: &[char]) -> i64 {
    chars
        .iter()
        .filter_map(|c| digit(*c))
        .fold(0, |n, d| n * 10 + i64::from(d))
}

/// `datetime.strptime(text, fmt)` for the four forms, read as IST epoch
/// seconds (`timestamp()` adds the microseconds as a float).
#[allow(clippy::cast_precision_loss)] // seconds since the epoch fit a double's integers
fn naive_epoch(text: &str) -> Option<f64> {
    let chars: Vec<char> = text.chars().collect();
    FORMATS.iter().find_map(|toks| {
        let mut caps = Vec::new();
        let end = match_from(&chars, toks, 0, &mut caps)?;
        if end != chars.len() {
            return None;
        }
        let field = |i: usize| number(&chars[caps[i].0..caps[i].1]);
        let micro = caps.get(6).map_or(0, |&(a, b)| {
            let digits: String = chars[a..b].iter().collect();
            format!("{digits:0<6}").parse::<i64>().unwrap_or(0)
        });
        let year = field(0);
        let month = u8::try_from(field(1)).ok()?;
        let day = u8::try_from(field(2)).ok()?;
        let parsed = isotime::fromisoformat(&format!(
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
            field(3),
            field(4),
            field(5)
        ))?;
        let days = days_since_epoch(parsed.year, parsed.month, parsed.day);
        let seconds = days * 86_400
            + i64::from(parsed.hour) * 3600
            + i64::from(parsed.minute) * 60
            + i64::from(parsed.second)
            - isotime::IST_OFFSET_US / 1_000_000;
        Some(seconds as f64 + micro as f64 / 1e6)
    })
}

fn days_since_epoch(year: i32, month: u8, day: u8) -> i64 {
    let y = i64::from(if month <= 2 { year - 1 } else { year });
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

// ---------------------------------------------------------------------------
// NumPy statistics
// ---------------------------------------------------------------------------

/// `np.percentile(values, q)` with the default linear method.
#[must_use]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
pub fn percentile(values: &[f64], q: f64) -> f64 {
    let mut sorted = values.to_vec();
    if sorted.iter().any(|v| v.is_nan()) {
        return f64::NAN;
    }
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    let virtual_index = (q / 100.0) * (n - 1) as f64;
    if virtual_index >= (n - 1) as f64 {
        return sorted[n - 1];
    }
    let previous = virtual_index.floor();
    let gamma = virtual_index - previous;
    let i = previous as usize;
    let (a, b) = (sorted[i], sorted[i + 1]);
    let diff = b - a;
    if gamma >= 0.5 {
        b - diff * (1.0 - gamma)
    } else {
        a + diff * gamma
    }
}

fn mean_or_zero(values: &[f64]) -> f64 {
    if values.is_empty() {
        0.0
    } else {
        numeric::mean(values)
    }
}

// ---------------------------------------------------------------------------
// The analytics
// ---------------------------------------------------------------------------

/// Execution latency statistics, in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Speed {
    /// Mean.
    pub average_ms: f64,
    /// Median.
    pub p50_ms: f64,
    /// 95th percentile.
    pub p95_ms: f64,
    /// 99th percentile.
    pub p99_ms: f64,
}

/// One hour's figures.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct HourStats {
    /// Filled orders as a percentage of the hour's orders.
    pub fill_rate_pct: f64,
    /// Mean slippage of the filled orders, in basis points.
    pub avg_slippage_bps: f64,
    /// The hour's orders.
    pub order_count: f64,
}

/// One symbol's figures.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SymbolStats {
    /// Filled orders as a percentage of the symbol's orders.
    pub fill_rate_pct: f64,
    /// Mean slippage of the filled orders, in basis points.
    pub avg_slippage_bps: f64,
    /// Filled quantity: a float, or the int `0` with no fills (Python's
    /// `sum()` of nothing).
    pub total_volume: Value,
    /// The symbol's orders.
    pub order_count: f64,
}

/// The summary report.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Summary {
    /// Orders read.
    pub total_orders: usize,
    /// Filled orders.
    pub filled: usize,
    /// Rejected orders.
    pub rejected: usize,
    /// Cancelled orders.
    pub cancelled: usize,
    /// Fill rate, to 4 places.
    pub fill_rate_pct: f64,
    /// Mean slippage in basis points, to 4 places.
    pub avg_slippage_bps: f64,
    /// Median execution time, to 4 places.
    pub median_execution_ms: f64,
    /// 95th-percentile execution time, to 4 places.
    pub p95_execution_ms: f64,
    /// The IST hour with the highest fill rate.
    pub best_hour: u8,
    /// The IST hour with the lowest fill rate.
    pub worst_hour: u8,
    /// Up to five rejection reasons with their counts, most common first.
    pub top_rejection_reasons: Vec<(String, usize)>,
}

/// Every analytics answer, each with the exception Python raised for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Analytics {
    /// `fill_rate()`.
    pub fill_rate: R<f64>,
    /// `average_slippage()`.
    pub average_slippage: R<f64>,
    /// `execution_speed()`.
    pub execution_speed: R<Speed>,
    /// `rejection_analysis()`, most common first.
    pub rejection_analysis: R<Vec<(String, usize)>>,
    /// `by_hour()`, by hour.
    pub by_hour: R<Vec<(u8, HourStats)>>,
    /// `by_symbol()`, by symbol.
    pub by_symbol: R<Vec<(String, SymbolStats)>>,
    /// `summary()`.
    pub summary: R<Summary>,
}

fn count(orders: &[Value], test: impl Fn(&Order<'_>) -> R<bool>) -> R<usize> {
    let mut n = 0;
    for value in orders {
        if test(&Order::of(value)?)? {
            n += 1;
        }
    }
    Ok(n)
}

#[allow(clippy::cast_precision_loss)] // counts
fn fill_rate(orders: &[Value]) -> R<f64> {
    if orders.is_empty() {
        return Ok(0.0);
    }
    Ok(count(orders, |o| o.is_filled())? as f64 / orders.len() as f64 * 100.0)
}

fn filled_slippages(orders: &[Order<'_>]) -> R<Vec<f64>> {
    let mut out = Vec::new();
    for order in orders {
        if order.is_filled()?
            && let Some(s) = order.slippage_bps()?
        {
            out.push(s);
        }
    }
    Ok(out)
}

fn average_slippage(orders: &[Value]) -> R<f64> {
    let mut out = Vec::new();
    for value in orders {
        let order = Order::of(value)?;
        if order.is_filled()?
            && let Some(s) = order.slippage_bps()?
        {
            out.push(s);
        }
    }
    Ok(mean_or_zero(&out))
}

fn execution_speed(orders: &[Value]) -> R<Speed> {
    let mut times = Vec::new();
    for value in orders {
        let order = Order::of(value)?;
        if order.is_filled()?
            && let Some(ms) = order.execution_ms()?
        {
            times.push(ms);
        }
    }
    if times.is_empty() {
        return Ok(Speed {
            average_ms: 0.0,
            p50_ms: 0.0,
            p95_ms: 0.0,
            p99_ms: 0.0,
        });
    }
    Ok(Speed {
        average_ms: numeric::mean(&times),
        p50_ms: percentile(&times, 50.0),
        p95_ms: percentile(&times, 95.0),
        p99_ms: percentile(&times, 99.0),
    })
}

fn rejection_analysis(orders: &[Value]) -> R<Vec<(String, usize)>> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for value in orders {
        let order = Order::of(value)?;
        if order.is_rejected()? {
            let reason = order.text_or(&["rejection_reason", "status_message"], NO_REASON_KEY)?;
            let reason = reason.trim_matches(is_py_space).to_owned();
            match counts.iter_mut().find(|(r, _)| *r == reason) {
                Some((_, n)) => *n += 1,
                None => counts.push((reason, 1)),
            }
        }
    }
    counts.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
    Ok(counts)
}

#[allow(clippy::cast_precision_loss)] // counts
fn by_hour(orders: &[Value]) -> R<Vec<(u8, HourStats)>> {
    let mut buckets: Vec<(u8, Vec<Order<'_>>)> = Vec::new();
    for value in orders {
        let order = Order::of(value)?;
        if let Some(hour) = order.hour()? {
            match buckets.iter_mut().find(|(h, _)| *h == hour) {
                Some((_, list)) => list.push(order),
                None => buckets.push((hour, vec![order])),
            }
        }
    }
    buckets.sort_by_key(|(h, _)| *h);
    let mut out = Vec::new();
    for (hour, list) in buckets {
        let mut filled = 0;
        for order in &list {
            if order.is_filled()? {
                filled += 1;
            }
        }
        let slippages = filled_slippages(&list)?;
        out.push((
            hour,
            HourStats {
                fill_rate_pct: filled as f64 / list.len() as f64 * 100.0,
                avg_slippage_bps: mean_or_zero(&slippages),
                order_count: list.len() as f64,
            },
        ));
    }
    Ok(out)
}

#[allow(clippy::cast_precision_loss)] // counts
fn by_symbol(orders: &[Value]) -> R<Vec<(String, SymbolStats)>> {
    let mut buckets: Vec<(String, Vec<Order<'_>>)> = Vec::new();
    for value in orders {
        let order = Order::of(value)?;
        let symbol = pytext::upper(&order.text_or(&["symbol", "tradingsymbol"], NO_SYMBOL_KEY)?);
        let symbol = symbol.trim_matches(is_py_space).to_owned();
        match buckets.iter_mut().find(|(s, _)| *s == symbol) {
            Some((_, list)) => list.push(order),
            None => buckets.push((symbol, vec![order])),
        }
    }
    buckets.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = Vec::new();
    for (symbol, list) in buckets {
        let mut filled = Vec::new();
        for order in &list {
            if order.is_filled()? {
                filled.push(order);
            }
        }
        let mut slippages = Vec::new();
        for order in &filled {
            if let Some(s) = order.slippage_bps()? {
                slippages.push(s);
            }
        }
        let total_volume = if filled.is_empty() {
            json!(0)
        } else {
            let mut total = 0.0;
            for order in &filled {
                total += order.float_or(&["filled_quantity", "quantity"])?;
            }
            crate::brokers::reads::pyvalue::float_value(total)
        };
        out.push((
            symbol,
            SymbolStats {
                fill_rate_pct: filled.len() as f64 / list.len() as f64 * 100.0,
                avg_slippage_bps: mean_or_zero(&slippages),
                total_volume,
                order_count: list.len() as f64,
            },
        ));
    }
    Ok(out)
}

#[allow(clippy::cast_precision_loss)] // counts
fn summary(orders: &[Value], analytics: &Analytics) -> R<Summary> {
    let total = orders.len();
    let filled = count(orders, |o| o.is_filled())?;
    let rejected = count(orders, |o| o.is_rejected())?;
    let cancelled = count(orders, |o| o.is_cancelled())?;
    let fill_rate_pct = if total == 0 {
        0.0
    } else {
        filled as f64 / total as f64 * 100.0
    };
    let avg_slippage = analytics.average_slippage?;
    let speed = analytics.execution_speed?;
    let hourly = analytics.by_hour.clone()?;
    let (mut best, mut worst) = (DEFAULT_HOUR, DEFAULT_HOUR);
    if let Some((first, rest)) = hourly.split_first() {
        let (mut best_rate, mut worst_rate) = (first.1.fill_rate_pct, first.1.fill_rate_pct);
        (best, worst) = (first.0, first.0);
        for (hour, stats) in rest {
            if stats.fill_rate_pct > best_rate {
                (best, best_rate) = (*hour, stats.fill_rate_pct);
            }
            if stats.fill_rate_pct < worst_rate {
                (worst, worst_rate) = (*hour, stats.fill_rate_pct);
            }
        }
    }
    let mut reasons = analytics.rejection_analysis.clone()?;
    reasons.truncate(5);
    Ok(Summary {
        total_orders: total,
        filled,
        rejected,
        cancelled,
        fill_rate_pct: money::py_round(fill_rate_pct, 4),
        avg_slippage_bps: money::py_round(avg_slippage, 4),
        median_execution_ms: money::py_round(speed.p50_ms, 4),
        p95_execution_ms: money::py_round(speed.p95_ms, 4),
        best_hour: best,
        worst_hour: worst,
        top_rejection_reasons: reasons,
    })
}

/// Every analytics answer for `orders`.
#[must_use]
pub fn analyse(orders: &[Value]) -> Analytics {
    let mut analytics = Analytics {
        fill_rate: fill_rate(orders),
        average_slippage: average_slippage(orders),
        execution_speed: execution_speed(orders),
        rejection_analysis: rejection_analysis(orders),
        by_hour: by_hour(orders),
        by_symbol: by_symbol(orders),
        summary: Err(Raise::Value),
    };
    analytics.summary = summary(orders, &analytics);
    analytics
}

fn answer<T: Serialize>(result: &R<T>) -> Value {
    let mut map = Map::new();
    match result {
        Ok(value) => {
            map.insert(
                "ok".to_owned(),
                serde_json::to_value(value).unwrap_or(Value::Null),
            );
        }
        Err(raise) => {
            map.insert("error".to_owned(), Value::from(raise.code()));
        }
    }
    Value::Object(map)
}

impl Analytics {
    /// Every answer as JSON: `{"ok": value}` or `{"error": code}` each.
    /// Floats that are not finite cross as tagged floats.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "fill_rate": answer(&self.fill_rate.map(f)),
            "average_slippage": answer(&self.average_slippage.map(f)),
            "execution_speed": answer(&self.execution_speed.map(|s| speed_json(&s))),
            "rejection_analysis": answer(&self.rejection_analysis),
            "by_hour": answer(&self.by_hour.as_ref().map(|rows| rows.iter().map(|(h, s)| json!([h, hour_json(s)])).collect::<Vec<_>>()).map_err(|e| *e)),
            "by_symbol": answer(&self.by_symbol.as_ref().map(|rows| rows.iter().map(|(sym, s)| json!([sym, symbol_json(s)])).collect::<Vec<_>>()).map_err(|e| *e)),
            "summary": answer(&self.summary.as_ref().map(summary_json).map_err(|e| *e)),
        })
    }
}

fn f(value: f64) -> Value {
    crate::brokers::reads::pyvalue::float_value(value)
}

fn speed_json(s: &Speed) -> Value {
    json!({"average_ms": f(s.average_ms), "p50_ms": f(s.p50_ms), "p95_ms": f(s.p95_ms), "p99_ms": f(s.p99_ms)})
}

fn hour_json(s: &HourStats) -> Value {
    json!({"fill_rate_pct": f(s.fill_rate_pct), "avg_slippage_bps": f(s.avg_slippage_bps), "order_count": f(s.order_count)})
}

fn symbol_json(s: &SymbolStats) -> Value {
    json!({"fill_rate_pct": f(s.fill_rate_pct), "avg_slippage_bps": f(s.avg_slippage_bps), "total_volume": s.total_volume, "order_count": f(s.order_count)})
}

fn summary_json(s: &Summary) -> Value {
    json!({
        "total_orders": s.total_orders,
        "filled": s.filled,
        "rejected": s.rejected,
        "cancelled": s.cancelled,
        "fill_rate_pct": f(s.fill_rate_pct),
        "avg_slippage_bps": f(s.avg_slippage_bps),
        "median_execution_ms": f(s.median_execution_ms),
        "p95_execution_ms": f(s.p95_execution_ms),
        "best_hour": s.best_hour,
        "worst_hour": s.worst_hour,
        "top_rejection_reasons": s.top_rejection_reasons,
    })
}
