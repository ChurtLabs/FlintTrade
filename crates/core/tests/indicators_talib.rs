//! Checks the indicators against TA-Lib, computed here by the `ta-lib` crate
//! (a dev-dependency; flinttrade-core never calls it): on the recorded series
//! and a 2,000-bar walk at every period from 2 to 40, and on random bars.
//! Where FlintTrade's convention differs from TA-Lib's, the case's rule says
//! which bars are left out.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use flinttrade_core::indicators::catalogue::{self, Bars, Params, Series};
use proptest::prelude::*;
use serde_json::Value;
use ta_lib::{Core, EMAVariation, MAType, OutRange, RetCode};

/// Relative tolerance: |a - b| <= 1e-9 * max(1, |a|, |b|).
const TOLERANCE: f64 = 1e-9;

/// TA-Lib's MFI keeps running sums of the money flow, so a window with little
/// flow after heavy ones carries their rounding.
const MFI_TOLERANCE: f64 = 1e-6;

/// Indicators seeded differently from TA-Lib are compared from this many
/// periods after TA-Lib's first value.
const SETTLED: usize = 40;

#[derive(Debug)]
struct Ohlcv {
    high: Vec<f64>,
    low: Vec<f64>,
    close: Vec<f64>,
    volume: Vec<f64>,
}

impl Ohlcv {
    fn typical(&self, i: usize) -> f64 {
        (self.high[i] + self.low[i] + self.close[i]) / 3.0
    }

    fn window(&self, i: usize, period: usize) -> Option<std::ops::RangeInclusive<usize>> {
        (i + 1 >= period).then(|| i + 1 - period..=i)
    }

    /// The window's high equals its low within TA-Lib's flat band.
    fn flat_range(&self, i: usize, period: usize) -> bool {
        self.window(i, period).is_some_and(|w| {
            let high = self.high[w.clone()]
                .iter()
                .copied()
                .fold(f64::MIN, f64::max);
            let low = self.low[w].iter().copied().fold(f64::MAX, f64::min);
            high - low <= 1e-14 * (high.abs() + low.abs())
        })
    }
}

/// Bar `i`, at `period`, is one the rule leaves out.
type Leaves = fn(&Ohlcv, usize, usize) -> bool;

enum Rule {
    /// Every bar TA-Lib gives a value for.
    All,
    /// Odd periods only: an even-period TRIMA spans one bar fewer than
    /// TA-Lib's (RUST.md, signed-off differences).
    OddPeriod,
    /// Every bar but those the function picks.
    Except(Leaves),
    /// From [`SETTLED`] periods after TA-Lib's first value, the count
    /// starting again at each bar the function picks.
    Settled(Option<Leaves>),
}

struct Case {
    code: &'static str,
    output: &'static str,
    params: fn(f64) -> Vec<(&'static str, f64)>,
    talib: fn(&Ohlcv, usize) -> Vec<f64>,
    rule: Rule,
}

/// TA-Lib's outputs over the whole series, NaN where it gives no value.
fn talib<const K: usize>(
    n: usize,
    call: impl FnOnce(usize, [&mut [f64]; K]) -> Result<OutRange, RetCode>,
) -> [Vec<f64>; K] {
    let mut out = [(); K].map(|_| vec![f64::NAN; n]);
    if n == 0 {
        return out;
    }
    let mut buffers = [(); K].map(|_| vec![0.0; n]);
    let range = call(n - 1, buffers.each_mut().map(Vec::as_mut_slice)).expect("TA-Lib computes");
    for (o, b) in out.iter_mut().zip(&buffers) {
        o[range.beg_idx..range.beg_idx + range.count].copy_from_slice(&b[..range.count]);
    }
    out
}

fn ema(values: &[f64], period: usize) -> Vec<f64> {
    let [out] = talib(values.len(), |end, [o]| {
        Core::new().ema(0, end, values, period as i32, o)
    });
    out
}

/// MACD from TA-Lib's EMA: TA-Lib's own MACD seeds the fast EMA on the bars
/// ending at the slow EMA's first value, FlintTrade's on its own first bars.
fn macd(d: &Ohlcv, period: usize) -> [Vec<f64>; 3] {
    let (fast, slow) = (ema(&d.close, period), ema(&d.close, 2 * period));
    let line: Vec<f64> = fast.iter().zip(&slow).map(|(f, s)| f - s).collect();
    let signal = ema_from_first(&line, 9);
    let histogram = line.iter().zip(&signal).map(|(l, s)| l - s).collect();
    [line, signal, histogram]
}

fn period(p: f64) -> Vec<(&'static str, f64)> {
    vec![("period", p)]
}

fn none(_: f64) -> Vec<(&'static str, f64)> {
    vec![]
}

fn cases() -> Vec<Case> {
    let close = |code, call: fn(&Ohlcv, usize) -> Vec<f64>| Case {
        code,
        output: "values",
        params: period,
        talib: call,
        rule: Rule::All,
    };
    vec![
        close("sma", |d, p| {
            let [o] = talib(d.close.len(), |e, [o]| {
                Core::new().sma(0, e, &d.close, p as i32, o)
            });
            o
        }),
        close("ema", |d, p| ema(&d.close, p)),
        Case {
            params: |p| vec![("period", p), ("first_value_seed", 1.0)],
            talib: |d, p| {
                let first_bar = Core::builder()
                    .ema_variation(EMAVariation::FirstBarSeed)
                    .build()
                    .expect("core");
                let [o] = talib(d.close.len(), |e, [o]| {
                    first_bar.ema(0, e, &d.close, p as i32, o)
                });
                o
            },
            ..close("ema", |_, _| unreachable!())
        },
        close("wma", |d, p| {
            let [o] = talib(d.close.len(), |e, [o]| {
                Core::new().wma(0, e, &d.close, p as i32, o)
            });
            o
        }),
        close("dema", |d, p| {
            let [o] = talib(d.close.len(), |e, [o]| {
                Core::new().dema(0, e, &d.close, p as i32, o)
            });
            o
        }),
        close("tema", |d, p| {
            let [o] = talib(d.close.len(), |e, [o]| {
                Core::new().tema(0, e, &d.close, p as i32, o)
            });
            o
        }),
        Case {
            rule: Rule::OddPeriod,
            ..close("trima", |d, p| {
                let [o] = talib(d.close.len(), |e, [o]| {
                    Core::new().trima(0, e, &d.close, p as i32, o)
                });
                o
            })
        },
        Case {
            params: |p| vec![("period", p), ("vfactor", 0.7)],
            ..close("t3", |d, p| {
                let [o] = talib(d.close.len(), |e, [o]| {
                    Core::new().t3(0, e, &d.close, p as i32, 0.7, o)
                });
                o
            })
        },
        Case {
            // No change since the first bar: TA-Lib 50, FlintTrade 100.
            rule: Rule::Except(|d, i, _| d.close[..=i].iter().all(|&c| c == d.close[0])),
            ..close("rsi", |d, p| {
                let [o] = talib(d.close.len(), |e, [o]| {
                    Core::new().rsi(0, e, &d.close, p as i32, o)
                });
                o
            })
        },
        close("mom", |d, p| {
            let [o] = talib(d.close.len(), |e, [o]| {
                Core::new().mom(0, e, &d.close, p as i32, o)
            });
            o
        }),
        close("roc", |d, p| {
            let [o] = talib(d.close.len(), |e, [o]| {
                Core::new().roc(0, e, &d.close, p as i32, o)
            });
            o
        }),
        // TA-Lib's TRIX is the percentage change of a triple EMA of the
        // close, FlintTrade's the change of a triple EMA of the log close
        // times 10,000 (RUST.md, signed-off differences). TA-Lib's TRIX runs
        // here on the log close, and its percentage is turned back into the
        // change with TA-Lib's own triple EMA.
        close("trix", trix),
        close("linreg", |d, p| {
            let [o] = talib(d.close.len(), |e, [o]| {
                Core::new().linearreg(0, e, &d.close, p as i32, o)
            });
            o
        }),
        Case {
            // Efficiency ratio over a flat window: TA-Lib 1, FlintTrade 0.
            rule: Rule::Settled(Some(|d, i, p| {
                d.window(i, p)
                    .is_some_and(|w| w.into_iter().all(|j| j > 0 && d.close[j] == d.close[j - 1]))
            })),
            ..close("kama", |d, p| {
                let [o] = talib(d.close.len(), |e, [o]| {
                    Core::new().kama(0, e, &d.close, p as i32, o)
                });
                o
            })
        },
        Case {
            code: "macd",
            output: "line",
            params: |p| vec![("fast", p), ("slow", 2.0 * p), ("signal", 9.0)],
            talib: |d, p| macd(d, p)[0].clone(),
            rule: Rule::All,
        },
        Case {
            code: "macd",
            output: "signal",
            params: |p| vec![("fast", p), ("slow", 2.0 * p), ("signal", 9.0)],
            talib: |d, p| macd(d, p)[1].clone(),
            rule: Rule::All,
        },
        Case {
            code: "macd",
            output: "histogram",
            params: |p| vec![("fast", p), ("slow", 2.0 * p), ("signal", 9.0)],
            talib: |d, p| macd(d, p)[2].clone(),
            rule: Rule::All,
        },
        Case {
            code: "bollinger_bands",
            output: "upper",
            params: |p| vec![("period", p), ("std_dev", 2.0)],
            talib: |d, p| bbands(d, p)[0].clone(),
            rule: Rule::All,
        },
        Case {
            code: "bollinger_bands",
            output: "middle",
            params: |p| vec![("period", p), ("std_dev", 2.0)],
            talib: |d, p| bbands(d, p)[1].clone(),
            rule: Rule::All,
        },
        Case {
            code: "bollinger_bands",
            output: "lower",
            params: |p| vec![("period", p), ("std_dev", 2.0)],
            talib: |d, p| bbands(d, p)[2].clone(),
            rule: Rule::All,
        },
        Case {
            code: "donchian_channels",
            output: "upper",
            params: period,
            talib: |d, p| {
                let [o] = talib(d.high.len(), |e, [o]| {
                    Core::new().max(0, e, &d.high, p as i32, o)
                });
                o
            },
            rule: Rule::All,
        },
        Case {
            code: "donchian_channels",
            output: "lower",
            params: period,
            talib: |d, p| {
                let [o] = talib(d.low.len(), |e, [o]| {
                    Core::new().min(0, e, &d.low, p as i32, o)
                });
                o
            },
            rule: Rule::All,
        },
        Case {
            code: "stochastic",
            output: "k",
            params: |p| vec![("k_period", p), ("d_period", 3.0)],
            talib: |d, p| stochf(d, p)[0].clone(),
            // A flat window: TA-Lib 0, FlintTrade 50.
            rule: Rule::Except(|d, i, p| d.flat_range(i, p)),
        },
        Case {
            code: "stochastic",
            output: "d",
            params: |p| vec![("k_period", p), ("d_period", 3.0)],
            talib: |d, p| stochf(d, p)[1].clone(),
            rule: Rule::Except(|d, i, p| (0..3).any(|k| i >= k && d.flat_range(i - k, p))),
        },
        Case {
            code: "williams_r",
            output: "values",
            params: period,
            talib: |d, p| {
                let [o] = talib(d.close.len(), |e, [o]| {
                    Core::new().willr(0, e, &d.high, &d.low, &d.close, p as i32, o)
                });
                o
            },
            // A flat window: TA-Lib 0, FlintTrade -50.
            rule: Rule::Except(|d, i, p| d.flat_range(i, p)),
        },
        Case {
            code: "cci",
            output: "values",
            params: period,
            talib: |d, p| {
                let [o] = talib(d.close.len(), |e, [o]| {
                    Core::new().cci(0, e, &d.high, &d.low, &d.close, p as i32, o)
                });
                o
            },
            // The last typical price equal to the window's mean up to
            // rounding (a flat window included): TA-Lib reads 0; FlintTrade
            // divides the rounding error.
            rule: Rule::Except(|d, i, p| {
                d.window(i, p).is_some_and(|w| {
                    let mean = w.map(|j| d.typical(j)).sum::<f64>() / p as f64;
                    (d.typical(i) - mean).abs() <= 1e-12 * mean.abs()
                })
            }),
        },
        Case {
            code: "true_range",
            output: "values",
            params: none,
            talib: |d, _| {
                let [o] = talib(d.close.len(), |e, [o]| {
                    Core::new().trange(0, e, &d.high, &d.low, &d.close, o)
                });
                o
            },
            rule: Rule::All,
        },
        Case {
            code: "atr",
            output: "values",
            params: period,
            talib: |d, p| {
                let [o] = talib(d.close.len(), |e, [o]| {
                    Core::new().atr(0, e, &d.high, &d.low, &d.close, p as i32, o)
                });
                o
            },
            rule: Rule::Settled(None),
        },
        Case {
            code: "adx",
            output: "values",
            params: period,
            talib: |d, p| {
                let [o] = talib(d.close.len(), |e, [o]| {
                    Core::new().adx(0, e, &d.high, &d.low, &d.close, p as i32, o)
                });
                o
            },
            rule: Rule::Settled(None),
        },
        Case {
            code: "dmi",
            output: "plus",
            params: period,
            talib: |d, p| {
                let [o] = talib(d.close.len(), |e, [o]| {
                    Core::new().plus_di(0, e, &d.high, &d.low, &d.close, p as i32, o)
                });
                o
            },
            rule: Rule::Settled(None),
        },
        Case {
            code: "dmi",
            output: "minus",
            params: period,
            talib: |d, p| {
                let [o] = talib(d.close.len(), |e, [o]| {
                    Core::new().minus_di(0, e, &d.high, &d.low, &d.close, p as i32, o)
                });
                o
            },
            rule: Rule::Settled(None),
        },
        Case {
            code: "mfi",
            output: "values",
            params: period,
            talib: |d, p| {
                let [o] = talib(d.close.len(), |e, [o]| {
                    Core::new().mfi(0, e, &d.high, &d.low, &d.close, &d.volume, p as i32, o)
                });
                o
            },
            // No money flow either way: TA-Lib 0, FlintTrade 100. A typical
            // price equal to the previous one up to rounding: unchanged in
            // TA-Lib, up or down in FlintTrade.
            rule: Rule::Except(|d, i, p| {
                i >= p && {
                    let mut flow = 0.0;
                    for j in i + 1 - p..=i {
                        let (now, before) = (d.typical(j), d.typical(j - 1));
                        if now != before
                            && (now - before).abs() <= 1e-14 * (now.abs() + before.abs())
                        {
                            return true;
                        }
                        if now != before {
                            flow += now * d.volume[j];
                        }
                    }
                    flow == 0.0
                }
            }),
        },
        Case {
            code: "obv",
            output: "values",
            params: none,
            // TA-Lib starts at the first bar's volume, FlintTrade at 0.
            talib: |d, _| {
                let [o] = talib(d.close.len(), |e, [o]| {
                    Core::new().obv(0, e, &d.close, &d.volume, o)
                });
                o.iter().map(|v| v - d.volume[0]).collect()
            },
            rule: Rule::All,
        },
        Case {
            code: "ad",
            output: "values",
            params: none,
            // TA-Lib counts the first bar's flow, FlintTrade starts at 0
            // (RUST.md, signed-off differences).
            talib: |d, _| {
                let [o] = talib(d.close.len(), |e, [o]| {
                    Core::new().ad(0, e, &d.high, &d.low, &d.close, &d.volume, o)
                });
                let range = d.high[0] - d.low[0];
                let first = if range != 0.0 {
                    ((d.close[0] - d.low[0]) - (d.high[0] - d.close[0])) / range * d.volume[0]
                } else {
                    0.0
                };
                o.iter().map(|v| v - first).collect()
            },
            rule: Rule::All,
        },
    ]
}

/// TA-Lib's EMA of `values`, from its first value on, NaN before it.
fn ema_from_first(values: &[f64], period: usize) -> Vec<f64> {
    let mut out = vec![f64::NAN; values.len()];
    if let Some(start) = values.iter().position(|v| !v.is_nan()) {
        out[start..].copy_from_slice(&ema(&values[start..], period));
    }
    out
}

fn trix(d: &Ohlcv, p: usize) -> Vec<f64> {
    let logs: Vec<f64> = d.close.iter().map(|c| c.ln()).collect();
    let [percent] = talib(logs.len(), |e, [o]| {
        Core::new().trix(0, e, &logs, p as i32, o)
    });
    let triple = ema_from_first(&ema_from_first(&ema(&logs, p), p), p);
    let mut out = vec![f64::NAN; logs.len()];
    for i in 1..logs.len() {
        if !percent[i].is_nan() {
            out[i] = percent[i] / 100.0 * triple[i - 1] * 10_000.0;
        }
    }
    out
}

fn bbands(d: &Ohlcv, p: usize) -> [Vec<f64>; 3] {
    talib(d.close.len(), |e, [u, m, l]| {
        Core::new().bbands(0, e, &d.close, p as i32, 2.0, 2.0, MAType::SMA, u, m, l)
    })
}

fn stochf(d: &Ohlcv, p: usize) -> [Vec<f64>; 2] {
    talib(d.close.len(), |e, [k, dd]| {
        Core::new().stochf(
            0,
            e,
            &d.high,
            &d.low,
            &d.close,
            p as i32,
            3,
            MAType::SMA,
            k,
            dd,
        )
    })
}

fn close_enough(a: f64, b: f64, tolerance: f64) -> bool {
    (a - b).abs() <= tolerance * 1f64.max(a.abs()).max(b.abs())
}

/// Compares one case at one period; returns the problem, if any, and how
/// many values were compared.
fn check(case: &Case, d: &Ohlcv, p: usize) -> (Option<String>, usize) {
    if matches!(case.rule, Rule::OddPeriod) && p.is_multiple_of(2) {
        return (None, 0);
    }
    let label = format!("{}.{} at period {p}", case.code, case.output);
    let reference = (case.talib)(d, p);
    let bars = Bars {
        open: &d.close,
        high: &d.high,
        low: &d.low,
        close: &d.close,
        volume: &d.volume,
        anchors: None,
    };
    let params = (case.params)(p as f64);
    let got = match catalogue::compute(case.code, &bars, Params(&params)) {
        Ok(got) => got,
        Err(e) if reference.iter().any(|v| !v.is_nan()) => {
            return (
                Some(format!("{label}: refused ({}), TA-Lib computes", e.code())),
                0,
            );
        }
        Err(_) => return (None, 0),
    };
    let Some((_, Series::Values(values))) = got.iter().find(|(name, _)| *name == case.output)
    else {
        panic!("{label}: no output");
    };
    let mut from = 0;
    let tolerance = if case.code == "mfi" {
        MFI_TOLERANCE
    } else {
        TOLERANCE
    };
    let mut compared = 0;
    for (i, (&a, &b)) in values.iter().zip(&reference).enumerate() {
        match case.rule {
            Rule::Settled(restart) => {
                if b.is_nan() || restart.is_some_and(|f| f(d, i, p)) {
                    from = i + SETTLED * p;
                }
                if i < from {
                    continue;
                }
            }
            Rule::Except(leaves) if leaves(d, i, p) => continue,
            _ => {}
        }
        if b.is_nan() {
            continue;
        }
        if !close_enough(a, b, tolerance) {
            return (
                Some(format!("{label}, bar {i}: FlintTrade {a}, TA-Lib {b}")),
                compared,
            );
        }
        compared += 1;
    }
    (None, compared)
}

fn recorded() -> Vec<(String, Ohlcv)> {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/indicators/series.json");
    let file: Value =
        serde_json::from_str(&fs::read_to_string(path).expect("series")).expect("json");
    let floats = |v: &Value| -> Vec<f64> {
        v.as_array()
            .expect("array")
            .iter()
            .map(|x| x.as_f64().unwrap_or(f64::NAN))
            .collect()
    };
    file["series"]
        .as_array()
        .expect("series")
        .iter()
        .map(|s| {
            (
                s["name"].as_str().expect("name").to_owned(),
                Ohlcv {
                    high: floats(&s["high"]),
                    low: floats(&s["low"]),
                    close: floats(&s["close"]),
                    volume: floats(&s["volume"]),
                },
            )
        })
        .collect()
}

/// A 2,000-bar walk on a 0.05 tick, long enough for every case to settle.
fn walk() -> Ohlcv {
    let mut state: u64 = 0x2545_f491_4f6c_dd1d;
    let mut next = |n: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % n
    };
    let mut d = Ohlcv {
        high: vec![],
        low: vec![],
        close: vec![],
        volume: vec![],
    };
    let mut price = 1000.0_f64;
    for _ in 0..2000 {
        price = (price + (next(41) as f64 - 20.0) * 0.05).max(1.0);
        d.close.push(price);
        d.high.push(price + next(100) as f64 * 0.05);
        d.low.push((price - next(100) as f64 * 0.05).max(0.5));
        d.volume.push(next(10_000) as f64);
    }
    d
}

#[test]
fn agrees_with_talib_at_every_period() {
    let mut series = recorded();
    series.push(("walk".to_owned(), walk()));
    let mut problems = Vec::new();
    let mut compared = BTreeMap::new();
    for case in cases() {
        let count: &mut usize = compared
            .entry(format!("{}.{}", case.code, case.output))
            .or_default();
        for (name, d) in &series {
            for p in 2..=40 {
                let (problem, n) = check(&case, d, p);
                *count += n;
                problems.extend(problem.map(|p| format!("{name}: {p}")));
            }
        }
    }
    assert!(
        problems.is_empty(),
        "{} problems:\n{}",
        problems.len(),
        problems.join("\n")
    );
    for (case, n) in compared {
        assert!(n > 30_000, "{case}: only {n} values compared");
    }
}

/// Bars with positive prices on a 0.05 tick, some flat bars and some zero
/// volume.
fn bars() -> impl Strategy<Value = Ohlcv> {
    prop::collection::vec(
        (
            -300i32..300,
            0u32..200,
            0u32..200,
            prop_oneof![Just(0u32), 1u32..10_000],
            prop::bool::weighted(0.1),
        ),
        1..1500,
    )
    .prop_map(|steps| {
        let mut d = Ohlcv {
            high: vec![],
            low: vec![],
            close: vec![],
            volume: vec![],
        };
        let mut price = 1000.0_f64;
        for (step, up, down, volume, flat) in steps {
            let (up, down) = if flat {
                (0, 0)
            } else {
                price = (price + f64::from(step) * 0.05).max(1.0);
                (up, down)
            };
            d.close.push(price);
            d.high.push(price + f64::from(up) * 0.05);
            d.low.push((price - f64::from(down) * 0.05).max(0.5));
            d.volume.push(f64::from(volume));
        }
        d
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn agrees_with_talib_on_random_bars(d in bars(), p in 2usize..=30) {
        for case in cases() {
            let (problem, _) = check(&case, &d, p);
            prop_assert!(problem.is_none(), "{}", problem.unwrap_or_default());
        }
    }
}
