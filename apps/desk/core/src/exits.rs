//! A stop-loss, a target, or both, sent together with an order.
//!
//! The engine takes the order and its exits in one call. In Live, with one
//! exit it sends that as the order fills; with both, the broker holds them
//! from the start, where it takes the three in one order. In Practice the
//! engine watches them itself once the order has filled, and drops them when
//! the order turns out to close a position. Nothing here sends one.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_core::orders::tick::{TickRounding, round_to_tick};
use flinttrade_view::words::ticket as w;

/// The prices that end the position an order opens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Exits {
    /// Where a loss is stopped.
    pub stop: Option<Decimal>,
    /// Where a profit is taken.
    pub target: Option<Decimal>,
    /// The step in rupees in which the stop follows the price.
    pub trail: Option<Decimal>,
    /// How far from the order's own fill the loss is stopped, in place of
    /// [`Self::stop`]. In Practice alone.
    pub stop_gap: Option<Decimal>,
}

/// Why an order can't go with its exits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExitProblem {
    /// One of them does not read as a price above zero.
    NotRead,
    /// A stop that far from the fill, in Live.
    GapInLive,
    /// A stop that follows the price, in Practice.
    TrailInPractice,
    /// This broker does not take both with an order.
    OneOnly,
    /// This broker's stop does not follow the price.
    NoTrail,
    /// A stop that follows the price needs a stop and a target.
    TrailNeedsBoth,
    /// The stop is on the wrong side of a buy's, or a sell's, price.
    StopSide(Side),
    /// The target is on the wrong side of a buy's, or a sell's, price.
    TargetSide(Side),
    /// The step is wider than the stop lies from the price.
    TrailTooWide,
}

impl ExitProblem {
    /// Why, in words.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::NotRead => w::EXIT_NOT_READ,
            Self::GapInLive => w::EXIT_GAP_IN_LIVE,
            Self::TrailInPractice => w::EXIT_TRAIL_IN_PRACTICE,
            Self::OneOnly => w::EXIT_ONE_ONLY,
            Self::NoTrail => w::EXIT_NO_TRAIL,
            Self::TrailNeedsBoth => w::EXIT_TRAIL_NEEDS_BOTH,
            Self::StopSide(Side::Buy) => w::STOP_BELOW,
            Self::StopSide(Side::Sell) => w::STOP_ABOVE,
            Self::TargetSide(Side::Buy) => w::TARGET_ABOVE,
            Self::TargetSide(Side::Sell) => w::TARGET_BELOW,
            Self::TrailTooWide => w::EXIT_TRAIL_TOO_WIDE,
        }
    }
}

impl Exits {
    /// Whether there is none.
    #[must_use]
    pub const fn is_none(&self) -> bool {
        self.stop.is_none()
            && self.target.is_none()
            && self.trail.is_none()
            && self.stop_gap.is_none()
    }

    /// Both a stop and a target.
    #[must_use]
    pub const fn both(&self) -> bool {
        self.stop.is_some() && self.target.is_some()
    }

    /// The same prices on the contract's `step`, when that is known.
    #[must_use]
    pub fn on_step(self, step: Option<Decimal>) -> Self {
        let on = |price: Option<Decimal>| {
            price.map(|price| {
                step.and_then(|step| {
                    round_to_tick(price, step, TickRounding::Nearest)
                        .ok()
                        .map(|on| on.max(step))
                })
                .unwrap_or(price)
            })
        };
        Self {
            stop: on(self.stop),
            target: on(self.target),
            trail: on(self.trail),
            stop_gap: on(self.stop_gap),
        }
    }

    /// Whether the broker takes them: `whole` when it takes an order with its
    /// stop and target in one.
    ///
    /// # Errors
    ///
    /// What it does not take.
    pub const fn taken(&self, whole: bool) -> Result<(), ExitProblem> {
        if self.trail.is_some() && !whole {
            return Err(ExitProblem::NoTrail);
        }
        if self.both() && !whole {
            return Err(ExitProblem::OneOnly);
        }
        if self.trail.is_some() && !self.both() {
            return Err(ExitProblem::TrailNeedsBoth);
        }
        Ok(())
    }

    /// Whether each lies on its own side of an order on `side` at `price`,
    /// by the engine's own rule.
    ///
    /// # Errors
    ///
    /// The one that does not.
    pub fn placed(&self, side: Side, price: Decimal) -> Result<(), ExitProblem> {
        let buy = side == Side::Buy;
        if self
            .stop
            .is_some_and(|stop| stop == price || (stop < price) != buy)
        {
            return Err(ExitProblem::StopSide(side));
        }
        if self
            .target
            .is_some_and(|target| target == price || (target > price) != buy)
        {
            return Err(ExitProblem::TargetSide(side));
        }
        if let (Some(stop), Some(trail)) = (self.stop, self.trail)
            && trail > (price - stop).abs().max(Decimal::ONE)
        {
            return Err(ExitProblem::TrailTooWide);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        text.parse().expect("decimal")
    }

    fn exits(stop: &str, target: &str, trail: &str) -> Exits {
        let read = |text: &str| (!text.is_empty()).then(|| d(text));
        Exits {
            stop: read(stop),
            target: read(target),
            trail: read(trail),
            stop_gap: None,
        }
    }

    #[test]
    fn a_broker_takes_one_and_only_some_take_both() {
        for one in [exits("90", "", ""), exits("", "120", "")] {
            assert_eq!(one.taken(false), Ok(()));
            assert_eq!(one.taken(true), Ok(()));
        }
        let both = exits("90", "120", "");
        assert_eq!(both.taken(false), Err(ExitProblem::OneOnly));
        assert_eq!(both.taken(true), Ok(()));
        assert_eq!(exits("90", "120", "2").taken(true), Ok(()));
        assert_eq!(
            exits("90", "120", "2").taken(false),
            Err(ExitProblem::NoTrail)
        );
        for alone in [exits("90", "", "2"), exits("", "", "2")] {
            assert_eq!(alone.taken(true), Err(ExitProblem::TrailNeedsBoth));
        }
    }

    #[test]
    fn a_stop_and_a_target_lie_on_their_own_sides() {
        let at = |exits: Exits, side| exits.placed(side, d("100"));
        assert_eq!(at(exits("90", "120", ""), Side::Buy), Ok(()));
        assert_eq!(at(exits("110", "80", ""), Side::Sell), Ok(()));
        for (stop, side) in [("100", Side::Buy), ("101", Side::Buy), ("99", Side::Sell)] {
            assert_eq!(
                at(exits(stop, "", ""), side),
                Err(ExitProblem::StopSide(side))
            );
        }
        for (target, side) in [("100", Side::Sell), ("99", Side::Buy), ("101", Side::Sell)] {
            assert_eq!(
                at(exits("", target, ""), side),
                Err(ExitProblem::TargetSide(side))
            );
        }
        // Steps up to the stop's own distance, and never less than a rupee.
        assert_eq!(at(exits("90", "120", "10"), Side::Buy), Ok(()));
        assert_eq!(
            at(exits("90", "120", "10.05"), Side::Buy),
            Err(ExitProblem::TrailTooWide)
        );
        assert_eq!(at(exits("99.5", "120", "1"), Side::Buy), Ok(()));
    }

    #[test]
    fn they_move_to_the_contracts_step() {
        assert_eq!(
            exits("90.02", "120.03", "0.01").on_step(Some(d("0.05"))),
            exits("90.00", "120.05", "0.05")
        );
        let typed = exits("90.02", "", "");
        assert_eq!(typed.on_step(None), typed);
    }
}
