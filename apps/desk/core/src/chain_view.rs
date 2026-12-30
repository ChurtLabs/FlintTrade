//! What the option chain widget shows: a window of strikes around the
//! money on one expiry, each side with its price and change on the day,
//! open interest and its change since the open, IV, Greeks, intrinsic and
//! time value; and the same strikes as an IV smile and a Greeks heatmap.
//! Nothing here draws or places an order: a click on a price turns into a
//! basket leg ([`leg_for`]).
//!
//! On the test market ([`build`]) every IV and Greek is the core's Black-76
//! on the synthetic future from put-call parity
//! ([`crate::analytics::price`]), per unit of the future: delta and gamma
//! on its price, theta per calendar day, vega per IV point. The money (ATM,
//! in or out) is read on that forward too. Later expiries are priced on the
//! future carried at the rate ([`Feed::chain_at`]); they have no change on
//! the day and no open interest, because the test market's open interest
//! and previous closes cover only the expiry that trades.
//!
//! On the live prices ([`build_live`]) the chain is the nearest expiry's,
//! as the engine names its contracts, around the strike nearest the future
//! (or the index before the future has traded). Each side's last price,
//! change on the day, volume, open interest, best bid and ask, IV and
//! Greeks are those the stream carries at the `greeks` detail: exact
//! decimals for prices, the broker's own IV and Greeks (per unit, theta per
//! day, vega per IV point, as Upstox sends them). The synthetic future is
//! still the core's put-call parity, on the live last prices, and the money
//! is read on it. The chain asks the stream for its strikes' Greeks
//! ([`streamed_strikes`]), with a margin so a small move of the future does
//! not reopen the stream.

use std::collections::BTreeSet;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Exchange, OptionKind, Side as TradeSide};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::options::expiry::years_to_expiry;
use flinttrade_core::options::forward::{self, ParityQuote};
use flinttrade_core::options::payoff::LegKind;
use flinttrade_core::options::{Greeks, RiskFreeRate};
use flinttrade_view::{
    en_in,
    words::{desk, glossary},
};
use rust_decimal::prelude::ToPrimitive as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::{Date, Time};

use crate::analytics::{self, Iv};
use crate::basket::NewLeg;
use crate::candles::decimal;
use crate::feed::{EXPIRIES, Feed, LOT, STRIKES_EACH_SIDE};
use crate::instrument::Instrument;
use crate::live::prices::LivePrices;
use crate::quotes;
use crate::underlying::{Strike, Underlying, strike_label};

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
    /// Each strike's call and put price and change, with the open interest
    /// drawn under the strike.
    #[default]
    Prices,
    /// Calls, strikes and puts in a table with every figure.
    Table,
    /// Call and put IV by strike.
    Smile,
    /// Every Greek by strike, shaded by size.
    Heatmap,
}

impl ChainLook {
    /// Every view, in the widget's order.
    pub const ALL: [Self; 4] = [Self::Prices, Self::Table, Self::Smile, Self::Heatmap];

    /// The view's name on its button.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Prices => desk::CHAIN_PRICES,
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
        self.value(&SideGreeks::from_core(greeks))
    }

    /// Its value in `greeks`, as the chain shows them.
    #[must_use]
    pub const fn value(self, greeks: &SideGreeks) -> f64 {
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
    /// What the options are written on, while the widget is not linked.
    #[serde(skip_serializing_if = "Underlying::is_nifty")]
    pub underlying: Underlying,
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
            underlying: Underlying::NIFTY,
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

/// The Greeks a chain shows, per unit: delta and gamma on the underlying's
/// price, theta per calendar day, vega per IV point. Not money, so floats.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SideGreeks {
    /// Delta.
    pub delta: f64,
    /// Gamma.
    pub gamma: f64,
    /// Theta, per calendar day.
    pub theta: f64,
    /// Vega, per IV point.
    pub vega: f64,
}

impl SideGreeks {
    /// The core's, which it works out in the same units.
    #[must_use]
    pub const fn from_core(greeks: &Greeks) -> Self {
        Self {
            delta: greeks.delta,
            gamma: greeks.gamma,
            theta: greeks.theta,
            vega: greeks.vega,
        }
    }
}

/// One side of a strike.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SideCell {
    /// Call or put.
    pub kind: OptionKind,
    /// The traded price, for drawing and the time value; 0 with no trade.
    pub ltp: f64,
    /// The traded price exactly, as the table shows it; `None` before the
    /// first trade.
    pub last: Option<Decimal>,
    /// The best bid, when the broker sent the book.
    pub bid: Option<Decimal>,
    /// The best ask, when the broker sent the book.
    pub ask: Option<Decimal>,
    /// Volume traded today, in units, when the broker sent it.
    pub volume: Option<u64>,
    /// Units in one lot, for open interest in units.
    pub lot: u32,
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
    pub greeks: Option<SideGreeks>,
    /// The value if it expired with the future at the forward.
    pub intrinsic: f64,
    /// Whether it is in the money on the forward.
    pub itm: bool,
}

impl SideCell {
    /// The price: `123.45`, or a dash before the first trade.
    #[must_use]
    pub fn ltp_text(&self) -> String {
        price_text(self.last)
    }

    /// The best bid: `123.40`, or a dash.
    #[must_use]
    pub fn bid_text(&self) -> String {
        price_text(self.bid)
    }

    /// The best ask: `123.50`, or a dash.
    #[must_use]
    pub fn ask_text(&self) -> String {
        price_text(self.ask)
    }

    /// Volume today in units: `98,765`, `12.3 L`, or a dash.
    #[must_use]
    pub fn volume_text(&self) -> String {
        self.volume.map_or_else(
            || desk::NO_VALUE.to_owned(),
            |units| oi_figure(units, OiUnit::Lots, 1),
        )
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
        self.oi.map_or_else(
            || desk::NO_VALUE.to_owned(),
            |lots| oi_figure(lots, unit, self.lot),
        )
    }

    /// The change in open interest in `unit`, signed, or a dash.
    #[must_use]
    pub fn oi_change_text(&self, unit: OiUnit) -> String {
        self.oi_change.map_or_else(
            || desk::NO_VALUE.to_owned(),
            |lots| {
                let units = match unit {
                    OiUnit::Lots => lots,
                    OiUnit::Quantity => lots.saturating_mul(i64::from(self.lot)),
                };
                let text = oi_figure(units.unsigned_abs(), OiUnit::Lots, self.lot);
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
        self.greeks.map_or_else(
            || desk::NO_VALUE.to_owned(),
            |g| greek.text(greek.value(&g)),
        )
    }

    /// The intrinsic value: `150.00`.
    #[must_use]
    pub fn intrinsic_text(&self) -> String {
        en_in::number(decimal(self.intrinsic), 2)
    }

    /// The price above the intrinsic value (taken to the paisa), or `None`
    /// before the first trade. Deep in the money it can be a little below
    /// nothing: the price is discounted to today, the value at expiry is
    /// not.
    #[must_use]
    pub fn time_value(&self) -> Option<Decimal> {
        self.last
            .map(|last| last - decimal(self.intrinsic).round_dp(2))
    }

    /// The time value: `23.45`, or a dash before the first trade.
    #[must_use]
    pub fn time_value_text(&self) -> String {
        price_text(self.time_value())
    }
}

/// A price, or a dash.
fn price_text(price: Option<Decimal>) -> String {
    price.map_or_else(|| desk::NO_VALUE.to_owned(), en_in::price)
}

/// IV in percent to one place (`13.3%`), or No IV.
#[must_use]
pub fn iv_text(iv: Iv) -> String {
    match iv {
        Iv::Value(v) => en_in::percent(decimal(v * 100.0), 1),
        Iv::None(_) | Iv::NoForward | Iv::NotSent => desk::NO_IV.to_owned(),
    }
}

/// A count in `unit` from `lots` of `lot` units: whole below one lakh, in
/// lakh or crore from there.
fn oi_figure(lots: u64, unit: OiUnit, lot: u32) -> String {
    let units = match unit {
        OiUnit::Lots => lots,
        OiUnit::Quantity => lots.saturating_mul(u64::from(lot)),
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
        strike_label(self.strike)
    }
}

/// The share of the largest open interest in `rows` that the call and the
/// put of each row have, 0 to 1, in the rows' order. All nothing where no
/// open interest was sent.
#[must_use]
pub fn oi_shares(rows: &[ChainRow]) -> Vec<(f32, f32)> {
    let of = |cell: &SideCell| cell.oi.unwrap_or(0);
    let most = rows
        .iter()
        .flat_map(|r| [of(&r.call), of(&r.put)])
        .max()
        .unwrap_or(0)
        .max(1);
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    let share = |cell: &SideCell| (of(cell) as f64 / most as f64) as f32;
    rows.iter()
        .map(|r| (share(&r.call), share(&r.put)))
        .collect()
}

/// How many of `rows`, from the lowest strike, lie under the money: those
/// whose call is in the money.
#[must_use]
pub fn under_the_money(rows: &[ChainRow]) -> usize {
    rows.iter().take_while(|r| r.call.itm).count()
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
            let instrument = Instrument::nifty(kind, strike.round() as u32);
            quotes::quote(feed, instrument).change_pct()
        } else {
            None
        };
        let (oi, oi_change) = oi_at(strike, kind);
        SideCell {
            kind,
            ltp: side.ltp,
            last: Some(decimal(side.ltp).round_dp(2)),
            bid: None,
            ask: None,
            volume: None,
            lot: LOT,
            change_pct,
            oi,
            oi_change,
            iv: side.iv,
            greeks: side.greeks.as_ref().map(SideGreeks::from_core),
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

/// The rate the live chain's put-call parity is read with. The desk has no
/// rate source for live prices yet; the rate only undoes the discount on a
/// call less its put, which over the days to the nearest expiry moves the
/// synthetic future by paise, so the live chain reads parity with none.
pub const LIVE_PARITY_RATE: f64 = 0.0;

/// Strikes beyond those shown that a chain asks the stream to carry the
/// Greeks of, either side: a move of the future by fewer strikes than this
/// keeps every shown strike streamed and does not open the stream again.
pub const STREAM_MARGIN: usize = 2;

/// The expiry's cut-off for what is written on `on`, on `day`: the close,
/// 15:30 IST, 23:30 for a commodity, or 12:30 for a currency.
#[must_use]
pub fn expiry_cutoff(on: Underlying, day: Date) -> IstDateTime {
    let hour = match on.commodity().map(|one| one.exchange) {
        None => 15,
        Some(Exchange::Cds) => 12,
        Some(_) => 23,
    };
    IstDateTime::new(day, Time::from_hms(hour, 30, 0).unwrap_or(Time::MIDNIGHT))
}

/// The `each_side` strikes of `listed` either side of the one nearest
/// `centre`, and that one, lowest first. `listed` is lowest first.
#[must_use]
pub fn window(listed: &[Strike], centre: Strike, each_side: usize) -> Vec<Strike> {
    let Some(middle) = listed
        .iter()
        .enumerate()
        .min_by_key(|(_, strike)| strike.gap(centre))
        .map(|(i, _)| i)
    else {
        return Vec::new();
    };
    let first = middle.saturating_sub(each_side);
    let last = (middle + each_side + 1).min(listed.len());
    listed[first..last].to_vec()
}

/// The strikes a live chain showing `each_side` strikes around `centre`
/// asks the stream to carry the Greeks of, given those it asks for now
/// (`held`). They stay `held` while every strike shown is among them and
/// they are no more than [`STREAM_MARGIN`] wider each side than what is
/// shown; otherwise the window shown widened by the margin.
#[must_use]
pub fn streamed_strikes(
    listed: &[Strike],
    centre: Strike,
    each_side: usize,
    held: &BTreeSet<Strike>,
) -> BTreeSet<Strike> {
    let each_side = each_side.clamp(MIN_EACH_SIDE, MAX_EACH_SIDE);
    let shown: BTreeSet<Strike> = window(listed, centre, each_side).into_iter().collect();
    if !shown.is_empty() && shown.is_subset(held) && held.len() <= shown.len() + 2 * STREAM_MARGIN {
        return held.clone();
    }
    window(listed, centre, each_side + STREAM_MARGIN)
        .into_iter()
        .collect()
}

/// [`streamed_strikes`] of `underlying`'s options of `expiry` (`None` for the
/// nearest) around the money. Before the engine has named a later expiry's
/// options, the nearest's strikes: asking for them has that expiry read.
/// None before the money is known.
#[must_use]
pub fn near_money(
    live: &LivePrices,
    underlying: Underlying,
    expiry: Option<Date>,
    each_side: usize,
    held: &BTreeSet<Strike>,
) -> BTreeSet<Strike> {
    let chain = live.book().and_then(|book| book.chain(underlying));
    let (Some(chain), Some(centre)) = (chain, live.atm_strike(underlying)) else {
        return BTreeSet::new();
    };
    let mut listed = chain.strikes_on(expiry);
    if listed.is_empty() {
        listed = chain.strikes();
    }
    streamed_strikes(&listed, centre, each_side, held)
}

/// `underlying`'s calls and puts of `expiry` (`None` for the nearest) at
/// `strikes`, as the desk names them.
#[must_use]
pub fn options_at(
    underlying: Underlying,
    expiry: Option<Date>,
    strikes: &BTreeSet<Strike>,
) -> BTreeSet<Instrument> {
    let kinds = [OptionKind::Call, OptionKind::Put];
    strikes
        .iter()
        .flat_map(|&strike| {
            kinds.map(|kind| Instrument::option_on(underlying, kind, strike, expiry))
        })
        .collect()
}

/// What a live chain on `underlying` showing `strikes` asks the prices for:
/// the calls and puts, and the future, so that the contracts are read
/// before any strike is known.
#[must_use]
pub fn wanted(
    underlying: Underlying,
    expiry: Option<Date>,
    strikes: &BTreeSet<Strike>,
) -> BTreeSet<Instrument> {
    let mut wanted = options_at(underlying, expiry, strikes);
    wanted.insert(Instrument::future(underlying));
    wanted
}

/// `underlying`'s live chain of `expiry` (`None` for the nearest) at `now`:
/// that expiry's strikes the engine named,
/// `each_side` either side of the strike nearest the future (or the index
/// before the future has traded), each side as the stream last sent it.
/// `None` until the engine has named the contracts and the future or the
/// index has a price.
#[must_use]
pub fn build_live(
    live: &LivePrices,
    underlying: Underlying,
    expiry: Option<Date>,
    each_side: usize,
    now: IstDateTime,
) -> Option<ChainView> {
    let book = live.book()?.chain(underlying)?;
    let named = expiry;
    let expiry = expiry_cutoff(underlying, named.or(book.option_expiry)?);
    let centre = live.atm_strike(underlying)?;
    let each_side = each_side.clamp(MIN_EACH_SIDE, MAX_EACH_SIDE);
    let strikes = window(&book.strikes_on(named), centre, each_side);
    if strikes.is_empty() {
        return None;
    }
    let lot = book.lot_on(named);
    let last = |instrument| live.live_quote(instrument).map(|q| q.last);
    let years = years_to_expiry(now, expiry);
    let parity: Vec<ParityQuote> = strikes
        .iter()
        .filter_map(|&strike| {
            let call = last(Instrument::option_on(
                underlying,
                OptionKind::Call,
                strike,
                named,
            ))?
            .to_f64()?;
            let put = last(Instrument::option_on(
                underlying,
                OptionKind::Put,
                strike,
                named,
            ))?
            .to_f64()?;
            Some(ParityQuote {
                strike: f64::from(strike),
                call,
                put,
            })
        })
        .collect();
    let forward = RiskFreeRate::new(LIVE_PARITY_RATE, now.date())
        .ok()
        .and_then(|rate| forward::from_put_call_parity(&parity, rate, years))
        .map(|f| f.price);
    let money = forward.unwrap_or(f64::from(centre));
    let atm = strikes
        .iter()
        .copied()
        .min_by(|a, b| {
            (f64::from(*a) - money)
                .abs()
                .total_cmp(&(f64::from(*b) - money).abs())
        })
        .map_or(f64::from(centre), f64::from);
    let cell = |kind: OptionKind, strike: Strike| {
        let instrument = Instrument::option_on(underlying, kind, strike, named);
        let quote = live.live_quote(instrument);
        let detail = live.detail(instrument);
        let strike = f64::from(strike);
        let intrinsic = match kind {
            OptionKind::Call => (money - strike).max(0.0),
            OptionKind::Put => (strike - money).max(0.0),
        };
        let (bid, ask) = detail.map_or((None, None), |d| d.best());
        let greeks = detail.and_then(|d| d.greeks);
        SideCell {
            kind,
            ltp: quote.and_then(|q| q.last.to_f64()).unwrap_or(0.0),
            last: quote.map(|q| q.last),
            bid,
            ask,
            volume: detail.and_then(|d| d.volume),
            lot: lot.unwrap_or(0),
            change_pct: live.quote(instrument).and_then(|q| q.change_pct()),
            // The broker counts open interest in units; the chain in lots.
            oi: lot.filter(|&l| l > 0).and_then(|l| {
                detail
                    .and_then(|d| d.open_interest)
                    .map(|units| units / u64::from(l))
            }),
            // The feed sends no open interest at the open to count from.
            oi_change: None,
            // The stream's IV is a fraction already.
            iv: greeks.map_or(Iv::NotSent, |g| Iv::Value(g.iv)),
            greeks: greeks.map(|g| SideGreeks {
                delta: g.delta,
                gamma: g.gamma,
                theta: g.theta,
                vega: g.vega,
            }),
            intrinsic,
            itm: intrinsic > 0.0,
        }
    };
    let rows = strikes
        .iter()
        .map(|&strike| ChainRow {
            strike: f64::from(strike),
            atm: (f64::from(strike) - atm).abs() < 1e-6,
            call: cell(OptionKind::Call, strike),
            put: cell(OptionKind::Put, strike),
        })
        .collect();
    Some(ChainView {
        expiry,
        tradable: true,
        forward,
        atm,
        rows,
    })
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
        row.side(kind).greeks.map(|g| greek.value(&g))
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

/// The basket leg a click on the price of `underlying`'s `kind` option at
/// `strike` adds: `side`, on `expiry`, for one lot.
#[must_use]
pub const fn leg_for(
    underlying: Underlying,
    side: TradeSide,
    kind: OptionKind,
    strike: Strike,
    expiry: IstDateTime,
) -> NewLeg {
    NewLeg {
        underlying,
        side,
        kind: match kind {
            OptionKind::Call => LegKind::Call,
            OptionKind::Put => LegKind::Put,
        },
        strike,
        expiry,
        lots: 1,
    }
}

/// The table's number columns on one side, from the strike outwards, with
/// the Greeks when they are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    /// The last price, which a press adds to the basket.
    Ltp,
    /// The change on the day, in percent.
    Change,
    /// The best bid.
    Bid,
    /// The best ask.
    Ask,
    /// Implied volatility.
    Iv,
    /// A Greek.
    Greek(Greek),
    /// The price above the intrinsic value.
    TimeValue,
    /// The value at the forward.
    Intrinsic,
    /// Volume today.
    Volume,
    /// Open interest.
    Oi,
    /// Its change since the open, or a dash where the feed sent none.
    OiChange,
}

impl Column {
    /// Its heading.
    #[must_use]
    pub const fn heading(self) -> &'static str {
        match self {
            Self::Ltp => glossary::LTP,
            Self::Change => desk::CHANGE_PCT,
            Self::Bid => desk::BID,
            Self::Ask => desk::ASK,
            Self::Volume => desk::VOLUME,
            Self::Iv => glossary::IV,
            Self::Greek(g) => g.name(),
            Self::TimeValue => desk::TIME_VALUE,
            Self::Intrinsic => desk::INTRINSIC,
            Self::Oi => glossary::OI,
            Self::OiChange => desk::OI_CHANGE,
        }
    }
}

/// The table's columns on one side, from the strike outwards: the Greeks
/// between IV and the time value when `greeks`.
#[must_use]
pub fn columns(greeks: bool) -> Vec<Column> {
    let mut out = vec![
        Column::Ltp,
        Column::Change,
        Column::Bid,
        Column::Ask,
        Column::Iv,
    ];
    if greeks {
        out.extend(Greek::ALL.map(Column::Greek));
    }
    out.extend([
        Column::TimeValue,
        Column::Intrinsic,
        Column::Volume,
        Column::Oi,
        Column::OiChange,
    ]);
    out
}

impl SideCell {
    /// Its figure in `column`, open interest counted in `unit`.
    #[must_use]
    pub fn cell_text(&self, column: Column, unit: OiUnit) -> String {
        match column {
            Column::Ltp => self.ltp_text(),
            Column::Change => self.change_text(),
            Column::Bid => self.bid_text(),
            Column::Ask => self.ask_text(),
            Column::Volume => self.volume_text(),
            Column::Iv => self.iv_text(),
            Column::Greek(g) => self.greek_text(g),
            Column::TimeValue => self.time_value_text(),
            Column::Intrinsic => self.intrinsic_text(),
            Column::Oi => self.oi_text(unit),
            Column::OiChange => self.oi_change_text(unit),
        }
    }

    /// Whether its figure in `column` rose (`Some(true)`) or fell: only the
    /// change on the day is coloured.
    #[must_use]
    pub fn rose(&self, column: Column) -> Option<bool> {
        match (column, self.change_pct) {
            (Column::Change, Some(c)) => Some(!c.is_sign_negative()),
            _ => None,
        }
    }
}

/// The labels under the smile: about six strikes, by their place.
#[must_use]
pub fn smile_labels(strikes: &[f64]) -> Vec<(f64, String)> {
    let every = (strikes.len() / 6).max(1);
    #[allow(clippy::cast_precision_loss)]
    strikes
        .iter()
        .enumerate()
        .filter(|(i, _)| i % every == 0)
        .map(|(i, s)| (i as f64, strike_label(*s)))
        .collect()
}

/// A heatmap column's heading: `CE Delta`.
#[must_use]
pub fn heat_heading((kind, greek): (OptionKind, Greek)) -> String {
    format!(
        "{} {}",
        flinttrade_view::words::option_kind(kind),
        greek.name()
    )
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
    fn the_table_shows_greeks_on_request_and_words_every_column() {
        let plain = columns(false);
        assert_eq!(plain.first(), Some(&Column::Ltp));
        assert_eq!(plain.last(), Some(&Column::OiChange));
        assert!(!plain.iter().any(|c| matches!(c, Column::Greek(_))));
        let greeks = columns(true);
        assert_eq!(greeks.len(), plain.len() + 4);
        let headings: Vec<&str> = greeks.iter().map(|c| c.heading()).collect();
        assert!(headings.contains(&"Gamma") && headings.contains(&"Intrinsic"));
        let feed = feed();
        let view = build(&feed, feed.expiry, 3);
        let call = view.rows[0].call;
        assert_eq!(call.cell_text(Column::Ltp, OiUnit::Lots), call.ltp_text());
        assert_eq!(
            call.cell_text(Column::OiChange, OiUnit::Quantity),
            call.oi_change_text(OiUnit::Quantity)
        );
        assert_eq!(call.rose(Column::Ltp), None);
        assert_eq!(
            call.rose(Column::Change),
            call.change_pct.map(|c| !c.is_sign_negative())
        );
        // No open interest at the open to count from: a dash, never a 0.
        let mut live = call;
        live.oi_change = None;
        assert_eq!(
            live.cell_text(Column::OiChange, OiUnit::Lots),
            desk::NO_VALUE
        );
        assert_eq!(
            heat_heading(HEAT_COLUMNS[5]),
            format!(
                "{} Gamma",
                flinttrade_view::words::option_kind(OptionKind::Put)
            )
        );
    }

    #[::core::prelude::v1::test]
    fn the_smile_is_labelled_at_about_six_strikes() {
        let strikes: Vec<f64> = (0..21).map(|i| 23_500.0 + 50.0 * f64::from(i)).collect();
        let labels = smile_labels(&strikes);
        assert_eq!(labels.len(), 7);
        assert_eq!(labels[0], (0.0, "23,500".to_owned()));
        assert_eq!(labels[1], (3.0, "23,650".to_owned()));
        assert!(smile_labels(&[]).is_empty());
        assert_eq!(smile_labels(&[24_000.0]).len(), 1);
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
            let time_value = r
                .call
                .time_value()
                .and_then(|t| t.to_f64())
                .expect("traded");
            assert!((time_value + r.call.intrinsic - r.call.ltp).abs() < 0.011);
            // The expiry that trades has open interest, and a change on the
            // day wherever the market has a previous close.
            assert!(r.call.oi.is_some() && r.put.oi.is_some());
            assert!(r.call.oi_change.is_some());
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let instrument = Instrument::nifty_call(r.strike as u32);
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
        cell.last = Some(Decimal::new(12_345, 2));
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
        cell.iv = Iv::NotSent;
        assert_eq!(cell.iv_text(), desk::NO_IV);
        // A side the broker sent nothing for reads as dashes.
        cell.last = None;
        assert_eq!(cell.ltp_text(), desk::NO_VALUE);
        assert_eq!(cell.time_value_text(), desk::NO_VALUE);
        assert_eq!(
            (cell.bid_text(), cell.ask_text(), cell.volume_text()),
            (
                desk::NO_VALUE.to_owned(),
                desk::NO_VALUE.to_owned(),
                desk::NO_VALUE.to_owned()
            )
        );
        cell.bid = Some(Decimal::new(12_340, 2));
        cell.ask = Some(Decimal::new(12_350, 2));
        cell.volume = Some(1_234_500);
        assert_eq!(
            (cell.bid_text(), cell.ask_text(), cell.volume_text()),
            (
                "123.40".to_owned(),
                "123.50".to_owned(),
                "12.3 L".to_owned()
            )
        );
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
        let strike = Strike::rupees(24_050);
        let leg = leg_for(
            Underlying::NIFTY,
            s.click_side(),
            OptionKind::Put,
            strike,
            feed.expiry,
        );
        assert_eq!(
            (leg.side, leg.kind, leg.strike, leg.expiry, leg.lots),
            (TradeSide::Buy, LegKind::Put, strike, feed.expiry, 1)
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
                underlying: Underlying::NIFTY,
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
        assert_eq!(ChainLook::ALL.map(ChainLook::name).len(), 4);
    }

    mod live {
        use super::super::*;
        use crate::live::book::{IdBook, testing::engine_answer};
        use crate::live::source::Stage;
        use flinttrade_view::engine::{PriceGreeks, PriceLevel, PriceQuote};
        use time::{Date, Month, Time};

        fn d(text: &str) -> Decimal {
            text.parse().expect("decimal")
        }

        fn at(h: u8, m: u8) -> IstDateTime {
            IstDateTime::new(
                Date::from_calendar_date(2026, Month::December, 18).expect("day"),
                Time::from_hms(h, m, 0).expect("time"),
            )
        }

        /// A quote at `detail` as the engine streams it.
        fn quote(id: &str, last: Option<&str>, prev: &str, detail: &str) -> PriceQuote {
            PriceQuote {
                instrument: id.to_owned(),
                detail: Some(detail.to_owned()),
                snapshot: false,
                last_price: last.map(d),
                last_quantity: Some(65),
                last_traded_at: Some(at(10, 0)),
                previous_close: Some(d(prev)),
                volume: None,
                open_interest: None,
                greeks: None,
                depth: Vec::new(),
            }
        }

        /// A quote at the `greeks` detail: the best level, volume, OI (in
        /// units), IV as Upstox streams it (0.132 for 13.2 %) and the Greeks.
        /// `vol_hundredths` is the broker's IV in hundredths of a percent
        /// (1320 for 13.2 %), worked out here so that no literal reaches
        /// the `iv` field (CodeQL reads one as an initialisation vector).
        fn greeks(id: &str, last: &str, prev: &str, delta: f64, vol_hundredths: u32) -> PriceQuote {
            PriceQuote {
                volume: Some(1_234_500),
                open_interest: Some(3_456_750),
                greeks: Some(PriceGreeks {
                    iv: f64::from(vol_hundredths) / 10_000.0,
                    delta,
                    gamma: 0.0012,
                    theta: -11.4,
                    vega: 18.7,
                }),
                depth: vec![PriceLevel {
                    bid_price: Some(d(last) - d("0.05")),
                    bid_quantity: 650,
                    ask_price: Some(d(last) + d("0.05")),
                    ask_quantity: 325,
                }],
                ..quote(id, Some(last), prev, "greeks")
            }
        }

        fn market() -> LivePrices {
            let mut live = LivePrices::default();
            live.set_book(IdBook::from_engine(&engine_answer()));
            live
        }

        #[::core::prelude::v1::test]
        fn no_chain_until_the_contracts_and_a_price_arrive() {
            assert_eq!(
                build_live(
                    &LivePrices::default(),
                    Underlying::NIFTY,
                    None,
                    5,
                    at(10, 0)
                ),
                None
            );
            let mut live = market();
            // The contracts, but no price for the future or the index.
            assert_eq!(
                build_live(&live, Underlying::NIFTY, None, 5, at(10, 0)),
                None
            );
            live.apply(
                &quote("NFO:49229", Some("25990.00"), "25900.00", "last"),
                at(10, 0),
            );
            let view = build_live(&live, Underlying::NIFTY, None, 5, at(10, 0)).expect("chain");
            // The strikes the engine named, none priced yet: dashes, no IV.
            assert_eq!(
                view.rows.iter().map(|r| r.strike).collect::<Vec<_>>(),
                [25_950.0, 26_000.0]
            );
            let call = view.rows[0].call;
            assert_eq!(call.ltp_text(), desk::NO_VALUE);
            assert_eq!(call.iv, Iv::NotSent);
            assert_eq!(call.oi_text(OiUnit::Lots), desk::NO_VALUE);
            assert_eq!(view.forward, None);
            // Without a forward the money is read at the future's strike.
            assert!((view.atm - 26_000.0).abs() < 1e-9);
            assert!(view.tradable);
            assert_eq!(
                view.expiry,
                expiry_cutoff(
                    Underlying::NIFTY,
                    Date::from_calendar_date(2026, Month::December, 22).expect("day")
                )
            );
        }

        #[::core::prelude::v1::test]
        fn a_currencys_options_end_at_half_past_twelve() {
            let day = Date::from_calendar_date(2027, Month::January, 27).expect("day");
            let ends = |code: &str| {
                let on = Underlying::new(code).expect("underlying");
                let at = expiry_cutoff(on, day).time();
                (at.hour(), at.minute())
            };
            assert_eq!(ends("USDINR"), (12, 30));
            assert_eq!(ends("CRUDEOIL"), (23, 30));
            assert_eq!(ends("BANKNIFTY"), (15, 30));
        }

        #[::core::prelude::v1::test]
        fn greeks_quotes_fill_the_rows() {
            let mut live = market();
            for q in [
                quote("NFO:49229", Some("25990.00"), "25900.00", "last"),
                greeks("NFO:50110", "120.30", "100.00", 0.55, 1320),
                greeks("NFO:50111", "85.40", "95.00", -0.45, 1426),
                greeks("NFO:50112", "92.15", "80.00", 0.48, 1280),
                greeks("NFO:50113", "101.60", "110.00", -0.52, 1360),
            ] {
                live.apply(&q, at(10, 0));
            }
            let view = build_live(&live, Underlying::NIFTY, None, 3, at(10, 0)).expect("chain");
            assert_eq!(view.rows.len(), 2);
            let low = view.rows[0];
            // Prices exact, as sent.
            assert_eq!(low.call.last, Some(d("120.30")));
            assert_eq!(low.call.ltp_text(), "120.30");
            assert_eq!(low.call.bid_text(), "120.25");
            assert_eq!(low.call.ask_text(), "120.35");
            // The change on the day from the previous close.
            assert_eq!(low.call.change_pct, Some(d("20.30")));
            assert_eq!(low.put.change_text(), "-10.11%");
            // Volume in units; open interest in lots of 65.
            assert_eq!(low.call.volume, Some(1_234_500));
            assert_eq!(low.call.oi, Some(3_456_750 / 65));
            assert_eq!(low.call.oi_text(OiUnit::Lots), "53,180");
            assert_eq!(low.call.oi_text(OiUnit::Quantity), "34.6 L");
            assert_eq!(low.call.oi_change_text(OiUnit::Lots), desk::NO_VALUE);
            // The broker's IV (percent) and Greeks.
            assert!((low.put.iv.value().expect("iv") - 0.1426).abs() < 1e-12);
            assert_eq!(low.put.iv_text(), "14.3%");
            let g = low.call.greeks.expect("greeks");
            assert_eq!((g.delta, g.theta, g.vega), (0.55, -11.4, 18.7));
            assert_eq!(low.call.greek_text(Greek::Gamma), "0.0012");
            // The synthetic future from parity on the live prices, and the
            // money read on it.
            let forward = view.forward.expect("forward");
            assert!((forward - (26_000.0 + 92.15 - 101.60)).abs() < 1e-6);
            assert!((view.atm - 26_000.0).abs() < 1e-9);
            assert_eq!(view.rows.iter().filter(|r| r.atm).count(), 1);
            assert!(low.call.itm && !low.put.itm);
            assert!((low.call.intrinsic - (forward - 25_950.0)).abs() < 1e-9);
            // The smile and the heatmap read the broker's figures.
            let (_, calls, _) = smile(&view);
            assert!((calls[0].expect("iv") - 13.2).abs() < 1e-9);
            assert_eq!(heatmap(&view)[0][0].value, Some(0.55));
        }

        #[::core::prelude::v1::test]
        fn a_closed_market_keeps_the_last_values() {
            let mut live = market();
            live.apply(
                &quote("NFO:49229", Some("25990.00"), "25900.00", "last"),
                at(10, 0),
            );
            live.apply(
                &greeks("NFO:50112", "92.15", "80.00", 0.48, 1280),
                at(10, 0),
            );
            live.set_stage(Stage::Closed);
            // A later quote at the last detail (the strike left the chain)
            // carries none of them: the last values stay.
            live.apply(
                &quote("NFO:50112", Some("93.00"), "80.00", "last"),
                at(15, 29),
            );
            let view = build_live(&live, Underlying::NIFTY, None, 3, at(16, 0)).expect("chain");
            let call = view.rows[1].call;
            assert_eq!(call.last, Some(d("93.00")));
            assert_eq!(call.volume, Some(1_234_500));
            assert!((call.iv.value().expect("iv") - 0.128).abs() < 1e-12);
            assert_eq!(call.bid, Some(d("92.10")));
            // Stopping the prices clears them: the empty state again.
            live = LivePrices::default();
            assert_eq!(
                build_live(&live, Underlying::NIFTY, None, 3, at(16, 0)),
                None
            );
        }

        #[::core::prelude::v1::test]
        fn a_lot_the_engine_did_not_give_shows_no_open_interest() {
            let mut answer = engine_answer();
            answer.options.lot_size = 0;
            let mut live = LivePrices::default();
            live.set_book(IdBook::from_engine(&answer));
            live.apply(
                &quote("NFO:49229", Some("25990.00"), "25900.00", "last"),
                at(10, 0),
            );
            live.apply(
                &greeks("NFO:50112", "92.15", "80.00", 0.48, 1280),
                at(10, 0),
            );
            let view = build_live(&live, Underlying::NIFTY, None, 3, at(10, 0)).expect("chain");
            assert_eq!(view.rows[1].call.oi, None);
            assert_eq!(view.rows[1].call.volume, Some(1_234_500));
        }

        #[::core::prelude::v1::test]
        fn the_window_and_the_strikes_streamed_with_a_margin() {
            let at = Strike::rupees;
            let listed: Vec<Strike> = (0..41).map(|i| at(25_000 + 50 * i)).collect();
            assert_eq!(
                window(&listed, at(26_010), 2),
                [at(25_900), at(25_950), at(26_000), at(26_050), at(26_100)]
            );
            // At the edge of the list: what there is.
            assert_eq!(window(&listed, at(24_000), 1), [at(25_000), at(25_050)]);
            assert!(window(&[], at(26_000), 3).is_empty());
            // First: the shown window and the margin either side.
            let first = streamed_strikes(&listed, at(26_000), 3, &BTreeSet::new());
            assert_eq!(first.len(), 2 * (3 + STREAM_MARGIN) + 1);
            assert_eq!(first.first(), Some(&at(25_750)));
            assert_eq!(first.last(), Some(&at(26_250)));
            // A move of one strike keeps every shown strike streamed: the
            // same strikes, so the stream is not opened again.
            assert_eq!(streamed_strikes(&listed, at(26_050), 3, &first), first);
            assert_eq!(streamed_strikes(&listed, at(25_900), 3, &first), first);
            // Past the margin: a new window around the new centre.
            let moved = streamed_strikes(&listed, at(26_200), 3, &first);
            assert_ne!(moved, first);
            assert_eq!(moved.first(), Some(&at(25_950)));
            // Fewer strikes shown: fewer streamed.
            let fewer = streamed_strikes(&listed, at(26_000), MIN_EACH_SIDE, &moved);
            assert_eq!(fewer.len(), 2 * (MIN_EACH_SIDE + STREAM_MARGIN) + 1);
            // Each strike's call and put.
            let options = options_at(Underlying::NIFTY, None, &BTreeSet::from([at(26_000)]));
            assert_eq!(
                options,
                BTreeSet::from([
                    Instrument::nifty_call(26_000),
                    Instrument::nifty_put(26_000)
                ])
            );
        }
    }

    fn saved_back() -> ChainSettings {
        ChainSettings {
            mode: ChainLook::Smile,
            each_side: 7,
            ..ChainSettings::default()
        }
    }
}
