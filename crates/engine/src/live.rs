//! Admission: the checks every submit route runs before anything is placed,
//! and the account reads the Live checks need.
//!
//! - [`OrderBody`]: one order read from a request body, refusing what it
//!   cannot read (a quantity that is not a whole number, a price that is
//!   not a number, `order_type` and `pricetype` that disagree).
//! - [`rule_refusal`]: the shared order rules for the broker (HTTP 400
//!   `order_rule_blocked`).
//! - [`quantity_refusal`]: whole lots and the freeze cap, from the broker's
//!   contract file and never from the order (HTTP 400 `quantity_admission`),
//!   then FlintTrade's own limit in lots (HTTP 400 `order_lots_limit`).
//! - [`decision_check`]: the decision model's verdict, a warning on the
//!   user's own order; a denial (HTTP 403
//!   `decision_model_denied`) or a clamp (HTTP 409 `decision_model_clamp`)
//!   stops before the safety layers and the Practice book. With no model
//!   bound it reads as down, which refuses every place it is asked about.
//! - [`safety_refusal`]: the five layers and, for a new entry, the
//!   account's overtrading guard (HTTP 403).

use std::collections::BTreeSet;
use std::sync::Arc;

use std::str::FromStr;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Exchange, OrderType, Product, Side};
use flinttrade_core::instrument::SymbolStyle;
use flinttrade_core::instrument::symbol::parse_contract;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::freeze::{QuantityRefusal, admit_quantity};
use flinttrade_core::orders::listing::ContractTerms;
use flinttrade_core::orders::lots::{LotLimits, Trader};
use flinttrade_core::orders::rules::{OrderFacts, blocking, evaluate, rules_broker};
use flinttrade_core::orders::tick::{TickRounding, is_on_tick, round_to_tick};
use flinttrade_core::safety::closed::{Carried, Fill};
use flinttrade_core::safety::daily::{self, Effect, Latch, StoredState};
use flinttrade_core::safety::kill::KillSwitch;
use flinttrade_core::safety::order::PriceGuard;
use flinttrade_core::safety::overtrading::{OvertradingGuards, OvertradingRefusal};
use flinttrade_core::safety::position::{is_strict_reduction, lenient_quantity};
use flinttrade_core::safety::shock::{self, Leg};
use flinttrade_core::safety::{
    self, MarketContext, OrderCheckInputs, OrderFields, PositionFields, SafetyConfig,
};
use flinttrade_core::session::{Calendar, Venue};
use http::StatusCode;
use serde_json::{Value, json};
use time::Date;

use crate::Body;
use crate::http::Response;
use crate::parts::Part;
use crate::session::Mode;
use crate::words;

/// The reason a down decision model gives.
pub const DECISION_MODEL_DOWN: &str = "Not placed. Decision model is down. Start it from Status.";

/// The start of a refusal that gives the model's own reason.
pub const DECISION_MODEL_DENIED: &str = "Not placed. Decision model denied this order: ";

/// A refusal's reason as a warning on an order that goes on.
fn warning_words(reason: &str) -> String {
    use crate::decision::{BUSY, NOTE_REFUSED, NOTE_TOO_LONG};
    if let Some(why) = reason.strip_prefix(DECISION_MODEL_DENIED) {
        return format!("Decision model: {why}");
    }
    match reason {
        BUSY => "Decision model is busy, so your note wasn't checked.",
        NOTE_TOO_LONG => "Your note is too long for the decision model, so it wasn't checked.",
        NOTE_REFUSED => "Decision model couldn't read your note.",
        _ => "Decision model is down, so your note wasn't checked.",
    }
    .to_owned()
}

/// What the decision model is asked about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    /// Contract symbol.
    pub symbol: String,
    /// Exchange.
    pub exchange: String,
    /// Buy or sell.
    pub side: Side,
    /// Units asked for.
    pub quantity: i64,
    /// Product.
    pub product: Product,
    /// Order type.
    pub order_type: OrderType,
    /// The mode it would be placed in.
    pub mode: Mode,
    /// Who proposes it; fixed by the route, never by the body.
    pub source: &'static str,
    /// The operator's note, the only free text the model reads.
    pub note: String,
}

impl Proposal {
    /// Whether the user placed it themselves.
    #[must_use]
    pub fn from_user(&self) -> bool {
        self.source == Trader::User.code()
    }
}

/// The decision model's typed verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    /// Whether anything may continue.
    pub allow: bool,
    /// Why, in the desk's words.
    pub reason: String,
    /// The most it allows, when it says.
    pub max_quantity: Option<i64>,
    /// The quantity it allows now.
    pub applied_quantity: i64,
}

/// The decision model: admits or refuses one proposal. It places nothing.
pub trait DecisionModel: Send + Sync {
    /// The verdict on `proposal`.
    fn admit(&self, proposal: &Proposal) -> Verdict;

    /// Whether it would refuse every AI order now, as none is connected or
    /// the one that is can't answer.
    fn is_down(&self) -> bool {
        false
    }
}

/// No model bound: down, so every place it is asked about is refused.
#[derive(Debug, Clone, Copy, Default)]
pub struct DecisionModelDown;

impl DecisionModel for DecisionModelDown {
    fn admit(&self, _proposal: &Proposal) -> Verdict {
        Verdict {
            allow: false,
            reason: DECISION_MODEL_DOWN.to_owned(),
            max_quantity: None,
            applied_quantity: 0,
        }
    }

    fn is_down(&self) -> bool {
        true
    }
}

/// What the decision model has against `proposal`: `Ok` with its warning, if
/// any, when the order goes on.
///
/// The user's own order always goes on: the model only warns, and is not
/// asked when there is no note. Any other order goes on only when the model
/// admits it.
///
/// # Errors
///
/// The refusal of an order that is not the user's own.
pub fn decision_check(
    model: &dyn DecisionModel,
    proposal: &Proposal,
) -> Result<Option<String>, Response> {
    if !proposal.from_user() {
        return decision_refusal(model, proposal).map_or(Ok(None), Err);
    }
    if proposal.note.trim().is_empty() {
        return Ok(None);
    }
    let verdict = model.admit(proposal);
    Ok((!verdict.allow).then(|| warning_words(&verdict.reason)))
}

/// What an order that goes on is warned about.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Warnings {
    /// The decision model's.
    pub model: Option<String>,
    /// That a 1% move could lose more than the day's first loss step.
    pub one_percent: Option<String>,
    /// That a price is outside today's range.
    pub price_range: Option<String>,
    /// That the share is under surveillance.
    pub surveillance: Option<String>,
    /// That the contract soon settles in shares.
    pub delivery: Option<String>,
}

/// `answer` with `warnings` on it, when there are any.
#[must_use]
pub fn with_warnings(mut answer: Response, warnings: Warnings) -> Response {
    if let Some(warning) = warnings.model {
        answer.body["decision_model"] = json!({"warning": warning});
    }
    if let Some(warning) = warnings.one_percent {
        answer.body["one_percent_move"] = json!({"warning": warning});
    }
    if let Some(warning) = warnings.price_range {
        answer.body["price_range"] = json!({"warning": warning});
    }
    if let Some(warning) = warnings.surveillance {
        answer.body["surveillance"] = json!({"warning": warning});
    }
    if let Some(warning) = warnings.delivery {
        answer.body["delivery"] = json!({"warning": warning});
    }
    answer
}

/// The warning when a 1% move could lose more than `pause`, the day's first
/// loss step, and `order` makes that worse: `held` are the positions before
/// it.
#[must_use]
pub fn one_percent_warning(held: Vec<Leg<'_>>, order: Leg<'_>, pause: Decimal) -> Option<String> {
    let before = shock::loss(&held);
    let mut legs = held;
    legs.push(order);
    let after = shock::loss(&legs);
    (after > pause && after > before).then(|| {
        format!(
            "A 1% move against you could lose about {}. New orders stop for the day at a loss of {}.",
            words::whole_rupees(after),
            words::whole_rupees(pause)
        )
    })
}

/// The decision model's refusal for `proposal`, or `None` to continue.
fn decision_refusal(model: &dyn DecisionModel, proposal: &Proposal) -> Option<Response> {
    let verdict = model.admit(proposal);
    if verdict.allow && proposal.quantity <= verdict.applied_quantity {
        return None;
    }
    let limits = json!({"max_quantity": verdict.max_quantity});
    if verdict.allow {
        return Some(Response::new(
            StatusCode::CONFLICT,
            json!({
                "status": "error",
                "code": "decision_model_clamp",
                "message": format!("Not placed. Decision model allows up to {}.", verdict.applied_quantity),
                "reason": verdict.reason,
                "limits": limits,
                "applied_quantity": verdict.applied_quantity,
            }),
        ));
    }
    let mut body = json!({
        "status": "error",
        "code": "decision_model_denied",
        "message": verdict.reason,
        "reason": verdict.reason,
    });
    if verdict.reason != DECISION_MODEL_DOWN {
        body["limits"] = limits;
    }
    Some(Response::new(StatusCode::FORBIDDEN, body))
}

/// The name the safety layers and the session rules know `exchange` by: they
/// call Delta Exchange `DELTA`, where an order says `CRYPTO`.
#[must_use]
pub fn venue_code(exchange: &str) -> &str {
    if exchange.eq_ignore_ascii_case(Exchange::Crypto.code()) {
        Venue::Delta.code()
    } else {
        exchange
    }
}

/// One order as a request body gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderBody {
    /// Symbol, trimmed and upper-cased.
    pub symbol: String,
    /// Exchange, trimmed and upper-cased.
    pub exchange: String,
    /// Buy or sell.
    pub side: Side,
    /// Units.
    pub quantity: i64,
    /// Product (MIS when not given).
    pub product: Product,
    /// Order type (MARKET when not given).
    pub order_type: OrderType,
    /// Limit price (0 when none).
    pub price: Decimal,
    /// Stop trigger (0 when none).
    pub trigger_price: Decimal,
    /// Validity, when given.
    pub validity: Option<String>,
    /// The desk's last price, when sent.
    pub last_price: Option<Decimal>,
    /// A label for the order.
    pub strategy: String,
    /// An exit ticket.
    pub exit_only: bool,
    /// FlintTrade's id for the contract's live prices (`NFO:50110`), when
    /// the desk sent it; a resting Practice order watches its ticks by it.
    pub instrument: Option<String>,
    /// Why the order is placed, for the decision model: `rationale`, else
    /// `note`; empty when neither was sent.
    pub note: String,
    /// How many times its margin the order is worth: a crypto perpetual's in
    /// Practice, once when it was not sent.
    pub leverage: Option<u32>,
    /// The order it is a part of, where it is one (Practice only).
    pub part: Option<Part>,
}

fn bad(message: &str) -> Response {
    Response::error(StatusCode::BAD_REQUEST, message)
}

/// A JSON value as text: a string trimmed, a number as written.
fn text_of(value: Option<&Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) => Some(text.trim().to_owned()),
        Some(Value::Number(number)) => Some(number.to_string()),
        _ => None,
    }
}

/// A price from a JSON number or text, exactly; empty or missing is zero.
///
/// # Errors
///
/// A 400 when it is not a finite number.
pub fn price_of(value: Option<&Value>, name: &str) -> Result<Decimal, Response> {
    match value {
        None | Some(Value::Null) => Ok(Decimal::ZERO),
        Some(Value::String(text)) if text.trim().is_empty() => Ok(Decimal::ZERO),
        other => text_of(other)
            .and_then(|text| {
                Decimal::from_str(&text)
                    .or_else(|_| Decimal::from_scientific(&text))
                    .ok()
            })
            .ok_or_else(|| bad(&format!("{name} must be a number"))),
    }
}

/// A whole quantity from a JSON integer or digits.
///
/// # Errors
///
/// A 400 when it is anything else.
pub fn quantity_of(value: Option<&Value>) -> Result<i64, Response> {
    let refused = || bad("quantity must be a whole number");
    match value {
        Some(Value::Number(number)) => number.as_i64().ok_or_else(refused),
        Some(Value::String(text)) => {
            let text = text.trim();
            if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
                return Err(refused());
            }
            text.parse().map_err(|_| refused())
        }
        _ => Err(refused()),
    }
}

fn upper(body: &Body, key: &str) -> String {
    body.get(key)
        .and_then(Value::as_str)
        .map(|text| text.trim().to_uppercase())
        .unwrap_or_default()
}

/// The order type from `order_type` or `pricetype`, which must agree when
/// both are given; MARKET when neither is.
///
/// # Errors
///
/// A 400 when they disagree or name no order type.
pub fn order_type_of(body: &Body) -> Result<OrderType, Response> {
    let order_type = upper(body, "order_type");
    let price_type = upper(body, "pricetype");
    if !order_type.is_empty() && !price_type.is_empty() && order_type != price_type {
        return Err(bad("order_type and pricetype must agree"));
    }
    let code = if order_type.is_empty() {
        price_type
    } else {
        order_type
    };
    if code.is_empty() {
        return Ok(OrderType::Market);
    }
    OrderType::from_code(&code).map_err(|_| bad("order_type must be MARKET, LIMIT, SL or SL-M"))
}

impl OrderBody {
    /// Reads one order from `body`.
    ///
    /// # Errors
    ///
    /// A 400 naming what could not be read.
    pub fn read(body: &Body) -> Result<Self, Response> {
        let side = Side::from_code(&upper(body, "action"))
            .map_err(|_| bad("action must be BUY or SELL"))?;
        let product = match upper(body, "product") {
            text if text.is_empty() => Product::Mis,
            text => Product::from_code(&text)
                .map_err(|_| bad("product must be MIS, NRML, CNC or MTF"))?,
        };
        let validity = upper(body, "validity");
        Ok(Self {
            symbol: upper(body, "symbol"),
            exchange: upper(body, "exchange"),
            side,
            quantity: quantity_of(body.get("quantity"))?,
            product,
            order_type: order_type_of(body)?,
            price: price_of(body.get("price"), "price")?,
            trigger_price: price_of(body.get("trigger_price"), "trigger_price")?,
            validity: (!validity.is_empty()).then_some(validity),
            last_price: match body.get("last_price") {
                None | Some(Value::Null) => None,
                value => Some(price_of(value, "last_price")?).filter(|p| *p > Decimal::ZERO),
            },
            strategy: body
                .get("strategy")
                .and_then(Value::as_str)
                .map(|text| text.trim().to_owned())
                .unwrap_or_default(),
            exit_only: body.get("exit_only") == Some(&Value::Bool(true)),
            instrument: body
                .get("instrument")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty() && text.len() <= 64)
                .map(str::to_owned),
            note: ["rationale", "note"]
                .iter()
                .filter_map(|key| body.get(*key).and_then(Value::as_str))
                .map(str::trim)
                .find(|text| !text.is_empty())
                .unwrap_or_default()
                .to_owned(),
            leverage: match body.get("leverage") {
                None | Some(Value::Null) => None,
                Some(value) => Some(
                    value
                        .as_u64()
                        .and_then(|times| u32::try_from(times).ok())
                        .filter(|times| *times > 0)
                        .ok_or_else(|| bad("leverage must be a whole number above 0"))?,
                ),
            },
            part: Part::read(body)?,
        })
    }

    /// The order as the safety layers read it, with its `quantity`, `price`
    /// and `trigger` as text.
    /// The prices the order waits at, each with whether it is the trigger: a
    /// limit's, and a stop's trigger. A market order has none.
    pub(crate) fn prices(&self) -> impl Iterator<Item = (Decimal, bool)> {
        let limit = matches!(self.order_type, OrderType::Limit | OrderType::StopLimit);
        let stop = matches!(
            self.order_type,
            OrderType::StopLimit | OrderType::StopMarket
        );
        [
            limit.then_some((self.price, false)),
            stop.then_some((self.trigger_price, true)),
        ]
        .into_iter()
        .flatten()
    }

    fn fields<'a>(
        &'a self,
        quantity: &'a str,
        price: &'a str,
        trigger: &'a str,
    ) -> OrderFields<'a> {
        OrderFields {
            exchange: venue_code(&self.exchange),
            symbol: &self.symbol,
            action: self.side.code(),
            product: self.product.code(),
            price_type: self.order_type.code(),
            quantity,
            price,
            trigger_price: Some(trigger),
            quantity1: None,
            validity: self.validity.as_deref(),
        }
    }

    /// The decision model's proposal for this order.
    #[must_use]
    pub fn proposal(&self, mode: Mode, trader: Trader) -> Proposal {
        Proposal {
            symbol: self.symbol.clone(),
            exchange: self.exchange.clone(),
            side: self.side,
            quantity: self.quantity,
            product: self.product,
            order_type: self.order_type,
            mode,
            source: trader.code(),
            note: self.note.clone(),
        }
    }
}

/// The shared order rules for `broker` on `on` at `minutes` past IST
/// midnight; a 400 `order_rule_blocked` for a block, with every result.
#[must_use]
pub fn rule_refusal(order: &OrderBody, broker: &str, on: Date, minutes: u32) -> Option<Response> {
    let mut facts = OrderFacts::new(&order.symbol, &order.exchange, order.order_type, order.side);
    facts.price = Some(order.price).filter(|price| !price.is_zero());
    facts.trigger_price = Some(order.trigger_price).filter(|trigger| !trigger.is_zero());
    facts.last_price = order.last_price;
    facts.broker = rules_broker(broker);
    facts.product = order.product.code().to_owned();
    facts.quantity = Some(order.quantity);
    facts.exit_only = order.exit_only;
    facts.at_minutes = Some(minutes);
    let results = match evaluate(&facts, on) {
        Ok(results) => results,
        Err(error) => {
            return Some(Response::new(
                StatusCode::BAD_REQUEST,
                json!({
                    "status": "error",
                    "code": "order_not_readable",
                    "message": "Not placed. The order's contract could not be read.",
                    "reason": error.code(),
                    "dispatch_outcome": "refused_before_dispatch",
                    "retry_safe": false,
                }),
            ));
        }
    };
    let blocks = blocking(&results);
    if blocks.is_empty() {
        return None;
    }
    let block_json: Vec<Value> = blocks.iter().map(|r| words::rule_json(r, "")).collect();
    let all: Vec<Value> = results.iter().map(|r| words::rule_json(r, "")).collect();
    Some(Response::new(
        StatusCode::BAD_REQUEST,
        json!({
            "status": "error",
            "message": words::headline(&block_json),
            "code": "order_rule_blocked",
            "dispatch_outcome": "refused_before_dispatch",
            "retry_safe": false,
            "rule_results": all,
        }),
    ))
}

/// Segments with no exchange freeze limit to look up.
const NO_FREEZE_SEGMENTS: [&str; 10] = [
    "", "NSE", "BSE", "NSE_EQ", "BSE_EQ", "NSE_CM", "BSE_CM", "MCX", "CDS", "CRYPTO",
];

/// Exchanges whose instruments have no lot, unless the symbol is a contract.
const NO_LOT_EXCHANGES: [&str; 7] = [
    "NSE", "BSE", "NSE_EQ", "BSE_EQ", "NSE_CM", "BSE_CM", "CRYPTO",
];

fn needs_lot(order: &OrderBody) -> bool {
    !NO_LOT_EXCHANGES.contains(&order.exchange.as_str())
        || parse_contract(SymbolStyle::Canonical, &order.symbol).is_some()
}

/// The most shares one order of AI's may carry, as L1 holds a Live one.
const SHARES_PER_ORDER: u64 = 50_000;

/// What [`quantity_refusal`] checks an order's quantity against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sizing {
    /// The contract's lot and freeze; `None` when not known.
    pub terms: Option<ContractTerms>,
    /// FlintTrade's own limits.
    pub limits: LotLimits,
    /// Who the order comes from.
    pub trader: Trader,
    /// Whether the order adds units: a new order, or a modify that raises
    /// the quantity or changes the contract, side or product. Only then is it
    /// held to the lots limit, and refused when the lot is not known.
    pub adds: bool,
    /// Whether the contract is on a stock in the F&O ban.
    pub banned: bool,
    /// Whether this is an intraday order in a share the broker does not take
    /// intraday today.
    pub no_intraday: bool,
    /// Whether this is an intraday order in a share that settles by delivery.
    pub delivery_only: bool,
}

/// The quantity admission: an order that adds risk in a stock in the F&O
/// ban, HTTP 400 `fno_ban`, or intraday in a share Upstox does not take
/// intraday, HTTP 400 `intraday_blocked`, or one that settles by delivery,
/// HTTP 400 `delivery_only`; then a derivative whose lot is not known, then over
/// the freeze's cap, then not a lot multiple, then no known freeze on a
/// segment that has one, each HTTP 400 `quantity_admission`; then
/// FlintTrade's own limit in lots, HTTP 400 `order_lots_limit`, unless the
/// user switched theirs off. Nothing is
/// split here.
///
/// `exit` says whether the order is proven only to reduce an open position.
/// It is asked only when needed. Such an order is not held to the lots
/// limit, and goes on when the lot or the freeze is not known. One that also
/// says it is an exit (`exit_only`) may be over the freeze, in whole lots:
/// the broker splits it.
#[must_use]
pub fn quantity_refusal(
    order: &OrderBody,
    sizing: Sizing,
    exit: impl Fn() -> bool,
) -> Option<Response> {
    let Ok(quantity) = u64::try_from(order.quantity) else {
        return Some(bad("quantity must be positive"));
    };
    let label = || words::order_symbol_label(&order.symbol);
    let refuse =
        |message: &str| Response::coded(StatusCode::BAD_REQUEST, "quantity_admission", message);
    if sizing.adds && sizing.banned && !exit() {
        return Some(Response::coded(
            StatusCode::BAD_REQUEST,
            "fno_ban",
            &format!(
                "Not placed. {} is in the F&O ban today. \
                 Only orders that reduce your position can go through.",
                label()
            ),
        ));
    }
    if sizing.adds && sizing.delivery_only && !exit() {
        return Some(Response::coded(
            StatusCode::BAD_REQUEST,
            "delivery_only",
            &format!(
                "Not placed. {} trades for delivery only. Use delivery (CNC) instead.",
                label()
            ),
        ));
    }
    if sizing.adds && sizing.no_intraday && !exit() {
        return Some(Response::coded(
            StatusCode::BAD_REQUEST,
            "intraday_blocked",
            &format!(
                "Not placed. Upstox doesn't allow intraday orders in {} today. \
                 Use delivery (CNC) instead.",
                label()
            ),
        ));
    }
    if quantity > 0 && sizing.adds && sizing.terms.is_none() && needs_lot(order) && !exit() {
        return Some(refuse(&format!(
            "Not placed. The lot size for {} isn't verified.",
            label()
        )));
    }
    let lot = sizing.terms.map(|terms| terms.lot_size);
    let freeze = sizing.terms.and_then(|terms| terms.freeze);
    let message = match admit_quantity(&order.symbol, quantity, lot, freeze) {
        // No lot: shares, and an exit whose contract is not known.
        Ok(()) | Err(QuantityRefusal::LotUnknown) => None,
        Err(QuantityRefusal::FreezeUnknown)
            if NO_FREEZE_SEGMENTS.contains(&order.exchange.as_str()) || exit() =>
        {
            None
        }
        Err(QuantityRefusal::NotPositive) => Some("quantity must be positive".to_owned()),
        Err(QuantityRefusal::OverMax { .. })
            if order.exit_only && lot.is_none_or(|lot| quantity.is_multiple_of(lot)) && exit() =>
        {
            None
        }
        Err(QuantityRefusal::OverMax { cap }) => Some(format!(
            "Max {} per order for {}. Place smaller orders.",
            words::indian_quantity(cap),
            label()
        )),
        Err(QuantityRefusal::NotLotMultiple { lot }) => Some(format!(
            "Quantity must be a multiple of the lot size ({}).",
            words::indian_quantity(lot)
        )),
        Err(QuantityRefusal::FreezeUnknown) => Some(format!(
            "Not placed. The per-order limit for {} isn't verified.",
            label()
        )),
        // Stricter than the engine, which let these through: no whole lot
        // fits under the freeze, so no order can be sent.
        Err(QuantityRefusal::FreezeBelowOneLot { .. } | QuantityRefusal::TooManyOrders { .. }) => {
            Some(format!(
                "Not placed. No whole lot of {} fits under its per-order limit.",
                label()
            ))
        }
    };
    if let Some(message) = message {
        return Some(refuse(&message));
    }
    if !needs_lot(order)
        && sizing.adds
        && sizing.trader == Trader::Ai
        && quantity > SHARES_PER_ORDER
        && !exit()
    {
        return Some(refuse(&format!(
            "Max {} per order for {}. Place smaller orders.",
            words::indian_quantity(SHARES_PER_ORDER),
            label()
        )));
    }
    let most = match sizing.limits.of(sizing.trader) {
        0 => return None,
        most => u64::from(most),
    };
    let cap = most.saturating_mul(lot?);
    if !sizing.adds || quantity <= cap || exit() {
        return None;
    }
    let lots = if most == 1 {
        "1 lot"
    } else {
        &format!("{most} lots")
    };
    let units = format!("({} for {})", words::indian_quantity(cap), label());
    let message = match sizing.trader {
        Trader::User => format!("Not placed. Up to {lots} per order {units}."),
        Trader::Ai => format!("Not placed. AI orders are up to {lots} {units}."),
    };
    Some(Response::coded(
        StatusCode::BAD_REQUEST,
        "order_lots_limit",
        &message,
    ))
}

/// The price step check: HTTP 400 `price_step` for a limit price or a stop's
/// trigger that is not a whole number of `step`s, naming the prices on either
/// side. Nothing is rounded for the trader.
///
/// `exit` says whether the order only reduces an open position, and is asked
/// only when a price is off the step. Such an order goes on, and the exchange
/// has the last word. So does every order whose step is not known.
#[must_use]
pub fn price_step_refusal(
    order: &OrderBody,
    step: Option<Decimal>,
    exit: impl FnOnce() -> bool,
) -> Option<Response> {
    let step = step?;
    let (price, trigger) = order
        .prices()
        .find(|(price, _)| is_on_tick(*price, step) == Ok(false))?;
    if exit() {
        return None;
    }
    let near = |way| {
        round_to_tick(price, step, way)
            .ok()
            .filter(|near| *near > Decimal::ZERO)
            .map(|near| format!("\u{20b9}{}", words::money(near)))
    };
    let nearest: Vec<String> = [TickRounding::Down, TickRounding::Up]
        .into_iter()
        .filter_map(near)
        .collect();
    let mut message = format!(
        "Not placed. {} prices move in steps of \u{20b9}{}.",
        words::order_symbol_label(&order.symbol),
        words::money(step),
    );
    if !nearest.is_empty() {
        let offer = if trigger {
            "For the trigger, try"
        } else {
            "Try"
        };
        message = format!("{message} {offer} {}.", nearest.join(" or "));
    }
    Some(Response::coded(
        StatusCode::BAD_REQUEST,
        "price_step",
        &message,
    ))
}

/// Whether `order` can only reduce a position open in `positions`, even when
/// every order in `resting` on the same side of it fills first.
#[must_use]
pub fn reduces(order: &OrderBody, positions: &[LivePosition], resting: &[OpenOrder]) -> bool {
    let same = |other: &&OpenOrder| {
        other
            .symbol
            .trim()
            .eq_ignore_ascii_case(order.symbol.trim())
            && other
                .exchange
                .trim()
                .eq_ignore_ascii_case(order.exchange.trim())
            && other.product == order.product
            && other.side == order.side
    };
    let quantity = resting
        .iter()
        .filter(same)
        .fold(order.quantity, |sum, other| {
            sum.saturating_add(other.quantity)
        })
        .to_string();
    let price = order.price.to_string();
    let positions: Vec<PositionFields<'_>> = positions.iter().map(LivePosition::fields).collect();
    is_strict_reduction(Some(&order.fields(&quantity, &price, "0")), &positions)
}

/// How many positions beside `held` the `resting` orders would open: one for
/// each contract and product they wait on that has none.
#[must_use]
pub fn opened_by(resting: &[OpenOrder], held: &[LivePosition]) -> usize {
    let key = |symbol: &str, exchange: &str, product: &str| {
        [symbol, exchange, product].map(|part| part.trim().to_uppercase())
    };
    let open: BTreeSet<_> = held
        .iter()
        .filter(|held| lenient_quantity(&held.quantity) != 0)
        .map(|held| key(&held.symbol, &held.exchange, &held.product))
        .collect();
    resting
        .iter()
        .map(|order| key(&order.symbol, &order.exchange, order.product.code()))
        .collect::<BTreeSet<_>>()
        .difference(&open)
        .count()
}

/// One open position as the broker reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LivePosition {
    /// Contract symbol.
    pub symbol: String,
    /// Exchange.
    pub exchange: String,
    /// Product.
    pub product: String,
    /// Signed net quantity, as text.
    pub quantity: String,
}

impl LivePosition {
    /// The position as the safety layers read it.
    fn fields(&self) -> PositionFields<'_> {
        PositionFields {
            symbol: &self.symbol,
            exchange: venue_code(&self.exchange),
            product: &self.product,
            quantity: &self.quantity,
        }
    }
}

/// Everything the five layers read about one Live account.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveInputs {
    /// Whether the account's money is rupees. The limits in rupees are for
    /// such an account only.
    pub rupees: bool,
    /// The contract's last price.
    pub ltp: Option<Decimal>,
    /// Open positions.
    pub positions: Vec<LivePosition>,
    /// How many more positions the resting orders would open. The routes
    /// count them ([`opened_by`]); whoever reads the account leaves it 0.
    pub waiting: usize,
    /// Margin in use.
    pub used_margin: Decimal,
    /// Account balance.
    pub total_balance: Decimal,
    /// Net delta.
    pub net_delta: f64,
    /// Net vega.
    pub net_vega: f64,
    /// The day's P&L.
    pub daily_pnl: Option<Decimal>,
    /// The opening capital seen now.
    pub starting_capital: Option<Decimal>,
    /// The positions the day began with, delivery holdings included when
    /// [`Self::positions`] has them.
    pub carried: Vec<Carried>,
    /// Every fill of the day, oldest first, FlintTrade's or not: closing ones
    /// feed the account's losing streak.
    pub fills: Vec<Fill>,
    /// Holidays and special sessions.
    pub calendar: Calendar,
    /// Listed expiry dates, when known.
    pub expiry_calendar: Option<Vec<Date>>,
}

/// One resting Live order as the broker reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenOrder {
    /// The broker's order id.
    pub order_id: String,
    /// Contract symbol.
    pub symbol: String,
    /// Exchange.
    pub exchange: String,
    /// Buy or sell.
    pub side: Side,
    /// Product.
    pub product: Product,
    /// Order type.
    pub order_type: OrderType,
    /// Units.
    pub quantity: i64,
    /// Limit price.
    pub price: Decimal,
    /// Stop trigger.
    pub trigger_price: Decimal,
}

/// The Live account reads the routes need. Every read may be unavailable;
/// a route that needs one then sends nothing.
pub trait LiveAccounts: Send + Sync {
    /// The five layers' inputs for `order` on `selector`.
    ///
    /// # Errors
    ///
    /// The first read that was not available.
    fn safety_inputs(&self, selector: &str, order: &OrderBody) -> Result<LiveInputs, Unread>;
    /// The resting order `order_id` on `selector`.
    fn open_order(&self, selector: &str, order_id: &str) -> Option<OpenOrder>;
    /// Every resting order on `selector`.
    fn open_orders(&self, selector: &str) -> Option<Vec<OpenOrder>>;
    /// The margin `order` would block on `selector`.
    fn required_margin(&self, selector: &str, order: &OrderBody) -> Option<Decimal>;
    /// The open positions on `selector`.
    fn positions(&self, selector: &str) -> Option<Vec<LivePosition>>;
    /// Today's profit or loss in rupees over every Live account, as each was
    /// last measured today. `None` when none was.
    fn together(&self) -> Option<Decimal> {
        None
    }
}

impl<T: LiveAccounts + ?Sized> LiveAccounts for Arc<T> {
    fn safety_inputs(&self, selector: &str, order: &OrderBody) -> Result<LiveInputs, Unread> {
        (**self).safety_inputs(selector, order)
    }

    fn open_order(&self, selector: &str, order_id: &str) -> Option<OpenOrder> {
        (**self).open_order(selector, order_id)
    }

    fn open_orders(&self, selector: &str) -> Option<Vec<OpenOrder>> {
        (**self).open_orders(selector)
    }

    fn required_margin(&self, selector: &str, order: &OrderBody) -> Option<Decimal> {
        (**self).required_margin(selector, order)
    }

    fn positions(&self, selector: &str) -> Option<Vec<LivePosition>> {
        (**self).positions(selector)
    }

    fn together(&self) -> Option<Decimal> {
        (**self).together()
    }
}

/// No Live account reads: every read is unavailable.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoLiveAccounts;

impl LiveAccounts for NoLiveAccounts {
    fn safety_inputs(&self, _selector: &str, _order: &OrderBody) -> Result<LiveInputs, Unread> {
        Err(Unread::Account)
    }

    fn open_order(&self, _selector: &str, _order_id: &str) -> Option<OpenOrder> {
        None
    }

    fn open_orders(&self, _selector: &str) -> Option<Vec<OpenOrder>> {
        None
    }

    fn required_margin(&self, _selector: &str, _order: &OrderBody) -> Option<Decimal> {
        None
    }

    fn positions(&self, _selector: &str) -> Option<Vec<LivePosition>> {
        None
    }
}

/// What the checks of a Live order need and could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unread {
    /// The exchange's holidays and sessions.
    Calendar,
    /// The account itself: it is not signed in, or its broker is not known.
    Account,
    /// The contract, in the broker's own list.
    Contract,
    /// The open positions.
    Positions,
    /// The resting orders.
    Orders,
    /// The delta and vega of the account's options.
    Greeks,
    /// The margin the order needs.
    Margin,
}

/// HTTP 503 naming the read that was not available. Nothing was sent.
#[must_use]
pub fn unread(what: Unread) -> Response {
    let why = match what {
        Unread::Calendar => "FlintTrade doesn't have the exchange's holiday list yet",
        Unread::Account => "This account isn't signed in",
        Unread::Contract => "FlintTrade couldn't find this contract in your broker's list",
        Unread::Positions => "FlintTrade couldn't read your open positions",
        Unread::Orders => "FlintTrade couldn't read your open orders",
        Unread::Greeks => "FlintTrade couldn't read your options' delta and vega",
        Unread::Margin => "FlintTrade couldn't read the margin this order needs",
    };
    let next = match what {
        Unread::Account => "Sign in to your broker, then try again.",
        Unread::Calendar => "Nothing new can be ordered there until it does.",
        _ => "Try again in a moment.",
    };
    Response::coded(
        StatusCode::SERVICE_UNAVAILABLE,
        "account_unread",
        &format!("Not sent. {why}. {next}"),
    )
}

/// HTTP 503 when an account read the checks need is unavailable.
#[must_use]
pub fn state_unavailable() -> Response {
    Response::error(
        StatusCode::SERVICE_UNAVAILABLE,
        "Order safety state unavailable; no order was sent.",
    )
}

/// HTTP 403 with the overtrading code and its sentence.
#[must_use]
pub fn overtrading_response(refusal: OvertradingRefusal, symbol: &str) -> Response {
    Response::coded(
        StatusCode::FORBIDDEN,
        refusal.code(),
        &format!("Not placed. {}", words::overtrading_words(refusal, symbol)),
    )
}

/// HTTP 403 with a layer's refusal in words.
#[must_use]
pub fn layer_response(refusal: &safety::Refusal) -> Response {
    Response::new(
        StatusCode::FORBIDDEN,
        json!({
            "status": "error",
            "code": refusal.code(),
            "layer": refusal.layer().code(),
            "message": format!("Not placed. {}", words::safety_words(refusal)),
        }),
    )
}

/// What [`safety_refusal`] checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    /// A new entry: the five layers, then the account's overtrading guard
    /// unless the order strictly reduces an open position.
    Entry,
    /// The five layers only (a modify).
    Layers,
    /// A bracket's exit leg, before its entry is in: the five layers only. It
    /// will only ever close what the entry opens, so its stop is not price
    /// guarded, as an open position's isn't: an option's needs more room
    /// between trigger and limit than the guard leaves.
    BracketExit,
}

/// Runs the five layers (and the guard, for an entry) on `order` against
/// `inputs` and what is kept about the account's day. Answers the HTTP 403
/// for the first refusal, or `None`, and what the day's loss asks to be
/// saved, whatever the answer. The day's loss stops entries: an `exit`,
/// which the account proves only reduces a position, is not asked about it.
#[allow(clippy::too_many_arguments)]
pub fn safety_refusal(
    config: &SafetyConfig,
    kill: &KillSwitch,
    guards: &mut OvertradingGuards,
    (selector, trader): (&str, Trader),
    order: &OrderBody,
    inputs: &LiveInputs,
    day: &(StoredState, Option<Latch>),
    exit: bool,
    at: IstDateTime,
    check: Check,
) -> (Option<Response>, Effect) {
    let quantity = order.quantity.to_string();
    let price = order.price.to_string();
    let trigger = order.trigger_price.to_string();
    let fields = order.fields(&quantity, &price, &trigger);
    let positions: Vec<PositionFields<'_>> =
        inputs.positions.iter().map(LivePosition::fields).collect();
    let no_loss = StoredState::Present(daily::State::frozen(Decimal::ONE));
    let check_inputs = OrderCheckInputs {
        price_guard: PriceGuard::BadSide,
        selector,
        ltp: inputs.ltp.or(order.last_price),
        positions: &positions,
        waiting: inputs.waiting,
        used_margin: inputs.used_margin,
        total_balance: inputs.total_balance,
        net_delta: inputs.net_delta,
        net_vega: inputs.net_vega,
        daily_pnl: if exit {
            Some(Decimal::ZERO)
        } else {
            inputs.daily_pnl
        },
        starting_capital: inputs.starting_capital,
        daily_state: if exit { no_loss } else { day.0.clone() },
        daily_latch_faulted: !exit && day.1.is_some(),
        market: MarketContext {
            calendar: &inputs.calendar,
            at,
            expiry_calendar: inputs.expiry_calendar.as_deref(),
            risk_increasing: true,
        },
    };
    let answer = match check {
        Check::Entry => safety::check_account_entry(
            config,
            kill,
            &fields,
            &check_inputs,
            guards,
            selector,
            trader,
        )
        .map(|entry| (entry.layers, entry.overtrading)),
        Check::Layers | Check::BracketExit => {
            safety::check_order(config, kill, &fields, &check_inputs).map(|layers| (layers, None))
        }
    };
    let (layers, overtrading) = match answer {
        Ok(answer) => answer,
        Err(error) => {
            let refused = Response::coded(
                StatusCode::BAD_REQUEST,
                error.input.code(),
                "Not placed. The order's quantity or price could not be read.",
            );
            return (Some(refused), error.daily_effect);
        }
    };
    let effect = layers.daily_effect;
    if let Some(refusal) = layers
        .results
        .iter()
        .find_map(|result| result.refusal.as_ref())
    {
        return (Some(layer_response(refusal)), effect);
    }
    (
        overtrading.map(|refusal| overtrading_response(refusal, &order.symbol)),
        effect,
    )
}

/// The answer every Live write gets once its admission has passed: nothing
/// is sent from this engine yet.
#[must_use]
pub fn live_path_locked() -> Response {
    Response::coded(
        StatusCode::FORBIDDEN,
        "live_path_locked",
        "Not sent. Live orders don't go through the Rust engine yet; nothing was placed.",
    )
}

/// The account a Live write targets: `broker` (lower-cased) and
/// `account_id` (default `default`) from the body, or the route's broker.
///
/// # Errors
///
/// HTTP 503 when no broker is named.
pub fn live_target(body: &Body, route_broker: Option<&str>) -> Result<String, Response> {
    let broker = route_broker.map_or_else(
        || {
            body.get("broker")
                .and_then(Value::as_str)
                .map(|text| text.trim().to_lowercase())
                .unwrap_or_default()
        },
        |broker| broker.trim().to_lowercase(),
    );
    if broker.is_empty() {
        return Err(Response::error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Order routing unavailable. Choose a native execution account",
        ));
    }
    let account = body
        .get("account_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or("default");
    Ok(format!("{broker}:{account}"))
}
