//! Crypto perpetuals in Practice: where their prices come from, and what the
//! exchange does to a position that nobody orders.
//!
//! No broker account is needed: the exchange publishes its prices. The book's
//! own part, what a contract is worth and when it is liquidated, is
//! [`flinttrade_core::practice::crypto`].

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::crypto::{
    EXCHANGE, Perpetual, RUPEES_PER_DOLLAR, funding_due, rupees, unit_margin,
};
use flinttrade_core::{Decimal, codes};
use http::StatusCode;

use crate::live::OrderBody;
use crate::practice::{PracticeDesk, work};
use crate::{Engine, Held, Response, Services};

/// The exchange's perpetual contracts.
pub trait CryptoPrices: Send + Sync {
    /// `symbol` as it stands now; `None` when it is not one that trades, or
    /// the exchange cannot be read. It may take a while, so the routes let the
    /// state go meanwhile.
    fn perpetual(&self, symbol: &str) -> Option<Perpetual>;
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
}

fn refused(code: &str, message: &str) -> Response {
    Response::coded(StatusCode::BAD_REQUEST, code, message)
}

/// The leverage of an order anywhere else, which only the broker sets.
pub(crate) fn leverage_refusal(order: &OrderBody) -> Option<Response> {
    (order.exchange != EXCHANGE && order.leverage.is_some()).then(|| {
        refused(
            "leverage_unsupported",
            "Not placed. Leverage can be chosen only for a crypto future in Practice.",
        )
    })
}

/// The refusal of an `order` at a price between two of the exchange's steps.
/// The order is in rupees and the steps are in dollars.
fn step_refusal(order: &OrderBody, of: &Perpetual) -> Option<Response> {
    let step = of.price_step.filter(|step| *step > Decimal::ZERO)?;
    let each = of.coins.checked_mul(RUPEES_PER_DOLLAR)?;
    let whole = |price: Decimal| {
        let steps = price.checked_div(each)?.checked_div(step)?.round();
        Some(rupees(steps.checked_mul(step)?, of.coins)? == price.round_dp(6))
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
) -> Result<Perpetual, Response> {
    if order.product != codes::Product::Nrml {
        return Err(refused(
            "crypto_product",
            "Not placed. A crypto future is carried forward: it never closes for the day. Send it as NRML.",
        ));
    }
    let known = state.unlocked(|| services.crypto.perpetual(&order.symbol));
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
    let most = of.most_leverage();
    if order.leverage.is_some_and(|times| times > most) {
        return Err(refused(
            "crypto_leverage",
            &format!(
                "Not placed. {} takes at most {most} times leverage.",
                order.symbol
            ),
        ));
    }
    if let Some(refused) = step_refusal(order, &of).filter(|_| !order.exit_only) {
        return Err(refused);
    }
    let now = services.clock.now();
    state.practice.on_tick(EXCHANGE, &of.symbol, worth, now);
    Ok(of)
}

/// The margin each contract of `order` blocks, on its own price or the
/// contract's.
pub(crate) fn margin(order: &OrderBody, of: &Perpetual) -> Option<Decimal> {
    let price = order
        .prices()
        .map(|(price, _)| price)
        .find(|price| *price > Decimal::ZERO)
        .or_else(|| of.worth())?;
    Some(unit_margin(price, order.leverage.unwrap_or(1)))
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
}
