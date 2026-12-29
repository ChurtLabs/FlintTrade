//! The exchange's own price rules, stated as the exchange publishes them:
//! the stop-loss limit gap and the limit price range on NSE futures and
//! options, with what each side of an order is checked against.

use flinttrade_core::codes::{OrderType, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::rules::{
    Level, OrderFacts, RuleValue, blocking, evaluate, rule_by_id, stop_loss_limit_price,
};
use flinttrade_core::practice::{ModifyRequest, PlaceRequest, PracticeBook, PracticeConfig};
use rust_decimal::Decimal;
use time::Date;
use time::macros::{date, time};

const TODAY: Date = date!(2026 - 12 - 21);
const OPTION: &str = "NIFTY29DEC2626000CE";
const INDEX_FUTURE: &str = "NIFTY29DEC26FUT";
const STOCK_FUTURE: &str = "RELIANCE29DEC26FUT";

fn d(text: &str) -> Decimal {
    text.parse().expect("decimal")
}

fn limit(symbol: &str, side: Side, price: &str, last: &str) -> OrderFacts {
    let mut facts = OrderFacts::new(symbol, "NFO", OrderType::Limit, side);
    facts.price = Some(d(price));
    facts.last_price = Some(d(last));
    facts
}

fn stop(symbol: &str, side: Side, trigger: &str, price: &str) -> OrderFacts {
    let mut facts = OrderFacts::new(symbol, "NFO", OrderType::StopLimit, side);
    facts.price = Some(d(price));
    facts.trigger_price = Some(d(trigger));
    facts
}

fn blocks_on(facts: &OrderFacts, on: Date) -> Vec<&'static str> {
    let results = evaluate(facts, on).expect("rules");
    blocking(&results).iter().map(|r| r.rule_id).collect()
}

fn blocks(facts: &OrderFacts) -> Vec<&'static str> {
    blocks_on(facts, TODAY)
}

const OPTION_GAP: &str = "nse-stop-limit-gap-options";
const FUTURE_GAP: &str = "nse-stop-limit-gap-futures";
const OPTION_RANGE: &str = "nse-limit-price-protection-options";
const INDEX_RANGE: &str = "nse-limit-price-protection-index-futures";
const FUTURE_RANGE: &str = "nse-limit-price-protection-futures";

#[test]
fn nse_option_stops_keep_the_limit_within_20_percent_or_10_rupees() {
    assert!(blocks(&stop(OPTION, Side::Sell, "50", "40")).is_empty());
    assert_eq!(
        blocks(&stop(OPTION, Side::Sell, "50", "39.95")),
        [OPTION_GAP]
    );
    assert!(blocks(&stop(OPTION, Side::Buy, "100", "120")).is_empty());
    assert_eq!(
        blocks(&stop(OPTION, Side::Buy, "100", "120.05")),
        [OPTION_GAP]
    );
    // Not before NSE's rule took effect.
    let far = stop(OPTION, Side::Buy, "100", "130");
    assert!(blocks_on(&far, date!(2023 - 04 - 02)).is_empty());
    assert_eq!(blocks_on(&far, date!(2023 - 04 - 03)), [OPTION_GAP]);
}

#[test]
fn nse_future_stops_keep_the_limit_within_3_percent_or_1_rupee_50() {
    assert!(blocks(&stop(STOCK_FUTURE, Side::Sell, "1000", "970")).is_empty());
    assert_eq!(
        blocks(&stop(STOCK_FUTURE, Side::Sell, "1000", "969.95")),
        [FUTURE_GAP, FUTURE_RANGE]
    );
    let mut cheap = stop("IDEA29DEC26FUT", Side::Buy, "10", "11.50");
    assert!(blocks(&cheap).is_empty());
    cheap.price = Some(d("11.55"));
    assert_eq!(blocks(&cheap), [FUTURE_GAP, FUTURE_RANGE]);
}

#[test]
fn nse_refuses_only_a_buy_above_or_a_sell_below_the_range() {
    // An option at 100: 60 to 140.
    assert!(blocks(&limit(OPTION, Side::Buy, "140", "100")).is_empty());
    assert_eq!(
        blocks(&limit(OPTION, Side::Buy, "140.05", "100")),
        [OPTION_RANGE]
    );
    assert_eq!(
        blocks(&limit(OPTION, Side::Sell, "59.95", "100")),
        [OPTION_RANGE]
    );
    // The other side rests far from the market and is accepted.
    assert!(
        evaluate(&limit(OPTION, Side::Buy, "5", "100"), TODAY)
            .expect("rules")
            .is_empty()
    );
    assert!(
        evaluate(&limit(OPTION, Side::Sell, "500", "100"), TODAY)
            .expect("rules")
            .is_empty()
    );
}

#[test]
fn nse_futures_have_ranges_too() {
    // Index futures: 2 %, or 200 points up to 10,000.
    assert!(blocks(&limit(INDEX_FUTURE, Side::Buy, "26520", "26000")).is_empty());
    assert_eq!(
        blocks(&limit(INDEX_FUTURE, Side::Buy, "26520.05", "26000")),
        [INDEX_RANGE]
    );
    assert!(blocks(&limit(INDEX_FUTURE, Side::Sell, "7800", "8000")).is_empty());
    assert_eq!(
        blocks(&limit(INDEX_FUTURE, Side::Sell, "7799.95", "8000")),
        [INDEX_RANGE]
    );
    // Stock futures: 3 %, or 1.50 up to 50.
    assert!(blocks(&limit(STOCK_FUTURE, Side::Buy, "1030", "1000")).is_empty());
    assert_eq!(
        blocks(&limit(STOCK_FUTURE, Side::Buy, "1030.05", "1000")),
        [FUTURE_RANGE]
    );
    assert!(blocks(&limit("IDEA29DEC26FUT", Side::Sell, "8.50", "10")).is_empty());
    assert_eq!(
        blocks(&limit("IDEA29DEC26FUT", Side::Sell, "8.45", "10")),
        [FUTURE_RANGE]
    );
}

#[test]
fn a_stop_is_ranged_from_its_trigger_not_from_the_last_price() {
    // The exchange checks a stop's limit against its range when it triggers,
    // so a stop far below the market is accepted now.
    let mut far = stop(OPTION, Side::Sell, "50", "45");
    far.last_price = Some(d("100"));
    assert!(evaluate(&far, TODAY).expect("rules").is_empty());
    // Within the 3 % gap, but past an index future's 2 % range on trigger.
    assert_eq!(
        blocks(&stop(INDEX_FUTURE, Side::Sell, "26000", "25400")),
        [INDEX_RANGE]
    );
}

#[test]
fn an_exit_outside_the_range_is_warned_and_never_blocked() {
    let mut exit = limit(OPTION, Side::Sell, "50", "100");
    exit.exit_only = true;
    let results = evaluate(&exit, TODAY).expect("rules");
    assert_eq!(results.len(), 1);
    assert_eq!(
        (results[0].rule_id, results[0].level),
        (OPTION_RANGE, Level::Warn)
    );
}

#[test]
fn a_change_that_names_no_side_is_only_warned() {
    for price in ["50", "150"] {
        let mut change = limit(OPTION, Side::Buy, price, "100");
        change.side_known = false;
        let results = evaluate(&change, TODAY).expect("rules");
        assert_eq!(results.len(), 1, "{price}");
        assert_eq!(results[0].level, Level::Warn);
    }
}

#[test]
fn a_protective_stop_uses_the_narrowest_exchange_allowance() {
    let price = |symbol: &str, side, trigger: &str| {
        stop_loss_limit_price(symbol, "NFO", side, d(trigger), "all", "", d("0.05"), TODAY)
            .expect("limit")
    };
    assert_eq!(price(OPTION, Side::Sell, "100"), d("80"));
    assert_eq!(price(OPTION, Side::Buy, "30"), d("40"));
    assert_eq!(price(INDEX_FUTURE, Side::Sell, "26000"), d("25480"));
    assert_eq!(price(STOCK_FUTURE, Side::Buy, "1000"), d("1030"));
}

#[test]
fn option_stop_market_orders_are_refused_by_nse_itself() {
    let order = OrderFacts::new(OPTION, "NFO", OrderType::StopMarket, Side::Sell);
    assert_eq!(blocks(&order), ["nse-options-stop-market-discontinued"]);
    assert_eq!(
        blocks_on(&order, date!(2021 - 09 - 27)),
        ["nse-options-stop-market-discontinued"]
    );
    assert!(blocks_on(&order, date!(2021 - 09 - 26)).is_empty());
    let bse = OrderFacts::new(
        "SENSEX31DEC2685000CE",
        "BFO",
        OrderType::StopMarket,
        Side::Sell,
    );
    assert_eq!(blocks(&bse), ["options-stop-market-not-sent"]);
}

#[test]
fn market_orders_need_a_trade_today_since_2022() {
    let row = rule_by_id("market-order-needs-trade-today").expect("row");
    assert_eq!(row.effective_from, date!(2022 - 09 - 05));
}

#[test]
fn a_practice_exit_past_the_range_is_accepted_and_can_be_moved() {
    let now = IstDateTime::new(TODAY, time!(10:00));
    let mut book = PracticeBook::new(PracticeConfig::default()).expect("book");
    let stop = |quantity, trigger, price, exit_only| {
        let mut request = PlaceRequest::market(INDEX_FUTURE, "NFO", Side::Sell, quantity, d(price));
        request.order_type = OrderType::StopLimit;
        request.trigger_price = d(trigger);
        request.exit_only = exit_only;
        request
    };
    let mut buy = PlaceRequest::market(INDEX_FUTURE, "NFO", Side::Buy, 10, d("26100"));
    buy.order_type = OrderType::Market;
    book.place(&buy, now).expect("bought");

    // Past an index future's 2 % range: an exit is only warned, and a plain
    // order is refused.
    assert!(book.place(&stop(10, "26000", "25400", false), now).is_err());
    let placed = book
        .place(&stop(10, "26000", "25400", true), now)
        .expect("exit placed");
    let moved = |quantity| ModifyRequest {
        quantity: Some(quantity),
        price: Some(d("25300")),
        trigger_price: Some(d("25900")),
        ..ModifyRequest::default()
    };
    assert!(book.modify(placed.order_id, &moved(20), now).is_err());
    book.modify(placed.order_id, &moved(10), now)
        .expect("exit moved");
}

/// A market or stop-market order sent through a broker's API, at `at` minutes.
fn api_market(symbol: &str, exchange: &str, order_type: OrderType, at: Option<u32>) -> OrderFacts {
    let mut facts = OrderFacts::new(symbol, exchange, order_type, Side::Buy);
    facts.broker = "groww".to_owned();
    facts.at_minutes = at;
    facts
}

const fn hm(hour: u32, minute: u32) -> u32 {
    hour * 60 + minute
}

/// Every client order through an API is an algo order, and the exchanges take
/// no algo market orders: NSE/MSD/67753 of 29 April 2025, point 8.1.1.12 (all
/// segments) and 8.1.2.1 (commodities); BSE notice 20240212-41.
#[test]
fn an_api_market_order_is_refused_on_shares_futures_and_mcx() {
    for (symbol, exchange, rule) in [
        ("RELIANCE", "NSE", "algo-market-orders-nse-shares"),
        ("RELIANCE", "BSE", "algo-market-orders-bse-shares"),
        (INDEX_FUTURE, "NFO", "algo-market-orders-fo-rejected"),
        ("SENSEX31DEC26FUT", "BFO", "algo-market-orders-bse-futures"),
        ("GOLDM05JAN27FUT", "MCX", "algo-market-orders-mcx-futures"),
    ] {
        for order_type in [OrderType::Market, OrderType::StopMarket] {
            let facts = api_market(symbol, exchange, order_type, Some(hm(11, 0)));
            assert_eq!(blocks(&facts), [rule], "{exchange} {order_type:?}");
        }
        // The brokers that turn a market order into a protected limit, and
        // Practice, which sends nothing to an exchange.
        for broker in ["dhan", "kotakneo", "practice"] {
            let mut facts = api_market(symbol, exchange, OrderType::Market, Some(hm(11, 0)));
            facts.broker = broker.to_owned();
            assert!(blocks(&facts).is_empty(), "{exchange} {broker}");
        }
    }
    let share = api_market("RELIANCE", "NSE", OrderType::Market, None);
    assert!(blocks_on(&share, date!(2026 - 03 - 31)).is_empty());
    // Crypto is not on an Indian exchange.
    let crypto = api_market("BTCUSD", "CRYPTO", OrderType::Market, None);
    assert!(blocks(&crypto).is_empty());
}

/// Upstox puts its own price protection on a market order on shares, and
/// INDmoney turns it into a limit order at the live price, so nothing the
/// exchange refuses is sent. Groww publishes no such step.
#[test]
fn brokers_that_protect_market_orders_on_shares_take_them() {
    for exchange in ["NSE", "BSE"] {
        for (broker, refusals) in [("indmoney", 0), ("upstox", 0), ("groww", 1)] {
            let mut facts = api_market("RELIANCE", exchange, OrderType::Market, Some(hm(11, 0)));
            facts.broker = broker.to_owned();
            assert_eq!(blocks(&facts).len(), refusals, "{exchange} {broker}");
        }
    }
}

/// NSE/CMTR/73362, 4.4.2, and NSE's pre-open pages: an algo market order is
/// taken while the auctions take market orders.
#[test]
fn nse_takes_an_api_market_order_in_its_auctions_only() {
    let share = |at| blocks(&api_market("RELIANCE", "NSE", OrderType::Market, at));
    let refused = ["algo-market-orders-nse-shares"];
    assert_eq!(share(Some(hm(8, 59))), refused);
    assert!(share(Some(hm(9, 0))).is_empty());
    assert!(share(Some(hm(9, 4))).is_empty());
    assert_eq!(share(Some(hm(9, 5))), refused);
    assert_eq!(share(Some(hm(15, 30))), refused);
    assert!(share(Some(hm(15, 31))).is_empty());
    assert!(share(Some(hm(15, 35))).is_empty());
    assert_eq!(share(Some(hm(15, 36))), refused);
    // A time nobody gave is not an auction.
    assert_eq!(share(None), refused);
    // The auctions take limit and market orders, never a stop.
    let stop = api_market("RELIANCE", "NSE", OrderType::StopMarket, Some(hm(15, 32)));
    assert_eq!(blocks(&stop), refused);
    // Before each auction's own first day.
    let closing = api_market("RELIANCE", "NSE", OrderType::Market, Some(hm(15, 32)));
    assert_eq!(blocks_on(&closing, date!(2026 - 12 - 04)), refused);
    let opening = api_market("RELIANCE", "NSE", OrderType::Market, Some(hm(9, 1)));
    assert_eq!(blocks_on(&opening, date!(2026 - 09 - 04)), refused);

    // Futures have the pre-open and no closing auction.
    let future =
        |exchange, symbol, at| blocks(&api_market(symbol, exchange, OrderType::Market, Some(at)));
    let refused = ["algo-market-orders-fo-rejected"];
    assert!(future("NFO", INDEX_FUTURE, hm(9, 2)).is_empty());
    assert_eq!(future("NFO", INDEX_FUTURE, hm(15, 32)), refused);
    // Currency trades from 09:00 and has no pre-open.
    assert_eq!(future("CDS", "USDINR29DEC26FUT", hm(9, 2)), refused);
    // The exceptions are NSE's own.
    assert!(!future("BFO", "SENSEX31DEC26FUT", hm(9, 2)).is_empty());
    assert!(!future("MCX", "GOLDM05JAN27FUT", hm(9, 2)).is_empty());
}

fn on_bse(mut facts: OrderFacts) -> OrderFacts {
    facts.exchange = "BFO".to_owned();
    facts
}

fn warned(facts: &OrderFacts, on: Date) -> Vec<&'static str> {
    evaluate(facts, on)
        .expect("rules")
        .iter()
        .filter(|r| r.level == Level::Warn)
        .map(|r| r.rule_id)
        .collect()
}

/// BSE's Focused IT contracts (May 2026): options 80%, ₹80 at least; futures
/// 2%, ₹200 at least.
#[test]
fn focused_it_options_have_their_own_wider_range() {
    let on = date!(2026 - 05 - 11);
    let buy = |price, last| on_bse(limit("FOCIT28MAY2630000CE", Side::Buy, price, last));
    assert!(warned(&buy("90", "10"), on).is_empty());
    assert_eq!(warned(&buy("90.05", "10"), on), ["bse-lpp-focused-it"]);
    assert!(warned(&buy("360", "200"), on).is_empty());
    assert_eq!(warned(&buy("360.05", "200"), on), ["bse-lpp-focused-it"]);
    // The others keep 40% and ₹20.
    let sensex = on_bse(limit("SENSEX28MAY2680000CE", Side::Buy, "281", "200"));
    assert_eq!(warned(&sensex, on), ["bse-limit-price-protection"]);
}

/// BSE notice 20251128-56: index futures 2%, ₹200 at least.
#[test]
fn bse_futures_have_ranges() {
    for symbol in ["SENSEX31DEC26FUT", "BANKEX31DEC26FUT", "FOCIT31DEC26FUT"] {
        let ok = on_bse(limit(symbol, Side::Buy, "81600", "80000"));
        assert!(warned(&ok, TODAY).is_empty(), "{symbol}");
        let high = on_bse(limit(symbol, Side::Buy, "81601", "80000"));
        assert_eq!(warned(&high, TODAY), ["bse-lpp-index-futures"], "{symbol}");
    }
    let small = on_bse(limit("FOCIT31DEC26FUT", Side::Sell, "4800", "5000"));
    assert!(warned(&small, TODAY).is_empty());
    let share = on_bse(limit("RELIANCE31DEC26FUT", Side::Buy, "1031", "1000"));
    assert_eq!(warned(&share, TODAY), ["bse-lpp-stock-futures"]);
    let share = on_bse(limit("RELIANCE31DEC26FUT", Side::Buy, "1030", "1000"));
    assert!(warned(&share, TODAY).is_empty());
}

/// BSE notice 20260114-28: an index future's stop keeps its limit within
/// ₹200 up to a trigger of ₹10,000, else within 2%.
#[test]
fn bse_index_future_stops_keep_the_limit_near_the_trigger() {
    let stop = |symbol, trigger, price| on_bse(stop(symbol, Side::Sell, trigger, price));
    const RULE: &str = "bse-stop-limit-gap-index-futures";
    assert!(blocks(&stop("SENSEX31DEC26FUT", "80000", "78400")).is_empty());
    assert_eq!(blocks(&stop("SENSEX31DEC26FUT", "80000", "78399")), [RULE]);
    assert!(blocks(&stop("FOCIT31DEC26FUT", "10000", "9800")).is_empty());
    assert_eq!(blocks(&stop("FOCIT31DEC26FUT", "10000", "9799")), [RULE]);
    // The notice covers index contracts only.
    assert!(blocks(&stop("RELIANCE31DEC26FUT", "1000", "900")).is_empty());
    // A protective stop FlintTrade prices lands inside it.
    let placed = stop_loss_limit_price(
        "SENSEX31DEC26FUT",
        "BFO",
        Side::Sell,
        d("80000"),
        "all",
        "",
        d("0.05"),
        TODAY,
    );
    assert_eq!(placed, Ok(d("78400.00")));
}

/// Dhan's square-off times: its notice of 3 December 2026 (shares 15:20 and
/// F&O 15:25 from 7 December), and its post of 6 November 2026 for MCX.
#[test]
fn dhan_closes_each_segment_at_its_own_time() {
    let warned_at = |symbol, exchange, at, on| {
        let mut facts = OrderFacts::new(symbol, exchange, OrderType::Limit, Side::Buy);
        facts.price = Some(d("100"));
        facts.broker = "dhan".to_owned();
        facts.product = "MIS".to_owned();
        facts.at_minutes = Some(at);
        warned(&facts, on)
    };
    for (symbol, exchange, on, from, rule) in [
        (
            "RELIANCE",
            "NSE",
            TODAY,
            hm(15, 20),
            "dhan-shares-square-off",
        ),
        (
            "RELIANCE",
            "BSE",
            TODAY,
            hm(15, 20),
            "dhan-shares-square-off",
        ),
        (
            "RELIANCE",
            "NSE",
            date!(2026 - 12 - 04),
            hm(15, 10),
            "dhan-shares-square-off-before-december-2026",
        ),
        (
            INDEX_FUTURE,
            "NFO",
            TODAY,
            hm(15, 25),
            "dhan-intraday-square-off",
        ),
        (
            "GOLDM05JAN27FUT",
            "MCX",
            TODAY,
            hm(23, 40),
            "dhan-mcx-square-off-winter",
        ),
        (
            "GOLDM05APR27FUT",
            "MCX",
            date!(2027 - 03 - 15),
            hm(23, 15),
            "dhan-mcx-square-off",
        ),
    ] {
        assert!(
            warned_at(symbol, exchange, from - 6, on).is_empty(),
            "{rule}"
        );
        assert_eq!(warned_at(symbol, exchange, from - 5, on), [rule]);
    }
}

/// NSE/INSP/77559 of 20 November 2026, paragraph 4.
#[test]
fn the_live_message_shows_the_undertaking_in_full() {
    let row = rule_by_id("self-built-algo-undertaking").expect("row");
    assert!(row.message.contains(
        "“As a 'Tech Savvy Client' since we are developing our own algos using programming \
         knowledge, we shall have no recourse to the Investor Grievance mechanism of the Exchange \
         in the event of losses incurred on account of the logic of Algo used.”"
    ));
}

/// From 15:30 to 15:45 NSE keeps a future within 3% of its closing reference
/// price, on both sides (questions and answers of 6 November 2026, 27 to 36).
#[test]
fn nse_futures_have_a_closing_band_on_both_sides() {
    let hits = |price: i64, side: Side, at: Option<u32>, on: Date| {
        let mut facts = OrderFacts::new("NIFTY27JANFUT", "NFO", OrderType::Limit, side);
        facts.price = Some(Decimal::from(price));
        facts.last_price = Some(Decimal::from(25_000));
        facts.at_minutes = at;
        evaluate(&facts, on)
            .unwrap()
            .into_iter()
            .find(|r| r.rule_id == "nse-futures-closing-band")
    };
    let day = date!(2026 - 12 - 7);
    // A buy far below waits in the book all day, but not in this session.
    let found = hits(24_249, Side::Buy, Some(hm(15, 30)), day).unwrap();
    assert_eq!(found.level, Level::Warn);
    assert_eq!(
        found.values,
        vec![
            ("low", RuleValue::Rupees(Decimal::from(24_250))),
            ("high", RuleValue::Rupees(Decimal::from(25_750))),
            ("to", RuleValue::Parameter("15:45".to_owned())),
        ]
    );
    assert!(hits(25_751, Side::Sell, Some(hm(15, 44)), day).is_some());
    assert!(hits(24_250, Side::Buy, Some(hm(15, 30)), day).is_none());
    assert!(hits(24_249, Side::Buy, Some(hm(15, 29)), day).is_none());
    assert!(hits(24_249, Side::Buy, Some(hm(15, 45)), day).is_none());
    assert!(hits(24_249, Side::Buy, None, day).is_none());
    assert!(hits(24_249, Side::Buy, Some(hm(15, 30)), date!(2026 - 12 - 4)).is_none());
}

/// The day's range on a future comes from its circuit limits.
#[test]
fn nse_futures_warn_outside_the_days_range() {
    let mut facts = OrderFacts::new("NIFTY27JANFUT", "NFO", OrderType::Limit, Side::Buy);
    facts.price = Some(Decimal::from(22_499));
    facts.circuit_low = Some(Decimal::from(22_500));
    facts.circuit_high = Some(Decimal::from(27_500));
    let warned = |facts: &OrderFacts| {
        evaluate(facts, date!(2026 - 12 - 29))
            .unwrap()
            .iter()
            .any(|r| r.rule_id == "nse-futures-operating-range" && r.level == Level::Warn)
    };
    assert!(warned(&facts));
    facts.price = Some(Decimal::from(22_500));
    assert!(!warned(&facts));
}
