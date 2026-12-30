//! Bindings for `flinttrade_core::orders`: order rules, tick rounding,
//! charges, freeze and lot tables, contract expiry and order statuses.
//!
//! Prices, rupee amounts and rates cross as decimal strings ("101.35"), dates
//! as ISO strings ("2026-12-29") and quantities as integers. A refusal raises
//! `ValueError` whose only argument is the stable code (`unknown_instrument`,
//! `over_max`, ...); filling a message for people is the caller's job.

use std::collections::BTreeMap;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use time::Date;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Side};
use flinttrade_core::orders::charges::{
    self, ChargeBreakdown, ChargeExchange, Component, RateSide, Segment,
};
use flinttrade_core::orders::freeze::{self, QuantityRefusal};
use flinttrade_core::orders::rules::{
    self, InstrumentKind, MarketBand, OrderFacts, RuleResult, RuleValue,
};
use flinttrade_core::orders::status::OrderStatus;
use flinttrade_core::orders::tick::{self, TickRounding};
use flinttrade_core::orders::{OrderError, expiry, lots, parse_date};

fn order_error(error: OrderError) -> PyErr {
    PyValueError::new_err(error.code())
}

fn code_error<E>(code: &'static str) -> impl FnOnce(E) -> PyErr {
    move |_| PyValueError::new_err(code)
}

fn decimal(text: &str) -> PyResult<Decimal> {
    text.trim().parse().map_err(code_error("invalid_decimal"))
}

fn optional_decimal(text: Option<&str>) -> PyResult<Option<Decimal>> {
    text.map(decimal).transpose()
}

fn date(text: &str) -> PyResult<Date> {
    parse_date(text).ok_or_else(|| PyValueError::new_err("invalid_date"))
}

fn side(code: &str) -> PyResult<Side> {
    Side::from_code(code).map_err(code_error("unknown_side"))
}

// ---------------------------------------------------------------------------
// Rules
// ---------------------------------------------------------------------------

/// One rule result: the row, its level and authority, the source and message
/// templates, and the values for the message's placeholders.
#[derive(IntoPyObject)]
struct RuleResultOut {
    rule_id: &'static str,
    level: &'static str,
    authority: &'static str,
    source: &'static str,
    message: &'static str,
    /// `(name, kind, value)`; kind is `rupees`, `quantity`, `band_rupees`,
    /// `band_percent` or `parameter`.
    values: Vec<(&'static str, &'static str, String)>,
}

fn band_value(band: MarketBand) -> (&'static str, String) {
    match band {
        MarketBand::Rupees(amount) => ("band_rupees", amount.to_string()),
        MarketBand::Percent(amount) => ("band_percent", amount.to_string()),
    }
}

impl From<RuleResult> for RuleResultOut {
    fn from(result: RuleResult) -> Self {
        let values = result
            .values
            .into_iter()
            .map(|(name, value)| {
                let (kind, text) = match value {
                    RuleValue::Rupees(amount) => ("rupees", amount.to_string()),
                    RuleValue::Quantity(quantity) => ("quantity", quantity.to_string()),
                    RuleValue::Band(band) => band_value(band),
                    RuleValue::Parameter(text) => ("parameter", text),
                };
                (name, kind, text)
            })
            .collect();
        Self {
            rule_id: result.rule_id,
            level: result.level.code(),
            authority: result.authority.code(),
            source: result.source,
            message: result.message,
            values,
        }
    }
}

/// Runs every rule in force on `on` against one order, most serious first.
#[pyfunction]
#[pyo3(signature = (
    symbol, exchange, order_type, action, on, *,
    price=None, trigger_price=None, last_price=None, broker="all", expiry_day=None,
    has_stop_loss_or_target=false, instrument=None, product="", traded_today=None,
    at_minutes=None, circuit_low=None, circuit_high=None, quantity=None,
    exit_only=false, open_quantity=None,
))]
#[allow(clippy::too_many_arguments)]
fn order_rules_evaluate(
    symbol: &str,
    exchange: &str,
    order_type: &str,
    action: &str,
    on: &str,
    price: Option<&str>,
    trigger_price: Option<&str>,
    last_price: Option<&str>,
    broker: &str,
    expiry_day: Option<bool>,
    has_stop_loss_or_target: bool,
    instrument: Option<&str>,
    product: &str,
    traded_today: Option<bool>,
    at_minutes: Option<u32>,
    circuit_low: Option<&str>,
    circuit_high: Option<&str>,
    quantity: Option<i64>,
    exit_only: bool,
    open_quantity: Option<i64>,
) -> PyResult<Vec<RuleResultOut>> {
    let order_type = OrderType::from_code(order_type).map_err(code_error("unknown_order_type"))?;
    // A change to an order may name no side.
    let named = (!action.is_empty()).then(|| side(action)).transpose()?;
    let mut facts = OrderFacts::new(symbol, exchange, order_type, named.unwrap_or(Side::Buy));
    facts.side_known = named.is_some();
    facts.price = optional_decimal(price)?;
    facts.trigger_price = optional_decimal(trigger_price)?;
    facts.last_price = optional_decimal(last_price)?;
    broker.clone_into(&mut facts.broker);
    facts.expiry_day = expiry_day;
    facts.has_stop_loss_or_target = has_stop_loss_or_target;
    facts.instrument = instrument
        .map(|kind| InstrumentKind::from_code(kind).map_err(code_error("unknown_instrument")))
        .transpose()?;
    product.clone_into(&mut facts.product);
    facts.traded_today = traded_today;
    facts.at_minutes = at_minutes;
    facts.circuit_low = optional_decimal(circuit_low)?;
    facts.circuit_high = optional_decimal(circuit_high)?;
    facts.quantity = quantity;
    facts.exit_only = exit_only;
    facts.open_quantity = open_quantity;
    let results = rules::evaluate(&facts, date(on)?).map_err(order_error)?;
    Ok(results.into_iter().map(RuleResultOut::from).collect())
}

/// The limit price for a stop-loss exit at `trigger`, on the tick grid.
#[pyfunction]
#[pyo3(signature = (symbol, exchange, exit_action, trigger, on, *, broker="all", product="", tick="0.05"))]
#[allow(clippy::too_many_arguments)]
fn order_stop_loss_limit_price(
    symbol: &str,
    exchange: &str,
    exit_action: &str,
    trigger: &str,
    on: &str,
    broker: &str,
    product: &str,
    tick: &str,
) -> PyResult<String> {
    rules::stop_loss_limit_price(
        symbol,
        exchange,
        side(exit_action)?,
        decimal(trigger)?,
        broker,
        product,
        decimal(tick)?,
        date(on)?,
    )
    .map(|limit| limit.to_string())
    .map_err(order_error)
}

/// The worst price a simulated market order may fill at.
#[pyfunction]
fn order_market_price_cap(reference: &str, action: &str) -> PyResult<String> {
    rules::market_price_cap(decimal(reference)?, side(action)?)
        .map(|cap| cap.to_string())
        .map_err(order_error)
}

/// The instrument kind (`option`, `future`, `equity`) of a symbol on an exchange.
#[pyfunction]
fn order_instrument_kind(symbol: &str, exchange: &str) -> PyResult<&'static str> {
    rules::instrument_kind(symbol, exchange)
        .map(InstrumentKind::code)
        .map_err(order_error)
}

/// A broker's spelling of an order type as its stable code.
#[pyfunction]
fn order_normalise_type(raw: &str) -> PyResult<&'static str> {
    rules::normalise_order_type(raw)
        .map(OrderType::code)
        .map_err(order_error)
}

/// What an exit order on the `action` side may still close of a net position.
#[pyfunction]
fn order_exit_open_quantity(net_quantity: i64, action: &str) -> PyResult<i64> {
    Ok(rules::exit_open_quantity(net_quantity, side(action)?))
}

/// One row of the order-rules table, as plain values; `parameters` is the
/// row's parameters as JSON text.
#[derive(IntoPyObject)]
struct RuleRowOut {
    id: &'static str,
    authority: &'static str,
    level: &'static str,
    source: &'static str,
    check: &'static str,
    exchange: &'static str,
    broker: &'static str,
    unless_broker: Vec<&'static str>,
    effective_from: String,
    effective_to: Option<String>,
    family: Option<&'static str>,
    parameters: String,
    message: &'static str,
}

impl From<&'static rules::Rule> for RuleRowOut {
    fn from(row: &'static rules::Rule) -> Self {
        Self {
            id: &row.id,
            authority: row.authority.code(),
            level: row.level.code(),
            source: &row.source,
            check: row.check.code(),
            exchange: row.exchange.map_or("all", rules::VenueFamily::code),
            broker: &row.broker,
            unless_broker: row.unless_broker.iter().map(String::as_str).collect(),
            effective_from: row.effective_from.to_string(),
            effective_to: row.effective_to.map(|day| day.to_string()),
            family: row.family.as_deref(),
            parameters: serde_json::Value::Object(row.parameters.clone()).to_string(),
            message: &row.message,
        }
    }
}

/// One row of the order-rules table by its stable id.
#[pyfunction]
fn order_rule(rule_id: &str) -> PyResult<RuleRowOut> {
    rules::rule_by_id(rule_id)
        .map(RuleRowOut::from)
        .map_err(order_error)
}

/// The rows of one check (`order_budget`, `order_rate`, ...) in force on
/// `on`, in table order; with `broker`, only rows for that broker or for all.
#[pyfunction]
#[pyo3(signature = (check, on, *, broker=None))]
fn order_rule_rows(check: &str, on: &str, broker: Option<&str>) -> PyResult<Vec<RuleRowOut>> {
    let check = rules::Check::from_code(check).map_err(code_error("unknown_check"))?;
    let on = date(on)?;
    let rows = rules::rules().map_err(order_error)?;
    Ok(rows
        .iter()
        .filter(|row| row.check == check && row.in_force(on))
        .filter(|row| broker.is_none_or(|key| row.broker == "all" || row.broker == key))
        .map(RuleRowOut::from)
        .collect())
}

/// The broker key the table scopes rows by (`practice` for Practice's other
/// names, `all` for none).
#[pyfunction]
fn order_rules_broker(broker: &str) -> String {
    rules::rules_broker(broker)
}

/// The whole order-rules table as JSON text, `messages` included.
#[pyfunction]
fn order_rules_table() -> &'static str {
    rules::table_text()
}

/// The ids of every row in the order-rules table, in table order.
#[pyfunction]
fn order_rule_ids() -> PyResult<Vec<&'static str>> {
    let rows = rules::rules().map_err(order_error)?;
    Ok(rows.iter().map(|row| row.id.as_str()).collect())
}

// ---------------------------------------------------------------------------
// Ticks
// ---------------------------------------------------------------------------

/// Rounds a price to the tick grid: `rounding` is `down`, `up` or `nearest`.
#[pyfunction]
fn tick_round(price: &str, tick_size: &str, rounding: &str) -> PyResult<String> {
    let rounding = TickRounding::from_code(rounding).map_err(code_error("unknown_rounding"))?;
    tick::round_to_tick(decimal(price)?, decimal(tick_size)?, rounding)
        .map(|rounded| rounded.to_string())
        .map_err(order_error)
}

// ---------------------------------------------------------------------------
// Charges
// ---------------------------------------------------------------------------

fn breakdown(found: &ChargeBreakdown) -> BTreeMap<&'static str, String> {
    BTreeMap::from([
        ("stt", found.stt.to_string()),
        ("exchange_charges", found.exchange_charges.to_string()),
        ("exchange", found.exchange.code().to_owned()),
        ("sebi_fee", found.sebi_fee.to_string()),
        ("stamp_duty", found.stamp_duty.to_string()),
        ("gst", found.gst.to_string()),
        ("brokerage", found.brokerage.to_string()),
        ("total", found.total.to_string()),
    ])
}

/// The statutory charges on one leg of a trade.
#[pyfunction]
#[pyo3(signature = (exchange, segment, trade_value, action, on, *, brokerage="0", contracts=0))]
fn charges_leg(
    exchange: &str,
    segment: &str,
    trade_value: &str,
    action: &str,
    on: &str,
    brokerage: &str,
    contracts: u64,
) -> PyResult<BTreeMap<&'static str, String>> {
    let exchange = ChargeExchange::from_code(exchange).map_err(code_error("unknown_exchange"))?;
    let segment = Segment::from_code(segment).map_err(code_error("unknown_segment"))?;
    charges::calculate_leg(
        exchange,
        segment,
        decimal(trade_value)?,
        side(action)?,
        date(on)?,
        decimal(brokerage)?,
        contracts,
    )
    .map(|found| breakdown(&found))
    .map_err(order_error)
}

/// The rate exchange and segment a fill is charged under.
#[pyfunction]
fn charges_classify_fill(
    symbol: &str,
    exchange: &str,
    product: &str,
) -> PyResult<(&'static str, &'static str)> {
    charges::classify_fill(symbol, exchange, product)
        .map(|(rate_exchange, segment)| (rate_exchange.code(), segment.code()))
        .map_err(order_error)
}

/// The statutory charges on a simulated (Practice) fill.
#[pyfunction]
#[allow(clippy::too_many_arguments)]
fn charges_practice_fill(
    symbol: &str,
    exchange: &str,
    product: &str,
    action: &str,
    quantity: u64,
    price: &str,
    on: &str,
) -> PyResult<BTreeMap<&'static str, String>> {
    charges::estimate_practice_fill(
        symbol,
        exchange,
        product,
        side(action)?,
        quantity,
        decimal(price)?,
        date(on)?,
    )
    .map(|found| breakdown(&found))
    .map_err(order_error)
}

/// STT on exercising an option at `settlement_value`.
#[pyfunction]
fn charges_exercise_stt(segment: &str, settlement_value: &str, on: &str) -> PyResult<String> {
    let segment = Segment::from_code(segment).map_err(code_error("unknown_segment"))?;
    charges::option_exercise_stt(
        ChargeExchange::Any,
        segment,
        decimal(settlement_value)?,
        date(on)?,
    )
    .map(|stt| stt.to_string())
    .map_err(order_error)
}

/// The row of one charge in force on `on`, as [`charges_rates`] gives rows,
/// or `None` when the table has no row for it. An exact exchange and segment
/// beat an `ANY` / `any` row; a day before the first row uses that row.
#[pyfunction]
fn charges_rate(
    exchange: &str,
    segment: &str,
    component: &str,
    side: &str,
    on: &str,
) -> PyResult<Option<RateRow>> {
    let exchange = ChargeExchange::from_code(exchange).map_err(code_error("unknown_exchange"))?;
    let segment = Segment::from_code(segment).map_err(code_error("unknown_segment"))?;
    let component = Component::from_code(component).map_err(code_error("unknown_component"))?;
    let side = RateSide::from_code(side).map_err(code_error("unknown_side"))?;
    charges::lookup_rate(exchange, segment, component, side, date(on)?)
        .map(|row| row.map(rate_row))
        .map_err(order_error)
}

/// Points needed to cover statutory charges, the spread and brokerage over
/// `lot_size` units.
#[pyfunction]
fn charges_break_even(
    statutory_round_trip: &str,
    spread: &str,
    brokerage: &str,
    lot_size: u64,
) -> PyResult<String> {
    charges::break_even_points(
        decimal(statutory_round_trip)?,
        decimal(spread)?,
        decimal(brokerage)?,
        lot_size,
    )
    .map(|points| points.to_string())
    .map_err(order_error)
}

type RateRow = BTreeMap<&'static str, Option<String>>;

fn rate_row(row: &charges::ChargeRate) -> RateRow {
    BTreeMap::from([
        ("exchange", Some(row.exchange.code().to_owned())),
        ("segment", Some(row.segment.code().to_owned())),
        ("component", Some(row.component.code().to_owned())),
        ("side", Some(row.side.code().to_owned())),
        ("basis", Some(row.basis.code().to_owned())),
        ("rate", Some(row.rate.to_string())),
        ("per_contract_inr", Some(row.per_contract_inr.to_string())),
        ("effective_from", Some(row.effective_from.to_string())),
        ("effective_to", row.effective_to.map(|day| day.to_string())),
        ("citation", Some(row.citation.clone())),
    ])
}

/// Every row of the embedded charges table, as plain values.
#[pyfunction]
fn charges_rates() -> PyResult<Vec<RateRow>> {
    let rows = charges::rates().map_err(order_error)?;
    Ok(rows.iter().map(rate_row).collect())
}

// ---------------------------------------------------------------------------
// Freeze and lots
// ---------------------------------------------------------------------------

fn refusal(error: QuantityRefusal) -> PyErr {
    PyValueError::new_err(error.code())
}

/// The freeze quantity for a contract; a positive broker figure wins.
#[pyfunction]
#[pyo3(signature = (symbol, broker_freeze_qty=None))]
fn freeze_quantity(symbol: &str, broker_freeze_qty: Option<u64>) -> PyResult<Option<u64>> {
    freeze::resolve_freeze_quantity(symbol, broker_freeze_qty).map_err(order_error)
}

/// The largest quantity one order may carry: the freeze in whole lots.
#[pyfunction]
#[pyo3(signature = (symbol, lot_size=None, broker_freeze_qty=None))]
fn freeze_max_placeable(
    symbol: &str,
    lot_size: Option<u64>,
    broker_freeze_qty: Option<u64>,
) -> PyResult<Option<u64>> {
    freeze::max_placeable_quantity(symbol, lot_size, broker_freeze_qty).map_err(order_error)
}

/// The orders a quantity splits into, each whole lots and within the freeze.
#[pyfunction]
#[pyo3(signature = (symbol, quantity, lot_size=None, broker_freeze_qty=None))]
fn freeze_slices(
    symbol: &str,
    quantity: u64,
    lot_size: Option<u64>,
    broker_freeze_qty: Option<u64>,
) -> PyResult<Vec<u64>> {
    freeze::slice_order_quantities(symbol, quantity, lot_size, broker_freeze_qty).map_err(refusal)
}

/// `None` when one order may carry `quantity`, else `(code, value)`: the cap
/// for `over_max`, the lot for `lot_multiple`, otherwise `None`.
#[pyfunction]
#[pyo3(signature = (symbol, quantity, lot_size=None, broker_freeze_qty=None))]
fn freeze_admit(
    symbol: &str,
    quantity: u64,
    lot_size: Option<u64>,
    broker_freeze_qty: Option<u64>,
) -> Option<(&'static str, Option<u64>)> {
    freeze::admit_quantity(symbol, quantity, lot_size, broker_freeze_qty)
        .err()
        .map(|refused| {
            let value = match refused {
                QuantityRefusal::OverMax { cap } => Some(cap),
                QuantityRefusal::NotLotMultiple { lot } => Some(lot),
                QuantityRefusal::FreezeBelowOneLot { freeze, .. } => Some(freeze),
                QuantityRefusal::TooManyOrders { orders } => Some(orders),
                QuantityRefusal::NotPositive
                | QuantityRefusal::LotUnknown
                | QuantityRefusal::FreezeUnknown => None,
            };
            (refused.code(), value)
        })
}

/// The NSE index named at the start of a contract symbol, if the freeze
/// table lists it (longest name first, so NIFTYNXT50 is not NIFTY).
#[pyfunction]
fn freeze_index_underlying(symbol: &str) -> PyResult<Option<&'static str>> {
    freeze::index_underlying(symbol).map_err(order_error)
}

/// Whether a contract is on an index, a stock or neither: `"index"`,
/// `"stock"` or `"other"`.
#[pyfunction]
fn freeze_contract_underlying(symbol: &str) -> PyResult<&'static str> {
    freeze::contract_underlying(symbol)
        .map(freeze::ContractUnderlying::code)
        .map_err(order_error)
}

/// NSE's quantity-freeze file, read from its text: `{"NIFTY": 1800, ...}`.
/// A file that does not fit raises `ValueError(code, line)`.
#[pyfunction]
fn freeze_parse_nse_file(text: &str) -> PyResult<BTreeMap<String, u64>> {
    freeze::parse_nse_freeze_file(text)
        .map(|file| file.limits().clone())
        .map_err(|error| PyValueError::new_err((error.fault.code(), error.line)))
}

/// The three freeze tables: `{"nse_index": {"NIFTY": 1800, ...}, ...}`.
#[pyfunction]
fn freeze_tables() -> PyResult<BTreeMap<&'static str, BTreeMap<String, u64>>> {
    let tables = freeze::tables().map_err(order_error)?;
    let units = |table: &freeze::FreezeTable| table.units.iter().cloned().collect();
    Ok(BTreeMap::from([
        ("nse_index", units(&tables.nse_index)),
        ("bse_index_options", units(&tables.bse_index_options)),
        ("bse_index_futures", units(&tables.bse_index_futures)),
    ]))
}

/// The static lot-size table, by underlying.
#[pyfunction]
fn lot_sizes() -> PyResult<BTreeMap<String, u64>> {
    lots::table().cloned().map_err(order_error)
}

/// The static lot size for an underlying, if the table has it.
#[pyfunction]
fn lot_size(underlying: &str) -> PyResult<Option<u64>> {
    lots::fallback_lot_size(underlying).map_err(order_error)
}

// ---------------------------------------------------------------------------
// Expiry and status
// ---------------------------------------------------------------------------

/// The weekly expiry weekday (Monday = 0) for each derivatives exchange.
#[pyfunction]
fn expiry_weekdays() -> PyResult<BTreeMap<String, u8>> {
    let table = expiry::expiry_weekdays().map_err(order_error)?;
    Ok(table
        .iter()
        .map(|(exchange, day)| (exchange.clone(), day.number_days_from_monday()))
        .collect())
}

/// The expiry date a contract's `expiry` text (`25NOV26`, `DEC26`) names.
#[pyfunction]
fn contract_expiry_date(expiry_text: &str, exchange: &str) -> PyResult<Option<String>> {
    expiry::contract_expiry_date(expiry_text, exchange)
        .map(|day| day.map(|day| day.to_string()))
        .map_err(order_error)
}

/// `day`, or the weekday before it that is not one of `holidays`.
#[pyfunction]
#[pyo3(signature = (day, holidays=Vec::new()))]
fn expiry_previous_trading_day(day: &str, holidays: Vec<String>) -> PyResult<String> {
    let closed = holidays
        .iter()
        .map(|text| date(text))
        .collect::<PyResult<Vec<Date>>>()?;
    expiry::previous_trading_day(date(day)?, &closed)
        .map(|found| found.to_string())
        .ok_or_else(|| PyValueError::new_err("invalid_date"))
}

/// The last `weekday` (Monday is 0) of a calendar month.
#[pyfunction]
fn expiry_last_weekday(year: i32, month: u8, weekday: u8) -> PyResult<String> {
    let month = time::Month::try_from(month).map_err(code_error("invalid_month"))?;
    let weekday = expiry::weekday_from_monday(weekday)
        .ok_or_else(|| PyValueError::new_err("invalid_weekday"))?;
    expiry::last_weekday_of_month(year, month, weekday)
        .map(|found| found.to_string())
        .ok_or_else(|| PyValueError::new_err("invalid_date"))
}

/// The stable status code for a broker's status spelling, with fill evidence.
#[pyfunction]
#[pyo3(signature = (raw, quantity=0, filled_quantity=0))]
fn order_status(raw: &str, quantity: i64, filled_quantity: i64) -> &'static str {
    OrderStatus::from_broker(raw, quantity, filled_quantity).code()
}

/// Every broker spelling the status table knows, with its status code.
#[pyfunction]
fn order_status_aliases() -> Vec<(&'static str, &'static str)> {
    OrderStatus::aliases()
        .iter()
        .map(|(alias, status)| (*alias, status.code()))
        .collect()
}

/// Every order status code, and whether it is terminal.
#[pyfunction]
fn order_status_codes() -> Vec<(&'static str, bool)> {
    OrderStatus::ALL
        .iter()
        .map(|status| (status.code(), status.is_terminal()))
        .collect()
}

pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(order_rules_evaluate, module)?)?;
    module.add_function(wrap_pyfunction!(order_stop_loss_limit_price, module)?)?;
    module.add_function(wrap_pyfunction!(order_market_price_cap, module)?)?;
    module.add_function(wrap_pyfunction!(order_instrument_kind, module)?)?;
    module.add_function(wrap_pyfunction!(order_normalise_type, module)?)?;
    module.add_function(wrap_pyfunction!(order_exit_open_quantity, module)?)?;
    module.add_function(wrap_pyfunction!(order_rules_table, module)?)?;
    module.add_function(wrap_pyfunction!(order_rule_ids, module)?)?;
    module.add_function(wrap_pyfunction!(order_rule, module)?)?;
    module.add_function(wrap_pyfunction!(order_rule_rows, module)?)?;
    module.add_function(wrap_pyfunction!(order_rules_broker, module)?)?;
    module.add_function(wrap_pyfunction!(tick_round, module)?)?;
    module.add_function(wrap_pyfunction!(charges_leg, module)?)?;
    module.add_function(wrap_pyfunction!(charges_classify_fill, module)?)?;
    module.add_function(wrap_pyfunction!(charges_practice_fill, module)?)?;
    module.add_function(wrap_pyfunction!(charges_exercise_stt, module)?)?;
    module.add_function(wrap_pyfunction!(charges_rates, module)?)?;
    module.add_function(wrap_pyfunction!(charges_rate, module)?)?;
    module.add_function(wrap_pyfunction!(charges_break_even, module)?)?;
    module.add_function(wrap_pyfunction!(freeze_quantity, module)?)?;
    module.add_function(wrap_pyfunction!(freeze_max_placeable, module)?)?;
    module.add_function(wrap_pyfunction!(freeze_slices, module)?)?;
    module.add_function(wrap_pyfunction!(freeze_admit, module)?)?;
    module.add_function(wrap_pyfunction!(freeze_tables, module)?)?;
    module.add_function(wrap_pyfunction!(freeze_contract_underlying, module)?)?;
    module.add_function(wrap_pyfunction!(freeze_index_underlying, module)?)?;
    module.add_function(wrap_pyfunction!(freeze_parse_nse_file, module)?)?;
    module.add_function(wrap_pyfunction!(lot_sizes, module)?)?;
    module.add_function(wrap_pyfunction!(lot_size, module)?)?;
    module.add_function(wrap_pyfunction!(expiry_weekdays, module)?)?;
    module.add_function(wrap_pyfunction!(contract_expiry_date, module)?)?;
    module.add_function(wrap_pyfunction!(expiry_previous_trading_day, module)?)?;
    module.add_function(wrap_pyfunction!(expiry_last_weekday, module)?)?;
    module.add_function(wrap_pyfunction!(order_status, module)?)?;
    module.add_function(wrap_pyfunction!(order_status_aliases, module)?)?;
    module.add_function(wrap_pyfunction!(order_status_codes, module)?)?;
    Ok(())
}
