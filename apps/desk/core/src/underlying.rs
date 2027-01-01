//! What a future or an option is written on, and the strikes options have.
//!
//! An [`Underlying`] is an index (`NIFTY`, `SENSEX`), a share with futures
//! and options, or a commodity (`CRUDEOIL`), by the code its contracts carry. A [`Strike`] is
//! kept in whole paise, since a share's strikes are not always whole rupees
//! (`262.50`).

use std::fmt;

use flinttrade_core::Decimal;
use flinttrade_core::instrument::commodity::{Commodity, commodity};
use flinttrade_view::en_in;
use rust_decimal::prelude::ToPrimitive as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as _};

use crate::share::{Code, Listed, Share};

/// An index, a share or a commodity that futures and options are written on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Underlying(Code);

/// The indices with futures and options, NSE's first.
pub const INDICES: [Underlying; 7] = [
    Underlying::NIFTY,
    Underlying(Code::fixed("BANKNIFTY")),
    Underlying(Code::fixed("FINNIFTY")),
    Underlying(Code::fixed("MIDCPNIFTY")),
    Underlying(Code::fixed("NIFTYNXT50")),
    Underlying(Code::fixed("SENSEX")),
    Underlying(Code::fixed("BANKEX")),
];

impl Underlying {
    /// NIFTY 50, which the desk opens on.
    pub const NIFTY: Self = Self(Code::fixed("NIFTY"));

    /// The underlying `text` names, when it can be one.
    #[must_use]
    pub fn new(text: &str) -> Option<Self> {
        Code::new(text).map(Self)
    }

    /// Its code: `BANKNIFTY`, `RELIANCE`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// Whether it is an index.
    #[must_use]
    pub fn is_index(self) -> bool {
        INDICES.contains(&self)
    }

    /// Whether it is NIFTY, for what is saved: an older desk saved no
    /// underlying.
    #[must_use]
    pub fn is_nifty(&self) -> bool {
        *self == Self::NIFTY
    }

    /// The commodity or the currency, when MCX or NSE lists it. An NSE fund coded like one
    /// (`SILVER`) has no futures or options, so the code is the commodity's.
    #[must_use]
    pub fn commodity(self) -> Option<&'static Commodity> {
        commodity(self.as_str())
    }

    /// The share itself, on NSE; `None` for an index and a commodity.
    #[must_use]
    pub fn share(self) -> Option<Share> {
        (!self.is_index() && self.commodity().is_none()).then_some(Share {
            exchange: Listed::Nse,
            symbol: self.0,
        })
    }

    /// The underlying `share`'s futures and options are written on: its
    /// code on NSE. A BSE share has none here, nor has a fund coded like a
    /// commodity.
    #[must_use]
    pub fn of_share(share: Share) -> Option<Self> {
        Some(Self(share.symbol))
            .filter(|on| share.exchange == Listed::Nse && on.commodity().is_none())
    }
}

impl Default for Underlying {
    fn default() -> Self {
        Self::NIFTY
    }
}

/// An option's strike, in whole paise.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Strike(u32);

impl Strike {
    /// The strike at `rupees`. One too large to hold is the largest whole
    /// one.
    #[must_use]
    pub const fn rupees(rupees: u32) -> Self {
        Self(match rupees.checked_mul(100) {
            Some(paise) => paise,
            None => u32::MAX / 100 * 100,
        })
    }

    /// The strike at `price`: above zero, in whole paise.
    #[must_use]
    pub fn new(price: Decimal) -> Option<Self> {
        let paise = price.checked_mul(Decimal::ONE_HUNDRED)?;
        (paise.is_integer() && paise > Decimal::ZERO)
            .then(|| paise.to_u32())
            .flatten()
            .map(Self)
    }

    /// The strike as money.
    #[must_use]
    pub fn price(self) -> Decimal {
        Decimal::new(i64::from(self.0), 2).normalize()
    }

    /// Whole rupees, when it is.
    #[must_use]
    pub const fn whole(self) -> Option<u32> {
        if self.0 % 100 == 0 {
            Some(self.0 / 100)
        } else {
            None
        }
    }

    /// How the desk writes it: `24,000`, `262.50`.
    #[must_use]
    pub fn label(self) -> String {
        en_in::number(self.price(), if self.whole().is_some() { 0 } else { 2 })
    }

    /// How far apart two strikes are, in paise.
    #[must_use]
    pub const fn gap(self, other: Self) -> u32 {
        self.0.abs_diff(other.0)
    }

    /// The strike in paise.
    #[must_use]
    pub const fn paise(self) -> u32 {
        self.0
    }

    /// Whether it is above zero.
    #[must_use]
    pub const fn is_set(self) -> bool {
        self.0 > 0
    }
}

impl fmt::Debug for Strike {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.price())
    }
}

impl From<Strike> for f64 {
    fn from(strike: Strike) -> Self {
        Self::from(strike.0) / 100.0
    }
}

/// Saved as whole rupees where it is (`24050`, as an older desk saved it),
/// else as text (`"262.5"`).
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Saved {
    Rupees(u32),
    Text(String),
}

impl Serialize for Strike {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.whole()
            .map_or_else(|| Saved::Text(self.price().to_string()), Saved::Rupees)
            .serialize(s)
    }
}

impl<'de> Deserialize<'de> for Strike {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match Saved::deserialize(d)? {
            Saved::Rupees(rupees) => Ok(Self::rupees(rupees)),
            Saved::Text(text) => text
                .parse()
                .ok()
                .and_then(Self::new)
                .ok_or_else(|| D::Error::custom("not a strike")),
        }
    }
}

/// The strike `steps` places along `listed` (lowest first) from `from`, up
/// or down, held to the ends. One not listed first moves to its neighbour.
#[must_use]
pub fn step_along(listed: &[Strike], from: Strike, steps: i64) -> Strike {
    let far = usize::try_from(steps.unsigned_abs()).unwrap_or(usize::MAX);
    let next = if steps > 0 {
        let above = &listed[listed.partition_point(|&s| s <= from)..];
        above.get(far - 1).or(above.last())
    } else if steps < 0 {
        let below = &listed[..listed.partition_point(|&s| s < from)];
        below.iter().rev().nth(far - 1).or(below.first())
    } else {
        None
    };
    next.copied().unwrap_or(from)
}

/// A strike held as a float, as the desk writes it: `24,000`, `262.50`, and
/// a small coin's `0.0825`.
#[must_use]
pub fn strike_label(strike: f64) -> String {
    let price = Decimal::try_from(strike).unwrap_or_default().round_dp(4);
    let places = match price.normalize().scale() {
        0 => 0,
        3.. if price.abs() < Decimal::ONE => 4,
        _ => 2,
    };
    en_in::number(price.round_dp(places), places)
}

/// The underlyings a widget showing `shown` offers: the indices, after the
/// share or the commodity it shows when it shows one.
#[must_use]
pub fn offered(shown: Underlying) -> Vec<Underlying> {
    let share = (!shown.is_index()).then_some(shown);
    share.into_iter().chain(INDICES).collect()
}

/// The one of `strikes` (lowest first) nearest `spot`; the higher of two
/// as near.
#[must_use]
pub fn nearest(strikes: &[Strike], spot: Decimal) -> Option<Strike> {
    strikes
        .iter()
        .copied()
        .rev()
        .min_by_key(|strike| (strike.price() - spot).abs())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        text.parse().expect("decimal")
    }

    #[test]
    fn an_index_is_told_from_a_share() {
        let bank = Underlying::new("banknifty").expect("index");
        assert!(bank.is_index());
        assert_eq!(bank.share(), None);
        let reliance = Underlying::new("RELIANCE").expect("share");
        assert!(!reliance.is_index());
        let share = reliance.share().expect("share");
        assert_eq!(share.key(), "NSE:RELIANCE");
        assert_eq!(Underlying::of_share(share), Some(reliance));
        let on_bse = Share::new(Listed::Bse, "RELIANCE").expect("share");
        assert_eq!(Underlying::of_share(on_bse), None);
        // MCX's crude oil, and an NSE fund with a commodity's code.
        let crude = Underlying::new("crudeoil").expect("commodity");
        assert_eq!(crude.commodity().map(|one| one.name), Some("Crude Oil"));
        assert_eq!(crude.share(), None);
        let fund = Share::new(Listed::Nse, "SILVER").expect("share");
        assert_eq!(Underlying::of_share(fund), None);
        assert_eq!(Underlying::default().as_str(), "NIFTY");
        assert_eq!(Underlying::new("NIFTY 50"), None);
    }

    #[test]
    fn a_strike_keeps_its_paise_and_saves_as_an_older_desk_reads_it() {
        let half = Strike::new(d("262.50")).expect("strike");
        assert_eq!(half.label(), "262.50");
        assert_eq!(half.whole(), None);
        assert_eq!(half.price(), d("262.5"));
        assert_eq!(Strike::rupees(24_050).label(), "24,050");
        assert_eq!(Strike::new(d("24050.00")), Some(Strike::rupees(24_050)));
        for bad in ["0", "-5", "10.005", "99999999999"] {
            assert_eq!(Strike::new(d(bad)), None, "{bad}");
        }
        for (strike, text) in [(Strike::rupees(24_050), "24050"), (half, r#""262.5""#)] {
            assert_eq!(serde_json::to_string(&strike).expect("json"), text);
            assert_eq!(
                serde_json::from_str::<Strike>(text).expect("strike"),
                strike
            );
        }
        assert!(serde_json::from_str::<Strike>(r#""twenty""#).is_err());
    }

    #[test]
    fn the_nearest_strike_is_one_that_is_listed() {
        let strikes: Vec<Strike> = ["255", "257.5", "260", "270"]
            .into_iter()
            .map(|s| Strike::new(d(s)).expect("strike"))
            .collect();
        assert_eq!(nearest(&strikes, d("256.10")), Some(strikes[0]));
        assert_eq!(nearest(&strikes, d("256.25")), Some(strikes[1]));
        assert_eq!(nearest(&strikes, d("266")), Some(strikes[3]));
        assert_eq!(nearest(&[], d("266")), None);
        assert_eq!(strike_label(262.5), "262.50");
        assert_eq!(strike_label(24_000.0), "24,000");
        assert_eq!(strike_label(0.0825), "0.0825");
        assert_eq!(strike_label(0.1 + 0.2), "0.30");
    }

    #[test]
    fn a_share_shown_is_offered_before_the_indices() {
        assert_eq!(offered(Underlying::NIFTY), INDICES);
        let itc = Underlying::new("ITC").expect("share");
        assert_eq!(offered(itc)[..2], [itc, Underlying::NIFTY]);
    }

    #[test]
    fn a_strike_steps_along_the_listed_ones() {
        let listed = [40_000, 40_250, 40_500].map(Strike);
        let step = |from, steps| step_along(&listed, Strike(from), steps).paise();
        assert_eq!(step(40_000, 1), 40_250);
        assert_eq!(step(40_500, -2), 40_000);
        assert_eq!(step(40_250, 0), 40_250);
        // Held to the ends.
        assert_eq!(step(40_250, 9), 40_500);
        assert_eq!(step(40_500, 1), 40_500);
        assert_eq!(step(40_000, -1), 40_000);
        // One not listed moves to its neighbour.
        assert_eq!(step(40_300, 1), 40_500);
        assert_eq!(step(40_300, -1), 40_250);
        // Nothing listed: it stays.
        assert_eq!(step_along(&[], Strike(5), 1), Strike(5));
    }
}
