//! Live ticks for resting Practice orders, from the host's own price feed.
//!
//! A resting Practice order (a LIMIT or stop that did not fill at once) is
//! watched by FlintTrade's id for its prices (`NFO:50110`), which the desk
//! sends with the order. [`HubTicks::subscribe`] holds that instrument on a
//! broker account's feed that has a usable sign-in, so it stays subscribed
//! beside what the desk's streams want, and every quote for it reaches the
//! engine as a tick for the order's exchange and symbol.
//!
//! It refuses (and the engine then cancels the order) when:
//!
//! - the order (but one in a crypto perpetual) carries no instrument id, or one that does not read or names
//!   another exchange than the order's;
//! - no account's feed holds a sign-in it may still use;
//! - none of those brokers serves the instrument, or their connections could
//!   not hold it beside the rest.
//!
//! Only a quote with a last price and a last trade time no older than 120
//! seconds (and not in the future) counts as a tick, so a stale value held
//! from earlier never fills an order.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::crypto::EXCHANGE as CRYPTO;
use flinttrade_engine::{Engine, TickFeed};
use flinttrade_feed::model::{InstrumentId, Quote};
use tokio::sync::mpsc;

use crate::price_alerts::PriceAlerts;
use crate::prices::PriceService;
use crate::prices::hub::Clock;

/// The oldest trade, in seconds, a quote may carry and still count.
pub const TICK_MAX_AGE_SECONDS: i64 = 120;

/// How far ahead of the clock a trade time may be and still count.
const CLOCK_SKEW_SECONDS: i64 = 5;

/// The contracts each held instrument stands for: `(exchange, symbol)`.
type Watched = BTreeMap<InstrumentId, BTreeSet<(String, String)>>;

/// The engine's tick feed over the host's price hubs.
pub struct HubTicks {
    prices: Arc<PriceService>,
    watched: Mutex<Watched>,
    tap: mpsc::UnboundedSender<Quote>,
}

impl std::fmt::Debug for HubTicks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HubTicks").finish_non_exhaustive()
    }
}

impl HubTicks {
    /// A feed over `prices`, and the quotes it taps, for [`deliver`].
    #[must_use]
    pub fn new(prices: Arc<PriceService>) -> (Arc<Self>, mpsc::UnboundedReceiver<Quote>) {
        let (tap, quotes) = mpsc::unbounded_channel();
        let ticks = Arc::new(Self {
            prices,
            watched: Mutex::new(BTreeMap::new()),
            tap,
        });
        (ticks, quotes)
    }

    /// The `(exchange, symbol)` contracts `instrument` stands for.
    #[must_use]
    pub fn contracts(&self, instrument: &InstrumentId) -> Vec<(String, String)> {
        self.watched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(instrument)
            .map(|contracts| contracts.iter().cloned().collect())
            .unwrap_or_default()
    }
}

impl TickFeed for HubTicks {
    fn subscribe(&self, exchange: &str, symbol: &str, instrument: Option<&str>) -> bool {
        // The crypto exchange's prices come for whatever the account has an
        // order in ([`crate::crypto`]), with no broker's feed.
        if exchange.trim().eq_ignore_ascii_case(CRYPTO) {
            return !symbol.trim().is_empty();
        }
        let Some(instrument) = instrument.and_then(|text| text.parse::<InstrumentId>().ok()) else {
            return false;
        };
        let exchange = exchange.trim().to_uppercase();
        let symbol = symbol.trim().to_uppercase();
        if exchange.is_empty() || symbol.is_empty() || instrument.exchange().code() != exchange {
            return false;
        }
        let hubs: Vec<_> = self
            .prices
            .hubs()
            .into_iter()
            .filter(|(_, hub)| hub.has_credential())
            .collect();
        if hubs.is_empty() {
            return false;
        }
        // Known before the hold, so its first quote finds its contract.
        self.watched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(instrument.clone())
            .or_default()
            .insert((exchange, symbol));
        // The first account whose broker serves it: a crypto account gives
        // no share's price.
        hubs.iter()
            .any(|(_, hub)| hub.hold(instrument.clone(), self.tap.clone()).is_ok())
    }
}

/// The tick a quote gives, as of `now`: its last price and trade time when
/// that time is no older than [`TICK_MAX_AGE_SECONDS`] and not ahead.
#[must_use]
pub fn tick_of(quote: &Quote, now: IstDateTime) -> Option<(flinttrade_core::Decimal, IstDateTime)> {
    let price = quote
        .last_price
        .filter(|price| price.is_sign_positive() && !price.is_zero())?;
    let at = quote.last_traded_at?;
    let age = now.as_offset() - at.as_offset();
    let fresh = age <= time::Duration::seconds(TICK_MAX_AGE_SECONDS)
        && age >= -time::Duration::seconds(CLOCK_SKEW_SECONDS);
    fresh.then_some((price, at))
}

/// Hands every tapped quote to `engine` as ticks, and to `alerts`, until the feed is gone.
/// It blocks, so it runs on a thread of its own: an order route may hold
/// the engine for as long as an emergency call takes.
pub fn deliver(
    engine: &Engine,
    alerts: &PriceAlerts,
    ticks: &HubTicks,
    clock: &dyn Clock,
    mut quotes: mpsc::UnboundedReceiver<Quote>,
) {
    while let Some(quote) = quotes.blocking_recv() {
        if let Some(greeks) = quote.greeks {
            for (exchange, symbol) in ticks.contracts(&quote.instrument) {
                engine.on_delta(&exchange, &symbol, greeks.delta);
            }
        }
        let Some((price, at)) = tick_of(&quote, clock.now()) else {
            continue;
        };
        for (exchange, symbol) in ticks.contracts(&quote.instrument) {
            alerts.saw(&exchange, &symbol, price, at);
            let _ = engine.on_tick(&exchange, &symbol, price, at);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr as _;

    use flinttrade_core::Decimal;
    use time::macros::{date, time};

    use super::*;

    fn quote(price: Option<&str>, at: Option<IstDateTime>) -> Quote {
        Quote {
            instrument: "NFO:50110".parse().expect("id"),
            detail: None,
            last_price: price.map(|p| Decimal::from_str(p).expect("price")),
            last_quantity: None,
            last_traded_at: at,
            previous_close: None,
            volume: None,
            open_interest: None,
            greeks: None,
            depth: Vec::new(),
        }
    }

    #[test]
    fn only_a_recent_positive_trade_counts_as_a_tick() {
        let now = IstDateTime::new(date!(2026 - 12 - 22), time!(10:30));
        let at = |t| IstDateTime::new(date!(2026 - 12 - 22), t);
        assert_eq!(
            tick_of(&quote(Some("101.5"), Some(at(time!(10:28)))), now),
            Some((Decimal::from_str("101.5").expect("d"), at(time!(10:28))))
        );
        assert!(tick_of(&quote(Some("101.5"), Some(at(time!(10:28:00)))), now).is_some());
        assert!(tick_of(&quote(Some("101.5"), Some(at(time!(10:27:59)))), now).is_none());
        assert!(tick_of(&quote(Some("101.5"), Some(at(time!(10:31)))), now).is_none());
        assert!(tick_of(&quote(Some("101.5"), None), now).is_none());
        assert!(tick_of(&quote(None, Some(now)), now).is_none());
        assert!(tick_of(&quote(Some("0"), Some(now)), now).is_none());
        assert!(tick_of(&quote(Some("-1"), Some(now)), now).is_none());
    }
}

#[cfg(test)]
mod subscribe_tests {
    use std::sync::Arc;

    use flinttrade_engine::TickFeed as _;

    use super::HubTicks;
    use crate::link::{FlaskLink, LinkSecret};
    use crate::prices::hub::SystemClock;
    use crate::prices::upstox::{UpstoxConnector, UpstoxFeed};
    use crate::prices::{PriceService, ServiceConfig};

    #[test]
    fn an_order_without_a_matching_instrument_or_a_signed_in_feed_is_refused() {
        let prices = PriceService::new(
            Arc::new(FlaskLink::new(
                "127.0.0.1:9".parse().expect("addr"),
                LinkSecret::generate().expect("secret"),
            )),
            UpstoxFeed::only(Arc::new(UpstoxConnector::default())),
            Arc::new(SystemClock),
            ServiceConfig::default(),
        );
        let (ticks, _quotes) = HubTicks::new(prices);
        assert!(!ticks.subscribe("NFO", "NIFTY29DEC2625950CE", None));
        assert!(!ticks.subscribe("NFO", "NIFTY29DEC2625950CE", Some("not an id")));
        assert!(
            !ticks.subscribe("NSE", "RELIANCE", Some("NFO:50110")),
            "another exchange"
        );
        assert!(!ticks.subscribe("NFO", "", Some("NFO:50110")));
        // No account's feed is signed in: nothing can be watched.
        assert!(!ticks.subscribe("NFO", "NIFTY29DEC2625950CE", Some("NFO:50110")));
    }
}
