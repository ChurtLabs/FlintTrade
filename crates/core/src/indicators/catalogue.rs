//! Every indicator by its stable code, with named parameters and named
//! outputs, for callers that pick indicators at run time (the indicator
//! route, the Python bindings, the vector tests).
//!
//! Parameter names and defaults are those of FlintTrade's indicator package
//! (the route's period defaults where it has its own). A parameter the
//! indicator does not take is refused, so a typo cannot fall back to a
//! default silently.

use super::average::{self, EmaSeed, EnvelopeAverage};
use super::momentum::{self, KstParams, SqueezeParams};
use super::{IndicatorError, IndicatorResult, swing, trend, volatility, volume};

/// The bars an indicator reads. Indicators that do not use a series ignore
/// it; series that are used must be the same length.
#[derive(Debug, Clone, Copy, Default)]
pub struct Bars<'a> {
    /// Opens (unused by today's indicators; kept for the bar shape).
    pub open: &'a [f64],
    /// Highs.
    pub high: &'a [f64],
    /// Lows.
    pub low: &'a [f64],
    /// Closes.
    pub close: &'a [f64],
    /// Volumes.
    pub volume: &'a [f64],
    /// Where VWAP restarts (a new session); `None` for no restarts.
    pub anchors: Option<&'a [bool]>,
}

/// One named output series.
#[derive(Debug, Clone, PartialEq)]
pub enum Series {
    /// Numbers, NaN where there is too little history.
    Values(Vec<f64>),
    /// Flags (trend direction, squeeze on).
    Flags(Vec<bool>),
}

/// Named outputs, in a fixed order per indicator.
pub type Outputs = Vec<(&'static str, Series)>;

/// Named parameters given by the caller.
#[derive(Debug, Clone, Copy)]
pub struct Params<'a>(pub &'a [(&'a str, f64)]);

impl Params<'_> {
    fn check(&self, allowed: &[&str]) -> IndicatorResult<()> {
        if self.0.iter().all(|(k, _)| allowed.contains(k)) {
            Ok(())
        } else {
            Err(IndicatorError::BadParameter)
        }
    }

    fn float(&self, name: &str, default: f64) -> f64 {
        self.0
            .iter()
            .rev()
            .find(|(k, _)| *k == name)
            .map_or(default, |(_, v)| *v)
    }

    fn whole(&self, name: &str, default: usize) -> IndicatorResult<usize> {
        let value = self.float(name, default as f64);
        if value.fract() != 0.0 || !(0.0..=1e9).contains(&value) {
            return Err(IndicatorError::BadParameter);
        }
        Ok(value as usize)
    }

    fn flag(&self, name: &str) -> bool {
        self.float(name, 0.0) != 0.0
    }
}

/// Every code [`compute`] knows, in a stable order.
pub const CODES: &[&str] = &[
    "sma",
    "ema",
    "rma",
    "wma",
    "dema",
    "tema",
    "hull",
    "alma",
    "kama",
    "t3",
    "trima",
    "mcginley_dynamic",
    "vwma",
    "moving_average_envelopes",
    "rsi",
    "macd",
    "stochastic",
    "stoch_rsi",
    "williams_r",
    "cci",
    "roc",
    "mom",
    "trix",
    "awesome_oscillator",
    "squeeze_momentum",
    "fisher_transform",
    "kst",
    "coppock_curve",
    "vortex",
    "chop",
    "laguerre_rsi",
    "linreg",
    "true_range",
    "atr",
    "bollinger_bands",
    "keltner_channels",
    "donchian_channels",
    "chandelier_exit",
    "starc_bands",
    "historical_volatility",
    "adx",
    "dmi",
    "supertrend",
    "parabolic_sar",
    "swing_points",
    "ichimoku",
    "obv",
    "ad",
    "pvt",
    "mfi",
    "cmf",
    "vwap",
    "vwap_bands",
];

/// Codes whose state type [`stream`] can run one bar at a time.
pub const STREAM_CODES: &[&str] = &[
    "sma",
    "ema",
    "rma",
    "wma",
    "rsi",
    "macd",
    "stochastic",
    "laguerre_rsi",
    "atr",
    "bollinger_bands",
    "adx",
    "dmi",
    "supertrend",
    "parabolic_sar",
    "obv",
    "vwap",
    "vwap_bands",
    "hull",
    "vwma",
    "cci",
    "roc",
    "linreg",
    "mfi",
];

fn values(name: &'static str, v: Vec<f64>) -> (&'static str, Series) {
    (name, Series::Values(v))
}

fn flags(name: &'static str, v: Vec<bool>) -> (&'static str, Series) {
    (name, Series::Flags(v))
}

fn three(names: [&'static str; 3], (a, b, c): (Vec<f64>, Vec<f64>, Vec<f64>)) -> Outputs {
    vec![
        values(names[0], a),
        values(names[1], b),
        values(names[2], c),
    ]
}

fn two(names: [&'static str; 2], (a, b): (Vec<f64>, Vec<f64>)) -> Outputs {
    vec![values(names[0], a), values(names[1], b)]
}

fn one(v: Vec<f64>) -> Outputs {
    vec![values("values", v)]
}

const BANDS: [&str; 3] = ["upper", "middle", "lower"];

fn anchors(bars: &Bars<'_>) -> Vec<bool> {
    bars.anchors
        .map_or_else(|| vec![false; bars.close.len()], <[bool]>::to_vec)
}

/// Computes the indicator `code` over `bars`. An unknown code or parameter is
/// [`IndicatorError::BadParameter`].
pub fn compute(code: &str, bars: &Bars<'_>, params: Params<'_>) -> IndicatorResult<Outputs> {
    let p = params;
    let (h, l, c, v) = (bars.high, bars.low, bars.close, bars.volume);
    Ok(match code {
        "sma" | "rma" | "wma" | "dema" | "tema" | "hull" | "trima" => {
            p.check(&["period"])?;
            let period = p.whole("period", 20)?;
            one(match code {
                "sma" => average::sma(c, period)?,
                "rma" => average::rma(c, p.whole("period", 14)?)?,
                "wma" => average::wma(c, period)?,
                "dema" => average::dema(c, period)?,
                "tema" => average::tema(c, period)?,
                "hull" => average::hull(c, period)?,
                _ => average::trima(c, period)?,
            })
        }
        "ema" => {
            p.check(&["period", "first_value_seed"])?;
            let seed = if p.flag("first_value_seed") {
                EmaSeed::FirstValue
            } else {
                EmaSeed::Sma
            };
            one(average::ema_seeded(c, p.whole("period", 20)?, seed)?)
        }
        "alma" => {
            p.check(&["period", "offset", "sigma"])?;
            one(average::alma(
                c,
                p.whole("period", 9)?,
                p.float("offset", 0.85),
                p.float("sigma", 6.0),
            )?)
        }
        "kama" => {
            p.check(&["period", "fast_period", "slow_period"])?;
            one(average::kama(
                c,
                p.whole("period", 10)?,
                p.whole("fast_period", 2)?,
                p.whole("slow_period", 30)?,
            )?)
        }
        "t3" => {
            p.check(&["period", "vfactor"])?;
            one(average::t3(
                c,
                p.whole("period", 5)?,
                p.float("vfactor", 0.7),
            )?)
        }
        "mcginley_dynamic" => {
            p.check(&["period"])?;
            one(average::mcginley_dynamic(c, p.whole("period", 14)?)?)
        }
        "vwma" => {
            p.check(&["period"])?;
            one(average::vwma(c, v, p.whole("period", 20)?)?)
        }
        "moving_average_envelopes" => {
            p.check(&["period", "pct", "ema"])?;
            let average = if p.flag("ema") {
                EnvelopeAverage::Ema
            } else {
                EnvelopeAverage::Sma
            };
            three(
                BANDS,
                average::moving_average_envelopes(
                    c,
                    p.whole("period", 20)?,
                    p.float("pct", 2.5),
                    average,
                )?,
            )
        }
        "rsi" => {
            p.check(&["period"])?;
            one(momentum::rsi(c, p.whole("period", 14)?)?)
        }
        "macd" => {
            p.check(&["fast", "slow", "signal"])?;
            three(
                ["line", "signal", "histogram"],
                momentum::macd(
                    c,
                    p.whole("fast", 12)?,
                    p.whole("slow", 26)?,
                    p.whole("signal", 9)?,
                )?,
            )
        }
        "stochastic" => {
            p.check(&["k_period", "d_period"])?;
            two(
                ["k", "d"],
                momentum::stochastic(h, l, c, p.whole("k_period", 14)?, p.whole("d_period", 3)?)?,
            )
        }
        "stoch_rsi" => {
            p.check(&["rsi_period", "stoch_period", "k_period", "d_period"])?;
            two(
                ["k", "d"],
                momentum::stoch_rsi(
                    c,
                    p.whole("rsi_period", 14)?,
                    p.whole("stoch_period", 14)?,
                    p.whole("k_period", 3)?,
                    p.whole("d_period", 3)?,
                )?,
            )
        }
        "williams_r" | "cci" | "vortex" | "chop" | "adx" | "dmi" | "atr" => {
            p.check(&["period"])?;
            let period = p.whole("period", if code == "cci" { 20 } else { 14 })?;
            match code {
                "williams_r" => one(momentum::williams_r(h, l, c, period)?),
                "cci" => one(momentum::cci(h, l, c, period)?),
                "vortex" => two(["plus", "minus"], momentum::vortex(h, l, c, period)?),
                "chop" => one(momentum::chop(h, l, c, period)?),
                "adx" => one(trend::adx(h, l, c, period)?),
                "dmi" => two(["plus", "minus"], trend::dmi(h, l, c, period)?),
                _ => one(volatility::atr(h, l, c, period)?),
            }
        }
        "roc" | "mom" | "trix" | "linreg" => {
            p.check(&["period"])?;
            match code {
                "roc" => one(momentum::roc(c, p.whole("period", 12)?)?),
                "mom" => one(momentum::mom(c, p.whole("period", 10)?)?),
                "trix" => one(momentum::trix(c, p.whole("period", 18)?)?),
                _ => one(momentum::linreg(c, p.whole("period", 14)?)?),
            }
        }
        "awesome_oscillator" => {
            p.check(&["fast", "slow"])?;
            one(momentum::awesome_oscillator(
                h,
                l,
                p.whole("fast", 5)?,
                p.whole("slow", 34)?,
            )?)
        }
        "squeeze_momentum" => {
            p.check(&["bb_period", "bb_mult", "kc_period", "kc_mult", "mom_period"])?;
            let d = SqueezeParams::default();
            let (m, on) = momentum::squeeze_momentum(
                h,
                l,
                c,
                SqueezeParams {
                    bb_period: p.whole("bb_period", d.bb_period)?,
                    bb_mult: p.float("bb_mult", d.bb_mult),
                    kc_period: p.whole("kc_period", d.kc_period)?,
                    kc_mult: p.float("kc_mult", d.kc_mult),
                    mom_period: p.whole("mom_period", d.mom_period)?,
                },
            )?;
            vec![values("momentum", m), flags("squeeze_on", on)]
        }
        "fisher_transform" => {
            p.check(&["period"])?;
            two(
                ["fisher", "signal"],
                momentum::fisher_transform(h, l, p.whole("period", 9)?)?,
            )
        }
        "kst" => {
            p.check(&["r1", "r2", "r3", "r4", "n1", "n2", "n3", "n4", "signal"])?;
            let d = KstParams::default();
            let kp = KstParams {
                roc: [
                    p.whole("r1", d.roc[0])?,
                    p.whole("r2", d.roc[1])?,
                    p.whole("r3", d.roc[2])?,
                    p.whole("r4", d.roc[3])?,
                ],
                sma: [
                    p.whole("n1", d.sma[0])?,
                    p.whole("n2", d.sma[1])?,
                    p.whole("n3", d.sma[2])?,
                    p.whole("n4", d.sma[3])?,
                ],
                signal: p.whole("signal", d.signal)?,
            };
            two(["line", "signal"], momentum::kst(c, kp)?)
        }
        "coppock_curve" => {
            p.check(&["wma_period", "long_roc_period", "short_roc_period"])?;
            one(momentum::coppock_curve(
                c,
                p.whole("wma_period", 10)?,
                p.whole("long_roc_period", 14)?,
                p.whole("short_roc_period", 11)?,
            )?)
        }
        "laguerre_rsi" => {
            p.check(&["gamma"])?;
            one(momentum::laguerre_rsi(c, p.float("gamma", 0.5)))
        }
        "true_range" => {
            p.check(&[])?;
            one(volatility::true_range(h, l, c)?)
        }
        "bollinger_bands" => {
            p.check(&["period", "std_dev"])?;
            three(
                BANDS,
                volatility::bollinger_bands(c, p.whole("period", 20)?, p.float("std_dev", 2.0))?,
            )
        }
        "keltner_channels" => {
            p.check(&["ema_period", "atr_period", "multiplier"])?;
            three(
                BANDS,
                volatility::keltner_channels(
                    h,
                    l,
                    c,
                    p.whole("ema_period", 20)?,
                    p.whole("atr_period", 10)?,
                    p.float("multiplier", 2.0),
                )?,
            )
        }
        "donchian_channels" => {
            p.check(&["period"])?;
            three(
                BANDS,
                volatility::donchian_channels(h, l, p.whole("period", 20)?)?,
            )
        }
        "chandelier_exit" => {
            p.check(&["period", "multiplier"])?;
            two(
                ["long", "short"],
                volatility::chandelier_exit(
                    h,
                    l,
                    c,
                    p.whole("period", 22)?,
                    p.float("multiplier", 3.0),
                )?,
            )
        }
        "starc_bands" => {
            p.check(&["sma_period", "atr_period", "multiplier"])?;
            three(
                BANDS,
                volatility::starc_bands(
                    h,
                    l,
                    c,
                    p.whole("sma_period", 5)?,
                    p.whole("atr_period", 15)?,
                    p.float("multiplier", 1.33),
                )?,
            )
        }
        "historical_volatility" => {
            p.check(&["period", "annualization"])?;
            let ann = p.whole("annualization", 252)?;
            one(volatility::historical_volatility(
                c,
                p.whole("period", 10)?,
                u32::try_from(ann).map_err(|_| IndicatorError::BadParameter)?,
            )?)
        }
        "supertrend" => {
            p.check(&["period", "multiplier"])?;
            let (st, up) =
                trend::supertrend(h, l, c, p.whole("period", 10)?, p.float("multiplier", 3.0))?;
            vec![values("values", st), flags("uptrend", up)]
        }
        "parabolic_sar" => {
            p.check(&["af_step", "af_max"])?;
            let (sar, up) =
                trend::parabolic_sar(h, l, p.float("af_step", 0.02), p.float("af_max", 0.2))?;
            vec![values("values", sar), flags("uptrend", up)]
        }
        "swing_points" => {
            p.check(&["watches"])?;
            let points = swing::swing_points(h, l, c, p.whole("watches", 2)?)?;
            two(["high", "low"], points)
        }
        "ichimoku" => {
            p.check(&[
                "conversion_period",
                "base_period",
                "span_b_period",
                "displacement",
            ])?;
            let lines = trend::ichimoku(
                h,
                l,
                c,
                p.whole("conversion_period", 9)?,
                p.whole("base_period", 26)?,
                p.whole("span_b_period", 52)?,
                p.whole("displacement", 26)?,
            )?;
            vec![
                values("tenkan", lines.tenkan),
                values("kijun", lines.kijun),
                values("senkou_a", lines.senkou_a),
                values("senkou_b", lines.senkou_b),
                values("chikou", lines.chikou),
            ]
        }
        "obv" | "pvt" => {
            p.check(&[])?;
            one(if code == "obv" {
                volume::obv(c, v)?
            } else {
                volume::pvt(c, v)?
            })
        }
        "ad" => {
            p.check(&[])?;
            one(volume::ad(h, l, c, v)?)
        }
        "mfi" | "cmf" => {
            p.check(&["period"])?;
            one(if code == "mfi" {
                volume::mfi(h, l, c, v, p.whole("period", 14)?)?
            } else {
                volume::cmf(h, l, c, v, p.whole("period", 20)?)?
            })
        }
        "vwap" => {
            p.check(&[])?;
            one(volume::vwap_anchored(h, l, c, v, &anchors(bars))?)
        }
        "vwap_bands" => {
            p.check(&[])?;
            two(
                ["vwap", "sigma"],
                volume::vwap_bands(h, l, c, v, &anchors(bars))?,
            )
        }
        _ => return Err(IndicatorError::BadParameter),
    })
}

/// Runs the state type of `code` one bar at a time over `bars` and returns
/// the same outputs as [`compute`] (NaN where the state returns `None`).
/// Only for [`STREAM_CODES`]; every other code is
/// [`IndicatorError::BadParameter`].
pub fn stream(code: &str, bars: &Bars<'_>, params: Params<'_>) -> IndicatorResult<Outputs> {
    use super::or_nan;
    let p = params;
    let (h, l, c, v) = (bars.high, bars.low, bars.close, bars.volume);
    let n = c.len();
    let nan = || vec![f64::NAN; n];
    Ok(match code {
        "sma" | "ema" | "rma" | "wma" => {
            p.check(&["period", "first_value_seed"])?;
            let period = p.whole("period", if code == "rma" { 14 } else { 20 })?;
            let mut step: Box<dyn FnMut(f64) -> Option<f64>> = match code {
                "sma" => {
                    let mut s = average::Sma::new(period)?;
                    Box::new(move |x| s.update(x))
                }
                "ema" => {
                    let seed = if p.flag("first_value_seed") {
                        EmaSeed::FirstValue
                    } else {
                        EmaSeed::Sma
                    };
                    let mut s = average::Ema::with_seed(period, seed)?;
                    Box::new(move |x| s.update(x))
                }
                "rma" => {
                    let mut s = average::Rma::new(period)?;
                    Box::new(move |x| s.update(x))
                }
                _ => {
                    let mut s = average::Wma::new(period)?;
                    Box::new(move |x| s.update(x))
                }
            };
            one(c.iter().map(|&x| or_nan(step(x))).collect())
        }
        "rsi" => {
            p.check(&["period"])?;
            let mut s = momentum::Rsi::new(p.whole("period", 14)?)?;
            one(c.iter().map(|&x| or_nan(s.update(x))).collect())
        }
        "macd" => {
            p.check(&["fast", "slow", "signal"])?;
            let mut s = momentum::Macd::new(
                p.whole("fast", 12)?,
                p.whole("slow", 26)?,
                p.whole("signal", 9)?,
            )?;
            let (mut a, mut b, mut d) = (nan(), nan(), nan());
            for i in 0..n {
                if let Some(bar) = s.update(c[i]) {
                    a[i] = bar.macd;
                    b[i] = or_nan(bar.signal);
                    d[i] = or_nan(bar.histogram);
                }
            }
            three(["line", "signal", "histogram"], (a, b, d))
        }
        "stochastic" => {
            p.check(&["k_period", "d_period"])?;
            let mut s =
                momentum::Stochastic::new(p.whole("k_period", 14)?, p.whole("d_period", 3)?)?;
            let (mut k, mut d) = (nan(), nan());
            for i in 0..n {
                if let Some(bar) = s.update(h[i], l[i], c[i]) {
                    k[i] = bar.k;
                    d[i] = or_nan(bar.d);
                }
            }
            two(["k", "d"], (k, d))
        }
        "laguerre_rsi" => {
            p.check(&["gamma"])?;
            let mut s = momentum::LaguerreRsi::new(p.float("gamma", 0.5));
            one(c.iter().map(|&x| s.update(x)).collect())
        }
        "atr" => {
            p.check(&["period"])?;
            let mut s = volatility::Atr::new(p.whole("period", 14)?)?;
            one((0..n).map(|i| or_nan(s.update(h[i], l[i], c[i]))).collect())
        }
        "bollinger_bands" => {
            p.check(&["period", "std_dev"])?;
            let mut s =
                volatility::BollingerBands::new(p.whole("period", 20)?, p.float("std_dev", 2.0))?;
            let (mut u, mut m, mut lo) = (nan(), nan(), nan());
            for i in 0..n {
                if let Some(bar) = s.update(c[i]) {
                    u[i] = bar.upper;
                    m[i] = bar.middle;
                    lo[i] = bar.lower;
                }
            }
            three(BANDS, (u, m, lo))
        }
        "adx" | "dmi" => {
            p.check(&["period"])?;
            let mut s = trend::Dmi::new(p.whole("period", 14)?)?;
            let (mut plus, mut minus, mut adx) = (nan(), nan(), nan());
            for i in 0..n {
                if let Some(bar) = s.update(h[i], l[i], c[i]) {
                    plus[i] = bar.plus_di;
                    minus[i] = bar.minus_di;
                    adx[i] = or_nan(bar.adx);
                }
            }
            if code == "adx" {
                one(adx)
            } else {
                two(["plus", "minus"], (plus, minus))
            }
        }
        "supertrend" => {
            p.check(&["period", "multiplier"])?;
            let mut s = trend::Supertrend::new(p.whole("period", 10)?, p.float("multiplier", 3.0))?;
            let (mut st, mut up) = (nan(), vec![true; n]);
            for i in 0..n {
                if let Some(bar) = s.update(h[i], l[i], c[i]) {
                    st[i] = bar.value;
                    up[i] = bar.uptrend;
                }
            }
            vec![values("values", st), flags("uptrend", up)]
        }
        "parabolic_sar" => {
            p.check(&["af_step", "af_max"])?;
            let mut s = trend::ParabolicSar::new(p.float("af_step", 0.02), p.float("af_max", 0.2));
            let (mut sar, mut up) = (nan(), vec![true; n]);
            for i in 0..n {
                if let Some(bar) = s.update(h[i], l[i]) {
                    sar[i] = bar.sar;
                    up[i] = bar.uptrend;
                }
            }
            vec![values("values", sar), flags("uptrend", up)]
        }
        "obv" => {
            p.check(&[])?;
            let mut s = volume::Obv::new();
            one((0..n).map(|i| s.update(c[i], v[i])).collect())
        }
        "vwap" => {
            p.check(&[])?;
            let a = anchors(bars);
            let mut s = volume::Vwap::new();
            one((0..n)
                .map(|i| or_nan(s.update(h[i], l[i], c[i], v[i], a[i])))
                .collect())
        }
        "vwap_bands" => {
            p.check(&[])?;
            let a = anchors(bars);
            let mut s = volume::VwapBands::new();
            let (mut w, mut sg) = (nan(), nan());
            for i in 0..n {
                if let Some(bar) = s.update(h[i], l[i], c[i], v[i], a[i]) {
                    w[i] = bar.vwap;
                    sg[i] = bar.sigma;
                }
            }
            two(["vwap", "sigma"], (w, sg))
        }
        "hull" => {
            p.check(&["period"])?;
            let mut s = average::Hull::new(p.whole("period", 20)?)?;
            one(c.iter().map(|&x| or_nan(s.update(x))).collect())
        }
        "vwma" => {
            p.check(&["period"])?;
            let mut s = average::Vwma::new(p.whole("period", 20)?)?;
            one((0..n).map(|i| or_nan(s.update(c[i], v[i]))).collect())
        }
        "cci" => {
            p.check(&["period"])?;
            let mut s = momentum::Cci::new(p.whole("period", 20)?)?;
            one((0..n).map(|i| or_nan(s.update(h[i], l[i], c[i]))).collect())
        }
        "roc" => {
            p.check(&["period"])?;
            let mut s = momentum::Roc::new(p.whole("period", 12)?)?;
            one(c.iter().map(|&x| or_nan(s.update(x))).collect())
        }
        "linreg" => {
            p.check(&["period"])?;
            let mut s = momentum::Linreg::new(p.whole("period", 14)?)?;
            one(c.iter().map(|&x| or_nan(s.update(x))).collect())
        }
        "mfi" => {
            p.check(&["period"])?;
            let mut s = volume::Mfi::new(p.whole("period", 14)?)?;
            one((0..n)
                .map(|i| or_nan(s.update(h[i], l[i], c[i], v[i])))
                .collect())
        }
        _ => return Err(IndicatorError::BadParameter),
    })
}
