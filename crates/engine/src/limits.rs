//! Per-route request budgets, ahead of the order rate cap.
//!
//! Each route keeps a token bucket per signed-in user and one for the
//! process, as the engine's `@rate_limit` does: a bucket holds one second of
//! its rate, starts full and refills continuously. A request spends a token
//! from both; if either is empty it is refused with HTTP 429
//! (`Rate limit exceeded`, `retry_after_ms`, `Retry-After`) and the other
//! bucket gets its token back.
//!
//! - **Smart orders** (row 101): 2 a second per signed-in user and 20 a
//!   second for the process ([`SMART_ORDERS`]).
//! - **Order routes**: 30 a second per user and 100 for the process
//!   ([`ORDER_ROUTES`]), a backstop above the 10-a-second exchange cap.
//! - **Brackets**: 10 a second per user and 100 for the process.
//!
//! The bucket is keyed by the verified subject of a full session. Anyone
//! else shares one bucket per peer address, so headers a client chooses
//! never mint a fresh budget. Where the engine let a request through when no
//! limiter was configured, a limiter here always exists.

use flinttrade_core::safety::SafetyConfig;
use flinttrade_core::safety::order::TRADEABLE_EXCHANGES;
use flinttrade_core::safety::overtrading::OvertradingConfig;
use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use http::StatusCode;
use serde_json::json;

use crate::http::Response;

/// The safety layers' limits: core's defaults, with no quantity cap of the
/// engine's own on any exchange. An order's size is held by the exchange's
/// freeze quantity and whole lots, which the quantity admission checks
/// before the layers.
#[must_use]
pub fn safety_config() -> SafetyConfig {
    SafetyConfig {
        qty_limits: TRADEABLE_EXCHANGES
            .iter()
            .map(|&exchange| (exchange.to_owned(), i64::MAX))
            .collect(),
        ..SafetyConfig::default()
    }
}

/// The overtrading guard's rules: the pause after losing trades in a row,
/// with no wait between a symbol's entries and no daily count of them. How
/// often orders go is held by the 10 orders a second.
#[must_use]
pub fn entry_guard() -> OvertradingConfig {
    OvertradingConfig {
        cooldown_seconds: 0,
        daily_trade_limit_per_symbol: 0,
        ..OvertradingConfig::default()
    }
}

/// A route's budget: tokens a second per user and for the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    /// Per signed-in user.
    pub user_rate: u32,
    /// For the whole process.
    pub global_rate: u32,
}

/// Smart-route starts and named option strategies.
pub const SMART_ORDERS: Budget = Budget {
    user_rate: 2,
    global_rate: 20,
};

/// Place, modify, cancel and cancel-all.
pub const ORDER_ROUTES: Budget = Budget {
    user_rate: 30,
    global_rate: 100,
};

/// The bracket route.
pub const BRACKETS: Budget = Budget {
    user_rate: 10,
    global_rate: 100,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Bucket {
    rate: Decimal,
    tokens: Decimal,
    updated: Decimal,
}

impl Bucket {
    fn full(rate: u32, now: Decimal) -> Self {
        let rate = Decimal::from(rate.max(1));
        Self {
            rate,
            tokens: rate,
            updated: now,
        }
    }

    fn refill(&mut self, now: Decimal) {
        let elapsed = (now - self.updated).max(Decimal::ZERO);
        self.tokens = (self.tokens + elapsed * self.rate).min(self.rate);
        self.updated = self.updated.max(now);
    }

    /// Spends one token, or answers the milliseconds until one is due.
    fn spend(&mut self, now: Decimal) -> Result<(), i64> {
        self.refill(now);
        if self.tokens >= Decimal::ONE {
            self.tokens -= Decimal::ONE;
            return Ok(());
        }
        let wait = (Decimal::ONE - self.tokens) / self.rate * Decimal::from(1000);
        Err(wait
            .round_dp_with_strategy(0, rust_decimal::RoundingStrategy::MidpointNearestEven)
            .try_into()
            .unwrap_or(1000))
    }

    fn give_back(&mut self) {
        self.tokens = (self.tokens + Decimal::ONE).min(self.rate);
    }
}

/// One route's buckets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteLimiter {
    budget: Budget,
    users: BTreeMap<String, Bucket>,
    global: Option<Bucket>,
}

impl RouteLimiter {
    /// Fresh buckets for `budget`.
    #[must_use]
    pub const fn new(budget: Budget) -> Self {
        Self {
            budget,
            users: BTreeMap::new(),
            global: None,
        }
    }

    /// Spends one token for `identity` at `now` (monotonic seconds).
    ///
    /// # Errors
    ///
    /// The HTTP 429 answer when the user's or the process's bucket is empty.
    pub fn check(&mut self, identity: &str, now: Decimal) -> Result<(), Response> {
        let user = self
            .users
            .entry(identity.to_owned())
            .or_insert_with(|| Bucket::full(self.budget.user_rate, now));
        let global = self
            .global
            .get_or_insert_with(|| Bucket::full(self.budget.global_rate, now));
        let user_answer = user.spend(now);
        let global_answer = global.spend(now);
        match (user_answer, global_answer) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(wait), global_answer) => {
                if global_answer.is_ok() {
                    global.give_back();
                }
                Err(refusal(wait))
            }
            (Ok(()), Err(wait)) => {
                user.give_back();
                Err(refusal(wait))
            }
        }
    }
}

fn refusal(retry_ms: i64) -> Response {
    Response::new(
        StatusCode::TOO_MANY_REQUESTS,
        json!({"status": "error", "message": "Rate limit exceeded", "retry_after_ms": retry_ms}),
    )
    .with_header("Retry-After", (retry_ms / 1000).max(1).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smart_orders_allow_two_a_second_per_user() {
        let mut limiter = RouteLimiter::new(SMART_ORDERS);
        let now = Decimal::ZERO;
        assert!(limiter.check("jwt:a", now).is_ok());
        assert!(limiter.check("jwt:a", now).is_ok());
        let refused = limiter.check("jwt:a", now).expect_err("third");
        assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(refused.message(), "Rate limit exceeded");
        assert_eq!(refused.body["retry_after_ms"], 500);
        assert_eq!(refused.headers, vec![("Retry-After", "1".to_owned())]);
        assert!(limiter.check("jwt:b", now).is_ok(), "another user");
        assert!(
            limiter.check("jwt:a", Decimal::new(5, 1)).is_ok(),
            "a token is back after half a second"
        );
    }

    #[test]
    fn smart_orders_allow_twenty_a_second_for_the_process() {
        let mut limiter = RouteLimiter::new(SMART_ORDERS);
        let now = Decimal::ZERO;
        for user in 0..10 {
            for _ in 0..2 {
                assert!(limiter.check(&format!("jwt:{user}"), now).is_ok());
            }
        }
        let refused = limiter.check("jwt:new", now).expect_err("21st");
        assert_eq!(refused.status, StatusCode::TOO_MANY_REQUESTS);
        // The refused user's own token was given back.
        assert!(limiter.check("jwt:new", Decimal::new(5, 2)).is_ok());
    }
}
