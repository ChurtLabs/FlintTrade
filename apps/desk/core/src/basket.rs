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
//! past the best price. The legs sold wait until every leg bought has
//! filled ([`sells_wait`]; in Live the broker's orders are looked at until
//! then, [`look_again`]), and a leg not sent stays in the basket until the
//! person places it again. A leg may be on any expiry the
//! engine lists: a basket with one on an expiry that does not trade here, or
//! that would carry more lots than one order may, is refused whole before
//! any leg is sent.

use std::time::Duration;

use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::options::payoff::LegKind;
use flinttrade_view::words::desk;

use crate::engine::client::LiveBook;
use crate::instrument::Instrument;
use crate::live_sheet;
use crate::order_gate::{self, DeskOrder, Intent, Outcome, Source};
pub use crate::order_gate::{MIN_LOTS, max_lots};
use crate::underlying::{Strike, Underlying, step_along};

/// One leg's order, and the leg it is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegOrder {
    /// The leg's id in the basket.
    pub leg: u64,
    /// Its order.
    pub order: DeskOrder,
}

/// Whether a leg's order is with the engine, or may be, so that sending the
/// leg again would trade it twice.
#[must_use]
pub const fn went(outcome: &Outcome) -> bool {
    !matches!(outcome, Outcome::Refused(_) | Outcome::EngineRefused(_))
}

/// Why the legs to sell wait, given what became of each leg bought: the
/// first that has not filled, by name. `None` when they all have, or none
/// was to be bought, and the legs to sell may go.
#[must_use]
pub fn sells_wait<'a>(bought: impl IntoIterator<Item = (&'a str, &'a Outcome)>) -> Option<String> {
    bought.into_iter().find_map(|(symbol, outcome)| {
        let why = match outcome {
            Outcome::Filled { .. } => return None,
            Outcome::Resting { .. } | Outcome::Accepted { .. } | Outcome::Sent => desk::HEDGE_OPEN,
            Outcome::Refused(_) | Outcome::EngineRefused(_) => desk::HEDGE_REFUSED,
            Outcome::Unknown => desk::HEDGE_UNKNOWN,
        };
        Some(format!("{symbol}: {why}"))
    })
}

/// How long, in Live, the legs to sell wait for the legs bought to fill.
pub const HEDGE_WAIT: Duration = Duration::from_secs(30);
/// How often the broker's orders are looked at in that time.
pub const HEDGE_LOOK: Duration = Duration::from_secs(2);

/// Brings what became of the legs `bought` up to date with the Live account
/// `book`, as a broker only says that it took an order. Whether another look
/// can still let the legs to sell go: each may yet fill, and not all have.
#[must_use]
pub fn look_again<'a>(
    bought: impl IntoIterator<Item = &'a mut Outcome>,
    book: Option<&LiveBook>,
) -> bool {
    let (mut waiting, mut lost) = (false, false);
    for outcome in bought {
        if let Some(book) = book {
            *outcome = live_sheet::since(outcome.clone(), book);
        }
        match outcome {
            Outcome::Filled { .. } => {}
            Outcome::Accepted { .. } => waiting = true,
            _ => lost = true,
        }
    }
    waiting && !lost
}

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
    /// The instrument this leg trades while options expire next at
    /// `nearest`.
    #[must_use]
    pub fn instrument(&self, nearest: IstDateTime) -> Instrument {
        let later = Some(self.expiry.date()).filter(|day| *day != nearest.date());
        match self.kind.option_kind() {
            Some(kind) => Instrument::option_on(self.underlying, kind, self.strike, later),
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
    /// It is being placed, so it holds still.
    Placing,
}

impl NotAdded {
    /// The reason in words.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Full => desk::BASKET_FULL,
            Self::OtherUnderlying => desk::BASKET_OTHER_UNDERLYING,
            Self::Placing => desk::PLACING_BASKET,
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
    placing: bool,
    held: Option<String>,
}

impl Default for Basket {
    fn default() -> Self {
        Self {
            legs: Vec::new(),
            next_id: 1,
            multiplier: 1,
            note: String::new(),
            placing: false,
            held: None,
        }
    }
}

impl Basket {
    /// Whether it is being placed: its legs are on their way, and those to
    /// sell wait for the ones bought.
    #[must_use]
    pub const fn placing(&self) -> bool {
        self.placing
    }

    /// Why the legs still in it were not sent, until it is placed again or
    /// emptied.
    #[must_use]
    pub fn held(&self) -> Option<&str> {
        self.held.as_deref()
    }

    /// Starts placing it.
    pub fn start_placing(&mut self) {
        self.placing = true;
        self.held = None;
    }

    /// Ends placing it: the legs that `went` leave it, and the rest stay,
    /// with `why`. The basket is emptied with the last.
    pub fn placed(&mut self, went: &[u64], why: Option<String>) {
        self.placing = false;
        self.held = why;
        self.legs.retain(|l| !went.contains(&l.id));
        if self.legs.is_empty() {
            self.clear();
        }
    }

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
    /// Why it did not go in: the basket is full, on something else, or on
    /// its way.
    pub fn add(&mut self, new: NewLeg) -> Result<u64, NotAdded> {
        if self.placing {
            return Err(NotAdded::Placing);
        }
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
            self.held = None;
        }
    }

    /// Empties the basket and its note, and puts the multiplier back to 1.
    pub fn clear(&mut self) {
        self.legs.clear();
        self.multiplier = 1;
        self.note.clear();
        self.held = None;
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

    /// The orders that place the basket, one per leg, when options trade on
    /// the `tradable` expiries, nearest first. The legs bought go first, then the legs sold,
    /// each in the order they were added, so a hedge is sent before the leg
    /// it covers. The whole basket is refused
    /// when a leg is on any other expiry or would carry more lots than one
    /// order may.
    ///
    /// # Errors
    ///
    /// The [`BasketRefusal`] that says why nothing is sent.
    pub fn orders(&self, tradable: &[IstDateTime]) -> Result<Vec<LegOrder>, BasketRefusal> {
        if self.legs.is_empty() {
            return Err(BasketRefusal::Empty);
        }
        // The future trades at whatever expiry it rolls to.
        if self
            .legs
            .iter()
            .any(|l| l.kind != LegKind::Future && !tradable.contains(&l.expiry))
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
        // With none, no option got this far.
        let nearest = tradable.first().copied();
        let side = |side| self.legs.iter().filter(move |l| l.side == side);
        Ok(side(Side::Buy)
            .chain(side(Side::Sell))
            .map(|l| LegOrder {
                leg: l.id,
                order: DeskOrder::new(
                    Intent::Trade {
                        instrument: l.instrument(nearest.unwrap_or(l.expiry)),
                        side: l.side,
                        lots: self.order_lots(l),
                    },
                    Source::Basket,
                )
                .with_note(&self.note)
                .at_market(true),
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live_sheet::tests_book;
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
        let orders = b.orders(&[expiry(15)]).expect("orders");
        assert_eq!(orders.len(), 2);
        for order in &orders {
            assert_eq!(order.order.note, "Credit spread: range day expected.");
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
        assert_eq!(future.instrument(future.expiry), Instrument::NIFTY_FUT);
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
        assert_eq!(leg.instrument(leg.expiry), Instrument::nifty_put(24_100));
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
            (future.kind, future.instrument(future.expiry)),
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
            b.legs()[0].instrument(b.legs()[0].expiry),
            Instrument::option(itc, flinttrade_core::codes::OptionKind::Call, half)
        );
        assert_eq!(
            b.add(call(Side::Buy, 24_000, 1)),
            Err(NotAdded::OtherUnderlying)
        );
        assert_eq!(b.legs().len(), 1);
        b.next_kind(id);
        b.next_kind(id);
        assert_eq!(
            b.legs()[0].instrument(b.legs()[0].expiry),
            Instrument::future(itc)
        );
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
        assert_eq!(b.orders(&[now]), Err(BasketRefusal::Empty));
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
        let orders = b.orders(&[now]).expect("orders");
        let intents: Vec<Intent> = orders.iter().map(|o| o.order.intent).collect();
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
                .all(|o| o.order.source == Source::Basket && o.order.at_market)
        );
        // A leg on an expiry that does not trade refuses the whole basket.
        let mut later = b.clone();
        later
            .add(NewLeg {
                expiry: expiry(18),
                ..call(Side::Buy, 24_200, 1)
            })
            .expect("added");
        assert_eq!(later.orders(&[now]), Err(BasketRefusal::LaterExpiry));
        // Where that expiry trades too, its leg names it.
        let orders = later.orders(&[now, expiry(18)]).expect("orders");
        let named: Vec<String> = orders
            .iter()
            .map(|o| {
                let Intent::Trade { instrument, .. } = o.order.intent;
                instrument.short()
            })
            .collect();
        assert_eq!(named, ["FUT", "18 Dec 24,200 CE", "24,000 CE", "24,000 PE"]);
        // So do lots past one order's limit after the multiplier.
        b.add_multiplier(max_lots().into());
        b.add_lots(b.legs()[0].id, 4);
        assert_eq!(b.orders(&[now]), Err(BasketRefusal::TooManyLots));
        for refusal in [
            BasketRefusal::Empty,
            BasketRefusal::LaterExpiry,
            BasketRefusal::TooManyLots,
        ] {
            assert!(refusal.words().ends_with('.'));
        }
    }

    #[::core::prelude::v1::test]
    fn legs_to_sell_wait_until_every_leg_bought_has_filled() {
        let filled = Outcome::Filled {
            order_id: "1".to_owned(),
            warning: String::new(),
        };
        let resting = Outcome::Resting {
            order_id: "2".to_owned(),
            warning: String::new(),
        };
        let refused = Outcome::EngineRefused("No room.".to_owned());
        assert_eq!(sells_wait([]), None, "nothing to buy first");
        assert_eq!(sells_wait([("A", &filled), ("B", &filled)]), None);
        for (outcome, why) in [
            (&resting, desk::HEDGE_OPEN),
            (&refused, desk::HEDGE_REFUSED),
            (&Outcome::Unknown, desk::HEDGE_UNKNOWN),
        ] {
            assert_eq!(
                sells_wait([("A", &filled), ("B", outcome)]),
                Some(format!("B: {why}"))
            );
        }
        // A leg that went, or may have, is never sent twice.
        assert!(went(&filled) && went(&resting) && went(&Outcome::Unknown));
        assert!(!went(&refused));
        assert!(!went(&Outcome::Refused(order_gate::Refusal::NoMode)));
    }

    /// A Live account with the orders `rows`: id, status and filled of 75.
    fn book(rows: &[(&str, &str, &str)]) -> LiveBook {
        let order = |(id, status, filled): &(&str, &str, &str)| {
            tests_book::order(id, "2026-12-29 09:20:00", (*status).into(), filled)
        };
        tests_book::book(rows.iter().map(order).collect())
    }

    #[::core::prelude::v1::test]
    fn in_live_the_legs_bought_are_looked_up_until_each_fills_or_one_cannot() {
        let taken = |id: &str| Outcome::Accepted {
            order_id: id.to_owned(),
            warning: String::new(),
        };
        let mut bought = [taken("A"), taken("B")];
        assert!(look_again(bought.iter_mut(), None), "nothing read yet");
        let half = book(&[("A", "COMPLETE", "75"), ("B", "OPEN", "25")]);
        assert!(look_again(bought.iter_mut(), Some(&half)));
        assert!(sells_wait([("A", &bought[0]), ("B", &bought[1])]).is_some());
        let all = book(&[("A", "COMPLETE", "75"), ("B", "COMPLETE", "75")]);
        assert!(!look_again(bought.iter_mut(), Some(&all)));
        assert_eq!(sells_wait([("A", &bought[0]), ("B", &bought[1])]), None);
        // One refused ends the wait: what it was to cover will not be sold.
        let mut bought = [taken("A"), taken("B")];
        let no = book(&[("A", "REJECTED", "0"), ("B", "OPEN", "0")]);
        assert!(!look_again(bought.iter_mut(), Some(&no)));
        assert!(
            sells_wait([("A", &bought[0]), ("B", &bought[1])])
                .is_some_and(|why| why.ends_with(desk::HEDGE_REFUSED))
        );
        // So does one nobody can tell about, and Practice never waits.
        assert!(!look_again([Outcome::Unknown, taken("B")].iter_mut(), None));
        let resting = Outcome::Resting {
            order_id: "P".to_owned(),
            warning: String::new(),
        };
        assert!(!look_again([resting].iter_mut(), None));
    }

    #[::core::prelude::v1::test]
    fn a_basket_on_its_way_takes_no_leg_and_keeps_what_was_not_sent() {
        let mut b = Basket::default();
        let sold = b.add(call(Side::Sell, 24_000, 1)).expect("added");
        let bought = b.add(call(Side::Buy, 24_200, 1)).expect("added");
        b.add_multiplier(1);
        b.set_note("Range day.");
        b.start_placing();
        assert_eq!(
            b.add(call(Side::Sell, 24_000, 1)),
            Err(NotAdded::Placing),
            "it would sell more than its hedge covers"
        );
        b.placed(&[bought], Some("Not filled.".to_owned()));
        assert_eq!(b.held(), Some("Not filled."));
        assert_eq!(b.legs().iter().map(|l| l.id).collect::<Vec<_>>(), [sold]);
        assert_eq!((b.multiplier(), b.note()), (2, "Range day."));
        b.start_placing();
        assert_eq!(b.held(), None, "it is tried again");
        b.placed(&[sold], None);
        assert_eq!((b.is_empty(), b.multiplier(), b.note()), (true, 1, ""));
    }

    #[::core::prelude::v1::test]
    fn a_restart_sends_no_leg_that_was_waiting() {
        // The basket is in memory only: closing the desk while the bought
        // legs fill drops the ones to sell, and a new run has nothing to
        // place until the person fills the basket again.
        let b = Basket::default();
        assert!(b.is_empty() && b.held().is_none());
        for source in [
            include_str!("basket.rs"),
            include_str!("../../desk/src/basket.rs"),
            include_str!("../../desk/src/panels/basket.rs"),
        ] {
            for kept in [concat!("Serial", "ize"), concat!("std::", "fs")] {
                assert!(!source.contains(kept), "{kept}");
            }
        }
    }
}
