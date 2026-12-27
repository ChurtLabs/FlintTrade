//! The exchange's own price rules, stated as the exchange publishes them:
//! the stop-loss limit gap and the limit price range on NSE futures and
//! options, with what each side of an order is checked against.

use flinttrade_core::codes::{OrderType, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::rules::{
    Level, OrderFacts, blocking, evaluate, rule_by_id, stop_loss_limit_price,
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
