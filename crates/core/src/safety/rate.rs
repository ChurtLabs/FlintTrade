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
//! This is the order half of the gateway's `BrokerRateLimiter`: a token
//! bucket per broker and exchange that holds at least one token, refills at
//! the rate and starts full. The clock is the caller's monotonic seconds,
//! from any fixed origin. Python counted tokens in floats with a slack of
//! 1e-9; here they are exact decimals with the same slack, so a refill that
//! lands within the slack of a whole token still admits.

use std::collections::BTreeMap;

use rust_decimal::Decimal;

use crate::brokers::reads::pyvalue::py_strip;

/// Order writes a second for each broker on each exchange. Not
/// configurable above this value.
pub const ORDER_RATE_LIMIT: Decimal = Decimal::from_parts(10, 0, 0, false, 0);

/// The slack a refill may fall short of a whole token by and still admit.
const TOKEN_EPSILON: Decimal = Decimal::from_parts(1, 0, 0, false, 9);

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

/// One broker's budget on one exchange.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Bucket {
    rate: Decimal,
    tokens: Decimal,
    updated: Decimal,
}

impl Bucket {
    fn ceiling(rate: Decimal) -> Decimal {
        rate.max(Decimal::ONE)
    }

    fn new(rate: Decimal, now: Decimal) -> Self {
        Self {
            rate,
            tokens: Self::ceiling(rate),
            updated: now,
        }
    }

    /// Refills without spending a token.
    fn refill(&mut self, now: Decimal) {
        let ceiling = Self::ceiling(self.rate);
        let refilled = now
            .checked_sub(self.updated)
            .and_then(|elapsed| elapsed.checked_mul(self.rate))
            .and_then(|credit| self.tokens.checked_add(credit));
        self.tokens = match refilled {
            Some(tokens) => tokens.min(ceiling),
            // Past the decimal range: a clock far ahead fills the bucket, one
            // far behind empties it.
            None if now > self.updated => ceiling,
            None => Decimal::MIN,
        };
        self.updated = now;
    }

    /// Accounts for the time elapsed at the old rate without minting credit.
    fn set_rate(&mut self, rate: Decimal, now: Decimal) {
        self.refill(now);
        self.rate = rate;
        self.tokens = self.tokens.min(Self::ceiling(rate));
    }
}

/// The per-second order cap's state: each broker's rate and its buckets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrderRateLimiter {
    limits: BTreeMap<String, Decimal>,
    buckets: BTreeMap<(String, String), Bucket>,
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
            buckets: BTreeMap::new(),
        }
    }

    /// The order rate `broker` is held to.
    #[must_use]
    pub fn limit(&self, broker: &str) -> Decimal {
        self.limits.get(broker).copied().unwrap_or(ORDER_RATE_LIMIT)
    }

    /// Spends one token from every budget the write uses, or refuses and
    /// spends none.
    ///
    /// # Errors
    ///
    /// [`OrderRateExceeded`] when a budget has no whole token left.
    pub fn admit(
        &mut self,
        broker: &str,
        exchange: Option<&str>,
        now: Decimal,
    ) -> Result<(), OrderRateExceeded> {
        let venues: Vec<String> = match order_venue(exchange) {
            Some(venue) => vec![venue],
            None => UNKNOWN_VENUES.iter().map(|&v| v.to_owned()).collect(),
        };
        let rate = self.limit(broker);
        let mut keys = Vec::with_capacity(venues.len());
        for venue in venues {
            let key = (broker.to_owned(), venue);
            let bucket = self
                .buckets
                .entry(key.clone())
                .or_insert_with(|| Bucket::new(rate, now));
            bucket.refill(now);
            if bucket.tokens + TOKEN_EPSILON < Decimal::ONE {
                return Err(OrderRateExceeded);
            }
            keys.push(key);
        }
        for key in keys {
            if let Some(bucket) = self.buckets.get_mut(&key) {
                bucket.tokens -= Decimal::ONE;
            }
        }
        Ok(())
    }

    /// Changes `broker`'s order rate at `now`, clamped by
    /// [`cap_order_rate`]. Its buckets refill at the old rate first and keep
    /// the credit already spent.
    pub fn set_limit(&mut self, broker: &str, rate: Decimal, now: Decimal) {
        let rate = cap_order_rate(rate);
        for ((owner, _), bucket) in &mut self.buckets {
            if owner == broker {
                bucket.set_rate(rate, now);
            }
        }
        self.limits.insert(broker.to_owned(), rate);
    }

    /// Drops every bucket, so the next write on each starts full.
    pub fn clear(&mut self) {
        self.buckets.clear();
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
}
