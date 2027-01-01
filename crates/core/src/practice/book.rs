//! The Practice book's operations: place, fill, cancel, modify, mark,
//! square off, settle, and change capital or policy.

mod expiry;

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use time::Date;

pub use self::expiry::{Delivery, Expired, Settled, Settlement};
use super::config::{MAX_CAPITAL, PracticeConfig};
use super::crypto::{EXCHANGE as CRYPTO, LIQUIDATION_STRATEGY};
use super::crypto_options::OptionName;
use super::margin::{estimate_margin, is_future_position};
use super::{
    Capital, DailyPnl, EXPIRY_STRATEGY, FillCharges, GROUP_STOP_STRATEGY, MAX_PRICE, MAX_QUANTITY,
    PracticeBook, PracticeOrder, PracticePosition, PracticeStatus, PracticeTrade, PriceSource,
    RESTORED_FROM_BACKUP, Refusal, SQUARE_OFF_MARK_MAX_AGE_SECONDS, SQUARE_OFF_STRATEGY,
};
use crate::codes::{OrderType, Product, Side};
use crate::instrument::commodity::Dated;
use crate::ist::IstDateTime;
use crate::orders::brokerage::{Liquidity, delta_fee};
use crate::orders::charges::estimate_practice_fill;
use crate::orders::lots::Trader;
use crate::orders::rules::{
    OrderFacts, RuleResult, blocking, evaluate, exit_open_quantity, rules_broker,
};
use crate::orders::symbol::parse_option_symbol;
use crate::orders::tick::{TickRounding, round_to_tick};
use crate::safety::overtrading::OvertradingRefusal;

/// The exit rows an exit ticket answers with.
const EXIT_RULES: &[&str] = &["exit-position-closed", "exit-quantity-capped"];

/// A new Practice order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceRequest {
    /// Contract symbol; trimmed and upper-cased.
    pub symbol: String,
    /// Exchange; trimmed and upper-cased.
    pub exchange: String,
    /// Buy or sell.
    pub side: Side,
    /// Units; must be positive.
    pub quantity: i64,
    /// The live price for a market order, else the limit (0 for SL-M).
    pub price: Decimal,
    /// Product.
    pub product: Product,
    /// Order type.
    pub order_type: OrderType,
    /// The stop trigger (0 when none).
    pub trigger_price: Decimal,
    /// A label kept on the order and its fill; trimmed.
    pub strategy: String,
    /// Where a completed fill's price came from.
    pub price_source: Option<PriceSource>,
    /// The order may only reduce the open position.
    pub exit_only: bool,
    /// A resting order fills at once at this price, when positive.
    pub fill_price: Option<Decimal>,
    /// The broker's margin for each unit the order opens, for a contract sold
    /// first or a future ([`PracticeBook::margin_units`]). Without it no
    /// short opens, and a future bought blocks the policy's margin.
    pub unit_margin: Option<Decimal>,
    /// Who the order comes from, for the overtrading guard.
    pub trader: Trader,
}

impl PlaceRequest {
    /// An intraday market order at `price`.
    #[must_use]
    pub fn market(symbol: &str, exchange: &str, side: Side, quantity: i64, price: Decimal) -> Self {
        Self {
            symbol: symbol.to_owned(),
            exchange: exchange.to_owned(),
            side,
            quantity,
            price,
            product: Product::Mis,
            order_type: OrderType::Market,
            trigger_price: Decimal::ZERO,
            strategy: String::new(),
            price_source: None,
            exit_only: false,
            fill_price: None,
            unit_margin: None,
            trader: Trader::User,
        }
    }
}

/// What a placed order became.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    /// The order's number.
    pub order_id: u64,
    /// Complete (filled at once) or pending.
    pub status: PracticeStatus,
    /// The fill price when complete, else the order's price.
    pub price: Decimal,
    /// Where a completed fill's price came from.
    pub price_source: Option<PriceSource>,
    /// For an exit ticket, the exit rules' results (a capped quantity warns).
    pub exit_results: Vec<RuleResult>,
}

/// Changes to a resting order; `None` keeps the order's own value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModifyRequest {
    /// New units.
    pub quantity: Option<i64>,
    /// New limit.
    pub price: Option<Decimal>,
    /// New trigger.
    pub trigger_price: Option<Decimal>,
    /// New order type: LIMIT, SL or SL-M.
    pub order_type: Option<OrderType>,
}

/// How a fill is charged.
enum Charging {
    /// From the shared table, as any fill.
    Estimate,
    /// As given.
    Set(FillCharges),
}

/// What the intraday square-off did on one check.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IntradaySquareOff {
    /// The square-off orders made, one per position closed, in exchange and
    /// symbol order.
    pub closed: Vec<u64>,
    /// The resting MIS orders cancelled.
    pub cancelled: Vec<u64>,
    /// `EXCHANGE:SYMBOL` of each due position left open for want of a tick
    /// no older than [`SQUARE_OFF_MARK_MAX_AGE_SECONDS`]; the next check
    /// tries it again.
    pub needs_price: Vec<String>,
    /// Exchanges with open MIS business whose time has come but which are
    /// not trading today (or whose calendar could not be read).
    pub skipped: Vec<String>,
}

impl IntradaySquareOff {
    /// Adds what another check of the same moment did.
    pub fn add(&mut self, other: Self) {
        self.closed.extend(other.closed);
        self.cancelled.extend(other.cancelled);
        self.needs_price.extend(other.needs_price);
        self.skipped.extend(other.skipped);
    }
}

/// A day's money, as [`PracticeBook::day`] works it out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DayMoney {
    /// What the account began the day with.
    pub opening: Decimal,
    /// The day's P&L after charges, open positions included.
    pub pnl: Decimal,
}

/// Why a new Practice entry was not placed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryRefusal {
    /// The book's overtrading guard refused the entry; nothing was placed.
    Overtrading(OvertradingRefusal),
    /// The book refused the order. The guard had already counted the entry,
    /// and it is not given back.
    Book(Refusal),
}

impl EntryRefusal {
    /// The stable code.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Overtrading(refusal) => refusal.code(),
            Self::Book(refusal) => refusal.code(),
        }
    }
}

fn clean(text: &str) -> String {
    text.trim().to_uppercase()
}

fn positive(value: Option<Decimal>) -> Option<Decimal> {
    value.filter(|value| *value > Decimal::ZERO)
}

fn price_in_range(price: Decimal) -> bool {
    price.abs() <= MAX_PRICE
}

fn quantity_of(quantity: i64) -> Result<u64, Refusal> {
    let units = u64::try_from(quantity)
        .ok()
        .filter(|units| *units > 0)
        .ok_or(Refusal::QuantityNotPositive)?;
    if units > MAX_QUANTITY {
        return Err(Refusal::OutOfRange);
    }
    Ok(units)
}

/// Whether `product` on `exchange` can be sold before it is bought: shares
/// only within the day, and nothing for delivery.
fn may_sell_first(product: Product, exchange: &str) -> bool {
    match product {
        Product::Mis => true,
        Product::Cnc => false,
        _ => !matches!(exchange, "NSE" | "BSE"),
    }
}

/// The tick a slipped price is moved onto, against the trader: ₹0.01 for a
/// share under ₹250, the exchange's own step for a commodity's future and
/// for currency, ₹0.05 for the rest.
fn slip_tick(exchange: &str, symbol: &str, price: Decimal) -> Decimal {
    if let Some(dated) = Dated::read(exchange, symbol)
        && (exchange == "CDS" || parse_option_symbol(symbol).is_none())
    {
        return dated.commodity.price_step();
    }
    if exchange == CRYPTO {
        // A contract can be worth a few rupees.
        return Decimal::new(1, 4);
    }
    let cheap = matches!(exchange, "NSE" | "BSE") && price < Decimal::from(250);
    Decimal::new(if cheap { 1 } else { 5 }, 2)
}

/// `price` of `symbol` on `exchange` moved by `slippage` against `side`,
/// onto a tick no better for it. Currency moves by a tenth of it: its whole
/// day is often a few tenths of a percent, and its spread a step or two. So
/// do crypto perpetuals, whose spread is as narrow.
fn slipped(price: Decimal, exchange: &str, symbol: &str, side: Side, slippage: Decimal) -> Decimal {
    if slippage <= Decimal::ZERO || price <= Decimal::ZERO {
        return price;
    }
    let slippage = if matches!(exchange, "CDS" | CRYPTO) {
        slippage / Decimal::TEN
    } else {
        slippage
    };
    let (moved, way) = match side {
        Side::Buy => (Decimal::ONE + slippage, TickRounding::Up),
        Side::Sell => (Decimal::ONE - slippage, TickRounding::Down),
    };
    let tick = slip_tick(exchange, symbol, price);
    round_to_tick(price * moved, tick, way)
        .unwrap_or(price)
        .max(tick.min(price))
}

/// The order rules for the `practice` broker, as the sandbox asks them: the
/// contract, side, order type and any price and trigger (zero is none), and
/// whether it only closes a position.
#[allow(clippy::too_many_arguments)]
fn rule_refusal(
    symbol: &str,
    exchange: &str,
    side: Side,
    order_type: OrderType,
    price: Decimal,
    trigger: Decimal,
    exit: bool,
    on: Date,
) -> Result<(), Refusal> {
    let mut facts = OrderFacts::new(symbol, exchange, order_type, side);
    facts.exit_only = exit;
    facts.price = Some(price).filter(|price| !price.is_zero());
    facts.trigger_price = Some(trigger).filter(|trigger| !trigger.is_zero());
    facts.broker = rules_broker("practice");
    let results = evaluate(&facts, on).map_err(|error| Refusal::Unreadable(error.code()))?;
    if blocking(&results).is_empty() {
        Ok(())
    } else {
        Err(Refusal::OrderRules(results))
    }
}

/// An exit ticket's quantity: the open size it may close, or a refusal.
fn exit_admission(
    symbol: &str,
    exchange: &str,
    side: Side,
    quantity: u64,
    net: i64,
    on: Date,
) -> Result<(u64, Vec<RuleResult>), Refusal> {
    let open = exit_open_quantity(net, side);
    let mut facts = OrderFacts::new(symbol, exchange, OrderType::Market, side);
    facts.quantity = i64::try_from(quantity).ok();
    facts.exit_only = true;
    facts.open_quantity = Some(open);
    let results: Vec<RuleResult> = evaluate(&facts, on)
        .map_err(|error| Refusal::Unreadable(error.code()))?
        .into_iter()
        .filter(|result| EXIT_RULES.contains(&result.rule_id))
        .collect();
    match u64::try_from(open) {
        Ok(open) if open >= 1 => Ok((quantity.min(open), results)),
        _ => Err(Refusal::ExitRefused(results)),
    }
}

/// Whether opening on `side` blocks the broker's own margin rather than the
/// price: a contract that may be sold first, and a future on either side.
fn brokers_margin(symbol: &str, exchange: &str, side: Side, product: Product) -> bool {
    match side {
        Side::Sell => may_sell_first(product, exchange),
        Side::Buy => is_future_position(symbol, exchange),
    }
}

/// The margin each unit of a position blocks after a fill takes it from
/// `net` to `new_net`: averaged as it grows, kept as it shrinks, and the
/// fill's own when it starts from flat or crosses it. Units with none from
/// the broker count at the policy's margin for one unit, `policy`: for those
/// held, then for the fill's. `None` when none of them has the broker's.
fn held_margin(
    net: i64,
    held: Option<Decimal>,
    new_net: i64,
    fill: Option<Decimal>,
    policy: (Decimal, Decimal),
) -> Option<Decimal> {
    if new_net == 0 {
        return None;
    }
    if net == 0 || (net > 0) != (new_net > 0) {
        return fill;
    }
    let (before, after) = (net.unsigned_abs(), new_net.unsigned_abs());
    if after <= before {
        return held;
    }
    if held.is_none() && fill.is_none() {
        return None;
    }
    let (had, added) = (Decimal::from(before), Decimal::from(after - before));
    let (held, fill) = (held.unwrap_or(policy.0), fill.unwrap_or(policy.1));
    Some((had * held + added * fill) / Decimal::from(after))
}

/// When a position of a group closes: what was sold first, bought options
/// last.
fn close_turn(symbol: &str, net: i64) -> u8 {
    if net < 0 {
        0
    } else if parse_option_symbol(symbol).is_none() {
        1
    } else {
        2
    }
}

impl PracticeBook {
    // ------------------------------------------------------------------
    // Orders
    // ------------------------------------------------------------------

    /// Whether `request` is an exit the overtrading guard never checks: an
    /// exit ticket, or an order on the other side of the open position for
    /// the same contract and product that is no larger than that position
    /// less the units already resting to close it. Anything else, a flip
    /// through flat included, is an entry.
    #[must_use]
    pub fn is_exit(&self, request: &PlaceRequest) -> bool {
        if request.exit_only {
            return true;
        }
        let symbol = clean(&request.symbol);
        let exchange = clean(&request.exchange);
        let net = self.net_quantity(&symbol, &exchange, request.product);
        let closes = match request.side {
            Side::Sell => net > 0,
            Side::Buy => net < 0,
        };
        let Ok(quantity) = u64::try_from(request.quantity) else {
            return false;
        };
        if !closes || quantity == 0 {
            return false;
        }
        let resting: u64 = self
            .orders
            .iter()
            .filter(|o| {
                o.status == PracticeStatus::Pending
                    && o.side == request.side
                    && o.symbol == symbol
                    && o.exchange == exchange
                    && o.product == request.product
            })
            .map(|o| o.quantity)
            .sum();
        quantity <= net.unsigned_abs().saturating_sub(resting)
    }

    /// Whether `request` is on the other side of the open position and no
    /// larger than it, whatever already rests to close it. Sent as an exit
    /// ticket, such an order can only close: it is cut to what is still open
    /// when it fills.
    #[must_use]
    pub fn reduces(&self, request: &PlaceRequest) -> bool {
        let (symbol, exchange) = (clean(&request.symbol), clean(&request.exchange));
        let open = self.closable(&symbol, &exchange, request.product, request.side);
        u64::try_from(request.quantity).is_ok_and(|units| units > 0 && units <= open)
    }

    /// The units `request` would open that the broker's own margin is wanted
    /// for: those a sale leaves short, past the long position and the sales
    /// already resting on it, and those a future bought adds. None for shares
    /// and options bought, which block their price, for an exit ticket, or
    /// for shares that would be sold short past the day.
    #[must_use]
    pub fn margin_units(&self, request: &PlaceRequest) -> u64 {
        let (symbol, exchange) = (clean(&request.symbol), clean(&request.exchange));
        if request.exit_only || !brokers_margin(&symbol, &exchange, request.side, request.product) {
            return 0;
        }
        self.opening_units(
            &symbol,
            &exchange,
            request.product,
            request.side,
            u64::try_from(request.quantity).unwrap_or(0),
            None,
        )
    }

    /// The units of an order that open or add to a position: those past the
    /// one on the other side, less what already rests to close it.
    fn opening_units(
        &self,
        symbol: &str,
        exchange: &str,
        product: Product,
        side: Side,
        quantity: u64,
        exclude: Option<u64>,
    ) -> u64 {
        let resting = self.pending(symbol, exchange, product, side, exclude);
        let closable = self
            .closable(symbol, exchange, product, side)
            .saturating_sub(resting);
        quantity.saturating_sub(closable)
    }

    /// The units the resting `order` would open at `quantity`.
    fn opened_by(&self, order: &PracticeOrder, quantity: u64) -> u64 {
        if order.exit_only {
            return 0;
        }
        self.opening_units(
            &order.symbol,
            &order.exchange,
            order.product,
            order.side,
            quantity,
            Some(order.id),
        )
    }

    /// The open units an order on `side` would close.
    fn closable(&self, symbol: &str, exchange: &str, product: Product, side: Side) -> u64 {
        let net = self.net_quantity(symbol, exchange, product);
        match side {
            Side::Sell if net > 0 => net.unsigned_abs(),
            Side::Buy if net < 0 => net.unsigned_abs(),
            _ => 0,
        }
    }

    /// The Practice route's overtrading check, after the decision model and
    /// before the book: a new entry is checked and counted on the book's own
    /// guard at `now` ([`OvertradingGuard::admit_from`](crate::safety::overtrading::OvertradingGuard::admit_from));
    /// an exit ([`Self::is_exit`]) is never checked or counted.
    ///
    /// # Errors
    ///
    /// The guard's [`OvertradingRefusal`]; nothing is counted.
    pub fn admit_entry(
        &mut self,
        request: &PlaceRequest,
        now: IstDateTime,
    ) -> Result<(), OvertradingRefusal> {
        if self.is_exit(request) {
            return Ok(());
        }
        self.overtrading
            .admit_from(request.trader, &clean(&request.symbol), now)
    }

    /// What a limit order placed now fills at when `ltp`, the live price, has
    /// already met it: the market, [`Self::slippage`] against the trader, and
    /// never past the limit. `None` when it rests.
    #[must_use]
    pub fn crossing_fill(
        &self,
        exchange: &str,
        symbol: &str,
        side: Side,
        limit: Decimal,
        ltp: Decimal,
    ) -> Option<Decimal> {
        let market = slipped(ltp, &clean(exchange), &clean(symbol), side, self.slippage);
        match side {
            Side::Buy => (ltp <= limit).then(|| market.min(limit)),
            Side::Sell => (ltp >= limit).then(|| market.max(limit)),
        }
    }

    /// [`Self::admit_entry`], then [`Self::place`]. An entry the book then
    /// refuses stays counted: the guard is never given an entry back.
    ///
    /// # Errors
    ///
    /// [`EntryRefusal`]: the guard's or the book's.
    pub fn place_entry(
        &mut self,
        request: &PlaceRequest,
        now: IstDateTime,
    ) -> Result<Placed, EntryRefusal> {
        self.admit_entry(request, now)
            .map_err(EntryRefusal::Overtrading)?;
        self.place(request, now).map_err(EntryRefusal::Book)
    }

    /// [`Self::place`] for one more part of an entry the overtrading guard has
    /// counted already: only its pause after losing trades holds it.
    ///
    /// # Errors
    ///
    /// [`EntryRefusal`]: the guard's or the book's.
    pub fn place_part(
        &mut self,
        request: &PlaceRequest,
        now: IstDateTime,
    ) -> Result<Placed, EntryRefusal> {
        self.overtrading
            .admit_part(request.trader, &clean(&request.symbol), now)
            .map_err(EntryRefusal::Overtrading)?;
        self.place(request, now).map_err(EntryRefusal::Book)
    }

    /// Places both of `legs`, or neither. Together they are one entry for the
    /// overtrading guard, which keeps it even when the book then refuses.
    ///
    /// # Errors
    ///
    /// The leg refused, 0 or 1, and why; the book is as it was.
    pub fn place_pair(
        &mut self,
        legs: [&PlaceRequest; 2],
        now: IstDateTime,
    ) -> Result<[Placed; 2], (usize, EntryRefusal)> {
        if let Some(leg) = legs.iter().position(|leg| !self.is_exit(leg)) {
            self.admit_entry(legs[leg], now)
                .map_err(|refusal| (leg, EntryRefusal::Overtrading(refusal)))?;
        }
        let before = self.clone();
        let both = self
            .place(legs[0], now)
            .map_err(|refusal| (0, EntryRefusal::Book(refusal)))
            .and_then(|first| {
                let second = self.place(legs[1], now);
                let second = second.map_err(|refusal| (1, EntryRefusal::Book(refusal)))?;
                Ok([first, second])
            });
        if both.is_err() {
            *self = before;
        }
        both
    }

    /// Accepts an order and fills it at once or leaves it resting.
    ///
    /// # Errors
    ///
    /// A [`Refusal`]; the book is unchanged.
    pub fn place(&mut self, request: &PlaceRequest, now: IstDateTime) -> Result<Placed, Refusal> {
        let symbol = clean(&request.symbol);
        let exchange = clean(&request.exchange);
        let strategy = request.strategy.trim().to_owned();
        let side = request.side;
        let order_type = request.order_type;
        if symbol.is_empty() {
            return Err(Refusal::SymbolRequired);
        }
        if exchange.is_empty() {
            return Err(Refusal::ExchangeRequired);
        }
        let mut quantity = quantity_of(request.quantity)?;
        let price = if order_type == OrderType::Market {
            slipped(request.price, &exchange, &symbol, side, self.slippage)
        } else {
            request.price
        };
        let trigger = request.trigger_price;
        rule_refusal(
            &symbol,
            &exchange,
            side,
            order_type,
            price,
            trigger,
            request.exit_only,
            now.date(),
        )?;
        if !price_in_range(price) || !price_in_range(trigger) {
            return Err(Refusal::OutOfRange);
        }
        if order_type != OrderType::StopMarket && price <= Decimal::ZERO {
            return Err(if order_type == OrderType::Market {
                Refusal::NoLivePrice
            } else {
                Refusal::LimitPriceNotPositive
            });
        }
        if matches!(order_type, OrderType::StopLimit | OrderType::StopMarket)
            && trigger <= Decimal::ZERO
        {
            return Err(Refusal::TriggerNotPositive);
        }

        let margin_price = if price > Decimal::ZERO {
            price
        } else {
            trigger
        };
        let product = request.product;
        let mut exit_results = Vec::new();
        if request.exit_only {
            let net = self.net_quantity(&symbol, &exchange, product);
            let (capped, results) =
                exit_admission(&symbol, &exchange, side, quantity, net, now.date())?;
            quantity = capped;
            exit_results = results;
        }
        let opening = if request.exit_only {
            0
        } else {
            self.opening_units(&symbol, &exchange, product, side, quantity, None)
        };
        let unit_margin = positive(request.unit_margin).filter(|margin| {
            brokers_margin(&symbol, &exchange, side, product)
                && !request.exit_only
                && price_in_range(*margin)
        });
        let need = match (side, unit_margin) {
            _ if opening == 0 => Decimal::ZERO,
            (_, Some(margin)) => Decimal::from(opening) * margin,
            (Side::Buy, None) => estimate_margin(
                &self.config,
                opening,
                margin_price,
                &symbol,
                &exchange,
                side,
                product,
            ),
            (Side::Sell, None) => {
                return Err(Refusal::InsufficientPosition {
                    need: quantity,
                    held: self.closable(&symbol, &exchange, product, side),
                    pending: self.pending(&symbol, &exchange, product, side, None),
                });
            }
        };
        let available = self.capital_view().available;
        if opening > 0 && need > available {
            return Err(Refusal::InsufficientCapital { need, available });
        }

        let immediate = positive(request.fill_price).filter(|fill| price_in_range(*fill));
        let complete = order_type == OrderType::Market || immediate.is_some();
        let fill_price = immediate.unwrap_or(price);
        let source = if complete { request.price_source } else { None };
        let id = self.next_order_id;
        self.next_order_id += 1;
        self.orders.push(PracticeOrder {
            id,
            symbol: symbol.clone(),
            exchange: exchange.clone(),
            side,
            quantity,
            price,
            trigger_price: trigger,
            stop_triggered: false,
            order_type,
            product,
            strategy: strategy.clone(),
            status: if complete {
                PracticeStatus::Complete
            } else {
                PracticeStatus::Pending
            },
            filled_qty: if complete { quantity } else { 0 },
            fill_price: complete.then_some(fill_price),
            fill_time: complete.then_some(now),
            price_source: source,
            unit_margin,
            exit_only: request.exit_only,
            created_at: now,
            updated_at: now,
        });
        if complete {
            self.record_trade(
                id,
                &symbol,
                &exchange,
                side,
                quantity,
                fill_price,
                product,
                &strategy,
                source,
                unit_margin,
                Charging::Estimate,
                now,
            );
        }
        self.refresh_used_margin();
        Ok(Placed {
            order_id: id,
            status: if complete {
                PracticeStatus::Complete
            } else {
                PracticeStatus::Pending
            },
            price: if complete { fill_price } else { price },
            price_source: source,
            exit_results,
        })
    }

    /// Fills resting orders whose condition a live price meets, oldest first.
    ///
    /// `ticks` maps `EXCHANGE:SYMBOL`, or a bare `SYMBOL`, to a live price;
    /// the qualified key wins. Answers the numbers of the orders filled.
    pub fn check_pending_fills(
        &mut self,
        ticks: &BTreeMap<String, Decimal>,
        now: IstDateTime,
    ) -> Vec<u64> {
        self.fill_pending(
            |exchange, symbol| {
                ticks
                    .get(&format!("{exchange}:{symbol}"))
                    .or_else(|| ticks.get(symbol))
                    .copied()
            },
            now,
        )
    }

    fn fill_pending(
        &mut self,
        ltp_of: impl Fn(&str, &str) -> Option<Decimal>,
        now: IstDateTime,
    ) -> Vec<u64> {
        let mut pending: Vec<(IstDateTime, u64)> = self
            .orders
            .iter()
            .filter(|order| {
                order.status == PracticeStatus::Pending && order.strategy != RESTORED_FROM_BACKUP
            })
            .map(|order| (order.created_at, order.id))
            .collect();
        pending.sort_unstable();
        let mut filled = Vec::new();
        for (_, id) in pending {
            let Some(index) = self.orders.iter().position(|order| order.id == id) else {
                continue;
            };
            let order = self.orders[index].clone();
            let Some(ltp) = ltp_of(&order.exchange, &order.symbol)
                .filter(|ltp| *ltp > Decimal::ZERO && price_in_range(*ltp))
            else {
                continue;
            };
            let buy = order.side == Side::Buy;
            let fill_price = match order.order_type {
                OrderType::Limit => {
                    let crosses = if buy {
                        ltp <= order.price
                    } else {
                        ltp >= order.price
                    };
                    crosses.then_some(order.price)
                }
                OrderType::StopLimit => {
                    let triggered_now = if buy {
                        ltp >= order.trigger_price
                    } else {
                        ltp <= order.trigger_price
                    };
                    if triggered_now && !order.stop_triggered {
                        let resting = &mut self.orders[index];
                        resting.stop_triggered = true;
                        resting.updated_at = now;
                    }
                    if order.stop_triggered {
                        // Set off earlier, it rests as a limit order.
                        let crosses = if buy {
                            ltp <= order.price
                        } else {
                            ltp >= order.price
                        };
                        crosses.then_some(order.price)
                    } else if triggered_now {
                        // Set off now, it meets the market: its limit, which
                        // may lie far past the trigger, is only the worst
                        // price it takes.
                        self.crossing_fill(
                            &order.exchange,
                            &order.symbol,
                            order.side,
                            order.price,
                            ltp,
                        )
                    } else {
                        None
                    }
                }
                OrderType::StopMarket => {
                    let reached = if buy {
                        ltp >= order.trigger_price
                    } else {
                        ltp <= order.trigger_price
                    };
                    reached.then(|| {
                        slipped(
                            ltp,
                            &order.exchange,
                            &order.symbol,
                            order.side,
                            self.slippage,
                        )
                    })
                }
                OrderType::Market => None,
            };
            let Some(fill_price) = fill_price else {
                continue;
            };
            let closable = self.closable(&order.symbol, &order.exchange, order.product, order.side);
            let (quantity, opening) = if order.exit_only {
                (order.quantity.min(closable), 0)
            } else {
                (order.quantity, order.quantity.saturating_sub(closable))
            };
            let too_much = opening > 0
                && self
                    .opening_margin(&order, opening, fill_price)
                    .is_none_or(|proposed| {
                        let committed = self.used_margin_with(&self.config, Some(id));
                        committed + proposed > self.capital.current
                    });
            // What may not open the units past the position still closes it.
            let (quantity, refused) = match (too_much, closable) {
                (true, 0) => (quantity, true),
                (true, closable) => (closable, false),
                (false, _) => (quantity, false),
            };
            let resting = &mut self.orders[index];
            resting.updated_at = now;
            if refused || quantity == 0 {
                resting.status = if refused {
                    PracticeStatus::Rejected
                } else {
                    PracticeStatus::Cancelled
                };
                self.refresh_used_margin();
                continue;
            }
            resting.status = PracticeStatus::Complete;
            resting.filled_qty = quantity;
            resting.fill_price = Some(fill_price);
            resting.fill_time = Some(now);
            self.record_trade(
                id,
                &order.symbol,
                &order.exchange,
                order.side,
                quantity,
                fill_price,
                order.product,
                &order.strategy,
                Some(PriceSource::Ltp),
                order.unit_margin,
                Charging::Estimate,
                now,
            );
            self.refresh_used_margin();
            filled.push(id);
        }
        filled
    }

    /// Cancels one resting order.
    ///
    /// # Errors
    ///
    /// [`Refusal::NotPending`] when the order is not resting.
    pub fn cancel(&mut self, id: u64, now: IstDateTime) -> Result<(), Refusal> {
        let order = self
            .orders
            .iter_mut()
            .find(|order| order.id == id && order.status == PracticeStatus::Pending)
            .ok_or(Refusal::NotPending)?;
        order.status = PracticeStatus::Cancelled;
        order.updated_at = now;
        self.refresh_used_margin();
        Ok(())
    }

    /// Cancels every resting order; answers how many.
    pub fn cancel_all(&mut self, now: IstDateTime) -> usize {
        let count = self.cancel_where(|_| true, now);
        self.refresh_used_margin();
        count
    }

    fn cancel_where(
        &mut self,
        matches: impl Fn(&PracticeOrder) -> bool,
        now: IstDateTime,
    ) -> usize {
        let mut count = 0;
        for order in &mut self.orders {
            if order.status == PracticeStatus::Pending && matches(order) {
                order.status = PracticeStatus::Cancelled;
                order.updated_at = now;
                count += 1;
            }
        }
        count
    }

    /// Changes a resting order's quantity, prices or type. A changed SL
    /// order waits for its trigger again.
    ///
    /// # Errors
    ///
    /// A [`Refusal`]; the book is unchanged.
    pub fn modify(
        &mut self,
        id: u64,
        request: &ModifyRequest,
        now: IstDateTime,
    ) -> Result<(), Refusal> {
        let order = self
            .orders
            .iter()
            .find(|order| order.id == id && order.status == PracticeStatus::Pending)
            .ok_or(Refusal::NotPending)?
            .clone();
        let quantity = quantity_of(
            request
                .quantity
                .unwrap_or(i64::try_from(order.quantity).unwrap_or(i64::MAX)),
        )?;
        let price = request.price.unwrap_or(order.price);
        let trigger = request.trigger_price.unwrap_or(order.trigger_price);
        let order_type = request.order_type.unwrap_or(order.order_type);
        if order_type == OrderType::Market {
            return Err(Refusal::InvalidModification);
        }
        let net = self.net_quantity(&order.symbol, &order.exchange, order.product);
        let closes = order.exit_only
            || exit_open_quantity(net, order.side) >= i64::try_from(quantity).unwrap_or(i64::MAX);
        rule_refusal(
            &order.symbol,
            &order.exchange,
            order.side,
            order_type,
            price,
            trigger,
            closes,
            now.date(),
        )?;
        if !price_in_range(price) || !price_in_range(trigger) {
            return Err(Refusal::OutOfRange);
        }
        if order_type != OrderType::StopMarket && price <= Decimal::ZERO {
            return Err(Refusal::LimitPriceNotPositive);
        }
        if order_type != OrderType::Limit && trigger <= Decimal::ZERO {
            return Err(Refusal::TriggerNotPositive);
        }
        let closable = self.closable(&order.symbol, &order.exchange, order.product, order.side);
        // An exit is cut to what is open as it fills, but never grows past it.
        if order.exit_only && quantity > order.quantity && quantity > closable {
            return Err(Refusal::ModifiedQuantityExceedsPosition);
        }
        let opening = self.opened_by(&order, quantity);
        if opening > 0 {
            let margin_price = if price > Decimal::ZERO {
                price
            } else {
                trigger
            };
            let proposed = self
                .opening_margin(&order, opening, margin_price)
                .ok_or(Refusal::ModifiedQuantityExceedsPosition)?;
            let committed = self.used_margin_with(&self.config, Some(id));
            if committed + proposed > self.capital.current {
                return Err(Refusal::ModifiedOrderExceedsCapital);
            }
        }
        if let Some(resting) = self.orders.iter_mut().find(|resting| resting.id == id) {
            resting.quantity = quantity;
            resting.price = price;
            resting.trigger_price = trigger;
            resting.order_type = order_type;
            resting.stop_triggered = false;
            resting.updated_at = now;
        }
        self.refresh_used_margin();
        Ok(())
    }

    // ------------------------------------------------------------------
    // Live prices
    // ------------------------------------------------------------------

    /// Applies one live price: marks the contract's open positions, fills
    /// the resting orders it meets and marks again after a fill. A price that
    /// is not positive, or a blank contract, changes nothing. Answers the
    /// numbers of the orders filled.
    pub fn process_tick(
        &mut self,
        exchange: &str,
        symbol: &str,
        ltp: Decimal,
        now: IstDateTime,
    ) -> Vec<u64> {
        let exchange = clean(exchange);
        let symbol = clean(symbol);
        if exchange.is_empty() || symbol.is_empty() || ltp <= Decimal::ZERO || !price_in_range(ltp)
        {
            return Vec::new();
        }
        self.mark(&exchange, &symbol, ltp, now);
        let filled = self.fill_pending(
            |order_exchange, order_symbol| {
                (order_exchange == exchange && order_symbol == symbol).then_some(ltp)
            },
            now,
        );
        if !filled.is_empty() {
            self.mark(&exchange, &symbol, ltp, now);
        }
        filled
    }

    fn mark(&mut self, exchange: &str, symbol: &str, ltp: Decimal, now: IstDateTime) {
        let mut marked = false;
        for position in &mut self.positions {
            if position.exchange == exchange && position.symbol == symbol && position.net_qty != 0 {
                position.unrealised_pnl =
                    (ltp - position.avg_price) * Decimal::from(position.net_qty);
                position.updated_at = now;
                position.price_source = None;
                position.last_mark = Some(ltp);
                marked = true;
            }
        }
        if marked {
            self.record_daily_pnl(now);
        }
    }

    // ------------------------------------------------------------------
    // Square-off and expiry
    // ------------------------------------------------------------------

    /// Closes every open position at its live price and cancels every
    /// resting order. Every mark is checked before anything changes.
    /// Answers how many positions were closed.
    ///
    /// `ticks` is keyed as in [`Self::check_pending_fills`].
    ///
    /// # Errors
    ///
    /// [`Refusal::MissingMarks`] naming each `EXCHANGE:SYMBOL` with no
    /// positive price; the book is unchanged.
    pub fn square_off_all(
        &mut self,
        ticks: &BTreeMap<String, Decimal>,
        now: IstDateTime,
    ) -> Result<usize, Refusal> {
        let mut open: Vec<(String, String, Product, i64)> = self
            .positions
            .iter()
            .filter(|p| p.net_qty != 0)
            .map(|p| (p.exchange.clone(), p.symbol.clone(), p.product, p.net_qty))
            .collect();
        if open.is_empty() {
            return Ok(0);
        }
        open.sort_by(|a, b| (&a.0, &a.1, a.2.code()).cmp(&(&b.0, &b.1, b.2.code())));
        let mut marks = Vec::with_capacity(open.len());
        let mut missing = Vec::new();
        for (exchange, symbol, _, _) in &open {
            let mark = ticks
                .get(&format!("{exchange}:{symbol}"))
                .or_else(|| ticks.get(symbol))
                .copied()
                .filter(|mark| *mark > Decimal::ZERO && price_in_range(*mark));
            match mark {
                Some(mark) => marks.push(mark),
                None => missing.push(format!("{exchange}:{symbol}")),
            }
        }
        if !missing.is_empty() {
            return Err(Refusal::MissingMarks(missing));
        }
        self.cancel_where(|_| true, now);
        for ((exchange, symbol, product, net), mark) in open.iter().zip(marks) {
            self.close_position(
                exchange,
                symbol,
                *product,
                *net,
                mark,
                SQUARE_OFF_STRATEGY,
                None,
                Charging::Estimate,
                now,
            );
        }
        self.refresh_used_margin();
        self.record_daily_pnl(now);
        Ok(open.len())
    }

    /// The daily intraday square-off, as the sandbox's MIS square-off does
    /// it. On every exchange with open MIS positions or resting MIS orders
    /// whose square-off time has come at `now`
    /// ([`PracticeConfig::square_off_due`]) and that `trading_day` says is
    /// trading on `now`'s date (`None`, an unreadable calendar, is not
    /// trading), it cancels the resting MIS orders and closes each open MIS
    /// position at its tick. NRML and CNC positions and orders are never
    /// touched.
    ///
    /// `marks` maps `EXCHANGE:SYMBOL` to the last tick and when it came. A
    /// position closes only at a positive tick no older than
    /// [`SQUARE_OFF_MARK_MAX_AGE_SECONDS`] (and not from the future); one
    /// without such a tick stays open, is listed under `needs_price`, and is
    /// tried again on the next check, while the others close. Nothing is
    /// closed at a made-up price, and a check that finds everything flat
    /// does nothing.
    pub fn square_off_intraday(
        &mut self,
        marks: &BTreeMap<String, (Decimal, IstDateTime)>,
        trading_day: impl Fn(&str, Date) -> Option<bool>,
        now: IstDateTime,
    ) -> IntradaySquareOff {
        let mut result = IntradaySquareOff::default();
        let mut open: Vec<(String, String, i64)> = self
            .positions
            .iter()
            .filter(|p| p.net_qty != 0 && p.product == Product::Mis)
            .map(|p| (p.exchange.clone(), p.symbol.clone(), p.net_qty))
            .collect();
        open.sort();
        let mut exchanges: Vec<String> = open
            .iter()
            .map(|(exchange, _, _)| exchange.clone())
            .chain(
                self.orders
                    .iter()
                    .filter(|o| o.status == PracticeStatus::Pending && o.product == Product::Mis)
                    .map(|o| o.exchange.clone()),
            )
            .collect();
        exchanges.sort();
        exchanges.dedup();
        let mut due = Vec::new();
        for exchange in exchanges {
            if !self.config.square_off_due(&exchange, now) {
                continue;
            }
            if trading_day(&exchange, now.date()) == Some(true) {
                due.push(exchange);
            } else {
                result.skipped.push(exchange);
            }
        }
        if due.is_empty() {
            return result;
        }
        let open = open
            .into_iter()
            .filter(|(exchange, _, _)| due.contains(exchange))
            .map(|(exchange, symbol, net)| (exchange, symbol, Product::Mis, net))
            .collect();
        self.close_at_marks(
            SQUARE_OFF_STRATEGY,
            open,
            |order, _| order.product == Product::Mis && due.contains(&order.exchange),
            marks,
            now,
            &mut result,
        );
        result
    }

    /// Closes every MCX and currency position, whatever its product, before its
    /// contract ends: nobody gives or takes goods in Practice, and the rate a
    /// currency contract settles at is not known here. That is on
    /// [`Dated::last_day`], at the exchange's square-off time or the earlier
    /// one of [`Ending::closes_at`], and at any later time the exchange trades. It cancels the orders resting on such a contract and
    /// closes the position on the terms of [`Self::square_off_intraday`].
    ///
    /// A contract whose expiry has passed has no more prices, so what is left
    /// of it closes at its last one, however old that is.
    pub fn leave_commodities(
        &mut self,
        marks: &BTreeMap<String, (Decimal, IstDateTime)>,
        trading_day: impl Fn(&str, Date) -> Option<bool>,
        now: IstDateTime,
    ) -> IntradaySquareOff {
        let today = now.date();
        let config = self.config.clone();
        // Whether its expiry has passed, for a contract that has to go now.
        let ends = |exchange: &str, symbol: &str| {
            let contract = Dated::read(exchange, symbol)?;
            let last = contract.last_day(|on| trading_day(exchange, on));
            let trades_today = trading_day(exchange, today) == Some(true);
            let usual = config.square_off_time(exchange);
            let at_the_time = now.time() >= contract.ending.closes_at(usual);
            let over = contract.expiry < today;
            (over || trades_today && (last < today || last == today && at_the_time)).then_some(over)
        };
        let mut marks = marks.clone();
        let mut open = Vec::new();
        for position in self.positions.iter().filter(|p| p.net_qty != 0) {
            let Some(over) = ends(&position.exchange, &position.symbol) else {
                continue;
            };
            let key = format!("{}:{}", position.exchange, position.symbol);
            if over
                && let Some(price) = marks
                    .get(&key)
                    .map(|(price, _)| *price)
                    .or(position.last_mark)
            {
                marks.insert(key, (price, now));
            }
            open.push((
                position.exchange.clone(),
                position.symbol.clone(),
                position.product,
                position.net_qty,
            ));
        }
        open.sort_by(|a, b| (&a.0, &a.1, a.2.code()).cmp(&(&b.0, &b.1, b.2.code())));
        let mut result = IntradaySquareOff::default();
        self.close_at_marks(
            EXPIRY_STRATEGY,
            open,
            |order, _| ends(&order.exchange, &order.symbol).is_some(),
            &marks,
            now,
            &mut result,
        );
        result
    }

    /// Closes the whole account, whatever the product: cancels every resting
    /// order, then closes each open position at its tick, on the same terms
    /// as [`Self::square_off_intraday`]. A position without a tick young
    /// enough stays open and is listed under `needs_price`; so does one whose
    /// market `open` says is closed. The orders that would close it keep
    /// resting with it, so it is never left without its stop. Call it again
    /// until none is left.
    pub fn close_all(
        &mut self,
        marks: &BTreeMap<String, (Decimal, IstDateTime)>,
        open: impl Fn(&str, &str) -> bool,
        now: IstDateTime,
    ) -> IntradaySquareOff {
        let mut result = IntradaySquareOff::default();
        let mut held: Vec<_> = self
            .positions
            .iter()
            .filter(|p| p.net_qty != 0)
            .map(|p| (p.exchange.clone(), p.symbol.clone(), p.product, p.net_qty))
            .collect();
        held.sort_by(|a, b| (&a.0, &a.1, a.2.code()).cmp(&(&b.0, &b.1, b.2.code())));
        let mut closing = Vec::new();
        for position in &held {
            if open(&position.0, &position.1) {
                closing.push(position.clone());
            } else {
                result
                    .needs_price
                    .push(format!("{}:{}", position.0, position.1));
            }
        }
        let closes = |order: &PracticeOrder| {
            held.iter().any(|(exchange, symbol, product, net)| {
                (exchange, symbol, *product) == (&order.exchange, &order.symbol, order.product)
                    && (order.exit_only
                        || i64::try_from(order.quantity)
                            .is_ok_and(|units| units <= exit_open_quantity(*net, order.side)))
            })
        };
        self.close_at_marks(
            SQUARE_OFF_STRATEGY,
            closing,
            |order, left| {
                let contract = format!("{}:{}", order.exchange, order.symbol);
                !(left.contains(&contract) && closes(order))
            },
            marks,
            now,
            &mut result,
        );
        result
    }

    /// Closes the positions of a group, `(exchange, symbol, product)` each, at
    /// their ticks as [`Self::close_all`] does, in this order: what was sold,
    /// then shares and futures bought, then options bought, which may be the
    /// hedge of the others. Each waits until the ones before it are closed.
    /// The group's resting orders are cancelled, except those that would close
    /// a position still open. Call it again until none is left.
    pub fn close_group(
        &mut self,
        group: &[(String, String, Product)],
        marks: &BTreeMap<String, (Decimal, IstDateTime)>,
        open: impl Fn(&str, &str) -> bool,
        now: IstDateTime,
    ) -> IntradaySquareOff {
        let mut result = IntradaySquareOff::default();
        for turn in 0..3 {
            let mut held: Vec<_> = self
                .positions
                .iter()
                .filter(|p| {
                    p.net_qty != 0
                        && group.iter().any(|(exchange, symbol, product)| {
                            (exchange, symbol, *product) == (&p.exchange, &p.symbol, p.product)
                        })
                })
                .map(|p| (p.exchange.clone(), p.symbol.clone(), p.product, p.net_qty))
                .collect();
            held.sort_by(|a, b| (&a.0, &a.1, a.2.code()).cmp(&(&b.0, &b.1, b.2.code())));
            let mut closing = Vec::new();
            for position in &held {
                if close_turn(&position.1, position.3) != turn {
                    continue;
                }
                if open(&position.0, &position.1) {
                    closing.push(position.clone());
                } else {
                    result
                        .needs_price
                        .push(format!("{}:{}", position.0, position.1));
                }
            }
            let going: Vec<_> = closing.clone();
            self.close_at_marks(
                GROUP_STOP_STRATEGY,
                closing,
                |order, left| {
                    let of = |exchange: &String, symbol: &String, product: Product| {
                        (exchange, symbol, product)
                            == (&order.exchange, &order.symbol, order.product)
                    };
                    let contract = format!("{}:{}", order.exchange, order.symbol);
                    let goes =
                        going.iter().any(|(e, s, p, _)| of(e, s, *p)) && !left.contains(&contract);
                    let closes = held.iter().any(|(e, s, p, net)| {
                        of(e, s, *p)
                            && (order.exit_only
                                || i64::try_from(order.quantity).is_ok_and(|units| {
                                    units <= exit_open_quantity(*net, order.side)
                                }))
                    });
                    group.iter().any(|(e, s, p)| of(e, s, *p)) && (goes || !closes)
                },
                marks,
                now,
                &mut result,
            );
            if !result.needs_price.is_empty() {
                break;
            }
        }
        result
    }

    /// Closes `units` of one position, `(exchange, symbol, product)`, or all
    /// of it with `None`, at its tick as [`Self::close_all`] does, under the
    /// label `strategy`. What would close a position that is gone is cancelled
    /// with the last of it, and with `None` so is every other order resting on
    /// it. Nothing happens while `open` says its market is closed or its tick
    /// is too old: it is then listed under `needs_price`. Call it again.
    pub fn close_part(
        &mut self,
        strategy: &str,
        (exchange, symbol, product): (&str, &str, Product),
        units: Option<u64>,
        marks: &BTreeMap<String, (Decimal, IstDateTime)>,
        open: impl Fn(&str, &str) -> bool,
        now: IstDateTime,
    ) -> IntradaySquareOff {
        let mut result = IntradaySquareOff::default();
        let net = self.net_quantity(symbol, exchange, product);
        if net == 0 {
            return result;
        }
        if !open(exchange, symbol) {
            result.needs_price.push(format!("{exchange}:{symbol}"));
            return result;
        }
        let part = units
            .and_then(|units| i64::try_from(units).ok())
            .filter(|units| *units < net.abs());
        let closing = part.map_or(net, |units| units * net.signum());
        if closing == 0 {
            return result;
        }
        self.close_at_marks(
            strategy,
            vec![(exchange.to_owned(), symbol.to_owned(), product, closing)],
            |order, left| {
                (
                    order.exchange.as_str(),
                    order.symbol.as_str(),
                    order.product,
                ) == (exchange, symbol, product)
                    && left.is_empty()
                    && part.is_none()
                    && (units.is_none() || order.exit_only)
            },
            marks,
            now,
            &mut result,
        );
        result
    }

    /// The margin in use once the resting order `id` is changed to `quantity`
    /// units at `price` (its trigger, when it has no price). `None` when it
    /// would then open nothing, or is not resting.
    #[must_use]
    pub fn margin_after_change(&self, id: u64, quantity: u64, price: Decimal) -> Option<Decimal> {
        let order = self
            .order(id)
            .filter(|order| order.status == PracticeStatus::Pending)?;
        let opening = self.opened_by(order, quantity);
        if opening == 0 {
            return None;
        }
        let margin = self.opening_margin(order, opening, price)?;
        Some(self.used_margin_with(&self.config, Some(id)) + margin)
    }

    /// Cancels the resting orders `cancel` names, told which contracts stay
    /// open, and closes each position of `open` at a tick no older than
    /// [`SQUARE_OFF_MARK_MAX_AGE_SECONDS`].
    fn close_at_marks(
        &mut self,
        strategy: &str,
        open: Vec<(String, String, Product, i64)>,
        cancel: impl Fn(&PracticeOrder, &[String]) -> bool,
        marks: &BTreeMap<String, (Decimal, IstDateTime)>,
        now: IstDateTime,
        result: &mut IntradaySquareOff,
    ) {
        let max_age = time::Duration::seconds(SQUARE_OFF_MARK_MAX_AGE_SECONDS);
        let mut closing = Vec::new();
        for (exchange, symbol, product, net) in open {
            let key = format!("{exchange}:{symbol}");
            let fresh = marks.get(&key).and_then(|&(price, at)| {
                let age = now.as_offset() - at.as_offset();
                (price > Decimal::ZERO
                    && price_in_range(price)
                    && !age.is_negative()
                    && age <= max_age)
                    .then_some(price)
            });
            match fresh {
                Some(price) => closing.push((exchange, symbol, product, net, price)),
                None => result.needs_price.push(key),
            }
        }
        for order in &mut self.orders {
            if order.status == PracticeStatus::Pending && cancel(order, &result.needs_price) {
                order.status = PracticeStatus::Cancelled;
                order.updated_at = now;
                result.cancelled.push(order.id);
            }
        }
        for (exchange, symbol, product, net, price) in closing {
            result.closed.push(self.next_order_id);
            let side = if net > 0 { Side::Sell } else { Side::Buy };
            self.close_position(
                &exchange,
                &symbol,
                product,
                net,
                slipped(price, &exchange, &symbol, side, self.slippage),
                strategy,
                Some(PriceSource::Ltp),
                Charging::Estimate,
                now,
            );
        }
        if !result.cancelled.is_empty() || !result.closed.is_empty() {
            self.refresh_used_margin();
            self.record_daily_pnl(now);
        }
    }

    /// The money the account began `on` with and what the day has made of it
    /// since: the account's gross P&L less what it was at the end of the
    /// session before, and less the charges of the day's fills.
    #[must_use]
    pub fn day(&self, on: Date) -> DayMoney {
        let realised: Decimal = self.positions.iter().map(|p| p.realised_pnl).sum();
        let unrealised: Decimal = self.positions.iter().map(|p| p.unrealised_pnl).sum();
        let before = self
            .daily
            .iter()
            .filter(|day| day.session_date < on)
            .max_by_key(|day| day.session_date)
            .map_or(Decimal::ZERO, |day| day.gross);
        let charges: Decimal = self
            .trades
            .iter()
            .filter(|trade| trade.traded_at.date() == on)
            .map(|trade| trade.charges.total())
            .sum();
        DayMoney {
            opening: self.capital.current - realised + before,
            pnl: realised + unrealised - before - charges,
        }
    }

    /// The margin `request` would block, as [`Self::place`] works it out:
    /// zero for the units that close a position. `None` for a sale that may
    /// not open a short.
    #[must_use]
    pub fn margin_for(&self, request: &PlaceRequest) -> Option<Decimal> {
        let (symbol, exchange) = (clean(&request.symbol), clean(&request.exchange));
        let quantity = u64::try_from(request.quantity).unwrap_or(0);
        let opening = if request.exit_only {
            0
        } else {
            self.opening_units(
                &symbol,
                &exchange,
                request.product,
                request.side,
                quantity,
                None,
            )
        };
        if opening == 0 {
            return Some(Decimal::ZERO);
        }
        let price = positive(Some(request.price)).unwrap_or(request.trigger_price);
        match (positive(request.unit_margin), request.side) {
            (Some(margin), _)
                if brokers_margin(&symbol, &exchange, request.side, request.product) =>
            {
                Some(Decimal::from(opening) * margin)
            }
            (_, Side::Buy) => Some(estimate_margin(
                &self.config,
                opening,
                price,
                &symbol,
                &exchange,
                request.side,
                request.product,
            )),
            (_, Side::Sell) => None,
        }
    }

    /// Ends a liquidated perpetual at `price`, where its margin is gone. The
    /// exchange keeps what is left of it, so there is no fee on top.
    pub(super) fn end_liquidated(
        &mut self,
        symbol: &str,
        product: Product,
        net: i64,
        price: Decimal,
        now: IstDateTime,
    ) {
        self.close_position(
            CRYPTO,
            symbol,
            product,
            net,
            price,
            LIQUIDATION_STRATEGY,
            Some(PriceSource::Ltp),
            Charging::Set(FillCharges::NotEstimated),
            now,
        );
        self.refresh_used_margin();
    }

    /// Settles what is held of the crypto option `symbol` at what it paid,
    /// `worth` rupees a contract. The exchange's fee for a settlement is
    /// counted as that of a fill, and is nothing when it paid nothing.
    /// Answers how many positions.
    pub fn settle_option(&mut self, symbol: &str, worth: Decimal, now: IstDateTime) -> usize {
        let held: Vec<(Product, i64)> = self
            .positions
            .iter()
            .filter(|held| held.exchange == CRYPTO && held.symbol == symbol && held.net_qty != 0)
            .map(|held| (held.product, held.net_qty))
            .collect();
        for (product, net) in &held {
            self.close_position(
                CRYPTO,
                symbol,
                *product,
                *net,
                worth,
                EXPIRY_STRATEGY,
                None,
                Charging::Estimate,
                now,
            );
        }
        if !held.is_empty() {
            self.refresh_used_margin();
        }
        held.len()
    }

    #[allow(clippy::too_many_arguments)]
    fn close_position(
        &mut self,
        exchange: &str,
        symbol: &str,
        product: Product,
        net: i64,
        price: Decimal,
        strategy: &str,
        price_source: Option<PriceSource>,
        charging: Charging,
        now: IstDateTime,
    ) {
        let side = if net > 0 { Side::Sell } else { Side::Buy };
        let quantity = net.unsigned_abs();
        let id = self.next_order_id;
        self.next_order_id += 1;
        self.orders.push(PracticeOrder {
            id,
            symbol: symbol.to_owned(),
            exchange: exchange.to_owned(),
            side,
            quantity,
            price,
            trigger_price: Decimal::ZERO,
            stop_triggered: false,
            order_type: OrderType::Market,
            product,
            strategy: strategy.to_owned(),
            status: PracticeStatus::Complete,
            filled_qty: quantity,
            fill_price: Some(price),
            fill_time: Some(now),
            price_source,
            unit_margin: None,
            exit_only: false,
            created_at: now,
            updated_at: now,
        });
        self.record_trade(
            id,
            symbol,
            exchange,
            side,
            quantity,
            price,
            product,
            strategy,
            price_source,
            None,
            charging,
            now,
        );
    }

    // ------------------------------------------------------------------
    // Capital and policy
    // ------------------------------------------------------------------

    /// Adds (positive) or removes (negative) capital; answers the new
    /// capital.
    ///
    /// # Errors
    ///
    /// [`Refusal::RemovesMoreThanCapital`] when the capital would go below
    /// zero, [`Refusal::BelowCommittedMargin`] when it would go below the
    /// blocked margin, and [`Refusal::OutOfRange`] for an amount past
    /// [`MAX_CAPITAL`]; the book is unchanged.
    pub fn adjust_capital(&mut self, amount: Decimal) -> Result<Decimal, Refusal> {
        if amount.abs() > MAX_CAPITAL {
            return Err(Refusal::OutOfRange);
        }
        let current = self.capital.current + amount;
        if amount > Decimal::ZERO {
            // Losses past the capital can leave it below what is blocked.
            self.capital.current = current;
            return Ok(current);
        }
        if current < Decimal::ZERO {
            return Err(Refusal::RemovesMoreThanCapital {
                amount: amount.abs(),
                current: self.capital.current,
            });
        }
        if current < self.capital.used_margin {
            return Err(Refusal::BelowCommittedMargin(self.capital.used_margin));
        }
        self.capital.current = current;
        Ok(current)
    }

    /// Replaces the policy. A new starting capital moves the capital by the
    /// difference, and the margin is worked out again under the new
    /// leverage.
    ///
    /// # Errors
    ///
    /// [`Refusal::Config`] for a refused policy and
    /// [`Refusal::PolicyBelowMargin`] when the new margin would be more
    /// than the capital; the book is unchanged.
    pub fn update_config(&mut self, config: PracticeConfig) -> Result<(), Refusal> {
        config.validate().map_err(Refusal::Config)?;
        let current =
            self.capital.current + (config.starting_capital - self.config.starting_capital);
        let margin = self.used_margin_with(&config, None);
        if margin > current {
            return Err(Refusal::PolicyBelowMargin(margin));
        }
        self.capital = Capital {
            initial: config.starting_capital,
            current,
            used_margin: margin,
        };
        self.config = config;
        Ok(())
    }

    /// Works out the blocked margin again: open positions at their average
    /// price and resting buys at their limit, or trigger when there is none.
    pub fn refresh_used_margin(&mut self) {
        self.capital.used_margin = self.used_margin_with(&self.config, None);
    }

    fn used_margin_with(&self, config: &PracticeConfig, exclude: Option<u64>) -> Decimal {
        let positions: Decimal = self
            .positions
            .iter()
            .filter(|p| p.net_qty != 0)
            .map(|p| {
                let units = p.net_qty.unsigned_abs();
                let side = if p.net_qty > 0 { Side::Buy } else { Side::Sell };
                match p.unit_margin {
                    Some(margin) => Decimal::from(units) * margin,
                    None => estimate_margin(
                        config,
                        units,
                        p.avg_price,
                        &p.symbol,
                        &p.exchange,
                        side,
                        p.product,
                    ),
                }
            })
            .sum();
        // What the orders before it leave to close on each contract.
        let mut left: BTreeMap<(&str, &str, &str, bool), u64> = BTreeMap::new();
        let mut resting = Decimal::ZERO;
        for o in &self.orders {
            if o.status != PracticeStatus::Pending || Some(o.id) == exclude {
                continue;
            }
            let buy = o.side == Side::Buy;
            let left = left
                .entry((&o.exchange, &o.symbol, o.product.code(), buy))
                .or_insert_with(|| self.closable(&o.symbol, &o.exchange, o.product, o.side));
            let opening = o.quantity.saturating_sub(*left);
            *left = left.saturating_sub(o.quantity);
            if opening == 0 || o.exit_only {
                continue;
            }
            let price = if o.price > Decimal::ZERO {
                o.price
            } else {
                o.trigger_price
            };
            resting += Self::margin_of(config, o, opening, price).unwrap_or_default();
        }
        positions + resting
    }

    /// The margin of `units` that `order` opens at `price`; `None` for a
    /// sale that may not open a short.
    fn opening_margin(&self, order: &PracticeOrder, units: u64, price: Decimal) -> Option<Decimal> {
        Self::margin_of(&self.config, order, units, price)
    }

    fn margin_of(
        config: &PracticeConfig,
        order: &PracticeOrder,
        units: u64,
        price: Decimal,
    ) -> Option<Decimal> {
        match (order.unit_margin, order.side) {
            (Some(margin), _) => Some(Decimal::from(units) * margin),
            (None, Side::Buy) => Some(estimate_margin(
                config,
                units,
                price,
                &order.symbol,
                &order.exchange,
                order.side,
                order.product,
            )),
            (None, Side::Sell) => None,
        }
    }

    // ------------------------------------------------------------------
    // The position book
    // ------------------------------------------------------------------

    fn net_quantity(&self, symbol: &str, exchange: &str, product: Product) -> i64 {
        self.position(symbol, exchange, product)
            .map_or(0, |p| p.net_qty)
    }

    /// The units resting on `side` of a contract.
    fn pending(
        &self,
        symbol: &str,
        exchange: &str,
        product: Product,
        side: Side,
        exclude: Option<u64>,
    ) -> u64 {
        self.orders
            .iter()
            .filter(|o| {
                o.side == side
                    && o.status == PracticeStatus::Pending
                    && o.symbol == symbol
                    && o.exchange == exchange
                    && o.product == product
                    && Some(o.id) != exclude
            })
            .map(|o| o.quantity)
            .sum()
    }

    #[allow(clippy::too_many_arguments)]
    fn record_trade(
        &mut self,
        order_id: u64,
        symbol: &str,
        exchange: &str,
        side: Side,
        quantity: u64,
        price: Decimal,
        product: Product,
        strategy: &str,
        price_source: Option<PriceSource>,
        unit_margin: Option<Decimal>,
        charging: Charging,
        now: IstDateTime,
    ) {
        let charges = match charging {
            Charging::Estimate if exchange == CRYPTO => {
                let units = Decimal::from(quantity);
                let fee = if OptionName::read(symbol).is_none() {
                    Some(delta_fee(None, Liquidity::Taker, price * units))
                } else {
                    let coins = self.coins_worth.get(symbol);
                    coins.map(|coins| {
                        delta_fee(Some(price * units), Liquidity::Taker, *coins * units)
                    })
                };
                match fee {
                    Some(Ok(fee)) => FillCharges::Recorded(fee),
                    Some(Err(refused)) => FillCharges::Unavailable(refused.code()),
                    None => FillCharges::Unavailable("coin_price_unknown"),
                }
            }
            Charging::Estimate => match estimate_practice_fill(
                symbol,
                exchange,
                product.code(),
                side,
                quantity,
                price,
                now.date(),
            ) {
                Ok(breakdown) => FillCharges::Estimated(breakdown),
                Err(refused) => FillCharges::Unavailable(refused.code()),
            },
            Charging::Set(charges) => charges,
        };
        let id = self.next_trade_id;
        self.next_trade_id += 1;
        self.trades.push(PracticeTrade {
            id,
            order_id,
            symbol: symbol.to_owned(),
            exchange: exchange.to_owned(),
            side,
            quantity,
            price,
            product,
            strategy: strategy.to_owned(),
            price_source,
            traded_at: now,
            charges,
        });
        self.update_position(
            symbol,
            exchange,
            product,
            side,
            quantity,
            price,
            price_source,
            unit_margin,
            now,
        );
        self.record_daily_pnl(now);
    }

    #[allow(clippy::too_many_arguments)]
    fn update_position(
        &mut self,
        symbol: &str,
        exchange: &str,
        product: Product,
        side: Side,
        quantity: u64,
        price: Decimal,
        price_source: Option<PriceSource>,
        unit_margin: Option<Decimal>,
        now: IstDateTime,
    ) {
        let units = Decimal::from(quantity);
        let notional = units * price;
        let each = |price| estimate_margin(&self.config, 1, price, symbol, exchange, side, product);
        let signed = i64::try_from(quantity).unwrap_or(i64::MAX);
        let Some(position) = self
            .positions
            .iter_mut()
            .find(|p| p.symbol == symbol && p.exchange == exchange && p.product == product)
        else {
            let buy = side == Side::Buy;
            self.positions.push(PracticePosition {
                symbol: symbol.to_owned(),
                exchange: exchange.to_owned(),
                product,
                net_qty: if buy { signed } else { -signed },
                avg_price: price,
                buy_qty: if buy { quantity } else { 0 },
                buy_value: if buy { notional } else { Decimal::ZERO },
                sell_qty: if buy { 0 } else { quantity },
                sell_value: if buy { Decimal::ZERO } else { notional },
                realised_pnl: Decimal::ZERO,
                unrealised_pnl: Decimal::ZERO,
                price_source,
                last_mark: None,
                unit_margin,
                updated_at: now,
            });
            return;
        };
        let net = position.net_qty;
        let avg = position.avg_price;
        let realised = position.realised_pnl;
        let (new_net, new_avg, new_realised) = match side {
            Side::Buy => {
                let new_net = net.saturating_add(signed);
                position.buy_qty = position.buy_qty.saturating_add(quantity);
                position.buy_value += notional;
                if net < 0 {
                    // Covering a short realises (entry - cover) on the closed
                    // quantity; a buy that crosses flat starts the long at its price.
                    let closed = Decimal::from(quantity.min(net.unsigned_abs()));
                    let new_avg = if new_net > 0 { price } else { avg };
                    (new_net, new_avg, realised + closed * (avg - price))
                } else {
                    let new_avg = (Decimal::from(net) * avg + notional) / Decimal::from(new_net);
                    (new_net, new_avg, realised)
                }
            }
            Side::Sell => {
                let new_net = net.saturating_sub(signed);
                position.sell_qty = position.sell_qty.saturating_add(quantity);
                position.sell_value += notional;
                let new_realised = if net > 0 {
                    let closed = Decimal::from(quantity.min(net.unsigned_abs()));
                    realised + closed * (price - avg)
                } else {
                    realised
                };
                let short = Decimal::from(net.min(0).unsigned_abs());
                let sold = Decimal::from(new_net.min(0).unsigned_abs()) - short;
                let new_avg = if sold > Decimal::ZERO {
                    (short * avg + sold * price) / (short + sold)
                } else {
                    avg
                };
                (new_net, new_avg, new_realised)
            }
        };
        position.unit_margin = held_margin(
            net,
            position.unit_margin,
            new_net,
            unit_margin,
            (each(avg), each(price)),
        );
        position.net_qty = new_net;
        position.avg_price = new_avg;
        position.realised_pnl = new_realised;
        position.unrealised_pnl = if new_net == 0 {
            Decimal::ZERO
        } else {
            (price - new_avg) * Decimal::from(new_net)
        };
        position.price_source = None;
        position.updated_at = now;
        let closed = match side {
            Side::Buy => net < 0,
            Side::Sell => net > 0,
        };
        let delta = new_realised - realised;
        if !delta.is_zero() {
            self.capital.current += delta;
        }
        if closed {
            // Every fill that closes quantity feeds the loss streak with its
            // gross realised P&L (charges not taken off).
            self.overtrading.record_trade_result(delta, now);
        }
    }

    pub(super) fn record_daily_pnl(&mut self, at: IstDateTime) {
        let session = at.date();
        let realised: Decimal = self.positions.iter().map(|p| p.realised_pnl).sum();
        let unrealised: Decimal = self.positions.iter().map(|p| p.unrealised_pnl).sum();
        let todays = self.trades.iter().filter(|t| t.traded_at.date() == session);
        let total_trades = todays.clone().count() as u64;
        let charges: Decimal = todays.map(|t| t.charges.total()).sum();
        let gross = realised + unrealised;
        let net = gross - charges;
        let index = self
            .daily
            .iter()
            .position(|day| day.session_date == session);
        let (previous_high, previous_drawdown) = index.map_or((net, Decimal::ZERO), |i| {
            (self.daily[i].high_water_mark, self.daily[i].max_drawdown)
        });
        let high_water_mark = previous_high.max(net);
        let row = DailyPnl {
            session_date: session,
            realised,
            unrealised,
            gross,
            charges,
            net,
            total_trades,
            high_water_mark,
            max_drawdown: previous_drawdown.max(high_water_mark - net),
            updated_at: at,
        };
        match index {
            Some(i) => self.daily[i] = row,
            None => {
                self.daily.push(row);
                self.daily.sort_by_key(|day| day.session_date);
            }
        }
    }
}
