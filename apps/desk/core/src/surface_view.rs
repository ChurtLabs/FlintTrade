//! What options are priced for by strike and by the day they expire: the
//! volatility surface, as the Volatility widget shows it.
//!
//! It is read from the live prices. Each strike of each expiry takes the
//! broker's own implied volatility of the option that is out of the money
//! there, the put below the forward and the call above it, since that is
//! the one that trades; both, averaged, at the money; and the other where
//! one has none. Between two strikes of an expiry it is on the line between
//! them. Beyond its strikes it is not guessed.
//!
//! A coin's options ([`of_coin`]) are read the same way from Delta
//! Exchange's mark prices, each turned into a volatility here.

use std::collections::BTreeSet;

use flinttrade_core::codes::OptionKind;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::options::RiskFreeRate;
use flinttrade_core::options::expiry::years_to_expiry;
use flinttrade_core::options::forward::{self, ParityQuote};
use flinttrade_view::crypto_options::{OptionRow, OptionTable};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive as _;
use time::Date;

use crate::chain_view::{LIVE_PARITY_RATE, expiry_cutoff, wanted};
use crate::instrument::Instrument;
use crate::live::prices::LivePrices;
use crate::underlying::{Strike, Underlying};

/// The most expiries shown.
pub const EXPIRIES: usize = 6;
/// Strikes shown on either side of the money.
pub const EACH_SIDE: usize = 6;
/// How far from the money the outermost strikes are, about.
const REACH: f64 = 0.05;
/// How far below and above the money puts are held against calls.
pub const LEAN_AT: f64 = 0.03;
/// The same for a coin, which moves more.
const COIN_REACH: f64 = 0.15;
/// The least price, in price steps, a coin's option is read at: one cheaper
/// is mostly rounding, and a small error in it a large one in volatility.
const LEAST_STEPS: i64 = 10;
/// The steps between strikes shown, in the listed ones.
const STEPS: [u32; 8] = [1, 2, 4, 5, 10, 20, 40, 50];

/// One expiry of the surface.
#[derive(Clone, Debug, PartialEq)]
pub struct Slice {
    /// The day it expires.
    pub day: Date,
    /// Where the money is: the forward its options say, else the strike
    /// nearest the price.
    pub money: f64,
    /// The strikes with a volatility and that, percent a year, lowest
    /// strike first.
    pub points: Vec<(f64, f64)>,
}

impl Slice {
    /// The volatility at `strike`; none beyond its strikes.
    #[must_use]
    pub fn at(&self, strike: f64) -> Option<f64> {
        let above = self.points.iter().position(|(at, _)| *at >= strike)?;
        let (high, high_iv) = self.points[above];
        if (high - strike).abs() < 1e-9 {
            return Some(high_iv);
        }
        let (low, low_iv) = *self.points.get(above.checked_sub(1)?)?;
        Some(low_iv + (high_iv - low_iv) * (strike - low) / (high - low))
    }

    /// The volatility at the money.
    #[must_use]
    pub fn at_money(&self) -> Option<f64> {
        self.at(self.money)
    }

    /// How much more a put [`LEAN_AT`] below the money is priced for than a
    /// call as far above it, in points.
    #[must_use]
    pub fn lean(&self) -> Option<f64> {
        Some(self.at(self.money * (1.0 - LEAN_AT))? - self.at(self.money * (1.0 + LEAN_AT))?)
    }
}

/// The volatility surface.
#[derive(Clone, Debug, PartialEq)]
pub struct Surface {
    /// The strikes shown, lowest first.
    pub strikes: Vec<f64>,
    /// The one of them at the money.
    pub centre: f64,
    /// The expiries with at least two volatilities, nearest first.
    pub slices: Vec<Slice>,
}

/// The expiries shown of `days`, nearest first: the first two, then the last
/// of each month, so that weekly ones don't hide the months.
#[must_use]
pub fn shown_days(days: &[Date]) -> Vec<Date> {
    let last_of_month = |i: usize| {
        days.get(i + 1)
            .is_none_or(|next| (next.year(), next.month()) != (days[i].year(), days[i].month()))
    };
    (0..days.len())
        .filter(|&i| i < 2 || last_of_month(i))
        .map(|i| days[i])
        .take(EXPIRIES)
        .collect()
}

/// The strikes shown of `listed` (lowest first) around `centre`: round ones,
/// far enough apart to reach about [`REACH`] either way.
#[must_use]
pub fn shown_strikes(listed: &[Strike], centre: Strike) -> Vec<Strike> {
    let Some(step) = listed
        .windows(2)
        .map(|pair| pair[1].gap(pair[0]))
        .filter(|gap| *gap > 0)
        .min()
    else {
        return listed.to_vec();
    };
    let target =
        f64::from(centre.paise()) * REACH / f64::from(u32::try_from(EACH_SIDE).unwrap_or(1));
    let off = |times: u32| (f64::from(step) * f64::from(times) - target).abs();
    let step = STEPS
        .into_iter()
        .min_by(|a, b| off(*a).total_cmp(&off(*b)))
        .map_or(step, |times| step.saturating_mul(times));
    let round: Vec<Strike> = listed
        .iter()
        .copied()
        .filter(|strike| strike.paise() % step == 0)
        .collect();
    crate::chain_view::window(&round, centre, EACH_SIDE)
}

/// The strikes shown of `underlying`, those `held` while the money has not
/// left the middle of them, so that the prices are not asked for anew at
/// every small move. None before the money is known.
#[must_use]
pub fn strikes(live: &LivePrices, underlying: Underlying, held: &[Strike]) -> Vec<Strike> {
    let chain = live.book().and_then(|book| book.chain(underlying));
    let (Some(chain), Some(centre)) = (chain, live.atm_strike(underlying)) else {
        return Vec::new();
    };
    let listed = chain.strikes();
    if let [.., before, middle, _] = held.get(..=EACH_SIDE + 1).unwrap_or_default()
        && middle.gap(centre) <= middle.gap(*before) * 3 / 4
        && listed.binary_search(middle).is_ok()
    {
        return held.to_vec();
    }
    shown_strikes(&listed, centre)
}

/// The days shown of `underlying`, as the engine lists them.
#[must_use]
pub fn days(live: &LivePrices, underlying: Underlying) -> Vec<Date> {
    let chain = live.book().and_then(|book| book.chain(underlying));
    shown_days(&chain.map(|chain| chain.expiries()).unwrap_or_default())
}

/// What the surface of `underlying` over `strikes` asks the prices for:
/// asking for a later expiry has its contracts read.
#[must_use]
pub fn asked(
    live: &LivePrices,
    underlying: Underlying,
    strikes: &[Strike],
) -> BTreeSet<Instrument> {
    let strikes: BTreeSet<Strike> = strikes.iter().copied().collect();
    let chain = live.book().and_then(|book| book.chain(underlying));
    let mut asked = wanted(underlying, None, &strikes);
    if let Some(chain) = chain {
        for day in days(live, underlying) {
            asked.extend(wanted(underlying, chain.named(day), &strikes));
        }
    }
    asked
}

/// The surface of `underlying` over `strikes` at `now`; none until an expiry
/// has two volatilities.
#[must_use]
pub fn build(
    live: &LivePrices,
    underlying: Underlying,
    strikes: &[Strike],
    now: IstDateTime,
) -> Option<Surface> {
    let chain = live.book()?.chain(underlying)?;
    let near = live.atm_strike(underlying)?;
    let slices: Vec<Slice> = days(live, underlying)
        .into_iter()
        .map(|day| {
            slice(
                live,
                underlying,
                strikes,
                (day, chain.named(day)),
                near,
                now,
            )
        })
        .filter(|slice| slice.points.len() > 1)
        .collect();
    let centre = strikes.iter().min_by_key(|strike| strike.gap(near))?;
    (!slices.is_empty()).then(|| Surface {
        strikes: strikes.iter().copied().map(f64::from).collect(),
        centre: f64::from(*centre),
        slices,
    })
}

/// One expiry, `day`, which an instrument names as `named`.
fn slice(
    live: &LivePrices,
    underlying: Underlying,
    strikes: &[Strike],
    (day, named): (Date, Option<Date>),
    near: Strike,
    now: IstDateTime,
) -> Slice {
    let option = |kind, strike| Instrument::option_on(underlying, kind, strike, named);
    let last = |kind, strike| live.live_quote(option(kind, strike))?.last.to_f64();
    let quotes: Vec<ParityQuote> = strikes
        .iter()
        .filter_map(|&strike| {
            Some(ParityQuote {
                strike: f64::from(strike),
                call: last(OptionKind::Call, strike)?,
                put: last(OptionKind::Put, strike)?,
            })
        })
        .collect();
    let years = years_to_expiry(now, expiry_cutoff(underlying, day));
    let money = RiskFreeRate::new(LIVE_PARITY_RATE, now.date())
        .ok()
        .and_then(|rate| forward::from_put_call_parity(&quotes, rate, years))
        .map_or(f64::from(near), |forward| forward.price);
    let iv = |kind, strike| {
        let greeks = live.detail(option(kind, strike))?.greeks?;
        (greeks.iv > 0.0).then_some(greeks.iv * 100.0)
    };
    // The strike nearest the money takes both sides.
    let middle = strikes.iter().copied().min_by(|a, b| {
        (f64::from(*a) - money)
            .abs()
            .total_cmp(&(f64::from(*b) - money).abs())
    });
    let points = strikes
        .iter()
        .filter_map(|&strike| {
            let (call, put) = (iv(OptionKind::Call, strike), iv(OptionKind::Put, strike));
            let at = f64::from(strike);
            let one = match (call, put) {
                (Some(call), Some(put)) if Some(strike) == middle => (call + put) / 2.0,
                (call, put) if at > money => call.or(put)?,
                (call, put) => put.or(call)?,
            };
            Some((at, one))
        })
        .collect();
    Slice { day, money, points }
}

/// The surface of one coin from the prices of each of its days, `tables`;
/// none until a day has two volatilities. The days list different strikes, so
/// those shown are round ones and each day is read between its own.
#[must_use]
pub fn of_coin(tables: &[OptionTable]) -> Option<Surface> {
    let index = tables.iter().find_map(|table| table.index)?.to_f64()?;
    let step = round_step(index * COIN_REACH / f64::from(u32::try_from(EACH_SIDE).ok()?))?;
    let centre = (index / step).round() * step;
    let each = i32::try_from(EACH_SIDE).ok()?;
    let strikes: Vec<f64> = (-each..=each)
        .map(|away| centre + f64::from(away) * step)
        .collect();
    let (low, high) = (*strikes.first()?, *strikes.last()?);
    let mut slices: Vec<Slice> = tables
        .iter()
        .filter_map(|table| coin_slice(table, low, high))
        .collect();
    slices.sort_by_key(|slice| slice.day);
    (!slices.is_empty()).then_some(Surface {
        strikes,
        centre,
        slices,
    })
}

/// The one of 1, 2, 2.5, 5 and 10 times a power of ten nearest `target`.
fn round_step(target: f64) -> Option<f64> {
    if !(target.is_finite() && target > 0.0) {
        return None;
    }
    let ten = 10.0_f64.powf(target.log10().floor());
    [1.0, 2.0, 2.5, 5.0, 10.0]
        .into_iter()
        .map(|times| times * ten)
        .min_by(|a, b| (a - target).abs().total_cmp(&(b - target).abs()))
}

/// One day of a coin's options between the strikes `low` and `high`; none
/// with fewer than two volatilities there.
fn coin_slice(table: &OptionTable, low: f64, high: f64) -> Option<Slice> {
    let day = table.expiry?.0;
    let forward = table.forward()?;
    let strikes = table.strikes();
    let middle = strikes
        .iter()
        .map(|one| one.strike)
        .min_by_key(|strike| (strike - forward).abs())?;
    let read = |row: Option<&OptionRow>| {
        let row = row?;
        let least = row.price_step.unwrap_or_default() * Decimal::from(LEAST_STEPS);
        (row.mark >= least)
            .then(|| table.volatility(row, forward))
            .flatten()
    };
    let mut slice = Slice {
        day,
        money: forward.to_f64()?,
        points: strikes
            .iter()
            .filter_map(|one| {
                let iv = match (read(one.call), read(one.put)) {
                    (Some(call), Some(put)) if one.strike == middle => (call + put) / 2.0,
                    (call, put) if one.strike > forward => call.or(put)?,
                    (call, put) => put.or(call)?,
                };
                Some((one.strike.to_f64()?, iv))
            })
            .collect(),
    };
    // Only what is shown counts, so that a far strike does not take the
    // colours; what it says of the outermost ones is kept.
    let ends = [low, high].map(|at| Some((at, slice.at(at)?)));
    slice.points.retain(|(at, _)| *at > low && *at < high);
    let [first, last] = ends;
    slice.points.splice(0..0, first);
    slice.points.extend(last);
    (slice.points.len() > 1).then_some(slice)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::book::{IdBook, testing::answer_for};
    use flinttrade_view::engine::{ListedDay, PriceGreeks, PriceQuote};
    use time::macros::{date, time};

    const NEAR: Date = date!(2026 - 12 - 22);
    const FAR: Date = date!(2026 - 12 - 29);

    fn strikes_of(all: &[u32]) -> Vec<Strike> {
        all.iter().copied().map(Strike::rupees).collect()
    }

    fn now() -> IstDateTime {
        IstDateTime::new(date!(2026 - 12 - 18), time!(10:00))
    }

    /// NIFTY's contracts at 25,800 to 26,200 on two expiries, with the
    /// future at 26,000.
    fn market() -> LivePrices {
        let strikes = ["25800", "25900", "26000", "26100", "26200"];
        let index = "NSE_INDEX:Nifty 50";
        let mut near = answer_for("NIFTY", index, 100, &strikes, 65);
        near.options.expiry = NEAR;
        near.options.expiries = vec![ListedDay(NEAR), ListedDay(FAR)];
        let mut far = answer_for("NIFTY", index, 200, &strikes, 65);
        far.options.expiry = FAR;
        let mut book = IdBook::from_engine(&near);
        assert!(book.take_later(&far, FAR));
        let mut live = LivePrices::default();
        live.set_book(book);
        live.apply(&priced("NFO:100", "26000", None), now());
        live
    }

    /// `id` last traded at `last`, its volatility `points` percent.
    fn priced(id: &str, last: &str, points: Option<u32>) -> PriceQuote {
        let last: Decimal = last.parse().expect("price");
        PriceQuote {
            instrument: id.to_owned(),
            detail: Some("greeks".to_owned()),
            snapshot: false,
            last_price: Some(last),
            last_quantity: Some(65),
            last_traded_at: Some(now()),
            previous_close: None,
            volume: None,
            open_interest: None,
            greeks: points.map(|points| PriceGreeks {
                iv: f64::from(points) / 100.0,
                delta: 0.5,
                gamma: 0.001,
                theta: -10.0,
                vega: 15.0,
            }),
            depth: Vec::new(),
        }
    }

    #[::core::prelude::v1::test]
    fn weekly_expiries_dont_hide_the_months() {
        let days = [
            date!(2027 - 01 - 05),
            date!(2027 - 01 - 12),
            date!(2027 - 01 - 19),
            date!(2027 - 01 - 26),
            date!(2027 - 02 - 02),
            date!(2027 - 02 - 23),
            date!(2027 - 03 - 30),
            date!(2027 - 06 - 29),
            date!(2027 - 12 - 28),
        ];
        assert_eq!(
            shown_days(&days),
            [days[0], days[1], days[3], days[5], days[6], days[7]]
        );
        assert!(shown_days(&[]).is_empty());
    }

    #[::core::prelude::v1::test]
    fn strikes_are_round_and_reach_about_five_percent() {
        let listed = strikes_of(&(400..600).map(|n| n * 50).collect::<Vec<_>>());
        let shown = shown_strikes(&listed, Strike::rupees(26_050));
        assert_eq!(shown.len(), 2 * EACH_SIDE + 1);
        assert_eq!(shown[EACH_SIDE], Strike::rupees(26_000));
        assert_eq!(shown[EACH_SIDE + 1], Strike::rupees(26_200));
        // A share has few, and all of them are shown.
        let few = strikes_of(&[1_380, 1_400, 1_420]);
        assert_eq!(shown_strikes(&few, few[1]), few);
        assert!(shown_strikes(&[], few[1]).is_empty());
    }

    #[::core::prelude::v1::test]
    fn both_expiries_are_asked_for() {
        let live = market();
        let shown = strikes(&live, Underlying::NIFTY, &[]);
        let asked = asked(&live, Underlying::NIFTY, &shown);
        // Each strike's call and put twice, and the future.
        assert_eq!(asked.len(), shown.len() * 4 + 1);
        assert!(build(&live, Underlying::NIFTY, &shown, now()).is_none());
        let unknown = LivePrices::default();
        assert!(strikes(&unknown, Underlying::NIFTY, &[]).is_empty());
        assert!(days(&unknown, Underlying::NIFTY).is_empty());
    }

    #[::core::prelude::v1::test]
    fn a_strike_takes_the_side_out_of_the_money() {
        let mut live = market();
        // Ids run call, put from the lowest strike.
        for (id, last, points) in [
            ("NFO:101", "260", 30), // 25,800 call, in the money
            ("NFO:102", "60", 16),
            ("NFO:105", "120", 12), // 26,000 call
            ("NFO:106", "120", 14),
            ("NFO:109", "50", 11), // 26,200 call
            ("NFO:110", "250", 40),
            ("NFO:205", "200", 15),
        ] {
            live.apply(&priced(id, last, Some(points)), now());
        }
        let shown = strikes_of(&[25_800, 25_900, 26_000, 26_100, 26_200]);
        let surface = build(&live, Underlying::NIFTY, &shown, now()).expect("surface");
        assert!((surface.centre - 26_000.0).abs() < 1e-9);
        // The later expiry has one volatility, which is no line.
        let [near] = surface.slices.as_slice() else {
            panic!("{surface:?}");
        };
        assert_eq!(near.day, NEAR);
        let read = |at| near.at(at).map(|iv| (iv * 100.0).round() / 100.0);
        assert_eq!(read(25_800.0), Some(16.0));
        assert_eq!(read(26_000.0), Some(13.0));
        assert_eq!(read(26_200.0), Some(11.0));
        // Between two it is on the line, and beyond them unknown.
        assert_eq!(read(25_900.0), Some(14.5));
        assert_eq!((read(25_700.0), read(26_300.0)), (None, None));
        assert_eq!(near.lean(), None);
    }

    #[::core::prelude::v1::test]
    fn puts_are_held_against_calls_as_far_from_the_money() {
        let slice = Slice {
            day: NEAR,
            money: 1_000.0,
            points: vec![(950.0, 20.0), (1_000.0, 15.0), (1_050.0, 14.0)],
        };
        assert_eq!(slice.at_money(), Some(15.0));
        let lean = slice.lean().expect("lean");
        assert!((lean - (18.0 - 14.4)).abs() < 1e-9);
    }

    #[::core::prelude::v1::test]
    fn small_moves_keep_the_strikes() {
        let listed = strikes_of(&(400..600).map(|n| n * 50).collect::<Vec<_>>());
        let names: Vec<String> = listed.iter().map(|s| s.price().to_string()).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut live = LivePrices::default();
        let answer = answer_for("NIFTY", "NSE_INDEX:Nifty 50", 100, &names, 65);
        live.set_book(IdBook::from_engine(&answer));
        let at = |live: &mut LivePrices, last: &str, held: &[Strike]| {
            live.apply(&priced("NFO:100", last, None), now());
            strikes(live, Underlying::NIFTY, held)
        };
        let first = at(&mut live, "26000", &[]);
        assert_eq!(at(&mut live, "26140", &first), first);
        let moved = at(&mut live, "26190", &first);
        assert_eq!(moved[EACH_SIDE], Strike::rupees(26_200));
    }

    /// Bitcoin at $90,000 with calls and puts at `strikes` priced at 50% a
    /// year for the days from `settles`, the puts below $85,000 at 60%.
    fn coin_day(expiry: &str, days: u32, strikes: &[u32]) -> OptionTable {
        use flinttrade_core::options::black76::Black76;
        let years = f64::from(days) / 365.0;
        let none = RiskFreeRate::new(0.0, date!(2026 - 12 - 31)).expect("rate");
        let settles = date!(2026 - 12 - 31) + time::Duration::days(days.into());
        let contracts: Vec<_> = strikes
            .iter()
            .flat_map(|&strike| [(strike, true), (strike, false)])
            .map(|(strike, call)| {
                let (kind, letter) = if call {
                    (OptionKind::Call, "C")
                } else {
                    (OptionKind::Put, "P")
                };
                let iv = if strike < 85_000 { 0.6 } else { 0.5 };
                let option = Black76::new(kind, 90_000.0, f64::from(strike), years, none);
                let price = option.expect("option").price(iv).expect("price");
                serde_json::json!({
                    "symbol": format!("{letter}-BTC-{strike}-010127"), "call": call,
                    "strike": strike.to_string(), "coins": "0.001",
                    "mark": format!("{price:.1}"), "bid": null, "ask": null,
                    "price_step": "0.1", "initial_pct": "5", "maintenance_pct": "2.5",
                    "delta": null, "turnover": null, "open_interest": null,
                })
            })
            .collect();
        serde_json::from_value(serde_json::json!({
            "as_of": "2026-12-31T17:30:00+05:30", "coins": ["BTC"], "coin": "BTC",
            "expiries": [expiry], "expiry": expiry,
            "settles_at": format!("{settles}T17:30:00+05:30"), "index": "90000",
            "contracts": contracts,
        }))
        .expect("table")
    }

    #[::core::prelude::v1::test]
    fn a_coins_days_are_read_between_their_own_strikes() {
        let near = coin_day("2027-01-01", 1, &[88_000, 89_000, 90_000, 91_000, 92_000]);
        let far = coin_day("2027-01-29", 29, &[50_000, 70_000, 80_000, 90_000, 110_000]);
        let surface = of_coin(&[far, near]).expect("surface");
        assert_eq!(surface.strikes.len(), 2 * EACH_SIDE + 1);
        // A round step that reaches about 15% either way.
        assert!((surface.strikes[1] - surface.strikes[0] - 2_000.0).abs() < 1e-9);
        assert!((surface.centre - 90_000.0).abs() < 1e-9);
        let [near, far] = surface.slices.as_slice() else {
            panic!("{surface:?}");
        };
        assert_eq!(near.day, date!(2027 - 01 - 01));
        let close = |found: Option<f64>, to: f64| (found.expect("read") - to).abs() < 0.2;
        assert!(close(near.at_money(), 50.0) && close(far.at_money(), 50.0));
        // The near day lists nothing so far out; the far one does.
        assert_eq!(near.at(80_000.0), None);
        assert!(close(far.at(80_000.0), 60.0) && close(far.at(85_000.0), 55.0));
        // What lies beyond those shown is left out.
        assert!(
            far.points
                .iter()
                .all(|(at, _)| (78_000.0..=102_000.0).contains(at))
        );
        assert!(close(far.at(78_000.0), 60.0));
    }

    #[::core::prelude::v1::test]
    fn a_price_that_is_mostly_rounding_says_no_volatility() {
        let mut day = coin_day("2027-01-01", 1, &[88_000, 90_000, 92_000]);
        for row in &mut day.contracts {
            if row.strike == Decimal::from(92_000) {
                row.mark = Decimal::new(5, 1);
            }
        }
        let surface = of_coin(&[day]).expect("surface");
        assert_eq!(surface.slices[0].at(92_000.0), None);
        assert_eq!(surface.slices[0].at(91_000.0), None);
        assert_eq!(of_coin(&[]), None);
    }

    #[::core::prelude::v1::test]
    fn a_step_is_round_at_any_price() {
        for (target, step) in [
            (2_375.0, 2_500.0),
            (2_250.0, 2_000.0),
            (60.0, 50.0),
            (0.05, 0.05),
            (9.0, 10.0),
        ] {
            let found = round_step(target).expect("step");
            assert!((found - step).abs() < 1e-9, "{target}: {found}");
        }
        assert_eq!((round_step(0.0), round_step(f64::NAN)), (None, None));
    }
}
