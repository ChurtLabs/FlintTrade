//! What each broker charges for an order, and Delta Exchange's fees.
//!
//! One table, `broker_charges.json`, holds each broker's published prices
//! with the page they are from and the day it was read. They are the
//! broker's own prices, not the state's or the exchange's
//! ([`super::charges`]), and a broker can give a client another price, so a
//! caller may pass the user's own [`Fee`] instead.
//!
//! A price a broker does not publish is `None`: unknown, never free. Prices
//! before the day a page was read are not known either; a backtest gets
//! today's price and [`BrokerRate::read_on`] says so.

use std::sync::OnceLock;

use serde::Deserialize;
use time::Date;

use super::charges::{
    ChargeBreakdown, ChargeExchange, Component, RateSide, Segment, calculate_leg, classify_fill,
    lookup_rate,
};
use super::{OrderError, parse_date, round_paise, rule_files};
use crate::Decimal;
use crate::codes::{Product, Side};

const TABLE_NAME: &str = "broker_charges.json";

crate::codes::codes! {
    /// What a broker prices apart.
    BrokerSegment, "brokerage segment" {
        /// Shares bought for delivery.
        Delivery => "delivery",
        /// Shares bought and sold the same day.
        Intraday => "intraday",
        /// Shares bought with the broker's money (MTF).
        Mtf => "mtf",
        /// Index and stock futures.
        EquityFutures => "equity_futures",
        /// Index and stock options.
        EquityOptions => "equity_options",
        /// Currency futures.
        CurrencyFutures => "currency_futures",
        /// Currency options.
        CurrencyOptions => "currency_options",
        /// Commodity futures.
        CommodityFutures => "commodity_futures",
        /// Commodity options.
        CommodityOptions => "commodity_options",
    }
}

impl BrokerSegment {
    /// The broker's segment for a statutory [`Segment`] and a product code.
    /// `None` for [`Segment::Any`].
    #[must_use]
    pub fn of(segment: Segment, product: &str) -> Option<Self> {
        Some(match segment {
            Segment::Any => return None,
            Segment::EquityDelivery | Segment::EquityFundDelivery | Segment::OtherFundDelivery => {
                if product.trim().eq_ignore_ascii_case(Product::Mtf.code()) {
                    Self::Mtf
                } else {
                    Self::Delivery
                }
            }
            Segment::EquityIntraday | Segment::OtherFundIntraday => Self::Intraday,
            Segment::EquityFutures => Self::EquityFutures,
            Segment::EquityOptions
            | Segment::SensexOptions
            | Segment::BankexOptions
            | Segment::Sensex50Options => Self::EquityOptions,
            Segment::CurrencyFutures => Self::CurrencyFutures,
            Segment::CurrencyOptions => Self::CurrencyOptions,
            Segment::CommodityFutures => Self::CommodityFutures,
            Segment::CommodityOptions => Self::CommodityOptions,
        })
    }
}

crate::codes::codes! {
    /// How an order reaches the broker. An order FlintTrade sends is
    /// [`Channel::Api`].
    Channel, "order channel" {
        /// The broker's own app or website.
        App => "app",
        /// The broker's API.
        Api => "api",
    }
}

crate::codes::codes! {
    /// A broker's charge that is not brokerage.
    Extra, "broker charge" {
        /// Selling a share out of the demat account, once per share per day.
        DematSale => "demat_sale",
        /// The broker closing an intraday position itself, per order.
        AutoSquareOff => "auto_square_off",
    }
}

crate::codes::codes! {
    /// Which side of a crypto trade an order was.
    Liquidity, "liquidity" {
        /// It filled against an order already in the book.
        Taker => "taker",
        /// It waited in the book.
        Maker => "maker",
    }
}

/// A price for one executed order, before GST.
///
/// The lower of [`Self::flat`] and [`Self::pct`] of the order's value where
/// both are given, never below [`Self::minimum`], plus [`Self::per_lot`] for
/// each lot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Fee {
    /// Rupees an order.
    pub flat: Option<Decimal>,
    /// A percentage of the order's value.
    pub pct: Option<Decimal>,
    /// The least charged, in rupees.
    pub minimum: Option<Decimal>,
    /// Rupees a lot.
    pub per_lot: Option<Decimal>,
}

impl Fee {
    /// A flat price an order.
    #[must_use]
    pub const fn flat(rupees: Decimal) -> Self {
        Self {
            flat: Some(rupees),
            pct: None,
            minimum: None,
            per_lot: None,
        }
    }

    /// The brokerage on one order of `value` rupees and `lots` lots, to the
    /// paisa.
    ///
    /// # Errors
    ///
    /// [`OrderError::Overflow`] for amounts too large for the maths.
    pub fn amount(&self, value: Decimal, lots: u64) -> Result<Decimal, OrderError> {
        let share = self.pct.map(|pct| pct_of(value, pct)).transpose()?;
        let order = match (self.flat, share) {
            (Some(flat), Some(share)) => flat.min(share),
            (one, other) => one.or(other).unwrap_or(Decimal::ZERO),
        };
        let lots = self
            .per_lot
            .unwrap_or(Decimal::ZERO)
            .checked_mul(Decimal::from(lots))
            .ok_or(OrderError::Overflow)?;
        let total = order.checked_add(lots).ok_or(OrderError::Overflow)?;
        Ok(round_paise(
            total.max(self.minimum.unwrap_or(Decimal::ZERO)),
        ))
    }
}

/// One published price.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokerRate {
    /// Broker key, such as `zerodha`.
    pub broker: String,
    /// The broker's plan.
    pub plan: String,
    /// What it covers.
    pub segments: Vec<BrokerSegment>,
    /// Orders through this channel only, or `None` for both.
    pub channel: Option<Channel>,
    /// The price.
    pub fee: Fee,
    /// The page it is from.
    pub source: String,
    /// The day the page was read.
    pub read_on: Date,
    /// What the user should know about it, or empty.
    pub note: String,
}

#[derive(Debug, Clone)]
struct ExtraRate {
    broker: String,
    plan: String,
    kind: Extra,
    amount: Decimal,
    includes_gst: bool,
}

#[derive(Debug, Clone)]
pub(super) struct DeltaRates {
    pub(super) futures_taker: Decimal,
    futures_maker: Decimal,
    pub(super) options: Decimal,
    pub(super) option_cap: Decimal,
    pub(super) gst: Decimal,
}

#[derive(Debug, Clone)]
pub(super) struct Table {
    rates: Vec<BrokerRate>,
    extras: Vec<ExtraRate>,
    delta: DeltaRates,
}

#[derive(Deserialize)]
struct RawTable {
    brokerage: Vec<RawRate>,
    extras: Vec<RawExtra>,
    delta: RawDelta,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRate {
    broker: String,
    plan: String,
    segments: Vec<String>,
    channel: String,
    flat_inr: Option<Decimal>,
    pct: Option<Decimal>,
    min_inr: Option<Decimal>,
    per_lot_inr: Option<Decimal>,
    source: String,
    read_on: String,
    note: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawExtra {
    broker: String,
    plan: String,
    kind: String,
    amount_inr: Decimal,
    includes_gst: bool,
    #[allow(dead_code)]
    source: String,
    #[allow(dead_code)]
    read_on: String,
    #[allow(dead_code)]
    note: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDelta {
    #[allow(dead_code)]
    source: String,
    #[allow(dead_code)]
    read_on: String,
    futures_taker_pct: Decimal,
    futures_maker_pct: Decimal,
    options_pct: Decimal,
    option_fee_cap_pct_of_premium: Decimal,
    gst_pct: Decimal,
    #[allow(dead_code)]
    note: String,
}

fn invalid(detail: String) -> OrderError {
    OrderError::TableInvalid {
        table: TABLE_NAME,
        detail,
    }
}

fn parse_rate(raw: RawRate) -> Result<BrokerRate, OrderError> {
    let bad = |what: &str| invalid(format!("{} {}: {what}", raw.broker, raw.plan));
    let fee = Fee {
        flat: raw.flat_inr,
        pct: raw.pct,
        minimum: raw.min_inr,
        per_lot: raw.per_lot_inr,
    };
    if fee.flat.is_none() && fee.pct.is_none() && fee.per_lot.is_none() {
        return Err(bad("no price"));
    }
    if [fee.flat, fee.pct, fee.minimum, fee.per_lot]
        .iter()
        .flatten()
        .any(Decimal::is_sign_negative)
    {
        return Err(bad("a price below zero"));
    }
    if !raw.source.starts_with("https://") {
        return Err(bad("no page"));
    }
    Ok(BrokerRate {
        segments: raw
            .segments
            .iter()
            .map(|code| BrokerSegment::from_code(code).map_err(|_| bad(code)))
            .collect::<Result<_, _>>()?,
        channel: match raw.channel.as_str() {
            "any" => None,
            code => Some(Channel::from_code(code).map_err(|_| bad(code))?),
        },
        read_on: parse_date(&raw.read_on).ok_or_else(|| bad("read_on"))?,
        fee,
        broker: raw.broker,
        plan: raw.plan,
        source: raw.source,
        note: raw.note,
    })
}

pub(super) fn parse_table(json: &str) -> Result<Table, OrderError> {
    let raw: RawTable = serde_json::from_str(json).map_err(|error| invalid(error.to_string()))?;
    Ok(Table {
        rates: raw
            .brokerage
            .into_iter()
            .map(parse_rate)
            .collect::<Result<_, _>>()?,
        extras: raw
            .extras
            .into_iter()
            .map(|row| {
                Ok(ExtraRate {
                    kind: Extra::from_code(&row.kind).map_err(|_| invalid(row.kind.clone()))?,
                    broker: row.broker,
                    plan: row.plan,
                    amount: row.amount_inr,
                    includes_gst: row.includes_gst,
                })
            })
            .collect::<Result<_, OrderError>>()?,
        delta: DeltaRates {
            futures_taker: raw.delta.futures_taker_pct,
            futures_maker: raw.delta.futures_maker_pct,
            options: raw.delta.options_pct,
            option_cap: raw.delta.option_fee_cap_pct_of_premium,
            gst: raw.delta.gst_pct,
        },
    })
}

static TABLE: OnceLock<Result<Table, OrderError>> = OnceLock::new();

fn table() -> Result<&'static Table, OrderError> {
    TABLE
        .get_or_init(|| parse_table(rule_files::text(TABLE_NAME)))
        .as_ref()
        .map_err(Clone::clone)
}

fn pct_of(value: Decimal, pct: Decimal) -> Result<Decimal, OrderError> {
    value
        .checked_mul(pct)
        .and_then(|product| product.checked_div(Decimal::ONE_HUNDRED))
        .ok_or(OrderError::Overflow)
}

/// Every published price, in table order.
///
/// # Errors
///
/// [`OrderError::TableInvalid`] if the table did not parse.
pub fn broker_rates() -> Result<&'static [BrokerRate], OrderError> {
    Ok(&table()?.rates)
}

/// A broker's plans, its standard one first; empty for a broker with no
/// prices here.
///
/// # Errors
///
/// As [`broker_rates`].
pub fn plans(broker: &str) -> Result<Vec<&'static str>, OrderError> {
    let mut found: Vec<&'static str> = Vec::new();
    for row in broker_rates()?.iter().filter(|row| row.broker == broker) {
        if !found.contains(&row.plan.as_str()) {
            found.push(&row.plan);
        }
    }
    Ok(found)
}

/// The price of an order in `segment`: the channel's own where the broker
/// gives one, else the price for every order. `plan` is the standard one
/// when not given. `None` when the broker does not publish it.
///
/// # Errors
///
/// As [`broker_rates`].
pub fn broker_rate(
    broker: &str,
    plan: Option<&str>,
    segment: BrokerSegment,
    channel: Channel,
) -> Result<Option<&'static BrokerRate>, OrderError> {
    let Some(plan) = plan.or(plans(broker)?.first().copied()) else {
        return Ok(None);
    };
    Ok(broker_rates()?
        .iter()
        .filter(|row| row.broker == broker && row.plan == plan)
        .filter(|row| row.segments.contains(&segment))
        .filter(|row| row.channel.is_none_or(|only| only == channel))
        .max_by_key(|row| row.channel.is_some()))
}

/// The brokerage on one order of `value` rupees and `lots` lots, before GST;
/// `None` when the broker does not publish a price for it.
///
/// # Errors
///
/// As [`broker_rate`] and [`Fee::amount`].
pub fn brokerage(
    broker: &str,
    plan: Option<&str>,
    segment: BrokerSegment,
    channel: Channel,
    value: Decimal,
    lots: u64,
) -> Result<Option<Decimal>, OrderError> {
    broker_rate(broker, plan, segment, channel)?
        .map(|row| row.fee.amount(value, lots))
        .transpose()
}

/// A broker's charge that is not brokerage, with GST; `None` when it does
/// not publish one.
///
/// # Errors
///
/// As [`broker_rates`], and [`OrderError::MissingRate`] when the charges
/// table has no GST rate.
pub fn extra_charge(
    broker: &str,
    plan: Option<&str>,
    kind: Extra,
    on: Date,
) -> Result<Option<Decimal>, OrderError> {
    let Some(plan) = plan.or(plans(broker)?.first().copied()) else {
        return Ok(None);
    };
    let Some(row) = table()?
        .extras
        .iter()
        .find(|row| row.broker == broker && row.plan == plan && row.kind == kind)
    else {
        return Ok(None);
    };
    if row.includes_gst {
        return Ok(Some(round_paise(row.amount)));
    }
    with_gst(row.amount, on).map(Some)
}

/// `amount` and its GST on `on`, to the paisa.
pub(crate) fn with_gst(amount: Decimal, on: Date) -> Result<Decimal, OrderError> {
    let gst = lookup_rate(
        ChargeExchange::Any,
        Segment::Any,
        Component::Gst,
        RateSide::Both,
        on,
    )?
    .ok_or(OrderError::MissingRate {
        component: Component::Gst.code(),
        segment: Segment::Any.code().to_owned(),
    })?
    .rate;
    let tax = amount.checked_mul(gst).ok_or(OrderError::Overflow)?;
    let whole = amount.checked_add(tax).ok_or(OrderError::Overflow)?;
    Ok(round_paise(whole))
}

/// What an order will cost, before it is sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Estimate {
    /// Every charge. The brokerage is zero when it is not known.
    pub charges: ChargeBreakdown,
    /// Whether the broker's price is known. When it is not, the total leaves
    /// it out and the user is told so.
    pub brokerage_known: bool,
    /// The published price used; `None` for the user's own or an unknown one.
    pub rate: Option<&'static BrokerRate>,
}

/// The charges on one order that fills whole at `price`: the state's, the
/// exchange's and the broker's. `own` is the user's own brokerage, which
/// wins over the published one.
///
/// # Errors
///
/// As [`classify_fill`] and [`calculate_leg`], and
/// [`OrderError::InvalidLotSize`] for a lot size of zero.
#[allow(clippy::too_many_arguments)]
pub fn estimate(
    symbol: &str,
    exchange: &str,
    product: &str,
    action: Side,
    quantity: u64,
    price: Decimal,
    lot_size: u64,
    broker: &str,
    plan: Option<&str>,
    own: Option<Fee>,
    channel: Channel,
    on: Date,
) -> Result<Estimate, OrderError> {
    if lot_size == 0 {
        return Err(OrderError::InvalidLotSize);
    }
    let (levied_by, segment) = classify_fill(symbol, exchange, product)?;
    let value = price
        .checked_mul(Decimal::from(quantity))
        .ok_or(OrderError::Overflow)?;
    let rate = match BrokerSegment::of(segment, product) {
        Some(segment) if own.is_none() => broker_rate(broker, plan, segment, channel)?,
        _ => None,
    };
    let fee = own.or(rate.map(|row| row.fee));
    let brokerage = match fee {
        Some(fee) => fee.amount(value, quantity.div_ceil(lot_size))?,
        None => Decimal::ZERO,
    };
    Ok(Estimate {
        charges: calculate_leg(levied_by, segment, value, action, on, brokerage, 0)?,
        brokerage_known: fee.is_some(),
        rate,
    })
}

pub(super) fn delta_rates() -> Result<&'static DeltaRates, OrderError> {
    Ok(&table()?.delta)
}

/// Delta Exchange India's fee on one fill, with GST, in the currency of
/// `notional`. An option passes its `premium` (the whole fill's), which caps
/// its fee; a future or perpetual passes `None`.
///
/// # Errors
///
/// As [`broker_rates`], and [`OrderError::Overflow`].
pub fn delta_fee(
    premium: Option<Decimal>,
    liquidity: Liquidity,
    notional: Decimal,
) -> Result<Decimal, OrderError> {
    let rates = &table()?.delta;
    let fee = match (premium, liquidity) {
        (Some(premium), _) => {
            pct_of(notional, rates.options)?.min(pct_of(premium, rates.option_cap)?)
        }
        (None, Liquidity::Taker) => pct_of(notional, rates.futures_taker)?,
        (None, Liquidity::Maker) => pct_of(notional, rates.futures_maker)?,
    };
    fee.checked_add(pct_of(fee, rates.gst)?)
        .map(round_paise)
        .ok_or(OrderError::Overflow)
}

/// What a perpetual position pays at one funding time (below zero, what it
/// receives): the position's notional times the exchange's `rate`, a
/// fraction. Longs pay shorts while the rate is above zero.
///
/// # Errors
///
/// [`OrderError::Overflow`] for amounts too large for the maths.
pub fn funding_payment(
    side: Side,
    notional: Decimal,
    rate: Decimal,
) -> Result<Decimal, OrderError> {
    let paid = notional.checked_mul(rate).ok_or(OrderError::Overflow)?;
    Ok(round_paise(match side {
        Side::Buy => paid,
        Side::Sell => -paid,
    }))
}
