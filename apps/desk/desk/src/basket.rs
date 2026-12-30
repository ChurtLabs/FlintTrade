//! The basket as a GPUI model. The basket itself is plain data in the
//! desk's core ([`flinttrade_desk_core::basket`]), re-exported here.

use gpui_kit::*;

pub use flinttrade_desk_core::basket::*;

/// The basket as a GPUI model, which every options tool observes.
#[derive(Default)]
pub struct BasketStore {
    /// The basket.
    pub basket: Basket,
}

impl BasketStore {
    /// Adds `leg` and tells every widget that watches the basket.
    ///
    /// # Errors
    ///
    /// Why the basket did not take it.
    pub fn add(&mut self, leg: NewLeg, cx: &mut Context<'_, Self>) -> Result<u64, NotAdded> {
        let added = self.basket.add(leg);
        cx.notify();
        added
    }

    /// Adds every leg in `legs` that there is room for, and tells every
    /// widget that watches the basket.
    ///
    /// # Errors
    ///
    /// Why the last one that did not go in did not.
    pub fn add_all(&mut self, legs: &[NewLeg], cx: &mut Context<'_, Self>) -> Result<(), NotAdded> {
        let added = self.basket.add_all(legs);
        cx.notify();
        added
    }

    /// Changes the basket and tells every widget that watches it. A basket
    /// being placed holds still.
    pub fn change(&mut self, cx: &mut Context<'_, Self>, edit: impl FnOnce(&mut Basket)) {
        if !self.basket.placing() {
            edit(&mut self.basket);
        }
        cx.notify();
    }

    /// The basket is on its way: it holds still until [`Self::placed`].
    pub fn placing(&mut self, cx: &mut Context<'_, Self>) {
        self.basket.start_placing();
        cx.notify();
    }

    /// Placing is over: the legs that `went` leave the basket, and the rest
    /// stay in it, with `why` they were not sent.
    pub fn placed(&mut self, went: &[u64], why: Option<String>, cx: &mut Context<'_, Self>) {
        self.basket.placed(went, why);
        cx.notify();
    }
}
