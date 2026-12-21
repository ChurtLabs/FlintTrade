//! What the strategy builder offers: ten common option strategies in four
//! outlooks, each built as basket legs around the at-the-money strike of a
//! chosen expiry. Nothing here draws or places an order; the widget prices
//! the legs with [`crate::payoff_view`] and puts them in the basket.

use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::options::payoff::LegKind;
use flinttrade_view::words::desk;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::basket::{Basket, NewLeg};
use crate::feed::{EXPIRIES, STRIKE_STEP};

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

    /// Its legs as basket legs: around `atm` on `expiry`, `gap` strikes
    /// apart, `lots` lots of the strategy. A strike that would fall below
    /// one strike step is held there.
    #[must_use]
    pub fn legs(self, atm: u32, gap: u32, expiry: IstDateTime, lots: u32) -> Vec<NewLeg> {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let step = STRIKE_STEP as i64;
        let gap = i64::from(gap.clamp(1, MAX_GAP));
        self.shape()
            .iter()
            .map(|&(side, kind, gaps, per)| {
                let strike = (i64::from(atm) + i64::from(gaps) * gap * step).max(step);
                NewLeg {
                    side,
                    kind,
                    strike: u32::try_from(strike).unwrap_or(atm),
                    expiry,
                    lots: lots.saturating_mul(per),
                }
            })
            .collect()
    }

    /// Its legs in a basket of their own, for pricing.
    #[must_use]
    pub fn basket(self, atm: u32, gap: u32, expiry: IstDateTime, lots: u32) -> Basket {
        let mut basket = Basket::default();
        basket.add_all(&self.legs(atm, gap, expiry, lots));
        basket
    }
}

/// What the widget saves besides its link colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StrategySettings {
    /// The outlook shown.
    pub outlook: Outlook,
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

    fn legs(preset: Preset) -> Vec<(Side, LegKind, u32, u32)> {
        preset
            .legs(24_000, 4, expiry(), 1)
            .iter()
            .map(|l| (l.side, l.kind, l.strike, l.lots))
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
        let wide = Preset::LongCallButterfly.legs(24_000, 2, expiry(), 3);
        assert_eq!(
            wide.iter().map(|l| (l.strike, l.lots)).collect::<Vec<_>>(),
            [(23_900, 3), (24_000, 6), (24_100, 3)]
        );
        assert!(wide.iter().all(|l| l.expiry == expiry()));
        // A strike never falls below one step.
        let low = Preset::IronCondor.legs(100, 4, expiry(), 1);
        assert!(low.iter().all(|l| l.strike >= 50));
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
                .basket(24_000, 4, expiry(), 1)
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
                preset: Preset::IronCondor,
                expiry: EXPIRIES - 1,
                gap: 1,
                lots: 500,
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
