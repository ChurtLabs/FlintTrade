//! What the option chain widget shows: a window of strikes around the
//! money on one expiry, each side with its price and change on the day,
//! open interest and its change since the open, IV, Greeks, intrinsic and
//! time value; and the same strikes as an IV smile and a Greeks heatmap.
//! Nothing here draws or places an order: a click on a price turns into a
//! basket leg ([`leg_for`]).
//!
//! Every IV and Greek is the core's Black-76 on the synthetic future from
//! put-call parity ([`crate::analytics::price`]), per unit of the future:
//! delta and gamma on its price, theta per calendar day, vega per IV point.
//! The money (ATM, in or out) is read on that forward too. Later expiries
//! are priced on the future carried at the rate ([`Feed::chain_at`]); they
//! have no change on the day and no open interest, because the test
//! market's open interest and previous closes cover only the expiry that trades.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OptionKind, Side as TradeSide};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::options::Greeks;
use flinttrade_core::options::expiry::years_to_expiry;
use flinttrade_core::options::payoff::LegKind;
use flinttrade_ui::chart::decimal;
use flinttrade_view::{
    en_in,
    words::{desk, glossary},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::analytics::{self, Iv};
use crate::basket::NewLeg;
use crate::feed::{EXPIRIES, Feed, LOT, STRIKES_EACH_SIDE};
use crate::instrument::Instrument;
use crate::quotes;

/// Strikes each side of the money a new widget shows.
pub const DEFAULT_EACH_SIDE: usize = 10;
/// The fewest strikes each side.
pub const MIN_EACH_SIDE: usize = 3;
/// The most strikes each side: the whole chain.
pub const MAX_EACH_SIDE: usize = STRIKES_EACH_SIDE;

/// The chain's views.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChainLook {
    /// Calls, strikes and puts in a table.
    #[default]
    Table,
    /// Call and put IV by strike.
    Smile,
    /// Every Greek by strike, shaded by size.
    Heatmap,
}

impl ChainLook {
    /// Every view, in the widget's order.
    pub const ALL: [Self; 3] = [Self::Table, Self::Smile, Self::Heatmap];

    /// The view's name on its button.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Table => desk::CHAIN_TABLE,
            Self::Smile => desk::IV_SMILE,
            Self::Heatmap => desk::GREEKS_HEATMAP,
        }
    }
}

/// How open interest is counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OiUnit {
    /// In lots (contracts), as the market keeps it.
    #[default]
    Lots,
    /// In units of the underlying: lots times the lot size.
    Quantity,
}

impl OiUnit {
    /// The unit's name on its toggle.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Lots => desk::OI_IN_LOTS,
            Self::Quantity => desk::OI_IN_QUANTITY,
        }
    }

    /// The other unit.
    #[must_use]
    pub const fn other(self) -> Self {
        match self {
            Self::Lots => Self::Quantity,
            Self::Quantity => Self::Lots,
        }
    }
}

/// One of the Greeks the chain shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Greek {
    /// Delta, on the future's price.
    Delta,
    /// Gamma, on the future's price.
    Gamma,
    /// Theta, per calendar day.
    Theta,
    /// Vega, per IV point.
    Vega,
}

impl Greek {
    /// The Greeks, in the chain's order.
    pub const ALL: [Self; 4] = [Self::Delta, Self::Gamma, Self::Theta, Self::Vega];

    /// Its name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Delta => glossary::DELTA,
            Self::Gamma => desk::GAMMA,
            Self::Theta => desk::THETA,
            Self::Vega => desk::VEGA,
        }
    }

    /// Its value in `greeks`, as the core gives it.
    #[must_use]
    pub const fn of(self, greeks: &Greeks) -> f64 {
        match self {
            Self::Delta => greeks.delta,
            Self::Gamma => greeks.gamma,
            Self::Theta => greeks.theta,
            Self::Vega => greeks.vega,
        }
    }

    /// Decimal places it is shown to: gamma is small on an index.
    #[must_use]
    pub const fn places(self) -> u32 {
        match self {
            Self::Gamma => 4,
            Self::Delta | Self::Theta | Self::Vega => 2,
        }
    }

    /// `value` in words, signed where the sign matters.
    #[must_use]
    pub fn text(self, value: f64) -> String {
        let d = Decimal::try_from(value)
            .unwrap_or_default()
            .round_dp(self.places());
        en_in::number(d, self.places())
    }
}

/// What the widget saves besides its link colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChainSettings {
    /// The view shown.
    pub mode: ChainLook,
    /// Whether the table shows the Greeks.
    pub greeks: bool,
    /// How open interest is counted.
    pub oi_unit: OiUnit,
    /// Strikes either side of the money.
    pub each_side: usize,
    /// The expiry shown, by its place in [`Feed::expiries`].
    pub expiry: usize,
    /// Whether a click on a price adds a sold leg rather than a bought one.
    pub click_sells: bool,
}

impl Default for ChainSettings {
    fn default() -> Self {
        Self {
            mode: ChainLook::default(),
            greeks: false,
            oi_unit: OiUnit::default(),
            each_side: DEFAULT_EACH_SIDE,
            expiry: 0,
            click_sells: false,
        }
    }
}

impl ChainSettings {
    /// The settings a widget saved, or the defaults; a strike count or an
    /// expiry out of range is brought into it.
    #[must_use]
    pub fn saved(saved: Option<&Value>) -> Self {
        let mut s: Self = saved
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        s.each_side = s.each_side.clamp(MIN_EACH_SIDE, MAX_EACH_SIDE);
        s.expiry = s.expiry.min(EXPIRIES - 1);
        s
    }

    /// The side a click on a price adds.
    #[must_use]
    pub const fn click_side(&self) -> TradeSide {
        if self.click_sells {
            TradeSide::Sell
        } else {
            TradeSide::Buy
        }
    }
}

/// One side of a strike.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SideCell {
    /// Call or put.
    pub kind: OptionKind,
    /// The traded price.
    pub ltp: f64,
    /// Its change from the previous close in percent, on the expiry that
    /// trades.
    pub change_pct: Option<Decimal>,
    /// Open interest in lots, on the expiry that trades.
    pub oi: Option<u64>,
    /// Its change since the session opened, in lots.
    pub oi_change: Option<i64>,
    /// Implied volatility, or why there is none.
    pub iv: Iv,
    /// The Greeks per unit at that IV.
    pub greeks: Option<Greeks>,
    /// The value if it expired with the future at the forward.
    pub intrinsic: f64,
    /// Whether it is in the money on the forward.
    pub itm: bool,
}

impl SideCell {
    /// The price: `123.45`.
    #[must_use]
    pub fn ltp_text(&self) -> String {
        en_in::number(decimal(self.ltp), 2)
    }

    /// The change on the day: `+1.25%`, or a dash.
    #[must_use]
    pub fn change_text(&self) -> String {
        self.change_pct
            .map_or_else(|| desk::NO_VALUE.to_owned(), |c| quotes::pct_text(c, 2))
    }

    /// Open interest in `unit`: `12.3 L`, `98,765`, or a dash.
    #[must_use]
    pub fn oi_text(&self, unit: OiUnit) -> String {
        self.oi
            .map_or_else(|| desk::NO_VALUE.to_owned(), |lots| oi_figure(lots, unit))
    }

    /// The change in open interest in `unit`, signed, or a dash.
    #[must_use]
    pub fn oi_change_text(&self, unit: OiUnit) -> String {
        self.oi_change.map_or_else(
            || desk::NO_VALUE.to_owned(),
            |lots| {
                let units = match unit {
                    OiUnit::Lots => lots,
                    OiUnit::Quantity => lots.saturating_mul(i64::from(LOT)),
                };
                let text = oi_figure(units.unsigned_abs(), OiUnit::Lots);
                match units.signum() {
                    1 => format!("+{text}"),
                    -1 => format!("-{text}"),
                    _ => text,
                }
            },
        )
    }

    /// IV in percent to one place, or No IV.
    #[must_use]
    pub fn iv_text(&self) -> String {
        iv_text(self.iv)
    }

    /// A Greek per unit, or a dash without an IV.
    #[must_use]
    pub fn greek_text(&self, greek: Greek) -> String {
        self.greeks
            .map_or_else(|| desk::NO_VALUE.to_owned(), |g| greek.text(greek.of(&g)))
    }

    /// The intrinsic value: `150.00`.
    #[must_use]
    pub fn intrinsic_text(&self) -> String {
        en_in::number(decimal(self.intrinsic), 2)
    }

    /// The price above the intrinsic value. Deep in the money it can be a
    /// little below nothing: the price is discounted to today, the value at
    /// expiry is not.
    #[must_use]
    pub fn time_value(&self) -> f64 {
        self.ltp - self.intrinsic
    }

    /// The time value: `23.45`.
    #[must_use]
    pub fn time_value_text(&self) -> String {
        en_in::number(decimal(self.time_value()), 2)
    }
}

/// IV in percent to one place (`13.3%`), or No IV.
#[must_use]
pub fn iv_text(iv: Iv) -> String {
    match iv {
        Iv::Value(v) => en_in::percent(decimal(v * 100.0), 1),
        Iv::None(_) | Iv::NoForward => desk::NO_IV.to_owned(),
    }
}

/// A count in `unit` from `lots`: whole below one lakh, in lakh or crore
/// from there.
fn oi_figure(lots: u64, unit: OiUnit) -> String {
    let units = match unit {
        OiUnit::Lots => lots,
        OiUnit::Quantity => lots.saturating_mul(u64::from(LOT)),
    };
    match i64::try_from(units) {
        Ok(small) if small < 100_000 => en_in::quantity(small),
        _ => en_in::lakh_crore(Decimal::from(units), 1),
    }
}

/// One strike with its call and put.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChainRow {
    /// The strike.
    pub strike: f64,
    /// Whether it is the strike nearest the forward.
    pub atm: bool,
    /// The call.
    pub call: SideCell,
    /// The put.
    pub put: SideCell,
}

impl ChainRow {
    /// The side of `kind`.
    #[must_use]
    pub const fn side(&self, kind: OptionKind) -> &SideCell {
        match kind {
            OptionKind::Call => &self.call,
            OptionKind::Put => &self.put,
        }
    }

    /// The strike: `24,050`.
    #[must_use]
    pub fn strike_text(&self) -> String {
        en_in::number(decimal(self.strike), 0)
    }
}

/// The chain on one expiry, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct ChainView {
    /// The expiry.
    pub expiry: IstDateTime,
    /// Whether it trades: only the nearest expiry does.
    pub tradable: bool,
    /// The synthetic future from put-call parity, when the prices give one.
    pub forward: Option<f64>,
    /// The strike nearest the forward.
    pub atm: f64,
    /// The strikes shown, lowest first.
    pub rows: Vec<ChainRow>,
}

impl ChainView {
    /// A chain with no strikes, on `expiry`, for a market with no prices.
    #[must_use]
    pub const fn empty(expiry: IstDateTime) -> Self {
        Self {
            expiry,
            tradable: false,
            forward: None,
            atm: 0.0,
            rows: Vec::new(),
        }
    }

    /// The row of the strike nearest the forward.
    #[must_use]
    pub fn atm_row(&self) -> Option<usize> {
        self.rows.iter().position(|r| r.atm)
    }

    /// The forward in words, or a dash without one.
    #[must_use]
    pub fn forward_text(&self) -> String {
        self.forward.map_or_else(
            || desk::NO_VALUE.to_owned(),
            |f| en_in::number(decimal(f), 2),
        )
    }

    /// The at-the-money IV: the mean of the call's and the put's at the
    /// strike nearest the forward, or whichever has one.
    #[must_use]
    pub fn atm_iv(&self) -> Option<f64> {
        let row = self.rows.get(self.atm_row()?)?;
        match (row.call.iv.value(), row.put.iv.value()) {
            (Some(c), Some(p)) => Some((c + p) / 2.0),
            (one, other) => one.or(other),
        }
    }
}

/// The chain `feed` prices for `expiry`, with `each_side` strikes either
/// side of the money.
#[must_use]
pub fn build(feed: &Feed, expiry: IstDateTime, each_side: usize) -> ChainView {
    let tradable = expiry == feed.expiry;
    let chain = feed.chain_at(expiry);
    let years = years_to_expiry(feed.now(), expiry);
    let quotes: Vec<analytics::Quote> = chain
        .iter()
        .map(|r| (r.strike, r.call.ltp, r.put.ltp))
        .collect();
    let priced = analytics::price(&quotes, years, feed.rate());
    let forward = priced.forward.map(|f| f.price);
    let money = forward.unwrap_or_else(|| feed.forward_for(expiry));
    let centre = priced
        .strikes
        .iter()
        .enumerate()
        .min_by(|a, b| {
            (a.1.strike - money)
                .abs()
                .total_cmp(&(b.1.strike - money).abs())
        })
        .map_or(0, |(i, _)| i);
    let atm = priced.strikes.get(centre).map_or(money, |s| s.strike);
    let each_side = each_side.clamp(MIN_EACH_SIDE, MAX_EACH_SIDE);
    let first = centre.saturating_sub(each_side);
    let last = (centre + each_side + 1).min(priced.strikes.len());
    let (now_oi, open_oi) = if tradable {
        (
            feed.oi.now(),
            feed.oi.snapshots.first().map(|s| s.strikes.clone()),
        )
    } else {
        (Vec::new(), None)
    };
    let oi_at = |strike: f64, kind: OptionKind| {
        let pick = |list: &[crate::oi_book::StrikeOi]| {
            list.iter()
                .find(|o| (f64::from(o.strike) - strike).abs() < 1e-6)
                .map(|o| match kind {
                    OptionKind::Call => o.call,
                    OptionKind::Put => o.put,
                })
        };
        let now = pick(&now_oi);
        let change = now.zip(open_oi.as_deref().and_then(pick)).map(|(n, o)| {
            i64::try_from(n).unwrap_or(i64::MAX) - i64::try_from(o).unwrap_or(i64::MAX)
        });
        (now, change)
    };
    let cell = |kind: OptionKind, strike: f64, side: &analytics::Side| {
        let intrinsic = match kind {
            OptionKind::Call => (money - strike).max(0.0),
            OptionKind::Put => (strike - money).max(0.0),
        };
        let change_pct = if tradable {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let instrument = Instrument::option(kind, strike.round() as u32);
            quotes::quote(feed, instrument).change_pct()
        } else {
            None
        };
        let (oi, oi_change) = oi_at(strike, kind);
        SideCell {
            kind,
            ltp: side.ltp,
            change_pct,
            oi,
            oi_change,
            iv: side.iv,
            greeks: side.greeks,
            intrinsic,
            itm: intrinsic > 0.0,
        }
    };
    let rows = priced.strikes[first..last]
        .iter()
        .map(|s| ChainRow {
            strike: s.strike,
            atm: (s.strike - atm).abs() < 1e-6,
            call: cell(OptionKind::Call, s.strike, &s.call),
            put: cell(OptionKind::Put, s.strike, &s.put),
        })
        .collect();
    ChainView {
        expiry,
        tradable,
        forward,
        atm,
        rows,
    }
}

/// The IV smile: the strikes, and the call's and the put's IV in percent
/// at each (none where the core found none).
#[must_use]
pub fn smile(view: &ChainView) -> (Vec<f64>, Vec<Option<f64>>, Vec<Option<f64>>) {
    let pct = |iv: Iv| iv.value().map(|v| v * 100.0);
    (
        view.rows.iter().map(|r| r.strike).collect(),
        view.rows.iter().map(|r| pct(r.call.iv)).collect(),
        view.rows.iter().map(|r| pct(r.put.iv)).collect(),
    )
}

/// The heatmap's columns: each Greek on the call, then on the put.
pub const HEAT_COLUMNS: [(OptionKind, Greek); 8] = [
    (OptionKind::Call, Greek::Delta),
    (OptionKind::Call, Greek::Gamma),
    (OptionKind::Call, Greek::Theta),
    (OptionKind::Call, Greek::Vega),
    (OptionKind::Put, Greek::Delta),
    (OptionKind::Put, Greek::Gamma),
    (OptionKind::Put, Greek::Theta),
    (OptionKind::Put, Greek::Vega),
];

/// One cell of the heatmap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Heat {
    /// The Greek per unit, when the strike has an IV.
    pub value: Option<f64>,
    /// Where it sits between its column's lowest (0) and highest (1).
    pub shade: f64,
}

/// The Greeks heatmap: one row per strike, one cell per [`HEAT_COLUMNS`],
/// each column shaded from its own lowest to its highest value.
#[must_use]
pub fn heatmap(view: &ChainView) -> Vec<[Heat; 8]> {
    let value = |row: &ChainRow, (kind, greek): (OptionKind, Greek)| {
        row.side(kind).greeks.map(|g| greek.of(&g))
    };
    let ranges: Vec<(f64, f64)> = HEAT_COLUMNS
        .iter()
        .map(|&column| {
            view.rows
                .iter()
                .filter_map(|r| value(r, column))
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
                    (lo.min(v), hi.max(v))
                })
        })
        .collect();
    view.rows
        .iter()
        .map(|row| {
            std::array::from_fn(|i| {
                let v = value(row, HEAT_COLUMNS[i]);
                let (lo, hi) = ranges[i];
                let shade = v.map_or(0.0, |v| if hi > lo { (v - lo) / (hi - lo) } else { 0.5 });
                Heat { value: v, shade }
            })
        })
        .collect()
}

/// The basket leg a click on the `kind` price at `strike` adds: `side`, on
/// `expiry`, for `lots`.
#[must_use]
pub fn leg_for(
    side: TradeSide,
    kind: OptionKind,
    strike: f64,
    expiry: IstDateTime,
    lots: u32,
) -> NewLeg {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let strike = strike.round().max(0.0) as u32;
    NewLeg {
        side,
        kind: match kind {
            OptionKind::Call => LegKind::Call,
            OptionKind::Put => LegKind::Put,
        },
        strike,
        expiry,
        lots,
    }
}

/// The expiry's place in the list, in words: `15 Dec 2026` for the one that
/// trades and the same for the others.
#[must_use]
pub fn expiry_text(expiry: IstDateTime) -> String {
    en_in::date(expiry.date())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use time::{Date, Month};

    fn feed() -> Feed {
        Feed::test_market(
            5,
            Date::from_calendar_date(2026, Month::December, 14).expect("date"),
        )
    }

    #[::core::prelude::v1::test]
    fn the_window_is_centred_on_the_money() {
        let feed = feed();
        let view = build(&feed, feed.expiry, 5);
        assert!(view.tradable);
        assert_eq!(view.rows.len(), 11);
        let atm = view.atm_row().expect("atm");
        assert_eq!(atm, 5);
        assert_eq!(view.rows.iter().filter(|r| r.atm).count(), 1);
        // The ATM strike is the one nearest the parity forward.
        let forward = view.forward.expect("forward");
        for r in &view.rows {
            assert!((view.atm - forward).abs() <= (r.strike - forward).abs() + 1e-9);
        }
        // Strikes rise; counts out of range come into it.
        assert!(view.rows.windows(2).all(|w| w[0].strike < w[1].strike));
        assert_eq!(
            build(&feed, feed.expiry, 0).rows.len(),
            2 * MIN_EACH_SIDE + 1
        );
        assert_eq!(
            build(&feed, feed.expiry, 500).rows.len(),
            2 * MAX_EACH_SIDE + 1
        );
    }

    #[::core::prelude::v1::test]
    fn sides_carry_money_value_and_open_interest() {
        let feed = feed();
        let view = build(&feed, feed.expiry, 8);
        let forward = view.forward.expect("forward");
        for r in &view.rows {
            assert_eq!(r.call.itm, r.strike < forward);
            assert_eq!(r.put.itm, r.strike > forward);
            assert!((r.call.intrinsic - (forward - r.strike).max(0.0)).abs() < 1e-9);
            assert!((r.put.intrinsic - (r.strike - forward).max(0.0)).abs() < 1e-9);
            assert!((r.call.time_value() + r.call.intrinsic - r.call.ltp).abs() < 1e-9);
            // The expiry that trades has open interest, and a change on the
            // day wherever the market has a previous close.
            assert!(r.call.oi.is_some() && r.put.oi.is_some());
            assert!(r.call.oi_change.is_some());
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let instrument = Instrument::option(OptionKind::Call, r.strike as u32);
            assert_eq!(
                r.call.change_pct,
                quotes::quote(&feed, instrument).change_pct()
            );
        }
        // A later expiry has neither, and cannot be traded.
        let later = feed.expiries()[1];
        let view = build(&feed, later, 8);
        assert!(!view.tradable);
        assert!(view.rows.iter().all(|r| r.call.oi.is_none()
            && r.put.oi_change.is_none()
            && r.call.change_pct.is_none()));
        assert_eq!(view.rows[0].call.oi_text(OiUnit::Lots), desk::NO_VALUE);
        assert_eq!(view.rows[0].put.change_text(), desk::NO_VALUE);
    }

    #[::core::prelude::v1::test]
    fn cells_read_in_en_in() {
        let feed = feed();
        let view = build(&feed, feed.expiry, 3);
        let mut cell = view.rows[0].call;
        cell.ltp = 123.449;
        cell.intrinsic = 100.0;
        cell.oi = Some(16_461);
        cell.oi_change = Some(-1_500);
        cell.iv = Iv::Value(0.1325);
        assert_eq!(cell.ltp_text(), "123.45");
        assert_eq!(cell.intrinsic_text(), "100.00");
        assert_eq!(cell.time_value_text(), "23.45");
        // 16,461 lots; 12,34,575 units is 12.3 lakh.
        assert_eq!(cell.oi_text(OiUnit::Lots), "16,461");
        assert_eq!(cell.oi_text(OiUnit::Quantity), "12.3 L");
        assert_eq!(cell.oi_change_text(OiUnit::Lots), "-1,500");
        assert_eq!(cell.oi_change_text(OiUnit::Quantity), "-1.1 L");
        assert_eq!(cell.iv_text(), "13.3%");
        cell.iv = Iv::NoForward;
        cell.greeks = None;
        assert_eq!(cell.iv_text(), desk::NO_IV);
        assert_eq!(cell.greek_text(Greek::Delta), desk::NO_VALUE);
        assert_eq!(Greek::Gamma.text(0.000_51), "0.0005");
        assert_eq!(Greek::Theta.text(-12.346), "-12.35");
        assert_eq!(Greek::Delta.text(0.4812), "0.48");
    }

    #[::core::prelude::v1::test]
    fn greeks_are_per_unit_from_the_core() {
        let feed = feed();
        let view = build(&feed, feed.expiry, 3);
        let row = view.rows[view.atm_row().expect("atm")];
        let g = row.call.greeks.expect("greeks");
        // Black-76 deltas: call less put is the discount factor, under 1.
        let p = row.put.greeks.expect("greeks");
        assert!(g.delta > 0.3 && g.delta < 0.7);
        assert!(g.delta - p.delta < 1.0 && g.delta - p.delta > 0.99);
        // Theta per day keeps its rate term: an ATM call and put lose
        // about the same, and both lose.
        assert!(g.theta < 0.0 && p.theta < 0.0);
        assert!(g.vega > 0.0 && (g.vega - p.vega).abs() < 1e-9);
        assert_eq!(row.call.greek_text(Greek::Vega), Greek::Vega.text(g.vega));
        assert!(view.atm_iv().expect("iv") > 0.0);
    }

    #[::core::prelude::v1::test]
    fn the_smile_and_the_heatmap_follow_the_rows() {
        let feed = feed();
        let view = build(&feed, feed.expiry, 6);
        let (strikes, calls, puts) = smile(&view);
        assert_eq!(strikes.len(), view.rows.len());
        assert_eq!(calls.len(), puts.len());
        assert!(calls.iter().flatten().all(|v| *v > 1.0 && *v < 100.0));
        let heat = heatmap(&view);
        assert_eq!(heat.len(), view.rows.len());
        for column in 0..HEAT_COLUMNS.len() {
            let shades: Vec<f64> = heat
                .iter()
                .filter(|row| row[column].value.is_some())
                .map(|row| row[column].shade)
                .collect();
            assert!(shades.iter().all(|s| (0.0..=1.0).contains(s)));
            // Each column runs from its own lowest to its highest.
            if shades.len() > 1 {
                assert!(shades.contains(&0.0));
                assert!(shades.contains(&1.0));
            }
        }
        // Call delta falls as the strike rises, so its shade does too.
        let first = heat.first().expect("row")[0].shade;
        let last = heat.last().expect("row")[0].shade;
        assert!(first > last);
    }

    #[::core::prelude::v1::test]
    fn a_click_adds_a_leg_on_the_chosen_side() {
        let feed = feed();
        let mut s = ChainSettings::default();
        let leg = leg_for(s.click_side(), OptionKind::Put, 24_050.0, feed.expiry, 2);
        assert_eq!(
            (leg.side, leg.kind, leg.strike, leg.expiry, leg.lots),
            (TradeSide::Buy, LegKind::Put, 24_050, feed.expiry, 2)
        );
        s.click_sells = true;
        assert_eq!(s.click_side(), TradeSide::Sell);
    }

    #[::core::prelude::v1::test]
    fn settings_come_back_as_saved_and_in_range() {
        assert_eq!(ChainSettings::saved(None), ChainSettings::default());
        let saved = json!({
            "mode": "heatmap", "greeks": true, "oi_unit": "quantity",
            "each_side": 12, "expiry": 2, "click_sells": true, "link": "blue"
        });
        assert_eq!(
            ChainSettings::saved(Some(&saved)),
            ChainSettings {
                mode: ChainLook::Heatmap,
                greeks: true,
                oi_unit: OiUnit::Quantity,
                each_side: 12,
                expiry: 2,
                click_sells: true,
            }
        );
        let wild = ChainSettings::saved(Some(&json!({ "each_side": 500, "expiry": 9 })));
        assert_eq!((wild.each_side, wild.expiry), (MAX_EACH_SIDE, EXPIRIES - 1));
        let round = ChainSettings::saved(Some(&serde_json::to_value(saved_back()).expect("json")));
        assert_eq!(round, saved_back());
        assert_eq!(OiUnit::Lots.other(), OiUnit::Quantity);
        assert_eq!(ChainLook::ALL.map(ChainLook::name).len(), 3);
    }

    fn saved_back() -> ChainSettings {
        ChainSettings {
            mode: ChainLook::Smile,
            each_side: 7,
            ..ChainSettings::default()
        }
    }
}
