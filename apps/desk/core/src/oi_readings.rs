//! What the change in open interest means, for the open interest widget's
//! Signals view: each option's price and open interest read together (a
//! build-up, covering or unwinding), the future's the same way, the changes
//! far larger than the rest, and where the put-call ratio went since the
//! day's first figure. The readings are `flinttrade-core`'s
//! ([`classify`], [`unusual_oi`] and [`oi_trend`]); nothing here draws.
//!
//! The price change is from yesterday's close and the open interest's from
//! the day's first figure, which is what the feed gives of each.

use flinttrade_core::Decimal;
use flinttrade_core::options::OptionKind;
use flinttrade_core::options::chain::ChainRow;
use flinttrade_core::options::chain::analytics::{
    Direction, OiRow, OiSignal, classify, oi_trend, unusual_oi,
};
use flinttrade_view::words::{desk, glossary::OI, oi_signal};

use crate::oi_view::{change_text, ratio_text};

/// How many standard deviations above the usual size a change must be to
/// be called unusual.
pub const UNUSUAL_FROM: f64 = 2.0;

/// The day's price change of a strike's two options, in percent of
/// yesterday's close; `None` where either price is not known.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Moves {
    /// The strike.
    pub strike: f64,
    /// The call's.
    pub call: Option<Decimal>,
    /// The put's.
    pub put: Option<Decimal>,
}

/// The future's price change in percent, and its open interest's in units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FutureMove {
    /// The price's.
    pub price: Decimal,
    /// The open interest's.
    pub oi: i64,
}

/// One contract's price and open interest read together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    /// What they mean.
    pub signal: OiSignal,
    /// It in words.
    pub words: &'static str,
    /// The changes behind it: `+4.20%, OI +2.50 L`.
    pub figures: String,
    /// Whether the open interest changed far more than at the others.
    pub unusual: bool,
}

/// One strike's readings.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadRow {
    /// The strike.
    pub strike: f64,
    /// The call's; `None` while a price or a first figure is missing.
    pub call: Option<Reading>,
    /// The put's.
    pub put: Option<Reading>,
}

/// The Signals view's figures.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Readings {
    /// The future's.
    pub future: Option<Reading>,
    /// Where the put-call ratio went since the first figure, in words.
    pub pcr: Option<String>,
    /// The strikes shown, lowest first.
    pub rows: Vec<ReadRow>,
}

/// Which way `percent` went, as shown to two places.
fn direction(percent: Decimal) -> Direction {
    match percent.round_dp(2) {
        p if p.is_zero() => Direction::Flat,
        p if p.is_sign_positive() => Direction::Up,
        _ => Direction::Down,
    }
}

/// `percent` and the change in open interest read together.
#[must_use]
pub fn read(percent: Decimal, oi: i64, unusual: bool) -> Reading {
    let signal = classify(Some(direction(percent)), oi);
    Reading {
        signal,
        words: oi_signal(signal),
        figures: format!(
            "{}, {} {}",
            crate::quotes::pct_text(percent, 2),
            OI,
            change_text(oi)
        ),
        unusual,
    }
}

/// The readings of `now`, the chain's rows, against `opening`, the day's
/// first figures, for the strikes in `shown`.
#[must_use]
pub fn readings(
    now: &[ChainRow],
    opening: &[ChainRow],
    moves: &[Moves],
    future: Option<FutureMove>,
    shown: &[f64],
) -> Readings {
    let same = |a: f64, b: f64| (a - b).abs() < 1e-6;
    let plain = |r: &ChainRow| OiRow {
        strike: r.strike,
        ce_oi: r.ce_oi,
        pe_oi: r.pe_oi,
        ce_volume: r.ce_volume,
        pe_volume: r.pe_volume,
        ce_ltp: r.ce_ltp,
        pe_ltp: r.pe_ltp,
        ..OiRow::default()
    };
    // Only the strikes with a first figure, so that both ratios are over
    // the same contracts.
    let (first, last): (Vec<OiRow>, Vec<OiRow>) = now
        .iter()
        .filter_map(|r| {
            let was = opening.iter().find(|o| same(o.strike, r.strike))?;
            Some((
                plain(was),
                OiRow {
                    ce_change: r.ce_oi.checked_sub(was.ce_oi),
                    pe_change: r.pe_oi.checked_sub(was.pe_oi),
                    ..plain(r)
                },
            ))
        })
        .unzip();
    let unusual = unusual_oi(&last, UNUSUAL_FROM);
    let stands_out = |strike: f64, kind: OptionKind| {
        unusual
            .iter()
            .any(|u| same(u.strike, strike) && u.option_type == kind)
    };
    let rows = shown
        .iter()
        .map(|&strike| {
            let row = last.iter().find(|r| same(r.strike, strike));
            let went = moves.iter().find(|m| same(m.strike, strike));
            let side = |percent: Option<Decimal>, oi: Option<i64>, kind| {
                Some(read(percent?, oi?, stands_out(strike, kind)))
            };
            ReadRow {
                strike,
                call: side(
                    went.and_then(|m| m.call),
                    row.and_then(|r| r.ce_change),
                    OptionKind::Call,
                ),
                put: side(
                    went.and_then(|m| m.put),
                    row.and_then(|r| r.pe_change),
                    OptionKind::Put,
                ),
            }
        })
        .collect();
    let pcr = oi_trend(&[first, last], 0).ok().and_then(|trend| {
        let ratio = |i: usize| trend.sessions.get(i).and_then(|s| s.overall_pcr);
        let (was, is) = (ratio(0)?, ratio(1)?);
        Some(desk::pcr_went(
            &ratio_text(Some(was)),
            &ratio_text(Some(is)),
            trend.pcr_trend,
        ))
    });
    Readings {
        future: future.map(|f| read(f.price, f.oi, false)),
        pcr,
        rows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pct(text: &str) -> Decimal {
        text.parse().expect("decimal")
    }

    fn row(strike: f64, ce_oi: i64, pe_oi: i64) -> ChainRow {
        ChainRow {
            strike,
            ce_oi,
            pe_oi,
            ..ChainRow::default()
        }
    }

    #[::core::prelude::v1::test]
    fn price_and_open_interest_are_read_together() {
        for (percent, oi, signal) in [
            ("4.2", 250_000, OiSignal::LongBuildup),
            ("4.2", -250_000, OiSignal::ShortCovering),
            ("-4.2", 250_000, OiSignal::ShortBuildup),
            ("-4.2", -250_000, OiSignal::LongUnwinding),
            // Less than is shown is no move.
            ("0.001", 250_000, OiSignal::OiAddition),
            ("0.0", 0, OiSignal::Neutral),
        ] {
            assert_eq!(
                read(pct(percent), oi, false).signal,
                signal,
                "{percent} {oi}"
            );
        }
        let reading = read(pct("4.2"), 250_000, false);
        assert_eq!(reading.words, "Long build-up");
        assert_eq!(reading.figures, "+4.20%, OI +2.50 L");
    }

    #[::core::prelude::v1::test]
    fn each_side_has_its_own_reading_and_a_missing_figure_has_none() {
        let opening = [row(100.0, 1_000, 1_000), row(110.0, 1_000, 1_000)];
        let now = [
            row(100.0, 1_500, 900),
            row(110.0, 800, 1_000),
            row(120.0, 50, 50),
        ];
        let moves = [
            Moves {
                strike: 100.0,
                call: Some(pct("10.0")),
                put: Some(pct("-8.0")),
            },
            Moves {
                strike: 110.0,
                call: None,
                put: Some(pct("1.0")),
            },
            Moves {
                strike: 120.0,
                call: Some(pct("1.0")),
                put: Some(pct("1.0")),
            },
        ];
        let read = readings(&now, &opening, &moves, None, &[100.0, 110.0, 120.0]);
        let signal = |r: &Option<Reading>| r.as_ref().map(|r| r.signal);
        assert_eq!(signal(&read.rows[0].call), Some(OiSignal::LongBuildup));
        assert_eq!(signal(&read.rows[0].put), Some(OiSignal::LongUnwinding));
        // No price for the call; nothing first seen at 120.
        assert_eq!(signal(&read.rows[1].call), None);
        assert_eq!(signal(&read.rows[1].put), Some(OiSignal::PriceUpFlatOi));
        assert_eq!(
            (signal(&read.rows[2].call), signal(&read.rows[2].put)),
            (None, None)
        );
        assert_eq!(read.future, None);
        // 2,000 over 2,000 then; 1,900 over 2,300 now, at the two strikes
        // with a first figure.
        assert_eq!(read.pcr.as_deref(), Some("1.00 to 0.83, falling"));
    }

    #[::core::prelude::v1::test]
    fn a_change_far_larger_than_the_rest_stands_out() {
        let strikes: Vec<f64> = (0..10).map(|i| 100.0 + f64::from(i)).collect();
        let opening: Vec<ChainRow> = strikes.iter().map(|&k| row(k, 1_000, 1_000)).collect();
        let now: Vec<ChainRow> = strikes
            .iter()
            .map(|&k| row(k, if k > 108.5 { 9_000 } else { 1_010 }, 1_010))
            .collect();
        let moves: Vec<Moves> = strikes
            .iter()
            .map(|&strike| Moves {
                strike,
                call: Some(pct("1.0")),
                put: Some(pct("1.0")),
            })
            .collect();
        let read = readings(&now, &opening, &moves, None, &strikes);
        let marked: Vec<f64> = read
            .rows
            .iter()
            .filter(|r| r.call.as_ref().is_some_and(|c| c.unusual))
            .map(|r| r.strike)
            .collect();
        assert_eq!(marked, vec![109.0]);
        assert!(
            read.rows
                .iter()
                .all(|r| r.put.as_ref().is_some_and(|p| !p.unusual))
        );
    }

    #[::core::prelude::v1::test]
    fn with_nothing_to_count_from_there_is_no_reading() {
        let now = [row(100.0, 1_500, 900)];
        let read = readings(
            &now,
            &[],
            &[],
            Some(FutureMove {
                price: pct("-0.4"),
                oi: 65,
            }),
            &[100.0],
        );
        assert_eq!(read.rows[0].call, None);
        assert_eq!(read.pcr, None);
        assert_eq!(read.future.map(|f| f.signal), Some(OiSignal::ShortBuildup));
    }
}
