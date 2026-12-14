//! The feed as a GPUI model: one timer advances it, every panel observes it.

use std::time::Duration;

use gpui_kit::*;

use crate::feed::Feed;

pub struct Market {
    pub feed: Feed,
    /// Ticks delivered since the window opened.
    pub ticks: u64,
}

impl Market {
    pub fn new(seed: u64, tick: Duration, cx: &mut Context<Self>) -> Self {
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
            feed: Feed::new(seed),
            ticks: 0,
        }
    }
}
