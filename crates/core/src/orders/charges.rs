//! Statutory charges on Indian trades.
//!
//! One dated table, `indian_charges.json`, holds every statutory rate: STT,
//! stamp duty, the exchange transaction charge (with the investor-protection
//! contribution, as SEBI's True to Label circular has it recovered), the SEBI
//! fee and GST. Each rate has an exchange, a segment, a side and an
//! effective-from date. Brokerage is not statutory and is not in the table;
//! a caller with a broker's rate passes it in.
//!
//! This is a port of `flinttrade_core.indian_charges`, embedding the same
//! table. Money is [`Decimal`] rupees. Each component is rounded to the paisa,
//! half away from zero, before GST is charged on the rounded brokerage,
//! exchange charge and SEBI fee, exactly as the Python does.
//!
//! Unlike the Python, an exchange or segment the table does not cover is an
//! [`OrderError`] rather than NSE's rates or a zero.

use std::sync::OnceLock;

use serde::Deserialize;
use time::Date;

use super::symbol::{parse_future_symbol, parse_option_symbol};
use super::{OrderError, parse_date, round_paise, rule_files};
use crate::Decimal;
use crate::codes::Side;

const TABLE_NAME: &str = "indian_charges.json";

crate::codes::codes! {
    /// The exchange a charge is levied by.
    ChargeExchange, "charge exchange" {
        /// Any exchange (statutory rates such as STT and stamp duty).
        Any => "ANY",
        /// NSE.
        Nse => "NSE",
        /// BSE.
        Bse => "BSE",
        /// MCX.
        Mcx => "MCX",
    }
}

crate::codes::codes! {
    /// A charges segment. BSE charges SENSEX, BANKEX and SENSEX 50 options
    /// apart from stock options, so each is its own segment.
    Segment, "charge segment" {
        /// Every segment (the SEBI fee and GST).
        Any => "any",
        /// Cash delivery.
        EquityDelivery => "equity_delivery",
        /// Cash intraday.
        EquityIntraday => "equity_intraday",
        /// Delivery of an exchange-traded fund that holds Indian shares.
        EquityFundDelivery => "equity_fund_delivery",
        /// Delivery of any other exchange-traded fund.
        OtherFundDelivery => "other_fund_delivery",
        /// Intraday in any other exchange-traded fund.
        OtherFundIntraday => "other_fund_intraday",
        /// Index and stock futures.
        EquityFutures => "equity_futures",
        /// Index and stock options other than the BSE index options below.
        EquityOptions => "equity_options",
        /// SENSEX options.
        SensexOptions => "sensex_options",
        /// BANKEX options.
        BankexOptions => "bankex_options",
        /// SENSEX 50 options.
        Sensex50Options => "sensex50_options",
        /// Futures on a rupee currency pair.
        CurrencyFutures => "currency_futures",
        /// Options on a rupee currency pair.
        CurrencyOptions => "currency_options",
        /// MCX futures.
        CommodityFutures => "commodity_futures",
        /// MCX options.
        CommodityOptions => "commodity_options",
    }
}

crate::codes::codes! {
    /// What an exchange-traded fund holds, as the transaction tax sees it.
    FundKind, "fund kind" {
        /// An equity-oriented fund: mostly shares listed in India.
        Equity => "equity",
        /// Gold, silver, debt, liquid and overseas funds.
        Other => "other",
    }
}

impl Segment {
    /// The segment for a trade in an exchange-traded fund, from the share
    /// segment [`classify_fill`] gives. Other segments stay as they are.
    ///
    /// A symbol does not say that it is a fund. A caller that does not know
    /// keeps the share segment, whose tax is never lower.
    #[must_use]
    pub const fn of_fund(self, kind: FundKind) -> Self {
        match (self, kind) {
            (Self::EquityDelivery, FundKind::Equity) => Self::EquityFundDelivery,
            (Self::EquityDelivery, FundKind::Other) => Self::OtherFundDelivery,
            (Self::EquityIntraday, FundKind::Other) => Self::OtherFundIntraday,
            _ => self,
        }
    }

    /// The segment whose rows price what the table does not list for this
    /// one: a fund is charged as a share is, but for the transaction tax.
    const fn otherwise(self) -> Self {
        match self {
            Self::EquityFundDelivery | Self::OtherFundDelivery => Self::EquityDelivery,
            Self::OtherFundIntraday => Self::EquityIntraday,
            _ => self,
        }
    }
}

crate::codes::codes! {
    /// One statutory charge.
    Component, "charge component" {
        /// Securities (or commodities) transaction tax.
        Stt => "stt",
        /// Stamp duty.
        StampDuty => "stamp_duty",
        /// Exchange transaction charge.
        ExchangeTransaction => "exchange_transaction",
        /// SEBI turnover fee.
        Sebi => "sebi",
        /// GST on brokerage, exchange charge and SEBI fee.
        Gst => "gst",
    }
}

crate::codes::codes! {
    /// Which side of a trade a rate applies to.
    RateSide, "charge side" {
        /// The buyer.
        Buy => "buy",
        /// The seller.
        Sell => "sell",
        /// Both sides.
        Both => "both",
        /// An option exercised at expiry.
        Exercise => "exercise",
    }
}

crate::codes::codes! {
    /// What a rate is a fraction of.
    Basis, "charge basis" {
        /// Price times quantity.
        Turnover => "turnover",
        /// The option premium (price times quantity).
        Premium => "premium",
        /// The settlement value of an exercised option.
        Settlement => "settlement",
        /// The GST base: brokerage, exchange charge and SEBI fee.
        GstBase => "gst_base",
    }
}

/// One effective-dated statutory rate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChargeRate {
    /// Exchange.
    pub exchange: ChargeExchange,
    /// Segment.
    pub segment: Segment,
    /// Component.
    pub component: Component,
    /// Side.
    pub side: RateSide,
    /// What the rate is a fraction of.
    pub basis: Basis,
    /// The fraction, such as 0.0005 for 0.05%.
    pub rate: Decimal,
    /// A flat rupee amount per contract, if any.
    pub per_contract_inr: Decimal,
    /// First day in force.
    pub effective_from: Date,
    /// Last day in force, if it ended.
    pub effective_to: Option<Date>,
    /// The circular or notice the rate comes from.
    pub citation: String,
}

impl ChargeRate {
    fn in_force(&self, on: Date) -> bool {
        self.effective_from <= on && self.effective_to.is_none_or(|to| on <= to)
    }
}

#[derive(Deserialize)]
struct RawTable {
    rates: Vec<RawRate>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRate {
    exchange: String,
    segment: String,
    component: String,
    side: String,
    basis: String,
    rate: serde_json::Value,
    per_contract_inr: serde_json::Value,
    effective_from: String,
    effective_to: Option<String>,
    citation: String,
}

fn invalid(detail: String) -> OrderError {
    OrderError::TableInvalid {
        table: TABLE_NAME,
        detail,
    }
}

/// A rate as the exact decimal it is written as. The table writes rates as
/// strings; a bare JSON number is read in its shortest form, which is what
/// Python's `Decimal(str(value))` does.
fn number(value: &serde_json::Value) -> Option<Decimal> {
    match value {
        serde_json::Value::String(text) => text.trim().parse().ok(),
        serde_json::Value::Number(number) => match number.as_i64() {
            Some(whole) => Some(Decimal::from(whole)),
            None => number.as_f64()?.to_string().parse().ok(),
        },
        _ => None,
    }
}

pub(super) fn parse_table(json: &str) -> Result<Vec<ChargeRate>, OrderError> {
    let raw: RawTable = serde_json::from_str(json).map_err(|error| invalid(error.to_string()))?;
    raw.rates
        .into_iter()
        .map(|row| {
            let bad = |what: &str, value: &str| invalid(format!("{what} {value:?}"));
            Ok(ChargeRate {
                exchange: ChargeExchange::from_code(&row.exchange)
                    .map_err(|_| bad("exchange", &row.exchange))?,
                segment: Segment::from_code(&row.segment)
                    .map_err(|_| bad("segment", &row.segment))?,
                component: Component::from_code(&row.component)
                    .map_err(|_| bad("component", &row.component))?,
                side: RateSide::from_code(&row.side).map_err(|_| bad("side", &row.side))?,
                basis: Basis::from_code(&row.basis).map_err(|_| bad("basis", &row.basis))?,
                rate: number(&row.rate).ok_or_else(|| bad("rate", &row.rate.to_string()))?,
                per_contract_inr: number(&row.per_contract_inr)
                    .ok_or_else(|| bad("per_contract_inr", &row.per_contract_inr.to_string()))?,
                effective_from: parse_date(&row.effective_from)
                    .ok_or_else(|| bad("effective_from", &row.effective_from))?,
                effective_to: match row.effective_to.as_deref() {
                    None | Some("") => None,
                    Some(text) => Some(parse_date(text).ok_or_else(|| bad("effective_to", text))?),
                },
                citation: row.citation,
            })
        })
        .collect()
}

static TABLE: OnceLock<Result<Vec<ChargeRate>, OrderError>> = OnceLock::new();

/// Every row of the charges table, in table order.
///
/// # Errors
///
/// [`OrderError::TableInvalid`] if the table did not parse.
pub fn rates() -> Result<&'static [ChargeRate], OrderError> {
    TABLE
        .get_or_init(|| parse_table(rule_files::text(TABLE_NAME)))
        .as_deref()
        .map_err(Clone::clone)
}

/// The segment whose rows hold `component` for `segment`.
fn priced_as(segment: Segment, component: Component) -> Result<Segment, OrderError> {
    let own = rates()?
        .iter()
        .any(|row| row.component == component && row.segment == segment);
    Ok(if own { segment } else { segment.otherwise() })
}

fn candidates(
    exchange: ChargeExchange,
    segment: Segment,
    component: Component,
) -> Result<impl Iterator<Item = &'static ChargeRate>, OrderError> {
    let segment = priced_as(segment, component)?;
    Ok(rates()?.iter().filter(move |row| {
        row.component == component
            && (row.exchange == exchange || row.exchange == ChargeExchange::Any)
            && (row.segment == segment || row.segment == Segment::Any)
    }))
}

/// The rate in force on `on`.
///
/// An exact exchange and segment beat an `ANY` / `any` row. A date before the
/// first matching row uses that earliest row, so a backtest dated before the
/// flat exchange schedule still applies the first uniform rate rather than
/// zero. `None` when the table has no row for this side.
///
/// # Errors
///
/// [`OrderError::TableInvalid`] if the table did not parse.
pub fn lookup_rate(
    exchange: ChargeExchange,
    segment: Segment,
    component: Component,
    side: RateSide,
    on: Date,
) -> Result<Option<&'static ChargeRate>, OrderError> {
    let segment = priced_as(segment, component)?;
    let pool: Vec<&ChargeRate> = candidates(exchange, segment, component)?
        .filter(|row| row.side == side || row.side == RateSide::Both)
        .collect();
    let rank = |row: &ChargeRate| {
        (
            row.effective_from,
            row.exchange == exchange,
            row.segment == segment,
            row.side == side,
        )
    };
    // The first of the best, as Python's max() picks.
    let mut best: Option<&ChargeRate> = None;
    for row in pool.iter().copied().filter(|row| row.in_force(on)) {
        if best.is_none_or(|current| rank(row) > rank(current)) {
            best = Some(row);
        }
    }
    if best.is_some() {
        return Ok(best);
    }
    let Some(earliest) = pool.iter().map(|row| row.effective_from).min() else {
        return Ok(None);
    };
    if on < earliest {
        return Ok(pool
            .iter()
            .copied()
            .filter(|row| row.effective_from == earliest)
            .min_by_key(|row| rank(row)));
    }
    Ok(None)
}

/// Paisa-rounded charges for one fill, in rupees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChargeBreakdown {
    /// Securities (or commodities) transaction tax.
    pub stt: Decimal,
    /// Exchange transaction charge.
    pub exchange_charges: Decimal,
    /// The exchange that levies the transaction charge.
    pub exchange: ChargeExchange,
    /// SEBI fee.
    pub sebi_fee: Decimal,
    /// Stamp duty.
    pub stamp_duty: Decimal,
    /// GST.
    pub gst: Decimal,
    /// Brokerage, as the caller supplied it.
    pub brokerage: Decimal,
    /// The sum.
    pub total: Decimal,
}

fn add(a: Decimal, b: Decimal) -> Result<Decimal, OrderError> {
    a.checked_add(b).ok_or(OrderError::Overflow)
}

fn mul(a: Decimal, b: Decimal) -> Result<Decimal, OrderError> {
    a.checked_mul(b).ok_or(OrderError::Overflow)
}

/// One component's amount, or zero when the table levies it only on the
/// other side.
fn component_amount(
    exchange: ChargeExchange,
    segment: Segment,
    component: Component,
    side: RateSide,
    on: Date,
    value: Decimal,
    contracts: u64,
) -> Result<Decimal, OrderError> {
    let missing = || OrderError::MissingRate {
        component: component.code(),
        segment: segment.code().to_owned(),
    };
    let Some(row) = lookup_rate(exchange, segment, component, side, on)? else {
        // Fail closed: zero only when the table charges this component on
        // another side (stamp duty on a sale, STT on a futures buy). A
        // component with no row at all, or one whose rows all ended before
        // `on`, is a hole in the table.
        let levied_elsewhere = candidates(exchange, segment, component)?
            .any(|row| row.side != side && row.side != RateSide::Both);
        let levied_on_this_side = candidates(exchange, segment, component)?
            .any(|row| row.side == side || row.side == RateSide::Both);
        return if levied_elsewhere && !levied_on_this_side {
            Ok(Decimal::ZERO)
        } else {
            Err(missing())
        };
    };
    if row.basis == Basis::GstBase {
        return Ok(Decimal::ZERO);
    }
    let variable = mul(value, row.rate)?;
    let flat = mul(row.per_contract_inr, Decimal::from(contracts))?;
    Ok(round_paise(add(variable, flat)?))
}

/// The exchange whose transaction charge a rate exchange names (`ANY`
/// counts as NSE, as the Python labels it).
fn levying_exchange(exchange: ChargeExchange) -> ChargeExchange {
    match exchange {
        ChargeExchange::Bse => ChargeExchange::Bse,
        ChargeExchange::Mcx => ChargeExchange::Mcx,
        ChargeExchange::Nse | ChargeExchange::Any => ChargeExchange::Nse,
    }
}

/// One fill's estimated statutory charges.
///
/// `brokerage` is included only when the caller has a broker's rate;
/// Practice passes zero. `contracts` multiplies any flat per-contract rate.
///
/// # Errors
///
/// [`OrderError::MissingRate`] when the table has no rate in force for a
/// component it levies on this side, and [`OrderError::Overflow`] for amounts
/// too large for the maths.
pub fn calculate_leg(
    exchange: ChargeExchange,
    segment: Segment,
    trade_value: Decimal,
    side: Side,
    on: Date,
    brokerage: Decimal,
    contracts: u64,
) -> Result<ChargeBreakdown, OrderError> {
    if segment == Segment::Any {
        return Err(OrderError::UnknownSegment(segment.code().to_owned()));
    }
    let rate_side = match side {
        Side::Buy => RateSide::Buy,
        Side::Sell => RateSide::Sell,
    };
    let amount = |component| {
        component_amount(
            exchange,
            segment,
            component,
            rate_side,
            on,
            trade_value,
            contracts,
        )
    };
    let broker = round_paise(brokerage);
    let stt = amount(Component::Stt)?;
    let stamp = amount(Component::StampDuty)?;
    let exchange_charges = amount(Component::ExchangeTransaction)?;
    let sebi = amount(Component::Sebi)?;
    let gst_rate = lookup_rate(
        ChargeExchange::Any,
        Segment::Any,
        Component::Gst,
        rate_side,
        on,
    )?
    .ok_or(OrderError::MissingRate {
        component: Component::Gst.code(),
        segment: Segment::Any.code().to_owned(),
    })?
    .rate;
    let gst = round_paise(mul(add(add(broker, exchange_charges)?, sebi)?, gst_rate)?);
    let mut total = broker;
    for part in [stt, stamp, exchange_charges, sebi, gst] {
        total = add(total, part)?;
    }
    Ok(ChargeBreakdown {
        stt,
        exchange_charges,
        exchange: levying_exchange(exchange),
        sebi_fee: sebi,
        stamp_duty: stamp,
        gst,
        brokerage: broker,
        total: round_paise(total),
    })
}

/// Charges for a buy leg and the matching sell leg.
///
/// # Errors
///
/// As [`calculate_leg`].
#[allow(clippy::too_many_arguments)]
pub fn round_trip(
    exchange: ChargeExchange,
    segment: Segment,
    buy_value: Decimal,
    sell_value: Decimal,
    on: Date,
    brokerage_per_leg: Decimal,
    contracts: u64,
) -> Result<(ChargeBreakdown, ChargeBreakdown), OrderError> {
    Ok((
        calculate_leg(
            exchange,
            segment,
            buy_value,
            Side::Buy,
            on,
            brokerage_per_leg,
            contracts,
        )?,
        calculate_leg(
            exchange,
            segment,
            sell_value,
            Side::Sell,
            on,
            brokerage_per_leg,
            contracts,
        )?,
    ))
}

/// STT the buyer pays when an option is exercised, on its settlement value:
/// how far it ended in the money, or for a commodity option its strike price.
///
/// This is not charged on an ordinary buy or sell of premium.
///
/// # Errors
///
/// [`OrderError::MissingRate`] when the table has no exercise rate for the
/// segment on that day.
pub fn option_exercise_stt(
    exchange: ChargeExchange,
    segment: Segment,
    settlement_value: Decimal,
    on: Date,
) -> Result<Decimal, OrderError> {
    let row = lookup_rate(exchange, segment, Component::Stt, RateSide::Exercise, on)?.ok_or(
        OrderError::MissingRate {
            component: Component::Stt.code(),
            segment: segment.code().to_owned(),
        },
    )?;
    Ok(round_paise(mul(settlement_value, row.rate)?))
}

/// Points needed to cover statutory charges, the spread and brokerage:
/// rupees of cost divided by the contract multiplier.
///
/// # Errors
///
/// [`OrderError::InvalidLotSize`] for a lot size of zero.
pub fn break_even_points(
    statutory_round_trip: Decimal,
    spread: Decimal,
    brokerage: Decimal,
    lot_size: u64,
) -> Result<Decimal, OrderError> {
    if lot_size == 0 {
        return Err(OrderError::InvalidLotSize);
    }
    add(add(statutory_round_trip, spread)?, brokerage)?
        .checked_div(Decimal::from(lot_size))
        .ok_or(OrderError::Overflow)
}

const NSE_CASH: &[&str] = &["NSE", "NSE_EQ", "NSE_CM"];
const BSE_CASH: &[&str] = &["BSE", "BSE_EQ"];
const NSE_DERIVATIVES: &[&str] = &["NFO", "NSE_FO", "NSE_FNO"];
const BSE_DERIVATIVES: &[&str] = &["BFO", "BSE_FO", "BSE_FNO"];
const NSE_CURRENCY: &[&str] = &["CDS", "NSE_CURRENCY"];
const BSE_CURRENCY: &[&str] = &["BCD", "BSE_CURRENCY"];

/// The currency pairs the table's currency rates cover. Pairs quoted in
/// dollars and interest rate contracts trade in the same segment at other
/// charges.
const RUPEE_PAIRS: &[&str] = &["USDINR", "EURINR", "GBPINR", "JPYINR"];

/// The segment of a currency contract, or `None` when it is not one the
/// table has rates for.
fn currency_segment(symbol: &str) -> Option<Segment> {
    let (underlying, segment) = if let Some(option) = parse_option_symbol(symbol) {
        (option.underlying, Segment::CurrencyOptions)
    } else {
        (
            parse_future_symbol(symbol)?.underlying,
            Segment::CurrencyFutures,
        )
    };
    RUPEE_PAIRS
        .contains(&underlying.as_str())
        .then_some(segment)
}

/// The rate exchange and segment for a fill.
///
/// A cash name such as RELIANCE ends in CE and stays equity. SENSEX, BANKEX
/// and SENSEX 50 options on BSE are their own segments, and so are currency
/// contracts on either exchange. `product` is the
/// product code; blank counts as intraday (MIS).
///
/// # Errors
///
/// [`OrderError::UnknownExchange`] for an exchange the table has no rates
/// for, [`OrderError::QuoteOnly`] for an index
/// segment, [`OrderError::UnknownProduct`] for a product other than MIS, CNC,
/// NRML or MTF, and [`OrderError::UnknownInstrument`] for a derivatives
/// symbol that spells neither an option nor a future, or a currency contract
/// that is not on a rupee pair.
pub fn classify_fill(
    symbol: &str,
    exchange: &str,
    product: &str,
) -> Result<(ChargeExchange, Segment), OrderError> {
    let exch = exchange.trim().to_uppercase();
    let product = match product.trim().to_uppercase().as_str() {
        "" | "MIS" => crate::codes::Product::Mis,
        other => crate::codes::Product::from_code(other)
            .map_err(|_| OrderError::UnknownProduct(product.to_owned()))?,
    };
    let sym = symbol.trim().to_uppercase();
    let unknown = || OrderError::UnknownInstrument {
        symbol: symbol.to_owned(),
        exchange: exchange.to_owned(),
    };
    for (venues, rate_exchange) in [
        (NSE_CURRENCY, ChargeExchange::Nse),
        (BSE_CURRENCY, ChargeExchange::Bse),
    ] {
        if venues.contains(&exch.as_str()) {
            let segment = currency_segment(&sym).ok_or_else(unknown)?;
            return Ok((rate_exchange, segment));
        }
    }
    let rate_exchange =
        if NSE_CASH.contains(&exch.as_str()) || NSE_DERIVATIVES.contains(&exch.as_str()) {
            ChargeExchange::Nse
        } else if BSE_CASH.contains(&exch.as_str()) || BSE_DERIVATIVES.contains(&exch.as_str()) {
            ChargeExchange::Bse
        } else if exch == "MCX" {
            ChargeExchange::Mcx
        } else if exch.ends_with("_INDEX") {
            return Err(OrderError::QuoteOnly(exchange.to_owned()));
        } else {
            return Err(OrderError::UnknownExchange(exchange.to_owned()));
        };
    let derivative = NSE_DERIVATIVES.contains(&exch.as_str())
        || BSE_DERIVATIVES.contains(&exch.as_str())
        || exch == "MCX";
    if let Some(option) = parse_option_symbol(&sym) {
        if rate_exchange == ChargeExchange::Mcx {
            return Ok((ChargeExchange::Mcx, Segment::CommodityOptions));
        }
        if rate_exchange == ChargeExchange::Bse {
            match option.underlying.as_str() {
                "SENSEX" => return Ok((ChargeExchange::Bse, Segment::SensexOptions)),
                "BANKEX" => return Ok((ChargeExchange::Bse, Segment::BankexOptions)),
                "SENSEX50" | "SNSX50" => {
                    return Ok((ChargeExchange::Bse, Segment::Sensex50Options));
                }
                _ => {}
            }
        }
        return Ok((rate_exchange, Segment::EquityOptions));
    }
    if parse_future_symbol(&sym).is_some() || sym.ends_with("FUT") {
        if rate_exchange == ChargeExchange::Mcx {
            return Ok((ChargeExchange::Mcx, Segment::CommodityFutures));
        }
        return Ok((rate_exchange, Segment::EquityFutures));
    }
    if derivative {
        // A derivatives symbol that spells neither an option nor a future.
        return Err(unknown());
    }
    if product == crate::codes::Product::Mis {
        return Ok((rate_exchange, Segment::EquityIntraday));
    }
    Ok((rate_exchange, Segment::EquityDelivery))
}

/// Estimated statutory charges for one Practice fill: turnover is price
/// times quantity, with no brokerage.
///
/// # Errors
///
/// As [`classify_fill`] and [`calculate_leg`].
pub fn estimate_practice_fill(
    symbol: &str,
    exchange: &str,
    product: &str,
    action: Side,
    quantity: u64,
    price: Decimal,
    on: Date,
) -> Result<ChargeBreakdown, OrderError> {
    let (rate_exchange, segment) = classify_fill(symbol, exchange, product)?;
    let value = mul(price, Decimal::from(quantity))?;
    calculate_leg(rate_exchange, segment, value, action, on, Decimal::ZERO, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_table_parses() {
        let rows = rates().expect("table");
        assert!(rows.len() > 40);
        let sebi = rows
            .iter()
            .find(|row| row.component == Component::Sebi)
            .expect("sebi");
        assert_eq!(sebi.rate, "0.000001".parse::<Decimal>().expect("decimal"));
    }

    #[test]
    fn unknown_exchanges_and_contracts_fail_closed() {
        // Not a rupee currency pair: an interest rate future and a pair
        // quoted in dollars are charged differently.
        for symbol in ["10YGS726DECFUT", "EURUSD26DECFUT", "USDINR"] {
            assert!(
                matches!(
                    classify_fill(symbol, "CDS", "NRML"),
                    Err(OrderError::UnknownInstrument { .. })
                ),
                "{symbol}"
            );
        }
        assert!(matches!(
            classify_fill("X", "XYZ", "MIS"),
            Err(OrderError::UnknownExchange(_))
        ));
        assert!(matches!(
            classify_fill("NIFTY", "NSE_INDEX", "CNC"),
            Err(OrderError::QuoteOnly(_))
        ));
        assert!(matches!(
            classify_fill("NIFTY", "NFO", "NRML"),
            Err(OrderError::UnknownInstrument { .. })
        ));
        assert!(matches!(
            classify_fill("SBIN", "NSE", "BOGUS"),
            Err(OrderError::UnknownProduct(_))
        ));
    }

    #[test]
    fn stt_is_rounded_per_fill_to_the_paisa() {
        let on = time::macros::date!(2026 - 12 - 14);
        let stt = |value: &str| {
            calculate_leg(
                ChargeExchange::Nse,
                Segment::EquityIntraday,
                value.parse().expect("decimal"),
                Side::Sell,
                on,
                Decimal::ZERO,
                0,
            )
            .expect("charges")
            .stt
        };
        let paise = |text: &str| text.parse::<Decimal>().expect("decimal");
        // Intraday sell STT is 0.025%: a fill worth 20 rupees owes half a
        // paisa, which rounds half up to a whole paisa.
        assert_eq!(stt("20"), paise("0.01"));
        assert_eq!(stt("19.98"), paise("0.00"));
        // Each fill rounds on its own: two fills of 20 rupees owe 2 paise,
        // though one fill of 40 owes 1.
        assert_eq!(stt("20") + stt("20"), paise("0.02"));
        assert_eq!(stt("40"), paise("0.01"));
        // Two places always, as the contract note writes it.
        assert_eq!(stt("100000").scale(), 2);
        assert_eq!(stt("100000"), paise("25.00"));
    }

    /// NSE's charges page (updated 17 April 2026): an equity fund held
    /// overnight pays nothing on the purchase and 0.001% on the sale. The tax
    /// is on shares and equity funds only, so gold, silver, debt and overseas
    /// funds pay none. Everything else is charged as on shares.
    #[test]
    fn exchange_traded_funds_pay_their_own_transaction_tax() {
        let on = time::macros::date!(2026 - 12 - 29);
        let leg = |segment: Segment, side: Side| {
            calculate_leg(
                ChargeExchange::Nse,
                segment,
                "1000000".parse().expect("decimal"),
                side,
                on,
                Decimal::ZERO,
                0,
            )
            .expect("charges")
        };
        for (kind, shares, buy, sell) in [
            (FundKind::Equity, Segment::EquityDelivery, "0.00", "10.00"),
            (FundKind::Equity, Segment::EquityIntraday, "0.00", "250.00"),
            (FundKind::Other, Segment::EquityDelivery, "0.00", "0.00"),
            (FundKind::Other, Segment::EquityIntraday, "0.00", "0.00"),
        ] {
            let fund = shares.of_fund(kind);
            for (side, stt) in [(Side::Buy, buy), (Side::Sell, sell)] {
                let found = leg(fund, side);
                let share = leg(shares, side);
                let stt: Decimal = stt.parse().expect("decimal");
                assert_eq!(found.stt, stt, "{fund:?} {side:?}");
                assert_eq!(
                    ChargeBreakdown {
                        stt: share.stt,
                        total: found.total - found.stt + share.stt,
                        ..found
                    },
                    share,
                    "{fund:?} {side:?}"
                );
            }
        }
    }

    /// A fund kind says nothing about a contract.
    #[test]
    fn a_fund_kind_changes_cash_segments_only() {
        for segment in Segment::ALL {
            if !matches!(segment, Segment::EquityDelivery | Segment::EquityIntraday) {
                assert_eq!(segment.of_fund(FundKind::Other), *segment);
            }
        }
    }

    /// BSE notices 20261217-21 and 20261217-22: Sensex and Bankex options go
    /// from ₹3,250 to ₹3,550 per crore of premium, and the cash groups from
    /// ₹375 to ₹300 per crore each side, on 1 January 2027.
    #[test]
    fn bse_rates_change_on_1_january_2027() {
        let before = time::macros::date!(2026 - 12 - 31);
        let after = time::macros::date!(2027 - 01 - 01);
        let charge = |segment: Segment, side: Side, on: Date| {
            calculate_leg(
                ChargeExchange::Bse,
                segment,
                "10000000".parse().expect("decimal"),
                side,
                on,
                Decimal::ZERO,
                0,
            )
            .expect("charges")
            .exchange_charges
            .to_string()
        };
        for side in [Side::Buy, Side::Sell] {
            for (segment, old, new) in [
                (Segment::SensexOptions, "3250.00", "3550.00"),
                (Segment::BankexOptions, "3250.00", "3550.00"),
                (Segment::EquityDelivery, "375.00", "300.00"),
                (Segment::EquityIntraday, "375.00", "300.00"),
                // The notices leave every other contract alone.
                (Segment::EquityOptions, "500.00", "500.00"),
                (Segment::Sensex50Options, "500.00", "500.00"),
                (Segment::EquityFutures, "0.00", "0.00"),
            ] {
                assert_eq!(charge(segment, side, before), old, "{segment:?} {side:?}");
                assert_eq!(charge(segment, side, after), new, "{segment:?} {side:?}");
            }
        }
    }

    /// Finance Act, 2018: a sold commodity option pays 0.05% of its premium,
    /// five times the 0.01% a sold commodity future pays on its value.
    #[test]
    fn a_sold_commodity_option_pays_ctt_on_its_premium() {
        let on = time::macros::date!(2026 - 12 - 28);
        let ctt = |segment: Segment, side: Side| {
            calculate_leg(
                ChargeExchange::Mcx,
                segment,
                "100000".parse().expect("decimal"),
                side,
                on,
                Decimal::ZERO,
                0,
            )
            .expect("charges")
            .stt
        };
        assert_eq!(
            ctt(Segment::CommodityOptions, Side::Sell),
            Decimal::from(50u64)
        );
        assert_eq!(ctt(Segment::CommodityOptions, Side::Buy), Decimal::ZERO);
        assert_eq!(
            ctt(Segment::CommodityFutures, Side::Sell),
            Decimal::from(10u64)
        );
        assert_eq!(ctt(Segment::CommodityFutures, Side::Buy), Decimal::ZERO);
    }

    /// Currency pairs pay no transaction tax. The exchange charge is NSE's or
    /// BSE's own, with NSE's investor-protection contribution on top, and only
    /// the buyer pays stamp duty.
    #[test]
    fn currency_contracts_have_their_own_charges() {
        let on = time::macros::date!(2026 - 12 - 29);
        let rows = [
            ("USDINR26DECFUT", "CDS", Segment::CurrencyFutures, "40.00"),
            ("USDINR26DECFUT", "BCD", Segment::CurrencyFutures, "45.00"),
            (
                "USDINR29DEC2685CE",
                "NSE_CURRENCY",
                Segment::CurrencyOptions,
                "3310.00",
            ),
            (
                "EURINR29DEC2695PE",
                "BSE_CURRENCY",
                Segment::CurrencyOptions,
                "100.00",
            ),
        ];
        for (symbol, venue, segment, charge) in rows {
            let (exchange, found) = classify_fill(symbol, venue, "NRML").expect(symbol);
            assert_eq!(found, segment, "{symbol}");
            let value = Decimal::from(10_000_000u64);
            let (buy, sell) =
                round_trip(exchange, segment, value, value, on, Decimal::ZERO, 0).expect(symbol);
            for leg in [&buy, &sell] {
                assert_eq!(leg.exchange_charges.to_string(), charge, "{symbol} {venue}");
                assert_eq!(leg.stt, Decimal::ZERO);
                assert_eq!(leg.sebi_fee, Decimal::from(10u64));
            }
            assert_eq!(buy.stamp_duty, Decimal::from(10u64));
            assert_eq!(sell.stamp_duty, Decimal::ZERO);
        }
    }

    /// Finance Act, 2018: the buyer pays 0.0001% of the settlement price when
    /// an option on a commodity future is exercised.
    #[test]
    fn an_exercised_commodity_option_pays_ctt() {
        let on = time::macros::date!(2026 - 12 - 29);
        let tax = option_exercise_stt(
            ChargeExchange::Mcx,
            Segment::CommodityOptions,
            Decimal::from(10_000_000u64),
            on,
        );
        assert_eq!(tax, Ok(Decimal::from(10u64)));
    }
}
