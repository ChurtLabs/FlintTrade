//! What the strategy builder offers: ten common option strategies in four
//! outlooks, each built as basket legs around the at-the-money strike of a
//! chosen expiry, on any index or share. Nothing here draws or places an order; the widget prices
//! the legs with [`crate::payoff_view`] and puts them in the basket.

use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::options::payoff::LegKind;
use flinttrade_view::words::desk;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::basket::{Basket, NewLeg};
use crate::feed::EXPIRIES;
use crate::underlying::{Strike, Underlying, step_along};

/// Strikes between a strategy's legs a new widget uses.
pub const DEFAULT_GAP: u32 = 4;
/// The most strikes between legs.
pub const MAX_GAP: u32 = 10;

/// What the market is expected to do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outlook {
    /// Up.
    #[default]
    Bullish,
    /// Down.
    Bearish,
    /// Nowhere much.
    Neutral,
    /// A large move either way, or a view on a level.
    Others,
}

impl Outlook {
    /// Every outlook, in the widget's order.
    pub const ALL: [Self; 4] = [Self::Bullish, Self::Bearish, Self::Neutral, Self::Others];

    /// Its name on its tab.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Bullish => desk::BULLISH,
            Self::Bearish => desk::BEARISH,
            Self::Neutral => desk::NEUTRAL,
            Self::Others => desk::OTHERS,
        }
    }

    /// The strategies under it.
    #[must_use]
    pub const fn presets(self) -> &'static [Preset] {
        match self {
            Self::Bullish => &[Preset::BullCallSpread, Preset::BullPutSpread],
            Self::Bearish => &[Preset::BearPutSpread, Preset::BearCallSpread],
            Self::Neutral => &[
                Preset::ShortStraddle,
                Preset::ShortStrangle,
                Preset::IronCondor,
            ],
            Self::Others => &[
                Preset::LongStraddle,
                Preset::LongStrangle,
                Preset::LongCallButterfly,
            ],
        }
    }
}

/// One of the strategies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    /// Buy the at-the-money call, sell a higher one.
    #[default]
    BullCallSpread,
    /// Sell the at-the-money put, buy a lower one.
    BullPutSpread,
    /// Buy the at-the-money put, sell a lower one.
    BearPutSpread,
    /// Sell the at-the-money call, buy a higher one.
    BearCallSpread,
    /// Sell the at-the-money call and put.
    ShortStraddle,
    /// Sell a higher call and a lower put.
    ShortStrangle,
    /// A short strangle with a call and a put bought further out.
    IronCondor,
    /// Buy the at-the-money call and put.
    LongStraddle,
    /// Buy a higher call and a lower put.
    LongStrangle,
    /// Buy a lower and a higher call, sell two at the money.
    LongCallButterfly,
}

/// One leg of a strategy: side, kind, how many gaps from the money and how
/// many lots for each lot of the strategy.
type Shape = (Side, LegKind, i32, u32);

/// The options a strategy is built from: an underlying's, on one expiry.
#[derive(Clone, Copy, Debug)]
pub struct Around<'a> {
    /// What the options are written on.
    pub underlying: Underlying,
    /// The strikes listed, lowest first.
    pub listed: &'a [Strike],
    /// The listed strike at the money.
    pub atm: Strike,
    /// Their expiry.
    pub expiry: IstDateTime,
}

impl Preset {
    /// Its name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::BullCallSpread => desk::BULL_CALL_SPREAD,
            Self::BullPutSpread => desk::BULL_PUT_SPREAD,
            Self::BearPutSpread => desk::BEAR_PUT_SPREAD,
            Self::BearCallSpread => desk::BEAR_CALL_SPREAD,
            Self::ShortStraddle => desk::SHORT_STRADDLE,
            Self::ShortStrangle => desk::SHORT_STRANGLE,
            Self::IronCondor => desk::IRON_CONDOR,
            Self::LongStraddle => desk::LONG_STRADDLE,
            Self::LongStrangle => desk::LONG_STRANGLE,
            Self::LongCallButterfly => desk::LONG_CALL_BUTTERFLY,
        }
    }

    /// The outlook it is listed under.
    #[must_use]
    pub fn outlook(self) -> Outlook {
        Outlook::ALL
            .into_iter()
            .find(|o| o.presets().contains(&self))
            .unwrap_or_default()
    }

    /// Its legs: side, kind, gaps from the money (a gap is the builder's
    /// strikes apart) and lots per lot of the strategy.
    #[must_use]
    pub const fn shape(self) -> &'static [Shape] {
        use LegKind::{Call, Put};
        use Side::{Buy, Sell};
        match self {
            Self::BullCallSpread => &[(Buy, Call, 0, 1), (Sell, Call, 1, 1)],
            Self::BullPutSpread => &[(Sell, Put, 0, 1), (Buy, Put, -1, 1)],
            Self::BearPutSpread => &[(Buy, Put, 0, 1), (Sell, Put, -1, 1)],
            Self::BearCallSpread => &[(Sell, Call, 0, 1), (Buy, Call, 1, 1)],
            Self::ShortStraddle => &[(Sell, Call, 0, 1), (Sell, Put, 0, 1)],
            Self::ShortStrangle => &[(Sell, Call, 1, 1), (Sell, Put, -1, 1)],
            Self::IronCondor => &[
                (Sell, Call, 1, 1),
                (Buy, Call, 2, 1),
                (Sell, Put, -1, 1),
                (Buy, Put, -2, 1),
            ],
            Self::LongStraddle => &[(Buy, Call, 0, 1), (Buy, Put, 0, 1)],
            Self::LongStrangle => &[(Buy, Call, 1, 1), (Buy, Put, -1, 1)],
            Self::LongCallButterfly => &[(Buy, Call, -1, 1), (Sell, Call, 0, 2), (Buy, Call, 1, 1)],
        }
    }

    /// The widest strike gap the listed strikes leave room for, up to
    /// [`MAX_GAP`]; none when even one strike either side is not listed.
    #[must_use]
    pub fn widest_gap(self, on: &Around<'_>) -> u32 {
        let at = on.listed.partition_point(|&s| s < on.atm);
        let above = on.listed.len().saturating_sub(at + 1);
        self.shape()
            .iter()
            .filter_map(|&(_, _, gaps, _)| {
                let room = if gaps < 0 { at } else { above };
                room.checked_div(usize::try_from(gaps.unsigned_abs()).ok()?)
            })
            .min()
            .and_then(|room| u32::try_from(room).ok())
            .map_or(MAX_GAP, |room| room.min(MAX_GAP))
    }

    /// The legs on the options of `on`, `gap` listed strikes apart (or as
    /// far as they are listed), `lots` lots of each; none when the
    /// strategy's strikes are not listed.
    #[must_use]
    pub fn legs(self, on: &Around<'_>, gap: u32, lots: u32) -> Vec<NewLeg> {
        let widest = self.widest_gap(on);
        if widest == 0 || on.listed.binary_search(&on.atm).is_err() {
            return Vec::new();
        }
        let gap = i64::from(gap.clamp(1, widest));
        self.shape()
            .iter()
            .map(|&(side, kind, gaps, per)| NewLeg {
                underlying: on.underlying,
                side,
                kind,
                strike: step_along(on.listed, on.atm, i64::from(gaps) * gap),
                expiry: on.expiry,
                lots: lots.saturating_mul(per),
            })
            .collect()
    }

    /// Its legs in a basket of their own, for pricing.
    #[must_use]
    pub fn basket(self, on: &Around<'_>, gap: u32, lots: u32) -> Basket {
        let mut basket = Basket::default();
        // A strategy has four legs at the most.
        let _ = basket.add_all(&self.legs(on, gap, lots));
        basket
    }
}

/// What the widget saves besides its link colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StrategySettings {
    /// The outlook shown.
    pub outlook: Outlook,
    /// What the options are written on, while the widget is not linked.
    pub underlying: Underlying,
    /// The strategy picked.
    pub preset: Preset,
    /// The expiry, by its place in the chain's list.
    pub expiry: usize,
    /// Strikes between legs.
    pub gap: u32,
    /// Lots of the strategy.
    pub lots: u32,
}

impl Default for StrategySettings {
    fn default() -> Self {
        Self {
            outlook: Outlook::default(),
            underlying: Underlying::NIFTY,
            preset: Preset::default(),
            expiry: 0,
            gap: DEFAULT_GAP,
            lots: 1,
        }
    }
}

impl StrategySettings {
    /// The settings a widget saved, or the defaults, brought into range; a
    /// strategy is always one its outlook lists.
    #[must_use]
    pub fn saved(saved: Option<&Value>) -> Self {
        let mut s: Self = saved
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        s.expiry = s.expiry.min(EXPIRIES - 1);
        s.gap = s.gap.clamp(1, MAX_GAP);
        s.lots = crate::order_gate::clamp_lots(i64::from(s.lots));
        s.outlook = s.preset.outlook();
        s
    }

    /// Shows `outlook`, picking its first strategy unless the one picked is
    /// under it.
    pub fn show(&mut self, outlook: Outlook) {
        self.outlook = outlook;
        if self.preset.outlook() != outlook {
            self.preset = outlook.presets()[0];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use time::{Date, Month, Time};

    fn expiry() -> IstDateTime {
        IstDateTime::new(
            Date::from_calendar_date(2026, Month::December, 15).expect("date"),
            Time::from_hms(15, 30, 0).expect("time"),
        )
    }

    /// 23,000 to 25,000, 50 apart.
    fn ladder() -> Vec<Strike> {
        (0..=40).map(|i| Strike::rupees(23_000 + 50 * i)).collect()
    }

    fn around(listed: &[Strike], atm: Strike) -> Around<'_> {
        Around {
            underlying: Underlying::NIFTY,
            listed,
            atm,
            expiry: expiry(),
        }
    }

    fn legs(preset: Preset) -> Vec<(Side, LegKind, u32, u32)> {
        preset
            .legs(&around(&ladder(), Strike::rupees(24_000)), 4, 1)
            .iter()
            .map(|l| (l.side, l.kind, l.strike.whole().expect("rupees"), l.lots))
            .collect()
    }

    #[::core::prelude::v1::test]
    fn every_preset_builds_its_legs_around_the_money() {
        use LegKind::{Call, Put};
        use Side::{Buy, Sell};
        // Four strikes of 50 apart: 200 points.
        assert_eq!(
            legs(Preset::BullCallSpread),
            [(Buy, Call, 24_000, 1), (Sell, Call, 24_200, 1)]
        );
        assert_eq!(
            legs(Preset::BullPutSpread),
            [(Sell, Put, 24_000, 1), (Buy, Put, 23_800, 1)]
        );
        assert_eq!(
            legs(Preset::BearPutSpread),
            [(Buy, Put, 24_000, 1), (Sell, Put, 23_800, 1)]
        );
        assert_eq!(
            legs(Preset::BearCallSpread),
            [(Sell, Call, 24_000, 1), (Buy, Call, 24_200, 1)]
        );
        assert_eq!(
            legs(Preset::ShortStraddle),
            [(Sell, Call, 24_000, 1), (Sell, Put, 24_000, 1)]
        );
        assert_eq!(
            legs(Preset::ShortStrangle),
            [(Sell, Call, 24_200, 1), (Sell, Put, 23_800, 1)]
        );
        assert_eq!(
            legs(Preset::IronCondor),
            [
                (Sell, Call, 24_200, 1),
                (Buy, Call, 24_400, 1),
                (Sell, Put, 23_800, 1),
                (Buy, Put, 23_600, 1)
            ]
        );
        assert_eq!(
            legs(Preset::LongStraddle),
            [(Buy, Call, 24_000, 1), (Buy, Put, 24_000, 1)]
        );
        assert_eq!(
            legs(Preset::LongStrangle),
            [(Buy, Call, 24_200, 1), (Buy, Put, 23_800, 1)]
        );
        assert_eq!(
            legs(Preset::LongCallButterfly),
            [
                (Buy, Call, 23_800, 1),
                (Sell, Call, 24_000, 2),
                (Buy, Call, 24_200, 1)
            ]
        );
        // Lots and the gap scale; every leg is on the chosen expiry.
        let wide = Preset::LongCallButterfly.legs(&around(&ladder(), Strike::rupees(24_000)), 2, 3);
        assert_eq!(
            wide.iter()
                .map(|l| (l.strike.whole().expect("rupees"), l.lots))
                .collect::<Vec<_>>(),
            [(23_900, 3), (24_000, 6), (24_100, 3)]
        );
        assert!(wide.iter().all(|l| l.expiry == expiry()));
    }

    #[::core::prelude::v1::test]
    fn legs_stay_on_the_strikes_a_share_lists() {
        let strikes: Vec<Strike> = ["255", "257.5", "260", "262.5", "265", "270"]
            .iter()
            .map(|s| Strike::new(s.parse().expect("price")).expect("strike"))
            .collect();
        let itc = Underlying::new("ITC").expect("share");
        let on = |listed, atm: usize| Around {
            underlying: itc,
            atm: strikes[atm],
            ..around(listed, strikes[atm])
        };
        // Two strikes either side of 260 leave a condor one apart, whatever
        // gap was asked for.
        let condor = on(&strikes, 2);
        assert_eq!(Preset::IronCondor.widest_gap(&condor), 1);
        let legs = Preset::IronCondor.legs(&condor, 4, 1);
        let at: Vec<String> = legs.iter().map(|l| l.strike.label()).collect();
        assert_eq!(at, ["262.50", "265", "257.50", "255"]);
        assert!(legs.iter().all(|l| l.underlying == itc));
        // At the edge there is no strike for the wing, so there are no legs.
        assert_eq!(Preset::BullPutSpread.widest_gap(&on(&strikes, 0)), 0);
        assert!(
            Preset::BullPutSpread
                .legs(&on(&strikes, 0), 1, 1)
                .is_empty()
        );
        // A straddle needs only the strike at the money, and that listed.
        assert_eq!(Preset::ShortStraddle.legs(&on(&strikes, 0), 1, 1).len(), 2);
        assert!(Preset::ShortStraddle.legs(&on(&[], 0), 1, 1).is_empty());
    }

    #[::core::prelude::v1::test]
    fn outlooks_list_every_preset_once() {
        let listed: Vec<Preset> = Outlook::ALL
            .iter()
            .flat_map(|o| o.presets().iter().copied())
            .collect();
        assert_eq!(
            listed,
            [
                Preset::BullCallSpread,
                Preset::BullPutSpread,
                Preset::BearPutSpread,
                Preset::BearCallSpread,
                Preset::ShortStraddle,
                Preset::ShortStrangle,
                Preset::IronCondor,
                Preset::LongStraddle,
                Preset::LongStrangle,
                Preset::LongCallButterfly,
            ]
        );
        assert_eq!(Preset::IronCondor.outlook(), Outlook::Neutral);
        assert_eq!(Preset::LongStrangle.outlook(), Outlook::Others);
        assert_eq!(
            Preset::BullPutSpread
                .basket(&around(&ladder(), Strike::rupees(24_000)), 4, 1)
                .legs()
                .len(),
            2
        );
    }

    #[::core::prelude::v1::test]
    fn settings_come_back_as_saved_and_in_range() {
        assert_eq!(StrategySettings::saved(None), StrategySettings::default());
        let s = StrategySettings::saved(Some(&json!({
            "outlook": "bullish", "preset": "iron_condor", "expiry": 9, "gap": 0, "lots": 900
        })));
        assert_eq!(
            s,
            StrategySettings {
                outlook: Outlook::Neutral,
                underlying: Underlying::NIFTY,
                preset: Preset::IronCondor,
                expiry: EXPIRIES - 1,
                gap: 1,
                lots: 5,
            }
        );
        let mut s = StrategySettings::default();
        s.show(Outlook::Bearish);
        assert_eq!(s.preset, Preset::BearPutSpread);
        s.preset = Preset::BearCallSpread;
        s.show(Outlook::Bearish);
        assert_eq!(s.preset, Preset::BearCallSpread);
    }
}
