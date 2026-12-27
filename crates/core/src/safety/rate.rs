//! The per-second order cap.
//!
//! Order writes (place, modify and cancel share one budget) are limited to
//! [`ORDER_RATE_LIMIT`] a second for each broker on each exchange, so NSE
//! and BSE orders through one broker each get their own ten a second. NFO
//! and CDS count as NSE, BFO and BCD as BSE ([`order_venue`]). A write whose
//! exchange is unknown or blank spends from both the NSE and the BSE budget
//! of its broker, so it never takes either over the limit. The eleventh
//! write in a second is refused, never delayed.
//!
//! A configured rate can lower the cap but never raise it or switch it off:
//! a higher value, zero or a negative value becomes the cap
//! ([`cap_order_rate`]), and a broker with no configured rate gets the cap.
//!
//! The count is over the last second at every instant, not a token bucket: a
//! bucket refills while it empties, so ten at once and a steady ten a second
//! put nineteen inside one second of the exchange's clock. Here no second,
//! wherever it starts, holds more than the cap. A rate that is not whole
//! counts its whole part a second, and a rate under one spaces writes by its
//! inverse. The clock is the caller's monotonic seconds, from any fixed
//! origin.

use std::collections::{BTreeMap, VecDeque};

use rust_decimal::Decimal;

use crate::brokers::reads::pyvalue::py_strip;

/// Order writes a second for each broker on each exchange. Not
/// configurable above this value.
pub const ORDER_RATE_LIMIT: Decimal = Decimal::from_parts(10, 0, 0, false, 0);

/// The budgets a write with an unknown exchange spends from.
const UNKNOWN_VENUES: [&str; 2] = ["NSE", "BSE"];

/// The exchange whose order budget a segment uses, or `None` when the
/// exchange is missing or blank.
///
/// The segment is stripped and upper-cased; NFO and CDS map to NSE, BFO and
/// BCD to BSE, and any other code is its own venue.
#[must_use]
pub fn order_venue(exchange: Option<&str>) -> Option<String> {
    let segment = py_strip(exchange.unwrap_or("")).to_uppercase();
    if segment.is_empty() {
        return None;
    }
    let venue = match segment.as_str() {
        "NSE" | "NFO" | "CDS" => "NSE",
        "BSE" | "BFO" | "BCD" => "BSE",
        "MCX" => "MCX",
        _ => return Some(segment),
    };
    Some(venue.to_owned())
}

/// A configured order rate clamped to the cap: a positive rate at or below
/// [`ORDER_RATE_LIMIT`] is kept; a higher, zero or negative rate becomes the
/// cap.
#[must_use]
pub fn cap_order_rate(rate: Decimal) -> Decimal {
    if rate > Decimal::ZERO && rate <= ORDER_RATE_LIMIT {
        rate
    } else {
        ORDER_RATE_LIMIT
    }
}

/// The eleventh write in a second on one exchange: refused, not delayed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderRateExceeded;

impl OrderRateExceeded {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        "order_rate_exceeded"
    }
}

/// One broker's writes on one exchange that still count.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Window {
    sent: VecDeque<Decimal>,
}

impl Window {
    /// Whether one more write at `now` stays within `rate`.
    fn has_room(&mut self, rate: Decimal, now: Decimal) -> bool {
        // A rate under one admits one write in each longer window.
        let whole = rate.floor();
        let (most, span) = if whole >= Decimal::ONE {
            (whole, Decimal::ONE)
        } else {
            let span = Decimal::ONE.checked_div(rate).unwrap_or(Decimal::MAX);
            (Decimal::ONE, span)
        };
        while let Some(&oldest) = self.sent.front()
            && now
                .checked_sub(oldest)
                .map_or(now > oldest, |age| age >= span)
        {
            self.sent.pop_front();
        }
        Decimal::from(self.sent.len()) < most
    }
}

/// The per-second order cap's state: each broker's rate and its recent
/// writes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrderRateLimiter {
    limits: BTreeMap<String, Decimal>,
    windows: BTreeMap<(String, String), Window>,
}

/// The budgets a write on `exchange` uses.
fn venues(exchange: Option<&str>) -> Vec<String> {
    match order_venue(exchange) {
        Some(venue) => vec![venue],
        None => UNKNOWN_VENUES.iter().map(|&v| v.to_owned()).collect(),
    }
}

impl OrderRateLimiter {
    /// A limiter with each broker's configured order rate, clamped by
    /// [`cap_order_rate`]. A broker given `None`, or not given, gets the cap.
    #[must_use]
    pub fn new<I, S>(limits: I) -> Self
    where
        I: IntoIterator<Item = (S, Option<Decimal>)>,
        S: Into<String>,
    {
        Self {
            limits: limits
                .into_iter()
                .filter_map(|(broker, rate)| rate.map(|rate| (broker.into(), cap_order_rate(rate))))
                .collect(),
            windows: BTreeMap::new(),
        }
    }

    /// The order rate `broker` is held to.
    #[must_use]
    pub fn limit(&self, broker: &str) -> Decimal {
        self.limits.get(broker).copied().unwrap_or(ORDER_RATE_LIMIT)
    }

    /// Counts the write against every budget it uses, or refuses and counts
    /// it against none.
    ///
    /// # Errors
    ///
    /// [`OrderRateExceeded`] when a budget is full for the second.
    pub fn admit(
        &mut self,
        broker: &str,
        exchange: Option<&str>,
        now: Decimal,
    ) -> Result<(), OrderRateExceeded> {
        let rate = self.limit(broker);
        let mut keys = Vec::new();
        for venue in venues(exchange) {
            let key = (broker.to_owned(), venue);
            let window = self.windows.entry(key.clone()).or_default();
            if !window.has_room(rate, now) {
                return Err(OrderRateExceeded);
            }
            keys.push(key);
        }
        for key in keys {
            if let Some(window) = self.windows.get_mut(&key) {
                window.sent.push_back(now);
            }
        }
        Ok(())
    }

    /// Counts a write that has already gone out, whether or not there was
    /// room for it.
    pub fn record(&mut self, broker: &str, exchange: Option<&str>, now: Decimal) {
        for venue in venues(exchange) {
            self.windows
                .entry((broker.to_owned(), venue))
                .or_default()
                .sent
                .push_back(now);
        }
    }

    /// Changes `broker`'s order rate, clamped by [`cap_order_rate`]. The
    /// writes already counted still count.
    pub fn set_limit(&mut self, broker: &str, rate: Decimal) {
        self.limits.insert(broker.to_owned(), cap_order_rate(rate));
    }

    /// Forgets every write counted so far.
    pub fn clear(&mut self) {
        self.windows.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cap_is_the_order_rate_row() {
        let row = crate::orders::rules::rule_by_id("order-rate-threshold").expect("row");
        let limit = row.parameters["max_per_second"].as_u64().expect("number");
        assert_eq!(Decimal::from(limit), ORDER_RATE_LIMIT);
    }

    #[test]
    fn a_full_second_then_refused() {
        let mut limiter = OrderRateLimiter::new(Vec::<(String, Option<Decimal>)>::new());
        for _ in 0..10 {
            assert!(limiter.admit("dhan", Some("NFO"), Decimal::ZERO).is_ok());
        }
        assert_eq!(
            limiter.admit("dhan", Some("NSE"), Decimal::ZERO),
            Err(OrderRateExceeded)
        );
        assert!(limiter.admit("dhan", Some("BSE"), Decimal::ZERO).is_ok());
    }

    /// Writes tried every 50 ms for five seconds: no second, wherever it
    /// starts, holds more than ten.
    #[test]
    fn no_second_holds_more_than_ten() {
        let mut limiter = OrderRateLimiter::new(Vec::<(String, Option<Decimal>)>::new());
        let step = |n: i64| Decimal::new(n * 5, 2);
        let sent: Vec<Decimal> = (0..100)
            .map(step)
            .filter(|&now| limiter.admit("upstox", Some("NFO"), now).is_ok())
            .collect();
        assert_eq!(sent.len(), 50, "ten a second is still reached");
        for &start in &sent {
            let inside = sent
                .iter()
                .filter(|&&at| at >= start && at < start + Decimal::ONE)
                .count();
            assert!(inside <= 10, "{inside} from {start}");
        }
    }

    #[test]
    fn a_slow_rate_spaces_writes_and_a_part_rate_counts_whole() {
        let at = |text: &str| text.parse::<Decimal>().expect("number");
        let mut limiter =
            OrderRateLimiter::new([("slow", Some(at("0.5"))), ("part", Some(at("2.5")))]);
        for (now, ok) in [("0", true), ("1.9", false), ("2", true)] {
            assert_eq!(
                limiter.admit("slow", Some("NSE"), at(now)).is_ok(),
                ok,
                "{now}"
            );
        }
        for (now, ok) in [("0", true), ("0.1", true), ("0.9", false), ("1", true)] {
            assert_eq!(
                limiter.admit("part", Some("NSE"), at(now)).is_ok(),
                ok,
                "{now}"
            );
        }
    }
}
