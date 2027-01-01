//! Swing points: where a price turned, known only once later candles say so.
//!
//! A candle is watched for a low while later ones have both a higher high and
//! a higher close, and for a high while later ones have both a lower low and
//! a lower close. After so many of those ("watches") the turn is confirmed,
//! at the furthest price since the turn before it. Highs and lows take turns.
//! Until the next turn, a further price of the same kind, watched the same
//! way, moves the last one.
//!
//! A turn is never dated back: [`SwingPoints::push`] names it at the candle
//! that confirmed it, so a test that uses it has seen nothing early.

use std::collections::VecDeque;

use super::{IndicatorError, IndicatorResult};

/// The candles kept since the last turn. One that has not turned for longer
/// is judged on the newest of them.
const KEPT: usize = 500;

/// Which way the price turned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    /// From rising to falling.
    High,
    /// From falling to rising.
    Low,
}

/// A confirmed turning point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Swing {
    /// Which way.
    pub turn: Turn,
    /// Its furthest price.
    pub price: f64,
    /// The candle it was in, counted from 0.
    pub candle: usize,
}

/// What a finished candle confirmed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Confirmed {
    /// A new turning point.
    New(Swing),
    /// The last one went further.
    Moved(Swing),
}

/// The price went past the last turning point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Break {
    /// The turning point.
    pub swing: Swing,
    /// The highest price since it, this candle included.
    pub highest: f64,
    /// The lowest.
    pub lowest: f64,
}

#[derive(Debug, Clone, Copy)]
struct Watched {
    candle: usize,
    high: f64,
    low: f64,
    close: f64,
    for_low: u32,
    for_high: u32,
}

/// Swing points, one finished candle at a time.
#[derive(Debug, Clone)]
pub struct SwingPoints {
    watches: u32,
    seen: usize,
    /// The candles since the last turn; the turn's own is the first of them.
    candles: Vec<Watched>,
    high: Option<Swing>,
    low: Option<Swing>,
    last: Option<Swing>,
    is_broken: bool,
}

impl SwingPoints {
    /// Turns confirmed by `watches` candles; 2 is usual.
    ///
    /// # Errors
    ///
    /// [`IndicatorError::BadPeriod`] for none.
    pub fn new(watches: usize) -> IndicatorResult<Self> {
        let watches = u32::try_from(watches).unwrap_or(u32::MAX);
        if watches == 0 {
            return Err(IndicatorError::BadPeriod);
        }
        Ok(Self {
            watches,
            seen: 0,
            candles: Vec::new(),
            high: None,
            low: None,
            last: None,
            is_broken: false,
        })
    }

    /// The last confirmed high.
    #[must_use]
    pub const fn high(&self) -> Option<Swing> {
        self.high
    }

    /// The last confirmed low.
    #[must_use]
    pub const fn low(&self) -> Option<Swing> {
        self.low
    }

    /// Takes a finished candle and answers with what it confirmed. One with a
    /// missing price is counted and passed over.
    pub fn push(&mut self, high: f64, low: f64, close: f64) -> Option<Confirmed> {
        let candle = self.seen;
        self.seen += 1;
        if ![high, low, close].into_iter().all(f64::is_finite) {
            return None;
        }
        self.candles.push(Watched {
            candle,
            high,
            low,
            close,
            for_low: 0,
            for_high: 0,
        });
        // The last turn's own candle is not watched again.
        let from = usize::from(self.last.is_some());
        let (lowest, highest) = self.furthest(from)?;
        let now = self.candles.len() - 1;
        let confirmed = (from..now).find_map(|at| {
            let watched = &mut self.candles[at];
            let (count, swing) = if high > watched.high && close > watched.close {
                (&mut watched.for_low, lowest)
            } else if low < watched.low && close < watched.close {
                (&mut watched.for_high, highest)
            } else {
                return None;
            };
            *count += 1;
            if *count < self.watches {
                return None;
            }
            match self.last {
                Some(last) if last.turn == swing.turn => last
                    .is_passed_by(swing.price)
                    .then_some(Confirmed::Moved(swing)),
                _ => Some(Confirmed::New(swing)),
            }
        });
        if let Some(Confirmed::New(swing) | Confirmed::Moved(swing)) = confirmed {
            self.candles.retain(|one| one.candle >= swing.candle);
            if matches!(confirmed, Some(Confirmed::New(_))) {
                self.is_broken = false;
                for one in &mut self.candles {
                    (one.for_low, one.for_high) = (0, 0);
                }
            }
            self.last = Some(swing);
            match swing.turn {
                Turn::High => self.high = Some(swing),
                Turn::Low => self.low = Some(swing),
            }
        }
        if self.candles.len() > KEPT {
            self.candles.remove(from);
        }
        confirmed
    }

    /// The lowest and the highest price from the candle `from` on, each at
    /// the first candle that had it.
    fn furthest(&self, from: usize) -> Option<(Swing, Swing)> {
        let mut candles = self.candles[from..].iter();
        let first = candles.next()?;
        let swing = |turn, price, candle| Swing {
            turn,
            price,
            candle,
        };
        let mut lowest = swing(Turn::Low, first.low, first.candle);
        let mut highest = swing(Turn::High, first.high, first.candle);
        for one in candles {
            if one.low < lowest.price {
                lowest = swing(Turn::Low, one.low, one.candle);
            }
            if one.high > highest.price {
                highest = swing(Turn::High, one.high, one.candle);
            }
        }
        Some((lowest, highest))
    }

    /// Whether a price of `high` and `low` went past the last turning point,
    /// told once for each.
    pub fn broken(&mut self, high: f64, low: f64) -> Option<Break> {
        let swing = self.last.filter(|_| !self.is_broken)?;
        let price = match swing.turn {
            Turn::High => high,
            Turn::Low => low,
        };
        if !swing.is_passed_by(price) {
            return None;
        }
        self.is_broken = true;
        let since = || self.candles.iter();
        Some(Break {
            swing,
            highest: since().fold(high, |most, one| most.max(one.high)),
            lowest: since().fold(low, |least, one| least.min(one.low)),
        })
    }
}

impl Swing {
    fn is_passed_by(&self, price: f64) -> bool {
        match self.turn {
            Turn::High => price > self.price,
            Turn::Low => price < self.price,
        }
    }
}

/// The last confirmed high and the last confirmed low at each candle, NaN
/// before the first.
///
/// # Errors
///
/// For no watches or series of different lengths.
pub fn swing_points(
    high: &[f64],
    low: &[f64],
    close: &[f64],
    watches: usize,
) -> IndicatorResult<(Vec<f64>, Vec<f64>)> {
    if high.len() != low.len() || high.len() != close.len() {
        return Err(IndicatorError::LengthMismatch);
    }
    let mut points = SwingPoints::new(watches)?;
    let price = |swing: Option<Swing>| swing.map_or(f64::NAN, |swing| swing.price);
    Ok(high
        .iter()
        .zip(low)
        .zip(close)
        .map(|((&high, &low), &close)| {
            points.push(high, low, close);
            (price(points.high), price(points.low))
        })
        .unzip())
}

/// The last high or low that stands out from the candles on both sides of
/// it, one finished candle at a time.
///
/// A high stands out when none of the `left` candles before it is higher and
/// each of the `right` ones after it is lower, so of two equal highs the
/// later one counts. It is known once those `right` candles have finished.
#[derive(Debug, Clone)]
pub struct Turns {
    turn: Turn,
    left: usize,
    right: usize,
    prices: VecDeque<f64>,
    last: Option<f64>,
}

impl Turns {
    /// Turns of one kind, `left` candles after and `right` candles before
    /// any further price.
    ///
    /// # Errors
    ///
    /// For no candles on a side.
    pub fn new(turn: Turn, left: usize, right: usize) -> IndicatorResult<Self> {
        if left == 0 || right == 0 {
            return Err(IndicatorError::BadPeriod);
        }
        Ok(Self {
            turn,
            left,
            right,
            prices: VecDeque::new(),
            last: None,
        })
    }

    /// Takes a finished candle's high, or its low for [`Turn::Low`], and
    /// answers with the last turn known by now. Nothing stands out from a
    /// missing price.
    pub fn push(&mut self, price: f64) -> Option<f64> {
        self.prices.push_back(price);
        if self.prices.len() > self.left + 1 + self.right {
            self.prices.pop_front();
        }
        if self.prices.len() == self.left + 1 + self.right {
            let middle = self.prices[self.left];
            let stands_out = self.prices.iter().enumerate().all(|(at, &other)| {
                let (below, same) = match self.turn {
                    Turn::High => (other < middle, other <= middle),
                    Turn::Low => (other > middle, other >= middle),
                };
                if at > self.left { below } else { same }
            });
            if stands_out {
                self.last = Some(middle);
            }
        }
        self.last
    }
}
