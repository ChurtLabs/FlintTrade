//! A scan view: the symbols of the market that match a saved scan now,
//! worked out with `flinttrade_core::scan` on its one-minute candles.
//! With no price feed there are no candles and nothing matches.
//!
//! The scan reads the closed candles of the future and of each
//! stock (the one still forming is left out, as the scanner reads
//! finished bars), the newest [`LOOKBACK`] of them. Options are not
//! scanned: their candles are repriced from the future's, so they would
//! only echo it. Every condition must hold, as in the scanner, and the
//! matches are ranked by the scanner's own order. A condition the core
//! cannot work out on these bars does not hold.

use flinttrade_core::scan::{
    evaluate::{self, Bars, Params},
    rank,
};

use crate::candles::Candle;
use crate::feed::Feed;
use crate::instrument::Instrument;
use crate::watchlist::{SavedScan, ScanRule};

/// The most candles a scan reads per symbol, newest last.
pub const LOOKBACK: usize = 500;

/// What a scan view scans: the future and the stocks.
#[must_use]
pub fn universe(feed: &Feed) -> Vec<Instrument> {
    std::iter::once(Instrument::NIFTY_FUT)
        .chain(feed.stocks.iter().map(|s| Instrument::Share(s.share)))
        .collect()
}

/// One symbol that matched.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Match {
    /// The symbol.
    pub instrument: Instrument,
    /// The scanner's figures for it: the last close, the change from the
    /// close before and the share of conditions that held.
    pub row: rank::Row,
}

/// A rule's parameters as the core reads them: a whole number where one is
/// wanted, a number otherwise, the default where none is saved.
struct RuleParams<'a>(&'a ScanRule);

/// A parameter that is not a whole number where one is wanted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NotWhole;

impl Params for RuleParams<'_> {
    type Error = NotWhole;

    fn int(&mut self, key: &'static str, default: i64) -> Result<i64, NotWhole> {
        match self.0.params.get(key) {
            None => Ok(default),
            Some(v) if v.is_finite() && v.fract() == 0.0 && v.abs() < 9.0e15 =>
            {
                #[allow(clippy::cast_possible_truncation)]
                Ok(*v as i64)
            }
            Some(_) => Err(NotWhole),
        }
    }

    fn float(&mut self, key: &'static str, default: f64) -> Result<f64, NotWhole> {
        Ok(self.0.params.get(key).copied().unwrap_or(default))
    }
}

/// The closed candles a scan reads from `candles`: all but the newest, the
/// last [`LOOKBACK`] of them.
fn closed(candles: &[Candle]) -> &[Candle] {
    let done = candles.len().saturating_sub(1);
    &candles[done.saturating_sub(LOOKBACK)..done]
}

/// Whether `scan` holds on `candles` (oldest first, all closed), and its
/// score: the share of conditions that held.
#[must_use]
pub fn holds(scan: &SavedScan, candles: &[Candle]) -> (bool, f64) {
    #[allow(clippy::cast_precision_loss)]
    let column = |f: fn(&Candle) -> f64| candles.iter().map(f).collect::<Vec<f64>>();
    let (open, high, low, close) = (
        column(|c| c.open),
        column(|c| c.high),
        column(|c| c.low),
        column(|c| c.close),
    );
    #[allow(clippy::cast_precision_loss)]
    let volume = column(|c| c.volume as f64);
    let bars = Bars {
        open: &open,
        high: &high,
        low: &low,
        close: &close,
        volume: &volume,
    };
    let held: Vec<bool> = scan
        .rules
        .iter()
        .map(|rule| {
            rule.condition().is_some_and(|condition| {
                evaluate::evaluate(&condition, &bars, &mut RuleParams(rule)).unwrap_or(false)
            })
        })
        .collect();
    let combined = evaluate::combine(&held);
    (combined.matched, combined.score)
}

/// The symbols of [`universe`] that match `scan` on `feed`'s closed
/// candles, in the scanner's order: score high to low, then symbol.
#[must_use]
pub fn matches(scan: &SavedScan, feed: &Feed) -> Vec<Match> {
    let mut found: Vec<Match> = Vec::new();
    for instrument in universe(feed) {
        let Some(candles) = feed.own_candles(instrument) else {
            continue;
        };
        let candles: Vec<Candle> = candles.iter().copied().collect();
        let bars = closed(&candles);
        let (matched, score) = holds(scan, bars);
        if !matched {
            continue;
        }
        let last = bars.last().map_or(0.0, |c| c.close);
        let before = bars.len().checked_sub(2).map(|i| bars[i].close);
        found.push(Match {
            instrument,
            row: rank::row(rank::Hit {
                last_close: last,
                close_before: before,
                score,
            }),
        });
    }
    let keys: Vec<(f64, Vec<u32>)> = found
        .iter()
        .map(|m| {
            (
                m.row.score,
                m.instrument.short().chars().map(u32::from).collect(),
            )
        })
        .collect();
    rank::order(&keys).into_iter().map(|i| found[i]).collect()
}

/// The newest closed candle's index in the market's count, which changes
/// exactly when a scan view needs working out again.
#[must_use]
pub fn closed_mark(feed: &Feed) -> u64 {
    (feed.first_index + feed.candles.len() as u64).saturating_sub(1)
}

/// The scan views' matches, kept until the next candle closes or the scan
/// changes.
#[derive(Clone, Debug, Default)]
pub struct ScanCache {
    key: Option<(u64, SavedScan)>,
    found: Vec<Match>,
}

impl ScanCache {
    /// `scan`'s matches on `feed`, worked out again only when a candle has
    /// closed since or the scan is another.
    pub fn matches(&mut self, scan: &SavedScan, feed: &Feed) -> &[Match] {
        let mark = closed_mark(feed);
        let fresh = matches!(&self.key, Some((m, s)) if *m == mark && s == scan);
        if !fresh {
            self.found = matches(scan, feed);
            self.key = Some((mark, scan.clone()));
        }
        &self.found
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watchlist::ready_made_scans;
    use flinttrade_core::ist::IstDateTime;
    use time::{Date, Month, Time};

    fn monday() -> Date {
        Date::from_calendar_date(2026, Month::December, 14).expect("date")
    }

    fn candles(closes: &[f64]) -> Vec<Candle> {
        let at = IstDateTime::new(monday(), Time::from_hms(10, 0, 0).expect("time"));
        closes
            .iter()
            .map(|&c| Candle {
                time: at,
                open: c,
                high: c + 1.0,
                low: c - 1.0,
                close: c,
                volume: 100,
            })
            .collect()
    }

    fn scan(rules: Vec<ScanRule>) -> SavedScan {
        SavedScan {
            id: 1,
            name: "test".to_owned(),
            rules,
        }
    }

    fn rule(indicator: &str, operator: &str, value: &[f64], params: &[(&str, f64)]) -> ScanRule {
        ScanRule {
            indicator: indicator.to_owned(),
            operator: operator.to_owned(),
            value: value.to_vec(),
            params: params.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect(),
        }
    }

    #[test]
    fn conditions_read_the_bars_as_the_core_does() {
        // Rising closes: RSI is 100, so above 60 holds and below 40 does not.
        let rising: Vec<f64> = (0..40).map(|i| 100.0 + f64::from(i)).collect();
        let up = candles(&rising);
        let strong = scan(vec![rule("rsi", "above", &[60.0], &[("period", 14.0)])]);
        let weak = scan(vec![rule("rsi", "below", &[40.0], &[("period", 14.0)])]);
        assert_eq!(holds(&strong, &up), (true, 1.0));
        assert_eq!(holds(&weak, &up), (false, 0.0));
        // Both together: every condition must hold; the score is the share.
        let both = scan(vec![strong.rules[0].clone(), weak.rules[0].clone()]);
        assert_eq!(holds(&both, &up), (false, 0.5));
        // A fast EMA over a slow one on a rise.
        let ema = scan(vec![rule(
            "ema_cross",
            "above",
            &[0.0],
            &[("fast", 5.0), ("slow", 10.0)],
        )]);
        assert!(holds(&ema, &up).0);
        let falling: Vec<f64> = rising.iter().rev().copied().collect();
        assert!(!holds(&ema, &candles(&falling)).0);
        // Too few bars, no bars, or a parameter that is not whole: no match.
        assert!(!holds(&strong, &candles(&[1.0, 2.0])).0);
        assert!(!holds(&strong, &[]).0);
        let odd = scan(vec![rule("rsi", "above", &[60.0], &[("period", 14.5)])]);
        assert!(!holds(&odd, &up).0);
        // No conditions never match.
        assert_eq!(holds(&scan(Vec::new()), &up), (false, 0.0));
    }

    #[test]
    fn a_volume_spike_reads_the_volumes() {
        let mut bars = candles(&[100.0; 30]);
        if let Some(last) = bars.last_mut() {
            last.volume = 400;
        }
        let spike = scan(vec![rule(
            "volume_spike",
            "above",
            &[1.5],
            &[("avg_period", 20.0)],
        )]);
        assert!(holds(&spike, &bars).0);
        let quiet = candles(&[100.0; 30]);
        assert!(!holds(&spike, &quiet).0);
    }

    #[test]
    fn a_scan_view_matches_the_test_market_on_closed_candles() {
        let mut feed = Feed::test_market(31, monday());
        for _ in 0..1_200 {
            feed.step();
        }
        feed.reprice();
        assert_eq!(universe(&feed).len(), 1 + crate::feed::STOCKS);
        // A condition every symbol meets matches the whole universe.
        let everyone = scan(vec![rule("rsi", "between", &[0.0, 100.0], &[])]);
        let all = matches(&everyone, &feed);
        assert_eq!(all.len(), universe(&feed).len());
        // Ranked as the scanner ranks: equal scores, so by symbol.
        let names: Vec<String> = all.iter().map(|m| m.instrument.short()).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
        // Each match's figures are the closed candles', not the forming one.
        for m in &all {
            let own = feed.own_candles(m.instrument).expect("candles");
            let last_closed = own[own.len() - 2].close;
            assert!((m.row.ltp - (last_closed * 100.0).round() / 100.0).abs() < 1e-9);
        }
        // A condition nothing meets matches nothing.
        let nobody = scan(vec![rule("rsi", "above", &[100.0], &[])]);
        assert!(matches(&nobody, &feed).is_empty());
        // The ready-made scans split the market: RSI above 60 and below 40
        // never both match one symbol.
        let made = ready_made_scans();
        let strong = matches(&made[0], &feed);
        let weak = matches(&made[1], &feed);
        assert!(
            strong
                .iter()
                .all(|s| weak.iter().all(|w| w.instrument != s.instrument))
        );
    }

    #[test]
    fn the_cache_works_out_again_only_when_a_candle_closes() {
        let mut feed = Feed::test_market(31, monday());
        for _ in 0..90 {
            feed.step();
        }
        let everyone = scan(vec![rule("rsi", "between", &[0.0, 100.0], &[])]);
        let mut cache = ScanCache::default();
        let first = cache.matches(&everyone, &feed).to_vec();
        let mark = closed_mark(&feed);
        // Ticks inside the forming candle keep the mark; the tick after
        // them opens a new candle and closes this one.
        let left = crate::feed::CANDLE_SECONDS - feed.seconds % crate::feed::CANDLE_SECONDS;
        for _ in 0..left {
            feed.step();
        }
        assert_eq!(closed_mark(&feed), mark);
        assert_eq!(cache.matches(&everyone, &feed), first.as_slice());
        feed.step();
        assert_eq!(closed_mark(&feed), mark + 1);
        // Another scan is worked out at once.
        let nobody = scan(vec![rule("rsi", "above", &[100.0], &[])]);
        assert!(cache.matches(&nobody, &feed).is_empty());
    }
}
