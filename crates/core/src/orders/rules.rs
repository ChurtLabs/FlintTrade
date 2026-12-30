//! The dated order rules table and its evaluator.
//!
//! One table, `order_rules.json`, decides which orders the exchange or the
//! broker will refuse, which ones may be refused, and what a broker does to
//! an order on the way. Each row has a stable id, an authority (regulatory,
//! exchange, broker or FlintTrade's own product rule), a level (block, warn or
//! info), a scope, an effective-from date and a message template. Results are
//! ordered by level, then authority, then table order. Rows that share a
//! family are alternatives: the first matching row in table order decides.
//!
//! This is a port of `flinttrade_core.order_rules`. The table stays where the
//! Python backend and the React terminal read it; this module embeds the same
//! file. A result carries the row's id, level, source label and message
//! template, and the values for the template's placeholders as numbers. The
//! UI writes the words; nothing here formats text.
//!
//! An exchange that is not a FlintTrade exchange code, an unknown order type,
//! an index segment, or a derivative symbol that spells neither an option nor
//! a future is an [`OrderError`], never a guess. An exchange FlintTrade trades
//! that the table does not scope (NCDEX, NCO, CRYPTO) gets only the rows for
//! every exchange.

use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::{Map, Value};
use time::Date;

use super::symbol::{parse_future_symbol, parse_option_symbol};
use super::tick::{TickRounding, round_to_tick};
use super::{OrderError, parse_date, round_paise, rule_files};
use crate::Decimal;
use crate::codes::{Exchange, OrderType, Side};
use crate::instrument::{InstrumentKind as ListedKind, PriceSign};

const TABLE_NAME: &str = "order_rules.json";

crate::codes::codes! {
    /// How serious a rule result is.
    Level, "rule level" {
        /// The order is refused.
        Block => "block",
        /// The order goes through with a note.
        Warn => "warn",
        /// Explains what will happen to the order.
        Info => "info",
    }
}

crate::codes::codes! {
    /// Who a rule comes from, most binding first.
    Authority, "rule authority" {
        /// A regulator.
        Regulatory => "regulatory",
        /// An exchange.
        Exchange => "exchange",
        /// A broker.
        Broker => "broker",
        /// FlintTrade's own product rule.
        Product => "product",
    }
}

crate::codes::codes! {
    /// What a rule row checks.
    Check, "rule check" {
        /// The order type is refused outright.
        OrderTypeNotAllowed => "order_type_not_allowed",
        /// A stop-loss limit too far from its trigger.
        StopLimitGap => "stop_limit_gap",
        /// A stop-loss limit equal to its trigger.
        StopLimitAtTrigger => "stop_limit_at_trigger",
        /// An exit ticket on a position that is already flat.
        ExitPositionClosed => "exit_position_closed",
        /// An exit ticket larger than the open position.
        ExitQuantityCapped => "exit_quantity_capped",
        /// A limit price outside the band around the last price.
        PriceBand => "price_band",
        /// Orders per second per exchange (read by the rate limiter).
        OrderRate => "order_rate",
        /// A note that always applies in scope.
        Note => "note",
        /// A market order through a broker's API, which the exchange counts as
        /// an algo order and takes only while an auction takes market orders.
        AlgoMarketOrder => "algo_market_order",
        /// The worst price a simulated market order fills at.
        MarketPriceCap => "market_price_cap",
        /// Stop-loss and target placed as separate orders.
        SeparateStopLossTarget => "separate_stop_loss_target",
        /// Market orders need a trade in the contract today.
        NeedsTradeToday => "needs_trade_today",
        /// A broker's order budget (read by the budget counter).
        OrderBudget => "order_budget",
        /// Changes allowed to one order (read by the budget counter).
        ModificationCap => "modification_cap",
        /// A broker's intraday square-off time.
        SquareOff => "square_off",
        /// The Live acknowledgement (read by the Live switch).
        LiveAcknowledgement => "live_acknowledgement",
        /// A limit price outside the exchange's circuit limits.
        CircuitBand => "circuit_band",
        /// A broker's market-protection band.
        MarketBand => "market_band",
        /// A limit price outside the band the exchange keeps on both sides
        /// during one session.
        SessionBand => "session_band",
    }
}

impl Check {
    /// Checks that are not decided per order: the order rate limiter, the
    /// broker budget counters and the Live switch read their rows directly.
    #[must_use]
    pub const fn is_per_order(self) -> bool {
        !matches!(
            self,
            Self::OrderRate | Self::OrderBudget | Self::ModificationCap | Self::LiveAcknowledgement
        )
    }
}

crate::codes::codes! {
    /// The exchange family a rule is scoped to.
    VenueFamily, "exchange family" {
        /// NSE: cash, futures and options, currency.
        Nse => "NSE",
        /// BSE: cash, futures and options, currency.
        Bse => "BSE",
        /// MCX.
        Mcx => "MCX",
    }
}

crate::codes::codes! {
    /// What kind of contract an order is for.
    InstrumentKind, "instrument kind" {
        /// An option.
        OptionContract => "option",
        /// A future.
        Future => "future",
        /// A cash-market share or fund.
        Equity => "equity",
    }
}

/// The instruments a rule row covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeInstrument {
    /// Every instrument.
    All,
    /// Futures and options.
    Derivative,
    /// One kind.
    Kind(InstrumentKind),
}

/// One dated row of the rules table.
#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    /// Stable id, such as `bse-stop-limit-gap`.
    pub id: String,
    /// Who the rule comes from.
    pub authority: Authority,
    /// How serious a breach is.
    pub level: Level,
    /// The source label template; may hold `{broker_name}`.
    pub source: String,
    /// What the row checks.
    pub check: Check,
    /// Exchange family, or `None` for every exchange.
    pub exchange: Option<VenueFamily>,
    /// Broker key, or `all`.
    pub broker: String,
    /// Instruments covered.
    pub instrument: ScopeInstrument,
    /// Order types covered, or `None` for every type.
    pub order_types: Option<Vec<OrderType>>,
    /// Only on (true) or off (false) the contract's expiry day, or either.
    pub expiry_day: Option<bool>,
    /// Only these underlyings, upper-cased.
    pub underlying: Option<Vec<String>>,
    /// Only this product, upper-cased.
    pub product: Option<String>,
    /// Alternatives share a family; the first matching row decides.
    pub family: Option<String>,
    /// Brokers the row does not apply to.
    pub unless_broker: Vec<String>,
    /// First day in force.
    pub effective_from: Date,
    /// Last day in force, if it ended.
    pub effective_to: Option<Date>,
    /// The row's parameters, as the table writes them.
    pub parameters: Map<String, Value>,
    /// The message template, with `{placeholder}`s.
    pub message: String,
}

impl Rule {
    /// Whether the row applies on `on`.
    #[must_use]
    pub fn in_force(&self, on: Date) -> bool {
        self.effective_from <= on && self.effective_to.is_none_or(|to| on <= to)
    }

    fn decimal(&self, name: &'static str, default: Decimal) -> Result<Decimal, OrderError> {
        match self.parameters.get(name) {
            None => Ok(default),
            Some(value) => value_decimal(value).ok_or_else(|| OrderError::InvalidParameter {
                rule: self.id.clone(),
                name,
            }),
        }
    }

    fn parameter_values(&'static self) -> Vec<(&'static str, RuleValue)> {
        self.parameters
            .iter()
            .map(|(name, value)| (name.as_str(), RuleValue::Parameter(value_text(value))))
            .collect()
    }
}

/// A value for one placeholder in a rule's message template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleValue {
    /// An amount in rupees.
    Rupees(Decimal),
    /// A quantity in units.
    Quantity(i64),
    /// A broker's market-protection band.
    Band(MarketBand),
    /// A parameter of the row, as the table writes it.
    Parameter(String),
}

/// A broker's market-protection band around the last price.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarketBand {
    /// A rupee amount.
    Rupees(Decimal),
    /// A percentage of the last price.
    Percent(Decimal),
}

/// The one result shape every check returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleResult {
    /// The row's stable id.
    pub rule_id: &'static str,
    /// How serious it is.
    pub level: Level,
    /// Who the rule comes from.
    pub authority: Authority,
    /// The row's source label template; `{broker_name}` is the caller's to fill.
    pub source: &'static str,
    /// The row's message template.
    pub message: &'static str,
    /// Values for the template's placeholders, by name.
    pub values: Vec<(&'static str, RuleValue)>,
}

impl RuleResult {
    pub(crate) fn new(row: &'static Rule, values: Vec<(&'static str, RuleValue)>) -> Self {
        Self {
            rule_id: &row.id,
            level: row.level,
            authority: row.authority,
            source: &row.source,
            message: &row.message,
            values,
        }
    }
}

/// What the evaluator needs to know about one order.
///
/// `last_price` is the last traded price. The exchange measures a limit
/// price's range from its own reference, an average of the last trades, so a
/// range worked out from this price is close to the exchange's, not equal to
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderFacts {
    /// Contract symbol, such as `NIFTY25NOV2624000CE`.
    pub symbol: String,
    /// Exchange or segment as the order names it, such as `NFO`.
    pub exchange: String,
    /// Order type.
    pub order_type: OrderType,
    /// Buy or sell.
    pub action: Side,
    /// Whether the order said which side it is on. A change to an order may
    /// not; [`Self::action`] is then a stand-in, and no rule that reads the
    /// side refuses the change.
    pub side_known: bool,
    /// Limit price.
    pub price: Option<Decimal>,
    /// Stop-loss trigger.
    pub trigger_price: Option<Decimal>,
    /// Last traded price.
    pub last_price: Option<Decimal>,
    /// Broker key as the table names it (`dhan`, `kotakneo`, `practice`), or `all`.
    pub broker: String,
    /// Whether today is the contract's expiry day; worked out from an
    /// option's symbol when not given.
    pub expiry_day: Option<bool>,
    /// The ticket carries a stop-loss or target.
    pub has_stop_loss_or_target: bool,
    /// The instrument kind, when the caller knows it; else read from the symbol.
    pub instrument: Option<InstrumentKind>,
    /// Product code, upper-case, or empty.
    pub product: String,
    /// Whether the contract has traded today, when known.
    pub traded_today: Option<bool>,
    /// Minutes since IST midnight, for session-time rules.
    pub at_minutes: Option<u32>,
    /// The exchange's lower circuit limit.
    pub circuit_low: Option<Decimal>,
    /// The exchange's upper circuit limit.
    pub circuit_high: Option<Decimal>,
    /// Quantity in units.
    pub quantity: Option<i64>,
    /// An exit ticket, which only reduces a position.
    pub exit_only: bool,
    /// What an exit ticket may still close (see [`exit_open_quantity`]).
    pub open_quantity: Option<i64>,
}

impl OrderFacts {
    /// Facts with nothing known beyond the contract, order type and side.
    #[must_use]
    pub fn new(symbol: &str, exchange: &str, order_type: OrderType, action: Side) -> Self {
        Self {
            symbol: symbol.to_owned(),
            exchange: exchange.to_owned(),
            order_type,
            action,
            side_known: true,
            price: None,
            trigger_price: None,
            last_price: None,
            broker: "all".to_owned(),
            expiry_day: None,
            has_stop_loss_or_target: false,
            instrument: None,
            product: String::new(),
            traded_today: None,
            at_minutes: None,
            circuit_low: None,
            circuit_high: None,
            quantity: None,
            exit_only: false,
            open_quantity: None,
        }
    }
}

// ---------------------------------------------------------------------------
// The table
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct RawTable {
    rules: Vec<RawRule>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRule {
    id: String,
    authority: String,
    level: String,
    source: String,
    description: String,
    check: String,
    scope: RawScope,
    effective_from: String,
    effective_to: Option<String>,
    #[serde(default)]
    parameters: Option<Map<String, Value>>,
    message: String,
    #[serde(default)]
    family: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawScope {
    exchange: String,
    broker: String,
    instrument: String,
    order_types: Vec<String>,
    #[serde(default)]
    expiry_day: Option<bool>,
    #[serde(default)]
    underlying: Option<Vec<String>>,
    #[serde(default)]
    product: Option<String>,
    #[serde(default)]
    unless_broker: Option<Vec<String>>,
}

const SCOPE_BROKERS: &[&str] = &["all", "dhan", "kotakneo", "practice", "upstox"];

fn invalid(detail: String) -> OrderError {
    OrderError::TableInvalid {
        table: TABLE_NAME,
        detail,
    }
}

fn parse_rule(raw: RawRule) -> Result<Rule, OrderError> {
    let bad = |what: &str, value: &str| invalid(format!("{}: {what} {value:?}", raw.id));
    let exchange = match raw.scope.exchange.as_str() {
        "all" => None,
        other => Some(VenueFamily::from_code(other).map_err(|_| bad("exchange", other))?),
    };
    let instrument = match raw.scope.instrument.as_str() {
        "all" => ScopeInstrument::All,
        "derivative" => ScopeInstrument::Derivative,
        other => ScopeInstrument::Kind(
            InstrumentKind::from_code(other).map_err(|_| bad("instrument", other))?,
        ),
    };
    if !SCOPE_BROKERS.contains(&raw.scope.broker.as_str()) {
        return Err(bad("broker", &raw.scope.broker));
    }
    let order_types = if raw.scope.order_types.iter().any(|item| item == "all") {
        None
    } else {
        let mut types = Vec::new();
        for item in &raw.scope.order_types {
            types.push(OrderType::from_code(item).map_err(|_| bad("order type", item))?);
        }
        Some(types)
    };
    let effective_from = parse_date(&raw.effective_from)
        .ok_or_else(|| bad("effective_from", &raw.effective_from))?;
    let effective_to = match raw.effective_to.as_deref() {
        None | Some("") => None,
        Some(text) => Some(parse_date(text).ok_or_else(|| bad("effective_to", text))?),
    };
    if raw.description.trim().is_empty() || raw.message.trim().is_empty() {
        return Err(bad("text", "empty"));
    }
    Ok(Rule {
        authority: Authority::from_code(&raw.authority)
            .map_err(|_| bad("authority", &raw.authority))?,
        level: Level::from_code(&raw.level).map_err(|_| bad("level", &raw.level))?,
        check: Check::from_code(&raw.check).map_err(|_| bad("check", &raw.check))?,
        exchange,
        broker: raw.scope.broker,
        instrument,
        order_types,
        expiry_day: raw.scope.expiry_day,
        underlying: raw
            .scope
            .underlying
            .filter(|names| !names.is_empty())
            .map(|names| names.iter().map(|name| name.to_uppercase()).collect()),
        product: raw
            .scope
            .product
            .filter(|p| !p.is_empty())
            .map(|p| p.to_uppercase()),
        family: raw.family.filter(|f| !f.is_empty()),
        unless_broker: raw.scope.unless_broker.unwrap_or_default(),
        effective_from,
        effective_to,
        parameters: raw.parameters.unwrap_or_default(),
        message: raw.message,
        source: raw.source,
        id: raw.id,
    })
}

pub(super) fn parse_table(json: &str) -> Result<Vec<Rule>, OrderError> {
    let raw: RawTable = serde_json::from_str(json).map_err(|error| invalid(error.to_string()))?;
    let mut rules = Vec::with_capacity(raw.rules.len());
    for row in raw.rules {
        let rule = parse_rule(row)?;
        if rules.iter().any(|seen: &Rule| seen.id == rule.id) {
            return Err(invalid(format!("duplicate id {:?}", rule.id)));
        }
        rules.push(rule);
    }
    Ok(rules)
}

static TABLE: OnceLock<Result<Vec<Rule>, OrderError>> = OnceLock::new();

/// Every row of the table, in table order.
///
/// # Errors
///
/// [`OrderError::TableInvalid`] if the table did not parse.
pub fn rules() -> Result<&'static [Rule], OrderError> {
    TABLE
        .get_or_init(|| parse_table(rule_files::text(TABLE_NAME)))
        .as_deref()
        .map_err(Clone::clone)
}

/// The whole table as text: its rows and its `messages`.
#[must_use]
pub fn table_text() -> &'static str {
    rule_files::text(TABLE_NAME)
}

/// One row by its stable id.
///
/// # Errors
///
/// [`OrderError::UnknownRule`] when no row has that id.
pub fn rule_by_id(id: &str) -> Result<&'static Rule, OrderError> {
    rules()?
        .iter()
        .find(|row| row.id == id)
        .ok_or_else(|| OrderError::UnknownRule(id.to_owned()))
}

fn value_decimal(value: &Value) -> Option<Decimal> {
    let text = match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => return None,
    };
    text.parse::<Decimal>()
        .ok()
        .or_else(|| Decimal::from_scientific(&text).ok())
}

/// A parameter as the table writes it: a string as it is, a number in its
/// shortest form.
fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Reading an order
// ---------------------------------------------------------------------------

const NSE_VENUES: &[&str] = &["NSE", "NFO", "NSE_FO", "NSE_FNO", "NSE_EQ", "NSE_CM", "CDS"];
const BSE_VENUES: &[&str] = &["BSE", "BFO", "BSE_FO", "BSE_FNO", "BSE_EQ", "BCD"];
const QUOTE_ONLY_VENUES: &[&str] = &["NSE_INDEX", "BSE_INDEX", "MCX_INDEX", "GLOBAL_INDEX"];
const DERIVATIVE_VENUES: &[&str] = &[
    "NFO", "NSE_FO", "NSE_FNO", "BFO", "BSE_FO", "BSE_FNO", "MCX", "CDS", "BCD", "NCO",
];

/// The exchange family of an exchange or segment code.
///
/// # Errors
///
/// [`OrderError::QuoteOnly`] for an index segment and
/// [`OrderError::UnknownExchange`] for anything the table does not cover.
pub fn exchange_family(exchange: &str) -> Result<VenueFamily, OrderError> {
    let venue = exchange.trim().to_uppercase();
    if QUOTE_ONLY_VENUES.contains(&venue.as_str()) {
        return Err(OrderError::QuoteOnly(exchange.to_owned()));
    }
    if NSE_VENUES.contains(&venue.as_str()) {
        Ok(VenueFamily::Nse)
    } else if BSE_VENUES.contains(&venue.as_str()) {
        Ok(VenueFamily::Bse)
    } else if venue == "MCX" {
        Ok(VenueFamily::Mcx)
    } else {
        Err(OrderError::UnknownExchange(exchange.to_owned()))
    }
}

/// The exchange family whose rows apply to an order on `exchange`.
///
/// `None` for an exchange FlintTrade trades that the table does not scope
/// (NCDEX, NCO, CRYPTO): only the rows for every exchange apply there.
///
/// # Errors
///
/// [`OrderError::QuoteOnly`] for an index segment and
/// [`OrderError::UnknownExchange`] for anything that is not a FlintTrade
/// exchange code.
pub fn rule_venue(exchange: &str) -> Result<Option<VenueFamily>, OrderError> {
    match exchange_family(exchange) {
        Ok(family) => Ok(Some(family)),
        Err(OrderError::UnknownExchange(_)) => {
            match Exchange::from_code(exchange.trim().to_uppercase().as_str()) {
                Ok(code) if !code.is_quote_only() => Ok(None),
                _ => Err(OrderError::UnknownExchange(exchange.to_owned())),
            }
        }
        Err(error) => Err(error),
    }
}

/// Maps a broker or engine spelling onto MARKET, LIMIT, SL or SL-M.
///
/// # Errors
///
/// [`OrderError::UnknownOrderType`] for any other spelling, blank included.
pub fn normalise_order_type(value: &str) -> Result<OrderType, OrderError> {
    let token = value.trim().to_uppercase().replace(' ', "_");
    let code = match token.as_str() {
        "MARKET" | "MKT" => OrderType::Market,
        "LIMIT" | "LMT" => OrderType::Limit,
        "SL" | "SL-L" | "SL_LIMIT" | "STOP_LIMIT" | "STOP_LOSS" => OrderType::StopLimit,
        "SL-M" | "SLM" | "SL_M" | "STOP" | "STOP_LOSS_MARKET" => OrderType::StopMarket,
        _ => return Err(OrderError::UnknownOrderType(value.to_owned())),
    };
    Ok(code)
}

/// The broker key the table scopes rows by: lower case, with Practice's
/// other names folded into `practice`, and blank meaning `all`.
#[must_use]
pub fn rules_broker(broker: &str) -> String {
    let key = broker.trim().to_lowercase();
    match key.as_str() {
        "" => "all".to_owned(),
        "practice" | "sandbox" | "mock" => "practice".to_owned(),
        _ => key,
    }
}

/// A strike just before CE, PE, CALL or PUT, as in `NIFTY 24000 CE`.
fn strike_then_side(name: &str) -> bool {
    ["CE", "PE", "CALL", "PUT"].iter().any(|side| {
        let Some(rest) = name.strip_suffix(side) else {
            return false;
        };
        let rest = rest.strip_suffix(['-', '_', ' ']).unwrap_or(rest);
        rest.ends_with(|c: char| c.is_ascii_digit())
    })
}

/// The kind of contract a symbol names on an exchange.
///
/// On a derivatives exchange a symbol with a strike before CE or PE is an
/// option and a futures spelling is a future. A cash name such as RELIANCE
/// that happens to end in CE stays equity.
///
/// # Errors
///
/// [`OrderError::UnknownInstrument`] when a derivatives-exchange symbol
/// spells neither, [`OrderError::QuoteOnly`] on an index segment, and
/// [`OrderError::UnknownExchange`] for anything that is not a FlintTrade
/// exchange code (see [`rule_venue`]).
pub fn instrument_kind(symbol: &str, exchange: &str) -> Result<InstrumentKind, OrderError> {
    rule_venue(exchange)?;
    let name = symbol.trim().to_uppercase();
    let venue = exchange.trim().to_uppercase();
    if !DERIVATIVE_VENUES.contains(&venue.as_str()) {
        return Ok(InstrumentKind::Equity);
    }
    if parse_option_symbol(&name).is_some() || strike_then_side(&name) {
        return Ok(InstrumentKind::OptionContract);
    }
    if parse_future_symbol(&name).is_some() || name.ends_with("FUT") {
        return Ok(InstrumentKind::Future);
    }
    Err(OrderError::UnknownInstrument {
        symbol: symbol.to_owned(),
        exchange: exchange.to_owned(),
    })
}

/// The underlying named in an option or index-future spelling, else the
/// symbol itself (upper-cased).
#[must_use]
pub fn underlying_of(symbol: &str) -> String {
    let name = symbol.trim().to_uppercase();
    if let Some(parts) = parse_option_symbol(&name) {
        return parts.underlying;
    }
    for index in [
        "SENSEX50",
        "SENSEX",
        "BANKEX",
        "FOCIT",
        "BANKNIFTY",
        "FINNIFTY",
        "MIDCPNIFTY",
        "NIFTYNXT50",
        "NIFTY",
    ] {
        if name.starts_with(index) {
            return index.to_owned();
        }
    }
    name
}

/// The expiry date spelt in an option symbol, when it names a day.
///
/// A two-digit year of 69 or more is read as 19xx, as Python's `%y` does.
#[must_use]
pub fn contract_expiry(symbol: &str) -> Option<Date> {
    let parts = parse_option_symbol(symbol)?;
    let token: Vec<char> = parts.expiry.chars().collect();
    if token.len() < 7 || !token[..2].iter().all(char::is_ascii_digit) {
        return None;
    }
    let day: u8 = token[..2].iter().collect::<String>().parse().ok()?;
    let month = super::symbol::month_number(&token[2..5].iter().collect::<String>())?;
    let year_text: String = token[5..7].iter().collect();
    if !year_text.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let short: i32 = year_text.parse().ok()?;
    let year = if short >= 69 {
        1900 + short
    } else {
        2000 + short
    };
    let month = time::Month::try_from(month).ok()?;
    Date::from_calendar_date(year, month, day).ok()
}

/// Quantity an exit on `action` may close: the open size when the order
/// opposes the position, else 0.
#[must_use]
pub fn exit_open_quantity(net_quantity: i64, action: Side) -> i64 {
    match action {
        Side::Sell if net_quantity > 0 => net_quantity,
        Side::Buy if net_quantity < 0 => net_quantity.saturating_neg(),
        _ => 0,
    }
}

// ---------------------------------------------------------------------------
// Rule arithmetic
// ---------------------------------------------------------------------------

fn pct_of(value: Decimal, pct: Decimal) -> Result<Decimal, OrderError> {
    value
        .checked_mul(pct)
        .and_then(|product| product.checked_div(Decimal::ONE_HUNDRED))
        .ok_or(OrderError::Overflow)
}

/// The stop-loss gap parameters of a `stop_limit_gap` row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StopLimitGap {
    /// Largest gap as a percentage of the trigger.
    pub max_gap_pct: Decimal,
    /// The gap allowed at or below `flat_gap_up_to_trigger_inr`.
    pub min_gap_inr: Decimal,
    /// Triggers up to this price get the flat gap.
    pub flat_gap_up_to_trigger_inr: Decimal,
}

impl StopLimitGap {
    /// The parameters of a row, with the table's defaults.
    ///
    /// # Errors
    ///
    /// [`OrderError::InvalidParameter`] when a parameter is not a number.
    pub fn of(row: &Rule) -> Result<Self, OrderError> {
        Ok(Self {
            max_gap_pct: row.decimal("max_gap_pct", Decimal::from(20))?,
            min_gap_inr: row.decimal("min_gap_inr", Decimal::from(10))?,
            flat_gap_up_to_trigger_inr: row
                .decimal("flat_gap_up_to_trigger_inr", Decimal::from(50))?,
        })
    }
}

/// Largest allowed gap between a stop-loss limit and its trigger, in rupees.
///
/// # Errors
///
/// [`OrderError::Overflow`] for a trigger too large for the maths.
pub fn max_stop_limit_gap(trigger: Decimal, gap: &StopLimitGap) -> Result<Decimal, OrderError> {
    if trigger <= gap.flat_gap_up_to_trigger_inr {
        return Ok(gap.min_gap_inr);
    }
    Ok(round_paise(pct_of(trigger, gap.max_gap_pct)?))
}

/// The price band parameters of a `price_band` row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PriceBand {
    /// Band width as a percentage of the reference price.
    pub band_pct: Decimal,
    /// The narrowest band, in rupees.
    pub min_band_inr: Decimal,
}

impl PriceBand {
    /// The parameters of a row, with the table's defaults.
    ///
    /// # Errors
    ///
    /// [`OrderError::InvalidParameter`] when a parameter is not a number.
    pub fn of(row: &Rule) -> Result<Self, OrderError> {
        Ok(Self {
            band_pct: row.decimal("band_pct", Decimal::from(40))?,
            min_band_inr: row.decimal("min_band_inr", Decimal::from(20))?,
        })
    }
}

/// The band around `reference`: the larger of the percentage and the rupee
/// floor, never below 5 paise, rounded to the paisa.
///
/// # Errors
///
/// [`OrderError::Overflow`] for a reference too large for the maths.
pub fn price_band(reference: Decimal, band: &PriceBand) -> Result<(Decimal, Decimal), OrderError> {
    let width = pct_of(reference, band.band_pct)?.max(band.min_band_inr);
    let floor = Decimal::new(5, 2);
    let low = reference
        .checked_sub(width)
        .ok_or(OrderError::Overflow)?
        .max(floor);
    let high = reference.checked_add(width).ok_or(OrderError::Overflow)?;
    Ok((round_paise(low), round_paise(high)))
}

/// The worst price a simulated market order may fill at (Practice and
/// backtests): the last price moved by the `practice-market-price-cap` row's
/// percentage against the order, rounded to the paisa. The move is a share of
/// the price's size, so it is against the order below zero too (a commodity
/// future): a buy at -10 caps at -9.70, not -10.30.
///
/// # Errors
///
/// [`OrderError::UnknownRule`] if the table lost that row.
pub fn market_price_cap(reference: Decimal, action: Side) -> Result<Decimal, OrderError> {
    let row = rule_by_id("practice-market-price-cap")?;
    let pct = row.decimal("cap_pct", Decimal::from(3))?;
    let step = pct
        .checked_div(Decimal::ONE_HUNDRED)
        .ok_or(OrderError::Overflow)?;
    let shift = reference
        .abs()
        .checked_mul(step)
        .ok_or(OrderError::Overflow)?;
    let capped = match action {
        Side::Buy => reference.checked_add(shift),
        Side::Sell => reference.checked_sub(shift),
    }
    .ok_or(OrderError::Overflow)?;
    Ok(round_paise(capped))
}

/// A broker's market-protection band for `reference`, from a `market_band`
/// row's tiers: the first tier whose upper bound is above the price.
///
/// `None` when no tier covers the price.
///
/// # Errors
///
/// [`OrderError::InvalidParameter`] when the tiers are malformed.
pub fn market_band(
    row: &Rule,
    reference: Decimal,
    option: bool,
) -> Result<Option<MarketBand>, OrderError> {
    let name = if option {
        "option_tiers"
    } else {
        "other_tiers"
    };
    let malformed = || OrderError::InvalidParameter {
        rule: row.id.clone(),
        name,
    };
    let Some(tiers) = row.parameters.get(name) else {
        return Ok(None);
    };
    let tiers = tiers.as_array().ok_or_else(malformed)?;
    for tier in tiers {
        let [upper, value, unit] = tier.as_array().map(Vec::as_slice).ok_or_else(malformed)? else {
            return Err(malformed());
        };
        let covers = match upper {
            Value::Null => true,
            other => reference < value_decimal(other).ok_or_else(malformed)?,
        };
        if covers {
            let amount = value_decimal(value).ok_or_else(malformed)?;
            return match unit.as_str() {
                Some("inr") => Ok(Some(MarketBand::Rupees(amount))),
                Some("pct") => Ok(Some(MarketBand::Percent(amount))),
                _ => Err(malformed()),
            };
        }
    }
    Ok(None)
}

fn minutes(hhmm: &str) -> Option<u32> {
    let (hours, rest) = hhmm.split_once(':').unwrap_or((hhmm, ""));
    let hours: u32 = hours.trim().parse().ok()?;
    let mins: u32 = if rest.is_empty() {
        0
    } else {
        rest.trim().parse().ok()?
    };
    hours.checked_mul(60)?.checked_add(mins)
}

/// Whether an `algo_market_order` row lets this order through: a plain
/// market order, on a venue with a pre-open, at a known time inside one of
/// the row's `auction_windows` in force on `on`. A stop is never an auction
/// order, and currency trades from 09:00 with no pre-open.
fn in_auction_window(row: &Rule, facts: &OrderFacts, on: Date) -> Result<bool, OrderError> {
    let Some(windows) = row.parameters.get("auction_windows") else {
        return Ok(false);
    };
    let malformed = || OrderError::InvalidParameter {
        rule: row.id.clone(),
        name: "auction_windows",
    };
    let venue = facts.exchange.trim().to_uppercase();
    let mut inside = false;
    for window in windows.as_array().ok_or_else(malformed)? {
        let text = |name: &str| window.get(name).and_then(Value::as_str);
        let from = text("from").and_then(minutes).ok_or_else(malformed)?;
        let to = text("to").and_then(minutes).ok_or_else(malformed)?;
        let since = text("effective_from")
            .and_then(parse_date)
            .ok_or_else(malformed)?;
        inside |= since <= on && facts.at_minutes.is_some_and(|at| (from..to).contains(&at));
    }
    Ok(inside && facts.order_type == OrderType::Market && !matches!(venue.as_str(), "CDS" | "BCD"))
}

// ---------------------------------------------------------------------------
// Evaluator
// ---------------------------------------------------------------------------

struct Context {
    venue: Option<VenueFamily>,
    kind: InstrumentKind,
    expiry_day: bool,
    sign: PriceSign,
}

/// Which side of zero an order's prices may lie: any side for a commodity
/// future ([`PriceSign::of`]), else above zero.
#[must_use]
pub fn order_price_sign(exchange: &str, kind: InstrumentKind) -> PriceSign {
    let Ok(exchange) = Exchange::from_code(exchange.trim().to_uppercase().as_str()) else {
        return PriceSign::Positive;
    };
    match kind {
        InstrumentKind::Future => PriceSign::of(exchange, ListedKind::Future),
        InstrumentKind::OptionContract | InstrumentKind::Equity => PriceSign::Positive,
    }
}

fn context(facts: &OrderFacts, on: Date) -> Result<Context, OrderError> {
    let venue = rule_venue(&facts.exchange)?;
    let kind = match facts.instrument {
        Some(kind) => kind,
        None => instrument_kind(&facts.symbol, &facts.exchange)?,
    };
    let expiry_day = match facts.expiry_day {
        Some(known) => known,
        None if kind == InstrumentKind::OptionContract => {
            contract_expiry(&facts.symbol).is_some_and(|expiry| expiry == on)
        }
        None => false,
    };
    Ok(Context {
        venue,
        kind,
        expiry_day,
        sign: order_price_sign(&facts.exchange, kind),
    })
}

fn scope_matches(row: &Rule, facts: &OrderFacts, context: &Context, order_type: OrderType) -> bool {
    if row
        .exchange
        .is_some_and(|family| Some(family) != context.venue)
    {
        return false;
    }
    if row.broker != "all" && row.broker != facts.broker {
        return false;
    }
    if row.unless_broker.contains(&facts.broker) {
        return false;
    }
    let instrument_ok = match row.instrument {
        ScopeInstrument::All => true,
        ScopeInstrument::Derivative => context.kind != InstrumentKind::Equity,
        ScopeInstrument::Kind(kind) => kind == context.kind,
    };
    if !instrument_ok {
        return false;
    }
    if row
        .product
        .as_ref()
        .is_some_and(|product| facts.product.to_uppercase() != *product)
    {
        return false;
    }
    if row
        .underlying
        .as_ref()
        .is_some_and(|names| !names.contains(&underlying_of(&facts.symbol)))
    {
        return false;
    }
    if row
        .order_types
        .as_ref()
        .is_some_and(|types| !types.contains(&order_type))
    {
        return false;
    }
    row.expiry_day
        .is_none_or(|wanted| wanted == context.expiry_day)
}

/// A price the contract can trade at, or `None`: a price at or below zero
/// is no price except on a commodity future, where it is real.
fn priced(value: Option<Decimal>, sign: PriceSign) -> Option<Decimal> {
    value.filter(|v| sign.allows(*v))
}

fn evaluate_row(
    row: &'static Rule,
    facts: &OrderFacts,
    context: &Context,
    on: Date,
) -> Result<Option<RuleResult>, OrderError> {
    let hit = |values| Ok(Some(RuleResult::new(row, values)));
    match row.check {
        Check::OrderTypeNotAllowed => hit(Vec::new()),
        Check::StopLimitGap => {
            let (Some(trigger), Some(limit)) = (
                priced(facts.trigger_price, context.sign),
                priced(facts.price, context.sign),
            ) else {
                return Ok(None);
            };
            let gap = max_stop_limit_gap(trigger, &StopLimitGap::of(row)?)?;
            let distance = limit
                .checked_sub(trigger)
                .ok_or(OrderError::Overflow)?
                .abs();
            if distance <= gap {
                return Ok(None);
            }
            hit(vec![("max_gap", RuleValue::Rupees(gap))])
        }
        Check::ExitPositionClosed | Check::ExitQuantityCapped => {
            let Some(open) = facts.open_quantity.filter(|_| facts.exit_only) else {
                return Ok(None);
            };
            if row.check == Check::ExitPositionClosed {
                return if open < 1 { hit(Vec::new()) } else { Ok(None) };
            }
            match facts.quantity {
                Some(quantity) if open >= 1 && quantity > open => {
                    hit(vec![("qty", RuleValue::Quantity(open))])
                }
                _ => Ok(None),
            }
        }
        Check::StopLimitAtTrigger => match (facts.trigger_price, facts.price) {
            (Some(trigger), Some(limit)) if limit == trigger => hit(Vec::new()),
            _ => Ok(None),
        },
        Check::PriceBand => {
            // The exchange ranges a stop's limit when the stop triggers, and
            // the price then is the trigger's.
            let reference = match facts.order_type {
                OrderType::StopLimit => facts.trigger_price,
                _ => facts.last_price,
            };
            let (Some(reference), Some(limit)) = (
                priced(reference, context.sign),
                priced(facts.price, context.sign),
            ) else {
                return Ok(None);
            };
            let (low, high) = price_band(reference, &PriceBand::of(row)?)?;
            // Only a buy above the range or a sell below it is refused; the
            // other side waits in the book.
            let outside = match facts.action {
                _ if !facts.side_known => limit < low || limit > high,
                Side::Buy => limit > high,
                Side::Sell => limit < low,
            };
            if !outside {
                return Ok(None);
            }
            let mut result = RuleResult::new(
                row,
                vec![
                    ("low", RuleValue::Rupees(low)),
                    ("high", RuleValue::Rupees(high)),
                ],
            );
            if (facts.exit_only || !facts.side_known) && result.level == Level::Block {
                // The range here is an estimate, and an estimate never keeps
                // a position open.
                result.level = Level::Warn;
            }
            Ok(Some(result))
        }
        Check::AlgoMarketOrder => {
            if in_auction_window(row, facts, on)? {
                Ok(None)
            } else {
                hit(Vec::new())
            }
        }
        Check::Note | Check::MarketPriceCap => hit(row.parameter_values()),
        Check::SeparateStopLossTarget => {
            if facts.has_stop_loss_or_target {
                hit(Vec::new())
            } else {
                Ok(None)
            }
        }
        Check::CircuitBand => {
            let (Some(low), Some(high), Some(limit)) =
                (facts.circuit_low, facts.circuit_high, facts.price)
            else {
                return Ok(None);
            };
            if low <= Decimal::ZERO || high < low || (low <= limit && limit <= high) {
                return Ok(None);
            }
            hit(vec![
                ("low", RuleValue::Rupees(low)),
                ("high", RuleValue::Rupees(high)),
            ])
        }
        Check::SessionBand => {
            let time = |name: &'static str| {
                let text = row.parameters.get(name).and_then(Value::as_str);
                text.and_then(|text| Some((text, minutes(text)?)))
                    .ok_or_else(|| OrderError::InvalidParameter {
                        rule: row.id.clone(),
                        name,
                    })
            };
            let ((_, from), (until, to)) = (time("from")?, time("to")?);
            if !facts.at_minutes.is_some_and(|at| (from..to).contains(&at)) {
                return Ok(None);
            }
            let (Some(reference), Some(limit)) = (
                priced(facts.last_price, context.sign),
                priced(facts.price, context.sign),
            ) else {
                return Ok(None);
            };
            let band = PriceBand {
                band_pct: row.decimal("band_pct", Decimal::from(3))?,
                min_band_inr: Decimal::ZERO,
            };
            let (low, high) = price_band(reference, &band)?;
            if low <= limit && limit <= high {
                return Ok(None);
            }
            hit(vec![
                ("low", RuleValue::Rupees(low)),
                ("high", RuleValue::Rupees(high)),
                ("to", RuleValue::Parameter(until.to_owned())),
            ])
        }
        Check::MarketBand => {
            let Some(reference) = priced(facts.last_price, context.sign) else {
                return Ok(None);
            };
            let option = context.kind == InstrumentKind::OptionContract;
            let value = match market_band(row, reference, option)? {
                Some(band) => RuleValue::Band(band),
                None => RuleValue::Parameter(String::new()),
            };
            hit(vec![("band", value)])
        }
        Check::NeedsTradeToday => {
            if facts.traded_today == Some(false) {
                hit(Vec::new())
            } else {
                Ok(None)
            }
        }
        Check::SquareOff => {
            let Some(at) = facts.at_minutes else {
                return Ok(None);
            };
            let parameter = |name: &'static str| OrderError::InvalidParameter {
                rule: row.id.clone(),
                name,
            };
            let cutoff = match row.parameters.get("square_off_from") {
                None => minutes("15:25"),
                Some(value) => value.as_str().and_then(minutes),
            }
            .ok_or_else(|| parameter("square_off_from"))?;
            let lead = match row.parameters.get("warn_minutes_before") {
                None => Some(5),
                Some(value) => value.as_u64().and_then(|v| u32::try_from(v).ok()),
            }
            .ok_or_else(|| parameter("warn_minutes_before"))?;
            if at < cutoff.saturating_sub(lead) {
                return Ok(None);
            }
            hit(row.parameter_values())
        }
        Check::OrderRate
        | Check::OrderBudget
        | Check::ModificationCap
        | Check::LiveAcknowledgement => Ok(None),
    }
}

/// A block on a plain market or stop-market option order makes the
/// market-fill notes moot, so they are dropped.
const OPTION_TYPE_REFUSALS: &[&str] = &[
    "options-market-order-not-sent",
    "nse-options-stop-market-discontinued",
    "options-stop-market-not-sent",
];
const REFUSED_FILL_INFO: &[&str] = &[
    "practice-market-price-cap",
    "dhan-market-price-protection",
    "kotak-market-price-protection",
];

/// Every rule result for one order on `on`, most serious first.
///
/// # Errors
///
/// [`OrderError`] when the order's exchange or instrument cannot be read, or
/// a row's parameters are malformed. A refusal to answer is never an empty
/// list.
pub fn evaluate(facts: &OrderFacts, on: Date) -> Result<Vec<RuleResult>, OrderError> {
    let rows = rules()?;
    let context = context(facts, on)?;
    let mut scored: Vec<((usize, usize, usize), RuleResult)> = Vec::new();
    let mut settled: Vec<&str> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        if !row.check.is_per_order() {
            continue;
        }
        if row
            .family
            .as_deref()
            .is_some_and(|family| settled.contains(&family))
        {
            continue;
        }
        if !row.in_force(on) || !scope_matches(row, facts, &context, facts.order_type) {
            continue;
        }
        if let Some(family) = row.family.as_deref() {
            // The first matching row of a family decides it, even when it passes.
            settled.push(family);
        }
        if let Some(result) = evaluate_row(row, facts, &context, on)? {
            let key = (
                rank(Level::ALL, result.level),
                rank(Authority::ALL, row.authority),
                index,
            );
            scored.push((key, result));
        }
    }
    scored.sort_by_key(|(key, _)| *key);
    let results: Vec<RuleResult> = scored.into_iter().map(|(_, result)| result).collect();
    let refused = results.iter().any(|result| {
        result.level == Level::Block && OPTION_TYPE_REFUSALS.contains(&result.rule_id)
    });
    Ok(if refused {
        results
            .into_iter()
            .filter(|result| !REFUSED_FILL_INFO.contains(&result.rule_id))
            .collect()
    } else {
        results
    })
}

fn rank<T: PartialEq>(all: &[T], value: T) -> usize {
    all.iter()
        .position(|item| *item == value)
        .unwrap_or(all.len())
}

/// Only the results that refuse the order.
#[must_use]
pub fn blocking(results: &[RuleResult]) -> Vec<&RuleResult> {
    results
        .iter()
        .filter(|result| result.level == Level::Block)
        .collect()
}

/// Limit price for a protective stop-loss leg.
///
/// The limit sits past `trigger` in the exit direction (below it for a sell,
/// above it for a buy) by the widest buffer every matching exchange row
/// allows: the stop-loss gap and the price band, the band measured from the
/// trigger because that is where the last price stands when the stop fires.
/// Where no exchange row applies, the default buffer of the
/// `stop_limit_at_trigger` row is used, as a share of the trigger's size. The
/// limit is rounded to `tick` toward the trigger so it never leaves the
/// allowed range; a sell limit never falls below one tick, except on a
/// commodity future, whose price may go below zero.
///
/// `broker` is the table's broker key ([`rules_broker`]); `product` is the
/// product code or empty.
///
/// # Errors
///
/// [`OrderError::InvalidTick`] for a tick that is not positive, and the
/// errors of [`instrument_kind`] for a contract that cannot be read.
#[allow(clippy::too_many_arguments)]
pub fn stop_loss_limit_price(
    symbol: &str,
    exchange: &str,
    exit_action: Side,
    trigger: Decimal,
    broker: &str,
    product: &str,
    tick: Decimal,
    on: Date,
) -> Result<Decimal, OrderError> {
    if tick <= Decimal::ZERO {
        return Err(OrderError::InvalidTick);
    }
    let mut facts = OrderFacts::new(symbol, exchange, OrderType::StopLimit, exit_action);
    facts.price = Some(trigger);
    facts.trigger_price = Some(trigger);
    facts.last_price = Some(trigger);
    facts.broker = if broker.is_empty() {
        "all".to_owned()
    } else {
        broker.to_owned()
    };
    facts.product = product.to_uppercase();
    let context = context(&facts, on)?;
    let mut limits: Vec<Decimal> = Vec::new();
    let mut default_pct: Option<Decimal> = None;
    let mut settled: Vec<&str> = Vec::new();
    for row in rules()? {
        if !matches!(
            row.check,
            Check::StopLimitGap | Check::PriceBand | Check::StopLimitAtTrigger
        ) {
            continue;
        }
        if row
            .family
            .as_deref()
            .is_some_and(|family| settled.contains(&family))
        {
            continue;
        }
        if !row.in_force(on) || !scope_matches(row, &facts, &context, OrderType::StopLimit) {
            continue;
        }
        if let Some(family) = row.family.as_deref() {
            settled.push(family);
        }
        match row.check {
            Check::StopLimitGap => {
                limits.push(max_stop_limit_gap(trigger, &StopLimitGap::of(row)?)?)
            }
            Check::PriceBand => {
                let (low, high) = price_band(trigger, &PriceBand::of(row)?)?;
                limits.push(match exit_action {
                    Side::Sell => trigger - low,
                    Side::Buy => high - trigger,
                });
            }
            _ => default_pct = Some(row.decimal("default_buffer_pct", Decimal::ZERO)?),
        }
    }
    let buffer = match limits.iter().min() {
        Some(least) => *least,
        None => {
            // A share of the trigger's size, so below zero the buffer still
            // points away from the trigger in the exit direction.
            let size = match context.sign {
                PriceSign::Any => trigger.abs(),
                PriceSign::Positive => trigger,
            };
            pct_of(size, default_pct.unwrap_or(Decimal::ZERO))?
        }
    };
    let limit = match exit_action {
        Side::Sell => {
            let raw = trigger.checked_sub(buffer).ok_or(OrderError::Overflow)?;
            let rounded = round_to_tick(raw, tick, TickRounding::Up)?;
            match context.sign {
                PriceSign::Positive => rounded.max(tick),
                PriceSign::Any => rounded,
            }
        }
        Side::Buy => {
            let raw = trigger.checked_add(buffer).ok_or(OrderError::Overflow)?;
            round_to_tick(raw, tick, TickRounding::Down)?
        }
    };
    let mut rounded =
        limit.round_dp_with_strategy(2, rust_decimal::RoundingStrategy::MidpointNearestEven);
    rounded.rescale(2);
    Ok(rounded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_table_parses() {
        let rows = rules().expect("table");
        assert!(rows.len() >= 20);
        assert!(rows.iter().all(|row| !row.id.is_empty()));
    }

    #[test]
    fn unknown_inputs_fail_closed() {
        assert!(matches!(
            exchange_family("XYZ"),
            Err(OrderError::UnknownExchange(_))
        ));
        assert!(matches!(
            exchange_family("NSE_INDEX"),
            Err(OrderError::QuoteOnly(_))
        ));
        assert!(matches!(
            normalise_order_type("BRACKET"),
            Err(OrderError::UnknownOrderType(_))
        ));
        assert!(matches!(
            normalise_order_type(""),
            Err(OrderError::UnknownOrderType(_))
        ));
        assert!(matches!(
            instrument_kind("RELIANCE", "NFO"),
            Err(OrderError::UnknownInstrument { .. })
        ));
        assert_eq!(
            instrument_kind("RELIANCE", "NSE"),
            Ok(InstrumentKind::Equity)
        );
    }

    #[test]
    fn traded_exchanges_outside_the_table_get_the_every_exchange_rows() {
        for exchange in ["CRYPTO", "NCO", "ncdex"] {
            assert_eq!(rule_venue(exchange), Ok(None), "{exchange}");
        }
        assert_eq!(rule_venue("BFO"), Ok(Some(VenueFamily::Bse)));
        for exchange in ["", "XYZ", "BSE_INDEX", "GLOBAL_INDEX"] {
            assert!(rule_venue(exchange).is_err(), "{exchange}");
        }
        let on = time::macros::date!(2026 - 11 - 22);
        let mut facts = OrderFacts::new("BTCUSD", "CRYPTO", OrderType::Market, Side::Buy);
        facts.broker = "practice".to_owned();
        let ids: Vec<&str> = evaluate(&facts, on)
            .expect("crypto")
            .iter()
            .map(|result| result.rule_id)
            .collect();
        assert_eq!(ids, ["practice-market-price-cap"]);
        let facts = OrderFacts::new("GOLD", "NCO", OrderType::Limit, Side::Buy);
        assert!(matches!(
            evaluate(&facts, on),
            Err(OrderError::UnknownInstrument { .. })
        ));
    }

    fn d(text: &str) -> Decimal {
        text.parse().expect("decimal")
    }

    #[test]
    fn only_commodity_futures_price_below_zero() {
        let on = time::macros::date!(2026 - 12 - 14);
        assert_eq!(
            order_price_sign("MCX", InstrumentKind::Future),
            PriceSign::Any
        );
        assert_eq!(
            order_price_sign(" mcx ", InstrumentKind::Future),
            PriceSign::Any
        );
        for (exchange, kind) in [
            ("MCX", InstrumentKind::OptionContract),
            ("NFO", InstrumentKind::Future),
            ("NSE", InstrumentKind::Equity),
            ("XYZ", InstrumentKind::Future),
        ] {
            assert_eq!(order_price_sign(exchange, kind), PriceSign::Positive);
        }

        // A negative last price is a real price on an MCX future, so the
        // broker's market band is worked out from it.
        let band = |symbol: &str, exchange: &str| {
            let mut facts = OrderFacts::new(symbol, exchange, OrderType::Market, Side::Buy);
            facts.broker = "kotakneo".to_owned();
            facts.last_price = Some(d("-37.63"));
            evaluate(&facts, on)
                .expect("evaluates")
                .iter()
                .any(|result| result.rule_id == "kotak-market-price-protection")
        };
        assert!(band("CRUDEOIL26DECFUT", "MCX"));
        // Everywhere else it is no price, as before.
        assert!(!band("NIFTY26DECFUT", "NFO"));
        assert!(!band("RELIANCE", "NSE"));

        // A protective sell on a future priced below zero sits below its
        // trigger by the default buffer (5% of the trigger's size).
        assert_eq!(
            stop_loss_limit_price(
                "CRUDEOIL26DECFUT",
                "MCX",
                Side::Sell,
                d("-10"),
                "",
                "",
                d("1"),
                on,
            ),
            Ok(d("-10.00"))
        );
        assert_eq!(
            stop_loss_limit_price(
                "CRUDEOIL26DECFUT",
                "MCX",
                Side::Sell,
                d("-20"),
                "",
                "",
                d("0.5"),
                on,
            ),
            Ok(d("-21.00"))
        );
        assert_eq!(
            stop_loss_limit_price(
                "CRUDEOIL26DECFUT",
                "MCX",
                Side::Buy,
                d("-20"),
                "",
                "",
                d("0.5"),
                on,
            ),
            Ok(d("-19.00"))
        );
        // On any other contract a sell limit never falls below one tick.
        assert_eq!(
            stop_loss_limit_price(
                "NIFTY26DECFUT",
                "NFO",
                Side::Sell,
                d("1"),
                "",
                "",
                d("0.05"),
                on,
            ),
            Ok(d("0.05"))
        );
        assert_eq!(
            stop_loss_limit_price(
                "NIFTY26DECFUT",
                "NFO",
                Side::Sell,
                d("0.05"),
                "",
                "",
                d("0.05"),
                on,
            ),
            Ok(d("0.05"))
        );
    }

    #[test]
    fn the_market_price_cap_moves_against_the_order_below_zero() {
        assert_eq!(market_price_cap(d("-10"), Side::Buy), Ok(d("-9.70")));
        assert_eq!(market_price_cap(d("-10"), Side::Sell), Ok(d("-10.30")));
        assert_eq!(market_price_cap(d("100"), Side::Buy), Ok(d("103.00")));
        assert_eq!(market_price_cap(d("100"), Side::Sell), Ok(d("97.00")));
    }
}
