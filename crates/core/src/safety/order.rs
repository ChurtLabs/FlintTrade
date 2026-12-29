//! L1: the order's own fields.
//!
//! In order, the first failure refusing: the exchange takes orders; the
//! market is open for this contract (when hours are checked), and takes a
//! market order now if this is one; the symbol is not blank; the quantity is
//! a positive whole number inside the exchange's single-order limit, and so
//! is an advanced order's second-leg quantity; the validity, when given, is
//! one the adapters know; and a LIMIT or SL price passes the price guard
//! ([`PriceGuard`]).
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
use crate::codes::Side;
use crate::schedule::pytext::parse_int;
use crate::session::{self, Contract, Instrument, OrderEntry, Reason, SessionDecision, Venue};

/// The price guard's width, in percent of the reference price.
pub const DEFAULT_PRICE_DEVIATION_PCT: f64 = 5.0;

/// The price guard is never narrower than this many rupees, so a cheap
/// option can still be priced through its spread.
pub const PRICE_GUARD_FLOOR_INR: Decimal = Decimal::TWO;

/// Which limit prices the guard refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PriceGuard {
    /// Only the side that fills badly: a buy too far above its reference, or
    /// a sell too far below it, by the percentage or
    /// [`PRICE_GUARD_FLOOR_INR`], whichever is larger. A LIMIT is measured
    /// from the last traded price and an SL from its trigger. An SL that
    /// strictly reduces a position is not guarded: the exchange's own gap
    /// between trigger and limit still holds it, and a protective stop needs
    /// that room to fill.
    BadSide,
    /// The percentage on either side of the last traded price, whatever the
    /// order's side: the Python engine's rule, which its shadow compares.
    EitherSide,
}

/// The worst limit price the guard allows on `side`, `pct` percent or
/// [`PRICE_GUARD_FLOOR_INR`] from `reference`. `None` past the decimal range.
#[must_use]
pub fn worst_price(side: Side, reference: Decimal, pct: Decimal) -> Option<Decimal> {
    let width = reference
        .checked_mul(pct)?
        .checked_div(Decimal::ONE_HUNDRED)?
        .max(PRICE_GUARD_FLOOR_INR);
    match side {
        Side::Buy => reference.checked_add(width),
        Side::Sell => reference.checked_sub(width),
    }
}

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
    /// The price guard's width, in percent of the reference price.
    pub price_deviation_pct: f64,
    /// Which side of the reference the guard refuses.
    pub price_guard: PriceGuard,
    /// How far past it a price may be in rupees whatever the percentage.
    pub price_guard_inr: Decimal,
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
            price_guard: PriceGuard::BadSide,
            price_guard_inr: PRICE_GUARD_FLOOR_INR,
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

/// Whether the guard on the bad side lets `price` through. A percentage no
/// decimal holds is compared as the band compares it, without the floor.
fn within_bad_side(
    side: Side,
    (limit_pct, floor): (f64, Decimal),
    price: Decimal,
    reference: Decimal,
) -> bool {
    let past = match side {
        Side::Buy => price - reference,
        Side::Sell => reference - price,
    };
    past <= floor || ratio::compare_pct(past, reference, limit_pct) != Some(Ordering::Greater)
}

/// The price an order's limit is guarded from, and the side it may not pass;
/// `None` for an order the guard does not read.
fn guarded_from(
    order: &OrderFields<'_>,
    ltp: Option<Decimal>,
    guard: PriceGuard,
    risk_increasing: bool,
) -> Option<(Decimal, Option<Side>)> {
    let positive = |price: Option<Decimal>| price.filter(|price| *price > Decimal::ZERO);
    if guard == PriceGuard::EitherSide {
        return positive(ltp).map(|ltp| (ltp, None));
    }
    // Anything but SELL is read as a BUY, as the position layer reads it.
    let side = if order.action.trim().eq_ignore_ascii_case("SELL") {
        Side::Sell
    } else {
        Side::Buy
    };
    let reference = if order.price_type == "SL" {
        if !risk_increasing {
            return None;
        }
        let trigger = order
            .trigger_price
            .and_then(parse_float)
            .and_then(ratio::decimal_of);
        positive(trigger).or_else(|| positive(ltp))
    } else {
        positive(ltp)
    };
    reference.map(|reference| (reference, Some(side)))
}

fn price_band(
    (limit_pct, floor): (f64, Decimal),
    price: &str,
    ltp: Decimal,
    side: Option<Side>,
) -> Result<Option<Refusal>, InputError> {
    let price = parse_float(price).ok_or(InputError::PriceNotNumber)?;
    // NaN and anything not above zero are not banded, as in the Python.
    if price.is_nan() || price <= 0.0 {
        return Ok(None);
    }
    let Some(price) = ratio::decimal_of(price) else {
        return Ok(Some(Refusal::PriceUnbounded { ltp, limit_pct }));
    };
    if side.is_some_and(|side| within_bad_side(side, (limit_pct, floor), price, ltp)) {
        return Ok(None);
    }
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

/// L1's verdict on an order. `ltp` guards LIMIT prices when it is above
/// zero ([`PriceGuard`] says how, and what an SL is measured from).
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
        && let Some((reference, side)) =
            guarded_from(order, ltp, limits.price_guard, market.risk_increasing)
        && let Some(refusal) = price_band(
            (limits.price_deviation_pct, limits.price_guard_inr),
            order.price,
            reference,
            side,
        )?
    {
        return fail(refusal);
    }

    Ok(LayerResult::pass(super::Layer::Order))
}
