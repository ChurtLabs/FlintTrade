//! The top bar: the app's name, the Mode chip (Practice, or No mode until
//! Practice is in effect; its menu opens Practice and shows Live locked,
//! see [`crate::practice`]),
//! the Live lock, whether the market is open, the feed and the IST clock, with the
//! the Kill switch button (red while it is on), the
//! View menu (a quick theme pick, Settings, Lock and Quit) and, at the right
//! end, the profile menu: the round button with the display name's first
//! letter, which opens the name with the mode and Live lock, Theme and Size
//! tiles, the sound switch, and Profile, Settings, Lock and Quit. With a PIN it has a Lock button; without one it says the desk is
//! not locked by a PIN. When the window is drawn without a graphics card it
//! says the chart may be slow. The Notices button (the bell) shows how
//! many notices are unread and opens the notice history.

use std::time::Duration;

use flinttrade_core::codes::Mode;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::session::{Calendar, Instrument, Venue, is_market_open};
use flinttrade_ui::{colour, widgets::numbers_family};
use flinttrade_view::{
    model::{Feed, TopBar},
    theme::{DayResult, TextSize, ThemeId, palette},
    words::{
        self, automation, desk, evaluation, journal, practice as practice_words, settings as w,
        studio,
    },
};
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    popover::{Popover, PopoverState},
    switch::Switch,
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};

use crate::{
    app::Desk,
    live::prices::LivePrices,
    notices::{self, Event, Tone},
    order_gate,
    practice::{PracticeDesk, ScreenPick},
    safety_view,
    settings::Look,
    settings_panel::{self, Section},
    settings_window::avatar,
    shortcuts::{
        LockDesk, OpenAutomation, OpenEvaluation, OpenJournal, OpenSettings, OpenStudio, QuitDesk,
        StopNewOrders, ToggleNotices,
    },
};

/// The list the profile menu shows under its tiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileList {
    /// The colour themes.
    Theme,
    /// The text sizes.
    Size,
}

/// The list shown after a tile is clicked: its own list, or none when that
/// list was already showing.
#[must_use]
pub fn toggle_list(open: Option<ProfileList>, clicked: ProfileList) -> Option<ProfileList> {
    if open == Some(clicked) {
        None
    } else {
        Some(clicked)
    }
}

// The Live lock and the clock hold no GPUI; they live in the desk's core.
pub use flinttrade_desk_core::{LIVE_OPEN, clock::now};

/// The top bar's words at `at` with the desk in `mode` (Practice, or `None`
/// while no mode is in effect): Live locked, no prices, and whether NSE
/// futures and options are open then. In Practice the chip's tooltip says what the desk does there.
#[cfg(test)]
#[must_use]
pub fn model(mode: Option<Mode>, at: IstDateTime) -> TopBar {
    model_with(mode, at, &LivePrices::default())
}

/// [`model`] with the live prices' state: whether prices are live, stale,
/// the last ones kept after the close, or not there at all.
#[must_use]
pub fn model_with(mode: Option<Mode>, at: IstDateTime, live: &LivePrices) -> TopBar {
    let open = is_market_open(&Calendar::default(), Venue::Nfo, at, &Instrument::SEGMENT);
    let feed: Feed = live.feed_word(at, open);
    let mut bar = TopBar::new(mode, LIVE_OPEN, open, feed, at);
    if mode == Some(Mode::Practice) {
        practice_words::CHIP_DETAIL.clone_into(&mut bar.mode_detail);
    }
    bar
}

/// The Mode chip's menu: Practice (open only when the engine has confirmed
/// a Practice session with a broker connected), and Live, always locked.
fn mode_menu(
    menu: gpui_kit::component::menu::PopupMenu,
    practice: &Entity<PracticeDesk>,
    cx: &App,
) -> gpui_kit::component::menu::PopupMenu {
    let p = practice.read(cx);
    let in_practice = p.in_practice();
    let check = p.check(crate::engine::now_ist(), cx);
    let pick = |mode: Mode| {
        let practice = practice.clone();
        move |click: &ClickEvent, window: &mut Window, cx: &mut App| {
            let pick = ScreenPick::clicked(click);
            let result = practice.update(cx, |p, cx| p.choose(mode, pick, cx));
            if let Err(why) = result {
                notices::announce(
                    &Event::new(
                        flinttrade_store::notices::Category::Safety,
                        Tone::Warning,
                        practice_words::NOT_CHOSEN,
                        why.words(),
                    ),
                    Some(window),
                    cx,
                );
            }
        }
    };
    let mut menu = menu.label(practice_words::MODE_MENU).item(
        PopupMenuItem::new(words::mode(Mode::Practice))
            .checked(in_practice)
            .disabled(check.is_err() && !in_practice)
            .on_click(pick(Mode::Practice)),
    );
    if let Err(why) = check {
        menu = menu.label(why.words());
    }
    menu.separator()
        .item(PopupMenuItem::new(practice_words::LIVE_LOCKED_ITEM).disabled(true))
        .label(practice_words::LIVE_LOCKED_DETAIL)
}

/// The kill switch's menu: its two buttons, or turning it off. An engine
/// that shares its switch closes positions and asks for the PIN, in
/// Settings, to turn it off; the desk's own switch does neither.
fn kill_menu(
    menu: gpui_kit::component::menu::PopupMenu,
    on: bool,
    app: &Entity<Desk>,
    cx: &App,
) -> gpui_kit::component::menu::PopupMenu {
    let d = app.read(cx);
    let page = d.practice.read(cx).kill_switch();
    let shared = page.is_some();
    let mut menu = menu.label(safety_view::switch_short(d.account.read(cx), page));
    if !on {
        menu = menu.item(
            PopupMenuItem::new(desk::KILL_STOP)
                .action(Box::new(StopNewOrders))
                .on_click(|_, window, cx| order_gate::stop_orders(false, Some(window), cx)),
        );
    }
    if shared {
        menu = menu.item(
            PopupMenuItem::new(desk::KILL_CLOSE)
                .on_click(|_, window, cx| order_gate::stop_orders(true, Some(window), cx)),
        );
        menu = menu.label(desk::KILL_CLOSE_PRACTICE);
    }
    if on {
        let app = app.clone();
        menu = menu
            .separator()
            .item(
                PopupMenuItem::new(desk::TURN_OFF).on_click(move |_, window, cx| {
                    if shared {
                        app.update(cx, |d, cx| d.open_settings_at(Section::Risk, cx));
                    } else {
                        order_gate::take_orders(Some(window), cx);
                    }
                }),
            );
    }
    menu
}

/// The top bar.
pub struct TopBarView {
    desk: Entity<Desk>,
    /// The list the profile menu shows, if any.
    profile_list: Option<ProfileList>,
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
        let practice = desk.read(cx).practice.clone();
        let on_practice = cx.observe(&practice, |_, _, cx| cx.notify());
        let account = desk.read(cx).account.clone();
        let on_account = cx.observe(&account, |_, _, cx| cx.notify());
        Self {
            desk,
            profile_list: None,
            _clock: clock,
            _subs: vec![on_lock, on_desk, on_notices, on_practice, on_account],
        }
    }
}

impl Render for TopBarView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let d = self.desk.read(cx);
        let practice = d.practice.clone();
        let bar = model_with(practice.read(cx).mode(), now(), &d.market.read(cx).live);
        let appearance = *d.appearance.read(cx);
        let slow_gpu = d.gpu.as_ref().is_some_and(crate::gpu::GpuCheck::is_slow);
        let page = colour::background(appearance.palette().page);
        let practice_look = crate::practice_frame::current(appearance.look.theme, cx);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let app = self.desk.clone();
        let has_pin = d.desk_lock.read(cx).has_pin();
        let log = d.notices.clone();
        let (unread, notices_open) = {
            let l = log.read(cx);
            (l.history.unread(None), l.board.open)
        };
        let killed = d.account.read(cx).halt() == Some(order_gate::Halt::KillSwitch);
        let quiet = |text: String| div().text_xs().text_color(muted).child(text);

        h_flex()
            .id("top-bar")
            .flex_none()
            .w_full()
            .h(px(
                flinttrade_screens::look::size::TOP_BAR * appearance.text_scale()
            ))
            .px_3()
            .gap_3()
            .items_center()
            // In Practice the bar takes a wash of the Practice colour over
            // the page behind it; otherwise it is the page itself.
            .map(|this| match practice_look {
                Some(look) => this.bg(colour::hsla(look.bar_tint)),
                None => this.bg(page),
            })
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
                Button::new("mode-chip")
                    .label(bar.mode)
                    .xsmall()
                    .warning()
                    .tooltip(bar.mode_detail)
                    .dropdown_menu(move |menu, _, cx| mode_menu(menu, &practice, cx)),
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
                let app = app.clone();
                let button = Button::new("kill-switch")
                    .label(if killed {
                        desk::KILL_SWITCH_ON
                    } else {
                        desk::KILL_SWITCH
                    })
                    .xsmall();
                let button = if killed {
                    button.danger()
                } else {
                    button.outline()
                };
                button.dropdown_menu(move |menu, _, cx| kill_menu(menu, killed, &app, cx))
            })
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
                        menu = menu.item({
                            let app = app.clone();
                            PopupMenuItem::new(journal::TITLE)
                                .action(Box::new(OpenJournal))
                                .on_click(move |_, _, cx| {
                                    app.update(cx, |d, cx| d.open_journal(cx));
                                })
                        });
                        menu = menu.item({
                            let app = app.clone();
                            PopupMenuItem::new(automation::TITLE)
                                .action(Box::new(OpenAutomation))
                                .on_click(move |_, _, cx| {
                                    app.update(cx, |d, cx| d.open_automation(cx));
                                })
                        });
                        menu = menu.item({
                            let app = app.clone();
                            PopupMenuItem::new(evaluation::TITLE)
                                .action(Box::new(OpenEvaluation))
                                .on_click(move |_, _, cx| {
                                    app.update(cx, |d, cx| d.open_evaluation(cx));
                                })
                        });
                        menu = menu.item({
                            let app = app.clone();
                            PopupMenuItem::new(studio::TITLE)
                                .action(Box::new(OpenStudio))
                                .on_click(move |_, _, cx| {
                                    app.update(cx, |d, cx| d.open_studio(cx));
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
            .child(self.profile_menu(cx))
    }
}

impl TopBarView {
    /// The round profile button and the menu that hangs from it.
    fn profile_menu(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let desk = self.desk.clone();
        let view = cx.entity().downgrade();
        let initial = settings_panel::profile(&desk.read(cx).prefs, None).initial;
        let button = Button::new("profile-button")
            .xsmall()
            .ghost()
            .accessibility_label(w::PROFILE_MENU)
            .tooltip(w::PROFILE_MENU)
            .child(avatar(&initial, px(22.), cx).text_xs());
        Popover::new("profile-menu")
            .anchor(Anchor::TopRight)
            .trigger(button)
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let list = view.upgrade().and_then(|v| v.read(cx).profile_list);
                menu_body(&desk, &view, &popover, list, cx)
            })
    }
}

/// Small capitals over a tile, as the reference menu draws them.
fn tile_caption(icon: IconName, text: &'static str, cx: &App) -> impl IntoElement {
    h_flex()
        .gap_1p5()
        .items_center()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(cx.theme().muted_foreground)
        .child(Icon::new(icon).xsmall())
        .child(text.to_uppercase())
}

/// One row of the profile menu: an icon, a label and an optional note.
fn menu_row(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    note: Option<&'static str>,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    h_flex()
        .id(id)
        .w_full()
        .px_4()
        .py_2p5()
        .gap_4()
        .items_center()
        .cursor_pointer()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .hover(|this| this.bg(theme.muted))
        .child(Icon::new(icon).small())
        .child(
            v_flex()
                .min_w_0()
                .child(label)
                .when_some(note, |this, note| {
                    this.child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.muted_foreground)
                            .child(note),
                    )
                }),
        )
}

/// The profile menu's body.
fn menu_body(
    desk: &Entity<Desk>,
    view: &WeakEntity<TopBarView>,
    popover: &Entity<PopoverState>,
    list: Option<ProfileList>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let d = desk.read(cx);
    let profile = settings_panel::profile(&d.prefs, d.practice.read(cx).mode());
    let look = d.appearance.read(cx).look;
    let sounds = d.prefs.sounds;
    let has_pin = d.desk_lock.read(cx).has_pin();

    let tile = |id: &'static str,
                which: ProfileList,
                icon: IconName,
                caption: &'static str,
                value: &'static str| {
        let view = view.clone();
        v_flex()
            .id(id)
            .flex_1()
            .items_center()
            .gap_1()
            .px_4()
            .py_3()
            .cursor_pointer()
            .when(list == Some(which), |this| this.bg(theme.muted))
            .hover(|this| this.bg(theme.muted))
            .child(tile_caption(icon, caption, cx))
            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(value))
            .on_click(move |_, _, cx| {
                let _ = view.update(cx, |v, cx| {
                    v.profile_list = toggle_list(v.profile_list, which);
                    cx.notify();
                });
            })
    };
    let check = |on: bool| {
        div()
            .ml_auto()
            .when(on, |this| this.child(Icon::new(IconName::Check).small()))
    };
    let choices: Option<AnyElement> = match list {
        None => None,
        Some(ProfileList::Theme) => Some(
            v_flex()
                .children(ThemeId::ALL.iter().map(|&theme_id| {
                    let desk = desk.clone();
                    let swatch = colour::hsla(palette(theme_id, DayResult::None).base);
                    h_flex()
                        .id(SharedString::from(format!(
                            "profile-theme-{}",
                            theme_id.code()
                        )))
                        .px_4()
                        .py_2()
                        .gap_3()
                        .items_center()
                        .cursor_pointer()
                        .text_sm()
                        .hover(|this| this.bg(theme.muted))
                        .child(
                            div()
                                .size(px(16.))
                                .rounded_full()
                                .border_1()
                                .border_color(theme.border)
                                .bg(swatch),
                        )
                        .child(words::theme(theme_id))
                        .child(check(look.theme == theme_id))
                        .on_click(move |_, _, cx| {
                            desk.update(cx, |d, cx| {
                                d.set_look(
                                    Look {
                                        theme: theme_id,
                                        ..look
                                    },
                                    cx,
                                );
                            });
                        })
                }))
                .into_any_element(),
        ),
        Some(ProfileList::Size) => Some(
            v_flex()
                .children(TextSize::ALL.iter().map(|&size| {
                    let desk = desk.clone();
                    h_flex()
                        .id(SharedString::from(format!("profile-size-{}", size.code())))
                        .px_4()
                        .py_2()
                        .gap_3()
                        .items_center()
                        .cursor_pointer()
                        .text_sm()
                        .hover(|this| this.bg(theme.muted))
                        .child(words::text_size(size))
                        .when(size == TextSize::default(), |this| {
                            this.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(w::DEFAULT),
                            )
                        })
                        .child(check(look.text_size == size))
                        .on_click(move |_, _, cx| {
                            desk.update(cx, |d, cx| {
                                d.set_look(
                                    Look {
                                        text_size: size,
                                        ..look
                                    },
                                    cx,
                                );
                            });
                        })
                }))
                .into_any_element(),
        ),
    };

    let sound_row = {
        let desk = desk.clone();
        h_flex()
            .justify_center()
            .items_center()
            .gap_2p5()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(theme.border)
            .child(tile_caption(IconName::Bell, desk::SOUND_EFFECTS, cx))
            .child(
                Switch::new("profile-sounds")
                    .checked(sounds)
                    .accessibility_label(desk::SOUND_EFFECTS)
                    .on_click(move |on: &bool, _, cx| {
                        let on = *on;
                        desk.update(cx, |d, cx| {
                            let next = crate::settings::Prefs {
                                sounds: on,
                                ..d.prefs.clone()
                            };
                            d.set_prefs(next, cx);
                        });
                    }),
            )
    };

    let open_at = |id: &'static str,
                   icon: IconName,
                   label: &'static str,
                   note: Option<&'static str>,
                   section: Option<Section>| {
        let desk = desk.clone();
        let popover = popover.clone();
        menu_row(id, icon, label, note, cx).on_click(move |_, window, cx| {
            popover.update(cx, |p, cx| p.dismiss(window, cx));
            desk.update(cx, |d, cx| match section {
                Some(section) => d.open_settings_at(section, cx),
                None => d.open_settings(cx),
            });
        })
    };

    v_flex()
        .id("profile-menu-body")
        .w(px(272.))
        .py_2()
        .child(
            v_flex()
                .px_4()
                .py_2()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(profile.name.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(profile.status_line()),
                ),
        )
        .child(
            div().w_full().px_2().py_3().child(
                v_flex()
                    .w_full()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .w_full()
                            .child(
                                tile(
                                    "profile-theme",
                                    ProfileList::Theme,
                                    IconName::Palette,
                                    desk::THEME,
                                    words::theme(look.theme),
                                )
                                .border_r_1()
                                .border_color(theme.border),
                            )
                            .child(tile(
                                "profile-size",
                                ProfileList::Size,
                                IconName::ALargeSmall,
                                w::SIZE,
                                words::text_size(look.text_size),
                            )),
                    )
                    .when_some(choices, |this, choices| {
                        this.child(div().border_t_1().border_color(theme.border).child(choices))
                    })
                    .child(sound_row),
            ),
        )
        .child(open_at(
            "profile-open-profile",
            IconName::CircleUser,
            w::PROFILE,
            Some(w::DISPLAY_NAME),
            Some(Section::Profile),
        ))
        .child(open_at(
            "profile-open-settings",
            IconName::Settings,
            desk::SETTINGS,
            None,
            None,
        ))
        .child({
            let desk = desk.clone();
            let popover = popover.clone();
            menu_row(
                "profile-open-journal",
                IconName::BookOpen,
                journal::TITLE,
                None,
                cx,
            )
            .on_click(move |_, window, cx| {
                popover.update(cx, |p, cx| p.dismiss(window, cx));
                desk.update(cx, |d, cx| d.open_journal(cx));
            })
        })
        .child({
            let desk = desk.clone();
            let popover = popover.clone();
            menu_row(
                "profile-open-automation",
                IconName::Play,
                automation::TITLE,
                None,
                cx,
            )
            .on_click(move |_, window, cx| {
                popover.update(cx, |p, cx| p.dismiss(window, cx));
                desk.update(cx, |d, cx| d.open_automation(cx));
            })
        })
        .child({
            let desk = desk.clone();
            let popover = popover.clone();
            menu_row(
                "profile-open-evaluation",
                IconName::ChartPie,
                evaluation::TITLE,
                None,
                cx,
            )
            .on_click(move |_, window, cx| {
                popover.update(cx, |p, cx| p.dismiss(window, cx));
                desk.update(cx, |d, cx| d.open_evaluation(cx));
            })
        })
        .child({
            let desk = desk.clone();
            let popover = popover.clone();
            menu_row(
                "profile-open-studio",
                IconName::Cpu,
                studio::TITLE,
                None,
                cx,
            )
            .on_click(move |_, window, cx| {
                popover.update(cx, |p, cx| p.dismiss(window, cx));
                desk.update(cx, |d, cx| d.open_studio(cx));
            })
        })
        .when(has_pin, |this| {
            let desk = desk.clone();
            let popover = popover.clone();
            this.child(
                menu_row("profile-lock", IconName::User, desk::LOCK, None, cx).on_click(
                    move |_, window, cx| {
                        popover.update(cx, |p, cx| p.dismiss(window, cx));
                        desk.update(cx, |d, cx| d.lock(cx));
                    },
                ),
            )
        })
        .child({
            let desk = desk.clone();
            let popover = popover.clone();
            menu_row("profile-quit", IconName::ArrowRight, desk::QUIT, None, cx).on_click(
                move |_, window, cx| {
                    popover.update(cx, |p, cx| p.dismiss(window, cx));
                    desk.update(cx, |d, cx| d.ask_quit(cx));
                },
            )
        })
        .into_any_element()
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
    fn the_bar_reads_no_mode_until_practice_and_live_locked() {
        for moment in [at(14, 10, 0), at(14, 20, 0), at(13, 10, 0)] {
            let bar = model(None, moment);
            assert_eq!(bar.mode, words::top_bar::NO_MODE);
            assert_eq!(bar.mode_detail, words::top_bar::NO_MODE_DETAIL);
            assert_eq!(bar.live_lock, words::top_bar::LIVE_LOCKED);
            assert_eq!(bar.feed, words::top_bar::FEED_NONE);
            // Practice reads Practice, and Live stays locked.
            let bar = model(Some(Mode::Practice), moment);
            assert_eq!(bar.mode, "Practice");
            assert_eq!(bar.mode_detail, practice_words::CHIP_DETAIL);
            assert_eq!(bar.live_lock, words::top_bar::LIVE_LOCKED);
        }
        assert_eq!(model(None, at(14, 9, 5)).clock, "09:05:00 IST");
        // The old example mode is no mode at all now.
        assert_eq!(Mode::ALL, &[Mode::Practice, Mode::Live]);
    }

    #[::core::prelude::v1::test]
    fn the_market_follows_nse_hours() {
        // Monday 14 December 2026.
        assert_eq!(
            model(None, at(14, 10, 0)).market,
            words::top_bar::MARKET_OPEN
        );
        assert_eq!(
            model(None, at(14, 20, 0)).market,
            words::top_bar::MARKET_CLOSED
        );
        // Sunday.
        assert_eq!(
            model(None, at(13, 10, 0)).market,
            words::top_bar::MARKET_CLOSED
        );
    }

    #[::core::prelude::v1::test]
    fn a_tile_opens_its_list_and_closes_it_again() {
        assert_eq!(
            toggle_list(None, ProfileList::Theme),
            Some(ProfileList::Theme)
        );
        assert_eq!(
            toggle_list(Some(ProfileList::Theme), ProfileList::Theme),
            None
        );
        assert_eq!(
            toggle_list(Some(ProfileList::Theme), ProfileList::Size),
            Some(ProfileList::Size)
        );
        assert_eq!(
            toggle_list(Some(ProfileList::Size), ProfileList::Size),
            None
        );
    }

    #[::core::prelude::v1::test]
    fn the_clock_reads_now() {
        let a = now();
        assert!(a.unix_millis() > 1_700_000_000_000);
    }
}
