//! What an order costs and where it breaks even.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_core::orders::brokerage::Fee;
use flinttrade_core::orders::cost::{Charger, Cost, LeftOut, Leg, cost};
use time::macros::date;

fn number(text: &str) -> Decimal {
    text.parse().expect("number")
}

fn leg(symbol: &'static str, exchange: &'static str, product: &'static str) -> Leg<'static> {
    Leg {
        symbol,
        exchange,
        product,
        side: Side::Buy,
        quantity: 65,
        price: number("100"),
        lot_size: 65,
    }
}

fn of(leg: &Leg<'_>, charger: Charger<'_>) -> Cost {
    cost(leg, charger, date!(2026 - 12 - 30)).expect("cost")
}

/// What is left after closing `leg` at `price`, worked out from the two costs.
fn left(leg: &Leg<'_>, charger: Charger<'_>, price: Decimal) -> Decimal {
    let mut exit = *leg;
    exit.price = price;
    let mut moved = price - leg.price;
    exit.side = Side::Sell;
    if leg.side == Side::Sell {
        exit.side = Side::Buy;
        moved = -moved;
    }
    moved * Decimal::from(leg.quantity) - of(leg, charger).total - of(&exit, charger).total
}

const OPTION: &str = "NIFTY05JAN2724500CE";

#[test]
fn the_break_even_is_the_nearest_price_that_covers_both_orders() {
    let paisa = number("0.01");
    let upstox = Charger::Broker("upstox", None);
    for charger in [upstox, Charger::Practice] {
        for asked in [
            leg(OPTION, "NFO", "NRML"),
            leg("NIFTY26JANFUT", "NFO", "NRML"),
            leg("RELIANCE", "NSE", "MIS"),
            leg("RELIANCE", "NSE", "CNC"),
        ] {
            for side in [Side::Buy, Side::Sell] {
                let mut asked = asked;
                asked.side = side;
                let found = of(&asked, charger);
                let Some(price) = found.break_even else {
                    // Selling shares held closes nothing later.
                    assert_eq!((asked.product, side), ("CNC", Side::Sell));
                    continue;
                };
                let step = if side == Side::Buy { paisa } else { -paisa };
                assert!(left(&asked, charger, price) >= Decimal::ZERO, "{asked:?}");
                assert!(
                    left(&asked, charger, price - step) < Decimal::ZERO,
                    "{asked:?}"
                );
            }
        }
    }
}

#[test]
fn practice_takes_no_brokerage() {
    let found = of(&leg(OPTION, "NFO", "NRML"), Charger::Practice);
    assert_eq!(found.charges.brokerage, Decimal::ZERO);
    assert!(found.left_out.is_empty());
}

#[test]
fn an_own_price_wins() {
    let own = Charger::Broker("upstox", Some(Fee::flat(number("7"))));
    let found = of(&leg(OPTION, "NFO", "NRML"), own);
    assert_eq!(found.charges.brokerage, number("7"));
}

#[test]
fn what_is_not_known_is_named() {
    let found = of(&leg(OPTION, "NFO", "NRML"), Charger::Broker("nobody", None));
    assert_eq!(found.left_out, [LeftOut::Brokerage]);
    assert_eq!(found.break_even, None);

    let mut held = leg("RELIANCE", "NSE", "CNC");
    let bought = of(&held, Charger::Broker("kotakneo", None));
    assert!(bought.left_out.is_empty());
    assert_eq!(bought.break_even_left_out, [LeftOut::DematSale]);
    held.side = Side::Sell;
    let sold = of(&held, Charger::Broker("kotakneo", None));
    assert_eq!(sold.left_out, [LeftOut::DematSale]);
    let sold = of(&held, Charger::Broker("upstox", None));
    assert!(sold.demat_sale.is_some_and(|taken| taken > number("20")));
    assert_eq!(Some(sold.total - sold.charges.total), sold.demat_sale);

    let borrowed = of(
        &leg("RELIANCE", "NSE", "MTF"),
        Charger::Broker("upstox", None),
    );
    assert_eq!(borrowed.left_out, [LeftOut::MtfInterest]);
}

#[test]
fn a_currency_breaks_even_within_its_own_small_steps() {
    let mut dollar = leg("USDINR27JAN27FUT", "CDS", "NRML");
    (dollar.quantity, dollar.lot_size) = (1000, 1000);
    dollar.price = number("94.3175");
    let price = of(&dollar, Charger::Practice).break_even.expect("price");
    assert!(price < number("94.32"), "{price}");
    assert!(left(&dollar, Charger::Practice, price) >= Decimal::ZERO);
}

#[test]
fn a_cheap_option_sold_can_have_no_break_even() {
    let mut cheap = leg(OPTION, "NFO", "NRML");
    cheap.side = Side::Sell;
    cheap.price = number("0.05");
    assert_eq!(of(&cheap, Charger::Broker("upstox", None)).break_even, None);
}
