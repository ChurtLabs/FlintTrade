//! The algo-tag guard.
//!
//! Some broker API programmes require each programmatic order to carry the
//! broker-assigned algo id, and cap algo orders per exchange per second. A
//! broker that needs the tag has an [`AlgoTagConfig`]; every order through
//! it asks [`AlgoTagGuard::tag_order`], which hands back the id to stamp on
//! the order, or refuses before the broker's ceiling is crossed. A broker
//! with no configuration is refused.
//!
//! The window is one second, sliding: an order counts while less than a
//! second old. The clock is the caller's monotonic seconds, from any fixed
//! origin. This is a port of `flinttrade_engine.algo_tag_guard`.

use std::collections::BTreeMap;

use rust_decimal::Decimal;

use super::budget::within;

/// One broker's algo tagging.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlgoTagConfig {
    /// The broker-registered id to stamp on orders.
    pub algo_id: String,
    /// Algo orders allowed per exchange per second; zero or less refuses
    /// every order.
    pub max_orders_per_sec: i64,
}

/// Why an algo order was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AlgoTagRefusal {
    /// The broker has no algo-tag configuration.
    NotConfigured {
        /// The broker as given.
        broker: String,
    },
    /// The order would go over the broker's per-second ceiling on the
    /// exchange.
    RateExceeded {
        /// The broker.
        broker: String,
        /// The exchange as given.
        exchange: String,
        /// The ceiling.
        limit: i64,
    },
}

impl AlgoTagRefusal {
    /// The stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::NotConfigured { .. } => "algo_tag_not_configured",
            Self::RateExceeded { .. } => "algo_tag_rate_exceeded",
        }
    }
}

/// Per broker and exchange algo-order counts, with the id relay.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlgoTagGuard {
    configs: BTreeMap<String, AlgoTagConfig>,
    events: BTreeMap<(String, String), Vec<Decimal>>,
}

impl AlgoTagGuard {
    /// A guard for the configured brokers.
    #[must_use]
    pub fn new<I, S>(configs: I) -> Self
    where
        I: IntoIterator<Item = (S, AlgoTagConfig)>,
        S: Into<String>,
    {
        Self {
            configs: configs
                .into_iter()
                .map(|(broker, config)| (broker.into(), config))
                .collect(),
            events: BTreeMap::new(),
        }
    }

    fn recent(&self, key: &(String, String), now: Decimal) -> Vec<Decimal> {
        self.events
            .get(key)
            .map(|stamps| {
                stamps
                    .iter()
                    .copied()
                    .filter(|&stamp| within(now, stamp, Decimal::ONE))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Counts an algo order and returns the id to tag it with.
    ///
    /// # Errors
    ///
    /// [`AlgoTagRefusal`] when the broker is not configured or the order
    /// would go over its ceiling on `exchange`. A refused order is not
    /// counted.
    pub fn tag_order(
        &mut self,
        broker: &str,
        exchange: &str,
        now: Decimal,
    ) -> Result<&str, AlgoTagRefusal> {
        let Some(config) = self.configs.get(broker) else {
            return Err(AlgoTagRefusal::NotConfigured {
                broker: broker.to_owned(),
            });
        };
        let limit = config.max_orders_per_sec;
        let key = (broker.to_owned(), exchange.to_owned());
        let mut window = self.recent(&key, now);
        if i64::try_from(window.len()).unwrap_or(i64::MAX) >= limit {
            return Err(AlgoTagRefusal::RateExceeded {
                broker: broker.to_owned(),
                exchange: exchange.to_owned(),
                limit,
            });
        }
        window.push(now);
        self.events.insert(key, window);
        Ok(self
            .configs
            .get(broker)
            .map_or("", |config| config.algo_id.as_str()))
    }

    /// Algo orders in the current one-second window; older ones are dropped.
    pub fn usage(&mut self, broker: &str, exchange: &str, now: Decimal) -> usize {
        let key = (broker.to_owned(), exchange.to_owned());
        let window = self.recent(&key, now);
        let count = window.len();
        self.events.insert(key, window);
        count
    }

    /// The broker's algo id, when configured.
    #[must_use]
    pub fn algo_id_for(&self, broker: &str) -> Option<&str> {
        self.configs
            .get(broker)
            .map(|config| config.algo_id.as_str())
    }
}
