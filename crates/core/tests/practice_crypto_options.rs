//! Crypto options in the Practice account: what a symbol says, what a buyer
//! and a seller block, liquidation, settlement and the fee.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Product, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::crypto::{EXCHANGE, LIQUIDATION_STRATEGY};
use flinttrade_core::practice::crypto_options::{CoinOption, OptionName, worth_at};
use flinttrade_core::practice::{
    EXPIRY_STRATEGY, PlaceRequest, PracticeBook, PracticeConfig, PracticeStatus,
};
use time::macros::{date, datetime};

const CALL: &str = "C-BTC-90000-310127";

fn d(text: &str) -> Decimal {
    text.parse().expect("decimal")
}

fn at(moment: time::PrimitiveDateTime) -> IstDateTime {
    IstDateTime::new(moment.date(), moment.time())
}

fn sunday() -> IstDateTime {
    at(datetime!(2026-12-27 23:10))
}

/// The call with bitcoin at `index` dollars and its own price `mark`.
fn call(mark: &str, index: &str) -> CoinOption {
    CoinOption {
        symbol: CALL.to_owned(),
        coins: d("0.001"),
        mark: d(mark),
        index: d(index),
        bid: Some(d("990")),
        ask: None,
        price_step: Some(d("0.1")),
        initial_pct: d("5"),
        maintenance_pct: d("2.5"),
    }
}

/// An account with 10 of the call, at $1,000 with bitcoin at $90,000.
fn holding(side: Side, leverage: u32) -> PracticeBook {
    let of = call("1000", "90000");
    let price = of.worth().expect("worth");
    let mut book = PracticeBook::new(PracticeConfig::default()).expect("book");
    book.know_coins(&of);
    let request = PlaceRequest {
        product: Product::Nrml,
        unit_margin: of.margin(side, price, leverage),
        ..PlaceRequest::market(CALL, EXCHANGE, side, 10, price)
    };
    book.place(&request, sunday()).expect("placed");
    book
}

#[test]
fn a_symbol_says_what_the_option_is() {
    let name = OptionName::read(CALL).expect("option");
    assert!(name.call);
    assert_eq!((name.coin.as_str(), name.strike), ("BTC", d("90000")));
    assert_eq!(name.settles_at(), at(datetime!(2027-01-31 17:30)));
    let put = OptionName::read("P-XRP-0.55-020127").expect("option");
    assert_eq!(
        (put.call, put.strike, put.expiry),
        (false, d("0.55"), date!(2027 - 01 - 02))
    );
    for not in [
        "BTCUSD",
        "C-BTC-90000",
        "C-BTC-0-310127",
        "C-BTC-90000-320127",
        "C-BTC-90000-310127-X",
        "X-BTC-90000-310127",
        "C--90000-310127",
    ] {
        assert_eq!(OptionName::read(not), None, "{not}");
    }
}

#[test]
fn a_buyer_pays_the_whole_price_and_a_seller_a_share_of_the_coins() {
    // $1 a contract is ₹85, and its thousandth of a bitcoin ₹7,650.
    let bought = holding(Side::Buy, 1);
    assert_eq!(bought.capital.used_margin, d("850"));
    let sold = holding(Side::Sell, 10);
    assert_eq!(sold.capital.used_margin, d("7650"));
    assert_eq!(call("1000", "90000").most_leverage(), 20);
    // 0.03% of ₹76,500 with GST; a tenth of the price would be more.
    assert_eq!(bought.total_charges(), d("27.08"));
}

#[test]
fn only_a_seller_is_liquidated() {
    let mut bought = holding(Side::Buy, 1);
    assert_eq!(bought.liquidate_option(&call("0.1", "50000"), sunday()), 0);

    // ₹765 blocked a contract, and 2.5% of ₹7,650 has to stay: it ends at a
    // loss of ₹573.75, which is $6,750 a coin.
    let mut sold = holding(Side::Sell, 10);
    assert_eq!(
        call("1000", "90000").liquidated_at(d("85"), d("765")),
        Some(d("658.75"))
    );
    assert_eq!(sold.liquidate_option(&call("7700", "90000"), sunday()), 0);
    assert_eq!(sold.liquidate_option(&call("7750", "90000"), sunday()), 1);
    let last = sold.orders.last().expect("order");
    assert_eq!(last.strategy, LIQUIDATION_STRATEGY);
    let held = sold.position(CALL, EXCHANGE, Product::Nrml).expect("held");
    assert_eq!((held.net_qty, held.realised_pnl), (0, d("-7650")));
    assert_eq!(sold.capital.used_margin, Decimal::ZERO);
}

#[test]
fn it_settles_at_what_it_paid_nothing_included() {
    let name = OptionName::read(CALL).expect("option");
    assert_eq!(name.pays(d("92500")), d("2500"));
    assert_eq!(name.pays(d("89999")), Decimal::ZERO);
    // The option's own price, or the index it settled at.
    assert_eq!(name.paid(d("2500"), d("93000")), Some(d("2500")));
    assert_eq!(name.paid(d("92500"), d("93000")), Some(d("2500")));
    assert_eq!(name.paid(d("85000"), d("84000")), Some(Decimal::ZERO));
    assert_eq!(name.paid(Decimal::ZERO, d("84000")), Some(Decimal::ZERO));
    assert_eq!(name.paid(d("-1"), d("84000")), None);
    let put = OptionName::read("P-BTC-90000-310127").expect("option");
    assert_eq!(put.paid(d("6000"), d("84500")), Some(d("6000")));
    assert_eq!(put.paid(d("84000"), d("84500")), Some(d("6000")));

    let mut book = holding(Side::Buy, 1);
    let worth = worth_at(d("2500"), d("0.001")).expect("worth");
    assert_eq!(book.settle_option(CALL, worth, sunday()), 1);
    let held = book.position(CALL, EXCHANGE, Product::Nrml).expect("held");
    assert_eq!((held.net_qty, held.realised_pnl), (0, d("1275")));
    assert_eq!(book.orders.last().expect("order").strategy, EXPIRY_STRATEGY);
    assert!(book.coin_options().is_empty());

    let mut worthless = holding(Side::Buy, 1);
    let before = worthless.total_charges();
    assert_eq!(worthless.settle_option(CALL, Decimal::ZERO, sunday()), 1);
    let held = worthless.position(CALL, EXCHANGE, Product::Nrml);
    assert_eq!(held.expect("held").realised_pnl, d("-850"));
    assert_eq!(worthless.total_charges(), before);
    assert_eq!(worthless.settle_option(CALL, Decimal::ZERO, sunday()), 0);
}

#[test]
fn an_order_that_waits_ends_with_the_option() {
    let mut book = holding(Side::Buy, 1);
    let rests = PlaceRequest {
        product: Product::Nrml,
        order_type: flinttrade_core::codes::OrderType::Limit,
        unit_margin: Some(d("40")),
        ..PlaceRequest::market(CALL, EXCHANGE, Side::Buy, 1, d("40"))
    };
    book.place(&rests, sunday()).expect("rests");
    assert_eq!(book.coin_options(), [CALL]);
    assert!(book.perpetuals().is_empty());
    assert_eq!(
        book.cancel_expired_options(at(datetime!(2027-01-31 17:29))),
        0
    );
    assert_eq!(
        book.cancel_expired_options(at(datetime!(2027-01-31 17:30))),
        1
    );
    assert_eq!(
        book.orders.last().expect("order").status,
        PracticeStatus::Cancelled
    );
    assert_eq!(book.capital.used_margin, d("850"));
}
