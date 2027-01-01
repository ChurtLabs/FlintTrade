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
//!
//! On the test market ([`Inputs::from_feed`]) the figures cover the whole
//! chain and the change counts from the open's snapshot. On the live prices
//! ([`Inputs::from_live`]) they cover the nearest expiry's strikes the
//! widget shows, from the same stream the option chain reads at the
//! `greeks` detail: open interest and volume in lots, last prices exact
//! until they are read through the core. The feed sends no open interest
//! at the open, so the change counts from the first figure the desk saw
//! today for each contract ([`crate::live::baseline`]); until there is one
//! it reads as a dash, and when it was seen after the open the view says
//! from when it counts ([`OiView::counted_from`]).

use flinttrade_core::Decimal;
use flinttrade_core::codes::OptionKind;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::options::RiskFreeRate;
use flinttrade_core::options::chain::ChainRow;
use flinttrade_core::options::chain::gamma::gamma_density;
use flinttrade_core::options::chain::positioning::{OiProfile, ProfileRow, oi_profile, pcr};
use flinttrade_core::options::oi::{
    FlipRange, FlipStrike, GexStrike, OiUnit, OpenInterest, PainStrike, gamma_exposure, gamma_flip,
    max_pain,
};
use flinttrade_view::{
    en_in,
    words::{desk, pcr_sentiment},
};
use rust_decimal::prelude::ToPrimitive as _;

use crate::analytics::{self, Priced, Quote};
use crate::chain_view::{LIVE_PARITY_RATE, expiry_cutoff};
use crate::feed::{Feed, LOT};
use crate::instrument::Instrument;
use crate::live::baseline::OiBaseline;
use crate::live::prices::LivePrices;
use crate::oi_book::{Snapshot, StrikeOi};
use crate::oi_readings::{self, FutureMove, Moves, Readings};
use crate::underlying::{Strike, Underlying};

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
    /// Whether the figures are the live prices'.
    pub live: bool,
    /// When the change counts from, when that is after the open.
    pub counted_from: Option<CountedFrom>,
    /// The options' price changes today.
    pub moves: Vec<Moves>,
    /// The future's price and open interest changes today.
    pub future: Option<FutureMove>,
}

/// When the change in open interest counts from, when the desk first saw
/// the figures it counts from after the open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CountedFrom {
    /// The latest moment any of those figures was first seen.
    pub latest: IstDateTime,
    /// Whether they were all first seen in that same minute.
    pub one_time: bool,
}

impl Inputs {
    /// The market's figures now.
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
            live: false,
            counted_from: None,
            moves: feed
                .oi
                .now()
                .iter()
                .map(|s| {
                    moves(Underlying::NIFTY, s.strike, |one| {
                        Some(crate::quotes::quote(feed, one))
                    })
                })
                .collect(),
            future: None,
        }
    }

    /// `underlying`'s live figures at `now`: the nearest expiry's strikes,
    /// `each_side` either side of the one nearest the future (or the index
    /// before the future has traded), as the option chain shows them. A
    /// strike is in when both its call and its put have open interest.
    /// Open interest and volume are in lots, as the chain shows them; the
    /// change counts from each contract's first figure of the day, for the
    /// strikes where both sides have one.
    ///
    /// `None` until the engine has named the contracts and their lot, the
    /// future or the index has a price, and some strike has open interest.
    #[must_use]
    pub fn from_live(
        live: &LivePrices,
        underlying: Underlying,
        each_side: usize,
        now: IstDateTime,
    ) -> Option<Self> {
        let book = live.book()?.chain(underlying)?;
        let expiry = expiry_cutoff(underlying, book.option_expiry?);
        let centre = live.atm_strike(underlying)?;
        let lot = book.option_lot.filter(|&lot| lot > 0)?;
        let rate = RiskFreeRate::new(LIVE_PARITY_RATE, now.date()).ok()?;
        let each_side = each_side.clamp(MIN_EACH_SIDE, MAX_EACH_SIDE);
        let strikes = crate::chain_view::window(&book.strikes(), centre, each_side);
        // The broker counts in units; the chain, and so this, in lots.
        let lots = |units: u64| units / u64::from(lot);
        let oi_of = |instrument| live.detail(instrument).and_then(|d| d.open_interest);
        let volume_of = |instrument| {
            live.detail(instrument)
                .and_then(|d| d.volume)
                .map_or(0, lots)
        };
        let price_of = |instrument| {
            live.live_quote(instrument)
                .and_then(|q| q.last.to_f64())
                .unwrap_or(0.0)
        };
        let mut figures = Vec::new();
        let mut opening = Vec::new();
        let mut quotes = Vec::new();
        let mut taken = Vec::new();
        let mut went = Vec::new();
        for strike in strikes {
            let call = Instrument::option(underlying, OptionKind::Call, strike);
            let put = Instrument::option(underlying, OptionKind::Put, strike);
            let (Some(call_oi), Some(put_oi)) = (oi_of(call), oi_of(put)) else {
                continue;
            };
            figures.push(StrikeOi {
                strike,
                call: lots(call_oi),
                put: lots(put_oi),
                call_volume: volume_of(call),
                put_volume: volume_of(put),
            });
            quotes.push((f64::from(strike), price_of(call), price_of(put)));
            went.push(moves(underlying, strike, |one| live.quote(one)));
            if let (Some(c), Some(p)) = (live.oi_baseline(call), live.oi_baseline(put)) {
                opening.push(StrikeOi {
                    strike,
                    call: lots(c.open_interest),
                    put: lots(p.open_interest),
                    call_volume: 0,
                    put_volume: 0,
                });
                taken.extend([c, p]);
            }
        }
        if figures.is_empty() {
            return None;
        }
        let latest = taken.iter().max_by_key(|b| b.taken_at).copied();
        let minute = |at: IstDateTime| (at.time().hour(), at.time().minute());
        let counted_from = latest.filter(OiBaseline::after_open).map(|l| CountedFrom {
            latest: l.taken_at,
            one_time: taken
                .iter()
                .all(|b| minute(b.taken_at) == minute(l.taken_at)),
        });
        let latest = latest.map(|b| b.taken_at);
        let snapshots = latest
            .map(|at| {
                vec![Snapshot {
                    at,
                    strikes: opening,
                }]
            })
            .unwrap_or_default();
        Some(Self {
            now: figures,
            snapshots,
            quotes,
            years: flinttrade_core::options::expiry::years_to_expiry(now, expiry),
            rate,
            unit: crate::oi_book::OI_UNIT,
            lot: u64::from(lot),
            live: true,
            counted_from,
            moves: went,
            future: future_move(live, Instrument::future(underlying)),
        })
    }

    fn with_unit(&self, strikes: &[StrikeOi]) -> Vec<(Strike, OpenInterest, OpenInterest)> {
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

    /// The core's rows for the strikes in `strikes`, and only those: a
    /// strike with a price but no figure here (one the live day's first
    /// figures do not cover yet) is left out rather than read as none.
    fn rows(&self, priced: &Priced, strikes: &[StrikeOi]) -> Vec<ChainRow> {
        let of = |strike: f64| {
            strikes
                .iter()
                .find(|s| (f64::from(s.strike) - strike).abs() < 1e-6)
        };
        let mut rows = analytics::chain_rows(priced, strikes, self.lot);
        rows.retain(|row| of(row.strike).is_some());
        // The test book is in contracts; any other unit (a test's) is
        // put on each figure here.
        if self.unit != crate::oi_book::OI_UNIT {
            for row in &mut rows {
                let Some(s) = of(row.strike) else {
                    continue;
                };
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

/// The price changes of `underlying`'s two options at `strike`.
fn moves(
    underlying: Underlying,
    strike: Strike,
    quote: impl Fn(Instrument) -> Option<crate::quotes::Quote>,
) -> Moves {
    let side = |kind| quote(Instrument::option(underlying, kind, strike))?.change_pct();
    Moves {
        strike: f64::from(strike),
        call: side(OptionKind::Call),
        put: side(OptionKind::Put),
    }
}

/// How `future`'s price and open interest changed today, when both are
/// known.
fn future_move(live: &LivePrices, future: Instrument) -> Option<FutureMove> {
    let now = live.detail(future)?.open_interest?;
    let first = live.oi_baseline(future)?.open_interest;
    Some(FutureMove {
        price: live.quote(future)?.change_pct()?,
        oi: i64::try_from(i128::from(now) - i128::from(first)).ok()?,
    })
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
    /// Change in call open interest since the open; `None` with nothing to
    /// count from.
    pub call_change: Option<f64>,
    /// Change in put open interest since the open.
    pub put_change: Option<f64>,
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
    /// Change in call open interest since the open, per strike; `None`
    /// with nothing to count from.
    pub calls: Vec<Option<i64>>,
    /// Change in put open interest since the open, per strike.
    pub puts: Vec<Option<i64>>,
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
    /// Change in call open interest since the open, or a dash with
    /// nothing to count from.
    pub call_change: String,
    /// Change in put open interest since the open, or a dash.
    pub put_change: String,
    /// When the change counts from, in words, when that is after the open.
    pub counted_from: Option<String>,
    /// Whether the figures are the live prices'.
    pub live: bool,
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
    /// What the changes mean.
    pub readings: Readings,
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

/// A strike: `24,000`, `262.50`.
#[must_use]
pub fn strike_text(strike: f64) -> String {
    crate::underlying::strike_label(strike)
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

pub(crate) fn ratio_text(value: Option<f64>) -> String {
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

fn profile_change(profile: Option<&OiProfile>, strike: f64) -> (Option<i64>, Option<i64>) {
    profile
        .and_then(|p| p.rows.iter().find(|r| (r.strike - strike).abs() < 1e-6))
        .map_or((None, None), |r| (r.ce_oi_change, r.pe_oi_change))
}

/// The change over every strike that has a figure to count from, or `None`
/// when none has.
fn total_change(profile: Option<&OiProfile>, side: fn(&ProfileRow) -> Option<i64>) -> Option<i64> {
    let changes: Vec<i64> = profile?.rows.iter().filter_map(side).collect();
    (!changes.is_empty()).then(|| changes.iter().sum())
}

/// A change in words, or a dash with nothing to count from.
#[must_use]
pub fn change_or_dash(change: Option<i64>) -> String {
    change.map_or_else(|| desk::NO_VALUE.to_owned(), change_text)
}

/// When the change counts from, in words.
#[must_use]
pub fn counted_from_text(from: CountedFrom) -> String {
    desk::oi_counted_from(&en_in::time_hm(from.latest.time()), from.one_time)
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
    let strikes: Vec<f64> = shown.iter().map(|r| r.strike).collect();
    let readings = oi_readings::readings(
        &rows,
        opening.as_deref().unwrap_or_default(),
        &inputs.moves,
        inputs.future,
        &strikes,
    );
    let bars = shown
        .iter()
        .map(|r| {
            let (c, p) = profile_change(profile.as_ref(), r.strike);
            #[allow(clippy::cast_precision_loss)]
            Bars {
                strike: r.strike,
                call: r.ce_oi as f64,
                put: r.pe_oi as f64,
                call_change: c.map(|c| c as f64),
                put_change: p.map(|p| p as f64),
            }
        })
        .collect();

    let ratios = pcr(&rows).ok();
    let (total_call, total_put) = ratios.map_or((0, 0), |p| (p.total_ce_oi, p.total_pe_oi));
    let call_change = total_change(profile.as_ref(), |r| r.ce_oi_change);
    let put_change = total_change(profile.as_ref(), |r| r.pe_oi_change);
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
        call_change: change_or_dash(call_change),
        put_change: change_or_dash(put_change),
        counted_from: inputs.counted_from.map(counted_from_text),
        live: inputs.live,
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
        readings,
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
        let changes: Vec<(Option<i64>, Option<i64>)> = strikes
            .iter()
            .map(|&k| profile_change(profile.as_ref(), k))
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
        let mut feed = Feed::test_market(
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
            Some((source.put as f64 - open.put as f64) * f64::from(LOT))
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
        let k = Strike::rupees(t.strikes[0] as u32);
        let then = snap.strikes.iter().find(|s| s.strike == k).expect("strike");
        let open = inputs.snapshots[0]
            .strikes
            .iter()
            .find(|s| s.strike == k)
            .expect("strike");
        let expected = (then.call as i64 - open.call as i64) * i64::from(LOT);
        assert_eq!(t.rows[5].calls[0], Some(expected));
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

    mod live {
        use super::super::*;
        use crate::live::book::IdBook;
        use flinttrade_view::engine::{
            MarketState, PriceContract, PriceFuture, PriceInstrument, PriceInstruments,
            PriceOptions, PriceQuote,
        };
        use time::{Date, Month, Time};

        const LOT_UNITS: u64 = 65;
        const STRIKES: [u32; 5] = [25_900, 25_950, 26_000, 26_050, 26_100];

        fn day(d: u8) -> Date {
            Date::from_calendar_date(2026, Month::December, d).expect("day")
        }

        fn at(d: u8, h: u8, m: u8) -> IstDateTime {
            IstDateTime::new(day(d), Time::from_hms(h, m, 0).expect("time"))
        }

        /// The engine's instruments for one day: five strikes on the
        /// nearest expiry, each side's id starting with `prefix`.
        fn book(prefix: u32, expiry: Date) -> IdBook {
            let mut contracts = Vec::new();
            for (i, strike) in STRIKES.iter().enumerate() {
                for (kind, side) in [("CE", 0), ("PE", 1)] {
                    contracts.push(PriceContract {
                        strike: strike.to_string(),
                        kind: kind.to_owned(),
                        instrument: format!("NFO:{}", prefix + 10 * i as u32 + side),
                        price_step: None,
                    });
                }
            }
            IdBook::from_engine(&PriceInstruments {
                underlying: "NIFTY".to_owned(),
                index: PriceInstrument {
                    instrument: "NSE_INDEX:Nifty 50".to_owned(),
                },
                future: PriceFuture {
                    instrument: "NFO:49229".to_owned(),
                    expiry: day(29),
                    lot_size: 65,
                    price_step: None,
                },
                later_futures: Vec::new(),
                options: PriceOptions {
                    expiry,
                    lot_size: 65,
                    expiries: Vec::new(),
                    contracts,
                },
            })
        }

        fn id(prefix: u32, strike: u32, put: bool) -> String {
            let i = STRIKES.iter().position(|&s| s == strike).expect("strike") as u32;
            format!("NFO:{}", prefix + 10 * i + u32::from(put))
        }

        fn quote(instrument: String, last: Option<&str>, oi: Option<u64>) -> PriceQuote {
            PriceQuote {
                instrument,
                detail: Some("greeks".to_owned()),
                snapshot: false,
                last_price: last.map(|t| t.parse().expect("decimal")),
                last_quantity: None,
                last_traded_at: None,
                previous_close: None,
                volume: oi.map(|_| 13 * LOT_UNITS),
                open_interest: oi,
                greeks: None,
                depth: Vec::new(),
            }
        }

        /// Open interest in units: `lots` lots of 65.
        const fn units(lots: u64) -> u64 {
            lots * LOT_UNITS
        }

        /// Call and put open interest by strike, in lots: calls built up
        /// above the money, puts below.
        const OPEN_LOTS: [(u64, u64); 5] = [
            (1_000, 9_000),
            (2_000, 7_000),
            (5_000, 5_000),
            (8_000, 1_500),
            (9_500, 800),
        ];
        /// Option prices by strike, call and put.
        const PRICES: [(&str, &str); 5] = [
            ("160.00", "40.50"),
            ("125.20", "55.10"),
            ("95.00", "74.60"),
            ("70.40", "100.30"),
            ("50.10", "130.90"),
        ];

        /// The live market with `prefix`'s book, the future at 26,010 and
        /// every strike quoted at `at` with `lots` (call, put).
        fn market_at(prefix: u32, lots: [(u64, u64); 5], at: IstDateTime) -> LivePrices {
            let mut live = LivePrices::default();
            live.set_book(book(prefix, day(22)));
            quote_all(&mut live, prefix, lots, at);
            live
        }

        fn quote_all(live: &mut LivePrices, prefix: u32, lots: [(u64, u64); 5], at: IstDateTime) {
            live.apply(&quote("NFO:49229".to_owned(), Some("26010.00"), None), at);
            for (i, &strike) in STRIKES.iter().enumerate() {
                let (call, put) = lots[i];
                let (cp, pp) = PRICES[i];
                live.apply(
                    &quote(id(prefix, strike, false), Some(cp), Some(units(call))),
                    at,
                );
                live.apply(
                    &quote(id(prefix, strike, true), Some(pp), Some(units(put))),
                    at,
                );
            }
        }

        #[::core::prelude::v1::test]
        fn the_future_and_the_options_are_read_against_the_first_figures() {
            let mut live = LivePrices::default();
            live.set_book(book(50_000, day(22)));
            let before = |mut q: PriceQuote, close: &str| {
                q.previous_close = Some(close.parse().expect("decimal"));
                q
            };
            let future = |oi| {
                let q = quote("NFO:49229".to_owned(), Some("26010.00"), Some(oi));
                before(q, "26100.00")
            };
            let call = |oi| {
                let q = quote(id(50_000, 26_000, false), Some("95.00"), Some(oi));
                before(q, "90.00")
            };
            let open = at(18, 9, 15);
            quote_all(&mut live, 50_000, OPEN_LOTS, open);
            live.apply(&future(units(1_000)), open);
            live.apply(&call(units(5_000)), open);
            let now = at(18, 10, 0);
            live.apply(&future(units(1_100)), now);
            live.apply(&call(units(4_000)), now);
            let inputs = Inputs::from_live(&live, Underlying::NIFTY, 2, now).expect("inputs");
            let read = build(&inputs, 2).readings;
            let future = read.future.expect("the future's");
            assert_eq!(future.words, "Short build-up");
            assert_eq!(future.figures, "-0.34%, OI +6,500");
            let row = &read.rows[2];
            assert!((row.strike - 26_000.0).abs() < 1e-6);
            let call = row.call.as_ref().expect("the call's");
            assert_eq!(call.words, "Short covering");
            assert_eq!(call.figures, "+5.56%, OI -65,000");
            // The put's close was never sent.
            assert_eq!(row.put, None);
        }

        #[::core::prelude::v1::test]
        fn pcr_and_max_pain_are_the_cores_on_the_live_rows() {
            let now = at(18, 10, 0);
            let live = market_at(50_000, OPEN_LOTS, now);
            let inputs = Inputs::from_live(&live, Underlying::NIFTY, 2, now).expect("inputs");
            assert!(inputs.live);
            assert_eq!(inputs.lot, LOT_UNITS);
            // Open interest and volume in lots, as the chain shows them.
            assert_eq!(
                inputs
                    .now
                    .iter()
                    .map(|s| (s.call, s.put))
                    .collect::<Vec<_>>(),
                OPEN_LOTS.to_vec()
            );
            assert!(inputs.now.iter().all(|s| s.call_volume == 13));
            let view = build(&inputs, 2);
            assert!(view.live && view.unit_known);
            assert_eq!(view.bars.len(), 5);

            // PCR: the core's on the same rows, and put over call by hand.
            let priced = analytics::price(&inputs.quotes, inputs.years, inputs.rate);
            let rows = analytics::chain_rows(&priced, &inputs.now, inputs.lot);
            let core = pcr(&rows).expect("pcr");
            let (calls, puts): (u64, u64) = OPEN_LOTS
                .iter()
                .fold((0, 0), |(c, p), &(lc, lp)| (c + lc, p + lp));
            assert_eq!(core.total_ce_oi, i64::try_from(units(calls)).expect("fits"));
            assert_eq!(core.total_pe_oi, i64::try_from(units(puts)).expect("fits"));
            let ratio = core.pcr_oi.expect("ratio");
            assert!((ratio - 23_300.0 / 25_500.0).abs() < 1e-9);
            assert!(view.pcr.starts_with(&en_in::number(
                Decimal::try_from(ratio).expect("decimal"),
                2
            )));
            assert_eq!(view.call_oi, oi_text(core.total_ce_oi));
            assert_eq!(view.put_oi, oi_text(core.total_pe_oi));

            // Max pain: the core's on the figures as the broker sent them
            // (units), which the widget read in lots.
            let pains: Vec<PainStrike> = STRIKES
                .iter()
                .zip(OPEN_LOTS)
                .map(|(&strike, (c, p))| PainStrike {
                    strike: f64::from(strike),
                    call_oi: OpenInterest {
                        value: units(c),
                        unit: OiUnit::Units,
                    },
                    put_oi: OpenInterest {
                        value: units(p),
                        unit: OiUnit::Units,
                    },
                })
                .collect();
            let pain = max_pain(&pains, LOT_UNITS).expect("max pain");
            assert_eq!(view.max_pain, Some(pain.strike));
            assert_eq!(view.max_pain_text, strike_text(pain.strike));
            // GEX and the flip are worked out on the live prices too.
            assert!(view.gex.is_some());
            // First seen at 10:00, after the open: the note says so, and
            // nothing has changed since.
            assert_eq!(
                view.counted_from.as_deref(),
                Some(desk::oi_counted_from("10:00", true).as_str())
            );
            assert_eq!(
                (view.call_change.as_str(), view.put_change.as_str()),
                ("0", "0")
            );
        }

        #[::core::prelude::v1::test]
        fn the_change_counts_from_the_first_quote() {
            // The snapshot when the stream opens, before the market does.
            let mut live = market_at(50_000, OPEN_LOTS, at(18, 9, 0));
            let mut later = OPEN_LOTS;
            later[2] = (5_400, 4_700);
            later[3] = (8_650, 1_500);
            quote_all(&mut live, 50_000, later, at(18, 11, 30));
            // The first figure is kept, not the later one.
            let baseline = live
                .oi_baseline(Instrument::nifty_call(26_000))
                .expect("baseline");
            assert_eq!(baseline.open_interest, units(5_000));
            assert_eq!(baseline.taken_at, at(18, 9, 0));
            let view = build(
                &Inputs::from_live(&live, Underlying::NIFTY, 2, at(18, 11, 30)).expect("inputs"),
                2,
            );
            let bar = view
                .bars
                .iter()
                .find(|b| (b.strike - 26_000.0).abs() < 1e-9)
                .expect("strike");
            #[allow(clippy::cast_precision_loss)]
            let expected = (units(400) as f64, -(units(300) as f64));
            assert_eq!(
                (bar.call_change, bar.put_change),
                (Some(expected.0), Some(expected.1))
            );
            let quiet = view.bars[0];
            assert_eq!(
                (quiet.call_change, quiet.put_change),
                (Some(0.0), Some(0.0))
            );
            let call_change = i64::try_from(units(400 + 650)).expect("fits");
            assert_eq!(view.call_change, change_text(call_change));
            assert_eq!(
                view.put_change,
                change_text(-i64::try_from(units(300)).expect("fits"))
            );
            // Counted from before the open: from the open, so no note.
            assert_eq!(view.counted_from, None);
            // The tracker reads the same change, now only.
            assert_eq!(view.tracker.rows.len(), 1);
            let k = view
                .tracker
                .strikes
                .iter()
                .position(|s| (s - 26_000.0).abs() < 1e-9)
                .expect("strike");
            assert_eq!(
                view.tracker.rows[0].calls[k],
                Some(i64::try_from(units(400)).expect("fits"))
            );
        }

        #[::core::prelude::v1::test]
        fn a_baseline_after_the_open_says_from_when_it_counts() {
            let mut live = market_at(50_000, OPEN_LOTS, at(18, 11, 0));
            let view = build(
                &Inputs::from_live(&live, Underlying::NIFTY, 2, at(18, 11, 0)).expect("inputs"),
                2,
            );
            assert_eq!(
                view.counted_from.as_deref(),
                Some(
                    "OI change counts from 11:00, when the desk first saw these figures, \
                     not from the open."
                )
            );
            // A later quote does not move a contract's first figure.
            live.apply(
                &quote(id(50_000, 26_100, true), Some("131.00"), Some(units(900))),
                at(18, 11, 20),
            );
            let view = build(
                &Inputs::from_live(&live, Underlying::NIFTY, 2, at(18, 11, 20)).expect("inputs"),
                2,
            );
            assert_eq!(
                view.counted_from.as_deref(),
                Some(desk::oi_counted_from("11:00", true).as_str())
            );

            // A strike first seen later: its time, as the latest.
            let mut live = LivePrices::default();
            live.set_book(book(50_000, day(22)));
            live.apply(
                &quote("NFO:49229".to_owned(), Some("26010.00"), None),
                at(18, 11, 0),
            );
            for (i, &strike) in STRIKES.iter().enumerate() {
                let seen = if strike == 26_100 {
                    at(18, 11, 20)
                } else {
                    at(18, 11, 0)
                };
                let (c, p) = OPEN_LOTS[i];
                let (cp, pp) = PRICES[i];
                live.apply(
                    &quote(id(50_000, strike, false), Some(cp), Some(units(c))),
                    seen,
                );
                live.apply(
                    &quote(id(50_000, strike, true), Some(pp), Some(units(p))),
                    seen,
                );
            }
            let view = build(
                &Inputs::from_live(&live, Underlying::NIFTY, 2, at(18, 11, 30)).expect("inputs"),
                2,
            );
            assert_eq!(
                view.counted_from.as_deref(),
                Some(desk::oi_counted_from("11:20", false).as_str())
            );
            assert!(
                view.counted_from
                    .as_deref()
                    .is_some_and(|t| t.contains("as late as 11:20"))
            );
        }

        #[::core::prelude::v1::test]
        fn a_new_day_starts_the_count_again() {
            let mut live = market_at(50_000, OPEN_LOTS, at(18, 10, 0));
            let mut close = OPEN_LOTS;
            close[0] = (1_300, 9_000);
            close[1] = (2_000, 7_700);
            quote_all(&mut live, 50_000, close, at(18, 15, 0));
            let view = build(
                &Inputs::from_live(&live, Underlying::NIFTY, 2, at(18, 15, 0)).expect("inputs"),
                2,
            );
            assert_eq!(view.bars[0].call_change, Some(units(300) as f64));
            // The next day's first quote, for one contract only.
            live.apply(
                &quote(
                    id(50_000, 25_900, false),
                    Some("150.00"),
                    Some(units(1_350)),
                ),
                at(19, 9, 5),
            );
            let baseline = live
                .oi_baseline(Instrument::nifty_call(25_900))
                .expect("baseline");
            assert_eq!(
                (baseline.open_interest, baseline.taken_at),
                (units(1_350), at(19, 9, 5))
            );
            // Every other contract's count waits for its own first figure
            // of the new day.
            for strike in STRIKES {
                assert_eq!(live.oi_baseline(Instrument::nifty_put(strike)), None);
            }
            let view = build(
                &Inputs::from_live(&live, Underlying::NIFTY, 2, at(19, 9, 5)).expect("inputs"),
                2,
            );
            for bar in &view.bars {
                assert_eq!((bar.call_change, bar.put_change), (None, None), "{bar:?}");
            }
            assert_eq!(view.call_change, desk::NO_VALUE);
            assert_eq!(view.put_change, desk::NO_VALUE);
            // Once both sides have a figure of the day, it counts from them.
            live.apply(
                &quote(id(50_000, 25_900, true), Some("38.00"), Some(units(9_100))),
                at(19, 9, 6),
            );
            let view = build(
                &Inputs::from_live(&live, Underlying::NIFTY, 2, at(19, 9, 6)).expect("inputs"),
                2,
            );
            assert_eq!(view.bars[0].call_change, Some(0.0));
            assert_eq!(view.call_change, "0");
            assert_eq!(view.counted_from, None);
        }

        #[::core::prelude::v1::test]
        fn a_rolled_expiry_drops_the_old_contracts_figures() {
            let mut live = market_at(50_000, OPEN_LOTS, at(22, 9, 0));
            assert!(live.oi_baseline(Instrument::nifty_call(26_000)).is_some());
            // After the expiry: the same strikes are new contracts.
            live.set_book(book(60_000, day(29)));
            for strike in STRIKES {
                assert_eq!(live.oi_baseline(Instrument::nifty_call(strike)), None);
                assert_eq!(live.oi_baseline(Instrument::nifty_put(strike)), None);
            }
            // No figures for the new contracts yet: the empty state.
            assert!(Inputs::from_live(&live, Underlying::NIFTY, 2, at(23, 9, 0)).is_none());
            // Their first figures start their count, after the open here.
            quote_all(&mut live, 60_000, OPEN_LOTS, at(23, 10, 30));
            let baseline = live
                .oi_baseline(Instrument::nifty_put(25_950))
                .expect("baseline");
            assert_eq!(baseline.taken_at, at(23, 10, 30));
            let view = build(
                &Inputs::from_live(&live, Underlying::NIFTY, 2, at(23, 10, 30)).expect("inputs"),
                2,
            );
            assert_eq!(view.call_change, "0");
            assert_eq!(
                view.counted_from.as_deref(),
                Some(desk::oi_counted_from("10:30", true).as_str())
            );
        }

        #[::core::prelude::v1::test]
        fn empty_until_there_is_open_interest_and_kept_once_closed() {
            let now = at(18, 10, 0);
            assert!(Inputs::from_live(&LivePrices::default(), Underlying::NIFTY, 2, now).is_none());
            let mut live = LivePrices::default();
            live.set_book(book(50_000, day(22)));
            // The contracts, but no price for the future or the index.
            assert!(Inputs::from_live(&live, Underlying::NIFTY, 2, now).is_none());
            live.apply(&quote("NFO:49229".to_owned(), Some("26010.00"), None), now);
            // A price, but no open interest yet.
            assert!(Inputs::from_live(&live, Underlying::NIFTY, 2, now).is_none());
            live.apply(
                &quote(id(50_000, 26_000, false), Some("95.00"), Some(units(5_000))),
                now,
            );
            // One side of a strike is not enough.
            assert!(Inputs::from_live(&live, Underlying::NIFTY, 2, now).is_none());

            // Once the market closes, the last figures stay.
            let mut live = market_at(50_000, OPEN_LOTS, now);
            let open = build(
                &Inputs::from_live(&live, Underlying::NIFTY, 2, now).expect("inputs"),
                2,
            );
            live.set_market(&MarketState {
                exchange: "NFO".to_owned(),
                phase: "closed".to_owned(),
            });
            live.close_through(at(18, 16, 0));
            let closed = build(
                &Inputs::from_live(&live, Underlying::NIFTY, 2, at(18, 16, 0)).expect("inputs"),
                2,
            );
            assert_eq!(closed.bars, open.bars);
            assert_eq!(closed.pcr, open.pcr);
            assert_eq!(closed.max_pain, open.max_pain);
            assert_eq!(closed.call_change, open.call_change);
        }

        #[::core::prelude::v1::test]
        fn the_figures_outlast_a_pause_of_the_prices() {
            let mut live = market_at(50_000, OPEN_LOTS, at(18, 9, 0));
            // As the desk does when the prices stop: everything goes but
            // the day's first figures.
            let kept = live.take_oi_baselines();
            live = LivePrices::default();
            live.restore_oi_baselines(kept);
            live.set_book(book(50_000, day(22)));
            let mut later = OPEN_LOTS;
            later[4] = (9_900, 800);
            quote_all(&mut live, 50_000, later, at(18, 13, 0));
            let view = build(
                &Inputs::from_live(&live, Underlying::NIFTY, 2, at(18, 13, 0)).expect("inputs"),
                2,
            );
            assert_eq!(view.bars[4].call_change, Some(units(400) as f64));
            assert_eq!(view.counted_from, None);
        }
    }
}
