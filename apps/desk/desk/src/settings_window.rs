//! The Settings window: one window, with the desk's app-wide settings in
//! five sections.
//!
//! - **Appearance:** the theme, the text size, the typefaces for interface
//!   text and for numbers, and the link colour. A change applies to the
//!   main window at once and is saved to the look file.
//! - **Shortcuts:** the scalper hotkeys' switch (off until turned on), and
//!   every keyboard shortcut, read from the same table the key bindings are
//!   made from ([`crate::shortcuts::SHORTCUTS`]).
//! - **Sounds:** the sounds' switch, and a preview of each sound.
//! - **Logs:** where the desk writes its log, with Copy path and Open
//!   folder, and the idle lock as it stands.
//! - **PIN lock:** how long the desk waits without input before it locks.

use flinttrade_ui::colour::{self, hsla};
use flinttrade_view::{
    theme::{InterfaceFace, LinkColour, NumbersFace, TextSize, ThemeId},
    words::{self, desk},
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};

use crate::{
    app::Desk,
    logbook,
    settings::{Look, Prefs, clamp_idle_minutes},
    shortcuts::{self, CloseSettings, SETTINGS_CONTEXT},
    sound::Cue,
};

/// The Settings sections, in the order the window lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    /// Theme, text size, typefaces and link colour.
    Appearance,
    /// The scalper hotkeys and the keyboard shortcuts.
    Shortcuts,
    /// The sounds.
    Sounds,
    /// The log file.
    Logs,
    /// The idle lock.
    PinLock,
}

impl Section {
    /// Every section.
    pub const ALL: [Self; 5] = [
        Self::Appearance,
        Self::Shortcuts,
        Self::Sounds,
        Self::Logs,
        Self::PinLock,
    ];

    /// The section's name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Appearance => desk::APPEARANCE,
            Self::Shortcuts => desk::SHORTCUTS,
            Self::Sounds => desk::SOUNDS,
            Self::Logs => desk::LOGS,
            Self::PinLock => desk::PIN_LOCK,
        }
    }
}

/// The idle-lock lengths offered as one-click choices, in minutes.
pub const IDLE_PRESETS: [u16; 5] = [5, 15, 30, 60, 120];

/// The Settings window's root view.
pub struct SettingsView {
    desk: Entity<Desk>,
    section: Section,
    copied: bool,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl SettingsView {
    /// The Settings window on the running desk, opening on Appearance.
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let appearance = desk.read(cx).appearance.clone();
        let desk_lock = desk.read(cx).desk_lock.clone();
        let subs = vec![
            cx.observe(&desk, |_, _, cx| cx.notify()),
            cx.observe(&appearance, |_, _, cx| cx.notify()),
            cx.observe(&desk_lock, |_, _, cx| cx.notify()),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            desk,
            section: Section::Appearance,
            copied: false,
            focus,
            _subs: subs,
        }
    }

    fn show(&mut self, section: Section, cx: &mut Context<'_, Self>) {
        self.section = section;
        self.copied = false;
        cx.notify();
    }

    /// A row of choices: each is the look it would set, its name and an
    /// optional colour swatch. The one matching `look` is shown chosen.
    fn choices(
        &self,
        id: &'static str,
        look: Look,
        items: Vec<(Look, &'static str, Option<Hsla>)>,
    ) -> impl IntoElement {
        h_flex()
            .flex_wrap()
            .gap_1p5()
            .children(
                items
                    .into_iter()
                    .enumerate()
                    .map(|(i, (next, name, swatch))| {
                        let desk = self.desk.clone();
                        Button::new((id, i))
                            .small()
                            .when(next == look, |b| b.primary())
                            .when(next != look, |b| b.outline())
                            .selected(next == look)
                            .when_some(swatch, |b, colour| {
                                b.child(div().size(px(10.)).rounded_full().bg(colour))
                            })
                            .label(name)
                            .on_click(move |_, _, cx| {
                                desk.update(cx, |d, cx| d.set_look(next, cx));
                            })
                    }),
            )
    }

    fn appearance(&self, cx: &App) -> impl IntoElement {
        let a = *self.desk.read(cx).appearance.read(cx);
        let look = a.look;
        let palette = a.palette();
        let themes = ThemeId::ALL
            .iter()
            .map(|&theme| (Look { theme, ..look }, words::theme(theme), None))
            .collect();
        let sizes = TextSize::ALL
            .iter()
            .map(|&text_size| {
                (
                    Look { text_size, ..look },
                    words::text_size(text_size),
                    None,
                )
            })
            .collect();
        let interface_faces = InterfaceFace::ALL
            .iter()
            .map(|&interface_face| {
                (
                    Look {
                        interface_face,
                        ..look
                    },
                    words::interface_face(interface_face),
                    None,
                )
            })
            .collect();
        let numbers_faces = NumbersFace::ALL
            .iter()
            .map(|&numbers_face| {
                (
                    Look {
                        numbers_face,
                        ..look
                    },
                    words::numbers_face(numbers_face),
                    None,
                )
            })
            .collect();
        let links = LinkColour::ALL
            .iter()
            .map(|&link_colour| {
                let swatch =
                    (link_colour != LinkColour::Unlinked).then(|| hsla(palette.link(link_colour)));
                (
                    Look {
                        link_colour,
                        ..look
                    },
                    words::link_colour(link_colour),
                    swatch,
                )
            })
            .collect();
        v_flex()
            .gap_4()
            .child(field(desk::THEME, self.choices("theme", look, themes), cx))
            .child(field(
                desk::TEXT_SIZE,
                self.choices("text-size", look, sizes),
                cx,
            ))
            .child(field(
                desk::INTERFACE_TEXT,
                self.choices("interface-face", look, interface_faces),
                cx,
            ))
            .child(field(
                desk::NUMBERS_TEXT,
                v_flex()
                    .gap_1p5()
                    .child(self.choices("numbers-face", look, numbers_faces))
                    .child(note(desk::TYPEFACE_DETAIL, cx)),
                cx,
            ))
            .child(field(
                desk::LINK_COLOUR,
                v_flex()
                    .gap_1p5()
                    .child(self.choices("link-colour", look, links))
                    .child(note(desk::LINK_COLOUR_DETAIL, cx)),
                cx,
            ))
            .child(note(desk::APPEARANCE_DETAIL, cx))
    }

    fn shortcuts(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let mac = cfg!(target_os = "macos");
        let head = h_flex()
            .py_1()
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(div().w(px(180.)).child(desk::KEYS))
            .child(div().flex_1().child(desk::ACTION));
        let hotkeys = self.desk.read(cx).prefs.scalper_hotkeys;
        v_flex()
            .gap_4()
            .child(field(
                desk::SCALPER_HOTKEYS,
                v_flex()
                    .gap_1p5()
                    .child(self.switch("scalper-hotkeys", hotkeys, |prefs, on| Prefs {
                        scalper_hotkeys: on,
                        ..prefs
                    }))
                    .child(note(desk::SCALPER_HOTKEYS_DETAIL, cx)),
                cx,
            ))
            .child(v_flex().id("shortcut-list").child(head).children(
                shortcuts::SHORTCUTS.iter().map(|s| {
                    h_flex()
                        .py_1p5()
                        .border_b_1()
                        .border_color(theme.border)
                        .text_sm()
                        .child(
                            h_flex().w(px(180.)).child(
                                div()
                                    .flex_none()
                                    .px_1p5()
                                    .rounded(theme.radius)
                                    .bg(theme.muted)
                                    .font_family(theme.mono_font_family.clone())
                                    .child(shortcuts::display(s.keys, mac)),
                            ),
                        )
                        .child(div().flex_1().child(s.what))
                }),
            ))
            .child(note(desk::SHORTCUTS_DETAIL, cx))
    }

    /// An On and Off pair for one of the desk's settings: `set` gives the
    /// settings with it on or off.
    fn switch(
        &self,
        id: &'static str,
        on: bool,
        set: fn(Prefs, bool) -> Prefs,
    ) -> impl IntoElement {
        h_flex()
            .gap_1p5()
            .children(
                [(true, desk::ON), (false, desk::OFF)]
                    .into_iter()
                    .map(|(value, label)| {
                        let desk = self.desk.clone();
                        Button::new((id, usize::from(value)))
                            .small()
                            .when(value == on, |b| b.primary())
                            .when(value != on, |b| b.outline())
                            .selected(value == on)
                            .label(label)
                            .on_click(move |_, _, cx| {
                                desk.update(cx, |d, cx| {
                                    let next = set(d.prefs, value);
                                    d.set_prefs(next, cx);
                                });
                            })
                    }),
            )
    }

    fn sounds(&self, cx: &App) -> impl IntoElement {
        let d = self.desk.read(cx);
        let on = d.prefs.sounds;
        let available = d.sounds_available();
        let previews = h_flex()
            .flex_wrap()
            .gap_1p5()
            .children(Cue::ALL.iter().enumerate().map(|(i, &cue)| {
                let desk = self.desk.clone();
                Button::new(("sound-preview", i))
                    .small()
                    .outline()
                    .label(cue.name())
                    .tooltip(desk::SOUND_PREVIEW)
                    .disabled(!available)
                    .on_click(move |_, _, cx| desk.read(cx).preview(cue))
            }));
        v_flex()
            .gap_4()
            .child(field(
                desk::SOUND_EFFECTS,
                v_flex()
                    .gap_1p5()
                    .child(self.switch("sounds", on, |prefs, on| Prefs {
                        sounds: on,
                        ..prefs
                    }))
                    .child(note(desk::SOUNDS_DETAIL, cx))
                    .child(note(desk::SAFETY_SOUND_DETAIL, cx))
                    .when(!available, |this| {
                        this.child(note(desk::SOUNDS_UNAVAILABLE, cx))
                    }),
                cx,
            ))
            .child(field(desk::SOUND_PREVIEW, previews, cx))
    }

    fn logs(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let d = self.desk.read(cx);
        let path = d.log_path();
        let has_pin = d.desk_lock.read(cx).has_pin();
        let idle = d.prefs.idle_lock_minutes;
        let mut body = v_flex().gap_2();
        match path {
            Some(path) => {
                let shown = path.display().to_string();
                let folder = path.parent().map(std::path::Path::to_path_buf);
                let copy = shown.clone();
                body = body
                    .child(
                        div()
                            .id("log-path")
                            .px_2()
                            .py_1p5()
                            .rounded(theme.radius)
                            .bg(theme.muted)
                            .text_sm()
                            .font_family(theme.mono_font_family.clone())
                            .child(shown),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new("copy-path")
                                    .small()
                                    .label(desk::COPY_PATH)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy.clone(),
                                        ));
                                        this.copied = true;
                                        cx.notify();
                                    })),
                            )
                            .when_some(folder, |row, folder| {
                                row.child(
                                    Button::new("open-folder")
                                        .small()
                                        .label(desk::OPEN_FOLDER)
                                        .on_click(move |_, _, cx| {
                                            logbook::note(&format!(
                                                "settings: opening {}",
                                                folder.display()
                                            ));
                                            cx.open_with_system(&folder);
                                        }),
                                )
                            })
                            .when(self.copied, |row| {
                                row.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(desk::PATH_COPIED),
                                )
                            }),
                    )
                    .child(note(desk::LOG_DETAIL, cx));
            }
            None => body = body.child(note(desk::LOG_UNAVAILABLE, cx)),
        }
        v_flex()
            .gap_4()
            .child(field(desk::LOG_FILE, body, cx))
            .child(field(
                desk::IDLE_LOCK,
                v_flex()
                    .gap_1()
                    .child(div().text_sm().child(words::minutes(idle)))
                    .when(!has_pin, |this| {
                        this.child(note(desk::IDLE_LOCK_NO_PIN, cx))
                    }),
                cx,
            ))
    }

    fn pin_lock(&self, cx: &App) -> impl IntoElement {
        let d = self.desk.read(cx);
        let prefs = d.prefs;
        let minutes = prefs.idle_lock_minutes;
        let has_pin = d.desk_lock.read(cx).has_pin();
        let step = |id: &'static str, label: &'static str, by: i32| {
            let desk = self.desk.clone();
            let next = clamp_idle_minutes(i32::from(minutes) + by);
            Button::new(id)
                .small()
                .label(label)
                .disabled(next == minutes)
                .on_click(move |_, _, cx| {
                    desk.update(cx, |d, cx| {
                        d.set_prefs(
                            Prefs {
                                idle_lock_minutes: next,
                                ..prefs
                            },
                            cx,
                        );
                    });
                })
        };
        let presets = h_flex().gap_1p5().children(IDLE_PRESETS.iter().map(|&m| {
            let desk = self.desk.clone();
            Button::new(("idle-preset", usize::from(m)))
                .small()
                .when(m == minutes, |b| b.primary())
                .when(m != minutes, |b| b.outline())
                .selected(m == minutes)
                .label(words::minutes(m))
                .on_click(move |_, _, cx| {
                    desk.update(cx, |d, cx| {
                        d.set_prefs(
                            Prefs {
                                idle_lock_minutes: m,
                                ..prefs
                            },
                            cx,
                        );
                    });
                })
        }));
        v_flex().gap_4().child(field(
            desk::IDLE_LOCK,
            v_flex()
                .gap_2()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(step("idle-less", desk::LESS, -1))
                        .child(
                            div()
                                .id("idle-minutes")
                                .min_w(px(110.))
                                .text_center()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(words::minutes(minutes)),
                        )
                        .child(step("idle-more", desk::MORE, 1)),
                )
                .child(presets)
                .child(note(desk::IDLE_LOCK_DETAIL, cx))
                .when(!has_pin, |this| {
                    this.child(note(desk::IDLE_LOCK_NO_PIN, cx))
                }),
            cx,
        ))
    }
}

/// A labelled setting.
fn field(label: &'static str, body: impl IntoElement, cx: &App) -> impl IntoElement {
    v_flex()
        .gap_1p5()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(label),
        )
        .child(body)
}

/// A quiet line under a setting.
fn note(text: &'static str, cx: &App) -> impl IntoElement {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let appearance = *self.desk.read(cx).appearance.read(cx);
        let page = colour::background(appearance.palette().page);
        let theme = cx.theme().clone();
        let nav = v_flex()
            .w(px(180.))
            .flex_none()
            .p_3()
            .gap_1()
            .border_r_1()
            .border_color(theme.border)
            .children(Section::ALL.iter().enumerate().map(|(i, &section)| {
                Button::new(("section", i))
                    .ghost()
                    .w_full()
                    .justify_start()
                    .selected(section == self.section)
                    .label(section.name())
                    .on_click(cx.listener(move |this, _, _, cx| this.show(section, cx)))
            }));
        let body: AnyElement = match self.section {
            Section::Appearance => self.appearance(cx).into_any_element(),
            Section::Shortcuts => self.shortcuts(cx).into_any_element(),
            Section::Sounds => self.sounds(cx).into_any_element(),
            Section::Logs => self.logs(cx).into_any_element(),
            Section::PinLock => self.pin_lock(cx).into_any_element(),
        };
        h_flex()
            .id("settings")
            .key_context(SETTINGS_CONTEXT)
            .track_focus(&self.focus)
            .on_action(|_: &CloseSettings, window, _| window.remove_window())
            .size_full()
            .items_start()
            .bg(page)
            .text_color(theme.foreground)
            .child(nav.h_full())
            .child(
                v_flex()
                    .id("settings-body")
                    .flex_1()
                    // Lets long lines wrap instead of widening the column.
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .p_5()
                    .gap_4()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(self.section.name()),
                    )
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn every_section_has_its_own_name() {
        let names: Vec<&str> = Section::ALL.iter().map(|s| s.name()).collect();
        assert!(
            names
                .iter()
                .enumerate()
                .all(|(i, a)| !names[i + 1..].contains(a))
        );
        assert_eq!(names[0], desk::APPEARANCE);
        assert!(names.contains(&desk::SOUNDS));
    }

    #[::core::prelude::v1::test]
    fn the_presets_sit_inside_the_idle_bounds() {
        for m in IDLE_PRESETS {
            assert_eq!(clamp_idle_minutes(i32::from(m)), m);
        }
        assert!(IDLE_PRESETS.contains(&crate::settings::IDLE_LOCK_DEFAULT));
        assert!(IDLE_PRESETS.windows(2).all(|w| w[0] < w[1]));
    }
}
