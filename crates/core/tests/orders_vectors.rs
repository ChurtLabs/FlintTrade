//! Replays the golden vectors recorded from the Python order maths (by a
//! recorder since deleted with those Python copies) against
//! `flinttrade_core::orders`. The vectors stay as the record of what the
//! Python answered.
//!
//! Every vector must match, except the inputs where the Rust fails closed and
//! the Python falls back; those are listed here by name and in the
//! known-failures register in docs/RUST.md.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Side};
use flinttrade_core::orders::charges::{
    self, ChargeBreakdown, ChargeExchange, Segment, calculate_leg, classify_fill,
    estimate_practice_fill,
};
use flinttrade_core::orders::expiry::{
    contract_expiry_date, last_weekday_of_month, previous_trading_day, weekday_from_monday,
};
use flinttrade_core::orders::freeze::{
    ContractUnderlying, QuantityRefusal, admit_quantity, contract_underlying,
    max_placeable_quantity, resolve_freeze_quantity, slice_order_quantities,
};
use flinttrade_core::orders::rules::{
    self, InstrumentKind, MarketBand, OrderFacts, PriceBand, RuleResult, RuleValue, StopLimitGap,
};
use flinttrade_core::orders::status::OrderStatus;
use flinttrade_core::orders::{OrderError, lots};
use serde_json::Value;
use time::{Date, Month};

fn load(json: &str) -> Value {
    serde_json::from_str(json).expect("vector file")
}

fn s(value: &Value) -> &str {
    value.as_str().unwrap_or_else(|| panic!("string: {value}"))
}

fn d(value: &Value) -> Decimal {
    s(value)
        .parse()
        .unwrap_or_else(|_| panic!("decimal: {value}"))
}

fn od(value: &Value) -> Option<Decimal> {
    (!value.is_null()).then(|| d(value))
}

fn date(value: &Value) -> Date {
    let format = time::macros::format_description!("[year]-[month]-[day]");
    Date::parse(s(value), &format).expect("date")
}

fn side(value: &Value) -> Side {
    Side::from_code(&s(value).to_uppercase()).expect("side")
}

fn list<'a>(file: &'a Value, key: &str) -> &'a Vec<Value> {
    file[key].as_array().unwrap_or_else(|| panic!("list {key}"))
}

// ---------------------------------------------------------------------------
// Rules
// ---------------------------------------------------------------------------

const RULES: &str = include_str!("vectors/orders/rules.json");

/// Rupees the way the ticket shows them: no trailing .00, else two places.
fn money(value: Decimal) -> String {
    let rounded =
        value.round_dp_with_strategy(2, rust_decimal::RoundingStrategy::MidpointAwayFromZero);
    if rounded.fract().is_zero() {
        rounded.trunc().normalize().to_string()
    } else {
        let mut two = rounded;
        two.rescale(2);
        two.to_string()
    }
}

fn band(band: MarketBand) -> String {
    match band {
        MarketBand::Rupees(amount) => format!("\u{20b9}{amount}"),
        MarketBand::Percent(amount) => format!("{amount}%"),
    }
}

/// The UI's fill of a result, as the Python does it today.
fn render(result: &RuleResult, broker_name: &str) -> Value {
    let name = if broker_name.is_empty() {
        "Broker"
    } else {
        broker_name
    };
    let mut message = result.message.to_owned();
    for (key, value) in &result.values {
        let text = match value {
            RuleValue::Rupees(amount) => money(*amount),
            RuleValue::Quantity(quantity) => quantity.to_string(),
            RuleValue::Band(value) => band(*value),
            RuleValue::Parameter(text) => text.clone(),
        };
        message = message.replace(&format!("{{{key}}}"), &text);
    }
    serde_json::json!({
        "level": result.level.code(),
        "source": result.source.replace("{broker_name}", name),
        "rule_id": result.rule_id,
        "message": message,
    })
}

fn facts(raw: &Value) -> OrderFacts {
    let mut facts = OrderFacts::new(
        s(&raw["symbol"]),
        s(&raw["exchange"]),
        OrderType::from_code(s(&raw["order_type"])).expect("order type"),
        side(&raw["action"]),
    );
    facts.price = od(&raw["price"]);
    facts.trigger_price = od(&raw["trigger_price"]);
    facts.last_price = od(&raw["last_price"]);
    facts.broker = s(&raw["broker"]).to_owned();
    facts.expiry_day = raw["expiry_day"].as_bool();
    facts.has_stop_loss_or_target = raw["has_stop_loss_or_target"].as_bool().expect("bool");
    facts.instrument = raw["instrument"]
        .as_str()
        .map(|kind| InstrumentKind::from_code(kind).expect("kind"));
    facts.product = s(&raw["product"]).to_owned();
    facts.traded_today = raw["traded_today"].as_bool();
    facts.at_minutes = raw["at_minutes"]
        .as_u64()
        .map(|m| u32::try_from(m).expect("minutes"));
    facts.circuit_low = od(&raw["circuit_low"]);
    facts.circuit_high = od(&raw["circuit_high"]);
    facts.quantity = raw["quantity"].as_i64();
    facts.exit_only = raw["exit_only"].as_bool().expect("bool");
    facts.open_quantity = raw["open_quantity"].as_i64();
    facts
}

fn replay_cases(cases: &[Value]) -> usize {
    for case in cases {
        let results = rules::evaluate(&facts(&case["facts"]), date(&case["on"]))
            .unwrap_or_else(|error| panic!("{}: {error}", s(&case["name"])));
        let broker_name = s(&case["facts"]["broker_name"]);
        let rendered: Vec<Value> = results.iter().map(|r| render(r, broker_name)).collect();
        assert_eq!(
            Value::Array(rendered),
            case["expected"],
            "case {}",
            s(&case["name"])
        );
    }
    cases.len()
}

#[test]
fn the_37_fixture_cases_match() {
    let file = load(RULES);
    assert_eq!(replay_cases(list(&file, "cases")), 37);
}

#[test]
fn the_rule_grid_matches() {
    let file = load(RULES);
    assert!(replay_cases(list(&file, "extra_cases")) > 800);
}

#[test]
fn stop_loss_limit_prices_match() {
    let file = load(RULES);
    for case in list(&file, "stop_loss_limits") {
        let limit = rules::stop_loss_limit_price(
            s(&case["symbol"]),
            s(&case["exchange"]),
            side(&case["exit_action"]),
            d(&case["trigger"]),
            case["broker"].as_str().unwrap_or("all"),
            case["product"].as_str().unwrap_or(""),
            d(&case["tick"]),
            date(&case["on"]),
        )
        .expect("limit");
        assert_eq!(limit.to_string(), s(&case["limit"]), "{case}");
    }
}

#[test]
fn bands_gaps_and_caps_match() {
    let file = load(RULES);
    for case in list(&file, "price_bands") {
        let band = PriceBand {
            band_pct: d(&case["band_pct"]),
            min_band_inr: d(&case["min_band_inr"]),
        };
        let (low, high) = rules::price_band(d(&case["reference"]), &band).expect("band");
        assert_eq!(
            (low.to_string(), high.to_string()),
            (s(&case["low"]).to_owned(), s(&case["high"]).to_owned()),
            "{case}"
        );
    }
    for case in list(&file, "stop_limit_gaps") {
        let gap = StopLimitGap {
            max_gap_pct: d(&case["max_gap_pct"]),
            min_gap_inr: d(&case["min_gap_inr"]),
            flat_gap_up_to_trigger_inr: d(&case["flat_gap_up_to_trigger_inr"]),
        };
        let found = rules::max_stop_limit_gap(d(&case["trigger"]), &gap).expect("gap");
        assert_eq!(found.to_string(), s(&case["gap"]), "{case}");
    }
    for case in list(&file, "market_price_caps") {
        let cap =
            rules::market_price_cap(d(&case["reference"]), side(&case["action"])).expect("cap");
        assert_eq!(cap.to_string(), s(&case["cap"]), "{case}");
    }
    let kotak = rules::rule_by_id("kotak-market-price-protection").expect("row");
    for case in list(&file, "market_bands") {
        let found = rules::market_band(
            kotak,
            d(&case["reference"]),
            case["option"].as_bool().expect("bool"),
        )
        .expect("tiers")
        .map_or_else(String::new, band);
        assert_eq!(found, s(&case["label"]), "{case}");
    }
}

/// Spellings where the Python guesses and the Rust refuses.
const FAIL_CLOSED_CLASSIFY: &[(&str, &str, &str)] = &[
    ("RELIANCE", "NFO", "unknown_instrument"),
    ("", "NFO", "unknown_instrument"),
    ("NIFTY", "NSE_INDEX", "quote_only"),
];

#[test]
fn contract_classification_matches() {
    let file = load(RULES);
    for case in list(&file, "classify") {
        let (symbol, exchange) = (s(&case["symbol"]), s(&case["exchange"]));
        assert_eq!(
            rules::underlying_of(symbol),
            s(&case["underlying"]),
            "{case}"
        );
        assert_eq!(
            rules::contract_expiry(symbol).map(|day| day.to_string()),
            case["contract_expiry"].as_str().map(str::to_owned),
            "{case}"
        );
        let refused = FAIL_CLOSED_CLASSIFY
            .iter()
            .find(|(sym, exch, _)| *sym == symbol && *exch == exchange);
        match refused {
            Some((_, _, code)) => {
                let error = rules::instrument_kind(symbol, exchange).expect_err("fails closed");
                assert_eq!(error.code(), *code, "{case}");
            }
            None => {
                assert_eq!(
                    rules::exchange_family(exchange).expect("family").code(),
                    s(&case["family"]),
                    "{case}"
                );
                assert_eq!(
                    rules::instrument_kind(symbol, exchange)
                        .expect("kind")
                        .code(),
                    s(&case["kind"]),
                    "{case}"
                );
            }
        }
    }
}

#[test]
fn order_types_and_exits_match() {
    let file = load(RULES);
    for case in list(&file, "order_types") {
        let python = s(&case["normalised"]);
        match rules::normalise_order_type(s(&case["raw"])) {
            Ok(code) => assert_eq!(code.code(), python, "{case}"),
            // Python passes an unknown spelling through; Rust refuses it.
            Err(OrderError::UnknownOrderType(_)) => {
                assert!(OrderType::from_code(python).is_err(), "{case}")
            }
            Err(other) => panic!("{case}: {other}"),
        }
    }
    for case in list(&file, "exit_open_quantities") {
        let net = case["net_quantity"].as_i64().expect("net");
        let found = Side::from_code(&s(&case["action"]).to_uppercase())
            .map_or(0, |action| rules::exit_open_quantity(net, action));
        assert_eq!(
            found,
            case["open_quantity"].as_i64().expect("open"),
            "{case}"
        );
    }
}

// ---------------------------------------------------------------------------
// Charges
// ---------------------------------------------------------------------------

const CHARGES: &str = include_str!("vectors/orders/charges.json");

fn breakdown(found: &ChargeBreakdown) -> Value {
    serde_json::json!({
        "stt": found.stt.to_string(),
        "exchange_charges": found.exchange_charges.to_string(),
        "exchange_label": format!("{} transaction", found.exchange.code()),
        "sebi_fee": found.sebi_fee.to_string(),
        "stamp_duty": found.stamp_duty.to_string(),
        "gst": found.gst.to_string(),
        "brokerage": found.brokerage.to_string(),
        "total": found.total.to_string(),
    })
}

#[test]
fn charge_legs_match() {
    let file = load(CHARGES);
    let legs = list(&file, "legs");
    assert!(legs.len() > 800);
    for case in legs {
        let found = calculate_leg(
            ChargeExchange::from_code(s(&case["exchange"])).expect("exchange"),
            Segment::from_code(s(&case["segment"])).expect("segment"),
            d(&case["trade_value"]),
            if case["is_buy"].as_bool().expect("bool") {
                Side::Buy
            } else {
                Side::Sell
            },
            date(&case["on"]),
            d(&case["brokerage"]),
            case["contracts"].as_u64().expect("contracts"),
        )
        .unwrap_or_else(|error| panic!("{case}: {error}"));
        assert_eq!(breakdown(&found), case["expected"], "{case}");
    }
}

/// Exchanges and spellings where the Python falls back to NSE's rates or
/// equity futures, and the Rust refuses.
const FAIL_CLOSED_CHARGES: &[(&str, &str, &str)] = &[
    ("USDINR26DECFUT", "CDS", "unknown_exchange"),
    ("NIFTY25NOV2624000CE", "XYZ", "unknown_exchange"),
    ("RELIANCE", "NSE_INDEX", "quote_only"),
    ("GOLD", "MCX", "unknown_instrument"),
    ("NIFTY", "NFO", "unknown_instrument"),
];

fn charges_refusal(symbol: &str, exchange: &str) -> Option<&'static str> {
    FAIL_CLOSED_CHARGES
        .iter()
        .find(|(sym, exch, _)| *sym == symbol && *exch == exchange)
        .map(|(_, _, code)| *code)
}

#[test]
fn fill_classification_and_practice_fills_match() {
    let file = load(CHARGES);
    for case in list(&file, "classify") {
        let (symbol, exchange) = (s(&case["symbol"]), s(&case["exchange"]));
        let found = classify_fill(symbol, exchange, s(&case["product"]));
        match charges_refusal(symbol, exchange) {
            Some(code) => assert_eq!(found.expect_err("fails closed").code(), code, "{case}"),
            None => {
                let (rate_exchange, segment) =
                    found.unwrap_or_else(|error| panic!("{case}: {error}"));
                assert_eq!(
                    (rate_exchange.code(), segment.code()),
                    (s(&case["rate_exchange"]), s(&case["segment"])),
                    "{case}"
                );
            }
        }
    }
    for case in list(&file, "practice_fills") {
        let (symbol, exchange) = (s(&case["symbol"]), s(&case["exchange"]));
        let found = estimate_practice_fill(
            symbol,
            exchange,
            s(&case["product"]),
            side(&case["action"]),
            case["quantity"].as_u64().expect("quantity"),
            d(&case["price"]),
            date(&case["on"]),
        );
        match charges_refusal(symbol, exchange) {
            Some(code) => assert_eq!(found.expect_err("fails closed").code(), code, "{case}"),
            None => assert_eq!(
                breakdown(&found.unwrap_or_else(|error| panic!("{case}: {error}"))),
                case["expected"],
                "{case}"
            ),
        }
    }
}

#[test]
fn exercise_stt_and_break_even_match() {
    let file = load(CHARGES);
    for case in list(&file, "exercise_stt") {
        let found = charges::option_exercise_stt(
            ChargeExchange::Any,
            Segment::from_code(s(&case["segment"])).expect("segment"),
            d(&case["settlement_value"]),
            date(&case["on"]),
        )
        .expect("stt");
        assert_eq!(found.to_string(), s(&case["stt"]), "{case}");
    }
    for case in list(&file, "break_even") {
        let found = charges::break_even_points(
            d(&case["statutory_round_trip"]),
            d(&case["spread"]),
            d(&case["brokerage"]),
            case["lot_size"].as_u64().expect("lot"),
        )
        .expect("points");
        // Python divides to 28 significant digits; compare to 20 places.
        let expected = d(&case["points"]);
        let places = |value: Decimal| value.round_dp(20).normalize();
        assert_eq!(places(found), places(expected), "{case}");
    }
}

// ---------------------------------------------------------------------------
// Freeze and lots
// ---------------------------------------------------------------------------

const FREEZE: &str = include_str!("vectors/orders/freeze.json");
const LOTS: &str = include_str!("vectors/orders/lots.json");

fn ou(value: &Value) -> Option<u64> {
    value.as_u64()
}

#[test]
fn freeze_limits_and_placeable_caps_match() {
    let file = load(FREEZE);
    for case in list(&file, "resolve") {
        let found = resolve_freeze_quantity(s(&case["symbol"]), ou(&case["broker_freeze_qty"]))
            .expect("table");
        assert_eq!(found, ou(&case["freeze"]), "{case}");
    }
    for case in list(&file, "placeable") {
        let found = max_placeable_quantity(
            s(&case["symbol"]),
            ou(&case["lot_size"]),
            ou(&case["broker_freeze_qty"]),
        )
        .expect("table");
        assert_eq!(found, ou(&case["placeable"]), "{case}");
    }
}

#[test]
fn freeze_slices_match() {
    let file = load(FREEZE);
    for case in list(&file, "slices") {
        let found = slice_order_quantities(
            s(&case["symbol"]),
            case["quantity"].as_u64().expect("quantity"),
            ou(&case["lot_size"]),
            ou(&case["broker_freeze_qty"]),
        );
        let python: Vec<u64> = case["slices"]
            .as_array()
            .expect("slices")
            .iter()
            .map(|v| v.as_u64().expect("slice"))
            .collect();
        // Python answers [] for anything it cannot slice; Rust says why.
        assert_eq!(found.unwrap_or_default(), python, "{case}");
    }
}

#[test]
fn quantity_admission_matches_or_fails_closed() {
    let file = load(FREEZE);
    for case in list(&file, "admission") {
        let found = admit_quantity(
            s(&case["symbol"]),
            case["quantity"].as_u64().expect("quantity"),
            ou(&case["lot_size"]),
            ou(&case["broker_freeze_qty"]),
        );
        let value = ou(&case["value"]);
        match (s(&case["outcome"]), found) {
            ("over_max", Err(QuantityRefusal::OverMax { cap })) => {
                assert_eq!(Some(cap), value, "{case}")
            }
            ("lot_multiple", Err(QuantityRefusal::NotLotMultiple { lot })) => {
                assert_eq!(Some(lot), value, "{case}")
            }
            ("allow", Ok(())) => {}
            // Where the Python lets the order through without knowing the
            // quantity is valid, the Rust refuses (register: freeze admission).
            ("allow", Err(QuantityRefusal::NotPositive | QuantityRefusal::LotUnknown)) => {}
            // An unknown freeze refuses everything but stock F&O, which
            // passes as in the Python until NSE's freeze file is loaded daily.
            ("allow", Err(QuantityRefusal::FreezeUnknown)) => assert_ne!(
                contract_underlying(s(&case["symbol"])),
                Ok(ContractUnderlying::Stock),
                "{case}"
            ),
            (outcome, other) => panic!("{case}: python {outcome}, rust {other:?}"),
        }
    }
}

#[test]
fn the_static_lot_table_matches() {
    let file = load(LOTS);
    for case in list(&file, "lookups") {
        let found = lots::fallback_lot_size(s(&case["symbol"])).expect("table");
        assert_eq!(found, ou(&case["lot_size"]), "{case}");
    }
}

// ---------------------------------------------------------------------------
// Expiry and status
// ---------------------------------------------------------------------------

const EXPIRY: &str = include_str!("vectors/orders/expiry.json");
const STATUS: &str = include_str!("vectors/orders/status.json");

#[test]
fn expiry_dates_match() {
    let file = load(EXPIRY);
    for case in list(&file, "contract_expiry") {
        let found = contract_expiry_date(s(&case["expiry"]), s(&case["exchange"])).expect("table");
        assert_eq!(
            found.map(|day| day.to_string()),
            case["date"].as_str().map(str::to_owned),
            "{case}"
        );
    }
    for case in list(&file, "last_weekday") {
        let month =
            Month::try_from(u8::try_from(case["month"].as_u64().expect("month")).expect("u8"))
                .expect("month");
        let weekday = weekday_from_monday(
            u8::try_from(case["weekday"].as_u64().expect("weekday")).expect("u8"),
        )
        .expect("weekday");
        let year = i32::try_from(case["year"].as_i64().expect("year")).expect("i32");
        let found = last_weekday_of_month(year, month, weekday).expect("date");
        assert_eq!(found, date(&case["date"]), "{case}");
    }
    for case in list(&file, "previous_trading_day") {
        let holidays: Vec<Date> = case["holidays"]
            .as_array()
            .expect("holidays")
            .iter()
            .map(date)
            .collect();
        assert_eq!(
            previous_trading_day(date(&case["day"]), &holidays),
            Some(date(&case["previous"])),
            "{case}"
        );
    }
    let weekdays = flinttrade_core::orders::expiry::expiry_weekdays().expect("table");
    let python = file["weekdays"].as_object().expect("weekdays");
    assert_eq!(weekdays.len(), python.len());
    for (exchange, day) in python {
        let day = u8::try_from(day.as_u64().expect("day")).expect("u8");
        assert_eq!(
            weekdays.get(exchange).copied(),
            weekday_from_monday(day),
            "{exchange}"
        );
    }
}

#[test]
fn order_statuses_match() {
    let file = load(STATUS);
    let cases = list(&file, "cases");
    assert!(cases.len() > 300);
    for case in cases {
        let found = OrderStatus::from_broker(
            s(&case["raw"]),
            case["quantity"].as_i64().expect("quantity"),
            case["filled_quantity"].as_i64().expect("filled"),
        );
        assert_eq!(found.code(), s(&case["status"]), "{case}");
    }
}
