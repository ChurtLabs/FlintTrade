//! What the open interest widget shows, worked out by `flinttrade-core` and
//! put in words with `flinttrade-view`.
//!
//! Open interest by strike and its change since the open come from the
//! core's OI profile; the totals and the put-call ratio from its PCR; max
//! pain and GEX from `oi::max_pain` and `oi::gamma_exposure`, which answer
//! nothing when the open interest's unit is not known; the gamma flip from
//! `oi::gamma_flip`; gamma density and the one-day move from
//! `chain::gamma::gamma_density`. Gammas and IVs are the core's, on the
//! synthetic future (see [`crate::analytics`]). Nothing here draws.

use flinttrade_core::Decimal;
use flinttrade_core::options::RiskFreeRate;
use flinttrade_core::options::chain::ChainRow;
use flinttrade_core::options::chain::gamma::gamma_density;
use flinttrade_core::options::chain::positioning::{OiProfile, oi_profile, pcr};
use flinttrade_core::options::oi::{
    FlipRange, FlipStrike, GexStrike, OiUnit, OpenInterest, PainStrike, gamma_exposure, gamma_flip,
    max_pain,
};
use flinttrade_view::{
    en_in,
    words::{desk, pcr_sentiment},
};

use crate::analytics::{self, Priced, Quote};
use crate::feed::{Feed, LOT};
use crate::oi_book::{Snapshot, StrikeOi};

/// Strikes each side of the money shown by default.
pub const DEFAULT_EACH_SIDE: usize = 8;
/// The fewest strikes each side.
pub const MIN_EACH_SIDE: usize = 2;
/// The most strikes each side.
pub const MAX_EACH_SIDE: usize = 20;
/// How far either side of the forward the gamma flip is looked for.
pub const FLIP_REACH: f64 = 0.06;
/// Levels tried for the gamma flip.
pub const FLIP_STEPS: usize = 97;
/// Rows the tracker keeps, newest first.
pub const TRACKER_ROWS: usize = 8;
/// Strikes each side of the money in the tracker.
pub const TRACKER_EACH_SIDE: usize = 3;

/// Everything the widget reads from the market, so a test can hand in an
/// unknown unit.
#[derive(Clone, Debug)]
pub struct Inputs {
    /// Open interest now, lowest strike first.
    pub now: Vec<StrikeOi>,
    /// This session's snapshots, the open first.
    pub snapshots: Vec<Snapshot>,
    /// The chain's prices.
    pub quotes: Vec<Quote>,
    /// Years to the cut-off.
    pub years: f64,
    /// The rate.
    pub rate: RiskFreeRate,
    /// The unit the open interest is in.
    pub unit: OiUnit,
    /// Units in a lot.
    pub lot: u64,
}

impl Inputs {
    /// The made-up market's figures now.
    #[must_use]
    pub fn from_feed(feed: &Feed) -> Self {
        let years = flinttrade_core::options::expiry::years_to_expiry(feed.now(), feed.expiry);
        Self {
            now: feed.oi.now(),
            snapshots: feed.oi.snapshots.clone(),
            quotes: feed
                .chain
                .iter()
                .map(|r| (r.strike, r.call.ltp, r.put.ltp))
                .collect(),
            years,
            rate: feed.rate(),
            unit: crate::oi_book::OI_UNIT,
            lot: u64::from(LOT),
        }
    }

    fn with_unit(&self, strikes: &[StrikeOi]) -> Vec<(u32, OpenInterest, OpenInterest)> {
        strikes
            .iter()
            .map(|s| {
                let oi = |value| OpenInterest {
                    value,
                    unit: self.unit,
                };
                (s.strike, oi(s.call), oi(s.put))
            })
            .collect()
    }

    fn rows(&self, priced: &Priced, strikes: &[StrikeOi]) -> Vec<ChainRow> {
        // The made-up book is in contracts; any other unit (a test's) is
        // put on each figure here.
        let mut rows = analytics::chain_rows(priced, strikes, self.lot);
        if self.unit != crate::oi_book::OI_UNIT {
            for (row, s) in rows.iter_mut().zip(strikes) {
                let shown = |value| {
                    analytics::shown_oi(
                        OpenInterest {
                            value,
                            unit: self.unit,
                        },
                        self.lot,
                    )
                };
                row.ce_oi = shown(s.call);
                row.pe_oi = shown(s.put);
                row.ce_volume = shown(s.call_volume);
                row.pe_volume = shown(s.put_volume);
            }
        }
        rows
    }
}

/// One strike's bars.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bars {
    /// The strike.
    pub strike: f64,
    /// Call open interest, in units when known.
    pub call: f64,
    /// Put open interest.
    pub put: f64,
    /// Change in call open interest since the open.
    pub call_change: f64,
    /// Change in put open interest since the open.
    pub put_change: f64,
}

/// Gamma exposure, when the unit is known.
#[derive(Clone, Debug, PartialEq)]
pub struct Gex {
    /// `(strike, net)` for the strikes shown.
    pub net: Vec<(f64, f64)>,
    /// The chain's net GEX, in words.
    pub total: String,
    /// The gamma flip, if there is one in range.
    pub flip: Option<f64>,
    /// The flip, in words.
    pub flip_text: String,
}

/// Gamma density.
#[derive(Clone, Debug, PartialEq)]
pub struct Density {
    /// `(strike, gamma x OI over one day)` for the strikes shown.
    pub values: Vec<(f64, f64)>,
    /// The peak strike, in words.
    pub peak: String,
    /// The one-day one-sigma band, in words.
    pub band: String,
}

/// One row of the tracker.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackerRow {
    /// When, in words: `10:30` or Now.
    pub time: String,
    /// Change in call open interest since the open, per strike.
    pub calls: Vec<i64>,
    /// Change in put open interest since the open, per strike.
    pub puts: Vec<i64>,
}

/// Change by strike through the day.
#[derive(Clone, Debug, PartialEq)]
pub struct Tracker {
    /// The strikes, lowest first.
    pub strikes: Vec<f64>,
    /// Newest first.
    pub rows: Vec<TrackerRow>,
}

/// The widget's figures, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct OiView {
    /// The forward the figures were read on (the synthetic future), or the
    /// at-the-money strike when the chain gives none.
    pub forward: f64,
    /// The strike nearest the forward.
    pub atm: f64,
    /// Whether the open interest's unit is known.
    pub unit_known: bool,
    /// The strikes shown, lowest first.
    pub bars: Vec<Bars>,
    /// Total call open interest.
    pub call_oi: String,
    /// Total put open interest.
    pub put_oi: String,
    /// Change in call open interest since the open.
    pub call_change: String,
    /// Change in put open interest since the open.
    pub put_change: String,
    /// Put-call ratio of open interest, with what it suggests.
    pub pcr: String,
    /// Put-call ratio of volume.
    pub pcr_volume: String,
    /// The strike with the most call open interest.
    pub most_call: String,
    /// The strike with the most put open interest.
    pub most_put: String,
    /// Max pain, as a strike.
    pub max_pain: Option<f64>,
    /// Max pain in words, or not available.
    pub max_pain_text: String,
    /// GEX, or `None` when the unit is not known.
    pub gex: Option<Gex>,
    /// Gamma density, when the chain gives one.
    pub density: Option<Density>,
    /// The tracker.
    pub tracker: Tracker,
}

/// Open interest in lakh or crore: `1.25 Cr`.
#[must_use]
pub fn oi_text(units: i64) -> String {
    if units.unsigned_abs() < 100_000 {
        en_in::quantity(units)
    } else {
        en_in::lakh_crore(Decimal::from(units), 2)
    }
}

/// A change in lakh or crore with its sign: `+12.50 L`, `-3,200`.
#[must_use]
pub fn change_text(units: i64) -> String {
    let text = oi_text(units);
    if units > 0 { format!("+{text}") } else { text }
}

/// A strike in whole rupees: `24,000`.
#[must_use]
pub fn strike_text(strike: f64) -> String {
    en_in::number(Decimal::try_from(strike).unwrap_or_default(), 0)
}

/// Rupees in lakh or crore with the sign: `₹12.34 Cr`, `-₹5.00 L`.
#[must_use]
pub fn rupees_text(value: f64) -> String {
    let d = Decimal::try_from(value).unwrap_or_default();
    let text = en_in::lakh_crore(d.abs(), 2);
    if d.round_dp(2).is_sign_negative() && !d.round_dp(2).is_zero() {
        format!("-₹{text}")
    } else {
        format!("₹{text}")
    }
}

fn ratio_text(value: Option<f64>) -> String {
    value.map_or_else(
        || desk::NOT_AVAILABLE.to_owned(),
        |v| en_in::number(Decimal::try_from(v).unwrap_or_default(), 2),
    )
}

/// The `each_side` strikes either side of `atm`, and `atm`, from `strikes`.
fn window<T: Copy>(items: &[T], strike: impl Fn(&T) -> f64, atm: f64, each_side: usize) -> Vec<T> {
    let centre = items
        .iter()
        .enumerate()
        .min_by(|a, b| {
            (strike(a.1) - atm)
                .abs()
                .total_cmp(&(strike(b.1) - atm).abs())
        })
        .map_or(0, |(i, _)| i);
    let from = centre.saturating_sub(each_side);
    let to = (centre + each_side + 1).min(items.len());
    items[from..to].to_vec()
}

fn profile_change(profile: &OiProfile, strike: f64) -> (i64, i64) {
    profile
        .rows
        .iter()
        .find(|r| (r.strike - strike).abs() < 1e-6)
        .map_or((0, 0), |r| {
            (r.ce_oi_change.unwrap_or(0), r.pe_oi_change.unwrap_or(0))
        })
}

/// Works out the widget's figures, with `each_side` strikes either side of
/// the money.
#[must_use]
pub fn build(inputs: &Inputs, each_side: usize) -> OiView {
    let each_side = each_side.clamp(MIN_EACH_SIDE, MAX_EACH_SIDE);
    let priced = analytics::price(&inputs.quotes, inputs.years, inputs.rate);
    let unit_known = inputs.unit != OiUnit::Unknown;
    let rows = inputs.rows(&priced, &inputs.now);
    let forward_price = priced.forward.map(|f| f.price);
    let atm = forward_price
        .and_then(|f| {
            rows.iter()
                .map(|r| r.strike)
                .min_by(|a, b| (a - f).abs().total_cmp(&(b - f).abs()))
        })
        .unwrap_or_else(|| rows.get(rows.len() / 2).map_or(0.0, |r| r.strike));
    let forward = forward_price.unwrap_or(atm);

    let opening = inputs
        .snapshots
        .first()
        .map(|s| inputs.rows(&priced, &s.strikes));
    let profile = oi_profile(&rows, opening.as_deref()).ok();
    let shown = window(&rows, |r| r.strike, atm, each_side);
    let bars = shown
        .iter()
        .map(|r| {
            let (c, p) = profile
                .as_ref()
                .map_or((0, 0), |pr| profile_change(pr, r.strike));
            #[allow(clippy::cast_precision_loss)]
            Bars {
                strike: r.strike,
                call: r.ce_oi as f64,
                put: r.pe_oi as f64,
                call_change: c as f64,
                put_change: p as f64,
            }
        })
        .collect();

    let ratios = pcr(&rows).ok();
    let (total_call, total_put) = ratios.map_or((0, 0), |p| (p.total_ce_oi, p.total_pe_oi));
    let (open_call, open_put) = opening
        .as_ref()
        .and_then(|o| pcr(o).ok())
        .map_or((total_call, total_put), |p| (p.total_ce_oi, p.total_pe_oi));
    let pcr_text = ratios.map_or_else(
        || desk::NOT_AVAILABLE.to_owned(),
        |p| match p.pcr_oi {
            Some(_) => format!("{} ({})", ratio_text(p.pcr_oi), pcr_sentiment(p.sentiment)),
            None => desk::NOT_AVAILABLE.to_owned(),
        },
    );
    let strike_or_none =
        |s: Option<f64>| s.map_or_else(|| desk::NOT_AVAILABLE.to_owned(), strike_text);

    let with_unit = inputs.with_unit(&inputs.now);
    let pain_rows: Vec<PainStrike> = with_unit
        .iter()
        .map(|&(strike, call_oi, put_oi)| PainStrike {
            strike: f64::from(strike),
            call_oi,
            put_oi,
        })
        .collect();
    let pain = max_pain(&pain_rows, inputs.lot);

    let gamma_of = |strike: f64, call: bool| {
        priced
            .strikes
            .iter()
            .find(|s| (s.strike - strike).abs() < 1e-6)
            .and_then(|s| if call { s.call.greeks } else { s.put.greeks })
            .map_or(0.0, |g| g.gamma)
    };
    let gex_rows: Vec<GexStrike> = with_unit
        .iter()
        .map(|&(strike, call_oi, put_oi)| GexStrike {
            strike: f64::from(strike),
            call_gamma: gamma_of(f64::from(strike), true),
            put_gamma: gamma_of(f64::from(strike), false),
            call_oi,
            put_oi,
        })
        .collect();
    let exposure = gamma_exposure(&gex_rows, forward, inputs.lot);
    let flip_rows: Vec<FlipStrike> = with_unit
        .iter()
        .filter_map(|&(strike, call_oi, put_oi)| {
            let s = priced
                .strikes
                .iter()
                .find(|s| (s.strike - f64::from(strike)).abs() < 1e-6)?;
            // A side with no IV borrows the other side's; with neither the
            // strike is left out.
            let (c, p) = (s.call.iv.value(), s.put.iv.value());
            Some(FlipStrike {
                strike: f64::from(strike),
                call_iv: c.or(p)?,
                put_iv: p.or(c)?,
                call_oi,
                put_oi,
            })
        })
        .collect();
    let flip = gamma_flip(
        &flip_rows,
        forward,
        inputs.years,
        inputs.rate,
        inputs.lot,
        FlipRange {
            low: forward * (1.0 - FLIP_REACH),
            high: forward * (1.0 + FLIP_REACH),
            steps: FLIP_STEPS,
        },
    );
    let gex = exposure.map(|e| {
        let level = flip.as_ref().and_then(|f| f.level);
        Gex {
            net: window(&e.strikes, |l| l.strike, atm, each_side)
                .iter()
                .map(|l| (l.strike, l.net))
                .collect(),
            total: rupees_text(e.total_net),
            flip: level,
            flip_text: level.map_or_else(
                || desk::NO_GAMMA_FLIP.to_owned(),
                |l| en_in::number(Decimal::try_from(l).unwrap_or_default().round_dp(0), 0),
            ),
        }
    });

    let density = gamma_density(&rows, atm, forward, inputs.years * 365.0, Some(inputs.rate))
        .ok()
        .flatten()
        .map(|d| {
            let values = window(&d.strikes, |s| s.strike, atm, each_side)
                .iter()
                .map(|s| (s.strike, s.density_intraday.unwrap_or(s.density_expiry)))
                .collect();
            let band = d.intraday_band;
            Density {
                values,
                peak: strike_or_none(d.peak_intraday_strike.or(d.peak_expiry_strike)),
                band: format!(
                    "±{} ({} to {})",
                    en_in::number(Decimal::try_from(band.sigma_move).unwrap_or_default(), 0),
                    en_in::number(Decimal::try_from(band.one_sigma_low).unwrap_or_default(), 0),
                    en_in::number(
                        Decimal::try_from(band.one_sigma_high).unwrap_or_default(),
                        0
                    )
                ),
            }
        });

    let tracker = tracker(inputs, &priced, opening.as_deref(), &rows, atm);
    OiView {
        forward,
        atm,
        unit_known,
        bars,
        call_oi: oi_text(total_call),
        put_oi: oi_text(total_put),
        call_change: change_text(total_call - open_call),
        put_change: change_text(total_put - open_put),
        pcr: pcr_text,
        pcr_volume: ratio_text(ratios.and_then(|p| p.pcr_volume)),
        most_call: strike_or_none(profile.as_ref().and_then(|p| p.max_ce_strike)),
        most_put: strike_or_none(profile.as_ref().and_then(|p| p.max_pe_strike)),
        max_pain: pain.as_ref().map(|p| p.strike),
        max_pain_text: pain
            .as_ref()
            .map_or_else(|| desk::NOT_AVAILABLE.to_owned(), |p| strike_text(p.strike)),
        gex,
        density,
        tracker,
    }
}

fn tracker(
    inputs: &Inputs,
    priced: &Priced,
    opening: Option<&[ChainRow]>,
    now: &[ChainRow],
    atm: f64,
) -> Tracker {
    let strikes: Vec<f64> = window(now, |r| r.strike, atm, TRACKER_EACH_SIDE)
        .iter()
        .map(|r| r.strike)
        .collect();
    let row = |time: String, rows: &[ChainRow]| {
        let profile = oi_profile(rows, opening).ok();
        let changes: Vec<(i64, i64)> = strikes
            .iter()
            .map(|&k| profile.as_ref().map_or((0, 0), |p| profile_change(p, k)))
            .collect();
        TrackerRow {
            time,
            calls: changes.iter().map(|c| c.0).collect(),
            puts: changes.iter().map(|c| c.1).collect(),
        }
    };
    let mut rows = vec![row(desk::NOW.to_owned(), now)];
    for snap in inputs.snapshots.iter().skip(1).rev() {
        if rows.len() == TRACKER_ROWS {
            break;
        }
        let snap_rows = inputs.rows(priced, &snap.strikes);
        rows.push(row(en_in::time_hm(snap.at.time()), &snap_rows));
    }
    Tracker { strikes, rows }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::{Date, Month};

    fn feed() -> Feed {
        let mut feed = Feed::new(
            9,
            Date::from_calendar_date(2026, Month::December, 14).expect("date"),
        );
        // Into the next session: an hour and a quarter of the day.
        for _ in 0..4_501 {
            feed.step();
        }
        feed.reprice();
        feed
    }

    #[::core::prelude::v1::test]
    fn every_figure_is_the_cores() {
        let feed = feed();
        let inputs = Inputs::from_feed(&feed);
        let view = build(&inputs, 4);
        assert!(view.unit_known);
        assert_eq!(view.bars.len(), 9);
        assert!((view.forward - feed.ltp).abs() < 0.5);
        assert!((view.atm - feed.atm_strike).abs() < 1e-6 || (view.atm - feed.ltp).abs() <= 50.0);

        // Totals and PCR against the core on the same rows.
        let priced = analytics::price(&inputs.quotes, inputs.years, inputs.rate);
        let rows = analytics::chain_rows(&priced, &inputs.now, inputs.lot);
        let p = pcr(&rows).expect("pcr");
        assert_eq!(view.call_oi, oi_text(p.total_ce_oi));
        assert_eq!(view.put_oi, oi_text(p.total_pe_oi));
        assert!(view.pcr.starts_with(&en_in::number(
            Decimal::try_from(p.pcr_oi.expect("ratio")).expect("decimal"),
            2
        )));
        // Bars are units: contracts times the lot.
        let bar = view.bars[0];
        let source = inputs
            .now
            .iter()
            .find(|s| (f64::from(s.strike) - bar.strike).abs() < 1e-6)
            .expect("strike");
        assert_eq!(bar.call, (source.call * u64::from(LOT)) as f64);
        // Change since the open, from the snapshots.
        let open = inputs.snapshots[0]
            .strikes
            .iter()
            .find(|s| s.strike == source.strike)
            .expect("strike");
        assert_eq!(
            bar.put_change,
            (source.put as f64 - open.put as f64) * f64::from(LOT)
        );

        // Max pain and GEX are there with a known unit.
        let pains: Vec<PainStrike> = inputs
            .now
            .iter()
            .map(|s| PainStrike {
                strike: f64::from(s.strike),
                call_oi: s.call_oi(),
                put_oi: s.put_oi(),
            })
            .collect();
        let pain = max_pain(&pains, inputs.lot).expect("max pain");
        assert_eq!(view.max_pain, Some(pain.strike));
        assert_eq!(view.max_pain_text, strike_text(pain.strike));
        let gex = view.gex.as_ref().expect("gex");
        assert_eq!(gex.net.len(), 9);
        assert!(gex.total.starts_with('₹') || gex.total.starts_with("-₹"));
        if let Some(flip) = gex.flip {
            assert!(flip > view.forward * 0.94 && flip < view.forward * 1.06);
        } else {
            assert_eq!(gex.flip_text, desk::NO_GAMMA_FLIP);
        }
        let density = view.density.as_ref().expect("density");
        assert_eq!(density.values.len(), 9);
        assert!(density.band.starts_with('±'));
    }

    #[::core::prelude::v1::test]
    fn an_unknown_unit_holds_back_gex_and_max_pain() {
        let feed = feed();
        let mut inputs = Inputs::from_feed(&feed);
        inputs.unit = OiUnit::Unknown;
        let view = build(&inputs, 4);
        assert!(!view.unit_known);
        assert_eq!(view.max_pain, None);
        assert_eq!(view.max_pain_text, desk::NOT_AVAILABLE);
        assert_eq!(view.gex, None);
        // The figures by strike are shown as the feed sent them.
        let source = inputs
            .now
            .iter()
            .find(|s| (f64::from(s.strike) - view.bars[0].strike).abs() < 1e-6)
            .expect("strike");
        assert_eq!(view.bars[0].call, source.call as f64);
        // PCR does not need the unit.
        assert_ne!(view.pcr, desk::NOT_AVAILABLE);
        // Units, as the core would have read them, give the same ratio.
        assert_eq!(view.pcr, build(&Inputs::from_feed(&feed), 4).pcr);
    }

    #[::core::prelude::v1::test]
    fn the_tracker_follows_the_snapshots() {
        let feed = feed();
        let inputs = Inputs::from_feed(&feed);
        let view = build(&inputs, 8);
        // 75 minutes in: the open and snapshots at 15, 30, 45, 60 and 75.
        assert_eq!(inputs.snapshots.len(), 6);
        let t = &view.tracker;
        assert_eq!(t.strikes.len(), 2 * TRACKER_EACH_SIDE + 1);
        assert_eq!(t.rows.len(), 6);
        assert_eq!(t.rows[0].time, desk::NOW);
        assert_eq!(t.rows[1].time, "10:30");
        assert_eq!(t.rows[5].time, "09:30");
        // Each cell is the core's change since the open.
        let snap = &inputs.snapshots[1];
        let k = t.strikes[0] as u32;
        let then = snap.strikes.iter().find(|s| s.strike == k).expect("strike");
        let open = inputs.snapshots[0]
            .strikes
            .iter()
            .find(|s| s.strike == k)
            .expect("strike");
        let expected = (then.call as i64 - open.call as i64) * i64::from(LOT);
        assert_eq!(t.rows[5].calls[0], expected);
    }

    #[::core::prelude::v1::test]
    fn the_window_and_words() {
        let items: Vec<f64> = (0..41).map(|i| 23_000.0 + 50.0 * f64::from(i)).collect();
        let w = window(&items, |x| *x, 24_010.0, 2);
        assert_eq!(w, vec![23_900.0, 23_950.0, 24_000.0, 24_050.0, 24_100.0]);
        let edge = window(&items, |x| *x, 23_000.0, 3);
        assert_eq!(edge.len(), 4);
        assert_eq!(oi_text(12_345_678), "1.23 Cr");
        assert_eq!(change_text(250_000), "+2.50 L");
        assert_eq!(change_text(-3_200), "-3,200");
        assert_eq!(change_text(0), "0");
        assert_eq!(strike_text(24_050.0), "24,050");
        assert_eq!(rupees_text(-1_234_567.0), "-₹12.35 L");
        assert_eq!(rupees_text(0.001), "₹0.00");
        assert_eq!(ratio_text(None), desk::NOT_AVAILABLE);
        // The count of strikes each side is kept in bounds.
        let feed = feed();
        let inputs = Inputs::from_feed(&feed);
        assert_eq!(build(&inputs, 0).bars.len(), 2 * MIN_EACH_SIDE + 1);
        assert_eq!(build(&inputs, 99).bars.len(), 41);
    }
}
