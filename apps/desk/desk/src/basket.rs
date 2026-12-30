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

    /// Changes the basket and tells every widget that watches it.
    pub fn change(&mut self, cx: &mut Context<'_, Self>, edit: impl FnOnce(&mut Basket)) {
        edit(&mut self.basket);
        cx.notify();
    }
}
