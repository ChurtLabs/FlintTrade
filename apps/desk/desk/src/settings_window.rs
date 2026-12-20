//! The Settings window: FlintTrade's one settings panel, with a section list
//! down the left, grouped as Account, Preferences, Trading and Data and
//! system. The sections and what each shows are data in
//! [`crate::settings_panel`]; this module draws them.
//!
//! The desk's own sections change its settings files at once:
//!
//! - **Profile:** the display name (kept on this computer), the mode and the
//!   Live lock, which is shown locked with no control to open it, and Lock.
//! - **PIN lock:** how long the desk waits without input before it locks.
//! - **Appearance:** the theme, the text size, the typefaces for interface
//!   text and for numbers, and the link colour. A change applies to the
//!   main window at once and is saved to the look file.
//! - **Shortcuts:** the scalper hotkeys' switch (off until turned on), and
//!   every keyboard shortcut, read from the same table the key bindings are
//!   made from ([`crate::shortcuts::SHORTCUTS`]).
//! - **Sounds:** the sounds' switch, and a preview of each sound.
//! - **Window:** whether closing the window keeps the desk in the tray.
//! - **Logs:** where the desk writes its log, with Copy path and Open
//!   folder, and the idle lock as it stands.
//! - **About:** the release, the licence and the typefaces' credit.
//!
//! The engine's sections (Security, Risk and safety, Practice, Data and
//! System) list what they will hold, each marked as set in the
//! engine for now, beside what the desk itself knows: the desk order
//! gate's fixed limits, the desk's own files and the graphics check. They
//! change nothing, and nothing here changes how or whether an order is
//! sent. System also reads the engine on this computer once signed in
//! ([`system`], through [`crate::engine`]): its health, order latency and
//! audit log, read only. Brokers reads it too ([`brokers`]): the broker
//! accounts, whether each is signed in, the brokers FlintTrade has adapters
//! for and their rate limits, read only, with account ids masked. Data
//! reads it too ([`data`]): the engine's stores and disk, tick capture, the
//! local price store and the recorded datasets, read only.

use flinttrade_ui::{
    colour::{self, hsla},
    widgets::Chip,
};
use flinttrade_view::{
    theme::{InterfaceFace, LinkColour, NumbersFace, TextSize, ThemeId},
    words::{self, desk, settings as w},
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};

mod brokers;
mod data;
mod system;

use brokers::BrokersRead;
use data::DataRead;
use system::SystemForm;

use crate::{
    app::Desk,
    logbook,
    settings::{Look, Prefs, clamp_idle_minutes},
    settings_panel::{self, Group, NameEdit, Owner, Row, Section},
    shortcuts::{self, CloseSettings, SETTINGS_CONTEXT},
    sound::Cue,
};

/// The idle-lock lengths offered as one-click choices, in minutes.
pub const IDLE_PRESETS: [u16; 5] = [5, 15, 30, 60, 120];

/// The Settings window's root view. The section it shows is kept on the
/// desk ([`Desk::settings_section`]), so the profile menu can open it on one.
pub struct SettingsView {
    desk: Entity<Desk>,
    copied: bool,
    /// The display name's box, made on first use.
    name_input: Option<(Entity<InputState>, Subscription)>,
    /// What saving the name last said.
    name_note: Option<&'static str>,
    focus: FocusHandle,
    /// The System section's sign-in form and reading loop.
    system: SystemForm,
    /// What the Brokers section read, and its reading loop.
    brokers: BrokersRead,
    /// What the Data section read, and its reading loop.
    data: DataRead,
    _subs: Vec<Subscription>,
}

impl SettingsView {
    /// The Settings window on the running desk, opening on the section the
    /// desk asks for.
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let appearance = desk.read(cx).appearance.clone();
        let desk_lock = desk.read(cx).desk_lock.clone();
        let engine = desk.read(cx).engine.clone();
        let subs = vec![
            cx.observe(&desk, |this, _, cx| {
                this.sync_system_poll(cx);
                this.sync_brokers_poll(cx);
                this.sync_data_poll(cx);
                cx.notify();
            }),
            cx.observe(&engine, |this, _, cx| {
                this.follow_brokers(cx);
                this.follow_data(cx);
                cx.notify();
            }),
            cx.observe(&appearance, |_, _, cx| cx.notify()),
            cx.observe(&desk_lock, |_, _, cx| cx.notify()),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut this = Self {
            desk,
            copied: false,
            name_input: None,
            name_note: None,
            focus,
            system: SystemForm::new(cx),
            brokers: BrokersRead::default(),
            data: DataRead::default(),
            _subs: subs
                .into_iter()
                .chain(crate::practice_frame::follow(cx))
                .collect(),
        };
        this.sync_system_poll(cx);
        this.sync_brokers_poll(cx);
        this.sync_data_poll(cx);
        this
    }

    fn section(&self, cx: &App) -> Section {
        self.desk.read(cx).settings_section
    }

    fn show(&mut self, section: Section, cx: &mut Context<'_, Self>) {
        self.copied = false;
        self.name_note = None;
        self.desk.update(cx, |d, cx| {
            d.settings_section = section;
            cx.notify();
        });
        self.sync_system_poll(cx);
        self.sync_brokers_poll(cx);
        self.sync_data_poll(cx);
        cx.notify();
    }

    /// The display name's box, made on first use with the saved name in it.
    fn name_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Entity<InputState> {
        if let Some((input, _)) = &self.name_input {
            return input.clone();
        }
        let saved = self.desk.read(cx).prefs.display_name.clone();
        let input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(w::DEFAULT_NAME);
            state.set_value(saved, window, cx);
            state
        });
        let sub = cx.subscribe_in(
            &input,
            window,
            |this: &mut Self, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.save_name(window, cx),
                InputEvent::Change if this.name_note.take().is_some() => cx.notify(),
                _ => {}
            },
        );
        self.name_input = Some((input.clone(), sub));
        input
    }

    /// Saves the typed display name, tidied, or says why not.
    fn save_name(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let input = self.name_input(window, cx);
        let typed = input.read(cx).value().to_string();
        let prefs = self.desk.read(cx).prefs.clone();
        self.name_note = match settings_panel::edit_name(&prefs, &typed) {
            NameEdit::Save(next) => {
                let tidied = next.display_name.clone();
                self.desk.update(cx, |d, cx| d.set_prefs(next, cx));
                input.update(cx, |i, cx| i.set_value(tidied, window, cx));
                Some(w::NAME_SAVED)
            }
            NameEdit::Unchanged => None,
            NameEdit::Refused(why) => Some(why),
        };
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
        self.choice(id, on, (desk::ON, desk::OFF), set)
    }

    /// A pair of choices for one of the desk's settings, the first meaning
    /// true: `set` gives the settings with it chosen.
    fn choice(
        &self,
        id: &'static str,
        on: bool,
        labels: (&'static str, &'static str),
        set: fn(Prefs, bool) -> Prefs,
    ) -> impl IntoElement {
        h_flex()
            .gap_1p5()
            .children(
                [(true, labels.0), (false, labels.1)]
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
                                    let next = set(d.prefs.clone(), value);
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
        let prefs = d.prefs.clone();
        let minutes = prefs.idle_lock_minutes;
        let has_pin = d.desk_lock.read(cx).has_pin();
        let step = |id: &'static str, label: &'static str, by: i32| {
            let desk = self.desk.clone();
            let next = clamp_idle_minutes(i32::from(minutes) + by);
            let prefs = prefs.clone();
            Button::new(id)
                .small()
                .label(label)
                .disabled(next == minutes)
                .on_click(move |_, _, cx| {
                    desk.update(cx, |d, cx| {
                        d.set_prefs(
                            Prefs {
                                idle_lock_minutes: next,
                                ..prefs.clone()
                            },
                            cx,
                        );
                    });
                })
        };
        let presets = h_flex().gap_1p5().children(IDLE_PRESETS.iter().map(|&m| {
            let desk = self.desk.clone();
            let prefs = prefs.clone();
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
                                ..prefs.clone()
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

    fn profile(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let input = self.name_input(window, cx);
        let theme = cx.theme().clone();
        let d = self.desk.read(cx);
        let profile = settings_panel::profile(&d.prefs, d.practice.read(cx).mode());
        let has_pin = d.desk_lock.read(cx).has_pin();
        let desk = self.desk.clone();
        let identity = h_flex()
            .gap_3()
            .items_center()
            .p_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .child(avatar(&profile.initial, px(40.), cx))
            .child(
                v_flex()
                    .min_w_0()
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
            );
        let name = v_flex()
            .gap_1p5()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().w(px(260.)).child(Input::new(&input).small()))
                    .child(
                        Button::new("save-name")
                            .small()
                            .label(w::SAVE_NAME)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.save_name(window, cx)),
                            ),
                    ),
            )
            .when_some(self.name_note, |this, text| this.child(note(text, cx)))
            .child(note(w::DISPLAY_NAME_DETAIL, cx));
        let mode = v_flex()
            .gap_1p5()
            .child(
                h_flex().child(
                    Chip::new(
                        "settings-mode-chip",
                        profile.mode,
                        theme.warning,
                        theme.warning_foreground,
                    )
                    .tooltip(profile.mode_detail),
                ),
            )
            .child(note(profile.mode_detail, cx))
            .child(note(w::MODE_DETAIL, cx));
        // Shown, never offered: there is no control that opens Live here.
        let live = v_flex()
            .gap_1p5()
            .child(
                div()
                    .id("live-lock")
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(profile.live_lock),
            )
            .child(note(w::LIVE_LOCKED_DETAIL, cx));
        let session = v_flex()
            .gap_1p5()
            .child(
                h_flex().child(
                    Button::new("settings-lock")
                        .small()
                        .label(desk::LOCK)
                        .tooltip(desk::LOCK_DETAIL)
                        .disabled(!has_pin)
                        .on_click(move |_, _, cx| desk.update(cx, |d, cx| d.lock(cx))),
                ),
            )
            .when(!has_pin, |this| this.child(note(w::SESSION_NO_PIN, cx)));
        v_flex()
            .gap_4()
            .child(identity)
            .child(field(w::DISPLAY_NAME, name, cx))
            .child(field(w::MODE, mode, cx))
            .child(field(w::LIVE_ORDERS, live, cx))
            .child(field(w::SESSION, session, cx))
    }

    fn window_section(&self, cx: &App) -> impl IntoElement {
        let d = self.desk.read(cx);
        let to_tray = d.prefs.close_to_tray;
        let tray = d.tray_shown();
        v_flex().gap_4().child(field(
            w::ON_CLOSE,
            v_flex()
                .gap_1p5()
                .child(self.choice(
                    "close-to-tray",
                    to_tray,
                    (w::HIDE_TO_TRAY, w::ASK_TO_QUIT),
                    |prefs, on| Prefs {
                        close_to_tray: on,
                        ..prefs
                    },
                ))
                .child(note(w::ON_CLOSE_DETAIL, cx))
                .when(!tray, |this| this.child(note(w::NO_TRAY, cx))),
            cx,
        ))
    }

    fn risk(&self, cx: &App) -> impl IntoElement {
        v_flex()
            .gap_4()
            .child(field(
                w::DESK_LIMITS,
                v_flex()
                    .gap_1p5()
                    .child(rows(&settings_panel::desk_limits(), cx))
                    .child(note(w::DESK_LIMITS_DETAIL, cx)),
                cx,
            ))
            .child(engine_part(Section::Risk, cx))
    }

    fn data_desk_files(&self, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let layout = self.desk.read(cx).options.layout.clone();
        let files = settings_panel::desk_files(&layout);
        let list = v_flex()
            .id("desk-files")
            .children(files.into_iter().map(|(label, path)| {
                h_flex()
                    .py_1()
                    .gap_3()
                    .border_b_1()
                    .border_color(theme.border)
                    .text_sm()
                    .child(div().w(px(170.)).flex_none().child(label))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .font_family(theme.mono_font_family.clone())
                            .text_color(theme.muted_foreground)
                            .child(path.display().to_string()),
                    )
            }));
        field(
            w::DESK_FILES,
            v_flex()
                .gap_1p5()
                .child(list)
                .child(note(w::DESK_FILES_DETAIL, cx)),
            cx,
        )
        .into_any_element()
    }

    /// The desk's own files, then what the engine keeps, read only.
    fn data(&mut self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let files = self.data_desk_files(cx);
        let engine = self.data_section(cx);
        v_flex().gap_4().child(files).child(engine)
    }

    fn about(&self, cx: &App) -> impl IntoElement {
        v_flex()
            .gap_4()
            .child(
                h_flex().gap_3().items_center().child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(desk::APP_NAME),
                ),
            )
            .child(rows(&settings_panel::about(), cx))
            .child(note(w::ABOUT_DETAIL, cx))
    }
}

/// The round badge with a name's first letter, as the profile menu draws it.
pub fn avatar(initial: &str, size: Pixels, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(size)
        .rounded_full()
        .border_1()
        .border_color(theme.primary)
        .bg(theme.primary.opacity(0.15))
        .text_color(theme.primary)
        .font_weight(FontWeight::BOLD)
        .child(initial.to_owned())
}

/// Read-only lines: a label and its value.
fn rows(rows: &[Row], cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    v_flex().children(rows.iter().map(|row| {
        h_flex()
            .py_1()
            .gap_3()
            .border_b_1()
            .border_color(theme.border)
            .text_sm()
            .child(
                div()
                    .w(px(240.))
                    .flex_none()
                    .text_color(theme.muted_foreground)
                    .child(row.label),
            )
            .child(div().flex_1().min_w_0().child(row.value.clone()))
    }))
}

/// An engine section's settings, each marked as set in the engine for now,
/// under the note that says nothing here changes them yet.
fn engine_part(section: Section, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let list = v_flex()
        .id(SharedString::from(format!("engine-{}", section.name())))
        .children(section.engine_settings().iter().map(|&label| {
            h_flex()
                .py_1()
                .gap_3()
                .border_b_1()
                .border_color(theme.border)
                .text_sm()
                .child(div().flex_1().min_w_0().child(label))
                .child(
                    div()
                        .flex_none()
                        .px_1p5()
                        .rounded(theme.radius)
                        .bg(theme.muted)
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(w::IN_THE_ENGINE),
                )
        }));
    let body = v_flex()
        .gap_1p5()
        .child(note(w::ENGINE_NOTE, cx))
        .child(list);
    match section.engine_heading() {
        Some(heading) => field(heading, body, cx).into_any_element(),
        None => body.into_any_element(),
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

impl SettingsView {
    /// The window's contents, which [`Render::render`] frames in Practice.
    fn content(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let appearance = *self.desk.read(cx).appearance.read(cx);
        let page = colour::background(appearance.palette().page);
        let theme = cx.theme().clone();
        let current = self.section(cx);
        let mut nav = v_flex()
            .id("settings-sections")
            .w(px(190.))
            .flex_none()
            .p_3()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(theme.border);
        for (group, sections) in settings_panel::grouped() {
            nav = nav.child(
                div()
                    .when(group != Group::Account, |this| this.pt_3())
                    .pb_1()
                    .px_2()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted_foreground)
                    .child(group.name()),
            );
            for section in sections {
                let index = Section::ALL.iter().position(|&s| s == section).unwrap_or(0);
                let chosen = section == current;
                nav = nav.child(
                    div()
                        .id(("section", index))
                        .w_full()
                        .px_2()
                        .py(px(3.))
                        .rounded(theme.radius)
                        .cursor_pointer()
                        .text_sm()
                        .hover(|this| this.bg(theme.muted))
                        .when(chosen, |this| {
                            this.bg(theme.muted).font_weight(FontWeight::SEMIBOLD)
                        })
                        .child(section.name())
                        .on_click(cx.listener(move |this, _, _, cx| this.show(section, cx))),
                );
            }
        }
        let body: AnyElement = match current {
            Section::Profile => self.profile(window, cx).into_any_element(),
            Section::PinLock => self.pin_lock(cx).into_any_element(),
            Section::Security | Section::Practice => engine_part(current, cx).into_any_element(),
            Section::Brokers => self.brokers_section(cx),
            Section::Appearance => self.appearance(cx).into_any_element(),
            Section::Shortcuts => self.shortcuts(cx).into_any_element(),
            Section::Sounds => self.sounds(cx).into_any_element(),
            Section::Window => self.window_section(cx).into_any_element(),
            Section::Risk => self.risk(cx).into_any_element(),
            Section::Data => self.data(cx).into_any_element(),
            Section::System => self.system_section(window, cx),
            Section::Logs => self.logs(cx).into_any_element(),
            Section::About => self.about(cx).into_any_element(),
        };
        let owner = current.owner();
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
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_lg()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(current.name()),
                            )
                            .when(owner == Owner::Engine, |this| {
                                this.child(
                                    div()
                                        .px_1p5()
                                        .rounded(theme.radius)
                                        .bg(theme.muted)
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(w::IN_THE_ENGINE),
                                )
                            }),
                    )
                    .child(body),
            )
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.desk.read(cx).appearance.read(cx).look.theme;
        let look = crate::practice_frame::current(theme, cx);
        let content = self.content(window, cx).into_any_element();
        crate::practice_frame::frame(content, look)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_window_opens_on_appearance_and_lists_every_section() {
        assert_eq!(Section::FIRST.name(), desk::APPEARANCE);
        let listed: usize = settings_panel::grouped().iter().map(|(_, s)| s.len()).sum();
        assert_eq!(listed, Section::ALL.len());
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
