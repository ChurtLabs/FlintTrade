//! What the payoff widget shows for a set of basket legs: the profit or
//! loss at the first expiry among the legs and on a chosen day before it,
//! over a range of prices of the future; the breakevens, the most it can
//! make and lose, the probability of profit and the net Greeks. Nothing here
//! draws or places an order.
//!
//! The maths is the core's ([`flinttrade_core::options::horizon`]): every
//! leg is priced with Black-76 on its own expiry's forward, which is the
//! reference future (the first expiry's) carried at the market rate. Each
//! leg enters at today's price and is priced at its strike's IV on
//! its expiry, moved by the IV change; a strike with no IV takes the
//! nearest strike's, and the view says so. Max profit and loss are
//! "Unlimited" only when the core finds them unbounded (a long put's profit
//! never is). The probability of profit is lognormal around the reference
//! forward, which carries the market rate, at that expiry's at-the-money IV.
//! The net Greeks are per position (every leg's lots and lot size
//! included): theta per calendar day, vega per IV point.

use std::cell::RefCell;

use flinttrade_core::Decimal;
use flinttrade_core::codes::OptionKind;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::options::expiry::years_to_expiry;
use flinttrade_core::options::horizon::{self, TimedLeg};
use flinttrade_core::options::payoff::{Extreme, Leg, LegKind, PayoffSummary};
use flinttrade_core::options::{Greeks, RiskFreeRate};
use flinttrade_view::{en_in, words::desk};

use crate::basket::{Basket, BasketLeg};
use crate::candles::decimal;
use crate::chain_view::{self, ChainView};
use crate::feed::{Feed, LOT, next_weekday};
use crate::instrument::Instrument;
use crate::live::prices::LivePrices;
use crate::pnl_words::pnl_text;
use crate::underlying::{Strike, Underlying};
use rust_decimal::prelude::ToPrimitive as _;

/// Prices the payoff is worked out at.
pub const POINTS: usize = 121;
/// The range runs this share of the forward beyond the outermost strike.
const MARGIN: f64 = 0.03;
/// The narrowest range, as a share of the forward either side.
const MIN_HALF_SPAN: f64 = 0.04;
/// The largest IV change, in points either way.
pub const MAX_IV_CHANGE: i32 = 20;

/// The prices a payoff is worked out from: the live ones, or the test
/// market's.
pub enum Prices<'a> {
    /// The test market's.
    Test(&'a Feed),
    /// The live prices.
    Live(Box<LivePrice<'a>>),
}

/// The live prices with what a payoff reads of them once.
pub struct LivePrice<'a> {
    underlying: Underlying,
    live: &'a LivePrices,
    at: IstDateTime,
    rate: RiskFreeRate,
    future: f64,
    /// The option expiries listed, nearest first; never empty.
    expiries: Vec<IstDateTime>,
    /// Each worked out when it is first asked for: a basket's prices need
    /// none.
    chains: RefCell<Vec<(IstDateTime, Option<ChainView>)>>,
}

impl<'a> From<&'a Feed> for Prices<'a> {
    fn from(feed: &'a Feed) -> Self {
        Self::Test(feed)
    }
}

impl<'a> Prices<'a> {
    /// The live prices of `underlying`'s options at `at`. `None` until the engine
    /// has named the contracts and the future has a price.
    #[must_use]
    pub fn live(live: &'a LivePrices, underlying: Underlying, at: IstDateTime) -> Option<Self> {
        let book = live.book()?.chain(underlying)?;
        Some(Self::Live(Box::new(LivePrice {
            underlying,
            live,
            at,
            rate: RiskFreeRate::new(chain_view::LIVE_PARITY_RATE, at.date()).ok()?,
            expiries: Some(book.expiries())
                .filter(|days| !days.is_empty())?
                .into_iter()
                .map(|day| chain_view::expiry_cutoff(underlying, day))
                .collect(),
            future: live
                .options_follow(underlying)?
                .last
                .to_f64()
                .filter(|p| *p > 0.0)?,
            chains: RefCell::default(),
        })))
    }

    /// The moment.
    #[must_use]
    pub fn now(&self) -> IstDateTime {
        match self {
            Self::Test(feed) => feed.now(),
            Self::Live(l) => l.at,
        }
    }

    /// The expiry that trades now.
    #[must_use]
    pub fn expiry(&self) -> IstDateTime {
        match self {
            Self::Test(feed) => feed.expiry,
            Self::Live(l) => l.expiries[0],
        }
    }

    /// The expiries there are prices for, nearest first.
    #[must_use]
    pub fn expiries(&self) -> Vec<IstDateTime> {
        match self {
            Self::Test(feed) => feed.expiries(),
            Self::Live(l) => l.expiries.clone(),
        }
    }

    /// The expiries an option may be ordered on, nearest first.
    #[must_use]
    pub fn tradable(&self) -> Vec<IstDateTime> {
        match self {
            Self::Test(feed) => vec![feed.expiry],
            Self::Live(l) => l.expiries.clone(),
        }
    }

    /// What the options priced here are written on.
    #[must_use]
    pub fn underlying(&self) -> Underlying {
        match self {
            Self::Test(_) => Underlying::NIFTY,
            Self::Live(l) => l.underlying,
        }
    }

    /// The strikes listed on `expiry`, lowest first.
    #[must_use]
    pub fn listed(&self, expiry: IstDateTime) -> Vec<Strike> {
        match self {
            Self::Test(feed) => feed.listed(),
            Self::Live(l) => l
                .live
                .book()
                .and_then(|book| book.chain(l.underlying))
                .map(|chain| chain.strikes_on(Some(expiry.date())))
                .unwrap_or_default(),
        }
    }

    /// Units in a lot of `leg`; `None` until the engine has named it.
    #[must_use]
    pub fn lot(&self, leg: &BasketLeg) -> Option<u32> {
        match self {
            Self::Test(_) => Some(LOT),
            Self::Live(l) => {
                let chain = l.live.book()?.chain(l.underlying)?;
                match leg.kind.option_kind() {
                    None => chain.future_lot,
                    Some(_) => chain.lot_on(Some(leg.expiry.date())),
                }
                .filter(|&lot| lot > 0)
            }
        }
    }

    fn rate(&self) -> RiskFreeRate {
        match self {
            Self::Test(feed) => feed.rate(),
            Self::Live(l) => l.rate,
        }
    }

    /// The chain of `expiry`; `None` when there are no prices for it.
    #[must_use]
    pub fn chain(&self, expiry: IstDateTime) -> Option<ChainView> {
        match self {
            Self::Test(feed) => Some(chain_view::build(feed, expiry, chain_view::MAX_EACH_SIDE)),
            Self::Live(l) => {
                let mut chains = l.chains.borrow_mut();
                if let Some((_, chain)) = chains.iter().find(|(day, _)| *day == expiry) {
                    return chain.clone();
                }
                let chain = chain_view::build_live(
                    l.live,
                    l.underlying,
                    l.live.book()?.chain(l.underlying)?.named(expiry.date()),
                    chain_view::MAX_EACH_SIDE,
                    l.at,
                );
                chains.push((expiry, chain.clone()));
                chain
            }
        }
    }

    fn forward(&self, chain: &ChainView) -> f64 {
        chain.forward.unwrap_or_else(|| match self {
            Self::Test(feed) => feed.forward_for(chain.expiry),
            Self::Live(l) => l.future,
        })
    }

    /// A leg's price now: what it enters the payoff at. `None` while it has
    /// none.
    #[must_use]
    pub fn price(&self, leg: &BasketLeg) -> Option<f64> {
        let option = leg.kind.option_kind();
        match self {
            Self::Test(feed) => Some(match option {
                None => feed.price(Instrument::NIFTY_FUT),
                Some(_) if leg.expiry == feed.expiry => feed.price(leg.instrument(feed.expiry)),
                Some(kind) => feed.option_price_at(kind, f64::from(leg.strike), leg.expiry),
            }),
            Self::Live(l) => {
                let unlisted = option.is_some() && !l.expiries.contains(&leg.expiry);
                if unlisted || leg.underlying != l.underlying {
                    return None;
                }
                l.live
                    .live_quote(leg.instrument(l.expiries[0]))?
                    .last
                    .to_f64()
            }
        }
    }
}

/// The payoff of the basket, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct PayoffView {
    /// The first expiry among the legs: the payoff's horizon.
    pub reference: IstDateTime,
    /// The reference future now.
    pub forward: f64,
    /// The prices of the reference future the curves are worked out at,
    /// lowest first.
    pub prices: Vec<f64>,
    /// Profit or loss at the reference expiry, at each price.
    pub at_expiry: Vec<f64>,
    /// The day the second curve is priced on.
    pub target: IstDateTime,
    /// Profit or loss on that day, at each price.
    pub on_target: Vec<f64>,
    /// Max profit and loss, breakevens and net premium at the reference
    /// expiry, when the core could work them out.
    pub summary: Option<PayoffSummary>,
    /// The chance of a profit at the reference expiry.
    pub pop: Option<f64>,
    /// The Greeks of every leg together now, per position.
    pub greeks: Option<Greeks>,
    /// Whether a leg was priced at the nearest strike's IV.
    pub nearest_iv: bool,
}

/// The days the second curve can be priced on: now, then the close of
/// every weekday before `reference`, then `reference` itself.
#[must_use]
pub fn target_days(now: IstDateTime, reference: IstDateTime) -> Vec<IstDateTime> {
    let mut days = vec![now];
    let mut date = now.date();
    loop {
        date = next_weekday(date);
        if date >= reference.date() {
            break;
        }
        days.push(IstDateTime::new(date, reference.time()));
    }
    if reference > now {
        days.push(reference);
    }
    days
}

/// The expiry a leg settles on: its own for an option; the expiry that
/// trades now for the future, which rolls with it.
fn leg_expiry(prices: &Prices<'_>, leg: &BasketLeg) -> IstDateTime {
    if leg.kind == LegKind::Future {
        prices.expiry()
    } else {
        leg.expiry
    }
}

/// The first expiry among `legs`, or `None` with no legs.
#[must_use]
pub fn reference_expiry(prices: &Prices<'_>, legs: &[BasketLeg]) -> Option<IstDateTime> {
    legs.iter().map(|l| leg_expiry(prices, l)).min()
}

/// The IV of the `kind` option at `strike` in `chain`, or the nearest
/// strike's that has one (on the same side first); the flag says whether
/// it was the nearest's.
fn leg_iv(chain: &ChainView, kind: OptionKind, strike: f64) -> Option<(f64, bool)> {
    let exact = chain
        .rows
        .iter()
        .find(|r| (r.strike - strike).abs() < 1e-6)
        .and_then(|r| r.side(kind).iv.value());
    if let Some(v) = exact {
        return Some((v, false));
    }
    let nearest = |side: OptionKind| {
        chain
            .rows
            .iter()
            .filter_map(|r| {
                r.side(side)
                    .iv
                    .value()
                    .map(|v| ((r.strike - strike).abs(), v))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, v)| v)
    };
    let other = match kind {
        OptionKind::Call => OptionKind::Put,
        OptionKind::Put => OptionKind::Call,
    };
    nearest(kind).or_else(|| nearest(other)).map(|v| (v, true))
}

/// The basket's legs as the core prices them: each in units, at today's
/// price, on its expiry, carried from `reference`, at its IV moved by
/// `iv_change` points. The flag says whether a leg took the nearest
/// strike's IV. `None` while any leg has no price or no IV: a payoff
/// without one of its legs would be another trade's.
#[must_use]
pub fn timed_legs(
    prices: &Prices<'_>,
    basket: &Basket,
    reference: IstDateTime,
    iv_change: i32,
) -> Option<(Vec<TimedLeg>, bool)> {
    let now = prices.now();
    let reference_years = years_to_expiry(now, reference);
    let mut chains: Vec<ChainView> = Vec::new();
    let mut nearest = false;
    let shift = f64::from(iv_change.clamp(-MAX_IV_CHANGE, MAX_IV_CHANGE)) / 100.0;
    let legs = basket
        .legs()
        .iter()
        .map(|leg| {
            let expiry = leg_expiry(prices, leg);
            let years = years_to_expiry(now, expiry);
            let units = u64::from(basket.order_lots(leg)) * u64::from(prices.lot(leg)?);
            let core = Leg::new(
                leg.kind,
                leg.side,
                units,
                f64::from(leg.strike),
                prices.price(leg)?,
            )
            .ok()?;
            let volatility = match leg.kind.option_kind() {
                None => 0.0,
                Some(kind) => {
                    if !chains.iter().any(|c| c.expiry == expiry) {
                        chains.push(prices.chain(expiry)?);
                    }
                    let chain = chains.iter().find(|c| c.expiry == expiry)?;
                    let (iv, near) = leg_iv(chain, kind, f64::from(leg.strike))?;
                    nearest |= near;
                    (iv + shift).max(0.0001)
                }
            };
            Some(TimedLeg {
                leg: core,
                years,
                carry_years: years - reference_years,
                volatility,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some((legs, nearest))
}

/// The prices to work the payoff out at: around the forward and every
/// strike, a few per cent beyond.
fn price_range(forward: f64, legs: &[TimedLeg]) -> Vec<f64> {
    let strikes = legs
        .iter()
        .filter(|l| l.leg.kind() != LegKind::Future)
        .map(|l| l.leg.strike());
    let lo = strikes.clone().fold(forward, f64::min);
    let hi = strikes.fold(forward, f64::max);
    let lo = (lo - MARGIN * forward).min(forward * (1.0 - MIN_HALF_SPAN));
    let hi = (hi + MARGIN * forward).max(forward * (1.0 + MIN_HALF_SPAN));
    let lo = lo.max(forward * 0.01);
    #[allow(clippy::cast_precision_loss)]
    (0..POINTS)
        .map(|i| lo + (hi - lo) * i as f64 / (POINTS - 1) as f64)
        .collect()
}

/// The payoff of `basket` at `market`'s prices, with every IV moved by
/// `iv_change` points and the second curve on `target` (held between now
/// and the reference expiry). `None` with no legs, or while one has no
/// price.
#[must_use]
pub fn build(
    market: &Prices<'_>,
    basket: &Basket,
    iv_change: i32,
    target: IstDateTime,
) -> Option<PayoffView> {
    let reference = reference_expiry(market, basket.legs())?;
    let (legs, nearest_iv) = timed_legs(market, basket, reference, iv_change)?;
    if legs.is_empty() {
        return None;
    }
    let rate = market.rate();
    let now = market.now();
    let reference_chain = market.chain(reference)?;
    let forward = market.forward(&reference_chain);
    let horizon = horizon::first_expiry(&legs);
    let target = target.clamp(now, reference);
    let elapsed =
        (years_to_expiry(now, reference) - years_to_expiry(target, reference)).clamp(0.0, horizon);
    let prices = price_range(forward, &legs);
    let curve = |at: f64| {
        prices
            .iter()
            .map(|&p| horizon::pnl_at(&legs, p, at, rate).unwrap_or(f64::NAN))
            .collect::<Vec<f64>>()
    };
    let at_expiry = curve(horizon);
    let on_target = curve(elapsed);
    let shift = f64::from(iv_change.clamp(-MAX_IV_CHANGE, MAX_IV_CHANGE)) / 100.0;
    let pop = reference_chain.atm_iv().and_then(|iv| {
        horizon::probability_of_profit_at_first_expiry(&legs, forward, (iv + shift).max(0.0), rate)
            .ok()
    });
    Some(PayoffView {
        reference,
        forward,
        prices,
        at_expiry,
        target,
        on_target,
        summary: horizon::summary_at_first_expiry(&legs, rate).ok(),
        pop,
        greeks: horizon::greeks_at(&legs, forward, 0.0, rate).ok(),
        nearest_iv,
    })
}

/// Money in words with its sign: `+₹1,234.50`.
fn money(value: f64) -> String {
    pnl_text(decimal(value))
}

/// A profit or loss bound in words: the amount, or Unlimited.
#[must_use]
pub fn extreme_text(extreme: Extreme) -> String {
    match extreme {
        Extreme::Finite(v) => money(v),
        Extreme::Unbounded => desk::UNLIMITED.to_owned(),
    }
}

impl PayoffView {
    /// The most it can make at the reference expiry.
    #[must_use]
    pub fn max_profit_text(&self) -> String {
        self.summary
            .as_ref()
            .map_or_else(|| desk::NO_VALUE.to_owned(), |s| extreme_text(s.max_profit))
    }

    /// The most it can lose at the reference expiry.
    #[must_use]
    pub fn max_loss_text(&self) -> String {
        self.summary
            .as_ref()
            .map_or_else(|| desk::NO_VALUE.to_owned(), |s| extreme_text(s.max_loss))
    }

    /// The breakevens: `23,753, 24,247`, or None.
    #[must_use]
    pub fn breakevens_text(&self) -> String {
        match self.summary.as_ref() {
            None => desk::NO_VALUE.to_owned(),
            Some(s) if s.breakevens.is_empty() => desk::NO_BREAKEVEN.to_owned(),
            Some(s) => s
                .breakevens
                .iter()
                .map(|b| en_in::number(decimal(*b), 0))
                .collect::<Vec<_>>()
                .join(", "),
        }
    }

    /// How far each breakeven is from the future: `−1.0%, +1.1%`.
    #[must_use]
    pub fn breakevens_away_text(&self) -> Option<String> {
        let s = self.summary.as_ref().filter(|s| !s.breakevens.is_empty())?;
        (self.forward > 0.0).then(|| {
            s.breakevens
                .iter()
                .map(|b| {
                    format!(
                        "{}%",
                        en_in::signed(decimal((b / self.forward - 1.0) * 100.0), 1)
                    )
                })
                .collect::<Vec<_>>()
                .join(", ")
        })
    }

    /// The most it can make over the most it can lose: `0.42`. A dash when
    /// either has no end, or there is nothing to lose.
    #[must_use]
    pub fn reward_risk_text(&self) -> String {
        let ends = self.summary.as_ref().map(|s| (s.max_profit, s.max_loss));
        match ends {
            Some((Extreme::Finite(up), Extreme::Finite(down))) if up > 0.0 && down < 0.0 => {
                en_in::number(decimal(up / -down), 2)
            }
            _ => desk::NO_VALUE.to_owned(),
        }
    }

    /// The probability of profit: `62.4%`, or a dash.
    #[must_use]
    pub fn pop_text(&self) -> String {
        self.pop.map_or_else(
            || desk::NO_VALUE.to_owned(),
            |p| en_in::percent(decimal(p * 100.0), 1),
        )
    }

    /// The net premium over the option legs, positive for a credit.
    #[must_use]
    pub fn net_premium(&self) -> Option<f64> {
        self.summary.as_ref().map(|s| s.net_premium)
    }

    /// The net premium in words: `Credit ₹3,525.00` or `Debit ₹1,200.00`.
    #[must_use]
    pub fn net_premium_text(&self) -> String {
        self.net_premium().map_or_else(
            || desk::NO_VALUE.to_owned(),
            |p| {
                let word = if p < 0.0 { desk::DEBIT } else { desk::CREDIT };
                format!("{word} {}", en_in::rupees(decimal(p.abs()), 2))
            },
        )
    }

    /// A net Greek per position in words, or a dash.
    #[must_use]
    pub fn greek_text(&self, greek: chain_view::Greek) -> String {
        self.greeks.map_or_else(
            || desk::NO_VALUE.to_owned(),
            |g| {
                let value = Decimal::try_from(greek.of(&g))
                    .unwrap_or_default()
                    .round_dp(2);
                en_in::number(value, 2)
            },
        )
    }

    /// The breakevens as places between the prices worked out, for marks.
    #[must_use]
    pub fn breakeven_slots(&self) -> Vec<f64> {
        self.summary.as_ref().map_or_else(Vec::new, |s| {
            s.breakevens
                .iter()
                .filter_map(|b| slot_of(&self.prices, *b))
                .collect()
        })
    }

    /// The forward's place between the prices worked out.
    #[must_use]
    pub fn forward_slot(&self) -> Option<f64> {
        slot_of(&self.prices, self.forward)
    }
}

/// Where `value` sits among evenly spaced `prices`, as a fractional index.
#[must_use]
pub fn slot_of(prices: &[f64], value: f64) -> Option<f64> {
    let (first, last) = (*prices.first()?, *prices.last()?);
    if prices.len() < 2 || value < first || value > last {
        return None;
    }
    #[allow(clippy::cast_precision_loss)]
    Some((value - first) / (last - first) * (prices.len() - 1) as f64)
}

/// The IV change in words: `+2 points`, `0 points`.
#[must_use]
pub fn iv_change_text(points: i32) -> String {
    let n = if points > 0 {
        format!("+{points}")
    } else {
        points.to_string()
    };
    format!("{n} {}", desk::POINTS)
}

/// A target day in words: Now, or its date.
#[must_use]
pub fn target_text(now: IstDateTime, day: IstDateTime) -> String {
    if day <= now {
        desk::NOW.to_owned()
    } else {
        en_in::date(day.date())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::basket::NewLeg;
    use crate::underlying::Strike;
    use flinttrade_core::codes::Side;
    use flinttrade_core::options::payoff;
    use time::{Date, Month};

    fn feed() -> Feed {
        Feed::test_market(
            5,
            Date::from_calendar_date(2026, Month::December, 14).expect("date"),
        )
    }

    fn leg(side: Side, kind: LegKind, strike: u32, expiry: IstDateTime) -> NewLeg {
        NewLeg {
            underlying: Underlying::NIFTY,
            side,
            kind,
            strike: Strike::rupees(strike),
            expiry,
            lots: 1,
        }
    }

    fn atm(feed: &Feed) -> u32 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let strike = chain_view::build(feed, feed.expiry, 5).atm as u32;
        strike
    }

    #[::core::prelude::v1::test]
    fn an_empty_basket_has_no_payoff() {
        let feed = feed();
        assert!(super::build(&Prices::from(&feed), &Basket::default(), 0, feed.now()).is_none());
    }

    #[::core::prelude::v1::test]
    fn a_long_put_is_bounded_and_a_long_call_is_not() {
        let feed = feed();
        let k = atm(&feed);
        let mut put = Basket::default();
        put.add(leg(Side::Buy, LegKind::Put, k, feed.expiry))
            .expect("added");
        let view = payoff(&put, &feed);
        let premium = Prices::from(&feed).price(&put.legs()[0]).expect("a price");
        let units = f64::from(LOT);
        let summary = view.summary.clone().expect("summary");
        // The most a long put makes is the strike less the premium, per
        // unit; the most it loses is the premium.
        let most = (f64::from(k) - premium) * units;
        assert!(matches!(summary.max_profit, Extreme::Finite(v) if (v - most).abs() < 1e-6));
        assert!(
            matches!(summary.max_loss, Extreme::Finite(v) if (v + premium * units).abs() < 1e-6)
        );
        assert_ne!(view.max_profit_text(), desk::UNLIMITED);
        assert_eq!(summary.breakevens.len(), 1);
        assert!((summary.breakevens[0] - (f64::from(k) - premium)).abs() < 1e-6);
        assert!(view.net_premium_text().starts_with(desk::DEBIT));
        let mut call = Basket::default();
        call.add(leg(Side::Buy, LegKind::Call, k, feed.expiry))
            .expect("added");
        let view = payoff(&call, &feed);
        assert_eq!(view.max_profit_text(), desk::UNLIMITED);
        let mut short_call = Basket::default();
        short_call
            .add(leg(Side::Sell, LegKind::Call, k, feed.expiry))
            .expect("added");
        let view = payoff(&short_call, &feed);
        assert_eq!(view.max_loss_text(), desk::UNLIMITED);
        assert!(view.net_premium_text().starts_with(desk::CREDIT));
    }

    fn payoff(basket: &Basket, feed: &Feed) -> PayoffView {
        super::build(&Prices::from(feed), basket, 0, feed.now()).expect("payoff")
    }

    #[::core::prelude::v1::test]
    fn the_expiry_curve_is_the_cores_payoff() {
        let feed = feed();
        let k = atm(&feed);
        let mut b = Basket::default();
        // An iron condor, four strikes apart.
        b.add(leg(Side::Sell, LegKind::Call, k + 200, feed.expiry))
            .expect("added");
        b.add(leg(Side::Buy, LegKind::Call, k + 400, feed.expiry))
            .expect("added");
        b.add(leg(Side::Sell, LegKind::Put, k - 200, feed.expiry))
            .expect("added");
        b.add(leg(Side::Buy, LegKind::Put, k - 400, feed.expiry))
            .expect("added");
        let view = payoff(&b, &feed);
        let (legs, nearest) =
            timed_legs(&Prices::from(&feed), &b, feed.expiry, 0).expect("priced legs");
        assert!(!nearest);
        let plain: Vec<Leg> = legs.iter().map(|l| l.leg).collect();
        for (p, v) in view.prices.iter().zip(&view.at_expiry) {
            assert!((payoff::pnl_at_expiry(&plain, *p) - v).abs() < 1e-6);
        }
        assert_eq!(view.prices.len(), POINTS);
        assert!(view.prices.windows(2).all(|w| w[0] < w[1]));
        // The range covers every strike and the forward.
        assert!(view.prices[0] < f64::from(k - 400));
        assert!(*view.prices.last().expect("price") > f64::from(k + 400));
        assert!(view.forward_slot().is_some());
        let s = view.summary.clone().expect("summary");
        assert_eq!(s.breakevens.len(), 2);
        assert_eq!(view.breakeven_slots().len(), 2);
        assert!(matches!(s.max_profit, Extreme::Finite(v) if v > 0.0));
        assert!(matches!(s.max_loss, Extreme::Finite(v) if v < 0.0));
        // A short condor wins more often than not near the money.
        let pop = view.pop.expect("pop");
        assert!(pop > 0.5 && pop < 1.0, "{pop}");
        // Net Greeks per position: short gamma, long theta, short vega.
        let g = view.greeks.expect("greeks");
        assert!(g.gamma < 0.0 && g.theta > 0.0 && g.vega < 0.0);
        // Now, the curve before expiry is the position at its own prices:
        // at the forward it is close to nothing (entered at market).
        let at = view.forward_slot().expect("slot");
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let i = at.round() as usize;
        let near = horizon::pnl_at(&legs, view.forward, 0.0, feed.rate()).expect("pnl");
        assert!(near.abs() < 200.0, "{near}");
        assert!(view.on_target[i].is_finite());
    }

    #[::core::prelude::v1::test]
    fn later_expiries_carry_and_target_days_run_to_the_first() {
        let feed = feed();
        let k = atm(&feed);
        let expiries = feed.expiries();
        let mut b = Basket::default();
        // A calendar: sell the near call, buy the next one.
        b.add(leg(Side::Sell, LegKind::Call, k, expiries[1]))
            .expect("added");
        b.add(leg(Side::Buy, LegKind::Call, k, expiries[2]))
            .expect("added");
        assert_eq!(
            reference_expiry(&Prices::from(&feed), b.legs()),
            Some(expiries[1])
        );
        let (legs, _) = timed_legs(&Prices::from(&feed), &b, expiries[1], 0).expect("priced legs");
        assert_eq!(legs[0].carry_years, 0.0);
        assert!(legs[1].carry_years > 0.0);
        let view = payoff(&b, &feed);
        assert_eq!(view.reference, expiries[1]);
        let s = view.summary.clone().expect("summary");
        // A long calendar's loss is its debit and its profit is bounded too,
        // at the market rate.
        assert!(matches!(s.max_loss, Extreme::Finite(_)));
        assert!(matches!(s.max_profit, Extreme::Finite(v) if v > 0.0));
        let days = target_days(feed.now(), expiries[1]);
        assert_eq!(days[0], feed.now());
        assert_eq!(*days.last().expect("day"), expiries[1]);
        assert!(days.windows(2).all(|w| w[0] < w[1]));
        // On the expiry day the second curve is the first.
        let last = super::build(&Prices::from(&feed), &b, 0, expiries[1]).expect("payoff");
        for (a, e) in last.on_target.iter().zip(&last.at_expiry) {
            assert!((a - e).abs() < 1e-6);
        }
        // A future settles on the expiry that trades now, which is then the
        // reference.
        b.add(leg(Side::Buy, LegKind::Future, k, expiries[3]))
            .expect("added");
        assert_eq!(
            reference_expiry(&Prices::from(&feed), b.legs()),
            Some(feed.expiry)
        );
    }

    #[::core::prelude::v1::test]
    fn an_iv_change_moves_the_curve_before_expiry_only() {
        let feed = feed();
        let k = atm(&feed);
        let mut b = Basket::default();
        b.add(leg(Side::Buy, LegKind::Call, k, feed.expiries()[1]))
            .expect("added");
        let flat = payoff(&b, &feed);
        let up = super::build(&Prices::from(&feed), &b, 5, feed.now()).expect("payoff");
        let mid = POINTS / 2;
        assert!(up.on_target[mid] > flat.on_target[mid]);
        assert_eq!(up.at_expiry, flat.at_expiry);
        assert_eq!(iv_change_text(5), "+5 points");
        assert_eq!(iv_change_text(-3), "-3 points");
        assert_eq!(iv_change_text(0), "0 points");
    }

    #[::core::prelude::v1::test]
    fn texts_read_in_en_in() {
        assert_eq!(extreme_text(Extreme::Unbounded), desk::UNLIMITED);
        assert_eq!(extreme_text(Extreme::Finite(1234.5)), "+₹1,234.50");
        assert_eq!(extreme_text(Extreme::Finite(-11_475.0)), "-₹11,475.00");
        assert_eq!(slot_of(&[100.0, 110.0, 120.0], 115.0), Some(1.5));
        assert_eq!(slot_of(&[100.0, 110.0, 120.0], 130.0), None);
    }
}
