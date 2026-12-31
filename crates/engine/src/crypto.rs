//! Crypto perpetuals and options in Practice: where their prices come from, and what the
//! exchange does to a position that nobody orders.
//!
//! No broker account is needed: the exchange publishes its prices. The book's
//! own part, what a contract is worth and when it is liquidated, is
//! [`flinttrade_core::practice::crypto`] and, for an option,
//! [`flinttrade_core::practice::crypto_options`].

use flinttrade_core::codes::{OrderType, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::crypto::{
    EXCHANGE, Perpetual, RUPEES_PER_DOLLAR, funding_due, rupees, unit_margin,
};
use flinttrade_core::practice::crypto_options::{CoinOption, OptionName};
use flinttrade_core::{Decimal, codes};
use http::StatusCode;

use crate::live::OrderBody;
use crate::practice::{PracticeDesk, work};
use crate::{Engine, Held, Response, Services};

/// The exchange's contracts.
pub trait CryptoPrices: Send + Sync {
    /// `symbol` as it stands now; `None` when it is not one that trades, or
    /// the exchange cannot be read. It may take a while, so the routes let the
    /// state go meanwhile.
    fn perpetual(&self, symbol: &str) -> Option<Perpetual>;

    /// The option `symbol`, as [`CryptoPrices::perpetual`] gives a perpetual.
    fn option(&self, _symbol: &str) -> Option<CoinOption> {
        None
    }
}

/// A contract an order is for.
#[derive(Debug, Clone)]
pub(crate) enum Contract {
    Perpetual(Perpetual),
    Option(CoinOption),
}

impl Contract {
    fn read(prices: &dyn CryptoPrices, symbol: &str) -> Option<Self> {
        if OptionName::read(symbol).is_some() {
            prices.option(symbol).map(Self::Option)
        } else {
            prices.perpetual(symbol).map(Self::Perpetual)
        }
    }

    fn worth(&self) -> Option<Decimal> {
        match self {
            Self::Perpetual(of) => of.worth(),
            Self::Option(of) => of.worth(),
        }
    }

    const fn steps(&self) -> (Option<Decimal>, Decimal) {
        match self {
            Self::Perpetual(of) => (of.price_step, of.coins),
            Self::Option(of) => (of.price_step, of.coins),
        }
    }

    /// The most times its margin `order` may be worth.
    fn most_leverage(&self, order: &OrderBody) -> u32 {
        match self {
            Self::Perpetual(of) => of.most_leverage(),
            Self::Option(_) if order.side == Side::Buy => 1,
            Self::Option(of) => of.most_leverage(),
        }
    }
}

/// No source bound: no contract is known.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoCryptoPrices;

impl CryptoPrices for NoCryptoPrices {
    fn perpetual(&self, _symbol: &str) -> Option<Perpetual> {
        None
    }
}

impl<T: CryptoPrices + ?Sized> CryptoPrices for std::sync::Arc<T> {
    fn perpetual(&self, symbol: &str) -> Option<Perpetual> {
        (**self).perpetual(symbol)
    }

    fn option(&self, symbol: &str) -> Option<CoinOption> {
        (**self).option(symbol)
    }
}

fn refused(code: &str, message: &str) -> Response {
    Response::coded(StatusCode::BAD_REQUEST, code, message)
}

/// The leverage of an order anywhere else, which only the broker sets.
pub(crate) fn leverage_refusal(order: &OrderBody) -> Option<Response> {
    (order.exchange != EXCHANGE && order.leverage.is_some()).then(|| {
        refused(
            "leverage_unsupported",
            "Not placed. Leverage can be chosen only for a crypto contract in Practice.",
        )
    })
}

/// The refusal of an `order` at a price between two of the exchange's steps.
/// The order is in rupees and the steps are in dollars.
fn step_refusal(order: &OrderBody, of: &Contract) -> Option<Response> {
    let (step, coins) = of.steps();
    let step = step.filter(|step| *step > Decimal::ZERO)?;
    let each = coins.checked_mul(RUPEES_PER_DOLLAR)?;
    let whole = |price: Decimal| {
        let steps = price.checked_div(each)?.checked_div(step)?.round();
        Some(rupees(steps.checked_mul(step)?, coins)? == price.round_dp(6))
    };
    let off = order
        .prices()
        .any(|(price, _)| price > Decimal::ZERO && whole(price) != Some(true));
    off.then(|| {
        refused(
            "price_step",
            &format!(
                "Not placed. {} prices move in steps of ${}.",
                order.symbol,
                step.normalize()
            ),
        )
    })
}

/// The contract a crypto `order` is for, with its price now in the book's
/// ticks. An order whose leverage the exchange would not take is refused.
pub(crate) fn ready(
    state: &mut Held<'_>,
    services: &Services,
    order: &OrderBody,
) -> Result<Contract, Response> {
    if order.product != codes::Product::Nrml {
        return Err(refused(
            "crypto_product",
            "Not placed. A crypto contract is carried forward: it never closes for the day. Send it as NRML.",
        ));
    }
    if OptionName::read(&order.symbol).is_some_and(|name| name.settles_at() <= services.clock.now())
    {
        return Err(refused(
            "crypto_expired",
            &format!("Not placed. {} has expired.", order.symbol),
        ));
    }
    let known = state.unlocked(|| Contract::read(services.crypto.as_ref(), &order.symbol));
    let known = known.and_then(|of| Some((of.worth()?, of)));
    let Some((worth, of)) = known else {
        return Err(Response::coded(
            StatusCode::SERVICE_UNAVAILABLE,
            "crypto_price_unavailable",
            &format!(
                "Not placed. Delta Exchange gives no price for {} now. Check the connection to the internet, then try again.",
                order.symbol
            ),
        ));
    };
    let most = of.most_leverage(order);
    if order.leverage.is_some_and(|times| times > most) {
        let why = if most == 1 {
            format!(
                "{} is bought at its whole price, with no leverage.",
                order.symbol
            )
        } else {
            format!("{} takes at most {most} times leverage.", order.symbol)
        };
        return Err(refused("crypto_leverage", &format!("Not placed. {why}")));
    }
    if let Some(refused) = step_refusal(order, &of).filter(|_| !order.exit_only) {
        return Err(refused);
    }
    let now = services.clock.now();
    if let Contract::Option(of) = &of {
        state.practice.book.know_coins(of);
    }
    state.practice.on_tick(EXCHANGE, &order.symbol, worth, now);
    if let Contract::Option(of) = &of {
        meet(state, order, of, now)?;
    }
    Ok(of)
}

/// An option's buyers and sellers can stand far apart, so an order that fills
/// now fills at the price the other side asks for, not at the mark price. A
/// market order that opens is refused when nobody is on the other side; one
/// that closes then goes at the mark price.
fn meet(
    state: &mut Held<'_>,
    order: &OrderBody,
    of: &CoinOption,
    now: IstDateTime,
) -> Result<(), Response> {
    if let Some(price) = of.quoted(order.side) {
        state
            .practice
            .ticks
            .record(EXCHANGE, &order.symbol, price, now);
        return Ok(());
    }
    if order.order_type != OrderType::Market || order.exit_only {
        return Ok(());
    }
    let who = match order.side {
        Side::Buy => "sells",
        Side::Sell => "buys",
    };
    Err(refused(
        "crypto_no_quote",
        &format!(
            "Not placed. Nobody {who} {} now. Send a limit order with your own price.",
            order.symbol
        ),
    ))
}

/// The margin each contract of `order` blocks, on its own price or the
/// contract's.
pub(crate) fn margin(order: &OrderBody, of: &Contract) -> Option<Decimal> {
    let price = order
        .prices()
        .map(|(price, _)| price)
        .find(|price| *price > Decimal::ZERO)
        .or_else(|| match of {
            Contract::Option(of) => of.quoted(order.side).or_else(|| of.worth()),
            Contract::Perpetual(of) => of.worth(),
        })?;
    let leverage = order.leverage.unwrap_or(1);
    match of {
        Contract::Perpetual(_) => Some(unit_margin(price, leverage)),
        Contract::Option(of) => of.margin(order.side, price, leverage),
    }
}

impl PracticeDesk {
    /// Funding and liquidation at the prices `all`, taken at `now`.
    fn settle_crypto(&mut self, all: &[Perpetual], now: IstDateTime) {
        let since = self.crypto_seen.replace(now);
        let held = self.book.perpetuals();
        for of in all.iter().filter(|of| held.contains(&of.symbol)) {
            let pays = since.is_some_and(|since| funding_due(since, now, of.funding_every));
            // One the account could not be changed for is tried again at the
            // next price.
            let _ = work(&mut self.store, &mut self.book, now, None, |book, _| {
                if pays {
                    book.pay_funding(of, now);
                }
                book.liquidate(of, now);
            });
        }
    }
}

impl Engine {
    /// The perpetuals the Practice account holds or has orders in: their
    /// prices are wanted.
    #[must_use]
    pub fn practice_perpetuals(&self) -> Vec<String> {
        self.with_state(|state| {
            let _ = state.practice.synced(self.services.clock.now());
            state.practice.book.perpetuals()
        })
    }

    /// Applies the exchange's prices, as [`Engine::on_tick`] does a feed's:
    /// marks and fills, then funding when its time has come, then liquidation.
    pub fn on_crypto(&self, all: &[Perpetual]) {
        let now = self.services.clock.now();
        for of in all {
            if let Some(worth) = of.worth() {
                let _ = self.on_tick(EXCHANGE, &of.symbol, worth, now);
            }
        }
        self.with_state(|state| state.practice.settle_crypto(all, now));
    }
    /// The crypto options the Practice account holds or has orders in.
    #[must_use]
    pub fn practice_coin_options(&self) -> Vec<String> {
        self.with_state(|state| {
            let _ = state.practice.synced(self.services.clock.now());
            state.practice.book.coin_options()
        })
    }

    /// Applies the prices of crypto options: marks and fills, then
    /// liquidation of what is sold. `paid` is what the ones that have
    /// expired paid, in rupees a contract, by symbol; one whose price the
    /// exchange has not given yet stays held.
    pub fn on_coin_options(&self, all: &[CoinOption], paid: &[(String, Decimal)]) {
        let now = self.services.clock.now();
        self.with_state(|state| {
            for of in all {
                state.practice.book.know_coins(of);
            }
        });
        for of in all {
            if let Some(worth) = of.worth() {
                let _ = self.on_tick(EXCHANGE, &of.symbol, worth, now);
            }
        }
        self.with_state(|state| {
            let desk = &mut state.practice;
            // One the account could not be changed for is tried again at the
            // next price.
            let _ = work(&mut desk.store, &mut desk.book, now, None, |book, _| {
                book.cancel_expired_options(now);
                for of in all {
                    book.liquidate_option(of, now);
                }
                for (symbol, worth) in paid {
                    book.settle_option(symbol, *worth, now);
                }
            });
        });
    }
}
