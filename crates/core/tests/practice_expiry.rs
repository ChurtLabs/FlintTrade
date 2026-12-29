//! What Practice does with an option or a future after its expiry day.

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Product, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::{
    Expired, PlaceRequest, PracticeBook, PracticeConfig, PracticeStatus, Settlement,
};
use time::macros::{date, time};
use time::{Date, Time};

const EXPIRY: Date = date!(2026 - 12 - 29);
const NEXT_DAY: Date = date!(2026 - 12 - 30);

fn d(text: &str) -> Decimal {
    text.parse().expect("decimal")
}

fn at(day: Date, time: Time) -> IstDateTime {
    IstDateTime::new(day, time)
}

fn book() -> PracticeBook {
    PracticeBook::new(PracticeConfig::default()).expect("config")
}

fn order(symbol: &str, exchange: &str, side: Side, quantity: i64, price: &str) -> PlaceRequest {
    PlaceRequest {
        symbol: symbol.to_owned(),
        exchange: exchange.to_owned(),
        side,
        quantity,
        price: d(price),
        product: Product::Nrml,
        order_type: OrderType::Limit,
        trigger_price: Decimal::ZERO,
        strategy: String::new(),
        price_source: None,
        exit_only: false,
        fill_price: Some(d(price)),
        unit_margin: (side == Side::Sell).then(|| d("100")),
        trader: flinttrade_core::orders::lots::Trader::User,
    }
}

fn open(book: &mut PracticeBook, order: PlaceRequest) {
    let placed = book
        .place(&order, at(EXPIRY, time!(10:00)))
        .expect("placed");
    assert_eq!(placed.status, PracticeStatus::Complete);
}

fn settle(book: &mut PracticeBook, prices: &[(&str, &str, &str)]) -> Settlement {
    let prices: BTreeMap<Expired, Decimal> = prices
        .iter()
        .map(|(exchange, underlying, price)| {
            let key = Expired {
                exchange: (*exchange).to_owned(),
                underlying: (*underlying).to_owned(),
                expiry: EXPIRY,
            };
            (key, d(price))
        })
        .collect();
    book.settle_expired(&prices, NEXT_DAY, at(NEXT_DAY, time!(8:00)))
        .expect("settled")
}

fn net(book: &PracticeBook, symbol: &str) -> i64 {
    book.positions
        .iter()
        .filter(|p| p.symbol == symbol)
        .map(|p| p.net_qty)
        .sum()
}

#[test]
fn an_index_option_in_the_money_pays_the_exercise_tax_and_no_other_charge() {
    let mut book = book();
    open(
        &mut book,
        order("NIFTY29DEC2624000CE", "NFO", Side::Buy, 65, "150"),
    );
    let done = settle(&mut book, &[("NFO", "NIFTY", "24100")]);
    assert_eq!(done.settled[0].value, d("100"));
    let trade = book.trades.last().expect("trade");
    // 0.15% of the 100 x 65 it was worth.
    assert_eq!(trade.charges.total(), d("9.75"));
    assert_eq!(book.capital.current, d("1000000") - d("50") * d("65"));
    assert_eq!(net(&book, "NIFTY29DEC2624000CE"), 0);
    assert!(done.delivered.is_empty() && done.paid_in_cash.is_empty());
}

#[test]
fn the_seller_of_an_option_and_the_holder_of_a_worthless_one_pay_no_exercise_tax() {
    let mut book = book();
    open(
        &mut book,
        order("NIFTY29DEC2624000CE", "NFO", Side::Sell, 65, "150"),
    );
    open(
        &mut book,
        order("NIFTY29DEC2624000PE", "NFO", Side::Buy, 65, "50"),
    );
    settle(&mut book, &[("NFO", "NIFTY", "24100")]);
    assert!(
        book.trades
            .iter()
            .filter(|t| t.strategy == "EXPIRY")
            .all(|t| t.charges.total().is_zero())
    );
}

#[test]
fn an_index_future_closes_at_the_final_price() {
    let mut book = book();
    open(
        &mut book,
        order("NIFTYDEC26FUT", "NFO", Side::Buy, 65, "100"),
    );
    let done = settle(&mut book, &[("NFO", "NIFTY", "103")]);
    assert_eq!(done.settled[0].value, d("103"));
    assert_eq!(net(&book, "NIFTYDEC26FUT"), 0);
    assert_eq!(book.capital.current, d("1000195"));
    assert!(done.delivered.is_empty());
}

#[test]
fn a_stock_call_in_the_money_ends_in_shares() {
    let mut book = book();
    open(
        &mut book,
        order("RELIANCE29DEC261400CE", "NFO", Side::Buy, 500, "20"),
    );
    let done = settle(&mut book, &[("NFO", "RELIANCE", "1450")]);
    assert_eq!(done.delivered.len(), 1);
    let taken = &done.delivered[0];
    assert_eq!(
        (taken.symbol.as_str(), taken.exchange.as_str(), taken.side),
        ("RELIANCE", "NSE", Side::Buy)
    );
    assert_eq!((taken.quantity, taken.price), (500, d("1450")));
    let held = book
        .positions
        .iter()
        .find(|p| p.symbol == "RELIANCE")
        .expect("shares");
    assert_eq!((held.net_qty, held.product), (500, Product::Cnc));
    assert_eq!(book.capital.used_margin, d("725000"));
    // The option's gain is in the capital: the shares cost the strike.
    assert_eq!(book.capital.current, d("1015000"));
}

#[test]
fn legs_on_one_stock_net_off_before_shares_move() {
    let mut book = book();
    open(
        &mut book,
        order("RELIANCE29DEC261400CE", "NFO", Side::Buy, 500, "20"),
    );
    open(
        &mut book,
        order("RELIANCE29DEC261420CE", "NFO", Side::Sell, 500, "10"),
    );
    let done = settle(&mut book, &[("NFO", "RELIANCE", "1450")]);
    assert_eq!(done.settled.len(), 2);
    assert!(done.delivered.is_empty() && done.paid_in_cash.is_empty());
    assert_eq!(net(&book, "RELIANCE"), 0);
}

#[test]
fn shares_the_account_cannot_pay_for_are_settled_in_cash() {
    let mut book = book();
    open(
        &mut book,
        order("RELIANCE29DEC261400CE", "NFO", Side::Buy, 1000, "20"),
    );
    let done = settle(&mut book, &[("NFO", "RELIANCE", "1450")]);
    assert!(done.delivered.is_empty());
    assert_eq!(done.paid_in_cash.len(), 1);
    assert_eq!(done.paid_in_cash[0].quantity, 1000);
    assert_eq!(net(&book, "RELIANCE"), 0);
    assert_eq!(book.capital.current, d("1030000"));
}

#[test]
fn a_put_gives_up_the_shares_held_and_the_rest_in_cash() {
    let mut book = book();
    let mut shares = order("RELIANCE", "NSE", Side::Buy, 300, "1400");
    shares.product = Product::Cnc;
    open(&mut book, shares);
    open(
        &mut book,
        order("RELIANCE29DEC261400PE", "NFO", Side::Buy, 500, "20"),
    );
    let done = settle(&mut book, &[("NFO", "RELIANCE", "1350")]);
    assert_eq!(
        (done.delivered[0].side, done.delivered[0].quantity),
        (Side::Sell, 300)
    );
    assert_eq!(done.paid_in_cash[0].quantity, 200);
    assert_eq!(net(&book, "RELIANCE"), 0);
}

#[test]
fn nothing_settles_on_the_expiry_day_or_without_a_price() {
    let mut book = book();
    open(
        &mut book,
        order("NIFTY29DEC2624000CE", "NFO", Side::Buy, 65, "150"),
    );
    assert!(book.expired(EXPIRY).is_empty());
    assert_eq!(book.expired(NEXT_DAY).len(), 1);
    let done = settle(&mut book, &[]);
    assert_eq!(done.needs_price, ["NIFTY"]);
    assert_eq!(net(&book, "NIFTY29DEC2624000CE"), 65);
}

#[test]
fn an_order_left_resting_on_an_expired_contract_is_cancelled_without_a_price() {
    let mut book = book();
    let mut resting = order("NIFTY29DEC2624000CE", "NFO", Side::Buy, 65, "150");
    resting.fill_price = None;
    let placed = book
        .place(&resting, at(EXPIRY, time!(10:00)))
        .expect("placed");
    let done = settle(&mut book, &[]);
    assert_eq!(done.cancelled, [placed.order_id]);
    assert_eq!(
        book.order(placed.order_id).expect("order").status,
        PracticeStatus::Cancelled
    );
    assert!(book.capital.used_margin.is_zero());
}

#[test]
fn a_price_that_is_not_positive_changes_nothing() {
    let mut book = book();
    open(
        &mut book,
        order("NIFTY29DEC2624000CE", "NFO", Side::Buy, 65, "150"),
    );
    let before = book.clone();
    let key = book.expired(NEXT_DAY).remove(0);
    let prices = BTreeMap::from([(key, d("-1"))]);
    let refused = book.settle_expired(&prices, NEXT_DAY, at(NEXT_DAY, time!(8:00)));
    assert_eq!(
        refused.expect_err("refused").code(),
        "settlement_price_not_positive"
    );
    assert_eq!(book, before);
}
