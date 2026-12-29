//! What each broker charges for an order, stated as its own pages state it
//! (read on 29 December 2026), and Delta Exchange's fees and funding.

use flinttrade_core::codes::Side;
use flinttrade_core::orders::brokerage::{
    BrokerSegment, Channel, Extra, Fee, Liquidity, broker_rate, brokerage, delta_fee, estimate,
    extra_charge, funding_payment, plans,
};
use flinttrade_core::orders::charges::{FundKind, Segment};
use rust_decimal::Decimal;
use time::Date;
use time::macros::date;

const TODAY: Date = date!(2026 - 12 - 29);

fn d(text: &str) -> Decimal {
    text.parse().expect("decimal")
}

/// The brokerage on one order on the broker's standard plan, by hand.
fn by_hand(broker: &str, segment: BrokerSegment, value: &str) -> Option<Decimal> {
    brokerage(broker, None, segment, Channel::App, d(value), 1).expect("table")
}

fn by_api(broker: &str, segment: BrokerSegment, value: &str) -> Option<Decimal> {
    brokerage(broker, None, segment, Channel::Api, d(value), 1).expect("table")
}

#[test]
fn each_broker_charges_what_its_page_says() {
    use BrokerSegment::{Delivery, EquityFutures, EquityOptions, Intraday, Mtf};
    for (broker, segment, value, charge) in [
        // zerodha.com/charges: delivery free, else the lower of ₹20 and a share.
        ("zerodha", Delivery, "500000", "0"),
        ("zerodha", Intraday, "10000", "3"),
        ("zerodha", Intraday, "500000", "20"),
        ("zerodha", Mtf, "5000", "15"),
        ("zerodha", EquityFutures, "50000", "15"),
        ("zerodha", EquityOptions, "100", "20"),
        // Upstox: its pages differ on a cap for delivery, so the higher.
        ("upstox", Delivery, "100", "20"),
        ("upstox", Intraday, "10000", "10"),
        ("upstox", EquityFutures, "20000", "10"),
        ("upstox", EquityOptions, "100", "20"),
        ("dhan", Delivery, "500000", "0"),
        ("dhan", Mtf, "10000", "3"),
        ("dhan", EquityFutures, "100", "20"),
        // Groww and INDmoney have a least charge on shares.
        ("groww", Delivery, "1000", "5"),
        ("groww", Delivery, "10000", "10"),
        ("groww", Intraday, "500000", "20"),
        ("indmoney", Delivery, "1000", "2"),
        ("indmoney", EquityOptions, "100", "20"),
        ("kotakneo", Delivery, "100000", "200"),
        ("kotakneo", Intraday, "10000", "5"),
        ("kotakneo", EquityOptions, "100", "10"),
        ("tradesmart", Delivery, "500000", "15"),
    ] {
        assert_eq!(
            by_hand(broker, segment, value),
            Some(d(charge)),
            "{broker} {segment:?} {value}"
        );
    }
}

#[test]
fn an_order_through_the_api_has_its_own_price_where_the_broker_gives_one() {
    use BrokerSegment::{Delivery, EquityOptions};
    assert_eq!(by_api("indmoney", EquityOptions, "100"), Some(d("10")));
    assert_eq!(by_api("indmoney", Delivery, "1000"), Some(d("10")));
    assert_eq!(by_api("kotakneo", EquityOptions, "100"), Some(d("0")));
    // The others charge the same. Upstox's two pages give different last days
    // for its ₹10 API price, so the higher ₹20 stands.
    assert_eq!(by_api("zerodha", EquityOptions, "100"), Some(d("20")));
    assert_eq!(by_api("upstox", EquityOptions, "100"), Some(d("20")));
}

#[test]
fn plans_are_priced_apart() {
    assert_eq!(plans("tradesmart").expect("table"), ["power", "value"]);
    assert_eq!(plans("nobody").expect("table"), Vec::<&str>::new());
    let value = |segment, turnover: &str, lots| {
        brokerage(
            "tradesmart",
            Some("value"),
            segment,
            Channel::App,
            d(turnover),
            lots,
        )
        .expect("table")
    };
    assert_eq!(value(BrokerSegment::Delivery, "100000", 0), Some(d("70")));
    assert_eq!(
        value(BrokerSegment::EquityFutures, "1000000", 1),
        Some(d("70"))
    );
    assert_eq!(
        value(BrokerSegment::EquityOptions, "1000000", 3),
        Some(d("21"))
    );
    let plus = brokerage(
        "upstox",
        Some("plus"),
        BrokerSegment::EquityOptions,
        Channel::App,
        d("100"),
        1,
    );
    assert_eq!(plus, Ok(Some(d("30"))));
    let nobody = brokerage(
        "upstox",
        Some("gold"),
        BrokerSegment::Delivery,
        Channel::App,
        d("100"),
        1,
    );
    assert_eq!(nobody, Ok(None));
}

/// A price the broker does not publish is unknown, never free.
#[test]
fn a_price_the_broker_does_not_publish_is_unknown() {
    assert_eq!(
        by_hand("dhan", BrokerSegment::CurrencyFutures, "1000"),
        None
    );
    assert_eq!(
        by_hand("groww", BrokerSegment::CommodityFutures, "1000"),
        None
    );
    assert_eq!(
        by_hand("kotakneo", BrokerSegment::CurrencyOptions, "1000"),
        None
    );
    assert_eq!(by_hand("somebroker", BrokerSegment::Delivery, "1000"), None);
}

/// Each row links the page it is from and says the day it was read.
#[test]
fn every_row_names_its_page_and_the_day_it_was_read() {
    for broker in [
        "zerodha",
        "upstox",
        "dhan",
        "groww",
        "indmoney",
        "kotakneo",
        "tradesmart",
    ] {
        let row = broker_rate(broker, None, BrokerSegment::Intraday, Channel::App)
            .expect("table")
            .expect("row");
        assert!(row.source.starts_with("https://"), "{broker}");
        assert_eq!(row.read_on, TODAY, "{broker}");
    }
}

/// The broker's price joins the exchange's and the state's, and GST is
/// charged on it.
#[test]
fn an_estimate_adds_brokerage_and_its_gst() {
    let order = |broker, own| {
        estimate(
            "NIFTY29DEC2626000CE",
            "NFO",
            "NRML",
            Side::Buy,
            75,
            d("100"),
            75,
            broker,
            None,
            own,
            Channel::App,
            TODAY,
        )
        .expect("estimate")
    };
    let zerodha = order("zerodha", None);
    assert!(zerodha.brokerage_known);
    assert_eq!(zerodha.charges.brokerage, d("20.00"));
    let own = order("zerodha", Some(Fee::flat(d("5"))));
    assert!(own.brokerage_known);
    assert_eq!(own.charges.brokerage, d("5.00"));
    // ₹15 less brokerage, and 18% of it.
    assert_eq!(zerodha.charges.total - own.charges.total, d("17.70"));
    let unknown = order("somebroker", None);
    assert!(!unknown.brokerage_known);
    assert_eq!(unknown.charges.brokerage, d("0.00"));
}

#[test]
fn a_segment_reads_from_the_fill_and_the_product() {
    assert_eq!(
        BrokerSegment::of(Segment::EquityDelivery, "MTF"),
        Some(BrokerSegment::Mtf)
    );
    assert_eq!(
        BrokerSegment::of(Segment::EquityDelivery, "CNC"),
        Some(BrokerSegment::Delivery)
    );
    assert_eq!(
        BrokerSegment::of(Segment::SensexOptions, "MIS"),
        Some(BrokerSegment::EquityOptions)
    );
    let fund = Segment::EquityDelivery.of_fund(FundKind::Equity);
    for (product, segment) in [
        ("CNC", BrokerSegment::Delivery),
        ("MTF", BrokerSegment::Mtf),
    ] {
        assert_eq!(BrokerSegment::of(fund, product), Some(segment));
    }
    assert_eq!(BrokerSegment::of(Segment::Any, ""), None);
}

/// Selling from the demat account, and a position the broker closes itself.
#[test]
fn the_brokers_other_charges_include_gst() {
    let charge = |broker, extra| extra_charge(broker, None, extra, TODAY).expect("table");
    assert_eq!(charge("zerodha", Extra::DematSale), Some(d("15.34")));
    assert_eq!(charge("dhan", Extra::DematSale), Some(d("14.75")));
    assert_eq!(charge("upstox", Extra::AutoSquareOff), Some(d("88.50")));
    assert_eq!(charge("dhan", Extra::AutoSquareOff), Some(d("23.60")));
    assert_eq!(charge("tradesmart", Extra::DematSale), None);
}

/// delta.exchange/fees: futures 0.05% taker and 0.02% maker, options 0.03%
/// and never above 10% of the premium, each with 18% GST.
#[test]
fn delta_fees() {
    let futures = |liquidity| delta_fee(None, liquidity, d("100000")).expect("fee");
    assert_eq!(futures(Liquidity::Taker), d("59.00"));
    assert_eq!(futures(Liquidity::Maker), d("23.60"));
    let option =
        |premium: &str| delta_fee(Some(d(premium)), Liquidity::Taker, d("100000")).expect("fee");
    assert_eq!(option("1000"), d("35.40"));
    assert_eq!(option("100"), d("11.80"));
}

/// A long pays a short while the rate is above zero, and is paid below it.
#[test]
fn funding_is_paid_by_the_longs_while_the_rate_is_above_zero() {
    let pay = |side, rate: &str| funding_payment(side, d("100000"), d(rate)).expect("funding");
    assert_eq!(pay(Side::Buy, "0.0001"), d("10.00"));
    assert_eq!(pay(Side::Sell, "0.0001"), d("-10.00"));
    assert_eq!(pay(Side::Buy, "-0.0002"), d("-20.00"));
}
