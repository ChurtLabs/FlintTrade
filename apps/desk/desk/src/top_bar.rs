//! The top bar: the app's name, the Mode chip (always Demo here), the Live
//! lock, whether the market is open, the feed and the IST clock, with a
//! Settings button and the View menu (a quick theme pick, Settings, Lock and
//! Quit). With a PIN it has a Lock button; without one it says the desk is
//! not locked by a PIN. When the window is drawn without a graphics card it
//! says the chart may be slow. The Notices button (the bell) shows how
//! many notices are unread and opens the notice history.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::session::{Calendar, Instrument, Venue, is_market_open};
use flinttrade_ui::{
    colour,
    widgets::{Chip, numbers_family},
};
use flinttrade_view::{
    model::{Feed, TopBar},
    theme::ThemeId,
    words::{self, desk},
};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    tooltip::Tooltip,
};
use gpui_kit::{prelude::FluentBuilder as _, *};

use crate::{
    app::Desk,
    demo::MODE,
    notices,
    shortcuts::{LockDesk, OpenSettings, QuitDesk, ToggleNotices},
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
    desk: Entity<Desk>,
    _clock: Task<()>,
    _subs: Vec<Subscription>,
}

impl TopBarView {
    /// A top bar that repaints every second for the clock.
    pub fn new(desk: Entity<Desk>, cx: &mut Context<'_, Self>) -> Self {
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
        let desk_lock = desk.read(cx).desk_lock.clone();
        let on_lock = cx.observe(&desk_lock, |_, _, cx| cx.notify());
        let on_desk = cx.observe(&desk, |_, _, cx| cx.notify());
        let log = desk.read(cx).notices.clone();
        let on_notices = cx.observe(&log, |_, _, cx| cx.notify());
        Self {
            desk,
            _clock: clock,
            _subs: vec![on_lock, on_desk, on_notices],
        }
    }
}

impl Render for TopBarView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let bar = model(now());
        let d = self.desk.read(cx);
        let appearance = *d.appearance.read(cx);
        let slow_gpu = d.gpu.as_ref().is_some_and(crate::gpu::GpuCheck::is_slow);
        let page = colour::background(appearance.palette().page);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let app = self.desk.clone();
        let has_pin = d.desk_lock.read(cx).has_pin();
        let log = d.notices.clone();
        let (unread, notices_open) = {
            let l = log.read(cx);
            (l.history.unread(None), l.board.open)
        };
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
            .when(slow_gpu, |this| {
                this.child(
                    div()
                        .id("no-gpu")
                        .text_xs()
                        .text_color(theme.warning)
                        .child(desk::NO_GPU_NOTICE)
                        .tooltip(|window, cx| Tooltip::new(desk::NO_GPU_DETAIL).build(window, cx)),
                )
            })
            .child(div().flex_1())
            .child(
                div()
                    .text_sm()
                    .text_color(theme.foreground)
                    .font_family(numbers_family(cx))
                    .child(bar.clock),
            )
            .child({
                let label = match notices::badge(unread) {
                    Some(count) => format!("{} {count}", desk::NOTICES),
                    None => desk::NOTICES.to_owned(),
                };
                let button = Button::new("notices-bell")
                    .label(label)
                    .xsmall()
                    .accessibility_label(notices::bell_label(unread))
                    .selected(notices_open)
                    .tooltip_with_action(desk::SHORTCUT_NOTICES, &ToggleNotices, None)
                    .on_click(move |_, _, cx| {
                        log.update(cx, |l, cx| {
                            l.board.open = !l.board.open;
                            cx.notify();
                        });
                    });
                if unread > 0 {
                    button.primary()
                } else {
                    button.ghost()
                }
            })
            .when(has_pin, |this| {
                let app = app.clone();
                this.child(
                    Button::new("lock")
                        .label(desk::LOCK)
                        .xsmall()
                        .ghost()
                        .tooltip(desk::LOCK_DETAIL)
                        .on_click(move |_, _, cx| app.update(cx, |d, cx| d.lock(cx))),
                )
            })
            .child({
                let app = app.clone();
                Button::new("settings")
                    .label(desk::SETTINGS)
                    .xsmall()
                    .ghost()
                    .tooltip(desk::SETTINGS_DETAIL)
                    .on_click(move |_, _, cx| app.update(cx, |d, cx| d.open_settings(cx)))
            })
            .child(
                Button::new("view-menu")
                    .label(desk::VIEW_MENU)
                    .xsmall()
                    .ghost()
                    .dropdown_menu(move |menu, _, cx| {
                        let current = app.read(cx).appearance.read(cx).look;
                        // A quick theme pick; the text size and the link
                        // colour are in Settings.
                        let mut menu = menu.label(desk::THEME);
                        for &theme in ThemeId::ALL {
                            let app = app.clone();
                            menu = menu.item(
                                PopupMenuItem::new(words::theme(theme))
                                    .checked(current.theme == theme)
                                    .on_click(move |_, _, cx| {
                                        app.update(cx, |d, cx| {
                                            d.set_look(
                                                crate::settings::Look { theme, ..current },
                                                cx,
                                            );
                                        });
                                    }),
                            );
                        }
                        // Each action shows its shortcut beside the item.
                        menu = menu.separator().item({
                            let app = app.clone();
                            PopupMenuItem::new(desk::SETTINGS)
                                .action(Box::new(OpenSettings))
                                .on_click(move |_, _, cx| {
                                    app.update(cx, |d, cx| d.open_settings(cx));
                                })
                        });
                        if has_pin {
                            let app = app.clone();
                            menu = menu.item(
                                PopupMenuItem::new(desk::LOCK)
                                    .action(Box::new(LockDesk))
                                    .on_click(move |_, _, cx| app.update(cx, |d, cx| d.lock(cx))),
                            );
                        }
                        let app = app.clone();
                        menu.separator().item(
                            PopupMenuItem::new(desk::QUIT)
                                .action(Box::new(QuitDesk))
                                .on_click(move |_, _, cx| app.update(cx, |d, cx| d.ask_quit(cx))),
                        )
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
