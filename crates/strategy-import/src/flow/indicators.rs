//! Every OpenAlgo indicator our words can work out, written in our own code
//! language and checked against OpenAlgo's numbers.
//!
//! A line `period = setting(14)` is one of the indicator's inputs with its
//! default; the last lines give its outputs. `source` is the price it reads,
//! `close` unless the flow says otherwise; one without `source` needs whole
//! candles.

/// An indicator: its name and how it is worked out.
pub struct Indicator {
    pub name: &'static str,
    pub code: &'static str,
    /// How it can differ from OpenAlgo's, in plain words.
    pub note: Option<&'static str>,
}

const fn indicator(name: &'static str, code: &'static str) -> Indicator {
    Indicator {
        name,
        code,
        note: None,
    }
}

const fn differs(name: &'static str, note: &'static str, code: &'static str) -> Indicator {
    Indicator {
        name,
        code,
        note: Some(note),
    }
}

/// Finds an indicator.
pub fn find(name: &str) -> Option<&'static Indicator> {
    INDICATORS.iter().find(|indicator| indicator.name == name)
}

#[rustfmt::skip]
pub const INDICATORS: &[Indicator] = &[
    // Averages.
    indicator("sma", "period = setting(14)\nvalue = sma(source, period)"),
    indicator("ema", "period = setting(14)\nvalue = ema(source, period)"),
    indicator("wma", "period = setting(14)\nvalue = wma(source, period)"),
    indicator("dema", "period = setting(14)\nonce = ema(source, period)\nvalue = 2 * once - ema(once, period)"),
    indicator("tema", "period = setting(14)\nonce = ema(source, period)\ntwice = ema(once, period)\nvalue = 3 * once - 3 * twice + ema(twice, period)"),
    indicator("hma", "period = setting(14)\nvalue = wma(2 * wma(source, floor(period / 2)) - wma(source, period), floor(sqrt(period)))"),
    indicator("vwma", "period = setting(14)\nvalue = total(source * volume, period) / total(volume, period)"),
    indicator("alma", "period = setting(21)\noffset = setting(0.85)\nsigma = setting(6.0)\nvalue = alma(source, period, offset, sigma)"),
    indicator("zlema", "period = setting(14)\nlag = floor((period - 1) / 2)\nvalue = ema(source + source - source[lag], period)"),
    indicator("trima", "period = setting(20)\nvalue = sma(sma(source, ceil(period / 2)), floor(period / 2) + 1)"),
    indicator("t3", "period = setting(21)\nv_factor = setting(0.7)\nonce = ema(source, period)\ntwice = ema(once, period)\nthird = ema(twice, period)\nfourth = ema(third, period)\nfifth = ema(fourth, period)\nsixth = ema(fifth, period)\nvalue = -power(v_factor, 3) * sixth + (3 * power(v_factor, 2) + 3 * power(v_factor, 3)) * fifth + (-6 * power(v_factor, 2) - 3 * v_factor - 3 * power(v_factor, 3)) * fourth + (1 + 3 * v_factor + power(v_factor, 3) + 3 * power(v_factor, 2)) * third"),
    indicator("ma_envelopes", "period = setting(20)\npercentage = setting(2.5)\nout1 = sma(source, period)\nout0 = out1 * (1 + percentage / 100)\nout2 = out1 * (1 - percentage / 100)"),
    indicator("alligator", "jaw_period = setting(13)\njaw_shift = setting(8)\nteeth_period = setting(8)\nteeth_shift = setting(5)\nlips_period = setting(5)\nlips_shift = setting(3)\nout0 = rma(source, jaw_period)[jaw_shift]\nout1 = rma(source, teeth_period)[teeth_shift]\nout2 = rma(source, lips_period)[lips_shift]"),
    indicator("supertrend", "period = setting(10)\nmultiplier = setting(3.0)\nout0 = supertrend(period, multiplier)\nout1 = None if is_missing(out0) else -1 if supertrend_up(period, multiplier) else 1"),
    indicator("ichimoku", "conversion_periods = setting(9)\nbase_periods = setting(26)\nlagging_span2_periods = setting(52)\ndisplacement = setting(26)\nout0 = (highest(high, conversion_periods) + lowest(low, conversion_periods)) / 2\nout1 = (highest(high, base_periods) + lowest(low, base_periods)) / 2\nout2 = ((out0 + out1) / 2)[displacement - 1]\nout3 = ((highest(high, lagging_span2_periods) + lowest(low, lagging_span2_periods)) / 2)[displacement - 1]"),
    indicator("ckstop", "p = setting(10)\nx = setting(1.0)\nq = setting(9)\nreach = atr(p)\nout0 = lowest(lowest(low, p) + x * reach, q)\nout1 = highest(highest(high, p) - x * reach, q)"),
    // Momentum.
    indicator("rsi", "period = setting(14)\nvalue = rsi(source, period)"),
    indicator("macd", "fast_period = setting(12)\nslow_period = setting(26)\nsignal_period = setting(9)\nout0 = macd(source, fast_period, slow_period, signal_period)\nout1 = macd_signal(source, fast_period, slow_period, signal_period)\nout2 = macd_histogram(source, fast_period, slow_period, signal_period)"),
    indicator("stochastic", "k_period = setting(14)\nsmooth_k = setting(3)\nd_period = setting(3)\nraw = 50 if highest(high, k_period) == lowest(low, k_period) else 100 * (close - lowest(low, k_period)) / (highest(high, k_period) - lowest(low, k_period))\nout0 = sma(raw, smooth_k)\nout1 = sma(out0, d_period)"),
    indicator("stochf", "fastk_period = setting(5)\nfastd_period = setting(3)\nout0 = 0 if highest(high, fastk_period) == lowest(low, fastk_period) else 100 * (close - lowest(low, fastk_period)) / (highest(high, fastk_period) - lowest(low, fastk_period))\nout1 = sma(out0, fastd_period)"),
    indicator("stochrsi", "rsi_period = setting(14)\nstoch_period = setting(14)\nk_period = setting(3)\nd_period = setting(3)\nstrength = rsi(source, rsi_period)\nraw = 50 if highest(strength, stoch_period) == lowest(strength, stoch_period) else 100 * (strength - lowest(strength, stoch_period)) / (highest(strength, stoch_period) - lowest(strength, stoch_period))\nout0 = sma(raw, k_period)\nout1 = sma(out0, d_period)"),
    indicator("cci", "period = setting(20)\ntypical = (high + low + close) / 3\nvalue = (typical - sma(typical, period)) / (0.015 * mean_deviation(typical, period))"),
    indicator("williams_r", "period = setting(14)\nvalue = -50 if highest(high, period) == lowest(low, period) else -100 * (highest(high, period) - close) / (highest(high, period) - lowest(low, period))"),
    indicator("bop", "value = 0 if high == low else (close - open) / (high - low)"),
    indicator("elderray", "period = setting(13)\naverage = ema(close, period)\nout0 = high - average\nout1 = low - average"),
    indicator("crsi", "lenrsi = setting(3)\nlenupdown = setting(2)\nlenroc = setting(100)\ngain = 100 * (source / source[1] - 1)\nsince_up = or_else(candles_since(not (source > source[1])), 0)\nsince_down = or_else(candles_since(not (source < source[1])), 0)\nstreak = since_up - since_down\nvalue = (rsi(source, lenrsi) + rsi(streak, lenupdown) + (100 - percent_rank(-gain, lenroc - 1)) * (lenroc - 1) / lenroc) / 3"),
    indicator("cmo", "period = setting(14)\nup = total(max(change(source), 0), period)\ndown = total(max(-change(source), 0), period)\nvalue = 100 * (up - down) / (up + down)"),
    indicator("trix", "length = setting(18)\nvalue = 10000 * change(ema(ema(ema(log(source), length), length), length))"),
    indicator("mom", "period = setting(10)\nvalue = source - source[period]"),
    indicator("apo", "fast_period = setting(12)\nslow_period = setting(26)\nvalue = sma(source, fast_period) - sma(source, slow_period)"),
    indicator("ppo", "fast_period = setting(12)\nslow_period = setting(26)\nsignal_period = setting(9)\nslow = ema(source, slow_period)\nout0 = 100 * (ema(source, fast_period) - slow) / slow\nout1 = ema(out0, signal_period)\nout2 = out0 - out1"),
    indicator("po", "fast_period = setting(10)\nslow_period = setting(20)\nvalue = sma(source, fast_period) - sma(source, slow_period)"),
    indicator("dpo", "period = setting(21)\nvalue = source - sma(source, period)[floor(period / 2) + 1]"),
    // Volatility.
    indicator("atr", "period = setting(14)\nvalue = atr(period)"),
    indicator("natr", "period = setting(14)\nvalue = 100 * atr(period) / close"),
    indicator("true_range", "value = max(high, close[1]) - min(low, close[1])"),
    indicator("bbands", "period = setting(20)\nstd_dev = setting(2.0)\nout0 = bollinger_upper(source, period, std_dev)\nout1 = bollinger_middle(source, period, std_dev)\nout2 = bollinger_lower(source, period, std_dev)"),
    indicator("bbpercent", "period = setting(20)\nstd_dev = setting(2.0)\nlower = bollinger_lower(source, period, std_dev)\nvalue = (source - lower) / (bollinger_upper(source, period, std_dev) - lower)"),
    indicator("bbwidth", "period = setting(20)\nstd_dev = setting(2.0)\nvalue = (bollinger_upper(source, period, std_dev) - bollinger_lower(source, period, std_dev)) / bollinger_middle(source, period, std_dev)"),
    indicator("keltner", "ema_period = setting(20)\natr_period = setting(10)\nmultiplier = setting(2.0)\nout1 = ema(close, ema_period)\nout0 = out1 + multiplier * atr(atr_period)\nout2 = out1 - multiplier * atr(atr_period)"),
    indicator("donchian", "period = setting(20)\nout0 = highest(high, period)\nout2 = lowest(low, period)\nout1 = (out0 + out2) / 2"),
    indicator("chaikin", "ema_period = setting(10)\nroc_period = setting(10)\nspread = ema(high - low, ema_period)\nvalue = 100 * (spread - spread[roc_period]) / spread[roc_period]"),
    indicator("rvi", "period = setting(10)\nnumerator = (close - open + 2 * (close - open)[1] + 2 * (close - open)[2] + (close - open)[3]) / 6\ndenominator = (high - low + 2 * (high - low)[1] + 2 * (high - low)[2] + (high - low)[3]) / 6\nout0 = sma(numerator, period) / sma(denominator, period)\nout1 = (out0 + 2 * out0[1] + 2 * out0[2] + out0[3]) / 6"),
    indicator("ultimate_oscillator", ULTIMATE),
    indicator("uo_oscillator", ULTIMATE),
    indicator("massindex", "length = setting(10)\nspread = ema(high - low, 9)\nvalue = total(spread / ema(spread, 9), length)"),
    indicator("chandelier_exit", "period = setting(22)\nmultiplier = setting(3.0)\nreach = sma(max(high, close[1]) - min(low, close[1]), period)\nout0 = highest(high, period) - multiplier * reach\nout1 = lowest(low, period) + multiplier * reach"),
    indicator("hv", "length = setting(10)\nannual = setting(365)\nper = setting(1)\nstep = log(close / close[1])\nvalue = 100 * sqrt(max(total(step * step, length) - total(step, length) * total(step, length) / length, 0) / length) * sqrt(annual / per)"),
    indicator("starc", "ma_period = setting(5)\natr_period = setting(15)\nmultiplier = setting(1.33)\nreach = sma(max(high, close[1]) - min(low, close[1]), atr_period)\nout1 = sma(close, ma_period)\nout0 = out1 + multiplier * reach\nout2 = out1 - multiplier * reach"),
    // Volume.
    indicator("obv", "value = obv()"),
    indicator("obv_smoothed", "value = obv()"),
    indicator("vwap", "value = vwap()"),
    indicator("mfi", "period = setting(14)\ntypical = (high + low + close) / 3\nup = total(typical * volume if typical > typical[1] else 0, period)\ndown = total(typical * volume if typical < typical[1] else 0, period)\nvalue = 100 * up / (up + down)"),
    indicator("adl", "value = total_so_far(0 if high == low or is_missing(close[1]) else ((close - low) - (high - close)) / (high - low) * volume)"),
    indicator("cmf", "period = setting(20)\nflow = 0 if high == low else ((close - low) - (high - close)) / (high - low) * volume\nvalue = total(flow, period) / total(volume, period)"),
    indicator("emv", "length = setting(14)\ndivisor = setting(10000)\nvalue = sma(divisor * change((high + low) / 2) * (high - low) / volume, length)"),
    indicator("force_index", "length = setting(13)\nvalue = ema(change(close) * volume, length)"),
    indicator("nvi", "value = total_so_far(100 * (close - close[1]) / close[1] if volume < volume[1] else 0)"),
    indicator("pvi", "initial_value = setting(100.0)\nvalue = initial_value * exp(total_so_far(log(close / close[1]) if volume > volume[1] else 0))"),
    indicator("pvi_with_signal", "initial_value = setting(100.0)\nsignal_length = setting(255)\nout0 = initial_value * exp(total_so_far(log(close / close[1]) if volume > volume[1] else 0))\nout1 = ema(out0, signal_length)"),
    indicator("nvi_with_ema", "ema_length = setting(255)\nout0 = total_so_far(100 * (close - close[1]) / close[1] if volume < volume[1] else 0)\nout1 = ema(out0, ema_length)"),
    indicator("volosc", "short_length = setting(5)\nlong_length = setting(10)\nslow = ema(volume, long_length)\nvalue = 100 * (ema(volume, short_length) - slow) / slow"),
    indicator("vroc", "period = setting(25)\nvalue = 100 * (volume - volume[period]) / volume[period]"),
    indicator("kvo", "trig_len = setting(13)\nfast_x = setting(34)\nslow_x = setting(55)\ntypical = (high + low + close) / 3\nforce = volume if typical > typical[1] else -volume\nout0 = ema(100 * force, fast_x) - ema(100 * force, slow_x)\nout1 = ema(out0, trig_len)"),
    indicator("pvt", "value = total_so_far(or_else((close - close[1]) / close[1] * volume, 0))"),
    indicator("rvol", "period = setting(20)\nvalue = volume / sma(volume, period)"),
    // Oscillators.
    indicator("roc", "length = setting(10)\nvalue = 100 * (source - source[length]) / source[length]"),
    indicator("rocp", "period = setting(10)\nvalue = (source - source[period]) / source[period]"),
    indicator("rocr", "period = setting(10)\nvalue = source / source[period]"),
    indicator("rocr100", "period = setting(10)\nvalue = 100 * source / source[period]"),
    indicator("awesome_oscillator", "fast_period = setting(5)\nslow_period = setting(34)\nmiddle = (high + low) / 2\nvalue = sma(middle, fast_period) - sma(middle, slow_period)"),
    indicator("accelerator_oscillator", "period = setting(5)\nmiddle = (high + low) / 2\nawesome = sma(middle, 5) - sma(middle, 34)\nvalue = awesome - sma(awesome, period)"),
    differs("aroon_oscillator", TIES, "period = setting(14)\nvalue = 100 * (candles_since_lowest(low, period + 1) - candles_since_highest(high, period + 1)) / period"),
    indicator("cho", "fast_period = setting(3)\nslow_period = setting(10)\nflow = total_so_far(0 if high == low or is_missing(close[1]) else ((close - low) - (high - close)) / (high - low) * volume)\nvalue = ema(flow, fast_period) - ema(flow, slow_period)"),
    indicator("chop", "period = setting(14)\nvalue = 100 * log(total(atr(1), period) / (highest(high, period) - lowest(low, period))) / log(period)"),
    indicator("kst", "roclen1 = setting(10)\nroclen2 = setting(15)\nroclen3 = setting(20)\nroclen4 = setting(30)\nsmalen1 = setting(10)\nsmalen2 = setting(10)\nsmalen3 = setting(10)\nsmalen4 = setting(15)\nsiglen = setting(9)\nout0 = sma(100 * (source / source[roclen1] - 1), smalen1) + 2 * sma(100 * (source / source[roclen2] - 1), smalen2) + 3 * sma(100 * (source / source[roclen3] - 1), smalen3) + 4 * sma(100 * (source / source[roclen4] - 1), smalen4)\nout1 = sma(out0, siglen)"),
    indicator("tsi", "long_period = setting(25)\nshort_period = setting(13)\nsignal_period = setting(13)\nstep = change(source)\nout0 = 100 * ema(ema(step, long_period), short_period) / ema(ema(abs(step), long_period), short_period)\nout1 = ema(out0, signal_period)"),
    indicator("gator_oscillator", "jaw_period = setting(13)\nteeth_period = setting(8)\nlips_period = setting(5)\nmiddle = (high + low) / 2\nteeth = rma(middle, teeth_period)[5]\nout0 = abs(rma(middle, jaw_period)[8] - teeth)\nout1 = -abs(teeth - rma(middle, lips_period)[3])"),
    indicator("coppock", "wma_length = setting(10)\nlong_roc_length = setting(14)\nshort_roc_length = setting(11)\nvalue = wma(100 * (source / source[long_roc_length] - 1) + 100 * (source / source[short_roc_length] - 1), wma_length)"),
    // Straight lines and spread.
    indicator("linreg", "period = setting(14)\nvalue = 3 * wma(source, period) - 2 * sma(source, period)"),
    indicator("linregintercept", "period = setting(14)\nvalue = 4 * sma(source, period) - 3 * wma(source, period)"),
    indicator("lrslope", "period = setting(100)\ninterval = setting(1)\nline = 3 * wma(source, period) - 2 * sma(source, period)\nvalue = change(line) / interval"),
    indicator("tsf", "period = setting(14)\nvalue = 3 * wma(source, period) - 2 * sma(source, period) + 6 * (wma(source, period) - sma(source, period)) / (period - 1)"),
    indicator("median", "period = setting(3)\nvalue = percentile(source, period, 50)"),
    indicator("stdev", "period = setting(14)\nvalue = bollinger_upper(source, period, 1) - bollinger_middle(source, period, 1)"),
    indicator("variance", "lookback = setting(20)\nspread = bollinger_upper(source, lookback, 1) - bollinger_middle(source, lookback, 1)\nvalue = spread * spread * lookback / (lookback - 1)"),
    // Direction.
    indicator("adx", "period = setting(14)\nout0 = plus_di(period)\nout1 = minus_di(period)\nout2 = adx(period)"),
    indicator("adxr", "period = setting(14)\nstrength = adx(period)\nvalue = (strength + strength[period - 1]) / 2"),
    indicator("dx", "period = setting(14)\nvalue = 100 * abs(plus_di(period) - minus_di(period)) / (plus_di(period) + minus_di(period))"),
    indicator("dmi", "period = setting(14)\nout0 = plus_di(period)\nout1 = minus_di(period)"),
    indicator("plus_dm", "period = setting(14)\nup = max(high - high[1], 0)\ndown = max(low[1] - low, 0)\nvalue = period * rma(up if up > down else 0, period)"),
    indicator("minus_dm", "period = setting(14)\nup = max(high - high[1], 0)\ndown = max(low[1] - low, 0)\nvalue = period * rma(down if down > up else 0, period)"),
    differs("aroon", TIES, "period = setting(25)\nout0 = 100 * (period - candles_since_highest(high, period + 1)) / period\nout1 = 100 * (period - candles_since_lowest(low, period + 1)) / period"),
    indicator("pivot_points", "out0 = (high + low + close) / 3\nout1 = 2 * out0 - low\nout2 = 2 * out0 - high\nout3 = out0 + high - low\nout4 = out0 - high + low\nout5 = high + 2 * (out0 - low)\nout6 = low - 2 * (high - out0)"),
    differs("psar", SAR, "acceleration = setting(0.02)\nmaximum = setting(0.2)\nvalue = sar(acceleration, maximum)"),
    indicator("rwi", "period = setting(14)\nreach = sma(max(high, close[1]) - min(low, close[1]), period) * sqrt(period)\nout0 = (high - low[period]) / reach\nout1 = (high[period] - low) / reach"),
    // One candle's prices.
    indicator("avgprice", "value = (open + high + low + close) / 4"),
    indicator("medprice", "value = (high + low) / 2"),
    indicator("typprice", "value = (high + low + close) / 3"),
    indicator("wclprice", "value = (high + low + 2 * close) / 4"),
    indicator("midprice", "period = setting(14)\nvalue = (highest(high, period) + lowest(low, period)) / 2"),
    indicator("midpoint", "period = setting(14)\nvalue = (highest(source, period) + lowest(source, period)) / 2"),
    // Simple questions.
    indicator("highest", "period = setting(14)\nvalue = highest(source, period)"),
    indicator("lowest", "period = setting(14)\nvalue = lowest(source, period)"),
    indicator("change", "length = setting(1)\nvalue = change(source, length)"),
    indicator("rising", "length = setting(10)\nvalue = 1 if source > source[length] else 0"),
    indicator("falling", "length = setting(10)\nvalue = 1 if source < source[length] else 0"),
];

const TIES: &str = "when two candles share the highest or lowest price, OpenAlgo counts from the older and we from the newer";
const SAR: &str = "OpenAlgo turns its parabolic SAR a little differently from TradingView, whose way we use, so a few turns fall on another candle";
const ULTIMATE: &str = "period1 = setting(7)\nperiod2 = setting(14)\nperiod3 = setting(28)\nfloor_price = min(low, or_else(close[1], low))\nreach = max(high, or_else(close[1], high)) - floor_price\nbought = close - floor_price\nvalue = 100 * (4 * total(bought, period1) / total(reach, period1) + 2 * total(bought, period2) / total(reach, period2) + total(bought, period3) / total(reach, period3)) / 7";

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_core::Decimal;
    use flinttrade_core::codes::Exchange;
    use flinttrade_core::instrument::InstrumentId;
    use flinttrade_core::ist::IstDateTime;
    use flinttrade_strategy::orders::{Ask, Candle, Quantity};
    use flinttrade_strategy::plain::{PlainFiller, PlainRules};
    use flinttrade_strategy::runner::replay;
    use flinttrade_strategy::{Runner, code};
    use serde_json::Value;

    fn candles() -> Vec<Candle> {
        let vectors: Value =
            serde_json::from_str(include_str!("../../../strategy/tests/vectors/pine.json"))
                .unwrap();
        let rows = vectors["candles"].as_array().unwrap();
        rows.iter()
            .map(|row| {
                let millis = row[0].as_i64().unwrap() * 1000;
                let number =
                    |index: usize| Decimal::from_str_exact(&row[index].to_string()).unwrap();
                Candle {
                    open_time: IstDateTime::from_unix_millis(millis).unwrap(),
                    close_time: IstDateTime::from_unix_millis(millis + 900_000).unwrap(),
                    open: number(1),
                    high: number(2),
                    low: number(3),
                    close: number(4),
                    volume: number(5),
                }
            })
            .collect()
    }

    /// The output at every candle, seen through the size of an order.
    fn values(
        indicator: &Indicator,
        output: &str,
        candles: &[Candle],
    ) -> Result<Vec<Option<f64>>, String> {
        let steps = indicator
            .code
            .lines()
            .map(|line| line.replace("source", "close"))
            .collect::<Vec<_>>()
            .join("\n");
        let text = format!(
            "strategy(\"t\", candle=\"15m\", holding=\"overnight\")\n{steps}\nexits(open_entries=100000)\n\
             test(ema_start=\"first_value\")\ndef on_candle():\n    cancel()\n    \
             buy(units={output} * 1000 + 1000000000, limit=0.01)"
        );
        let file = code::read(&text).map_err(|e| format!("{e:?}"))?;
        let instrument = InstrumentId::new(Exchange::Nse, "2885").unwrap();
        let mut runner = Runner::new(&file, instrument).map_err(|e| format!("{e:?}"))?;
        let mut filler = PlainFiller::new(PlainRules::of(&file, Decimal::ONE, None));
        let mut found = Vec::new();
        replay(&mut runner, &mut filler, candles, &mut |_, _, decision| {
            found.push(decision.requests.iter().find_map(|r| match &r.ask {
                Ask::Enter {
                    quantity: Quantity::Units(units),
                    ..
                } => Some((units.to_string().parse::<f64>().unwrap() - 1e9) / 1000.0),
                _ => None,
            }));
        })
        .unwrap();
        Ok(found)
    }

    #[test]
    fn every_indicator_gives_openalgos_numbers() {
        let theirs: Value =
            serde_json::from_str(include_str!("../../tests/vectors/openalgo.json")).unwrap();
        let candles = candles();
        let at: Vec<usize> = theirs["at"]
            .as_array()
            .unwrap()
            .iter()
            .map(|index| usize::try_from(index.as_u64().unwrap()).unwrap())
            .collect();
        let mut wrong = Vec::new();
        for indicator in INDICATORS {
            let outputs = theirs["indicators"][indicator.name]["outputs"]
                .as_array()
                .unwrap_or_else(|| panic!("no {}", indicator.name));
            for (index, expected) in outputs.iter().enumerate() {
                let output = if outputs.len() == 1 {
                    "value".to_owned()
                } else {
                    format!("out{index}")
                };
                if !indicator.code.contains(&format!("{output} = ")) {
                    continue;
                }
                let mut off = 0;
                let ours = match values(indicator, &output, &candles) {
                    Ok(ours) => ours,
                    Err(problem) => {
                        wrong.push(format!("{} {output} at 0: {problem}", indicator.name));
                        continue;
                    }
                };
                for (at, expected) in at.iter().zip(expected.as_array().unwrap()) {
                    let same = match (ours[*at], expected.as_f64()) {
                        (Some(a), Some(b)) => (a - b).abs() <= 1e-6_f64.max(b.abs() * 1e-6),
                        (a, b) => a.is_none() && b.is_none(),
                    };
                    // A noted difference is on a few candles, never on most.
                    off += usize::from(!same);
                    if !same && (indicator.note.is_none() || off > 6) {
                        wrong.push(format!(
                            "{} {output} at {at}: {:?}, not {expected}",
                            indicator.name, ours[*at]
                        ));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
