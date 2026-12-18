//! The engine on `flinttrade-core` against its own copies.
//!
//! `tests/vectors/{session,greeks,ema}.json` were recorded from the engine's
//! own NSE cash phase, session presets and tracker, Black-Scholes Greeks and
//! EMA, before those copies were deleted. Every case must come out the same,
//! within the tolerance stated for it, or as the register row named for it
//! in docs/RUST.md says.
//!
//! Floats the copies computed are stored by their exact bits, written as
//! sixteen letters (`a` for hex 0 to `p` for hex f); inputs are plain JSON
//! numbers, or `"NaN"`, `"inf"` and `"-inf"`.

use std::path::PathBuf;

use flinttrade_backtest::session::{SessionConfig, SessionTracker, nse_cash_phase};
use flinttrade_backtest::strategies::options::{
    OptionStrategyType, OptionsConfig, OptionsStrategy,
};
use flinttrade_backtest::{TickSimulator, black_scholes_greeks, money, nse_cash_phase_on};
use flinttrade_core::Decimal;
use flinttrade_core::indicators::Ema;
use serde_json::Value;

fn vectors(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors")
        .join(name);
    let text = std::fs::read_to_string(&path).expect("vectors file");
    serde_json::from_str(&text).expect("vectors json")
}

fn bits(value: &Value) -> u64 {
    let text = value.as_str().expect("letters");
    assert_eq!(text.len(), 16, "{text}");
    text.bytes()
        .fold(0u64, |acc, b| (acc << 4) | u64::from(b - b'a'))
}

/// A float recorded by its bits.
fn recorded(value: &Value) -> f64 {
    f64::from_bits(bits(value))
}

/// An integer recorded by its bits.
fn recorded_int(value: &Value) -> i64 {
    bits(value) as i64
}

/// A plain JSON number, or `"NaN"`, `"inf"`, `"-inf"`.
fn plain(value: &Value) -> f64 {
    match value {
        Value::String(text) => match text.as_str() {
            "NaN" => f64::NAN,
            "inf" => f64::INFINITY,
            "-inf" => f64::NEG_INFINITY,
            other => panic!("not a number: {other}"),
        },
        other => other.as_f64().expect("number"),
    }
}

/// Exactly the same float: the same bits, or NaN for NaN.
fn same(a: f64, b: f64) -> bool {
    a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
}

/// How far exact decimal money may sit from a float the copy computed:
/// the copy rounded every product and sum to a double, so its figures carry
/// that rounding, and the decimals do not. The largest gap in these runs is
/// about 1.5e-10 rupees; a millionth of a paisa (1e-8 rupees) is well above
/// that and far below any money that matters. Register:
/// `tick-engine-decimal-money`.
const MONEY_TOLERANCE: f64 = 1e-8;

/// How far a ratio (a return statistic or a drawdown fraction) may move now
/// that it is worked from exact money rather than rounded doubles: the
/// largest relative gap in these runs is about 3e-13.
const RATIO_RELATIVE: f64 = 1e-11;

/// Exact money within [`MONEY_TOLERANCE`] of the copy's float.
fn near_money(new: Decimal, old: f64) -> bool {
    (money::to_f64(new) - old).abs() <= MONEY_TOLERANCE
}

/// A ratio within [`RATIO_RELATIVE`] of the copy's, or NaN for NaN.
fn near_ratio(new: f64, old: f64) -> bool {
    same(new, old) || (new - old).abs() <= RATIO_RELATIVE * old.abs().max(1.0)
}

fn minutes(value: &Value) -> u32 {
    let pair = value.as_array().expect("[hour, minute]");
    (pair[0].as_u64().expect("hour") * 60 + pair[1].as_u64().expect("minute")) as u32
}

/// The phase at each minute 0..1500 from the recorded runs.
fn expand(runs: &Value) -> Vec<String> {
    let runs = runs.as_array().expect("runs");
    let mut out = Vec::with_capacity(1_500);
    for minute in 0..1_500u32 {
        let phase = runs
            .iter()
            .rev()
            .find(|run| minutes(&run[0]) <= minute)
            .expect("a run from minute 0");
        out.push(phase[1].as_str().expect("phase").to_string());
    }
    out
}

// ---------------------------------------------------------------------------
// Sessions
// ---------------------------------------------------------------------------

/// The pre-open the core models from 7 Sep 2026, which the engine read as
/// closed. Register: "The ordinary pre-open is not modelled", signed off
/// 13 Dec 2026 (pre-open phases and admission modelled from 7 Sep 2026).
fn pre_open(minute: u32, date: (i64, i64, i64)) -> Option<&'static str> {
    if date < (2026, 9, 7) || !(9 * 60..9 * 60 + 15).contains(&minute) {
        return None;
    }
    Some(if minute < 9 * 60 + 10 {
        "pre-open"
    } else if minute < 9 * 60 + 12 {
        "pre-open-matching"
    } else {
        "pre-open-buffer"
    })
}

#[test]
fn cash_phase_matches_the_engine_clock() {
    let file = vectors("session.json");

    let frozen = expand(&file["frozen"]);
    for (minute, old) in (0u32..).zip(&frozen) {
        assert_eq!(
            nse_cash_phase(minute),
            old,
            "frozen clock at minute {minute}"
        );
    }

    let mut pre_open_minutes = 0;
    for case in file["dated"].as_array().expect("dated") {
        let date = case["date"].as_array().expect("date");
        let (y, m, d) = (
            date[0].as_i64().expect("year"),
            date[1].as_i64().expect("month"),
            date[2].as_i64().expect("day"),
        );
        let old = expand(&case["runs"]);
        for (minute, old) in (0u32..).zip(&old) {
            let new = nse_cash_phase_on(minute, y as i32, m as u32, d as u32);
            match pre_open(minute, (y, m, d)) {
                Some(phase) => {
                    assert_eq!(old, "closed", "{y}-{m}-{d} minute {minute}");
                    assert_eq!(new, phase, "{y}-{m}-{d} minute {minute}");
                    pre_open_minutes += 1;
                }
                None => assert_eq!(new, old, "{y}-{m}-{d} minute {minute}"),
            }
        }
    }
    assert!(pre_open_minutes > 0, "the pre-open row is exercised");
}

fn config_minutes(c: &SessionConfig) -> [u32; 6] {
    [
        c.market_open_minutes,
        c.market_close_minutes,
        c.pre_market_start_minutes,
        c.post_market_end_minutes,
        c.squareoff_buffer_minutes,
        c.squareoff_minutes(),
    ]
}

fn recorded_config(value: &Value) -> [u32; 6] {
    let v = value.as_array().expect("config");
    [
        minutes(&v[0]),
        minutes(&v[1]),
        minutes(&v[2]),
        minutes(&v[3]),
        v[4].as_u64().expect("buffer") as u32,
        minutes(&v[5]),
    ]
}

#[test]
fn session_presets_are_unchanged() {
    let file = vectors("session.json");
    let presets = &file["presets"];
    for (name, config) in [
        ("nse_equity", SessionConfig::nse_equity()),
        ("mcx_commodity", SessionConfig::mcx_commodity()),
        ("cds_currency", SessionConfig::cds_currency()),
        ("default", SessionConfig::default()),
    ] {
        assert_eq!(
            config_minutes(&config),
            recorded_config(&presets[name]),
            "{name}"
        );
    }
}

#[test]
fn session_tracker_is_unchanged() {
    let file = vectors("session.json");
    for scenario in file["tracker"].as_array().expect("tracker") {
        let name = scenario["name"].as_str().expect("name");
        let c = recorded_config(&scenario["config"]);
        let config = SessionConfig::new(c[0], c[1], c[2], c[3], c[4]);
        let neighbours = scenario["neighbours"].as_bool().expect("neighbours");
        let bars = scenario["bars"].as_array().expect("bars");
        let stamps: Vec<i64> = bars.iter().map(|b| recorded_int(&b[0])).collect();
        let mut tracker = SessionTracker::new(config);
        for (i, bar) in bars.iter().enumerate() {
            let prev = (neighbours && i > 0).then(|| stamps[i - 1]);
            let next = if neighbours {
                stamps.get(i + 1).copied()
            } else {
                None
            };
            let s = tracker.update(
                i,
                stamps[i],
                plain(&bar[1]),
                plain(&bar[2]),
                plain(&bar[3]),
                plain(&bar[4]),
                prev,
                next,
            );
            let flags: Vec<bool> = bar[5]
                .as_array()
                .expect("flags")
                .iter()
                .map(|f| f.as_bool().expect("flag"))
                .collect();
            assert_eq!(
                flags,
                [
                    s.session_open,
                    s.session_close,
                    s.is_market_hours,
                    s.is_pre_market,
                    s.is_post_market,
                    s.squareoff_triggered
                ],
                "{name} bar {i}"
            );
            let prices = &bar[6];
            assert!(same(s.session_high, plain(&prices[0])), "{name} bar {i}");
            assert!(same(s.session_low, plain(&prices[1])), "{name} bar {i}");
            assert!(
                same(s.session_open_price, plain(&prices[2])),
                "{name} bar {i}"
            );
            let after = &bar[7];
            assert_eq!(
                tracker.in_session(),
                after[0].as_bool().expect("in session"),
                "{name} bar {i}"
            );
            assert!(same(tracker.session_high(), plain(&after[1])));
            assert!(same(tracker.session_low(), plain(&after[2])));
            assert!(same(tracker.session_open_price(), plain(&after[3])));
        }
    }
}

// ---------------------------------------------------------------------------
// Greeks
// ---------------------------------------------------------------------------

/// How far a live Greek may move from the engine's copy, which used the
/// Abramowitz and Stegun normal (absolute error under 7.5e-8). Register:
/// "The tick engine and the terminal use the Abramowitz and Stegun normal
/// CDF", signed off 13 Dec 2026.
///
/// For each Greek, `|new - old| <= 1e-7 * B + 1e-10 * (|old| + B)`, where `B`
/// is the size of the term the normal distribution multiplies: 1 for delta,
/// `r K e^(-rT) / 365` (plus the density term's size, for rounding) for
/// theta, `K T e^(-rT) / 100` for rho. Gamma and vega use only the density,
/// which is exact in both, so `B` is 0 and they agree to 1e-10 relative.
fn live_within(old: [f64; 5], new: [f64; 5], spot: f64, strike: f64, r: f64, vol: f64, t: f64) {
    let discounted = strike * (-r * t).exp();
    let density_theta = spot * 0.4 * vol / (2.0 * t.sqrt()) / 365.0;
    let sizes = [
        1.0,
        0.0,
        (r.abs() * discounted / 365.0) + density_theta,
        0.0,
        discounted * t / 100.0,
    ];
    let names = ["delta", "gamma", "theta", "vega", "rho"];
    for i in 0..5 {
        let bound = 1e-7 * sizes[i] + 1e-10 * (old[i].abs() + sizes[i]);
        assert!(
            (new[i] - old[i]).abs() <= bound,
            "{}: old {} new {} bound {bound} (S={spot} K={strike} r={r} vol={vol} T={t})",
            names[i],
            old[i],
            new[i]
        );
    }
}

#[test]
fn greeks_match_the_engine_copy() {
    let file = vectors("greeks.json");
    let mut counts = [0usize; 5];
    for case in file["cases"].as_array().expect("cases") {
        let (spot, strike, r, vol, t) = (
            plain(&case[0]),
            plain(&case[1]),
            plain(&case[2]),
            plain(&case[3]),
            plain(&case[4]),
        );
        let call = case[5].as_bool().expect("call");
        let old: Vec<f64> = case[6]
            .as_array()
            .expect("greeks")
            .iter()
            .map(recorded)
            .collect();
        let old = [old[0], old[1], old[2], old[3], old[4]];
        let g = black_scholes_greeks(spot, strike, r, vol, t, call);
        let new = [g.delta, g.gamma, g.theta, g.vega, g.rho];
        let all_same = old.iter().zip(&new).all(|(a, b)| same(*a, *b));
        let context = format!("S={spot} K={strike} r={r} vol={vol} T={t} call={call}");

        if spot <= 0.0 || strike <= 0.0 {
            // Kept: a non-positive spot or strike gives every Greek 0.
            assert!(all_same, "{context}");
            counts[0] += 1;
        } else if t <= 0.0 {
            // Register: Greeks at or after expiry follow exchange settlement,
            // signed off 13 Dec 2026. The copy gave every Greek 0.
            assert!(old.iter().all(|x| *x == 0.0), "{context}");
            let delta = if call && spot > strike {
                1.0
            } else if !call && spot < strike {
                -1.0
            } else {
                0.0
            };
            assert_eq!(new, [delta, 0.0, 0.0, 0.0, 0.0], "{context}");
            counts[1] += 1;
        } else if vol <= 0.0 {
            // Kept: no volatility with time left gives every Greek 0.
            assert!(all_same, "{context}");
            counts[2] += 1;
        } else if [spot, strike, r, vol, t].iter().all(|x| x.is_finite()) {
            live_within(old, new, spot, strike, r, vol, t);
            counts[3] += 1;
        } else {
            // An input the core refuses gives every Greek NaN. The copy gave
            // NaN too, except for an infinite spot, strike or rate, where some
            // of its Greeks were numbers. Register: "Greeks for an infinite
            // spot, strike or rate", open (new with the tick engine port).
            assert!(new.iter().all(|x| x.is_nan()), "{context}");
            if !all_same {
                assert!(
                    [spot, strike, r].iter().any(|x| x.is_infinite()),
                    "{context}"
                );
                counts[4] += 1;
            }
        }
    }
    assert!(
        counts.iter().all(|n| *n > 0),
        "every kind of case: {counts:?}"
    );
}

#[test]
fn options_strategy_runs_are_unchanged() {
    let file = vectors("greeks.json");
    for (recorded_run, (kind, short)) in
        file["options_runs"].as_array().expect("runs").iter().zip([
            (OptionStrategyType::Straddle, true),
            (OptionStrategyType::Strangle, false),
        ])
    {
        let config = OptionsConfig::new(
            kind,
            50,
            Decimal::from(50),
            short,
            Decimal::from(40),
            Decimal::new(1, 3),
            0.065,
        );
        let mut strat = OptionsStrategy::new("golden".to_string(), config);
        let n = 60;
        let spot: Vec<[f64; 6]> = (0..n)
            .map(|i| {
                let c = 19_500.0 + (i as f64 * 0.7).sin() * 120.0;
                [i as f64, c, c + 10.0, c - 10.0, c, 100.0]
            })
            .collect();
        let call: Vec<[f64; 6]> = (0..n)
            .map(|i| {
                [
                    i as f64,
                    200.0 - i as f64,
                    0.15,
                    0.1 - i as f64 * 0.002,
                    0.0,
                    0.0,
                ]
            })
            .collect();
        let put: Vec<[f64; 6]> = (0..n)
            .map(|i| {
                [
                    i as f64,
                    180.0 + (i % 7) as f64,
                    0.17,
                    0.1 - i as f64 * 0.002,
                    0.0,
                    0.0,
                ]
            })
            .collect();
        let entries: Vec<bool> = (0..n).map(|i| i % 15 == 3).collect();
        let exits: Vec<bool> = (0..n).map(|i| i % 15 == 11).collect();
        let result = strat
            .run(spot, call, put, entries, exits, Decimal::from(100_000))
            .expect("options run");
        assert!(near_money(
            result.total_pnl,
            recorded(&recorded_run["total_pnl"])
        ));
        assert_eq!(
            result.total_trades as u64,
            recorded_run["total_trades"].as_u64().expect("trades")
        );
        let curve: Vec<f64> = recorded_run["equity_curve"]
            .as_array()
            .expect("curve")
            .iter()
            .map(recorded)
            .collect();
        assert_eq!(result.equity_curve.len(), curve.len());
        for (a, b) in result.equity_curve.iter().zip(&curve) {
            assert!(near_money(*a, *b), "{a} against {b}");
        }
        assert_eq!(
            result.equity_curve.last().copied(),
            Some(Decimal::from(100_000) + result.total_pnl)
        );
    }
}

// ---------------------------------------------------------------------------
// EMA
// ---------------------------------------------------------------------------

/// The engine's EMA: `flinttrade_core`'s `Ema`, `None` until seeded.
fn core_ema(values: &[f64], period: usize) -> Vec<Option<f64>> {
    let mut ema = Ema::new(period).expect("period");
    values.iter().map(|&v| ema.update(v)).collect()
}

/// The series whose seed window holds a NaN close. The copy's seed was NaN,
/// so its EMA stayed NaN and it never signalled; the core leaves NaNs out of
/// the seed mean. Register: "EMA seed with a NaN close", open (new with the
/// tick engine port).
const NAN_IN_SEED: &str = "nan_in_seed";

/// How far an EMA may move: the seed is now NumPy's pairwise sum, not a
/// left-to-right sum, so it can differ in its last bits. 1e-13 relative is
/// well above that for the periods recorded (50 values at most).
const EMA_RELATIVE: f64 = 1e-13;

#[test]
fn ema_matches_the_engine_copy() {
    let file = vectors("ema.json");
    for series in file["series"].as_array().expect("series") {
        let name = series["name"].as_str().expect("name");
        let closes: Vec<f64> = series["closes"]
            .as_array()
            .expect("closes")
            .iter()
            .map(recorded)
            .collect();
        for entry in series["ema"].as_array().expect("ema") {
            let period = entry[0].as_u64().expect("period") as usize;
            let new = core_ema(&closes, period);
            let old = entry[1].as_array().expect("values");
            assert_eq!(new.len(), old.len());
            let nan_seed = name == NAN_IN_SEED && period > 3;
            for (i, (new, old)) in new.iter().zip(old).enumerate() {
                let old = (!old.is_null()).then(|| recorded(old));
                match (old, new) {
                    (None, None) => {}
                    (Some(o), Some(n)) if o.is_nan() || n.is_nan() => {
                        assert!(
                            (o.is_nan() && n.is_nan()) || (nan_seed && o.is_nan()),
                            "{name} period {period} bar {i}: old {o} new {n}"
                        );
                    }
                    (Some(o), Some(n)) => assert!(
                        (n - o).abs() <= EMA_RELATIVE * o.abs(),
                        "{name} period {period} bar {i}: old {o} new {n}"
                    ),
                    _ => panic!("{name} period {period} bar {i}: seeded at another bar"),
                }
            }
        }
    }
}

#[test]
fn ema_crossover_results_are_unchanged() {
    let file = vectors("ema.json");
    let sim = TickSimulator::default();
    let mut compared = 0;
    let mut refused = 0;
    for series in file["series"].as_array().expect("series") {
        let name = series["name"].as_str().expect("name");
        let closes: Vec<f64> = series["closes"]
            .as_array()
            .expect("closes")
            .iter()
            .map(recorded)
            .collect();
        let bars: Vec<[f64; 6]> = closes
            .iter()
            .enumerate()
            .map(|(i, &c)| {
                let open = if i == 0 { c } else { closes[i - 1] };
                [
                    1_700_000_000.0 + i as f64 * 60.0,
                    open,
                    open.max(c) + 1.0,
                    open.min(c) - 1.0,
                    c,
                    1_000.0,
                ]
            })
            .collect();
        for old in series["crossover"].as_array().expect("crossover") {
            let fast = old["fast"].as_u64().expect("fast") as usize;
            let slow = old["slow"].as_u64().expect("slow") as usize;
            let new = sim.run_ema_crossover(&bars, fast, slow);
            if let Some(error) = old.get("error") {
                assert_eq!(
                    new.expect_err("error").to_string(),
                    error.as_str().expect("text")
                );
                continue;
            }
            let context = format!("{name} {fast}/{slow}");
            if let Some(first) = closes.iter().position(|c| !c.is_finite()) {
                // A NaN close is not a price. The copy priced fills and
                // equity from it; the engine now refuses the bars, naming
                // the first price that is not a number: that close, or the
                // first bar's open, which copies it. Register:
                // `tick-engine-decimal-money`.
                let field = if first == 0 { "open" } else { "close" };
                assert_eq!(
                    new.expect_err("a NaN close was priced").to_string(),
                    format!(
                        "bars[{first}] {field} must be a finite number that fits a decimal (at most 28 places)"
                    ),
                    "{context}"
                );
                if name == NAN_IN_SEED {
                    // See NAN_IN_SEED: the copy never signalled here.
                    assert_eq!(old["total_trades"].as_u64(), Some(0), "{context}");
                }
                refused += 1;
                continue;
            }
            let new = new.expect("result");
            assert!(
                near_money(new.total_pnl, recorded(&old["total_pnl"])),
                "{context}: {} against {}",
                new.total_pnl,
                recorded(&old["total_pnl"])
            );
            assert!(
                near_ratio(new.sharpe_ratio, recorded(&old["sharpe_ratio"])),
                "{context}"
            );
            assert!(
                near_ratio(new.max_drawdown, recorded(&old["max_drawdown"])),
                "{context}"
            );
            assert_eq!(
                new.total_trades as u64,
                old["total_trades"].as_u64().expect("trades"),
                "{context}"
            );
            let trades = old["trades"].as_array().expect("trades");
            assert_eq!(new.trades.len(), trades.len(), "{context}");
            for (t, o) in new.trades.iter().zip(trades) {
                assert_eq!(t.entry_time, recorded_int(&o[0]), "{context}");
                assert_eq!(t.exit_time, recorded_int(&o[1]), "{context}");
                assert!(near_money(t.entry_price, recorded(&o[2])), "{context}");
                assert!(near_money(t.exit_price, recorded(&o[3])), "{context}");
                assert!(same(t.qty, recorded(&o[4])), "{context}");
                assert!(near_money(t.pnl, recorded(&o[5])), "{context}");
                assert_eq!(i64::from(t.direction), o[6].as_i64().expect("direction"));
                // Exactly: the P&L is the price move times direction and lot.
                assert_eq!(
                    t.pnl,
                    (t.exit_price - t.entry_price)
                        * Decimal::from(t.direction)
                        * money::from_f64(t.qty).expect("lot"),
                    "{context}"
                );
            }
            let curve = old["equity_curve"].as_array().expect("curve");
            assert_eq!(new.equity_curve.len(), curve.len(), "{context}");
            for (a, b) in new.equity_curve.iter().zip(curve) {
                assert!(near_money(*a, recorded(b)), "{context}");
            }
            // Exactly: capital is the start, less a commission each way per
            // trade, plus every trade's P&L.
            let commissions = sim.commission * Decimal::from(2 * new.trades.len());
            let pnl: Decimal = new.trades.iter().map(|t| t.pnl).sum();
            assert_eq!(new.total_pnl, pnl - commissions, "{context}");
            assert_eq!(
                new.equity_curve.last().copied(),
                Some(sim.initial_capital + new.total_pnl),
                "{context}"
            );
            compared += 1;
        }
    }
    assert!(compared > 40, "{compared} runs compared");
    assert_eq!(refused, 16, "both NaN series, every crossover");
}
