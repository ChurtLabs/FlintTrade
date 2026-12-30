//! What an account's books add up to: the day's profit or loss from fills
//! and prices, what was carried in, and the options' Greeks.

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_core::accounts::book::{Holding, OrderRow, Position, Trade};
use flinttrade_core::accounts::today::{
    self, Fault, Greek, Price, greeks, is_working, nets, priced, profit, working_units,
};
use flinttrade_core::brokers::OrderStatus;
use flinttrade_core::codes::{Exchange, OptionKind, OrderType, Product, Side};

use flinttrade_core::ist::IstDateTime;
use time::{Date, Month};

fn d(text: &str) -> Decimal {
    text.parse().expect("number")
}

fn position(instrument: &str, exchange: Exchange, product: Product, units: &str) -> Position {
    Position {
        symbol: instrument.to_owned(),
        exchange,
        instrument: instrument.to_owned(),
        product,
        quantity: d(units),
        overnight: None,
        average_price: Some(d("100")),
        last_price: None,
        multiplier: Some(d("1")),
        realised: None,
        unrealised: None,
        // The broker's own figure is never used.
        pnl: Some(d("99999")),
        currency: None,
    }
}

fn holding(instrument: &str, units: &str) -> Holding {
    Holding {
        symbol: instrument.to_owned(),
        exchange: Exchange::Nse,
        instrument: instrument.to_owned(),
        isin: None,
        quantity: d(units),
        awaiting_delivery: d("0"),
        used: d("0"),
        pledged: d("0"),
        haircut: None,
        average_price: Some(d("80")),
        last_price: None,
        close_price: None,
        pnl: None,
    }
}

fn trade(instrument: &str, product: Product, side: Side, units: &str, price: &str) -> Trade {
    Trade {
        trade_id: "1".to_owned(),
        order_id: "1".to_owned(),
        symbol: instrument.to_owned(),
        exchange: Exchange::Nse,
        instrument: instrument.to_owned(),
        side,
        product,
        quantity: d(units),
        price: d(price),
        traded_at: None,
        multiplier: None,
    }
}

fn prices(rows: &[(&str, &str, Option<&str>)]) -> BTreeMap<String, Price> {
    rows.iter()
        .map(|(key, last, close)| {
            let price = Price {
                last: d(last),
                previous_close: close.map(d),
            };
            ((*key).to_owned(), price)
        })
        .collect()
}

#[test]
fn a_position_opened_today_is_worth_its_move_from_the_fill() {
    let positions = [position("OPT", Exchange::Nfo, Product::Nrml, "65")];
    let trades = [trade("OPT", Product::Nrml, Side::Buy, "65", "100")];
    let nets = nets(&positions, &[], &trades).expect("nets");
    assert_eq!((nets[0].now, nets[0].opening), (d("65"), d("0")));
    let made = profit(&nets, &prices(&[("OPT", "90.5", None)]));
    assert_eq!(made, Ok(d("-617.5")));
}

#[test]
fn one_carried_in_counts_from_the_previous_close() {
    let positions = [position("FUT", Exchange::Nfo, Product::Nrml, "-65")];
    let nets = nets(&positions, &[], &[]).expect("nets");
    assert_eq!(nets[0].opening, d("-65"));
    assert_eq!(nets[0].opening_average, Some(d("100")));
    let made = profit(&nets, &prices(&[("FUT", "110", Some("104"))]));
    assert_eq!(made, Ok(d("-390")));
    assert_eq!(
        profit(&nets, &prices(&[("FUT", "110", None)])),
        Err(Fault::PreviousClose)
    );
}

#[test]
fn a_round_trip_needs_no_price() {
    let positions = [position("A", Exchange::Nse, Product::Mis, "0")];
    let trades = [
        trade("A", Product::Mis, Side::Buy, "10", "50"),
        trade("A", Product::Mis, Side::Sell, "10", "48.5"),
    ];
    let nets = nets(&positions, &[], &trades).expect("nets");
    assert!(priced(&nets).is_empty());
    assert_eq!(profit(&nets, &BTreeMap::new()), Ok(d("-15.0")));
}

#[test]
fn shares_sold_from_holdings_are_carried_in_and_partly_gone() {
    let positions = [position("A", Exchange::Nse, Product::Cnc, "-4")];
    let trades = [trade("A", Product::Cnc, Side::Sell, "4", "120")];
    let nets = nets(&positions, &[holding("A", "10")], &trades).expect("nets");
    assert_eq!((nets[0].now, nets[0].opening), (d("6"), d("10")));
    assert_eq!(nets[0].opening_average, Some(d("80")));
    // 6 at 121, less 10 at 118, plus the 480 the sale brought in.
    let made = profit(&nets, &prices(&[("A", "121", Some("118"))]));
    assert_eq!(made, Ok(d("26")));
}

#[test]
fn delivery_rows_that_disagree_are_a_fault() {
    let sold = [position("A", Exchange::Nse, Product::Cnc, "-4")];
    let held = [holding("A", "10")];
    // No fill explains the sale.
    assert_eq!(nets(&sold, &held, &[]), Err(Fault::Delivery));
    // The position repeats what the holdings have.
    let mut twice = position("A", Exchange::Nse, Product::Cnc, "0");
    twice.overnight = Some(d("10"));
    assert_eq!(nets(&[twice], &held, &[]), Err(Fault::Delivery));
    let two = [holding("A", "10"), holding("A", "10")];
    assert_eq!(nets(&[], &two, &[]), Err(Fault::Delivery));
}

#[test]
fn an_unpriced_or_unproven_instrument_is_a_fault() {
    let share = nets(&[position("A", Exchange::Nse, Product::Mis, "1")], &[], &[]);
    let trades = [trade("A", Product::Mis, Side::Buy, "1", "5")];
    assert_eq!(
        profit(&share.expect("nets"), &BTreeMap::new()),
        Err(Fault::Price)
    );
    let open = [position("A", Exchange::Nse, Product::Mis, "1")];
    let nets_now = nets(&open, &[], &trades).expect("nets");
    assert_eq!(
        profit(&nets_now, &prices(&[("A", "0", None)])),
        Err(Fault::Price)
    );
    let crude = [position("CRUDE", Exchange::Mcx, Product::Nrml, "1")];
    let nets = nets(&crude, &[], &[]).expect("nets");
    assert_eq!(
        profit(&nets, &prices(&[("CRUDE", "5000", Some("4900"))])),
        Err(Fault::Multiplier)
    );
}

fn order(side: Side, status: Option<OrderStatus>, filled: &str) -> OrderRow {
    OrderRow {
        order_id: "1".to_owned(),
        exchange_order_id: None,
        symbol: "A".to_owned(),
        exchange: Exchange::Nse,
        instrument: "A".to_owned(),
        side,
        product: Product::Mis,
        order_type: OrderType::Limit,
        validity: None,
        quantity: d("10"),
        filled: d(filled),
        pending: d("0"),
        price: Some(d("50")),
        trigger_price: None,
        average_price: None,
        status,
        broker_status: "x".to_owned(),
        message: None,
        tag: None,
        placed_at: None,
    }
}

#[test]
fn an_order_with_an_unknown_status_may_still_fill() {
    let unknown = order(Side::Sell, None, "4");
    assert!(is_working(&unknown));
    assert_eq!(working_units(&unknown), d("-6"));
    assert!(is_working(&order(
        Side::Buy,
        Some(OrderStatus::TriggerPending),
        "0"
    )));
    for done in [
        OrderStatus::Complete,
        OrderStatus::Cancelled,
        OrderStatus::Rejected,
    ] {
        assert!(!is_working(&order(Side::Buy, Some(done), "0")));
    }
}

#[test]
fn a_resting_order_counts_only_where_it_makes_the_greeks_larger() {
    let each = BTreeMap::from([
        (
            "CE".to_owned(),
            Greek {
                delta: 0.5,
                vega: 10.0,
            },
        ),
        (
            "PE".to_owned(),
            Greek {
                delta: -0.5,
                vega: 10.0,
            },
        ),
    ]);
    let held = [("CE", d("100"))];
    // The put would hedge the delta, but may never fill; its vega adds.
    let resting = [("PE", d("100"))];
    assert_eq!(greeks(&held, &resting, &[], &each), Some((50.0, 2000.0)));
    assert_eq!(greeks(&held, &[], &resting, &each), Some((0.0, 2000.0)));
    assert_eq!(greeks(&[], &[], &[], &each), Some((0.0, 0.0)));
    assert_eq!(greeks(&[("XX", d("1"))], &[], &[], &each), None);
}

/// The Greeks of a week-long 24500 option last traded at `price`, with NIFTY
/// at `nifty`.
fn a_week_out(kind: OptionKind, price: &str, nifty: &str) -> Option<Greek> {
    let expiry = Date::from_calendar_date(2026, Month::December, 29).expect("day");
    let now = IstDateTime::new(expiry - time::Duration::days(7), today::OPTIONS_CLOSE);
    today::greek(kind, d("24500"), expiry, now, d(price), d(nifty))
}

#[test]
fn greeks_a_broker_does_not_give_come_from_its_prices() {
    // At 12% a year the call and the put are each worth 162.36.
    for (kind, delta) in [(OptionKind::Call, 0.503), (OptionKind::Put, -0.497)] {
        let greek = a_week_out(kind, "162.36", "24500").expect("a price");
        assert!((greek.delta - delta).abs() < 0.001, "{greek:?}");
        assert!((greek.vega - 13.53).abs() < 0.01, "{greek:?}");
    }
    // All its worth is what it is in the money by, or a little less.
    for price in ["1500", "1490"] {
        let deep = a_week_out(OptionKind::Call, price, "26000").expect("a price");
        assert_eq!((deep.delta, deep.vega), (1.0, 0.0));
    }
    let put = a_week_out(OptionKind::Put, "1500", "23000").expect("a price");
    assert_eq!((put.delta, put.vega), (-1.0, 0.0));
    let far = a_week_out(OptionKind::Call, "0.05", "23000").expect("a price");
    assert!(far.delta > 0.0 && far.delta < 0.01, "{far:?}");
}

#[test]
fn an_option_without_a_sound_price_has_no_greeks() {
    assert_eq!(a_week_out(OptionKind::Call, "0", "24500"), None);
    assert_eq!(a_week_out(OptionKind::Call, "100", "0"), None);
    assert_eq!(a_week_out(OptionKind::Call, "24501", "24500"), None);
}

#[test]
fn an_option_past_its_close_moves_as_its_settlement_does() {
    let day = Date::from_calendar_date(2026, Month::December, 29).expect("day");
    let after = IstDateTime::new(day, today::OPTIONS_CLOSE);
    let of = |nifty| {
        let price = d("0.05");
        let greek = today::greek(OptionKind::Call, d("24500"), day, after, price, d(nifty));
        greek.map(|greek| (greek.delta, greek.vega))
    };
    assert_eq!(of("24600"), Some((1.0, 0.0)));
    assert_eq!(of("24400"), Some((0.0, 0.0)));
}

/// A contract of Delta Exchange's, worth a thousandth of a coin.
fn coins(units: &str, worth: Option<&str>) -> Position {
    Position {
        multiplier: worth.map(d),
        ..position("BTCUSD", Exchange::Crypto, Product::Nrml, units)
    }
}

fn coin_trade(side: Side, units: &str, price: &str, worth: Option<&str>) -> Trade {
    Trade {
        exchange: Exchange::Crypto,
        multiplier: worth.map(d),
        ..trade("BTCUSD", Product::Nrml, side, units, price)
    }
}

#[test]
fn a_coin_contract_makes_its_part_of_a_coins_move() {
    let held = nets(&[coins("-10", Some("0.001"))], &[], &[]).expect("nets");
    let made = profit(&held, &prices(&[("BTCUSD", "90500", Some("90000"))]));
    assert_eq!(made, Ok(d("-5")));
    // Closed today, so only its fills are left to say what it is worth.
    let trades = [
        coin_trade(Side::Buy, "10", "90000", Some("0.001")),
        coin_trade(Side::Sell, "10", "89000", Some("0.001")),
    ];
    let closed = nets(&[], &[], &trades).expect("nets");
    assert_eq!(profit(&closed, &BTreeMap::new()), Ok(d("-10")));
}

#[test]
fn a_coin_contract_of_unknown_worth_has_no_profit_told() {
    for worth in [None, Some("0"), Some("-1")] {
        let held = nets(&[coins("10", worth)], &[], &[]).expect("nets");
        let made = profit(&held, &prices(&[("BTCUSD", "90500", Some("90000"))]));
        assert_eq!(made, Err(Fault::Multiplier), "{worth:?}");
    }
    let disagree = [coin_trade(Side::Buy, "10", "90000", Some("0.01"))];
    assert_eq!(
        nets(&[coins("10", Some("0.001"))], &[], &disagree),
        Err(Fault::Multiplier)
    );
}
