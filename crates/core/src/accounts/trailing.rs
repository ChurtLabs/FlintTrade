//! Trailing stop-losses: by points or a percentage from the best price
//! since entry, by a multiple of the ATR, or on the Supertrend line.
//!
//! The Python's `calculate_trailing_sl`, `compute_atr`, `compute_supertrend`
//! and `TrailingSLManager`. This only works out the level: moving the
//! broker's stop order is the caller's, through the gated write path.

use rust_decimal::{Decimal, RoundingStrategy};

/// How a stop-loss trails.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrailMode {
    /// A fixed number of points from the best price.
    Points,
    /// A percentage of the best price.
    Percentage,
    /// The Supertrend line (`trail_value` is not used).
    Supertrend,
    /// A multiple of the latest ATR from the best price.
    Atr,
}

impl TrailMode {
    /// The stable code, as the Python's enum.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Points => "POINTS",
            Self::Percentage => "PERCENTAGE",
            Self::Supertrend => "SUPERTREND",
            Self::Atr => "ATR",
        }
    }

    /// Reads a mode exactly as [`Self::code`] writes it; any other text is
    /// `None`, and a tracker with it never moves.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        match code {
            "POINTS" => Some(Self::Points),
            "PERCENTAGE" => Some(Self::Percentage),
            "SUPERTREND" => Some(Self::Supertrend),
            "ATR" => Some(Self::Atr),
            _ => None,
        }
    }
}

/// One position's trailing stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tracker {
    /// The position it guards.
    pub position_id: String,
    /// Its symbol, for [`TrailingBook::update_all`].
    pub symbol: String,
    /// Long when true (the stop trails up), short otherwise (it trails down).
    pub is_long: bool,
    /// The entry price.
    pub entry_price: Decimal,
    /// The stop as it stands (0 when none is set).
    pub current_sl: Decimal,
    /// The highest price seen (longs).
    pub peak_price: Decimal,
    /// The lowest price seen (shorts); `None` before any.
    pub trough_price: Option<Decimal>,
    /// How it trails; `None` for a mode the Python did not know, which never
    /// moves.
    pub mode: Option<TrailMode>,
    /// Points, percent or ATR multiple (default 50).
    pub trail_value: Decimal,
    /// How many times it moved.
    pub adjustments: u64,
}

impl Tracker {
    /// A tracker with the Python's defaults: no stop, no best price yet,
    /// trailing by 50 points.
    #[must_use]
    pub fn new(position_id: &str, symbol: &str, is_long: bool) -> Self {
        Self {
            position_id: position_id.to_owned(),
            symbol: symbol.to_owned(),
            is_long,
            entry_price: Decimal::ZERO,
            current_sl: Decimal::ZERO,
            peak_price: Decimal::ZERO,
            trough_price: None,
            mode: Some(TrailMode::Points),
            trail_value: Decimal::new(50, 0),
            adjustments: 0,
        }
    }
}

/// Recent bars for the ATR and Supertrend modes, oldest first. The highs
/// and lows must be at least as long as the closes; extra ones are not
/// used.
#[derive(Debug, Clone, Copy, Default)]
pub struct Bars<'a> {
    /// Highs.
    pub highs: &'a [Decimal],
    /// Lows.
    pub lows: &'a [Decimal],
    /// Closes.
    pub closes: &'a [Decimal],
}

/// The periods and multiplier of the ATR and Supertrend modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrailParams {
    /// The ATR mode's period (default 14).
    pub atr_period: usize,
    /// The Supertrend's ATR period (default 10).
    pub supertrend_period: usize,
    /// The Supertrend's band multiplier (default 3).
    pub supertrend_multiplier: Decimal,
}

impl Default for TrailParams {
    fn default() -> Self {
        Self {
            atr_period: 14,
            supertrend_period: 10,
            supertrend_multiplier: Decimal::new(3, 0),
        }
    }
}

/// Why a level could not be worked out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrailError {
    /// Fewer highs or lows than closes.
    ShortBars,
    /// A period of zero.
    ZeroPeriod,
    /// The arithmetic left a [`Decimal`]'s range.
    Overflow,
}

impl TrailError {
    /// The stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::ShortBars => "short_bars",
            Self::ZeroPeriod => "zero_period",
            Self::Overflow => "overflow",
        }
    }
}

fn checked(value: Option<Decimal>) -> Result<Decimal, TrailError> {
    value.ok_or(TrailError::Overflow)
}

fn check_bars(bars: Bars<'_>) -> Result<(), TrailError> {
    let n = bars.closes.len();
    if bars.highs.len() < n || bars.lows.len() < n {
        return Err(TrailError::ShortBars);
    }
    Ok(())
}

/// The Average True Range at every bar: the first true range is the bar's
/// own range, the ATR starts at bar `period - 1` as the mean of the first
/// `period` true ranges and is Wilder-smoothed after; 0 before it, and 0
/// everywhere with fewer than two bars.
///
/// # Errors
///
/// [`TrailError`] for short highs or lows, a zero period or an overflow.
pub fn atr(bars: Bars<'_>, period: usize) -> Result<Vec<Decimal>, TrailError> {
    let n = bars.closes.len();
    if n < 2 {
        return Ok(vec![Decimal::ZERO; n]);
    }
    check_bars(bars)?;
    if period == 0 {
        return Err(TrailError::ZeroPeriod);
    }
    let (h, l, c) = (bars.highs, bars.lows, bars.closes);
    let mut tr = Vec::with_capacity(n);
    tr.push(checked(h[0].checked_sub(l[0]))?);
    for i in 1..n {
        let range = checked(h[i].checked_sub(l[i]))?;
        let up = checked(h[i].checked_sub(c[i - 1]))?.abs();
        let down = checked(l[i].checked_sub(c[i - 1]))?.abs();
        tr.push(range.max(up).max(down));
    }
    let mut out = vec![Decimal::ZERO; n];
    if n >= period {
        let p = Decimal::from(period);
        let seed = tr[..period]
            .iter()
            .try_fold(Decimal::ZERO, |sum, value| sum.checked_add(*value));
        out[period - 1] = checked(checked(seed)?.checked_div(p))?;
        let keep = p - Decimal::ONE;
        for i in period..n {
            let carried = checked(out[i - 1].checked_mul(keep))?;
            out[i] = checked(checked(carried.checked_add(tr[i]))?.checked_div(p))?;
        }
    }
    Ok(out)
}

/// The Supertrend line and whether each bar is in an uptrend. Both start at
/// bar `period`; before it the line is 0 and the trend up, and so is every
/// bar when there are no more than `period` of them.
///
/// # Errors
///
/// [`TrailError`] for short highs or lows, a zero period or an overflow.
pub fn supertrend(
    bars: Bars<'_>,
    period: usize,
    multiplier: Decimal,
) -> Result<(Vec<Decimal>, Vec<bool>), TrailError> {
    let n = bars.closes.len();
    if n < period + 1 {
        return Ok((vec![Decimal::ZERO; n], vec![true; n]));
    }
    let atr = atr(bars, period)?;
    check_bars(bars)?;
    let (h, l, c) = (bars.highs, bars.lows, bars.closes);
    let mut line = vec![Decimal::ZERO; n];
    let mut up = vec![true; n];
    let two = Decimal::TWO;
    for i in period..n {
        let mid = checked(checked(h[i].checked_add(l[i]))?.checked_div(two))?;
        let band = checked(multiplier.checked_mul(atr[i]))?;
        let upper = checked(mid.checked_add(band))?;
        let lower = checked(mid.checked_sub(band))?;
        if i == period {
            line[i] = if c[i] > lower { lower } else { upper };
            up[i] = c[i] > lower;
            continue;
        }
        line[i] = if up[i - 1] {
            if c[i] > line[i - 1] {
                lower.max(line[i - 1])
            } else {
                upper
            }
        } else if c[i] < line[i - 1] {
            upper.min(line[i - 1])
        } else {
            lower
        };
        up[i] = c[i] > line[i];
    }
    Ok((line, up))
}

fn latest_atr(bars: Bars<'_>, period: usize) -> Result<Decimal, TrailError> {
    if bars.closes.is_empty() {
        return Ok(Decimal::ZERO);
    }
    Ok(atr(bars, period)?.last().copied().unwrap_or_default())
}

/// The latest Supertrend value, whichever way the trend runs (as the
/// Python did), or 0 with no more bars than the period.
fn latest_supertrend(
    bars: Bars<'_>,
    period: usize,
    multiplier: Decimal,
) -> Result<Decimal, TrailError> {
    if bars.closes.len() < period + 1 {
        return Ok(Decimal::ZERO);
    }
    Ok(supertrend(bars, period, multiplier)?
        .0
        .last()
        .copied()
        .unwrap_or_default())
}

fn to_paisa(value: Decimal) -> Decimal {
    value.round_dp_with_strategy(2, RoundingStrategy::MidpointNearestEven)
}

/// Where the stop should move at `price`, or `None` when it stays.
///
/// First the best price is updated: the peak for a long, the trough for a
/// short (this sticks even when the stop stays). The candidate is the best
/// price less (long) or plus (short) the points, the percentage of it, or
/// `trail_value` times the latest ATR; or the latest Supertrend value. A
/// long's stop only rises; a short's only falls, or is set when it was 0.
/// The level is rounded to the paisa, half to even.
///
/// # Errors
///
/// [`TrailError`] for short bars, a zero period or an overflow.
pub fn trail(
    tracker: &mut Tracker,
    price: Decimal,
    bars: Bars<'_>,
    params: TrailParams,
) -> Result<Option<Decimal>, TrailError> {
    let value = tracker.trail_value;
    let old = tracker.current_sl;
    let hundred = Decimal::ONE_HUNDRED;
    if tracker.is_long {
        if price > tracker.peak_price {
            tracker.peak_price = price;
        }
        let peak = tracker.peak_price;
        let candidate = match tracker.mode {
            Some(TrailMode::Points) => checked(peak.checked_sub(value))?,
            Some(TrailMode::Percentage) => {
                let kept = checked(hundred.checked_sub(value))?;
                checked(checked(peak.checked_mul(kept))?.checked_div(hundred))?
            }
            Some(TrailMode::Atr) => {
                let distance = checked(value.checked_mul(latest_atr(bars, params.atr_period)?))?;
                checked(peak.checked_sub(distance))?
            }
            Some(TrailMode::Supertrend) => {
                latest_supertrend(bars, params.supertrend_period, params.supertrend_multiplier)?
            }
            None => return Ok(None),
        };
        Ok((candidate > old).then(|| to_paisa(candidate)))
    } else {
        let trough = match tracker.trough_price {
            Some(trough) if price >= trough => trough,
            _ => price,
        };
        tracker.trough_price = Some(trough);
        let candidate = match tracker.mode {
            Some(TrailMode::Points) => checked(trough.checked_add(value))?,
            Some(TrailMode::Percentage) => {
                let grown = checked(hundred.checked_add(value))?;
                checked(checked(trough.checked_mul(grown))?.checked_div(hundred))?
            }
            Some(TrailMode::Atr) => {
                let distance = checked(value.checked_mul(latest_atr(bars, params.atr_period)?))?;
                checked(trough.checked_add(distance))?
            }
            Some(TrailMode::Supertrend) => {
                latest_supertrend(bars, params.supertrend_period, params.supertrend_multiplier)?
            }
            None => return Ok(None),
        };
        Ok((old.is_zero() || candidate < old).then(|| to_paisa(candidate)))
    }
}

/// One move of a stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adjustment {
    /// The position.
    pub position_id: String,
    /// The stop before.
    pub old_sl: Decimal,
    /// The stop after.
    pub new_sl: Decimal,
    /// The price that moved it.
    pub trigger_price: Decimal,
    /// How it trails.
    pub mode: Option<TrailMode>,
}

/// The trailing stops of every open position, in the order they were added.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrailingBook {
    trackers: Vec<Tracker>,
    adjustments: Vec<Adjustment>,
}

impl TrailingBook {
    /// The trackers, in the order they were first added.
    #[must_use]
    pub fn trackers(&self) -> &[Tracker] {
        &self.trackers
    }

    /// Every move so far.
    #[must_use]
    pub fn adjustments(&self) -> &[Adjustment] {
        &self.adjustments
    }

    /// Adds a tracker, or replaces the one for the same position in its
    /// place. A peak of 0 and a missing trough start at the entry price.
    pub fn add(&mut self, mut tracker: Tracker) {
        if tracker.peak_price.is_zero() {
            tracker.peak_price = tracker.entry_price;
        }
        if tracker.trough_price.is_none() {
            tracker.trough_price = Some(tracker.entry_price);
        }
        match self
            .trackers
            .iter_mut()
            .find(|held| held.position_id == tracker.position_id)
        {
            Some(held) => *held = tracker,
            None => self.trackers.push(tracker),
        }
    }

    /// Drops a position's tracker.
    pub fn remove(&mut self, position_id: &str) {
        self.trackers.retain(|held| held.position_id != position_id);
    }

    /// A position's stop (0 when it has no tracker).
    #[must_use]
    pub fn stop(&self, position_id: &str) -> Decimal {
        self.trackers
            .iter()
            .find(|held| held.position_id == position_id)
            .map_or(Decimal::ZERO, |held| held.current_sl)
    }

    /// Trails one position at `price` with the default periods, and
    /// answers the move when the stop moved.
    ///
    /// # Errors
    ///
    /// [`TrailError`] for short bars or an overflow.
    pub fn update(
        &mut self,
        position_id: &str,
        price: Decimal,
        bars: Bars<'_>,
    ) -> Result<Option<Adjustment>, TrailError> {
        let Some(tracker) = self
            .trackers
            .iter_mut()
            .find(|held| held.position_id == position_id)
        else {
            return Ok(None);
        };
        let Some(new_sl) = trail(tracker, price, bars, TrailParams::default())? else {
            return Ok(None);
        };
        if new_sl == tracker.current_sl {
            return Ok(None);
        }
        let adjustment = Adjustment {
            position_id: position_id.to_owned(),
            old_sl: tracker.current_sl,
            new_sl,
            trigger_price: price,
            mode: tracker.mode,
        };
        tracker.current_sl = new_sl;
        tracker.adjustments += 1;
        self.adjustments.push(adjustment.clone());
        Ok(Some(adjustment))
    }

    /// Trails every position whose symbol has a price above zero in
    /// `prices`, with no bars, and answers the moves in tracker order.
    ///
    /// # Errors
    ///
    /// [`TrailError`] for an overflow.
    pub fn update_all(
        &mut self,
        prices: &std::collections::BTreeMap<String, Decimal>,
    ) -> Result<Vec<Adjustment>, TrailError> {
        let ids: Vec<(String, Decimal)> = self
            .trackers
            .iter()
            .filter_map(|held| {
                let price = prices.get(&held.symbol).copied().unwrap_or_default();
                (price > Decimal::ZERO).then(|| (held.position_id.clone(), price))
            })
            .collect();
        let mut moves = Vec::new();
        for (position_id, price) in ids {
            if let Some(adjustment) = self.update(&position_id, price, Bars::default())? {
                moves.push(adjustment);
            }
        }
        Ok(moves)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(value: i64) -> Decimal {
        Decimal::from(value)
    }

    #[test]
    fn a_long_stop_only_rises() {
        let mut book = TrailingBook::default();
        let mut tracker = Tracker::new("p", "NIFTY", true);
        tracker.entry_price = d(24_000);
        tracker.current_sl = d(23_900);
        tracker.trail_value = d(100);
        book.add(tracker);
        let none = Bars::default();
        assert_eq!(
            book.update("p", d(24_200), none).unwrap().map(|a| a.new_sl),
            Some(d(24_100))
        );
        assert_eq!(book.update("p", d(24_050), none).unwrap(), None);
        assert_eq!(book.stop("p"), d(24_100));
    }

    #[test]
    fn a_short_stop_is_set_from_zero_then_only_falls() {
        let mut tracker = Tracker::new("p", "X", false);
        tracker.mode = Some(TrailMode::Percentage);
        tracker.trail_value = d(1);
        let none = Bars::default();
        let params = TrailParams::default();
        assert_eq!(trail(&mut tracker, d(200), none, params), Ok(Some(d(202))));
        tracker.current_sl = d(202);
        assert_eq!(trail(&mut tracker, d(201), none, params), Ok(None));
    }

    #[test]
    fn short_highs_are_refused() {
        let closes = [d(1), d(2)];
        let bars = Bars {
            highs: &closes[..1],
            lows: &closes,
            closes: &closes,
        };
        assert_eq!(atr(bars, 1), Err(TrailError::ShortBars));
    }
}
