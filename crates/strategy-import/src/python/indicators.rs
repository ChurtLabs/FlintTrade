//! The indicators of Backtrader, TA-Lib, pandas-ta and vectorbt, written in our own
//! code language and checked against the libraries' numbers.

use flinttrade_strategy::code;
use flinttrade_strategy::file::Expr;

use super::value::Read;

/// An indicator and how it is worked out.
pub struct Indicator {
    /// Every name it has.
    pub names: &'static str,
    /// Its inputs in order, with their defaults. `source` is one price, and
    /// `open`, `high`, `low`, `close` and `volume` are those of the candle.
    pub inputs: &'static str,
    /// Its lines, in the order the library gives them.
    pub lines: &'static str,
    /// Lines of `name = value`; `average` is the kind asked for by `movav`.
    pub code: &'static str,
    /// How it can differ, in plain words.
    pub note: Option<&'static str>,
}

const fn indicator(
    names: &'static str,
    inputs: &'static str,
    lines: &'static str,
    code: &'static str,
) -> Indicator {
    Indicator {
        names,
        inputs,
        lines,
        code,
        note: None,
    }
}

const fn differs(note: &'static str, mut indicator: Indicator) -> Indicator {
    indicator.note = Some(note);
    indicator
}

pub fn find(table: &'static [Indicator], name: &str) -> Option<&'static Indicator> {
    table
        .iter()
        .find(|indicator| indicator.names.split(' ').any(|own| own == name))
}

impl Indicator {
    pub fn inputs(&self) -> impl Iterator<Item = (&'static str, Option<&'static str>)> {
        self.inputs
            .split(' ')
            .filter(|input| !input.is_empty())
            .map(|input| {
                input
                    .split_once('=')
                    .map_or((input, None), |(name, default)| (name, Some(default)))
            })
    }

    /// Its lines of code, with its averages in place.
    pub fn steps(&self, averages: &[(&str, &str)]) -> Read<Vec<(String, Expr)>> {
        let mut text = String::from("strategy(\"t\", candle=\"5m\", holding=\"overnight\")\n");
        for (input, default) in self.inputs() {
            if input == "source" {
                text += "source = close\n";
            } else if !flinttrade_strategy::words::is_taken(input) {
                let number = default.filter(|default| default.parse::<f64>().is_ok());
                text += &format!("{input} = setting({})\n", number.unwrap_or("2"));
            }
        }
        text += &averages
            .iter()
            .fold(self.code.to_owned(), |code, (own, average)| {
                code.replace(&format!("{own}("), &format!("{average}("))
            });
        text += "\ndef on_candle():\n    pass\n";
        let file =
            code::read(&text).map_err(|_| format!("{} can't be worked out here", self.names))?;
        let own = file.calculations.into_iter();
        Ok(own
            .filter(|calculation| calculation.name != "source")
            .map(|calculation| (calculation.name, calculation.value))
            .collect())
    }
}

const TOUCH: &str = "when two lines only touch and part again, Backtrader and FlintTrade can count the cross on another candle";
const SAR: &str = "its parabolic SAR turns a little differently from TradingView's, which FlintTrade uses, so a few turns fall on another candle";
const TIES: &str = "when two candles share the highest or lowest price, it can count from another one than FlintTrade";
const FIRST: &str = "OpenAlgo starts it from the first candle and FlintTrade from an average, so its first values differ";
pub const CROSS: &str = TOUCH;

#[rustfmt::skip]
pub const BACKTRADER: &[Indicator] = &[
    indicator("SMA SimpleMovingAverage MovingAverageSimple Average Mean", "source period=30", "sma", "sma_ = sma(source, period)"),
    indicator("EMA ExponentialMovingAverage MovingAverageExponential ExponentialSmoothing ExpSmoothing", "source period=30", "ema", "ema_ = ema(source, period)"),
    indicator("SMMA WilderMA MovingAverageSmoothed MovingAverageWilder ModifiedMovingAverage SmoothedMovingAverage", "source period=30", "smma", "smma = rma(source, period)"),
    indicator("WMA WeightedMovingAverage MovingAverageWeighted", "source period=30", "wma", "wma_ = wma(source, period)"),
    indicator("HMA HullMovingAverage HullMA", "source period=30", "hma", "hma = wma(2 * wma(source, floor(period / 2)) - wma(source, period), floor(sqrt(period)))"),
    indicator("DEMA DoubleExponentialMovingAverage MovingAverageDoubleExponential", "source period=30", "dema", "once = ema(source, period)\ndema = 2 * once - ema(once, period)"),
    indicator("TEMA TripleExponentialMovingAverage MovingAverageTripleExponential", "source period=30", "tema", "once = ema(source, period)\ntwice = ema(once, period)\ntema = 3 * once - 3 * twice + ema(twice, period)"),
    indicator("RSI RSI_SMMA RSI_Wilder RelativeStrengthIndex RSI_Safe", "source period=14", "rsi", "rsi_ = rsi(source, period)"),
    indicator("RSI_SMA RSI_Cutler", "source period=14", "rsi", "up = sma(max(source - source[1], 0), period)\ndown = sma(max(source[1] - source, 0), period)\nrsi_ = 100 * up / (up + down)"),
    indicator("RSI_EMA", "source period=14", "rsi", "up = ema(max(source - source[1], 0), period)\ndown = ema(max(source[1] - source, 0), period)\nrsi_ = 100 * up / (up + down)"),
    indicator("MACD", "source period_me1=12 period_me2=26 period_signal=9", "macd signal", "macd_ = macd(source, period_me1, period_me2, period_signal)\nsignal = macd_signal(source, period_me1, period_me2, period_signal)"),
    indicator("MACDHisto MACDHistogram", "source period_me1=12 period_me2=26 period_signal=9", "macd signal histo", "macd_ = macd(source, period_me1, period_me2, period_signal)\nsignal = macd_signal(source, period_me1, period_me2, period_signal)\nhisto = macd_histogram(source, period_me1, period_me2, period_signal)"),
    indicator("ATR AverageTrueRange", "period=14 movav=rma", "atr", "true_range = max(high, close[1]) - min(low, close[1])\natr_ = average(true_range, period)"),
    indicator("TR TrueRange", "", "tr", "tr = max(high, close[1]) - min(low, close[1])"),
    indicator("BollingerBands BBands", "source period=20 devfactor=2.0", "mid top bot", "mid = bollinger_middle(source, period, devfactor)\ntop = bollinger_upper(source, period, devfactor)\nbot = bollinger_lower(source, period, devfactor)"),
    indicator("BollingerBandsPct", "source period=20 devfactor=2.0", "mid top bot pctb", "mid = bollinger_middle(source, period, devfactor)\ntop = bollinger_upper(source, period, devfactor)\nbot = bollinger_lower(source, period, devfactor)\npctb = (source - bot) / (top - bot)"),
    indicator("Stochastic StochasticSlow", "period=14 period_dfast=3 period_dslow=3 movav=sma", "percK percD", "raw = 100 * (close - lowest(low, period)) / (highest(high, period) - lowest(low, period))\npercK = average(raw, period_dfast)\npercD = average(percK, period_dslow)"),
    indicator("StochasticFast", "period=14 period_dfast=3 movav=sma", "percK percD", "percK = 100 * (close - lowest(low, period)) / (highest(high, period) - lowest(low, period))\npercD = average(percK, period_dfast)"),
    indicator("StochasticFull", "period=14 period_dfast=3 period_dslow=3 movav=sma", "percK percD percDSlow", "percK = 100 * (close - lowest(low, period)) / (highest(high, period) - lowest(low, period))\npercD = average(percK, period_dfast)\npercDSlow = average(percD, period_dslow)"),
    indicator("CCI CommodityChannelIndex", "period=20 factor=0.015 movav=sma", "cci", "typical = (high + low + close) / 3\nmiddle = average(typical, period)\ncci = (typical - middle) / (factor * average(abs(typical - middle), period))"),
    indicator("WilliamsR", "period=14", "percR", "percR = -100 * (highest(high, period) - close) / (highest(high, period) - lowest(low, period))"),
    indicator("Momentum", "source period=12", "momentum", "momentum = source - source[period]"),
    indicator("MomentumOscillator MomentumOsc", "source period=12", "momosc", "momosc = 100 * source / source[period]"),
    indicator("ROC RateOfChange", "source period=12", "roc", "roc = (source - source[period]) / source[period]"),
    indicator("ROC100 RateOfChange100", "source period=12", "roc100", "roc100 = 100 * (source - source[period]) / source[period]"),
    indicator("StdDev StandardDeviation", "source period=20", "stddev", "stddev = bollinger_upper(source, period, 1) - bollinger_middle(source, period, 1)"),
    indicator("MeanDev MeanDeviation", "source period=20 movav=sma", "meandev", "middle = average(source, period)\nmeandev = average(abs(source - middle), period)"),
    indicator("Highest MaxN", "source period=1", "highest", "most = highest(source, period)"),
    indicator("Lowest MinN", "source period=1", "lowest", "least = lowest(source, period)"),
    indicator("SumN", "source period=1", "sumn", "sumn = total(source, period)"),
    indicator("Accum CumSum CumulativeSum", "source seed=0.0", "accum", "accum = seed + total_so_far(source)"),
    indicator("ADX AverageDirectionalMovementIndex", "period=14", "adx", "adx_ = adx(period)"),
    indicator("ADXR AverageDirectionalMovementIndexRating", "period=14", "adx adxr", "adx_ = adx(period)\nadxr = (adx_ + adx_[period]) / 2"),
    indicator("DI DirectionalIndicator", "period=14", "plusDI minusDI", "plusDI = plus_di(period)\nminusDI = minus_di(period)"),
    indicator("PlusDI PlusDirectionalIndicator", "period=14", "plusDI", "plusDI = plus_di(period)"),
    indicator("MinusDI MinusDirectionalIndicator", "period=14", "minusDI", "minusDI = minus_di(period)"),
    indicator("DMI DirectionalMovementIndex", "period=14", "adx plusDI minusDI", "adx_ = adx(period)\nplusDI = plus_di(period)\nminusDI = minus_di(period)"),
    indicator("DM DirectionalMovement", "period=14", "adx adxr plusDI minusDI", "adx_ = adx(period)\nadxr = (adx_ + adx_[period]) / 2\nplusDI = plus_di(period)\nminusDI = minus_di(period)"),
    differs(TIES, indicator("AroonUp", "period=14", "aroonup", "aroonup = 100 * (period - candles_since_highest(high, period + 1)) / period")),
    differs(TIES, indicator("AroonDown", "period=14", "aroondown", "aroondown = 100 * (period - candles_since_lowest(low, period + 1)) / period")),
    differs(TIES, indicator("AroonUpDown AroonIndicator", "period=14", "aroonup aroondown", "aroonup = 100 * (period - candles_since_highest(high, period + 1)) / period\naroondown = 100 * (period - candles_since_lowest(low, period + 1)) / period")),
    differs(TIES, indicator("AroonOscillator AroonOsc", "period=14", "aroonosc", "aroonosc = 100 * (candles_since_lowest(low, period + 1) - candles_since_highest(high, period + 1)) / period")),
    indicator("Trix TRIX", "source period=15", "trix", "thrice = ema(ema(ema(source, period), period), period)\ntrix = 100 * (thrice / thrice[1] - 1)"),
    indicator("AwesomeOscillator AwesomeOsc AO", "fast=5 slow=34 movav=sma", "ao", "ao = average((high + low) / 2, fast) - average((high + low) / 2, slow)"),
    indicator("Ichimoku", "tenkan=9 kijun=26 senkou=52 senkou_lead=26", "tenkan_sen kijun_sen senkou_span_a senkou_span_b", "tenkan_sen = (highest(high, tenkan) + lowest(low, tenkan)) / 2\nkijun_sen = (highest(high, kijun) + lowest(low, kijun)) / 2\nsenkou_span_a = ((tenkan_sen + kijun_sen) / 2)[senkou_lead]\nsenkou_span_b = ((highest(high, senkou) + lowest(low, senkou)) / 2)[senkou_lead]"),
    differs(SAR, indicator("PSAR ParabolicSAR", "af=0.02 afmax=0.20", "psar", "psar = sar(af, afmax)")),
];

#[rustfmt::skip]
pub const TALIB: &[Indicator] = &[
    indicator("SMA", "source timeperiod=30", "real", "real = sma(source, timeperiod)"),
    indicator("EMA", "source timeperiod=30", "real", "real = ema(source, timeperiod)"),
    indicator("WMA", "source timeperiod=30", "real", "real = wma(source, timeperiod)"),
    indicator("DEMA", "source timeperiod=30", "real", "once = ema(source, timeperiod)\nreal = 2 * once - ema(once, timeperiod)"),
    indicator("TEMA", "source timeperiod=30", "real", "once = ema(source, timeperiod)\ntwice = ema(once, timeperiod)\nreal = 3 * once - 3 * twice + ema(twice, timeperiod)"),
    indicator("TRIMA", "source timeperiod=30", "real", "real = sma(sma(source, ceil(timeperiod / 2)), floor(timeperiod / 2) + 1)"),
    indicator("RSI", "source timeperiod=14", "real", "real = rsi(source, timeperiod)"),
    differs("TA-Lib starts MACD's faster average later than FlintTrade, so its first values differ a little", indicator("MACD", "source fastperiod=12 slowperiod=26 signalperiod=9", "macd signal hist", "macd_ = macd(source, fastperiod, slowperiod, signalperiod)\nsignal = macd_signal(source, fastperiod, slowperiod, signalperiod)\nhist = macd_histogram(source, fastperiod, slowperiod, signalperiod)")),
    indicator("BBANDS", "source timeperiod nbdevup=2.0 nbdevdn=2.0", "upper middle lower", "middle = bollinger_middle(source, timeperiod, nbdevup)\nupper = bollinger_upper(source, timeperiod, nbdevup)\nlower = bollinger_lower(source, timeperiod, nbdevdn)"),
    indicator("ATR", "high low close timeperiod=14", "real", "true_range = max(high, close[1]) - min(low, close[1])\nreal = rma(true_range, timeperiod)"),
    indicator("NATR", "high low close timeperiod=14", "real", "true_range = max(high, close[1]) - min(low, close[1])\nreal = 100 * rma(true_range, timeperiod) / close"),
    indicator("TRANGE", "high low close", "real", "real = max(high, close[1]) - min(low, close[1])"),
    differs("TA-Lib starts it a little differently, so its first values are not the same", indicator("ADX", "high low close timeperiod=14", "real", "real = adx(timeperiod)")),
    differs("TA-Lib starts it a little differently, so its first values are not the same", indicator("PLUS_DI", "high low close timeperiod=14", "real", "real = plus_di(timeperiod)")),
    differs("TA-Lib starts it a little differently, so its first values are not the same", indicator("MINUS_DI", "high low close timeperiod=14", "real", "real = minus_di(timeperiod)")),
    indicator("CCI", "high low close timeperiod=14", "real", "typical = (high + low + close) / 3\nreal = (typical - sma(typical, timeperiod)) / (0.015 * mean_deviation(typical, timeperiod))"),
    indicator("MOM", "source timeperiod=10", "real", "real = source - source[timeperiod]"),
    indicator("ROC", "source timeperiod=10", "real", "real = 100 * (source - source[timeperiod]) / source[timeperiod]"),
    indicator("ROCP", "source timeperiod=10", "real", "real = (source - source[timeperiod]) / source[timeperiod]"),
    indicator("ROCR", "source timeperiod=10", "real", "real = source / source[timeperiod]"),
    indicator("STOCH", "high low close fastk_period=5 slowk_period=3 slowk_matype=0 slowd_period=3 slowd_matype=0", "slowk slowd", "raw = 100 * (close - lowest(low, fastk_period)) / (highest(high, fastk_period) - lowest(low, fastk_period))\nslowk = sma(raw, slowk_period)\nslowd = sma(slowk, slowd_period)"),
    indicator("STOCHF", "high low close fastk_period=5 fastd_period=3 fastd_matype=0", "fastk fastd", "fastk = 100 * (close - lowest(low, fastk_period)) / (highest(high, fastk_period) - lowest(low, fastk_period))\nfastd = sma(fastk, fastd_period)"),
    indicator("WILLR", "high low close timeperiod=14", "real", "real = -100 * (highest(high, timeperiod) - close) / (highest(high, timeperiod) - lowest(low, timeperiod))"),
    indicator("MAX", "source timeperiod=30", "real", "real = highest(source, timeperiod)"),
    indicator("MIN", "source timeperiod=30", "real", "real = lowest(source, timeperiod)"),
    indicator("SUM", "source timeperiod=30", "real", "real = total(source, timeperiod)"),
    indicator("STDDEV", "source timeperiod=5 nbdev=1.0", "real", "real = bollinger_upper(source, timeperiod, nbdev) - bollinger_middle(source, timeperiod, nbdev)"),
    indicator("VAR", "source timeperiod=5 nbdev=1.0", "real", "spread = bollinger_upper(source, timeperiod, 1) - bollinger_middle(source, timeperiod, 1)\nreal = spread * spread"),
    indicator("MFI", "high low close volume timeperiod=14", "real", "typical = (high + low + close) / 3\nturn = sign(change(typical, 1))\nup = total(typical * volume * max(turn, 0), timeperiod)\ndown = total(typical * volume * max(0 - turn, 0), timeperiod)\nreal = 100 * up / (up + down)"),
    indicator("LINEARREG", "source timeperiod=14", "real", "real = 3 * wma(source, timeperiod) - 2 * sma(source, timeperiod)"),
    indicator("MIDPOINT", "source timeperiod=14", "real", "real = (highest(source, timeperiod) + lowest(source, timeperiod)) / 2"),
    indicator("MIDPRICE", "high low timeperiod=14", "real", "real = (highest(high, timeperiod) + lowest(low, timeperiod)) / 2"),
    indicator("AVGPRICE", "open high low close", "real", "real = (open + high + low + close) / 4"),
    indicator("MEDPRICE", "high low", "real", "real = (high + low) / 2"),
    indicator("TYPPRICE", "high low close", "real", "real = (high + low + close) / 3"),
    indicator("WCLPRICE", "high low close", "real", "real = (high + low + 2 * close) / 4"),
    differs(SAR, indicator("SAR", "high low acceleration=0.02 maximum=0.2", "real", "real = sar(acceleration, maximum)")),
    differs(TIES, indicator("AROON", "high low timeperiod=14", "aroondown aroonup", "aroondown = 100 * (timeperiod - candles_since_lowest(low, timeperiod + 1)) / timeperiod\naroonup = 100 * (timeperiod - candles_since_highest(high, timeperiod + 1)) / timeperiod")),
    differs(TIES, indicator("AROONOSC", "high low timeperiod=14", "real", "real = 100 * (candles_since_lowest(low, timeperiod + 1) - candles_since_highest(high, timeperiod + 1)) / timeperiod")),
];

/// Names in lower case are the functions, the last name is what its column
/// starts with.
#[rustfmt::skip]
pub const PANDAS_TA: &[Indicator] = &[
    indicator("sma SMA", "source length=10", "real", "real = sma(source, length)"),
    indicator("ema EMA", "source length=10", "real", "real = ema(source, length)"),
    indicator("wma WMA", "source length=10", "real", "real = wma(source, length)"),
    indicator("hma HMA", "source length=10", "real", "real = wma(2 * wma(source, floor(length / 2)) - wma(source, length), floor(sqrt(length)))"),
    indicator("dema DEMA", "source length=10", "real", "once = ema(source, length)\nreal = 2 * once - ema(once, length)"),
    indicator("tema TEMA", "source length=10", "real", "once = ema(source, length)\ntwice = ema(once, length)\nreal = 3 * once - 3 * twice + ema(twice, length)"),
    differs("pandas-ta starts it from the first value and FlintTrade from an average, so its first values differ", indicator("rma RMA", "source length=10", "real", "real = rma(source, length)")),
    indicator("rsi RSI", "source length=14", "real", "real = rsi(source, length)"),
    indicator("atr ATRr", "high low close length=14", "real", "true_range = max(high, close[1]) - min(low, close[1])\nreal = rma(true_range, length)"),
    indicator("natr NATR", "high low close length=14", "real", "true_range = max(high, close[1]) - min(low, close[1])\nreal = 100 * rma(true_range, length) / close"),
    indicator("true_range TRUERANGE", "high low close", "real", "real = max(high, close[1]) - min(low, close[1])"),
    differs("TA-Lib starts MACD's faster average later than FlintTrade, so its first values differ a little", indicator("macd MACD", "source fast=12 slow=26 signal=9", "MACD MACDh MACDs", "MACD = macd(source, fast, slow, signal)\nMACDh = macd_histogram(source, fast, slow, signal)\nMACDs = macd_signal(source, fast, slow, signal)")),
    indicator("bbands BB", "source length=5 lower_std=2.0 upper_std=2.0", "BBL BBM BBU BBB BBP", "BBL = bollinger_lower(source, length, lower_std)\nBBM = bollinger_middle(source, length, lower_std)\nBBU = bollinger_upper(source, length, upper_std)\nBBB = 100 * (BBU - BBL) / BBM\nBBP = (source - BBL) / (BBU - BBL)"),
    differs("TA-Lib starts it a little differently, so its first values are not the same", indicator("stoch STOCH", "high low close k=14 d=3 smooth_k=3", "STOCHk STOCHd STOCHh", "raw = 100 * (close - lowest(low, k)) / (highest(high, k) - lowest(low, k))\nSTOCHk = sma(raw, smooth_k)\nSTOCHd = sma(STOCHk, d)\nSTOCHh = STOCHk - STOCHd")),
    differs("TA-Lib starts it a little differently, so its first values are not the same", indicator("adx ADX", "high low close length=14", "ADX", "ADX = adx(length)")),
    indicator("cci CCI", "high low close length=14", "real", "typical = (high + low + close) / 3\nreal = (typical - sma(typical, length)) / (0.015 * mean_deviation(typical, length))"),
    indicator("mfi MFI", "high low close volume length=14", "real", "typical = (high + low + close) / 3\nturn = sign(change(typical, 1))\nup = total(typical * volume * max(turn, 0), length)\ndown = total(typical * volume * max(0 - turn, 0), length)\nreal = 100 * up / (up + down)"),
    indicator("roc ROC", "source length=10", "real", "real = 100 * (source - source[length]) / source[length]"),
    indicator("mom MOM", "source length=10", "real", "real = source - source[length]"),
    indicator("willr WILLR", "high low close length=14", "real", "real = -100 * (highest(high, length) - close) / (highest(high, length) - lowest(low, length))"),
    differs("TA-Lib starts it a little differently, so its first values are not the same", indicator("supertrend SUPERT", "high low close length=7 multiplier=3.0", "SUPERT SUPERTd SUPERTl SUPERTs", "SUPERT = supertrend(length, multiplier)\nup = supertrend_up(length, multiplier)\nSUPERTd = 1 if up else -1\nSUPERTl = SUPERT if up else None\nSUPERTs = None if up else SUPERT")),
    indicator("donchian DC", "high low lower_length=20 upper_length=20", "DCL DCM DCU", "DCL = lowest(low, lower_length)\nDCU = highest(high, upper_length)\nDCM = (DCL + DCU) / 2"),
    indicator("ao AO", "high low fast=5 slow=34", "real", "real = sma((high + low) / 2, fast) - sma((high + low) / 2, slow)"),
    indicator("hl2 HL2", "high low", "real", "real = (high + low) / 2"),
    indicator("hlc3 HLC3", "high low close", "real", "real = (high + low + close) / 3"),
    indicator("ohlc4 OHLC4", "open high low close", "real", "real = (open + high + low + close) / 4"),
];

#[rustfmt::skip]
pub const VECTORBT: &[Indicator] = &[
    indicator("MA", "source window ewm=False", "ma", "ma = ewm(source, window)"),
    indicator("MSTD", "source window ewm=False", "mstd", "mstd = bollinger_upper(source, window, 1) - bollinger_middle(source, window, 1)"),
    indicator("BBANDS", "source window=20 ewm=False alpha=2", "middle upper lower percent_b bandwidth", "middle = bollinger_middle(source, window, alpha)\nupper = bollinger_upper(source, window, alpha)\nlower = bollinger_lower(source, window, alpha)\npercent_b = (source - lower) / (upper - lower)\nbandwidth = (upper - lower) / middle"),
    indicator("RSI", "source window=14 ewm=False", "rsi", "up = ewm(max(source - source[1], 0), window)\ndown = ewm(max(source[1] - source, 0), window)\nrsi_ = 100 * up / (up + down)"),
    indicator("STOCH", "high low close k_window=14 d_window=3 d_ewm=False", "percent_k percent_d", "percent_k = 100 * (close - lowest(low, k_window)) / (highest(high, k_window) - lowest(low, k_window))\npercent_d = d_ewm(percent_k, d_window)"),
    indicator("MACD", "source fast_window=12 slow_window=26 signal_window=9 macd_ewm=False signal_ewm=False", "macd signal hist", "macd_ = macd_ewm(source, fast_window) - macd_ewm(source, slow_window)\nsignal = signal_ewm(macd_, signal_window)\nhist = macd_ - signal"),
    indicator("ATR", "high low close window=14 ewm=True", "tr atr", "tr = or_else(max(high, close[1]) - min(low, close[1]), high - low)\natr_ = ewm(tr, window)"),
];

/// OpenAlgo's own, from `openalgo.ta`. `source` is its `data`.
#[rustfmt::skip]
pub const OPENALGO: &[Indicator] = &[
    indicator("sma", "source period", "real", "real = sma(source, period)"),
    indicator("ema", "source period", "real", "real = ema(source, period)"),
    indicator("wma", "source period", "real", "real = wma(source, period)"),
    differs("OpenAlgo gives it its first value later than FlintTrade", indicator("dema", "source period", "real", "once = ema(source, period)\nreal = 2 * once - ema(once, period)")),
    differs("OpenAlgo gives it its first value later than FlintTrade", indicator("tema", "source period", "real", "once = ema(source, period)\ntwice = ema(once, period)\nreal = 3 * once - 3 * twice + ema(twice, period)")),
    indicator("hma", "source period", "real", "real = wma(2 * wma(source, floor(period / 2)) - wma(source, period), floor(sqrt(period)))"),
    indicator("zlema", "source period", "real", "lag = floor((period - 1) / 2)\nreal = ema(or_else(source + (source - source[lag]), source), period)"),
    indicator("vwma", "source volume period", "real", "real = total(source * volume, period) / total(volume, period)"),
    indicator("alma", "source period=21 offset=0.85 sigma=6.0", "real", "real = alma(source, period, offset, sigma)"),
    indicator("trima", "source period=20", "real", "real = sma(sma(source, ceil(period / 2)), floor(period / 2) + 1)"),
    indicator("rsi", "source period=14", "real", "real = rsi(source, period)"),
    indicator("macd", "source fast_period=12 slow_period=26 signal_period=9", "macd signal hist", "macd_ = ema(source, fast_period) - ema(source, slow_period)\nsignal = ema(macd_, signal_period)\nhist = macd_ - signal"),
    indicator("bbands", "source period=20 std_dev=2.0", "upper middle lower", "middle = bollinger_middle(source, period, std_dev)\nupper = bollinger_upper(source, period, std_dev)\nlower = bollinger_lower(source, period, std_dev)"),
    indicator("bbpercent", "source period=20 std_dev=2.0", "real", "lower = bollinger_lower(source, period, std_dev)\nreal = (source - lower) / (bollinger_upper(source, period, std_dev) - lower)"),
    differs(FIRST, indicator("atr", "high low close period=14", "real", "true_range = max(high, close[1]) - min(low, close[1])\nreal = rma(true_range, period)")),
    differs(FIRST, indicator("natr", "high low close period=14", "real", "true_range = max(high, close[1]) - min(low, close[1])\nreal = 100 * rma(true_range, period) / close")),
    indicator("true_range", "high low close", "real", "real = or_else(max(high, close[1]) - min(low, close[1]), high - low)"),
    indicator("supertrend", "high low close period=10 multiplier=3.0", "supertrend direction", "supertrend_ = supertrend(period, multiplier, 1)\ndirection = None if is_missing(supertrend_) else -1 if supertrend_up(period, multiplier, 1) else 1"),
    differs(FIRST, indicator("adx", "high low close period=14", "plus minus adx", "plus = plus_di(period)\nminus = minus_di(period)\nadx_ = adx(period)")),
    differs(FIRST, indicator("dmi", "high low close period=14", "plus minus", "plus = plus_di(period)\nminus = minus_di(period)")),
    indicator("donchian", "high low period=20", "upper middle lower", "upper = highest(high, period)\nlower = lowest(low, period)\nmiddle = (upper + lower) / 2"),
    differs(FIRST, indicator("keltner", "high low close ema_period=20 atr_period=10 multiplier=2.0", "upper middle lower", "middle = ema(close, ema_period)\nspread = multiplier * atr(atr_period)\nupper = middle + spread\nlower = middle - spread")),
    indicator("stochastic", "high low close k_period=14 smooth_k=3 d_period=3", "k d", "raw = 100 * (close - lowest(low, k_period)) / (highest(high, k_period) - lowest(low, k_period))\nk = sma(raw, smooth_k)\nd = sma(k, d_period)"),
    indicator("stochf", "high low close fastk_period=5 fastd_period=3", "k d", "k = 100 * (close - lowest(low, fastk_period)) / (highest(high, fastk_period) - lowest(low, fastk_period))\nd = sma(k, fastd_period)"),
    differs(FIRST, indicator("stochrsi", "source rsi_period=14 stoch_period=14 k_period=3 d_period=3", "k d", "of = rsi(source, rsi_period)\nraw = 100 * (of - lowest(of, stoch_period)) / (highest(of, stoch_period) - lowest(of, stoch_period))\nk = sma(raw, k_period)\nd = sma(k, d_period)")),
    indicator("cci", "high low close period=20", "real", "typical = (high + low + close) / 3\nreal = (typical - sma(typical, period)) / (0.015 * mean_deviation(typical, period))"),
    indicator("williams_r", "high low close period=14", "real", "real = -100 * (highest(high, period) - close) / (highest(high, period) - lowest(low, period))"),
    differs(FIRST, indicator("mfi", "high low close volume period=14", "real", "typical = (high + low + close) / 3\nturn = sign(change(typical, 1))\nup = total(typical * volume * max(turn, 0), period)\ndown = total(typical * volume * max(0 - turn, 0), period)\nreal = 100 * up / (up + down)")),
    indicator("mom", "source period=10", "real", "real = source - source[period]"),
    indicator("roc", "source length", "real", "real = 100 * (source - source[length]) / source[length]"),
    indicator("change", "source length=1", "real", "real = source - source[length]"),
    indicator("stdev", "source period", "real", "real = bollinger_upper(source, period, 1) - bollinger_middle(source, period, 1)"),
    indicator("highest", "source period", "real", "real = highest(source, period)"),
    indicator("lowest", "source period", "real", "real = lowest(source, period)"),
    indicator("medprice", "high low", "real", "real = (high + low) / 2"),
    indicator("typprice", "high low close", "real", "real = (high + low + close) / 3"),
    indicator("wclprice", "high low close", "real", "real = (high + low + 2 * close) / 4"),
    indicator("avgprice", "open high low close", "real", "real = (open + high + low + close) / 4"),
    indicator("midpoint", "source period=14", "real", "real = (highest(source, period) + lowest(source, period)) / 2"),
    indicator("midprice", "high low period=14", "real", "real = (highest(high, period) + lowest(low, period)) / 2"),
    indicator("linreg", "source period=14", "real", "real = 3 * wma(source, period) - 2 * sma(source, period)"),
    indicator("awesome_oscillator", "high low fast_period=5 slow_period=34", "real", "real = sma((high + low) / 2, fast_period) - sma((high + low) / 2, slow_period)"),
    indicator("trix", "source length=18", "real", "thrice = ema(ema(ema(log(source), length), length), length)\nreal = 10000 * (thrice - thrice[1])"),
    differs(TIES, indicator("aroon", "high low period=25", "up down", "up = 100 * (period - candles_since_highest(high, period + 1)) / period\ndown = 100 * (period - candles_since_lowest(low, period + 1)) / period")),
    differs(SAR, indicator("psar", "high low acceleration=0.02 maximum=0.2", "real", "real = sar(acceleration, maximum)")),
];

/// Words of the strategy file that read the whole candle by themselves.
pub const WHOLE: &[&str] = &[
    "atr",
    "adx",
    "plus_di",
    "minus_di",
    "supertrend",
    "supertrend_up",
    "stochastic_k",
    "stochastic_d",
    "sar",
    "sar_up",
    "obv",
    "vwap",
];

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use serde_json::Value;

    use super::{BACKTRADER, Indicator, OPENALGO, PANDAS_TA, TALIB, VECTORBT};
    use crate::seen::{candles, values};

    /// Its code with every input at its default.
    fn code(indicator: &Indicator) -> String {
        let mut code = String::new();
        let mut average = "sma";
        for (input, default) in indicator.inputs() {
            match (input, default) {
                ("movav", Some(own)) => average = own,
                (own, _) if own.ends_with("ewm") => {}
                ("source", _) => code += "source = close\n",
                // TA-Lib's own default is not the same in every version.
                (own @ ("timeperiod" | "window" | "period" | "length"), None) => {
                    writeln!(code, "{own} = setting(20)").unwrap()
                }
                (_, Some(own)) => writeln!(code, "{input} = setting({own})").unwrap(),
                _ => {}
            }
        }
        code + &indicator
            .code
            .replace("average(", &format!("{average}("))
            .replace("macd_ewm(", "sma(")
            .replace("signal_ewm(", "sma(")
            .replace("d_ewm(", "sma(")
            .replace("ewm(", "sma(")
    }

    #[test]
    fn every_indicator_gives_its_librarys_numbers() {
        let vectors: Value =
            serde_json::from_str(include_str!("../../tests/vectors/python_indicators.json"))
                .unwrap();
        let candles = candles();
        let at: Vec<usize> = serde_json::from_value(vectors["at"].clone()).unwrap();
        let mut wrong = Vec::new();
        for (table, library) in [
            (BACKTRADER, "backtrader"),
            (TALIB, "talib"),
            (PANDAS_TA, "pandas_ta"),
            (VECTORBT, "vectorbt"),
            (OPENALGO, "openalgo"),
        ] {
            let start = match library {
                "openalgo" => "first_value",
                _ => "average",
            };
            for indicator in table {
                let own = indicator.names.split(' ').next().unwrap();
                if let Err(problem) = indicator.steps(&[
                    ("average", "sma"),
                    ("macd_ewm", "sma"),
                    ("signal_ewm", "sma"),
                    ("d_ewm", "sma"),
                    ("ewm", "sma"),
                ]) {
                    wrong.push(format!("{own}: {problem}"));
                }
                let lines = indicator.lines.split(' ');
                let is_one = lines.clone().count() == 1;
                for line in lines {
                    let theirs = vectors[library][own][line]
                        .as_array()
                        .unwrap_or_else(|| panic!("no {library} {own} {line}"));
                    let code = code(indicator);
                    let last = code.lines().last().unwrap().split(' ').next().unwrap();
                    let output = if is_one {
                        last.to_owned()
                    } else if code.contains(&format!("\n{line}_ = ")) {
                        format!("{line}_")
                    } else {
                        line.to_owned()
                    };
                    let ours = match values(&code, &output, start, &candles) {
                        Ok(ours) => ours,
                        Err(problem) => {
                            wrong.push(format!("{library} {own} {line}: {problem}"));
                            continue;
                        }
                    };
                    let mut off = Vec::new();
                    for (at, expected) in at.iter().zip(theirs) {
                        let same = match (ours[*at], expected.as_f64()) {
                            (Some(a), Some(b)) => (a - b).abs() <= 1e-4_f64.max(b.abs() * 1e-6),
                            (a, b) => a.is_none() && b.is_none(),
                        };
                        if !same && (indicator.note.is_none() || *at >= 700) {
                            off.push(format!("{at}: {:?} for {expected}", ours[*at]));
                        }
                    }
                    // A noted difference is at the start or on a few candles.
                    let allowed = usize::from(indicator.note.is_some());
                    if off.len() > allowed {
                        wrong.push(format!(
                            "{library} {own} {line}, {}",
                            off[..off.len().min(5)].join("; ")
                        ));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
