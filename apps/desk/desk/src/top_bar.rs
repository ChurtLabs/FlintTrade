//! The top bar: the app's name, the Mode chip (always Demo here), the Live
//! lock, whether the market is open, the feed and the IST clock, with the
//! View menu for the theme and the text size. With a PIN it has a Lock
//! button (also in the View menu); without one it says the desk is not
//! locked by a PIN.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::session::{Calendar, Instrument, Venue, is_market_open};
use flinttrade_ui::{colour, widgets::Chip};
use flinttrade_view::{
    model::{Feed, TopBar},
    theme::{TextSize, ThemeId},
    words::{self, desk},
};
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
};
use gpui_kit::{prelude::FluentBuilder as _, *};

use crate::{
    demo::MODE,
    lock::{DeskLock, LockDesk},
    look::Appearance,
};

/// The Live lock stays shut: this desk cannot place a Live order.
const LIVE_OPEN: bool = false;

/// The wall-clock moment now, in IST.
#[must_use]
pub fn now() -> IstDateTime {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    IstDateTime::from_unix_millis(millis)
        .unwrap_or_else(|| IstDateTime::from_offset(time::OffsetDateTime::UNIX_EPOCH))
}

/// The top bar's words at `at`: Demo, simulated prices, and whether NSE
/// futures and options are open then.
#[must_use]
pub fn model(at: IstDateTime) -> TopBar {
    let open = is_market_open(&Calendar::default(), Venue::Nfo, at, &Instrument::SEGMENT);
    TopBar::new(MODE, LIVE_OPEN, open, Feed::Simulated, at)
}

/// The top bar.
pub struct TopBarView {
    appearance: Entity<Appearance>,
    desk_lock: Entity<DeskLock>,
    _clock: Task<()>,
    _lock: Subscription,
}

impl TopBarView {
    /// A top bar that repaints every second for the clock.
    pub fn new(
        appearance: Entity<Appearance>,
        desk_lock: Entity<DeskLock>,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let clock = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(1000))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        let on_lock = cx.observe(&desk_lock, |_, _, cx| cx.notify());
        Self {
            appearance,
            desk_lock,
            _clock: clock,
            _lock: on_lock,
        }
    }
}

impl Render for TopBarView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let bar = model(now());
        let appearance = *self.appearance.read(cx);
        let page = colour::background(appearance.palette().page);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let handle = self.appearance.clone();
        let has_pin = self.desk_lock.read(cx).has_pin();
        let desk_lock = self.desk_lock.clone();
        let menu_lock = self.desk_lock.clone();
        let quiet = |text: String| div().text_xs().text_color(muted).child(text);

        h_flex()
            .id("top-bar")
            .flex_none()
            .w_full()
            .h(px(32. * appearance.text_scale()))
            .px_3()
            .gap_3()
            .items_center()
            .bg(page)
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.foreground)
                    .child(desk::APP_NAME),
            )
            .child(
                Chip::new(
                    "mode-chip",
                    bar.mode,
                    theme.warning,
                    theme.warning_foreground,
                )
                .tooltip(bar.mode_detail),
            )
            .child(quiet(bar.live_lock))
            .child(quiet(bar.market))
            .child(quiet(bar.feed))
            .when(!has_pin, |this| {
                this.child(quiet(desk::NOT_PIN_LOCKED.into()))
            })
            .child(div().flex_1())
            .child(
                div()
                    .text_sm()
                    .text_color(theme.foreground)
                    .child(bar.clock),
            )
            .when(has_pin, |this| {
                this.child(
                    Button::new("lock")
                        .label(desk::LOCK)
                        .xsmall()
                        .ghost()
                        .tooltip(desk::LOCK_DETAIL)
                        .on_click(move |_, _, cx| desk_lock.update(cx, |l, cx| l.lock(cx))),
                )
            })
            .child(
                Button::new("view-menu")
                    .label(desk::VIEW_MENU)
                    .xsmall()
                    .ghost()
                    .dropdown_menu(move |menu, _, cx| {
                        let current = *handle.read(cx);
                        let mut menu = menu.label(desk::THEME);
                        for &theme in ThemeId::ALL {
                            let handle = handle.clone();
                            menu = menu.item(
                                PopupMenuItem::new(words::theme(theme))
                                    .checked(current.look.theme == theme)
                                    .on_click(move |_, _, cx| {
                                        handle.update(cx, |a, cx| {
                                            a.look.theme = theme;
                                            cx.notify();
                                        });
                                    }),
                            );
                        }
                        menu = menu.separator().label(desk::TEXT_SIZE);
                        for &size in TextSize::ALL {
                            let handle = handle.clone();
                            menu = menu.item(
                                PopupMenuItem::new(words::text_size(size))
                                    .checked(current.look.text_size == size)
                                    .on_click(move |_, _, cx| {
                                        handle.update(cx, |a, cx| {
                                            a.look.text_size = size;
                                            cx.notify();
                                        });
                                    }),
                            );
                        }
                        if has_pin {
                            let menu_lock = menu_lock.clone();
                            // The action shows the shortcut beside the item.
                            menu = menu.separator().item(
                                PopupMenuItem::new(desk::LOCK)
                                    .action(Box::new(LockDesk))
                                    .on_click(move |_, _, cx| {
                                        menu_lock.update(cx, |l, cx| l.lock(cx));
                                    }),
                            );
                        }
                        menu
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::{Date, Month, Time};

    fn at(day: u8, h: u8, m: u8) -> IstDateTime {
        IstDateTime::new(
            Date::from_calendar_date(2026, Month::December, day).expect("date"),
            Time::from_hms(h, m, 0).expect("time"),
        )
    }

    #[::core::prelude::v1::test]
    fn the_bar_always_reads_demo_and_live_locked() {
        for moment in [at(14, 10, 0), at(14, 20, 0), at(13, 10, 0)] {
            let bar = model(moment);
            assert_eq!(bar.mode, "Demo");
            assert_eq!(bar.live_lock, words::top_bar::LIVE_LOCKED);
            assert_eq!(bar.feed, words::top_bar::FEED_SIMULATED);
        }
        assert_eq!(model(at(14, 9, 5)).clock, "09:05:00 IST");
    }

    #[::core::prelude::v1::test]
    fn the_market_follows_nse_hours() {
        // Monday 14 December 2026.
        assert_eq!(model(at(14, 10, 0)).market, words::top_bar::MARKET_OPEN);
        assert_eq!(model(at(14, 20, 0)).market, words::top_bar::MARKET_CLOSED);
        // Sunday.
        assert_eq!(model(at(13, 10, 0)).market, words::top_bar::MARKET_CLOSED);
    }

    #[::core::prelude::v1::test]
    fn the_clock_reads_now() {
        let a = now();
        assert!(a.unix_millis() > 1_700_000_000_000);
    }
}
