//! Candle patterns: shapes of one, two or three candles that traders read
//! as a turn, a run or a pause.
//!
//! The rules and their limits are those of FlintTrade's screener
//! (`flinttrade_screener.candlestick_patterns`). A pattern is a shape, not a
//! forecast: each is named at the candle that completes it, with how clearly
//! it is drawn. A candle with no range, or whose prices are not numbers,
//! takes part in none.

/// A doji's body is at most this share of its range.
const DOJI_BODY: f64 = 0.10;
/// A hammer's or a shooting star's body is at most this share.
const HAMMER_BODY: f64 = 0.35;
/// Its long wick is at least this many bodies, the other at most one.
const HAMMER_WICK: f64 = 2.0;
/// A star's first and third bodies are at least this share of their ranges.
const STAR_BODY: f64 = 0.60;
/// Its middle body is at most this share.
const STAR_MIDDLE: f64 = 0.30;
/// Each of three soldiers' or crows' bodies is at least this share.
const SOLDIER_BODY: f64 = 0.55;
/// The wick ahead of each is at most this share.
const SOLDIER_WICK: f64 = 0.20;

/// One candle's four prices.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ohlc {
    /// The open.
    pub open: f64,
    /// The high.
    pub high: f64,
    /// The low.
    pub low: f64,
    /// The close.
    pub close: f64,
}

/// A shape candles make.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PatternKind {
    /// Opened and closed at almost the same price.
    Doji,
    /// A small body over a long lower wick.
    Hammer,
    /// A small body under a long upper wick.
    ShootingStar,
    /// A rise whose body covers the fall before it.
    BullishEngulfing,
    /// A fall whose body covers the rise before it.
    BearishEngulfing,
    /// A large fall, a small body below it, a large rise past its middle.
    MorningStar,
    /// A large rise, a small body above it, a large fall past its middle.
    EveningStar,
    /// Three large rises, each closing higher, near its high.
    ThreeWhiteSoldiers,
    /// Three large falls, each closing lower, near its low.
    ThreeBlackCrows,
}

impl PatternKind {
    /// Every pattern.
    pub const ALL: [Self; 9] = [
        Self::Doji,
        Self::Hammer,
        Self::ShootingStar,
        Self::BullishEngulfing,
        Self::BearishEngulfing,
        Self::MorningStar,
        Self::EveningStar,
        Self::ThreeWhiteSoldiers,
        Self::ThreeBlackCrows,
    ];

    /// Whether traders read it as a rise (`Some(true)`), a fall, or neither.
    #[must_use]
    pub const fn rises(self) -> Option<bool> {
        match self {
            Self::Doji => None,
            Self::Hammer
            | Self::BullishEngulfing
            | Self::MorningStar
            | Self::ThreeWhiteSoldiers => Some(true),
            Self::ShootingStar
            | Self::BearishEngulfing
            | Self::EveningStar
            | Self::ThreeBlackCrows => Some(false),
        }
    }
}

/// A pattern in a run of candles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoundPattern {
    /// The place of the candle that completes it.
    pub at: usize,
    /// Which.
    pub kind: PatternKind,
    /// How clearly it is drawn, 0 to 1.
    pub strength: f64,
}

/// Every pattern in `candles`, in the order their last candles come.
#[must_use]
pub fn candle_patterns(candles: &[Ohlc]) -> Vec<FoundPattern> {
    let mut found = Vec::new();
    for (at, last) in candles.iter().enumerate() {
        let mut add = |kind, strength: f64| {
            found.push(FoundPattern {
                at,
                kind,
                strength: strength.clamp(0.0, 1.0),
            });
        };
        if let Some((kind, strength)) = single(last) {
            add(kind, strength);
        }
        if let Some(kind) = at.checked_sub(1).and_then(|k| engulfing(&candles[k], last)) {
            add(kind, last.body_share());
        }
        if let Some(first) = at.checked_sub(2) {
            let three = [&candles[first], &candles[at - 1], last];
            for kind in star(three).into_iter().chain(three_in_a_row(three)) {
                add(kind, last.body_share());
            }
        }
    }
    found
}

impl Ohlc {
    /// Its high less its low; zero when a price is not a number.
    fn range(&self) -> f64 {
        let range = self.high - self.low;
        if [self.open, range, self.close].iter().all(|v| v.is_finite()) {
            range.max(0.0)
        } else {
            0.0
        }
    }

    /// `part` as a share of its range; zero on a candle with none.
    fn share(&self, part: f64) -> f64 {
        let range = self.range();
        if range > 0.0 { part / range } else { 0.0 }
    }

    /// Its body as a share of its range.
    fn body_share(&self) -> f64 {
        self.share((self.close - self.open).abs())
    }

    /// The wick over its body.
    fn upper(&self) -> f64 {
        self.high - self.open.max(self.close)
    }

    /// The wick under it.
    fn lower(&self) -> f64 {
        self.open.min(self.close) - self.low
    }

    fn rose(&self) -> bool {
        self.close > self.open
    }

    fn fell(&self) -> bool {
        self.close < self.open
    }
}

/// The pattern one candle makes, and how clearly: a hammer or a shooting
/// star before a doji.
fn single(c: &Ohlc) -> Option<(PatternKind, f64)> {
    if c.range() <= 0.0 {
        return None;
    }
    let body = (c.close - c.open).abs();
    if body > 0.0 && c.body_share() <= HAMMER_BODY {
        let (upper, lower) = (c.upper(), c.lower());
        if lower >= HAMMER_WICK * body && upper <= body {
            return Some((PatternKind::Hammer, c.share(lower)));
        }
        if upper >= HAMMER_WICK * body && lower <= body {
            return Some((PatternKind::ShootingStar, c.share(upper)));
        }
    }
    (c.body_share() <= DOJI_BODY).then(|| (PatternKind::Doji, 1.0 - c.body_share()))
}

/// Whether `last`'s body covers that of `before`, which went the other way.
fn engulfing(before: &Ohlc, last: &Ohlc) -> Option<PatternKind> {
    if last.rose() && before.fell() && last.open <= before.close && last.close >= before.open {
        return Some(PatternKind::BullishEngulfing);
    }
    (last.fell() && before.rose() && last.open >= before.close && last.close <= before.open)
        .then_some(PatternKind::BearishEngulfing)
}

fn star([first, middle, last]: [&Ohlc; 3]) -> Option<PatternKind> {
    if first.body_share() < STAR_BODY
        || last.body_share() < STAR_BODY
        || middle.range() <= 0.0
        || middle.body_share() > STAR_MIDDLE
    {
        return None;
    }
    let half = f64::midpoint(first.open, first.close);
    if first.fell() && last.rose() && middle.close < first.close && last.close > half {
        return Some(PatternKind::MorningStar);
    }
    (first.rose() && last.fell() && middle.close > first.close && last.close < half)
        .then_some(PatternKind::EveningStar)
}

fn three_in_a_row(three: [&Ohlc; 3]) -> Option<PatternKind> {
    let [a, b, c] = three;
    if three.iter().any(|x| x.body_share() < SOLDIER_BODY) {
        return None;
    }
    let all = |of: fn(&Ohlc) -> bool| three.iter().all(|x| of(x));
    if all(Ohlc::rose)
        && a.close < b.close
        && b.close < c.close
        && all(|x| x.share(x.upper()) <= SOLDIER_WICK)
    {
        return Some(PatternKind::ThreeWhiteSoldiers);
    }
    (all(Ohlc::fell)
        && a.close > b.close
        && b.close > c.close
        && all(|x| x.share(x.lower()) <= SOLDIER_WICK))
    .then_some(PatternKind::ThreeBlackCrows)
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn c(open: f64, high: f64, low: f64, close: f64) -> Ohlc {
        Ohlc {
            open,
            high,
            low,
            close,
        }
    }

    fn kinds(candles: &[Ohlc]) -> Vec<(usize, PatternKind)> {
        candle_patterns(candles)
            .iter()
            .map(|p| (p.at, p.kind))
            .collect()
    }

    #[test]
    fn the_screeners_own_sample_reads_the_same() {
        // `make_sample_pattern_scan`, and what Python's `detect_patterns`
        // gives for it.
        let sample = [
            c(100.0, 101.0, 99.0, 100.5),
            c(100.5, 101.0, 99.5, 99.8),
            c(99.5, 102.0, 99.4, 101.8),
            c(101.5, 102.5, 100.5, 101.52),
            c(101.0, 101.2, 99.0, 100.9),
            c(100.9, 101.9, 100.85, 101.8),
            c(101.4, 102.9, 101.35, 102.8),
            c(102.4, 103.9, 102.35, 103.8),
        ];
        assert_eq!(kinds(&sample), PYTHON_SAMPLE);
    }

    const PYTHON_SAMPLE: [(usize, PatternKind); 7] = [
        (0, PatternKind::Hammer),
        (1, PatternKind::BearishEngulfing),
        (2, PatternKind::BullishEngulfing),
        (3, PatternKind::Doji),
        (4, PatternKind::Doji),
        (5, PatternKind::BullishEngulfing),
        (7, PatternKind::ThreeWhiteSoldiers),
    ];

    #[test]
    fn stars_need_a_small_middle_beyond_the_first_close() {
        let fall = c(110.0, 110.5, 99.5, 100.0);
        let small = c(99.0, 100.0, 98.0, 98.7);
        let rise = c(99.5, 107.5, 99.0, 107.0);
        assert!(kinds(&[fall, small, rise]).contains(&(2, PatternKind::MorningStar)));
        // Closing short of the first body's middle is none.
        let short = c(99.5, 104.5, 99.0, 104.0);
        assert!(!kinds(&[fall, small, short]).contains(&(2, PatternKind::MorningStar)));
        let mirror = |x: Ohlc| {
            c(
                200.0 - x.open,
                200.0 - x.low,
                200.0 - x.high,
                200.0 - x.close,
            )
        };
        assert!(
            kinds(&[mirror(fall), mirror(small), mirror(rise)])
                .contains(&(2, PatternKind::EveningStar))
        );
    }

    #[test]
    fn a_long_wick_over_a_small_body_is_a_shooting_star_and_three_falls_are_crows() {
        assert_eq!(
            kinds(&[c(100.0, 103.0, 99.9, 100.5)]),
            [(0, PatternKind::ShootingStar)]
        );
        let crow = |top: f64| c(top, top + 0.1, top - 1.1, top - 1.0);
        assert!(
            kinds(&[crow(103.0), crow(102.5), crow(102.0)])
                .contains(&(2, PatternKind::ThreeBlackCrows))
        );
    }

    #[test]
    fn a_candle_with_no_range_or_no_price_makes_nothing() {
        let flat = c(100.0, 100.0, 100.0, 100.0);
        let none = c(f64::NAN, 101.0, 99.0, 100.0);
        assert!(kinds(&[flat, flat, flat, none, none, none]).is_empty());
        assert!(kinds(&[]).is_empty());
    }

    #[test]
    fn how_clearly_it_is_drawn_stays_between_nothing_and_one() {
        let doji = candle_patterns(&[c(100.0, 101.0, 99.0, 100.1)]);
        assert_eq!(doji.len(), 1);
        assert!((doji[0].strength - 0.95).abs() < 1e-9);
        assert_eq!(doji[0].kind.rises(), None);
    }
}
