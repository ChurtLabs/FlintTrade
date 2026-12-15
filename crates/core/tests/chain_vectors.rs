//! Replays the option-chain analytics vectors in `tests/vectors/chain/`.
//!
//! Each case holds the screener's Python answer, recorded by
//! `scripts/record_core_vectors/chain.py` at the commit before the cut-over,
//! normalised to the layout the Rust port answers in. Where Rust differs on
//! purpose the case also holds `rust` and the `register` row in docs/RUST.md,
//! and that is what is checked. Numbers compare exactly: a float must have
//! the same bits, a whole number the same value.

use std::path::Path;

use flinttrade_core::options::OptionKind;
use flinttrade_core::options::RiskFreeRate;
use flinttrade_core::options::chain::analytics::{self, Direction, OiRow};
use flinttrade_core::options::chain::basis::{self, CashFutureRow, CrossRow};
use flinttrade_core::options::chain::gamma;
use flinttrade_core::options::chain::portfolio::{self, PcrPosition, PositionIn};
use flinttrade_core::options::chain::positioning;
use flinttrade_core::options::chain::smile;
use flinttrade_core::options::chain::straddle::{
    self, ButterflyLegs, CondorLegs, CurveLeg, StraddleCandle,
};
use flinttrade_core::options::chain::{ChainError, ChainRow};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

fn cases(name: &str) -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors/chain")
        .join(name);
    let all: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("read vectors"))
        .expect("parse");
    all["cases"].as_array().expect("cases").clone()
}

/// A float from vector JSON, where `{"$f": "nan"}` stands for what JSON
/// cannot hold.
fn float(value: &Value) -> f64 {
    match value {
        Value::Object(map) => match map["$f"].as_str() {
            Some("nan") => f64::NAN,
            Some("inf") => f64::INFINITY,
            Some("-inf") => f64::NEG_INFINITY,
            other => panic!("bad float tag {other:?}"),
        },
        _ => value
            .as_f64()
            .unwrap_or_else(|| panic!("not a number: {value}")),
    }
}

fn floats(value: &Value) -> Vec<f64> {
    value.as_array().expect("list").iter().map(float).collect()
}

fn arg<T: DeserializeOwned>(case: &Value, key: &str) -> T {
    serde_json::from_value(case["args"][key].clone()).unwrap_or_else(|e| panic!("{key}: {e}"))
}

fn json<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("serialise")
}

/// Whether two vector values are the same: floats by bits (NaN equal to
/// NaN), a float and a whole number by value, the rest structurally.
fn same(want: &Value, got: &Value) -> bool {
    match (want, got) {
        (Value::Number(a), Value::Number(b)) => {
            if a.is_f64() && b.is_f64() {
                let (x, y) = (
                    a.as_f64().unwrap_or_default(),
                    b.as_f64().unwrap_or_default(),
                );
                x.to_bits() == y.to_bits()
            } else if a.is_f64() || b.is_f64() {
                a.as_f64() == b.as_f64()
            } else {
                a == b
            }
        }
        (Value::Object(a), Value::Number(_)) if a.contains_key("$f") => {
            float(want).is_nan() && float(got).is_nan()
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same(x, y))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|w| same(v, w)))
        }
        _ => want == got,
    }
}

/// What the case expects: Rust's answer where it differs on purpose.
fn expected(case: &Value) -> &Value {
    if case.get("rust").is_some() {
        assert!(
            case["register"].is_string(),
            "a rust answer needs its register row"
        );
        &case["rust"]
    } else {
        &case["python"]
    }
}

fn is_error(case: &Value) -> bool {
    expected(case).get("error").is_some()
}

fn message(case: &Value) -> &str {
    expected(case)["message"].as_str().expect("message")
}

fn check(case: &Value, got: &Value) {
    let want = expected(case);
    assert!(
        same(want, got),
        "{} {}\n want {want}\n  got {got}",
        case["fn"],
        serde_json::to_string(&case["args"])
            .unwrap_or_default()
            .chars()
            .take(400)
            .collect::<String>()
    );
}

fn rows(case: &Value, key: &str) -> Vec<ChainRow> {
    arg(case, key)
}

#[test]
fn positioning_matches_python() {
    let mut seen = 0;
    for case in cases("positioning.json") {
        let got = match case["fn"].as_str().expect("fn") {
            "pcr" => json(&positioning::pcr(&rows(&case, "rows")).expect("fits")),
            "oi_change" => json(
                &positioning::oi_change(&rows(&case, "current"), &rows(&case, "previous"))
                    .expect("fits"),
            ),
            "support_resistance" => json(&positioning::support_resistance(&rows(&case, "rows"))),
            "oi_spurt" => json(
                &positioning::oi_spurt(
                    &rows(&case, "current"),
                    &rows(&case, "previous"),
                    arg(&case, "threshold"),
                )
                .expect("fits"),
            ),
            "top_oi_strikes" => json(&positioning::top_oi_strikes(
                &rows(&case, "rows"),
                arg(&case, "n"),
            )),
            "oi_profile" => {
                let previous: Option<Vec<ChainRow>> = arg(&case, "previous");
                json(
                    &positioning::oi_profile(&rows(&case, "current"), previous.as_deref())
                        .expect("fits"),
                )
            }
            other => panic!("unknown fn {other}"),
        };
        check(&case, &got);
        seen += 1;
    }
    assert_eq!(seen, 139);
}

#[test]
fn analytics_match_python() {
    let mut seen = 0;
    for case in cases("analytics.json") {
        let chain: Vec<OiRow> = if case["args"].get("rows").is_some() {
            arg(&case, "rows")
        } else {
            Vec::new()
        };
        match case["fn"].as_str().expect("fn") {
            "oi_heatmap" => {
                let spot: Option<f64> = arg(&case, "spot");
                let map =
                    analytics::oi_heatmap(&chain, arg(&case, "n_strikes"), spot).expect("fits");
                if is_error(&case) {
                    // The screener's model refuses a percentage outside 0 to 100.
                    assert!(!map.percentages_in_range(), "{}", case["args"]);
                } else {
                    assert!(map.percentages_in_range());
                    check(&case, &json(&map));
                }
            }
            "oi_change_analysis" => {
                let price: String = arg(&case, "price_change");
                let got = analytics::oi_change_analysis(&chain, Direction::from_code(&price).ok());
                check(&case, &json(&got));
            }
            "support_resistance_levels" => {
                check(&case, &json(&analytics::support_resistance_levels(&chain)))
            }
            "unusual_oi" => check(
                &case,
                &json(&analytics::unusual_oi(&chain, arg(&case, "threshold"))),
            ),
            "oi_trend" => {
                let history: Vec<Vec<OiRow>> = arg(&case, "history");
                check(
                    &case,
                    &json(&analytics::oi_trend(&history, arg(&case, "n_sessions")).expect("fits")),
                );
            }
            other => panic!("unknown fn {other}"),
        }
        seen += 1;
    }
    assert_eq!(seen, 194);
}

#[test]
fn smile_matches_python() {
    let mut seen = 0;
    for case in cases("smile.json") {
        let got = match case["fn"].as_str().expect("fn") {
            "iv_smile" => json(&smile::iv_smile(&rows(&case, "rows"), arg(&case, "spot"))),
            "iv_skew" => json(&smile::iv_skew(
                &rows(&case, "rows"),
                arg(&case, "spot"),
                arg(&case, "atm_strike"),
            )),
            "iv_percentile" => {
                let history: Vec<f64> = arg(&case, "history");
                json(&smile::iv_percentile(arg(&case, "current"), &history))
            }
            "iv_term_structure" => {
                let points: Vec<(f64, Option<f64>, Option<f64>)> = arg(&case, "points");
                let expiries: Vec<(f64, Option<(f64, f64)>)> = points
                    .into_iter()
                    .map(|(days, ce, pe)| (days, ce.zip(pe)))
                    .collect();
                json(&smile::iv_term_structure(&expiries))
            }
            other => panic!("unknown fn {other}"),
        };
        check(&case, &got);
        seen += 1;
    }
    assert_eq!(seen, 78);
}

#[test]
fn straddles_match_python() {
    let mut seen = 0;
    for case in cases("straddle.json") {
        let got = match case["fn"].as_str().expect("fn") {
            "straddle_pnl" => {
                let raw: Vec<Value> = arg(&case, "candles");
                let strike: f64 = arg(&case, "strike");
                let field = |c: &Value, k: &str| c.get(k).map(float);
                let candles: Vec<StraddleCandle> = raw
                    .iter()
                    .map(|c| StraddleCandle {
                        time: c.get("time").and_then(Value::as_i64).unwrap_or(0),
                        close: field(c, "close"),
                        high: field(c, "high"),
                        low: field(c, "low"),
                    })
                    .collect();
                let open = raw.first().and_then(|c| field(c, "open"));
                json(
                    &straddle::straddle_pnl(
                        &candles,
                        open,
                        strike,
                        arg(&case, "ce_premium"),
                        arg(&case, "pe_premium"),
                        arg(&case, "adjustment_points"),
                    )
                    .expect("whole strikes"),
                )
            }
            "short_straddle" => json(&straddle::short_straddle(
                arg(&case, "spot"),
                arg(&case, "strike"),
                arg(&case, "call_premium"),
                arg(&case, "put_premium"),
                arg(&case, "lot_size"),
                arg(&case, "adjustment_points"),
            )),
            "iron_condor" => {
                let legs: CondorLegs = serde_json::from_value(case["args"].clone()).expect("legs");
                json(&straddle::iron_condor(&legs, arg(&case, "lot_size")))
            }
            "iron_butterfly" => {
                let legs: ButterflyLegs =
                    serde_json::from_value(case["args"].clone()).expect("legs");
                json(&straddle::iron_butterfly(&legs, arg(&case, "lot_size")))
            }
            "pnl_curve" => {
                let legs: Vec<CurveLeg> = arg(&case, "legs");
                json(&straddle::pnl_curve(&floats(&case["args"]["spots"]), &legs))
            }
            other => panic!("unknown fn {other}"),
        };
        check(&case, &got);
        seen += 1;
    }
    assert_eq!(seen, 88);
}

fn basis_answer(case: &Value, got: Result<f64, basis::BasisInput>) {
    match got {
        Ok(value) => check(case, &json(&value)),
        Err(input) => {
            assert!(is_error(case), "{} refused {}", case["args"], input.code());
            assert!(
                message(case).starts_with(&format!("{} must be", input.code())),
                "{}",
                message(case)
            );
        }
    }
}

#[test]
fn basis_matches_python() {
    let mut seen = 0;
    for case in cases("basis.json") {
        let a = |k: &str| -> f64 { arg(&case, k) };
        match case["fn"].as_str().expect("fn") {
            "synthetic_future_price" => basis_answer(
                &case,
                basis::synthetic_future_price(
                    a("call_price"),
                    a("put_price"),
                    a("strike"),
                    a("days_to_expiry"),
                    a("risk_free_rate"),
                ),
            ),
            "synthetic_spread" => basis_answer(
                &case,
                basis::synthetic_spread(a("synthetic"), a("actual_future")),
            ),
            "cost_of_carry" => basis_answer(
                &case,
                basis::cost_of_carry(a("strike"), a("days_to_expiry"), a("risk_free_rate")),
            ),
            "implied_basis" => basis_answer(
                &case,
                basis::implied_basis(
                    a("call_price"),
                    a("put_price"),
                    a("spot"),
                    a("days_to_expiry"),
                    a("risk_free_rate"),
                ),
            ),
            "cash_future" => check(
                &case,
                &json(&basis::cash_future(
                    a("spot"),
                    a("future_price"),
                    arg(&case, "days_to_expiry"),
                    a("risk_free_rate"),
                    a("edge_threshold_pct"),
                )),
            ),
            "cross_exchange" => check(
                &case,
                &json(&basis::cross_exchange(a("price_a"), a("price_b"))),
            ),
            "arbitrage_scan" => {
                let cash: Vec<CashFutureRow> = arg(&case, "cash_future");
                let cross: Vec<CrossRow> = arg(&case, "cross_exchange");
                let scan = basis::arbitrage_scan(
                    &cash,
                    &cross,
                    a("risk_free_rate"),
                    a("edge_threshold_pct"),
                );
                let got = serde_json::json!({
                    "cash_future": scan.cash_future.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
                    "cross_exchange": scan.cross_exchange.iter().map(|(i, _)| *i).collect::<Vec<_>>(),
                });
                check(&case, &got);
            }
            other => panic!("unknown fn {other}"),
        }
        seen += 1;
    }
    assert_eq!(seen, 130);
}

#[test]
fn gamma_matches_python() {
    let mut seen = 0;
    for case in cases("gamma.json") {
        match case["fn"].as_str().expect("fn") {
            "oi_walls" => {
                // The recorder wrote each wall as the first row with its strike
                // and OI, so compare those figures rather than positions.
                let chain = rows(&case, "rows");
                let walls = gamma::oi_walls(&chain, arg(&case, "n"));
                let figure = |index: usize, kind: &str| {
                    let row = chain[index];
                    (
                        row.strike,
                        if kind == "CE" { row.ce_oi } else { row.pe_oi },
                        kind.to_owned(),
                    )
                };
                let want: Vec<_> = expected(&case)
                    .as_array()
                    .expect("walls")
                    .iter()
                    .map(|w| {
                        figure(
                            w["index"].as_u64().expect("index") as usize,
                            w["option_type"].as_str().expect("kind"),
                        )
                    })
                    .collect();
                let got: Vec<_> = walls
                    .iter()
                    .map(|w| figure(w.index, w.option_type.code()))
                    .collect();
                assert_eq!(want, got, "{}", case["args"]);
            }
            "top_gamma" => {
                let nets: Vec<Option<f64>> = arg(&case, "nets");
                check(&case, &json(&gamma::top_gamma(&nets, arg(&case, "n"))));
            }
            "gamma_density" => {
                let rate = case["args"]["rate"].as_object().map(|r| {
                    let day = time::Date::parse(
                        r["from"].as_str().expect("from"),
                        time::macros::format_description!("[year]-[month]-[day]"),
                    )
                    .expect("date");
                    RiskFreeRate::new(r["rate"].as_f64().expect("rate"), day).expect("rate")
                });
                let got = gamma::gamma_density(
                    &rows(&case, "rows"),
                    arg(&case, "atm_strike"),
                    arg(&case, "spot"),
                    arg(&case, "days"),
                    rate,
                );
                match got {
                    Ok(density) => check(&case, &json(&density)),
                    Err(error) => {
                        assert!(is_error(&case));
                        assert_eq!(message(&case), error.code());
                    }
                }
            }
            other => panic!("unknown fn {other}"),
        }
        seen += 1;
    }
    assert_eq!(seen, 71);
}

#[test]
fn portfolio_matches_python() {
    let mut seen = 0;
    for case in cases("portfolio.json") {
        let series =
            |f: fn(&[f64]) -> Result<f64, ChainError>| match f(&floats(&case["args"]["history"])) {
                Ok(v) => check(&case, &json(&v)),
                Err(e) => {
                    assert_eq!(e, ChainError::NotFinite);
                    assert_eq!(message(&case), "IV history must contain finite readings");
                }
            };
        match case["fn"].as_str().expect("fn") {
            "exposures" => {
                let positions: Vec<PositionIn> = arg(&case, "positions");
                check(
                    &case,
                    &json(&portfolio::exposures(&positions).expect("finite")),
                );
            }
            "iv_percentile_series" => series(portfolio::iv_percentile_series),
            "iv_rank_series" => series(portfolio::iv_rank_series),
            "pnl_attribution" => {
                let a = |k: &str| -> f64 { arg(&case, k) };
                let got = portfolio::pnl_attribution(
                    a("net_delta"),
                    a("net_gamma"),
                    a("net_theta"),
                    a("net_vega"),
                    a("spot_move"),
                    a("iv_change"),
                    a("days"),
                )
                .expect("finite");
                check(&case, &json(&got));
            }
            "portfolio_pcr" => {
                let raw: Vec<Value> = arg(&case, "positions");
                let positions: Vec<PcrPosition> = raw
                    .iter()
                    .map(|p| PcrPosition {
                        kind: OptionKind::from_code(p["option_type"].as_str().expect("type")).ok(),
                        is_buy: p["is_buy"].as_bool().expect("is_buy"),
                        lots: p["lots"].as_i64().expect("lots"),
                    })
                    .collect();
                check(
                    &case,
                    &json(&portfolio::portfolio_pcr(&positions).expect("fits")),
                );
            }
            "pain_surface" => {
                let strikes: Vec<f64> = arg(&case, "strikes");
                let ce: Vec<i64> = arg(&case, "ce_oi");
                let pe: Vec<i64> = arg(&case, "pe_oi");
                match portfolio::pain_surface(&strikes, &ce, &pe, arg(&case, "lot_size")) {
                    Ok(surface) => check(&case, &json(&surface)),
                    Err(e) => {
                        let want = match e {
                            portfolio::PainError::NoStrikes => "strikes list must not be empty",
                            portfolio::PainError::LengthMismatch => {
                                "Length mismatch between strikes and open-interest observations"
                            }
                        };
                        assert_eq!(message(&case), want);
                    }
                }
            }
            other => panic!("unknown fn {other}"),
        }
        seen += 1;
    }
    assert_eq!(seen, 100);
}
