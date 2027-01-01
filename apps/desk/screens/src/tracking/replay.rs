//! Replay on NSH: a past day's chart ([`candles`]) beside a page with its
//! clock, its account and its orders ([`page`]). Before a day is chosen
//! there is only the page. A press only asks the host, which keeps the day
//! and its account.

use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::candles::{self, CandleWidget};
use super::page::{self, Page};
use crate::chrome::token;
use crate::look::LOOK_TOKENS;

/// The narrowest widget with the page beside the chart; a narrower one has
/// it below.
const SIDE_BY_SIDE: f32 = 680.0;
/// The page's width beside the chart.
const PAGE_W: f32 = 340.0;

/// What Replay shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Replay {
    /// The day's chart, once one plays.
    #[serde(default)]
    pub chart: Option<CandleWidget>,
    /// The days to choose from, or the clock, the account and the orders.
    pub page: Page,
}

/// Replay as `replay` holds it, for the widget `key`.
pub(super) fn draw(key: String, replay: Memo<Replay>) -> AnyElement {
    let playing = computed(move || replay.with(|r| r.chart.is_some()));
    let chart = computed(move || replay.with(|r| r.chart.clone().unwrap_or_default()));
    let page = computed(move || replay.with(|r| r.page.clone()));
    let narrow = signal(false);
    view()
        .test_id("replay")
        .size_full()
        .on_layout(move |frame: &Bounds<Points>| {
            let now = frame.size.width < px(SIDE_BY_SIDE);
            if narrow.get_untracked() != now {
                narrow.set(now);
            }
        })
        .child(dynamic(move || {
            let (playing, narrow) = (playing.get(), narrow.get());
            if !playing {
                return page::draw(key.clone(), page);
            }
            let side = view()
                .border_color(move || token(LOOK_TOKENS.pane_line))
                .min_h_0()
                .when(narrow, |v| v.w_full().flex_1().border_t_1())
                .when(!narrow, |v| {
                    v.flex_none().w(px(PAGE_W)).h_full().border_l_1()
                })
                .child(page::draw(key.clone(), page));
            view()
                .size_full()
                .when(narrow, |v| v.flex_col())
                .when(!narrow, |v| v.flex_row())
                .child(
                    view()
                        .flex_1()
                        .min_w_0()
                        .min_h_0()
                        .child(candles::draw_widget(key.clone(), chart)),
                )
                .child(side)
                .into_element()
        }))
        .into_element()
}
