//! The Practice account's day: the money it began with, what the day has
//! made of it, the margin an order would block, and closing everything.

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Product, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::{PlaceRequest, PracticeBook, PracticeConfig, PracticeStatus};
use time::macros::{date, time};

const FUTURE: &str = "NIFTY29DEC26FUT";
const CALL: &str = "NIFTY29DEC2624000CE";

fn d(text: &str) -> Decimal {
    text.parse().expect("decimal")
}

fn at(day: time::Date) -> IstDateTime {
    IstDateTime::new(day, time!(10:00))
}

fn book() -> PracticeBook {
    PracticeBook::new(PracticeConfig::default()).expect("book")
}

/// A limit order that fills at once at its price.
fn filled(symbol: &str, side: Side, quantity: i64, price: &str) -> PlaceRequest {
    PlaceRequest {
        order_type: OrderType::Limit,
        fill_price: Some(d(price)),
        product: Product::Nrml,
        ..PlaceRequest::market(symbol, "NFO", side, quantity, d(price))
    }
}

#[test]
fn a_day_is_measured_from_the_evening_before() {
    let (monday, tuesday) = (date!(2026 - 12 - 21), date!(2026 - 12 - 22));
    let mut book = book();
    book.place(&filled(CALL, Side::Buy, 65, "100"), at(monday))
        .expect("bought");
    let charged = book.total_charges();
    let _ = book.process_tick("NFO", CALL, d("110"), at(monday));
    let day = book.day(monday);
    assert_eq!(day.opening, d("1000000"));
    assert_eq!(day.pnl, d("650") - charged);

    // The next day starts with Monday's profit in it, and from no loss.
    assert_eq!(book.day(tuesday).opening, d("1000650"));
    assert_eq!(book.day(tuesday).pnl, Decimal::ZERO);
    let _ = book.process_tick("NFO", CALL, d("90"), at(tuesday));
    assert_eq!(book.day(tuesday).opening, d("1000650"));
    assert_eq!(book.day(tuesday).pnl, d("-1300"));

    // Closing it moves the loss from open to booked, no more.
    book.place(&filled(CALL, Side::Sell, 65, "90"), at(tuesday))
        .expect("sold");
    let sold = book.total_charges() - charged;
    assert_eq!(book.day(tuesday).opening, d("1000650"));
    assert_eq!(book.day(tuesday).pnl, d("-1300") - sold);
}

#[test]
fn an_orders_margin_is_only_for_what_it_opens() {
    let mut book = book();
    let buy = filled(CALL, Side::Buy, 65, "100");
    assert_eq!(book.margin_for(&buy), Some(d("6500")));
    book.place(&buy, at(date!(2026 - 12 - 21))).expect("bought");
    let sell = filled(CALL, Side::Sell, 65, "100");
    assert_eq!(book.margin_for(&sell), Some(Decimal::ZERO));
    let mut flip = filled(CALL, Side::Sell, 130, "100");
    assert_eq!(book.margin_for(&flip), None);
    flip.unit_margin = Some(d("2000"));
    assert_eq!(book.margin_for(&flip), Some(d("130000")));
}

#[test]
fn closing_everything_takes_what_has_a_price_and_an_open_market() {
    let now = at(date!(2026 - 12 - 21));
    let mut book = book();
    for request in [
        filled(CALL, Side::Buy, 65, "100"),
        PlaceRequest {
            unit_margin: Some(d("2000")),
            ..filled(FUTURE, Side::Sell, 65, "24000")
        },
        PlaceRequest {
            product: Product::Cnc,
            ..PlaceRequest::market("RELIANCE", "NSE", Side::Buy, 1, d("1500"))
        },
    ] {
        book.place(&request, now).expect("placed");
    }
    let resting = PlaceRequest {
        fill_price: None,
        ..filled(CALL, Side::Buy, 65, "50")
    };
    let resting = book.place(&resting, now).expect("resting").order_id;

    let mut marks = BTreeMap::from([
        (format!("NFO:{CALL}"), (d("101"), now)),
        ("NSE:RELIANCE".to_owned(), (d("1500"), now)),
    ]);
    let done = book.close_all(&marks, |exchange, _| exchange == "NFO", now);
    assert_eq!(done.cancelled, vec![resting]);
    assert_eq!(done.closed.len(), 1);
    assert_eq!(
        done.needs_price,
        vec!["NSE:RELIANCE".to_owned(), format!("NFO:{FUTURE}")]
    );
    assert_eq!(
        book.order(resting).expect("order").status,
        PracticeStatus::Cancelled
    );

    marks.insert(format!("NFO:{FUTURE}"), (d("24010"), now));
    let done = book.close_all(&marks, |_, _| true, now);
    assert_eq!((done.closed.len(), done.needs_price.len()), (2, 0));
    assert!(book.positions.iter().all(|p| p.net_qty == 0));
    assert_eq!(book.capital.used_margin, Decimal::ZERO);
}
