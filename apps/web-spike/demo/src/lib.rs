//! The spike's Demo screen as plain data, shared by the Dioxus and the Leptos
//! app so that each app holds only its UI code.
//!
//! Everything here is synthetic: a seeded random walk stands in for a NIFTY
//! future, the positions are made up, and the order ticket only previews.
//! Nothing here sends, prepares or places an order, and Live stays locked.
//!
//! The maths comes from flinttrade-core (Black-76, payoff, Greeks, lot check,
//! charges) and every number is formatted by flinttrade-view's en-IN
//! formatter, as the real web client would do it.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Mode, OptionKind, OrderType, Product, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::options::RiskFreeRate;
use flinttrade_core::options::black76::Black76;
use flinttrade_core::options::expiry::years_to_expiry;
use flinttrade_core::options::payoff::{
    self, Extreme, Leg, LegKind, Underlying, pnl_at_expiry, position_greeks,
};
use flinttrade_core::orders::charges::{ChargeExchange, Segment, calculate_leg};
use flinttrade_core::orders::lots::whole_lots;
use flinttrade_view::model::{Direction, Feed, OrderConfirmation, OrderTicket, Quote, TopBar};
use flinttrade_view::{en_in, words};
use time::{Duration, Time};

/// Units in one lot of the made-up NIFTY contracts.
pub const LOT_SIZE: u64 = 65;
/// Volatility used to price the made-up options, a decimal per year.
const VOLATILITY: f64 = 0.13;
/// The made-up risk-free rate, a decimal per year.
const RATE: f64 = 0.065;
/// Days from now to the made-up expiry cut-off.
const DAYS_TO_EXPIRY: i64 = 14;
/// The made-up future's symbol.
pub const FUTURE: &str = "NIFTY DEC FUT";

/// Words the spike needs that flinttrade-view does not have yet.
pub mod spike_words {
    /// Under the disabled Send button.
    pub const DEMO_ONLY: &str = "Demo only. This screen cannot send or prepare an order.";
    /// The disabled button.
    pub const SEND: &str = "Send";
    /// The positions panel.
    pub const POSITIONS: &str = "Positions";
    /// The ticket panel.
    pub const TICKET: &str = "Order ticket";
    /// The total row.
    pub const TOTAL: &str = "Total";
    /// The symbol column.
    pub const SYMBOL: &str = "Symbol";
    /// Money for a buy.
    pub const PREMIUM: &str = "Premium to pay";
    /// Margin for a sell, which the core cannot work out yet.
    pub const SELL_MARGIN: &str =
        "Needs the broker's SPAN figure; flinttrade-core has no margin model yet.";
    /// Charges line.
    pub const CHARGES: &str = "Charges (no brokerage)";
    /// Model price line.
    pub const MODEL_PRICE: &str = "Model price";
    /// Lot check line.
    pub const LOT_CHECK: &str = "Lot check";
    /// Greeks heading.
    pub const GREEKS: &str = "Greeks (position)";
    /// Payoff heading.
    pub const PAYOFF: &str = "Payoff at expiry";
    /// Max profit line.
    pub const MAX_PROFIT: &str = "Max profit";
    /// Max loss line.
    pub const MAX_LOSS: &str = "Max loss";
    /// Breakevens line.
    pub const BREAKEVENS: &str = "Breakevens";
    /// Unlimited profit or loss.
    pub const UNLIMITED: &str = "Unlimited";
    /// Where the chart goes on a tablet.
    pub const CHART_PLACEHOLDER: &str =
        "Chart and option chain go here on a tablet (not in the spike).";
    /// Ticks so far.
    pub const TICKS: &str = "Ticks";
}

/// Now, from the browser's clock (or the system clock off the web).
#[must_use]
pub fn now() -> IstDateTime {
    #[cfg(target_arch = "wasm32")]
    #[allow(clippy::cast_possible_truncation)]
    let millis = js_sys::Date::now() as i64;
    #[cfg(not(target_arch = "wasm32"))]
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| i64::try_from(since.as_millis()).unwrap_or(0));
    IstDateTime::from_unix_millis(millis).unwrap_or_else(|| {
        IstDateTime::new(
            time::Date::from_calendar_date(2026, time::Month::December, 15)
                .unwrap_or(time::Date::MIN),
            Time::MIDNIGHT,
        )
    })
}

/// The top bar in Demo: Live locked, simulated prices.
#[must_use]
pub fn top_bar(now: IstDateTime) -> TopBar {
    TopBar::new(Mode::Demo, false, false, Feed::Simulated, now)
}

/// A seeded random walk on the made-up future, in steps of 0.05.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Market {
    price: Decimal,
    previous_close: Decimal,
    state: u64,
    ticks: u64,
}

impl Default for Market {
    fn default() -> Self {
        Self::new(42)
    }
}

impl Market {
    /// A market at 26,150.00 seeded with `seed`.
    #[must_use]
    pub fn new(seed: u64) -> Self {
        Self {
            price: Decimal::new(2_615_000, 2),
            previous_close: Decimal::new(2_608_000, 2),
            state: seed,
            ticks: 0,
        }
    }

    /// Moves the price by up to ten ticks either way.
    pub fn tick(&mut self) {
        self.state = self
            .state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let step = i64::try_from((self.state >> 33) % 21).unwrap_or(10) - 10;
        let next = self.price + Decimal::new(step * 5, 2);
        if next > Decimal::ONE_HUNDRED {
            self.price = next;
        }
        self.ticks += 1;
    }

    /// The future's last price.
    #[must_use]
    pub const fn price(&self) -> Decimal {
        self.price
    }

    /// Ticks so far.
    #[must_use]
    pub const fn ticks(&self) -> u64 {
        self.ticks
    }

    /// The ticker row for the future.
    #[must_use]
    pub fn quote(&self) -> Quote {
        Quote::new(FUTURE, self.price, Some(self.previous_close), 2)
    }

    fn forward(&self) -> f64 {
        to_f64(self.price)
    }
}

/// The CSS class for a direction.
#[must_use]
pub const fn direction_class(direction: Direction) -> &'static str {
    match direction {
        Direction::Up => "up",
        Direction::Down => "down",
        Direction::Flat => "flat",
    }
}

/// One row of the positions panel, already in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PositionRow {
    /// The symbol.
    pub symbol: &'static str,
    /// Net quantity, signed.
    pub quantity: String,
    /// Average price.
    pub average: String,
    /// Last price.
    pub ltp: String,
    /// Profit or loss in rupees, signed.
    pub pnl: String,
    /// Up, down or flat, for the colour.
    pub direction: Direction,
}

/// The positions panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Positions {
    /// One row per position.
    pub rows: Vec<PositionRow>,
    /// The total P&L, signed.
    pub total: String,
    /// The total's direction.
    pub direction: Direction,
}

struct Holding {
    symbol: &'static str,
    quantity: i64,
    average: Decimal,
    price: Price,
}

enum Price {
    Future,
    Option(OptionKind, f64),
    Fixed(Decimal),
}

fn holdings() -> [Holding; 4] {
    [
        Holding {
            symbol: FUTURE,
            quantity: 65,
            average: Decimal::new(2_608_000, 2),
            price: Price::Future,
        },
        Holding {
            symbol: "NIFTY 26200 CE",
            quantity: -130,
            average: Decimal::new(14_835, 2),
            price: Price::Option(OptionKind::Call, 26_200.0),
        },
        Holding {
            symbol: "NIFTY 25900 PE",
            quantity: 65,
            average: Decimal::new(9_610, 2),
            price: Price::Option(OptionKind::Put, 25_900.0),
        },
        Holding {
            symbol: "BANKNIFTY DEC FUT",
            quantity: 30,
            average: Decimal::new(5_941_000, 2),
            price: Price::Fixed(Decimal::new(5_986_250, 2)),
        },
    ]
}

fn signed_rupees(value: Decimal) -> (String, Direction) {
    let text = en_in::rupees(value, 2);
    if text.starts_with('-') {
        (text, Direction::Down)
    } else if value.round_dp(2).is_zero() {
        (text, Direction::Flat)
    } else {
        (format!("+{text}"), Direction::Up)
    }
}

fn to_f64(value: Decimal) -> f64 {
    value.to_string().parse().unwrap_or(0.0)
}

/// A float to a price on the 0.05 tick.
fn to_tick(value: f64) -> Decimal {
    Decimal::from_f64_retain(value * 20.0)
        .map_or(Decimal::ZERO, |twentieths| {
            twentieths.round() / Decimal::from(20)
        })
        .round_dp(2)
}

fn cutoff(now: IstDateTime) -> IstDateTime {
    let date = now
        .date()
        .checked_add(Duration::days(DAYS_TO_EXPIRY))
        .unwrap_or(now.date());
    IstDateTime::new(date, Time::from_hms(15, 30, 0).unwrap_or(Time::MIDNIGHT))
}

fn option_price(market: &Market, kind: OptionKind, strike: f64, now: IstDateTime) -> Option<f64> {
    let rate = RiskFreeRate::new(RATE, now.date()).ok()?;
    let years = years_to_expiry(now, cutoff(now));
    Black76::new(kind, market.forward(), strike, years, rate)
        .ok()?
        .price(VOLATILITY)
        .ok()
}

/// The positions panel at `now`, with the options repriced from the future.
#[must_use]
pub fn positions(market: &Market, now: IstDateTime) -> Positions {
    let mut total = Decimal::ZERO;
    let rows = holdings()
        .into_iter()
        .map(|holding| {
            let ltp = match holding.price {
                Price::Future => market.price(),
                Price::Option(kind, strike) => {
                    to_tick(option_price(market, kind, strike, now).unwrap_or(0.0))
                }
                Price::Fixed(price) => price,
            };
            let pnl = (ltp - holding.average) * Decimal::from(holding.quantity);
            total += pnl;
            let (pnl, direction) = signed_rupees(pnl);
            PositionRow {
                symbol: holding.symbol,
                quantity: en_in::quantity(holding.quantity),
                average: en_in::number(holding.average, 2),
                ltp: en_in::number(ltp, 2),
                pnl,
                direction,
            }
        })
        .collect();
    let (total, direction) = signed_rupees(total);
    Positions {
        rows,
        total,
        direction,
    }
}

/// What the trader typed into the ticket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketInput {
    /// Buy or sell.
    pub side: Side,
    /// Call or put.
    pub kind: OptionKind,
    /// The strike, as typed.
    pub strike: String,
    /// The quantity in units, as typed.
    pub quantity: String,
    /// The limit price per unit, as typed.
    pub price: String,
}

impl Default for TicketInput {
    fn default() -> Self {
        Self {
            side: Side::Buy,
            kind: OptionKind::Call,
            strike: "26200".to_owned(),
            quantity: "130".to_owned(),
            price: "150.00".to_owned(),
        }
    }
}

/// A label and its value.
pub type Line = (&'static str, String);

/// The ticket's preview, already in words. Nothing here can send an order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TicketView {
    /// Why there is no preview, when the input does not parse.
    pub problem: Option<String>,
    /// Whether the quantity is a whole number of lots.
    pub lots_ok: bool,
    /// Lot check, premium or margin, charges and model price.
    pub lines: Vec<Line>,
    /// Delta, gamma, vega and theta of the position.
    pub greeks: Vec<Line>,
    /// Max profit, max loss and breakevens.
    pub payoff: Vec<Line>,
    /// Profit or loss at expiry at five prices around the future.
    pub payoff_table: Vec<(String, String, Direction)>,
    /// The order confirmation the desk would show, in Demo.
    pub confirmation: Option<OrderConfirmation>,
}

fn problem(text: &str) -> TicketView {
    TicketView {
        problem: Some(text.to_owned()),
        ..TicketView::default()
    }
}

fn amount(value: f64) -> String {
    Decimal::from_f64_retain(value).map_or_else(|| "-".to_owned(), |d| en_in::rupees(d, 2))
}

fn greek(value: f64, places: u32) -> String {
    Decimal::from_f64_retain(value).map_or_else(|| "-".to_owned(), |d| en_in::signed(d, places))
}

fn extreme(value: Extreme) -> String {
    match value {
        Extreme::Finite(amount_) => amount(amount_),
        Extreme::Unbounded => spike_words::UNLIMITED.to_owned(),
    }
}

/// The ticket preview for `input` at the market's price and `now`.
#[must_use]
pub fn ticket(input: &TicketInput, market: &Market, now: IstDateTime) -> TicketView {
    let Ok(strike) = input.strike.trim().parse::<u32>() else {
        return problem("Type the strike as a whole number, such as 26200.");
    };
    let Ok(quantity) = input.quantity.trim().parse::<u64>() else {
        return problem("Type the quantity in units, such as 130.");
    };
    let Ok(price) = input.price.trim().parse::<Decimal>() else {
        return problem("Type the price, such as 150.00.");
    };
    if quantity == 0 || strike == 0 || price.is_sign_negative() {
        return problem("Strike and quantity must be above zero.");
    }

    let mut view = TicketView::default();
    let lots = whole_lots(quantity, LOT_SIZE).ok().flatten();
    view.lots_ok = lots.is_some();
    view.lines.push((
        spike_words::LOT_CHECK,
        lots.map_or_else(
            || {
                format!(
                    "Not a whole number of lots. {} is {}.",
                    words::glossary::LOT_SIZE,
                    en_in::quantity(i64::try_from(LOT_SIZE).unwrap_or(0))
                )
            },
            |lots| {
                format!(
                    "{} {} × {}",
                    en_in::quantity(i64::try_from(lots).unwrap_or(0)),
                    words::glossary::LOTS.to_lowercase(),
                    LOT_SIZE
                )
            },
        ),
    ));

    let value = price * Decimal::from(quantity);
    view.lines.push(match input.side {
        Side::Buy => (spike_words::PREMIUM, en_in::rupees(value, 2)),
        Side::Sell => (words::glossary::MARGIN, spike_words::SELL_MARGIN.to_owned()),
    });
    let charges = calculate_leg(
        ChargeExchange::Nse,
        Segment::EquityOptions,
        value,
        input.side,
        now.date(),
        Decimal::ZERO,
        lots.unwrap_or(0),
    );
    view.lines.push((
        spike_words::CHARGES,
        charges.map_or_else(|_| "-".to_owned(), |c| en_in::rupees(c.total, 2)),
    ));
    let strike_f = f64::from(strike);
    view.lines.push((
        spike_words::MODEL_PRICE,
        option_price(market, input.kind, strike_f, now)
            .map_or_else(|| "-".to_owned(), |p| en_in::rupees(to_tick(p), 2)),
    ));

    let kind = match input.kind {
        OptionKind::Call => LegKind::Call,
        OptionKind::Put => LegKind::Put,
    };
    let Ok(leg) = Leg::new(kind, input.side, quantity, strike_f, to_f64(price)) else {
        return problem("The strike or price is not a valid number.");
    };
    let legs = [leg];
    let years = years_to_expiry(now, cutoff(now));
    if let Ok(rate) = RiskFreeRate::new(RATE, now.date())
        && let Ok(g) = position_greeks(
            &legs,
            Underlying::Forward(market.forward()),
            VOLATILITY,
            years,
            rate,
        )
    {
        view.greeks = vec![
            (words::glossary::DELTA, greek(g.delta, 2)),
            ("Gamma", greek(g.gamma, 4)),
            ("Vega", greek(g.vega, 2)),
            ("Theta", greek(g.theta, 2)),
        ];
    }

    let summary = payoff::summary(&legs);
    let breakevens = summary
        .breakevens
        .iter()
        .filter_map(|b| Decimal::from_f64_retain(*b))
        .map(|b| en_in::number(b, 2))
        .collect::<Vec<_>>()
        .join(", ");
    view.payoff = vec![
        (spike_words::MAX_PROFIT, extreme(summary.max_profit)),
        (spike_words::MAX_LOSS, extreme(summary.max_loss)),
        (spike_words::BREAKEVENS, breakevens),
    ];
    let centre = (market.forward() / 50.0).round() * 50.0;
    view.payoff_table = [-0.03, -0.015, 0.0, 0.015, 0.03]
        .iter()
        .map(|shift| {
            let at = (centre * (1.0 + shift) / 50.0).round() * 50.0;
            let pnl = Decimal::from_f64_retain(pnl_at_expiry(&legs, at)).unwrap_or_default();
            let (pnl, direction) = signed_rupees(pnl);
            let at = Decimal::from_f64_retain(at).unwrap_or_default();
            (en_in::number(at, 0), pnl, direction)
        })
        .collect();

    view.confirmation = lots.map(|lots| {
        OrderConfirmation::new(&OrderTicket {
            mode: Mode::Demo,
            side: input.side,
            symbol: format!("NIFTY {strike} {}", words::option_kind(input.kind)),
            lots: u32::try_from(lots).unwrap_or(u32::MAX),
            lot_size: u32::try_from(LOT_SIZE).unwrap_or(u32::MAX),
            order_type: OrderType::Limit,
            price: Some(price),
            trigger_price: None,
            product: Product::Nrml,
        })
    });
    view
}

/// The words for a side, for the toggle.
#[must_use]
pub const fn side_word(side: Side) -> &'static str {
    words::side(side)
}

/// The words for an option kind, for the picker.
#[must_use]
pub const fn kind_word(kind: OptionKind) -> &'static str {
    words::option_kind(kind)
}

/// The option kind for a picker value.
#[must_use]
pub fn kind_from(value: &str) -> OptionKind {
    if value == "PE" {
        OptionKind::Put
    } else {
        OptionKind::Call
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at() -> IstDateTime {
        IstDateTime::new(
            time::Date::from_calendar_date(2026, time::Month::December, 15).unwrap(),
            Time::from_hms(10, 0, 0).unwrap(),
        )
    }

    #[test]
    fn positions_use_en_in_rupees() {
        let view = positions(&Market::default(), at());
        assert_eq!(view.rows.len(), 4);
        assert_eq!(view.rows[0].pnl, "+₹4,550.00");
        assert_eq!(view.rows[3].pnl, "+₹13,575.00");
        assert_eq!(view.rows[1].quantity, "-130");
    }

    #[test]
    fn the_market_moves_on_the_tick() {
        let mut market = Market::default();
        let first = market.price();
        for _ in 0..20 {
            market.tick();
        }
        assert_eq!(market.ticks(), 20);
        assert_ne!(market.price(), first);
        assert_eq!((market.price() * Decimal::from(20)).fract(), Decimal::ZERO);
    }

    #[test]
    fn the_ticket_checks_lots_and_previews_in_demo() {
        let market = Market::default();
        let view = ticket(&TicketInput::default(), &market, at());
        assert!(view.problem.is_none());
        assert!(view.lots_ok);
        assert_eq!(view.lines[0].1, "2 lots × 65");
        assert_eq!(view.lines[1].1, "₹19,500.00");
        assert_eq!(view.payoff[1].1, "-₹19,500.00");
        assert_eq!(view.payoff[0].1, spike_words::UNLIMITED);
        assert_eq!(view.payoff_table.len(), 5);
        let confirmation = view.confirmation.unwrap();
        assert!(confirmation.mode_notice.starts_with("Demo"));

        let odd = TicketInput {
            quantity: "100".to_owned(),
            ..TicketInput::default()
        };
        let view = ticket(&odd, &market, at());
        assert!(!view.lots_ok);
        assert!(view.confirmation.is_none());

        let bad = TicketInput {
            price: "abc".to_owned(),
            ..TicketInput::default()
        };
        assert!(ticket(&bad, &market, at()).problem.is_some());
    }
}
