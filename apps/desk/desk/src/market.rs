//! The made-up market as a GPUI model: one timer advances it, every panel
//! observes it.

use std::time::Duration;

use gpui_kit::*;
use time::Date;

use crate::feed::Feed;

/// The made-up market.
pub struct Market {
    /// The market itself.
    pub feed: Feed,
    /// Ticks delivered since the window opened.
    pub ticks: u64,
}

impl Market {
    /// A market for `seed` that ticks every `tick`, with history from the
    /// weekday before `today`.
    pub fn new(seed: u64, today: Date, tick: Duration, cx: &mut Context<'_, Self>) -> Self {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(tick).await;
                let alive = this.update(cx, |m, cx| {
                    m.feed.step();
                    m.feed.reprice();
                    m.ticks += 1;
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            feed: Feed::new(seed, today),
            ticks: 0,
        }
    }
}
