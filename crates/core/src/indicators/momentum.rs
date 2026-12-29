//! Momentum and oscillators: RSI, MACD, stochastics, Williams %R, CCI, ROC,
//! momentum, TRIX, the awesome oscillator, squeeze momentum, the Fisher
//! transform, KST, the Coppock curve, the vortex indicator, the choppiness
//! index, Laguerre RSI and the linear-regression value.

use super::average::{Ema, Sma, ema, sma, wma};
use super::numeric::{self, Window, over_valid, py_max, py_min};
use super::volatility::{atr, bollinger_bands, keltner_channels};
use super::{
    IndicatorError, IndicatorResult, check_len, check_period, check_positive, check_same, or_nan,
};

/// RSI from Wilder's average gain and loss: 100 when there is no loss.
fn rsi_from(avg_gain: f64, avg_loss: f64) -> f64 {
    if avg_loss == 0.0 {
        100.0
    } else {
        let rs = avg_gain / avg_loss;
        100.0 - 100.0 / (1.0 + rs)
    }
}

// ---------------------------------------------------------------------------
// RSI
// ---------------------------------------------------------------------------

/// Wilder's RSI, one bar at a time: the first average gain and loss are the
/// means of the first `period` changes, then each is smoothed with
/// `(previous * (period - 1) + current) / period`.
#[derive(Debug, Clone, PartialEq)]
pub struct Rsi {
    period: usize,
    prev: Option<f64>,
    gains: Vec<f64>,
    losses: Vec<f64>,
    averages: Option<(f64, f64)>,
}

impl Rsi {
    /// A new RSI over `period` changes (at least 1).
    pub fn new(period: usize) -> IndicatorResult<Self> {
        check_period(period, 1)?;
        Ok(Self {
            period,
            prev: None,
            gains: Vec::with_capacity(period),
            losses: Vec::with_capacity(period),
            averages: None,
        })
    }

    /// Adds a close and returns the RSI once `period` changes are in.
    pub fn update(&mut self, close: f64) -> Option<f64> {
        let prev = self.prev.replace(close)?;
        let delta = close - prev;
        let gain = if delta > 0.0 { delta } else { 0.0 };
        let loss = if delta < 0.0 { -delta } else { 0.0 };
        let p = self.period as f64;
        match self.averages {
            Some((g, l)) => {
                let g = (g * (p - 1.0) + gain) / p;
                let l = (l * (p - 1.0) + loss) / p;
                self.averages = Some((g, l));
            }
            None => {
                self.gains.push(gain);
                self.losses.push(loss);
                if self.gains.len() < self.period {
                    return None;
                }
                self.averages = Some((numeric::mean(&self.gains), numeric::mean(&self.losses)));
                self.gains.clear();
                self.losses.clear();
            }
        }
        self.averages.map(|(g, l)| rsi_from(g, l))
    }

    /// Forgets every bar.
    pub fn reset(&mut self) {
        self.prev = None;
        self.gains.clear();
        self.losses.clear();
        self.averages = None;
    }
}

/// Wilder's RSI. Needs `period + 1` closes; the first `period` values are NaN.
pub fn rsi(close: &[f64], period: usize) -> IndicatorResult<Vec<f64>> {
    check_len(close.len(), period + 1)?;
    let mut state = Rsi::new(period)?;
    Ok(close.iter().map(|&c| or_nan(state.update(c))).collect())
}

// ---------------------------------------------------------------------------
// MACD
// ---------------------------------------------------------------------------

/// One bar of MACD.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MacdBar {
    /// Fast EMA less slow EMA.
    pub macd: f64,
    /// EMA of the MACD line, once seeded.
    pub signal: Option<f64>,
    /// MACD less signal, once the signal is seeded.
    pub histogram: Option<f64>,
}

/// MACD, one bar at a time. The signal line is an EMA of the MACD line from
/// its first value.
#[derive(Debug, Clone, PartialEq)]
pub struct Macd {
    fast: Ema,
    slow: Ema,
    signal: Ema,
}

impl Macd {
    /// A new MACD. Every period is at least 1 and `fast` is below `slow`.
    pub fn new(fast: usize, slow: usize, signal: usize) -> IndicatorResult<Self> {
        if fast >= slow {
            return Err(IndicatorError::BadParameter);
        }
        Ok(Self {
            fast: Ema::new(fast)?,
            slow: Ema::new(slow)?,
            signal: Ema::new(signal)?,
        })
    }

    /// Adds a close and returns the MACD once the slow EMA is seeded.
    pub fn update(&mut self, close: f64) -> Option<MacdBar> {
        let fast = self.fast.update(close);
        let slow = self.slow.update(close);
        let macd = fast? - slow?;
        let signal = self.signal.update(macd);
        Some(MacdBar {
            macd,
            signal,
            histogram: signal.map(|s| macd - s),
        })
    }

    /// Forgets every bar.
    pub fn reset(&mut self) {
        self.fast.reset();
        self.slow.reset();
        self.signal.reset();
    }
}

/// MACD: `(line, signal, histogram)`. Needs `slow` closes.
pub fn macd(
    close: &[f64],
    fast: usize,
    slow: usize,
    signal: usize,
) -> IndicatorResult<(Vec<f64>, Vec<f64>, Vec<f64>)> {
    check_len(close.len(), slow)?;
    let mut state = Macd::new(fast, slow, signal)?;
    let n = close.len();
    let (mut line, mut sig, mut hist) = (vec![f64::NAN; n], vec![f64::NAN; n], vec![f64::NAN; n]);
    for (i, &c) in close.iter().enumerate() {
        if let Some(bar) = state.update(c) {
            line[i] = bar.macd;
            sig[i] = or_nan(bar.signal);
            hist[i] = or_nan(bar.histogram);
        }
    }
    Ok((line, sig, hist))
}

// ---------------------------------------------------------------------------
// Stochastics and Williams %R
// ---------------------------------------------------------------------------

/// One bar of the stochastic oscillator.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StochasticBar {
    /// %K: where the close sits in the `k_period` range, 0 to 100 (50 on a
    /// flat range).
    pub k: f64,
    /// %D: the SMA of %K, once seeded.
    pub d: Option<f64>,
}

/// The fast stochastic oscillator, one bar at a time.
#[derive(Debug, Clone, PartialEq)]
pub struct Stochastic {
    highs: Window,
    lows: Window,
    d: Sma,
}

impl Stochastic {
    /// A new oscillator: %K over `k_period` bars, %D over `d_period` values.
    pub fn new(k_period: usize, d_period: usize) -> IndicatorResult<Self> {
        check_period(k_period, 1)?;
        Ok(Self {
            highs: Window::new(k_period),
            lows: Window::new(k_period),
            d: Sma::new(d_period)?,
        })
    }

    /// Adds a bar and returns %K once `k_period` bars are in.
    pub fn update(&mut self, high: f64, low: f64, close: f64) -> Option<StochasticBar> {
        self.highs.push(high);
        self.lows.push(low);
        if !self.highs.is_full() {
            return None;
        }
        let highest = numeric::max(&self.highs.ordered());
        let lowest = numeric::min(&self.lows.ordered());
        let denom = highest - lowest;
        let k = if denom == 0.0 {
            50.0
        } else {
            100.0 * (close - lowest) / denom
        };
        Some(StochasticBar {
            k,
            d: self.d.update(k),
        })
    }
}

/// The fast stochastic oscillator: `(%K, %D)`. Needs `k_period` bars.
pub fn stochastic(
    high: &[f64],
    low: &[f64],
    close: &[f64],
    k_period: usize,
    d_period: usize,
) -> IndicatorResult<(Vec<f64>, Vec<f64>)> {
    let n = check_same(&[high, low, close], k_period)?;
    let mut state = Stochastic::new(k_period, d_period)?;
    let (mut k, mut d) = (vec![f64::NAN; n], vec![f64::NAN; n]);
    for i in 0..n {
        if let Some(bar) = state.update(high[i], low[i], close[i]) {
            k[i] = bar.k;
            d[i] = or_nan(bar.d);
        }
    }
    Ok((k, d))
}

/// Stochastic RSI: `(%K, %D)`, both 0 to 100. The RSI's position in its
/// `stoch_period` range (one half on a flat range), smoothed by a
/// `k_period` SMA and scaled to 100, then a `d_period` SMA of that.
pub fn stoch_rsi(
    close: &[f64],
    rsi_period: usize,
    stoch_period: usize,
    k_period: usize,
    d_period: usize,
) -> IndicatorResult<(Vec<f64>, Vec<f64>)> {
    check_period(stoch_period, 1)?;
    let rsi_values = rsi(close, rsi_period)?;
    let n = close.len();
    let mut raw_k = vec![f64::NAN; n];
    for i in stoch_period - 1..n {
        let window = &rsi_values[i + 1 - stoch_period..=i];
        if window.iter().any(|v| v.is_nan()) {
            continue;
        }
        let lo = numeric::min(window);
        let hi = numeric::max(window);
        let denom = hi - lo;
        raw_k[i] = if denom == 0.0 {
            0.5
        } else {
            (rsi_values[i] - lo) / denom
        };
    }
    let k: Vec<f64> = sma(&raw_k, k_period)?.iter().map(|v| v * 100.0).collect();
    let d = sma(&k, d_period)?;
    Ok((k, d))
}

/// Williams %R over `period` bars, -100 to 0 (-50 on a flat range).
pub fn williams_r(
    high: &[f64],
    low: &[f64],
    close: &[f64],
    period: usize,
) -> IndicatorResult<Vec<f64>> {
    let n = check_same(&[high, low, close], period)?;
    check_period(period, 1)?;
    let mut out = vec![f64::NAN; n];
    for i in period - 1..n {
        let highest = numeric::max(&high[i + 1 - period..=i]);
        let lowest = numeric::min(&low[i + 1 - period..=i]);
        let denom = highest - lowest;
        out[i] = if denom == 0.0 {
            -50.0
        } else {
            -100.0 * (highest - close[i]) / denom
        };
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// CCI, ROC, momentum, TRIX
// ---------------------------------------------------------------------------

/// Commodity Channel Index, one bar at a time.
#[derive(Debug, Clone, PartialEq)]
pub struct Cci {
    typical: Window,
}

impl Cci {
    /// A new index over `period` bars (at least 1).
    pub fn new(period: usize) -> IndicatorResult<Self> {
        check_period(period, 1)?;
        Ok(Self {
            typical: Window::new(period),
        })
    }

    /// Adds a bar and returns the index once `period` bars are in: 0 when
    /// the mean deviation is zero.
    pub fn update(&mut self, high: f64, low: f64, close: f64) -> Option<f64> {
        let tp = (high + low + close) / 3.0;
        self.typical.push(tp);
        if !self.typical.is_full() {
            return None;
        }
        let window = self.typical.ordered();
        let sma_tp = numeric::mean(&window);
        let deviations: Vec<f64> = window.iter().map(|v| (v - sma_tp).abs()).collect();
        let mean_dev = numeric::mean(&deviations);
        Some(if mean_dev != 0.0 {
            (tp - sma_tp) / (0.015 * mean_dev)
        } else {
            0.0
        })
    }
}

/// Commodity Channel Index over `period` bars of typical price (0 when the
/// mean deviation is zero).
pub fn cci(high: &[f64], low: &[f64], close: &[f64], period: usize) -> IndicatorResult<Vec<f64>> {
    let n = check_same(&[high, low, close], period)?;
    let mut state = Cci::new(period)?;
    Ok((0..n)
        .map(|i| or_nan(state.update(high[i], low[i], close[i])))
        .collect())
}

/// Rate of change in percent, one bar at a time.
#[derive(Debug, Clone, PartialEq)]
pub struct Roc {
    earlier: Window,
}

impl Roc {
    /// A new rate of change over `period` bars (at least 1).
    pub fn new(period: usize) -> IndicatorResult<Self> {
        check_period(period, 1)?;
        Ok(Self {
            earlier: Window::new(period),
        })
    }

    /// Adds a bar and returns the change from the close `period` bars
    /// earlier (0 when that close is zero), once there is one.
    pub fn update(&mut self, close: f64) -> Option<f64> {
        let earlier = self.earlier.oldest();
        self.earlier.push(close);
        earlier.map(|prev| {
            if prev != 0.0 {
                (close - prev) / prev * 100.0
            } else {
                0.0
            }
        })
    }
}

/// Rate of change in percent over `period` bars (0 when the earlier close is
/// zero).
pub fn roc(close: &[f64], period: usize) -> IndicatorResult<Vec<f64>> {
    check_len(close.len(), period + 1)?;
    let mut state = Roc::new(period)?;
    Ok(close.iter().map(|&c| or_nan(state.update(c))).collect())
}

/// Momentum: the close less the close `period` bars earlier.
pub fn mom(close: &[f64], period: usize) -> IndicatorResult<Vec<f64>> {
    check_len(close.len(), period + 1)?;
    check_period(period, 1)?;
    let mut out = vec![f64::NAN; close.len()];
    for i in period..close.len() {
        out[i] = close[i] - close[i - period];
    }
    Ok(out)
}

/// TRIX: the one-bar change of a triple EMA of the log close, times 10,000.
/// Every close must be above zero.
pub fn trix(close: &[f64], period: usize) -> IndicatorResult<Vec<f64>> {
    check_len(close.len(), period)?;
    check_positive(close)?;
    let n = close.len();
    let logs: Vec<f64> = close.iter().map(|c| c.ln()).collect();
    let e1 = ema(&logs, period)?;
    let next = |series: &[f64]| -> Option<Vec<f64>> {
        let valid = series.iter().filter(|v| !v.is_nan()).count();
        (valid >= period).then(|| over_valid(series, |v| ema(v, period).expect("period checked")))
    };
    let Some(e2) = next(&e1) else {
        return Ok(vec![f64::NAN; n]);
    };
    let Some(e3) = next(&e2) else {
        return Ok(vec![f64::NAN; n]);
    };
    let mut out = vec![f64::NAN; n];
    for i in 1..n {
        if !e3[i].is_nan() && !e3[i - 1].is_nan() {
            out[i] = (e3[i] - e3[i - 1]) * 10_000.0;
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Awesome oscillator, linear regression, squeeze momentum
// ---------------------------------------------------------------------------

/// Bill Williams' awesome oscillator: SMA(fast) less SMA(slow) of the bar
/// midpoint. `fast` is below `slow`.
pub fn awesome_oscillator(
    high: &[f64],
    low: &[f64],
    fast: usize,
    slow: usize,
) -> IndicatorResult<Vec<f64>> {
    check_same(&[high, low], slow)?;
    check_period(fast, 1)?;
    check_period(slow, 1)?;
    if fast >= slow {
        return Err(IndicatorError::BadParameter);
    }
    let mid: Vec<f64> = high.iter().zip(low).map(|(h, l)| (h + l) / 2.0).collect();
    let fast_sma = sma(&mid, fast)?;
    let slow_sma = sma(&mid, slow)?;
    Ok(fast_sma.iter().zip(&slow_sma).map(|(f, s)| f - s).collect())
}

/// Linear-regression value, one bar at a time: the end point of the
/// least-squares line through the last `period` values.
#[derive(Debug, Clone, PartialEq)]
pub struct Linreg {
    window: Window,
    /// Each place in the window less the middle one.
    offsets: Vec<f64>,
    spread: f64,
}

impl Linreg {
    /// A new line over `period` bars (at least 2).
    pub fn new(period: usize) -> IndicatorResult<Self> {
        check_period(period, 2)?;
        let x: Vec<f64> = (0..period).map(|i| i as f64).collect();
        let x_mean = numeric::mean(&x);
        let offsets: Vec<f64> = x.iter().map(|v| v - x_mean).collect();
        let squares: Vec<f64> = offsets.iter().map(|v| v * v).collect();
        Ok(Self {
            window: Window::new(period),
            spread: numeric::sum(&squares),
            offsets,
        })
    }

    /// Adds a bar and returns the line's end point once `period` bars are in.
    pub fn update(&mut self, value: f64) -> Option<f64> {
        self.window.push(value);
        if !self.window.is_full() {
            return None;
        }
        let y = self.window.ordered();
        let y_mean = numeric::mean(&y);
        let products: Vec<f64> = self
            .offsets
            .iter()
            .zip(&y)
            .map(|(x, v)| x * (v - y_mean))
            .collect();
        let slope = numeric::sum(&products) / self.spread;
        self.offsets.last().map(|last| y_mean + slope * last)
    }
}

/// Linear-regression value: the end point of the least-squares line through
/// the last `period` values (at least 2).
pub fn linreg(values: &[f64], period: usize) -> IndicatorResult<Vec<f64>> {
    check_len(values.len(), 1)?;
    let mut state = Linreg::new(period)?;
    Ok(values.iter().map(|&v| or_nan(state.update(v))).collect())
}

/// The parameters of [`squeeze_momentum`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SqueezeParams {
    /// Bollinger period (20).
    pub bb_period: usize,
    /// Bollinger width in deviations (2.0).
    pub bb_mult: f64,
    /// Keltner EMA and ATR period (20).
    pub kc_period: usize,
    /// Keltner width in ATRs (1.5).
    pub kc_mult: f64,
    /// Momentum window (12).
    pub mom_period: usize,
}

impl Default for SqueezeParams {
    fn default() -> Self {
        Self {
            bb_period: 20,
            bb_mult: 2.0,
            kc_period: 20,
            kc_mult: 1.5,
            mom_period: 12,
        }
    }
}

/// Squeeze momentum (LazyBear): `(momentum, squeeze_on)`. The squeeze is on
/// while the Bollinger Bands sit inside the Keltner Channels; momentum is the
/// linear-regression value of the close's distance from the midline of the
/// range and its SMA.
pub fn squeeze_momentum(
    high: &[f64],
    low: &[f64],
    close: &[f64],
    params: SqueezeParams,
) -> IndicatorResult<(Vec<f64>, Vec<bool>)> {
    let SqueezeParams {
        bb_period,
        bb_mult,
        kc_period,
        kc_mult,
        mom_period,
    } = params;
    let n = check_same(
        &[high, low, close],
        bb_period.max(kc_period).max(mom_period),
    )?;
    check_period(mom_period, 1)?;
    let (bb_upper, _, bb_lower) = bollinger_bands(close, bb_period, bb_mult)?;
    let (kc_upper, _, kc_lower) =
        keltner_channels(high, low, close, kc_period, kc_period, kc_mult)?;
    let squeeze_on = (0..n)
        .map(|i| {
            !bb_upper[i].is_nan()
                && !kc_upper[i].is_nan()
                && bb_upper[i] < kc_upper[i]
                && bb_lower[i] > kc_lower[i]
        })
        .collect();
    let sma_close = sma(close, mom_period)?;
    let mut delta = vec![f64::NAN; n];
    for i in mom_period - 1..n {
        if sma_close[i].is_nan() {
            continue;
        }
        let highest = numeric::max(&high[i + 1 - mom_period..=i]);
        let lowest = numeric::min(&low[i + 1 - mom_period..=i]);
        let midline = (highest + lowest + sma_close[i]) / 3.0;
        delta[i] = close[i] - midline;
    }
    let valid = delta.iter().filter(|v| !v.is_nan()).count();
    let momentum = if valid >= mom_period {
        let mut failure = None;
        let out = over_valid(&delta, |v| {
            linreg(v, mom_period).unwrap_or_else(|e| {
                failure = Some(e);
                vec![f64::NAN; v.len()]
            })
        });
        if let Some(e) = failure {
            return Err(e);
        }
        out
    } else {
        vec![f64::NAN; n]
    };
    Ok((momentum, squeeze_on))
}

// ---------------------------------------------------------------------------
// Fisher transform, KST, Coppock
// ---------------------------------------------------------------------------

/// Ehlers' Fisher transform of the bar midpoint over `period` bars:
/// `(fisher, signal)`, where the signal is the previous bar's value.
pub fn fisher_transform(
    high: &[f64],
    low: &[f64],
    period: usize,
) -> IndicatorResult<(Vec<f64>, Vec<f64>)> {
    let n = check_same(&[high, low], period)?;
    check_period(period, 1)?;
    let hl2: Vec<f64> = high.iter().zip(low).map(|(h, l)| (h + l) / 2.0).collect();
    let mut fisher = vec![f64::NAN; n];
    let mut signal = vec![f64::NAN; n];
    for i in period - 1..n {
        let window = &hl2[i + 1 - period..=i];
        let hi = numeric::max(window);
        let lo = numeric::min(window);
        let denom = hi - lo;
        let raw = if denom == 0.0 {
            0.0
        } else {
            2.0 * ((hl2[i] - lo) / denom) - 1.0
        };
        let value = py_max(-0.999, py_min(0.999, raw));
        fisher[i] = 0.5 * ((1.0 + value) / (1.0 - value)).ln();
        if i > period - 1 {
            signal[i] = fisher[i - 1];
        }
    }
    Ok((fisher, signal))
}

/// The parameters of [`kst`]: four ROC periods, four SMA periods and the
/// signal period (10, 13, 15, 20; 10, 13, 15, 20; 9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KstParams {
    /// ROC periods.
    pub roc: [usize; 4],
    /// SMA periods for each ROC.
    pub sma: [usize; 4],
    /// Signal SMA period.
    pub signal: usize,
}

impl Default for KstParams {
    fn default() -> Self {
        Self {
            roc: [10, 13, 15, 20],
            sma: [10, 13, 15, 20],
            signal: 9,
        }
    }
}

/// Pring's Know Sure Thing: `(line, signal)`.
pub fn kst(close: &[f64], params: KstParams) -> IndicatorResult<(Vec<f64>, Vec<f64>)> {
    check_len(close.len(), params.roc[3] + params.sma[3])?;
    let n = close.len();
    let mut parts = Vec::with_capacity(4);
    for j in 0..4 {
        parts.push(sma(&roc(close, params.roc[j])?, params.sma[j])?);
    }
    let mut line = vec![f64::NAN; n];
    for (i, slot) in line.iter_mut().enumerate() {
        if parts.iter().all(|p| !p[i].is_nan()) {
            *slot = parts[0][i] + 2.0 * parts[1][i] + 3.0 * parts[2][i] + 4.0 * parts[3][i];
        }
    }
    let valid = line.iter().filter(|v| !v.is_nan()).count();
    let signal = if valid >= params.signal {
        check_period(params.signal, 1)?;
        over_valid(&line, |v| sma(v, params.signal).expect("period checked"))
    } else {
        vec![f64::NAN; n]
    };
    Ok((line, signal))
}

/// The Coppock curve: a `wma_period` WMA of the sum of two ROCs.
pub fn coppock_curve(
    close: &[f64],
    wma_period: usize,
    long_roc_period: usize,
    short_roc_period: usize,
) -> IndicatorResult<Vec<f64>> {
    check_len(close.len(), long_roc_period + wma_period + 1)?;
    let n = close.len();
    let long = roc(close, long_roc_period)?;
    let short = roc(close, short_roc_period)?;
    let combined: Vec<f64> = long
        .iter()
        .zip(&short)
        .map(|(l, s)| {
            if l.is_nan() || s.is_nan() {
                f64::NAN
            } else {
                l + s
            }
        })
        .collect();
    let valid = combined.iter().filter(|v| !v.is_nan()).count();
    if valid < wma_period {
        return Ok(vec![f64::NAN; n]);
    }
    check_period(wma_period, 1)?;
    Ok(over_valid(&combined, |v| {
        wma(v, wma_period).expect("period checked")
    }))
}

// ---------------------------------------------------------------------------
// Vortex and choppiness
// ---------------------------------------------------------------------------

/// The vortex indicator: `(VI+, VI-)` over `period` bars.
pub fn vortex(
    high: &[f64],
    low: &[f64],
    close: &[f64],
    period: usize,
) -> IndicatorResult<(Vec<f64>, Vec<f64>)> {
    let n = check_same(&[high, low, close], period + 1)?;
    check_period(period, 1)?;
    let mut vm_plus = vec![0.0; n];
    let mut vm_minus = vec![0.0; n];
    let mut tr = vec![0.0; n];
    tr[0] = high[0] - low[0];
    for i in 1..n {
        vm_plus[i] = (high[i] - low[i - 1]).abs();
        vm_minus[i] = (low[i] - high[i - 1]).abs();
        tr[i] = py_max(
            py_max(high[i] - low[i], (high[i] - close[i - 1]).abs()),
            (low[i] - close[i - 1]).abs(),
        );
    }
    let mut plus = vec![f64::NAN; n];
    let mut minus = vec![f64::NAN; n];
    for i in period..n {
        let range = i + 1 - period..=i;
        let sum_tr = numeric::sum(&tr[range.clone()]);
        if sum_tr != 0.0 {
            plus[i] = numeric::sum(&vm_plus[range.clone()]) / sum_tr;
            minus[i] = numeric::sum(&vm_minus[range]) / sum_tr;
        }
    }
    Ok((plus, minus))
}

/// The choppiness index over `period` bars, 0 to 100 (NaN on a flat range;
/// every value NaN when `period` is 1).
pub fn chop(high: &[f64], low: &[f64], close: &[f64], period: usize) -> IndicatorResult<Vec<f64>> {
    let n = check_same(&[high, low, close], period + 1)?;
    check_period(period, 1)?;
    let atr1 = atr(high, low, close, 1)?;
    let mut out = vec![f64::NAN; n];
    let log_period = (period as f64).log10();
    if log_period == 0.0 {
        return Ok(out);
    }
    for i in period..n {
        let window = &atr1[i + 1 - period..=i];
        if window.iter().any(|v| v.is_nan()) {
            continue;
        }
        let sum_atr = numeric::sum(window);
        let denom =
            numeric::max(&high[i + 1 - period..=i]) - numeric::min(&low[i + 1 - period..=i]);
        if denom == 0.0 || sum_atr == 0.0 {
            continue;
        }
        out[i] = 100.0 * (sum_atr / denom).log10() / log_period;
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Laguerre RSI
// ---------------------------------------------------------------------------

/// Ehlers' Laguerre RSI, 0 to 1, one bar at a time. The four filter stages
/// start at the first close.
#[derive(Debug, Clone, PartialEq)]
pub struct LaguerreRsi {
    gamma: f64,
    stages: Option<[f64; 4]>,
}

impl LaguerreRsi {
    /// A new filter with damping `gamma` (0.5 in the strategy that uses it).
    pub fn new(gamma: f64) -> Self {
        Self {
            gamma,
            stages: None,
        }
    }

    /// Adds a close and returns the value (0.5 when the stages are equal).
    pub fn update(&mut self, close: f64) -> f64 {
        let g = self.gamma;
        let [p0, p1, p2, p3] = self.stages.unwrap_or([close; 4]);
        let l0 = (1.0 - g) * close + g * p0;
        let l1 = -g * l0 + p0 + g * p1;
        let l2 = -g * l1 + p1 + g * p2;
        let l3 = -g * l2 + p2 + g * p3;
        let (mut cu, mut cd) = (0.0, 0.0);
        for (a, b) in [(l0, l1), (l1, l2), (l2, l3)] {
            if a >= b {
                cu += a - b;
            } else {
                cd += b - a;
            }
        }
        self.stages = Some([l0, l1, l2, l3]);
        let denom = cu + cd;
        if denom != 0.0 { cu / denom } else { 0.5 }
    }
}

/// Laguerre RSI of every close. A series of fewer than two closes is all 0.5,
/// as the strategy helper it comes from returns (the state, which cannot know
/// that no second close is coming, filters the first close).
pub fn laguerre_rsi(close: &[f64], gamma: f64) -> Vec<f64> {
    if close.len() < 2 {
        return vec![0.5; close.len()];
    }
    let mut state = LaguerreRsi::new(gamma);
    close.iter().map(|&c| state.update(c)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rsi_of_a_rising_series_is_100() {
        let close: Vec<f64> = (0..20).map(f64::from).collect();
        let out = rsi(&close, 14).unwrap();
        assert!(out[13].is_nan());
        assert_eq!(out[14], 100.0);
        assert_eq!(out[19], 100.0);
    }

    #[test]
    fn rsi_needs_period_plus_one_closes() {
        assert_eq!(
            rsi(&[1.0; 14], 14),
            Err(IndicatorError::TooShort {
                needed: 15,
                got: 14
            })
        );
    }

    #[test]
    fn macd_refuses_fast_not_below_slow() {
        assert_eq!(
            macd(&[1.0; 30], 26, 12, 9).map(|_| ()),
            Err(IndicatorError::BadParameter)
        );
    }

    #[test]
    fn stochastic_is_fifty_on_a_flat_range() {
        let (k, _) = stochastic(&[5.0; 4], &[5.0; 4], &[5.0; 4], 3, 2).unwrap();
        assert_eq!(k[3], 50.0);
    }

    #[test]
    fn stoch_rsi_is_fifty_on_a_flat_rsi() {
        // Only gains, so the RSI is exactly 100 throughout.
        let mut close: Vec<f64> = (0..20).map(|i| 100.0 + f64::from(i)).collect();
        close.extend(std::iter::repeat_n(119.0, 40));
        let (k, _) = stoch_rsi(&close, 14, 14, 3, 3).unwrap();
        assert_eq!(k[59], 50.0);
    }
}
