//! L1: the order's own fields.
//!
//! In order, the first failure refusing: the exchange takes orders; the
//! market is open for this contract (when hours are checked), and takes a
//! market order now if this is one; the symbol is not blank; the quantity is
//! a positive whole number inside the exchange's single-order limit, and so
//! is an advanced order's second-leg quantity; the validity, when given, is
//! one the adapters know; and a LIMIT or SL price lies inside the band
//! around the last traded price.
//!
//! The exchange's own tick, lot, freeze and price-band rules are
//! [`crate::orders`]; this layer is the engine's coarser guard in front of
//! a broker.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use rust_decimal::Decimal;
use time::Time;

use super::{InputError, LayerResult, MarketContext, MarketHours, OrderFields, Refusal, ratio};
use crate::brokers::reads::pyvalue::{is_blank, parse_float};
use crate::schedule::pytext::parse_int;
use crate::session::{self, Contract, Instrument, OrderEntry, Reason, SessionDecision, Venue};

/// The engine's price band: 5 % either side of the LTP.
pub const DEFAULT_PRICE_DEVIATION_PCT: f64 = 5.0;

/// The limit for an exchange the quantity table does not list.
pub const FALLBACK_QTY_LIMIT: i64 = 50_000;

/// Exchanges that take orders. The index segments are quote-only.
pub const TRADEABLE_EXCHANGES: [&str; 10] = [
    "NSE", "BSE", "NFO", "BFO", "MCX", "CDS", "BCD", "NCDEX", "NCO", "DELTA",
];

/// Validities an order may carry; the adapters enforce which exchange takes
/// which.
pub const ALLOWED_VALIDITIES: [&str; 5] = ["DAY", "EOS", "GTC", "GTD", "IOC"];

/// L1's settings.
#[derive(Debug, Clone, PartialEq)]
pub struct Limits {
    /// The band around the LTP, in percent of the LTP.
    pub price_deviation_pct: f64,
    /// Single-order quantity limits by exchange code. An empty map means the
    /// engine's defaults, as in the Python.
    pub qty_limits: BTreeMap<String, i64>,
    /// Whether the market hours are checked.
    pub check_market_hours: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            price_deviation_pct: DEFAULT_PRICE_DEVIATION_PCT,
            qty_limits: super::default_qty_limits(),
            check_market_hours: true,
        }
    }
}

impl Limits {
    /// The single-order limit for `exchange`.
    #[must_use]
    pub fn qty_limit(&self, exchange: &str) -> i64 {
        let limit = if self.qty_limits.is_empty() {
            super::DEFAULT_QTY_LIMITS
                .iter()
                .find(|(code, _)| *code == exchange)
                .map(|&(_, limit)| limit)
        } else {
            self.qty_limits.get(exchange).copied()
        };
        limit.unwrap_or(FALLBACK_QTY_LIMIT)
    }
}

fn instrument<'a>(order: &OrderFields<'a>, market: &MarketContext<'a>) -> Instrument<'a> {
    Instrument {
        symbol: Some(order.symbol),
        contract: Contract::from_canonical_symbol(Some(order.symbol)),
        expiry_calendar: market.expiry_calendar,
        risk_increasing: market.risk_increasing,
        pre_open: false,
    }
}

fn admission(
    venue: Option<Venue>,
    market: &MarketContext<'_>,
    instrument: &Instrument<'_>,
) -> SessionDecision {
    venue.map_or(SessionDecision::UNKNOWN_EXCHANGE, |venue| {
        session::admit_session(market.calendar, venue, market.at, instrument)
    })
}

fn hours(exchange: &str, venue: Option<Venue>, decision: &SessionDecision) -> MarketHours {
    match decision.reason {
        Reason::UnknownExpiry => return MarketHours::UnknownExpiry,
        reason @ (Reason::Weekend | Reason::Holiday) => return MarketHours::ClosedToday(reason),
        _ => {}
    }
    let (Some(close), Some(venue)) = (decision.order_close, venue) else {
        return MarketHours::Unknown;
    };
    let specials = session::builtin_special_sessions();
    let Some((open, _)) = session::market_hours(&specials, venue, close.date()) else {
        return MarketHours::Unknown;
    };
    let minute = |t: Time| Time::from_hms(t.hour(), t.minute(), 0).unwrap_or(t);
    MarketHours::Window {
        open: minute(open),
        close: minute(close.time()),
        cash_auctions: decision.phase.is_some() && matches!(exchange, "NSE" | "BSE"),
    }
}

fn closed(exchange: &str, market: &MarketContext<'_>, hours: MarketHours) -> Refusal {
    let at = market.at.time();
    Refusal::MarketClosed {
        exchange: exchange.to_owned(),
        at: Time::from_hms(at.hour(), at.minute(), 0).unwrap_or(at),
        hours,
    }
}

/// Whether the venue takes a new order, as the session rules' admission
/// answers it: never for a venue they do not know.
fn accepts(venue: Option<Venue>, market: &MarketContext<'_>, instrument: &Instrument<'_>) -> bool {
    venue
        .is_some_and(|venue| session::is_market_open(market.calendar, venue, market.at, instrument))
}

fn quantity_refusal(
    quantity: i128,
    exchange: &str,
    limit: i64,
    second_leg: bool,
) -> Option<Refusal> {
    if quantity <= 0 {
        return Some(if second_leg {
            Refusal::SecondLegNotPositive { quantity }
        } else {
            Refusal::QuantityNotPositive { quantity }
        });
    }
    (quantity > i128::from(limit)).then(|| {
        let exchange = exchange.to_owned();
        if second_leg {
            Refusal::SecondLegAboveLimit {
                quantity,
                exchange,
                limit,
            }
        } else {
            Refusal::QuantityAboveLimit {
                quantity,
                exchange,
                limit,
            }
        }
    })
}

fn price_band(limit_pct: f64, price: &str, ltp: Decimal) -> Result<Option<Refusal>, InputError> {
    let price = parse_float(price).ok_or(InputError::PriceNotNumber)?;
    // NaN and anything not above zero are not banded, as in the Python.
    if price.is_nan() || price <= 0.0 {
        return Ok(None);
    }
    let Some(price) = ratio::decimal_of(price) else {
        return Ok(Some(Refusal::PriceUnbounded { ltp, limit_pct }));
    };
    let distance = (price - ltp).abs();
    Ok(
        (ratio::compare_pct(distance, ltp, limit_pct) == Some(Ordering::Greater)).then(|| {
            Refusal::PriceOutsideBand {
                price,
                ltp,
                deviation_pct: ratio::pct(distance, ltp),
                limit_pct,
            }
        }),
    )
}

/// L1's verdict on an order. `ltp` bands LIMIT and SL prices when it is
/// above zero.
///
/// # Errors
///
/// [`InputError`] where the Python's `int()` of the quantity or `float()` of
/// a banded price raises; the checks before it have passed by then.
pub fn check(
    limits: &Limits,
    order: &OrderFields<'_>,
    ltp: Option<Decimal>,
    market: &MarketContext<'_>,
) -> Result<LayerResult, InputError> {
    let fail = |refusal| Ok(LayerResult::fail(refusal));
    let exchange = order.exchange;
    if !TRADEABLE_EXCHANGES.contains(&exchange) {
        return fail(Refusal::ExchangeNotTradeable {
            exchange: exchange.to_owned(),
        });
    }

    if limits.check_market_hours {
        let venue = Venue::from_code(exchange).ok();
        let instrument = instrument(order, market);
        if !accepts(venue, market, &instrument) {
            let decision = admission(venue, market, &instrument);
            return fail(closed(exchange, market, hours(exchange, venue, &decision)));
        }
        let market_order = matches!(order.price_type.to_uppercase().as_str(), "MARKET" | "SL-M");
        if market_order
            && admission(venue, market, &instrument).order_entry == OrderEntry::LimitOnly
        {
            return fail(Refusal::LimitOrdersOnly {
                exchange: exchange.to_owned(),
            });
        }
    }

    if is_blank(order.symbol) {
        return fail(Refusal::SymbolEmpty);
    }

    let limit = limits.qty_limit(exchange);
    let quantity = parse_int(order.quantity).ok_or(InputError::QuantityNotInteger)?;
    if let Some(refusal) = quantity_refusal(quantity, exchange, limit, false) {
        return fail(refusal);
    }
    if let Some(text) = order.quantity1 {
        let Some(quantity) = parse_int(text) else {
            return fail(Refusal::SecondLegNotInteger);
        };
        if let Some(refusal) = quantity_refusal(quantity, exchange, limit, true) {
            return fail(refusal);
        }
    }

    if let Some(validity) = order.validity
        && !ALLOWED_VALIDITIES.contains(&validity.to_uppercase().as_str())
    {
        return fail(Refusal::ValidityUnknown {
            validity: validity.to_owned(),
        });
    }

    if matches!(order.price_type, "LIMIT" | "SL")
        && let Some(ltp) = ltp.filter(|ltp| *ltp > Decimal::ZERO)
        && let Some(refusal) = price_band(limits.price_deviation_pct, order.price, ltp)?
    {
        return fail(refusal);
    }

    Ok(LayerResult::pass(super::Layer::Order))
}
