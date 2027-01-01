//! Replays the golden vectors recorded from the engine's Practice sandbox
//! (`scripts/record_core_vectors/practice.py`) against
//! `flinttrade_core::practice`.
//!
//! Each sequence starts a book with the recorded policy and runs the
//! recorded steps at the recorded IST times. After every step the answer is
//! put in the shape the sandbox answered in (refusals worded as it worded
//! them, from the refusal's own values) and the whole book (capital, orders,
//! positions, fills and their charges, daily P&L, the funds view) is compared
//! with what the sandbox held.
//!
//! The sandbox kept money in floats and the book keeps it exact, so amounts
//! are compared within a part in 10^12 of their size; the test counts how
//! many differ at all. A step carrying the register entry
//! `practice-exact-money` is one where float rounding changed a decision;
//! there the book must give the recorded `rust` answer, and the sequence is
//! not compared further.

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Product, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::config::LeverageSetting;
use flinttrade_core::practice::{
    ConfigRefusal, FillCharges, ModifyRequest, PlaceRequest, PracticeBook, PracticeConfig,
    PracticePosition, Refusal,
};
use rust_decimal::RoundingStrategy;
use serde_json::{Map, Value, json};
use time::{Date, Time};

const REGISTERS: [&str; 3] = [
    "practice-exact-money",
    "practice-expiry-settlement",
    "practice-stop-at-market",
];
const ANY: &str = "<not compared>";

fn vectors() -> Value {
    serde_json::from_str(include_str!("vectors/practice/sequences.json")).expect("vector file")
}

fn decimal(value: &Value) -> Decimal {
    match value {
        Value::String(text) => text.parse().unwrap_or_else(|_| panic!("decimal {text}")),
        Value::Number(number) => {
            let text = number.to_string();
            text.parse()
                .or_else(|_| Decimal::from_scientific(&text))
                .unwrap_or_else(|_| panic!("decimal {text}"))
        }
        other => panic!("decimal {other}"),
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_else(|| panic!("text {value}"))
}

fn at(seconds: i64) -> IstDateTime {
    IstDateTime::from_unix_millis(seconds * 1000).expect("time")
}

fn seconds(moment: IstDateTime) -> i64 {
    moment.unix_millis() / 1000
}

fn money(value: Decimal) -> Value {
    Value::String(value.normalize().to_string())
}

fn two_places(value: Decimal) -> String {
    let rounded = value.round_dp_with_strategy(2, RoundingStrategy::MidpointNearestEven);
    format!("{rounded:.2}")
}

fn clock(value: &Value) -> Time {
    let parts = value.as_array().expect("clock");
    let part = |index: usize| u8::try_from(parts[index].as_u64().expect("part")).expect("part");
    Time::from_hms(part(0), part(1), 0).expect("clock")
}

fn leverage(value: &Value) -> u32 {
    u32::try_from(value.as_u64().expect("leverage")).expect("leverage")
}

fn config_of(value: &Value) -> PracticeConfig {
    PracticeConfig {
        starting_capital: decimal(&value["starting_capital"]),
        equity_leverage: leverage(&value["equity_leverage"]),
        futures_leverage: leverage(&value["futures_leverage"]),
        option_buy_leverage: leverage(&value["option_buy_leverage"]),
        option_sell_leverage: leverage(&value["option_sell_leverage"]),
        square_off: clock(&value["squareoff_time"]),
        fno_square_off: clock(&value["fno_squareoff_time"]),
        mcx_square_off: clock(&value["mcx_squareoff_time"]),
    }
}

fn hhmm(value: &Value) -> Time {
    let (hour, minute) = text(value).split_once(':').expect("HH:MM");
    Time::from_hms(
        hour.parse().expect("hour"),
        minute.parse().expect("minute"),
        0,
    )
    .expect("time")
}

fn side(value: &Value) -> Side {
    Side::from_code(text(value)).expect("side")
}

fn order_type(value: &Value) -> OrderType {
    let code = text(value).trim().to_uppercase().replace("SLM", "SL-M");
    OrderType::from_code(&code).expect("order type")
}

fn product(value: &Value) -> Product {
    Product::from_code(&text(value).trim().to_uppercase()).expect("product")
}

fn ticks(value: &Value) -> BTreeMap<String, Decimal> {
    value
        .as_object()
        .expect("ticks")
        .iter()
        .map(|(key, price)| (key.clone(), decimal(price)))
        .collect()
}

// ---------------------------------------------------------------------------
// The sandbox's words
// ---------------------------------------------------------------------------

fn rule_results(results: &[flinttrade_core::orders::rules::RuleResult]) -> Value {
    Value::Array(
        results
            .iter()
            .map(|result| json!([result.rule_id, result.level.code()]))
            .collect(),
    )
}

/// The sandbox's refusal dict for a place or modify.
fn refused(refusal: &Refusal, modify: bool) -> Value {
    let message = match refusal {
        Refusal::SymbolRequired => "Symbol is required".to_owned(),
        Refusal::ExchangeRequired => "Exchange is required".to_owned(),
        Refusal::QuantityNotPositive if modify => {
            "Quantity must be a positive whole number".to_owned()
        }
        Refusal::QuantityNotPositive => "Quantity must be > 0".to_owned(),
        Refusal::NoLivePrice => {
            "A market fill needs a positive live price; no LTP was available".to_owned()
        }
        Refusal::LimitPriceNotPositive if modify => "Limit price must be positive".to_owned(),
        Refusal::LimitPriceNotPositive => "A limit price must be positive".to_owned(),
        Refusal::TriggerNotPositive if modify => "Trigger price must be positive".to_owned(),
        Refusal::TriggerNotPositive => "Stop orders need a positive trigger price".to_owned(),
        Refusal::InsufficientCapital { need, available } => format!(
            "Insufficient capital: need {}, available {}",
            two_places(*need),
            two_places(*available)
        ),
        Refusal::InsufficientPosition {
            need,
            held,
            pending,
        } => {
            let detail = if *pending > 0 {
                format!(", with {pending} already pending")
            } else {
                String::new()
            };
            format!("Insufficient position: need {need}, holding {held}{detail}")
        }
        Refusal::NotPending => "Only a pending Practice order can be modified".to_owned(),
        Refusal::InvalidModification => "Invalid modification".to_owned(),
        Refusal::ModifiedQuantityExceedsPosition => {
            "Modified quantity exceeds the uncovered position".to_owned()
        }
        Refusal::ModifiedOrderExceedsCapital => {
            "Modified order exceeds available Practice capital".to_owned()
        }
        Refusal::OrderRules(results) | Refusal::ExitRefused(results) => {
            return json!({
                "order_id": 0,
                "status": "REJECTED",
                "message": ANY,
                "code": "order_rule_blocked",
                "rule_results": rule_results(results),
            });
        }
        Refusal::Unreadable(_) => {
            return json!({
                "order_id": 0,
                "status": "REJECTED",
                "message": ANY,
                "code": "order_rule_blocked",
                "rule_results": [["order-not-readable", "block"]],
            });
        }
        other => panic!("no place wording for {other:?}"),
    };
    json!({"order_id": 0, "status": "REJECTED", "message": message})
}

/// The sandbox's `ValueError` text.
fn error(refusal: &Refusal) -> Value {
    let message = match refusal {
        Refusal::MissingMarks(missing) => {
            format!(
                "Current LTP required before Practice square-off: {}",
                missing.join(", ")
            )
        }
        Refusal::SettlementPriceNotPositive(name) => {
            format!("Settlement price for {name} must be positive")
        }
        Refusal::RemovesMoreThanCapital { amount, current } => format!(
            "Cannot remove {}. Current capital is only {}",
            two_places(*amount),
            two_places(*current)
        ),
        Refusal::BelowCommittedMargin(margin) => format!(
            "Cannot reduce Practice capital below committed margin of {}",
            two_places(*margin)
        ),
        Refusal::Config(ConfigRefusal::StartingCapital) => {
            "starting_capital must be a finite positive number".to_owned()
        }
        Refusal::Config(ConfigRefusal::Leverage(setting)) => {
            format!("{} must be a positive integer", leverage_name(*setting))
        }
        Refusal::PolicyBelowMargin(margin) => format!(
            "Practice policy would reduce capital below committed margin of {}",
            two_places(*margin)
        ),
        other => panic!("no error wording for {other:?}"),
    };
    json!({"error": message})
}

fn leverage_name(setting: LeverageSetting) -> &'static str {
    setting.code()
}

// ---------------------------------------------------------------------------
// Steps
// ---------------------------------------------------------------------------

fn place(book: &mut PracticeBook, args: &Value, now: IstDateTime) -> Value {
    let mut request = PlaceRequest::market(
        text(&args["symbol"]),
        text(&args["exchange"]),
        side(&args["action"]),
        args["quantity"].as_i64().expect("quantity"),
        decimal(&args["price"]),
    );
    if let Some(value) = args.get("product") {
        request.product = product(value);
    }
    if let Some(value) = args.get("order_type") {
        request.order_type = order_type(value);
    }
    if let Some(value) = args.get("trigger_price") {
        request.trigger_price = decimal(value);
    }
    if let Some(value) = args.get("strategy") {
        request.strategy = text(value).to_owned();
    }
    if args.get("price_source").is_some() {
        request.price_source = Some(flinttrade_core::practice::PriceSource::Ltp);
    }
    request.exit_only = args.get("exit_only").and_then(Value::as_bool) == Some(true);
    request.fill_price = args.get("fill_price").map(decimal);
    match book.place(&request, now) {
        Ok(placed) => {
            let order = book.order(placed.order_id).expect("order");
            let complete = placed.status == flinttrade_core::practice::PracticeStatus::Complete;
            let message = if complete {
                format!(
                    "Practice order filled: {} {} {} @ {}",
                    order.side.code(),
                    order.quantity,
                    order.symbol,
                    two_places(placed.price)
                )
            } else {
                format!(
                    "Practice {} order is pending a matching live tick",
                    order.order_type.code()
                )
            };
            let mut out = json!({
                "order_id": placed.order_id,
                "status": placed.status.code(),
                "message": message,
            });
            if !placed.exit_results.is_empty() {
                out["rule_results"] = rule_results(&placed.exit_results);
            }
            if let Some(source) = placed.price_source {
                out["price_source"] = json!(source.code());
                out["price"] = money(placed.price);
            }
            out
        }
        Err(refusal) => refused(&refusal, false),
    }
}

fn modify(book: &mut PracticeBook, args: &Value, now: IstDateTime) -> Value {
    let id = args["order"].as_u64().expect("order");
    let request = ModifyRequest {
        quantity: args
            .get("quantity")
            .map(|value| value.as_i64().expect("quantity")),
        price: args.get("price").map(decimal),
        trigger_price: args.get("trigger_price").map(decimal),
        order_type: args.get("order_type").map(order_type),
    };
    match book.modify(id, &request, now) {
        Ok(()) => {
            json!({"order_id": id, "status": "PENDING", "message": "Practice order modified"})
        }
        Err(refusal) => refused(&refusal, true),
    }
}

fn configure(book: &mut PracticeBook, args: &Value) -> Value {
    let mut config = book.config.clone();
    for (key, value) in args.as_object().expect("changes") {
        match key.as_str() {
            "starting_capital" => config.starting_capital = decimal(value),
            "equity_leverage" => config.equity_leverage = leverage(value),
            "futures_leverage" => config.futures_leverage = leverage(value),
            "option_buy_leverage" => config.option_buy_leverage = leverage(value),
            "option_sell_leverage" => config.option_sell_leverage = leverage(value),
            "squareoff_time" => config.square_off = hhmm(value),
            "fno_squareoff_time" => config.fno_square_off = hhmm(value),
            "mcx_squareoff_time" => config.mcx_square_off = hhmm(value),
            other => panic!("config field {other}"),
        }
    }
    match book.update_config(config) {
        Ok(()) => json!({"starting_capital": money(book.config.starting_capital)}),
        Err(refusal) => error(&refusal),
    }
}

fn seed(book: &mut PracticeBook, args: &Value, now: IstDateTime) -> Value {
    book.positions.push(PracticePosition {
        symbol: text(&args["symbol"]).to_owned(),
        exchange: text(&args["exchange"]).to_owned(),
        product: product(&args["product"]),
        net_qty: args["net_qty"].as_i64().expect("net"),
        avg_price: decimal(&args["avg_price"]),
        buy_qty: 0,
        buy_value: Decimal::ZERO,
        sell_qty: 0,
        sell_value: Decimal::ZERO,
        realised_pnl: Decimal::ZERO,
        unrealised_pnl: Decimal::ZERO,
        price_source: None,
        unit_margin: None,
        last_mark: None,
        updated_at: now,
    });
    book.refresh_used_margin();
    Value::Null
}

fn run(book: &mut PracticeBook, op: &str, args: &Value, now: IstDateTime) -> Value {
    match op {
        "place" => place(book, args, now),
        "tick" => json!(book.process_tick(
            text(&args["exchange"]),
            text(&args["symbol"]),
            decimal(&args["ltp"]),
            now
        )),
        "fills" => json!(book.check_pending_fills(&ticks(&args["ticks"]), now)),
        "cancel" => {
            let id = args["order"].as_u64().expect("order");
            match book.cancel(id, now) {
                Ok(()) => {
                    json!({"order_id": id, "status": "CANCELLED", "message": "Practice order cancelled"})
                }
                Err(_) => json!({
                    "order_id": 0,
                    "status": "REJECTED",
                    "message": "Only a pending Practice order can be cancelled",
                }),
            }
        }
        "cancel_all" => {
            let count = book.cancel_all(now);
            json!({
                "status": "CANCELLED",
                "cancelled_count": count,
                "message": format!("Cancelled {count} pending Practice order(s)"),
            })
        }
        "modify" => modify(book, args, now),
        "square_off" => match book.square_off_all(&ticks(&args["ticks"]), now) {
            Ok(count) => json!(count),
            Err(refusal) => error(&refusal),
        },
        "settle" => {
            let prices = ticks(&args["prices"]);
            let today = Date::parse(
                text(&args["today"]),
                time::macros::format_description!("[year]-[month]-[day]"),
            )
            .expect("date");
            // The sandbox priced an underlying, whatever the expiry.
            let priced = |name: &str| prices.get(name).copied();
            let prices = book
                .expired(today)
                .into_iter()
                .filter_map(|due| priced(&due.underlying).map(|price| (due, price)))
                .collect();
            match book.settle_expired(&prices, today, now) {
                Ok(outcome) => json!({
                    "settled": outcome.settled.iter().map(|settled| json!({
                        "symbol": settled.symbol,
                        "exchange": settled.exchange,
                        "product": settled.product.code(),
                        "quantity": settled.quantity,
                        "expiry_date": settled.expiry.to_string(),
                        "settlement_price": money(settled.settlement_price),
                        "value": money(settled.value),
                    })).collect::<Vec<_>>(),
                    "needs_price": outcome.needs_price,
                }),
                Err(refusal) => error(&refusal),
            }
        }
        "adjust" => match book.adjust_capital(decimal(&args["amount"])) {
            Ok(current) => json!({"current": money(current)}),
            Err(refusal) => error(&refusal),
        },
        "configure" => configure(book, args),
        "seed" => seed(book, args, now),
        "next_day" => Value::Null,
        other => panic!("op {other}"),
    }
}

// ---------------------------------------------------------------------------
// The book as the sandbox held it
// ---------------------------------------------------------------------------

fn optional_money(value: Option<Decimal>) -> Value {
    value.map_or(Value::Null, money)
}

fn state(book: &PracticeBook) -> Value {
    let orders: Vec<Value> = book
        .orders
        .iter()
        .map(|order| {
            json!({
                "id": order.id,
                "symbol": order.symbol,
                "exchange": order.exchange,
                "action": order.side.code(),
                "quantity": order.quantity,
                "price": money(order.price),
                "trigger_price": money(order.trigger_price),
                "stop_triggered": order.stop_triggered,
                "order_type": order.order_type.code(),
                "product": order.product.code(),
                "strategy": order.strategy,
                "status": order.status.code(),
                "filled_qty": order.filled_qty,
                "fill_price": optional_money(order.fill_price),
                "fill_time": order.fill_time.map(seconds),
                "price_source": order.price_source.map(|source| source.code()),
                "created_at": seconds(order.created_at),
                "updated_at": seconds(order.updated_at),
            })
        })
        .collect();
    let mut positions: Vec<&PracticePosition> = book.positions.iter().collect();
    positions.sort_by(|a, b| {
        (&a.exchange, &a.symbol, a.product.code()).cmp(&(&b.exchange, &b.symbol, b.product.code()))
    });
    let positions: Vec<Value> = positions
        .into_iter()
        .map(|position| {
            json!({
                "symbol": position.symbol,
                "exchange": position.exchange,
                "product": position.product.code(),
                "net_qty": position.net_qty,
                "avg_price": money(position.avg_price),
                "buy_qty": position.buy_qty,
                "buy_value": money(position.buy_value),
                "sell_qty": position.sell_qty,
                "sell_value": money(position.sell_value),
                "realised_pnl": money(position.realised_pnl),
                "unrealised_pnl": money(position.unrealised_pnl),
                "price_source": position.price_source.map(|source| source.code()),
                "updated_at": seconds(position.updated_at),
            })
        })
        .collect();
    let trades: Vec<Value> = book
        .trades
        .iter()
        .map(|trade| {
            let charges = match &trade.charges {
                FillCharges::Estimated(breakdown) => json!({
                    "stt": money(breakdown.stt),
                    "exchange_charges": money(breakdown.exchange_charges),
                    "exchange_label": format!("{} transaction", breakdown.exchange.code()),
                    "sebi_fee": money(breakdown.sebi_fee),
                    "stamp_duty": money(breakdown.stamp_duty),
                    "gst": money(breakdown.gst),
                    "total": money(breakdown.total),
                }),
                FillCharges::Unavailable(code) => json!({"unavailable": code}),
                FillCharges::NotEstimated => Value::Null,
                FillCharges::Recorded(total) => json!({"total": money(*total)}),
            };
            json!({
                "id": trade.id,
                "order_id": trade.order_id,
                "symbol": trade.symbol,
                "exchange": trade.exchange,
                "action": trade.side.code(),
                "quantity": trade.quantity,
                "price": money(trade.price),
                "product": trade.product.code(),
                "strategy": trade.strategy,
                "price_source": trade.price_source.map(|source| source.code()),
                "traded_at": seconds(trade.traded_at),
                "charges_total": money(trade.charges.total()),
                "charges": charges,
            })
        })
        .collect();
    let pnl: Vec<Value> = book
        .daily
        .iter()
        .map(|day| {
            json!({
                "date": day.session_date.to_string(),
                "realised": money(day.realised),
                "unrealised": money(day.unrealised),
                "gross": money(day.gross),
                "charges": money(day.charges),
                "net": money(day.net),
                "total_trades": day.total_trades,
                "high_water_mark": money(day.high_water_mark),
                "max_drawdown": money(day.max_drawdown),
                "updated_at": seconds(day.updated_at),
            })
        })
        .collect();
    let view = book.capital_view();
    let totals = book.pnl();
    json!({
        "capital": {
            "initial": money(book.capital.initial),
            "current": money(book.capital.current),
            "used_margin": money(book.capital.used_margin),
        },
        "orders": orders,
        "positions": positions,
        "trades": trades,
        "pnl": pnl,
        "views": {
            "available": money(view.available),
            "ledger": money(book.ledger_balance()),
            "charges": money(view.estimated_charges),
            "realised": money(totals.realised),
            "unrealised": money(totals.unrealised),
            "net": money(totals.net),
        },
    })
}

// ---------------------------------------------------------------------------
// Comparison
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Tally {
    values: usize,
    float_noise: usize,
}

fn amounts(python: &str, rust: &str) -> Option<(Decimal, Decimal)> {
    Some((python.parse().ok()?, rust.parse().ok()?))
}

fn compare(python: &Value, rust: &Value, path: &str, tally: &mut Tally) {
    tally.values += 1;
    match (python, rust) {
        (_, Value::String(any)) if any == ANY => {}
        (Value::String(p), Value::String(r)) => match amounts(p, r) {
            Some((p, r)) => {
                if p != r {
                    let gap = (p - r).abs();
                    let allowed = p.abs().max(Decimal::ONE) * Decimal::new(1, 12);
                    assert!(gap <= allowed, "{path}: python {p}, rust {r}");
                    tally.float_noise += 1;
                }
            }
            None => assert_eq!(p, r, "{path}"),
        },
        (Value::Object(p), Value::Object(r)) => {
            let keys = |map: &Map<String, Value>| map.keys().cloned().collect::<Vec<_>>();
            let (mut pk, mut rk) = (keys(p), keys(r));
            pk.sort();
            rk.sort();
            assert_eq!(pk, rk, "{path}: keys");
            for (key, value) in p {
                compare(value, &r[key], &format!("{path}.{key}"), tally);
            }
        }
        (Value::Array(p), Value::Array(r)) => {
            assert_eq!(
                p.len(),
                r.len(),
                "{path}: length\npython {python}\nrust {rust}"
            );
            for (index, (pv, rv)) in p.iter().zip(r).enumerate() {
                compare(pv, rv, &format!("{path}[{index}]"), tally);
            }
        }
        _ => assert_eq!(python, rust, "{path}"),
    }
}

#[test]
fn practice_book_matches_the_sandbox() {
    let data = vectors();
    let sequences = data.as_array().expect("sequences");
    let mut tally = Tally::default();
    let mut steps = 0;
    let mut registered = 0;
    for sequence in sequences {
        let name = text(&sequence["name"]);
        let mut book = PracticeBook::new(config_of(&sequence["config"])).expect("config");
        for (index, step) in sequence["steps"]
            .as_array()
            .expect("steps")
            .iter()
            .enumerate()
        {
            steps += 1;
            let now = at(step["at"].as_i64().expect("at"));
            let op = text(&step["op"]);
            let answer = run(&mut book, op, &step["args"], now);
            let path = format!("{name} #{index} {op}");
            if let Some(expected) = step.get("rust") {
                assert!(REGISTERS.contains(&text(&step["register"])));
                registered += 1;
                // An object names only the fields the exact answer changes.
                match expected.as_object() {
                    Some(fields) => {
                        for (key, value) in fields {
                            compare(
                                value,
                                &answer[key],
                                &format!("{path} (rust) {key}"),
                                &mut tally,
                            );
                        }
                    }
                    None => compare(expected, &answer, &format!("{path} (rust)"), &mut tally),
                }
                break;
            }
            compare(
                &step["python"]["result"],
                &answer,
                &format!("{path} result"),
                &mut tally,
            );
            compare(
                &step["python"]["state"],
                &state(&book),
                &format!("{path} state"),
                &mut tally,
            );
        }
    }
    assert_eq!(sequences.len(), 25);
    assert_eq!(steps, 175);
    assert_eq!(registered, 4);
    eprintln!(
        "{} values compared, {} amounts differ in float noise",
        tally.values, tally.float_noise
    );
    assert!(tally.values > 15_000, "{} values", tally.values);
    // Float noise only: the averages and sums that floats round.
    assert_eq!(tally.float_noise, 189, "amounts that differ in float noise");
}
