//! Rate limits and the body limit.
//!
//! Each limit is a token bucket per key (a peer address or a device). The
//! number of keys is capped, and the oldest key is dropped when a new one
//! would pass the cap, so a flood of addresses cannot grow memory without
//! end. The limits are as strict as the engine's or stricter: the engine
//! allows 50 requests a second per address and 10 order writes a second
//! per user.

use std::collections::HashMap;
use std::hash::Hash;
use std::time::Instant;

/// The most bytes of a request body the gateway reads: 1 MiB.
pub const BODY_LIMIT: usize = 1 << 20;
/// The most bytes of a pairing request.
pub const PAIR_BODY_LIMIT: usize = 4 << 10;

/// How fast one key may go.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rate {
    /// Requests that may come at once.
    pub burst: f64,
    /// Requests a second, on average.
    pub per_second: f64,
}

/// Each paired device: 20 requests a second, 40 at once.
pub const DEVICE_REQUESTS: Rate = Rate {
    burst: 40.0,
    per_second: 20.0,
};
/// Each paired device's writes: 10 a second, as the engine's order limit.
pub const DEVICE_WRITES: Rate = Rate {
    burst: 10.0,
    per_second: 10.0,
};
/// Each peer address, before a device is known (no credential, a wrong one,
/// or pairing): 10 a minute.
pub const UNPAIRED: Rate = Rate {
    burst: 10.0,
    per_second: 10.0 / 60.0,
};
/// Pairing answers per peer address: 5 a minute, besides the 5 answers
/// each code takes.
pub const PAIRING: Rate = Rate {
    burst: 5.0,
    per_second: 5.0 / 60.0,
};

const KEY_CAP: usize = 4096;

#[derive(Debug, Clone, Copy)]
struct Bucket {
    tokens: f64,
    at: Instant,
}

/// Token buckets for one rate, by key.
#[derive(Debug)]
pub struct Buckets<K> {
    rate: Rate,
    buckets: HashMap<K, Bucket>,
}

impl<K: Eq + Hash + Clone> Buckets<K> {
    /// Empty buckets at `rate`.
    #[must_use]
    pub fn new(rate: Rate) -> Self {
        Self {
            rate,
            buckets: HashMap::new(),
        }
    }

    /// Takes one request for `key` at `now`; `false` when over the limit.
    pub fn take(&mut self, key: &K, now: Instant) -> bool {
        if !self.buckets.contains_key(key) && self.buckets.len() >= KEY_CAP {
            self.drop_oldest();
        }
        let rate = self.rate;
        let bucket = self.buckets.entry(key.clone()).or_insert(Bucket {
            tokens: rate.burst,
            at: now,
        });
        let elapsed = now.saturating_duration_since(bucket.at).as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * rate.per_second).min(rate.burst);
        bucket.at = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    fn drop_oldest(&mut self) {
        if let Some(oldest) = self
            .buckets
            .iter()
            .min_by_key(|(_, bucket)| bucket.at)
            .map(|(key, _)| key.clone())
        {
            self.buckets.remove(&oldest);
        }
    }

    /// How many keys are held; for tests.
    #[must_use]
    pub fn len(&self) -> usize {
        self.buckets.len()
    }

    /// Whether no key is held.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.buckets.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_bucket_allows_its_burst_then_refills() {
        let mut buckets = Buckets::new(PAIRING);
        let start = Instant::now();
        for _ in 0..5 {
            assert!(buckets.take(&"a", start));
        }
        assert!(!buckets.take(&"a", start));
        // Another key has its own bucket.
        assert!(buckets.take(&"b", start));
        // One answer comes back every 12 seconds.
        assert!(!buckets.take(&"a", start + Duration::from_secs(11)));
        assert!(buckets.take(&"a", start + Duration::from_secs(24)));
    }

    #[test]
    fn device_writes_match_the_engine_order_limit() {
        let mut buckets = Buckets::new(DEVICE_WRITES);
        let start = Instant::now();
        let allowed = (0..20).filter(|_| buckets.take(&1, start)).count();
        assert_eq!(allowed, 10);
    }

    #[test]
    fn keys_are_capped() {
        let mut buckets = Buckets::new(UNPAIRED);
        let start = Instant::now();
        for n in 0..(KEY_CAP + 10) {
            buckets.take(&n, start + Duration::from_millis(n as u64));
        }
        assert_eq!(buckets.len(), KEY_CAP);
    }
}
