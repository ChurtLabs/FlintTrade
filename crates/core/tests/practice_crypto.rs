//! Crypto perpetuals in the Practice account: what a contract is worth, the
//! margin at a leverage, liquidation, funding and the fee.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Product, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::crypto::{
    self, EXCHANGE, LIQUIDATION_STRATEGY, Perpetual, funding_due, liquidation_price, next_funding,
};
use flinttrade_core::practice::{PlaceRequest, PracticeBook, PracticeConfig};
use time::macros::datetime;

fn d(text: &str) -> Decimal {
    text.parse().expect("decimal")
}

fn at(moment: time::PrimitiveDateTime) -> IstDateTime {
    IstDateTime::new(moment.date(), moment.time())
}

fn sunday() -> IstDateTime {
    at(datetime!(2026-12-27 23:10))
}

fn bitcoin(mark: &str) -> Perpetual {
    Perpetual {
        symbol: "BTCUSD".to_owned(),
        coins: d("0.001"),
        mark: d(mark),
        price_step: None,
        initial_pct: d("0.5"),
        maintenance_pct: d("0.25"),
        funding_pct: Some(d("0.01")),
        funding_every: 28_800,
    }
}

/// An account with `contracts` of bitcoin at $100,000 and `leverage` times.
fn holding(side: Side, contracts: i64, leverage: u32) -> PracticeBook {
    let mut book = PracticeBook::new(PracticeConfig::default()).expect("book");
    let price = bitcoin("100000").worth().expect("worth");
    let request = PlaceRequest {
        product: Product::Nrml,
        unit_margin: Some(crypto::unit_margin(price, leverage)),
        ..PlaceRequest::market("BTCUSD", EXCHANGE, side, contracts, price)
    };
    book.place(&request, sunday()).expect("placed");
    book
}

fn pnl(book: &PracticeBook) -> Decimal {
    let held = book
        .position("BTCUSD", EXCHANGE, Product::Nrml)
        .expect("position");
    held.realised_pnl + held.unrealised_pnl
}

#[test]
fn a_contract_is_worth_its_coins_in_rupees_at_the_fixed_rate() {
    let one = bitcoin("100000");
    // A thousandth of a bitcoin is $100, and a dollar ₹85.
    assert_eq!(one.worth(), Some(d("8500")));
    assert_eq!(one.most_leverage(), 200);
    assert_eq!(bitcoin("0").worth(), None);
    let book = holding(Side::Buy, 10, 10);
    assert_eq!(book.capital.used_margin, d("8500"));
    // 0.05% of ₹85,000 and 18% GST on it.
    assert_eq!(book.total_charges(), d("50.15"));
}

#[test]
fn a_position_is_liquidated_where_its_loss_leaves_the_maintenance_margin() {
    let margin = d("850");
    let long = liquidation_price(Side::Buy, d("8500"), margin, d("0.25"));
    let short = liquidation_price(Side::Sell, d("8500"), margin, d("0.25"));
    assert_eq!(long, Some(d("7671.25")));
    assert_eq!(short, Some(d("9328.75")));

    for (side, safe, gone) in [
        (Side::Buy, "90300", "90200"),
        (Side::Sell, "109700", "109800"),
    ] {
        let mut book = holding(side, 10, 10);
        assert_eq!(book.liquidate(&bitcoin(safe), sunday()), 0);
        assert_eq!(book.liquidate(&bitcoin(gone), sunday()), 1);
        assert_eq!(pnl(&book), d("-8500"), "the whole margin and no more");
        assert_eq!(book.capital.used_margin, Decimal::ZERO);
        let last = book.orders.last().expect("order");
        assert_eq!(last.strategy, LIQUIDATION_STRATEGY);
        assert_eq!(book.liquidate(&bitcoin(gone), sunday()), 0, "once");
    }
}

#[test]
fn a_gap_past_the_price_still_loses_only_the_margin() {
    let mut book = holding(Side::Buy, 1, 50);
    assert_eq!(book.liquidate(&bitcoin("50000"), sunday()), 1);
    assert_eq!(pnl(&book), d("-170"));
}

#[test]
fn longs_pay_shorts_while_the_rate_is_above_zero() {
    let mut long = holding(Side::Buy, 10, 10);
    let mut short = holding(Side::Sell, 10, 10);
    let before = long.capital.current;
    // 0.01% of ₹85,000.
    assert_eq!(
        long.pay_funding(&bitcoin("100000"), sunday()),
        Some(d("8.5"))
    );
    assert_eq!(long.capital.current, before - d("8.5"));
    assert_eq!(pnl(&long), d("-8.5"));
    assert_eq!(
        short.pay_funding(&bitcoin("100000"), sunday()),
        Some(d("-8.5"))
    );
    assert_eq!(pnl(&short), d("8.5"));
    let mut unknown = bitcoin("100000");
    unknown.funding_pct = None;
    assert_eq!(long.pay_funding(&unknown, sunday()), None);
}

#[test]
fn funding_falls_three_times_a_day_and_is_never_paid_late() {
    let every = 28_800;
    let before = at(datetime!(2026-12-27 21:29:55));
    let after = at(datetime!(2026-12-27 21:30:03));
    assert!(funding_due(before, after, every));
    assert!(!funding_due(
        after,
        at(datetime!(2026-12-27 21:30:08)),
        every
    ));
    // The computer slept through it: the rate then is not known.
    assert!(!funding_due(before, at(datetime!(2026-12-27 23:00)), every));
    let next = at(datetime!(2026-12-28 05:30));
    assert_eq!(
        next_funding(after, every),
        next.as_offset().unix_timestamp()
    );
}
