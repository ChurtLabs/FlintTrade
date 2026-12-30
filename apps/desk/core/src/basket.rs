//! The basket: option and future legs gathered before they are placed
//! together, shared by the option chain, the basket, the payoff and the
//! strategy builder widgets.
//!
//! Its legs are all on one index or share, so that they have one payoff. A
//! leg is bought or sold, a call, a put or the future, at a strike, on an
//! expiry, in lots. Adding a contract already in the basket on the same
//! side adds its lots to that leg rather than listing it twice. The basket
//! is kept in memory for this run of the desk, as the design reference
//! keeps it for a visit; it is not saved.
//!
//! Placing the basket turns every leg into an order for
//! the desk's `order_gate::submit`, one order per leg; in Practice the gate
//! sends each to the engine's Practice account, an option at a limit just
//! past the best price. Only the expiry that trades now trades (the desk's options carry no
//! expiry of their own), so a basket with a leg on a later expiry, or a leg
//! that would carry more lots than one order may, is refused whole before
//! any leg is sent.

use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::options::payoff::LegKind;
use flinttrade_view::words::desk;

use crate::instrument::Instrument;
use crate::order_gate::{self, DeskOrder, Intent, Source};
pub use crate::order_gate::{MIN_LOTS, max_lots};
use crate::underlying::{Strike, Underlying, step_along};

/// The most legs a basket holds.
pub const MAX_LEGS: usize = 20;
/// One leg of the basket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BasketLeg {
    /// Its id in this basket.
    pub id: u64,
    /// The index or share it is written on.
    pub underlying: Underlying,
    /// Bought or sold.
    pub side: Side,
    /// Call, put or the future.
    pub kind: LegKind,
    /// The strike. A future's leg keeps the strike it had as an
    /// option, so that turning it back into one keeps it; the future itself
    /// has none.
    pub strike: Strike,
    /// The expiry cut-off.
    pub expiry: IstDateTime,
    /// Lots, before the basket's multiplier.
    pub lots: u32,
}

impl BasketLeg {
    /// The instrument this leg trades.
    #[must_use]
    pub const fn instrument(&self) -> Instrument {
        match self.kind.option_kind() {
            Some(kind) => Instrument::option(self.underlying, kind, self.strike),
            None => Instrument::future(self.underlying),
        }
    }

    /// Whether `other` is the same contract on the same side. There is
    /// one future, whatever strike and expiry its leg carries.
    fn twin(&self, other: &Self) -> bool {
        self.side == other.side
            && self.kind == other.kind
            && (self.kind == LegKind::Future
                || (self.strike == other.strike && self.expiry == other.expiry))
    }
}

/// A leg to add: everything but its id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NewLeg {
    /// The index or share it is written on.
    pub underlying: Underlying,
    /// Bought or sold.
    pub side: Side,
    /// Call, put or the future.
    pub kind: LegKind,
    /// The strike; ignored for the future.
    pub strike: Strike,
    /// The expiry cut-off.
    pub expiry: IstDateTime,
    /// Lots.
    pub lots: u32,
}

/// Why a leg did not go in the basket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotAdded {
    /// It holds [`MAX_LEGS`] already.
    Full,
    /// Its legs are on another index or share.
    OtherUnderlying,
}

impl NotAdded {
    /// The reason in words.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Full => desk::BASKET_FULL,
            Self::OtherUnderlying => desk::BASKET_OTHER_UNDERLYING,
        }
    }
}

/// Why the basket was not placed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BasketRefusal {
    /// There is nothing in it.
    Empty,
    /// A leg is on an expiry the desk does not trade.
    LaterExpiry,
    /// A leg's lots times the multiplier are more than one order may carry.
    TooManyLots,
}

impl BasketRefusal {
    /// The refusal in words.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Empty => desk::BASKET_EMPTY_REFUSED,
            Self::LaterExpiry => desk::BASKET_LATER_EXPIRY,
            Self::TooManyLots => desk::BASKET_TOO_MANY_LOTS,
        }
    }
}

/// The legs, the multiplier and the note.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Basket {
    legs: Vec<BasketLeg>,
    next_id: u64,
    multiplier: u32,
    note: String,
}

impl Default for Basket {
    fn default() -> Self {
        Self {
            legs: Vec::new(),
            next_id: 1,
            multiplier: 1,
            note: String::new(),
        }
    }
}

impl Basket {
    /// The legs, in the order they were added.
    #[must_use]
    pub fn legs(&self) -> &[BasketLeg] {
        &self.legs
    }

    /// What its legs are written on: NIFTY while it is empty.
    #[must_use]
    pub fn underlying(&self) -> Underlying {
        self.legs
            .first()
            .map_or(Underlying::NIFTY, |leg| leg.underlying)
    }

    /// Every leg's lots are taken this many times.
    #[must_use]
    pub const fn multiplier(&self) -> u32 {
        self.multiplier
    }

    /// Why the user places the basket, as typed; every leg's order carries
    /// it.
    #[must_use]
    pub fn note(&self) -> &str {
        &self.note
    }

    /// The note as typed.
    pub fn set_note(&mut self, text: &str) {
        self.note = order_gate::read_note(text);
    }

    /// Whether there is nothing in it.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.legs.is_empty()
    }

    /// Adds a leg, or its lots to the same contract on the same side.
    /// Returns the leg's id.
    ///
    /// # Errors
    ///
    /// Why it did not go in: the basket is full, or on something else.
    pub fn add(&mut self, new: NewLeg) -> Result<u64, NotAdded> {
        if !self.is_empty() && self.underlying() != new.underlying {
            return Err(NotAdded::OtherUnderlying);
        }
        let leg = BasketLeg {
            id: self.next_id,
            underlying: new.underlying,
            side: new.side,
            kind: new.kind,
            strike: new.strike,
            expiry: new.expiry,
            lots: order_gate::clamp_lots(i64::from(new.lots)),
        };
        if let Some(twin) = self.legs.iter_mut().find(|l| l.twin(&leg)) {
            twin.lots = order_gate::clamp_lots(i64::from(twin.lots) + i64::from(leg.lots));
            return Ok(twin.id);
        }
        if self.legs.len() >= MAX_LEGS {
            return Err(NotAdded::Full);
        }
        self.legs.push(leg);
        self.next_id += 1;
        Ok(leg.id)
    }

    /// Adds every leg in `legs` that there is room for.
    ///
    /// # Errors
    ///
    /// Why the last one that did not go in did not.
    pub fn add_all(&mut self, legs: &[NewLeg]) -> Result<(), NotAdded> {
        let mut all = Ok(());
        for &leg in legs {
            if let Err(why) = self.add(leg) {
                all = Err(why);
            }
        }
        all
    }

    fn edit(&mut self, id: u64, change: impl FnOnce(&mut BasketLeg)) {
        if let Some(leg) = self.legs.iter_mut().find(|l| l.id == id) {
            change(leg);
        }
    }

    /// Takes a leg out. The note goes with the last one: the next basket is
    /// another trade.
    pub fn remove(&mut self, id: u64) {
        self.legs.retain(|l| l.id != id);
        if self.legs.is_empty() {
            self.note.clear();
        }
    }

    /// Empties the basket and its note, and puts the multiplier back to 1.
    pub fn clear(&mut self) {
        self.legs.clear();
        self.multiplier = 1;
        self.note.clear();
    }

    /// Buy becomes sell, sell becomes buy.
    pub fn flip_side(&mut self, id: u64) {
        self.edit(id, |l| l.side = l.side.opposite());
    }

    /// A call becomes a put, a put the future and the future a call again,
    /// at the strike the leg had.
    pub fn next_kind(&mut self, id: u64) {
        self.edit(id, |l| {
            l.kind = match l.kind {
                LegKind::Call => LegKind::Put,
                LegKind::Put => LegKind::Future,
                LegKind::Future => LegKind::Call,
            };
        });
    }

    /// Moves an option leg's strike `steps` places up (or down) the
    /// `listed` strikes.
    pub fn step_strike(&mut self, id: u64, steps: i64, listed: &[Strike]) {
        self.edit(id, |l| {
            if l.kind != LegKind::Future {
                l.strike = step_along(listed, l.strike, steps);
            }
        });
    }

    /// Adds `delta` lots to a leg, held to 1 to
    /// [`max_lots`].
    pub fn add_lots(&mut self, id: u64, delta: i64) {
        self.edit(id, |l| {
            l.lots = order_gate::clamp_lots(i64::from(l.lots) + delta);
        });
    }

    /// Moves a leg to `expiry`.
    pub fn set_expiry(&mut self, id: u64, expiry: IstDateTime) {
        self.edit(id, |l| l.expiry = expiry);
    }

    /// Adds `delta` to the multiplier, held to 1 to [`max_lots`].
    pub fn add_multiplier(&mut self, delta: i64) {
        let next = (i64::from(self.multiplier) + delta).clamp(1, i64::from(max_lots()));
        self.multiplier = u32::try_from(next).unwrap_or(1);
    }

    /// A leg's lots with the multiplier: what its order carries.
    #[must_use]
    pub const fn order_lots(&self, leg: &BasketLeg) -> u32 {
        leg.lots.saturating_mul(self.multiplier)
    }

    /// The orders that place the basket, one per leg, when `tradable` is the
    /// expiry that trades now. The legs bought go first, then the legs sold,
    /// each in the order they were added, so a hedge is sent before the leg
    /// it covers. The whole basket is refused
    /// when a leg is on another expiry or would carry more lots than one
    /// order may.
    ///
    /// # Errors
    ///
    /// The [`BasketRefusal`] that says why nothing is sent.
    pub fn orders(&self, tradable: IstDateTime) -> Result<Vec<DeskOrder>, BasketRefusal> {
        if self.legs.is_empty() {
            return Err(BasketRefusal::Empty);
        }
        // The future trades at whatever expiry it rolls to; options only on
        // the one that trades now.
        if self
            .legs
            .iter()
            .any(|l| l.kind != LegKind::Future && l.expiry != tradable)
        {
            return Err(BasketRefusal::LaterExpiry);
        }
        if self
            .legs
            .iter()
            .any(|l| !(MIN_LOTS..=max_lots()).contains(&self.order_lots(l)))
        {
            return Err(BasketRefusal::TooManyLots);
        }
        let side = |side| self.legs.iter().filter(move |l| l.side == side);
        Ok(side(Side::Buy)
            .chain(side(Side::Sell))
            .map(|l| {
                DeskOrder::new(
                    Intent::Trade {
                        instrument: l.instrument(),
                        side: l.side,
                        lots: self.order_lots(l),
                    },
                    Source::Button,
                )
                .with_note(&self.note)
                .at_market(true)
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::{Date, Month, Time};

    fn expiry(day: u8) -> IstDateTime {
        IstDateTime::new(
            Date::from_calendar_date(2026, Month::December, day).expect("date"),
            Time::from_hms(15, 30, 0).expect("time"),
        )
    }

    fn at(strike: u32) -> Strike {
        Strike::rupees(strike)
    }

    fn call(side: Side, strike: u32, lots: u32) -> NewLeg {
        NewLeg {
            underlying: Underlying::NIFTY,
            side,
            kind: LegKind::Call,
            strike: at(strike),
            expiry: expiry(15),
            lots,
        }
    }

    #[::core::prelude::v1::test]
    fn every_leg_carries_the_baskets_note_and_clearing_drops_it() {
        let mut b = Basket::default();
        b.add(call(Side::Sell, 24_000, 1)).expect("added");
        b.add(call(Side::Buy, 24_200, 1)).expect("added");
        b.set_note("Credit spread: range day expected.");
        let orders = b.orders(expiry(15)).expect("orders");
        assert_eq!(orders.len(), 2);
        for order in &orders {
            assert_eq!(order.note, "Credit spread: range day expected.");
        }
        b.clear();
        assert_eq!(b.note(), "");
        // Taking the last leg out empties the basket too.
        let id = b.add(call(Side::Buy, 24_000, 1)).expect("added");
        let other = b.add(call(Side::Buy, 24_050, 1)).expect("added");
        b.set_note("Breakout.");
        b.remove(other);
        assert_eq!(b.note(), "Breakout.");
        b.remove(id);
        assert_eq!(b.note(), "", "the next basket is another trade");
    }

    #[::core::prelude::v1::test]
    fn the_same_contract_on_the_same_side_adds_lots() {
        let mut b = Basket::default();
        let a = b.add(call(Side::Buy, 24_000, 1)).expect("added");
        assert_eq!(b.add(call(Side::Buy, 24_000, 2)), Ok(a));
        assert_eq!(b.legs().len(), 1);
        assert_eq!(b.legs()[0].lots, 3);
        // The other side, strike, kind or expiry is a leg of its own.
        b.add(call(Side::Sell, 24_000, 1)).expect("added");
        b.add(call(Side::Buy, 24_050, 1)).expect("added");
        b.add(NewLeg {
            kind: LegKind::Put,
            ..call(Side::Buy, 24_000, 1)
        })
        .expect("added");
        b.add(NewLeg {
            expiry: expiry(18),
            ..call(Side::Buy, 24_000, 1)
        })
        .expect("added");
        assert_eq!(b.legs().len(), 5);
        // Lots stay within the limits.
        b.add(call(Side::Buy, 24_000, 600)).expect("added");
        assert_eq!(b.legs()[0].lots, max_lots());
        // There is one future, whatever strike or expiry its leg carries.
        let f = b
            .add(NewLeg {
                kind: LegKind::Future,
                ..call(Side::Buy, 24_000, 1)
            })
            .expect("future");
        let future = b.legs().iter().find(|l| l.id == f).expect("leg");
        assert_eq!(future.instrument(), Instrument::NIFTY_FUT);
        let twin = b.add(NewLeg {
            kind: LegKind::Future,
            expiry: expiry(18),
            ..call(Side::Buy, 23_500, 2)
        });
        assert_eq!(twin, Ok(f));
        assert_eq!(
            b.legs()
                .iter()
                .filter(|l| l.kind == LegKind::Future)
                .count(),
            1
        );
    }

    #[::core::prelude::v1::test]
    fn legs_can_be_edited_in_place() {
        let mut b = Basket::default();
        let id = b.add(call(Side::Buy, 24_000, 2)).expect("added");
        b.flip_side(id);
        b.next_kind(id);
        let listed: Vec<Strike> = (0..5).map(|i| at(23_900 + 50 * i)).collect();
        b.step_strike(id, 2, &listed);
        b.add_lots(id, -1);
        b.set_expiry(id, expiry(18));
        let leg = b.legs()[0];
        assert_eq!(
            (leg.side, leg.kind, leg.strike, leg.lots, leg.expiry),
            (Side::Sell, LegKind::Put, at(24_100), 1, expiry(18))
        );
        assert_eq!(leg.instrument(), Instrument::nifty_put(24_100));
        // Lots never drop below 1; strikes never leave the listed ones.
        b.add_lots(id, -5);
        b.step_strike(id, -10_000, &listed);
        assert_eq!((b.legs()[0].lots, b.legs()[0].strike), (1, at(23_900)));
        // A put becomes the future, which has no strike to move, and the
        // future a call again at the strike the leg had.
        let f = b
            .add(NewLeg {
                kind: LegKind::Put,
                ..call(Side::Buy, 24_000, 1)
            })
            .expect("put");
        b.next_kind(f);
        b.step_strike(f, 3, &listed);
        let future = b.legs()[1];
        assert_eq!(
            (future.kind, future.instrument()),
            (LegKind::Future, Instrument::NIFTY_FUT)
        );
        b.next_kind(f);
        assert_eq!(
            (b.legs()[1].kind, b.legs()[1].strike),
            (LegKind::Call, at(24_000))
        );
        // An id that is not there changes nothing.
        let before = b.clone();
        b.flip_side(999);
        b.remove(999);
        assert_eq!(b, before);
        b.remove(id);
        assert_eq!(b.legs().len(), 1);
        b.add_multiplier(3);
        b.clear();
        assert!(b.is_empty() && b.multiplier() == 1);
    }

    #[::core::prelude::v1::test]
    fn a_basket_is_on_one_index_or_share() {
        let itc = Underlying::new("ITC").expect("share");
        let half = Strike::new("402.5".parse().expect("price")).expect("strike");
        let leg = NewLeg {
            underlying: itc,
            strike: half,
            ..call(Side::Sell, 0, 1)
        };
        let mut b = Basket::default();
        assert_eq!(b.underlying(), Underlying::NIFTY);
        let id = b.add(leg).expect("added");
        assert_eq!(b.underlying(), itc);
        assert_eq!(
            b.legs()[0].instrument(),
            Instrument::option(itc, flinttrade_core::codes::OptionKind::Call, half)
        );
        assert_eq!(
            b.add(call(Side::Buy, 24_000, 1)),
            Err(NotAdded::OtherUnderlying)
        );
        assert_eq!(b.legs().len(), 1);
        b.next_kind(id);
        b.next_kind(id);
        assert_eq!(b.legs()[0].instrument(), Instrument::future(itc));
        // Empty again, it takes any.
        b.clear();
        assert!(b.add(call(Side::Buy, 24_000, 1)).is_ok());
    }

    #[::core::prelude::v1::test]
    fn the_multiplier_is_held_to_its_bounds() {
        let mut b = Basket::default();
        b.add_multiplier(-3);
        assert_eq!(b.multiplier(), 1);
        b.add_multiplier(4);
        assert_eq!(b.multiplier(), 5);
        b.add_multiplier(1_000);
        assert_eq!(b.multiplier(), max_lots());
    }

    #[::core::prelude::v1::test]
    fn a_full_basket_takes_no_new_leg() {
        let mut b = Basket::default();
        let legs: Vec<NewLeg> = (0..30)
            .map(|i| call(Side::Buy, 23_000 + 50 * i, 1))
            .collect();
        assert_eq!(b.add_all(&legs), Err(NotAdded::Full));
        assert_eq!(b.legs().len(), MAX_LEGS);
        // A twin still adds its lots.
        assert!(b.add(call(Side::Buy, 23_000, 1)).is_ok());
        assert_eq!(b.legs()[0].lots, 2);
    }

    #[::core::prelude::v1::test]
    fn placing_sends_one_order_per_leg_or_refuses_the_whole_basket() {
        let now = expiry(15);
        let mut b = Basket::default();
        assert_eq!(b.orders(now), Err(BasketRefusal::Empty));
        b.add(call(Side::Sell, 24_000, 2)).expect("added");
        b.add(NewLeg {
            kind: LegKind::Put,
            ..call(Side::Sell, 24_000, 1)
        })
        .expect("added");
        b.add(NewLeg {
            kind: LegKind::Future,
            expiry: expiry(18),
            ..call(Side::Buy, 0, 1)
        })
        .expect("added");
        b.add_multiplier(1);
        let orders = b.orders(now).expect("orders");
        let intents: Vec<Intent> = orders.iter().map(|o| o.intent).collect();
        assert_eq!(
            intents,
            vec![
                // Bought first, though it was added last.
                Intent::Trade {
                    instrument: Instrument::NIFTY_FUT,
                    side: Side::Buy,
                    lots: 2
                },
                Intent::Trade {
                    instrument: Instrument::nifty_call(24_000),
                    side: Side::Sell,
                    lots: 4
                },
                Intent::Trade {
                    instrument: Instrument::nifty_put(24_000),
                    side: Side::Sell,
                    lots: 2
                },
            ]
        );
        // Every order is a button order, at the market.
        assert!(
            orders
                .iter()
                .all(|o| o.source == Source::Button && o.at_market)
        );
        // A leg on a later expiry refuses the whole basket.
        let mut later = b.clone();
        later
            .add(NewLeg {
                expiry: expiry(18),
                ..call(Side::Buy, 24_200, 1)
            })
            .expect("added");
        assert_eq!(later.orders(now), Err(BasketRefusal::LaterExpiry));
        // So do lots past one order's limit after the multiplier.
        b.add_multiplier(max_lots().into());
        b.add_lots(b.legs()[0].id, 4);
        assert_eq!(b.orders(now), Err(BasketRefusal::TooManyLots));
        for refusal in [
            BasketRefusal::Empty,
            BasketRefusal::LaterExpiry,
            BasketRefusal::TooManyLots,
        ] {
            assert!(refusal.words().ends_with('.'));
        }
    }
}
