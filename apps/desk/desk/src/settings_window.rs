//! The Settings window: FlintTrade's one settings panel, with the sections
//! grouped as Account, Preferences, Trading and Data and system. The
//! sections and what each shows are data in [`crate::settings_panel`];
//! this module puts them on the window's page.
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
//! The rest is the engine's. Security ([`security`]) changes the password,
//! the PIN and the authenticator with the password in use. Practice
//! ([`practice`]) changes the money Practice starts with and starts it
//! again. Risk and safety ([`risk`]) shows the engine's order
//! limits and changes them with the PIN. System also reads the engine on this computer once signed in
//! ([`system`], through [`crate::engine`]): its health, order latency and
//! audit log, read only. Brokers reads it too ([`brokers`]): the broker
//! accounts, whether each is signed in, the brokers FlintTrade has adapters
//! for and their rate limits, with account ids masked; it signs an account
//! in, signs it in again and removes it ([`broker_sign_in`]). Data
//! reads it too ([`data`]): the engine's stores and disk, tick capture, the
//! local price store and the recorded datasets, read only. Backup, Updates
//! and Problem reports ([`upkeep`]) look after FlintTrade itself: an
//! encrypted backup and its restore, a new version and the way back, and
//! reports the user reads before they go.
//!
//! The window's contents are an NSH page ([`crate::screen_host`]) inside
//! the GPUI Kit window, which keeps its Practice frame and its Close
//! shortcut: the groups' sections down its side, beside the section shown.
//! The view keeps every setting, read and box, and works out the page, and
//! a press on the page comes back here.

use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Column, Table},
    page::{Control, Field, Look as ButtonLook, MenuGroup, MenuItem, Page},
};
use flinttrade_view::{
    theme::{InterfaceFace, LinkColour, MoveColours, NumbersFace, TextSize, ThemeId},
    words::{self, desk, settings as w, voice},
};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

mod ai;
mod approve;
mod broker_sign_in;
mod brokerage;
mod brokers;
mod data;
mod kill;
mod models;
mod practice;
mod risk;
mod security;
mod system;
mod upkeep;

use ai::AiForm;
use brokers::BrokersRead;
use data::DataRead;
use kill::KillForm;
use models::ModelsForm;
use practice::PracticeForm;
use risk::RiskForm;
use security::SecurityForm;
use system::SystemForm;
use upkeep::UpkeepForm;

use crate::{
    app::Desk,
    logbook,
    page::{Builder, button, column, note},
    screen_host::{self, Mount, ScreenPanel},
    settings::{Look, Prefs, clamp_idle_minutes},
    settings_panel::{self, NameEdit, Owner, Row, Section},
    shortcuts::{self, CloseSettings, SETTINGS_CONTEXT},
    sign_in_window,
    sound::Cue,
    voice::Aloud,
};

/// The idle-lock lengths offered as one-click choices, in minutes.
pub const IDLE_PRESETS: [u16; 5] = [5, 15, 30, 60, 120];

/// What the window's boxes, buttons and tabs post.
mod press {
    pub const SECTION: &str = "section:";
    pub const NAME: &str = "name";
    pub const SAVE_NAME: &str = "save-name";
    pub const LOCK: &str = "lock";
    pub const IDLE_LESS: &str = "idle-less";
    pub const IDLE_MORE: &str = "idle-more";
    pub const IDLE: &str = "idle:";
    pub const LOOK: &str = "look:";
    pub const PREF: &str = "pref:";
    /// Changing a shortcut's keys; what follows is its name.
    pub const KEYS: &str = "keys:";
    pub const USUAL_KEYS: &str = "usual-keys";
    pub const SOUND: &str = "sound:";
    pub const ALOUD: &str = "aloud:";
    pub const HEAR: &str = "hear";
    pub const COPY_PATH: &str = "copy-path";
    pub const OPEN_FOLDER: &str = "open-folder";
    pub const OPEN_SYSTEM: &str = "open-system";
    pub const BROKERS_REFRESH: &str = "brokers-refresh";
    pub const BROKER: &str = "broker:";
    pub const BROKER_FIELD: &str = "broker-box:";
    pub const BROKERAGE: &str = "brokerage:";
    /// Approving the sale of shares held; what follows is `approve`'s.
    pub const APPROVE: &str = "approve-selling:";
    pub const BROKERAGE_FIELD: &str = "brokerage-box:";
    pub const DATA_REFRESH: &str = "data-refresh";
    pub const RECORDER: &str = "recorder:";
    pub const LIMIT: &str = "limit:";
    pub const LIMITS_PIN: &str = "limits-pin";
    pub const SAVE_LIMITS: &str = "save-limits";
    pub const PAUSE: &str = "pause-account:";
    pub const RESUME: &str = "resume-account:";
    pub const RESUME_PIN: &str = "resume-pin";
    pub const AI: &str = "ai-live:";
    pub const AI_PIN: &str = "ai-live-pin";
    pub const AI_GIVE: &str = "ai-live-give";
    pub const AI_STOP: &str = "ai-live-stop";
    pub const KILL_PIN: &str = "kill-pin";
    pub const KILL_OFF: &str = "kill-off";
    pub const SECURITY: &str = "security:";
    pub const SECURITY_CHANGE_PASSWORD: &str = "security:password";
    pub const SECURITY_CHANGE_PIN: &str = "security:pin";
    pub const SECURITY_CHANGE_APP: &str = "security:app";
    pub const SECURITY_SEND: &str = "security:send";
    pub const SECURITY_CANCEL: &str = "security:cancel";
    pub const SECURITY_FIELD: &str = "security-box:";
    pub const SECURITY_PASSWORD: &str = "security-box:password";
    pub const SECURITY_CODE: &str = "security-box:code";
    pub const SECURITY_NEW: &str = "security-box:new";
    pub const SECURITY_AGAIN: &str = "security-box:again";
    pub const PRACTICE: &str = "practice:";
    pub const PRACTICE_MONEY: &str = "practice-money-box";
    pub const PRACTICE_MONEY_SAVE: &str = "practice:save";
    pub const PRACTICE_AGAIN: &str = "practice:again";
    pub const PRACTICE_CLEAR: &str = "practice:clear";
    pub const PRACTICE_KEEP: &str = "practice:keep";
    pub const ENGINE_SIGN_OUT: &str = "engine-sign-out";
    pub const ENGINE_REFRESH: &str = "engine-refresh";
    pub const SET_UP: &str = "set-up";
    pub const MAKER: &str = "maker";
    pub const UPKEEP: &str = "upkeep:";
    pub const UPKEEP_FIELD: &str = "upkeep-box:";
    pub const MODELS: &str = "models:";
    pub const MODELS_FIELD: &str = "models-box:";
}

/// The desk's own on-or-off settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pref {
    ScalperHotkeys,
    Sounds,
    CloseToTray,
    KeepAwake,
}

impl Pref {
    const ALL: [Self; 4] = [
        Self::ScalperHotkeys,
        Self::Sounds,
        Self::CloseToTray,
        Self::KeepAwake,
    ];

    const fn get(self, prefs: &Prefs) -> bool {
        match self {
            Self::ScalperHotkeys => prefs.scalper_hotkeys,
            Self::Sounds => prefs.sounds,
            Self::CloseToTray => prefs.close_to_tray,
            Self::KeepAwake => prefs.keep_awake,
        }
    }

    fn set(self, prefs: Prefs, on: bool) -> Prefs {
        match self {
            Self::ScalperHotkeys => Prefs {
                scalper_hotkeys: on,
                ..prefs
            },
            Self::Sounds => Prefs {
                sounds: on,
                ..prefs
            },
            Self::CloseToTray => Prefs {
                close_to_tray: on,
                ..prefs
            },
            Self::KeepAwake => Prefs {
                keep_awake: on,
                ..prefs
            },
        }
    }

    fn index(self) -> usize {
        Self::ALL.iter().position(|&p| p == self).unwrap_or(0)
    }
}

/// The look's parts a row of choices sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LookPart {
    Theme,
    Moves,
    Amounts,
    TextSize,
    Interface,
    Numbers,
    Link,
}

impl LookPart {
    const ALL: [Self; 7] = [
        Self::Theme,
        Self::Moves,
        Self::Amounts,
        Self::TextSize,
        Self::Interface,
        Self::Numbers,
        Self::Link,
    ];

    /// How many choices it has.
    const fn len(self) -> usize {
        match self {
            Self::Theme => ThemeId::ALL.len(),
            Self::Moves => MoveColours::ALL.len(),
            Self::Amounts => 2,
            Self::TextSize => TextSize::ALL.len(),
            Self::Interface => InterfaceFace::ALL.len(),
            Self::Numbers => NumbersFace::ALL.len(),
            Self::Link => LinkColour::ALL.len(),
        }
    }

    /// `look` with choice `i` of this part, and that choice's name.
    fn choice(self, look: Look, i: usize) -> Option<(Look, &'static str)> {
        Some(match self {
            Self::Theme => {
                let theme = *ThemeId::ALL.get(i)?;
                (Look { theme, ..look }, words::theme(theme))
            }
            Self::Moves => {
                let move_colours = *MoveColours::ALL.get(i)?;
                (
                    Look {
                        move_colours,
                        ..look
                    },
                    words::move_colours(move_colours),
                )
            }
            Self::Amounts => {
                let hide_amounts = *[false, true].get(i)?;
                (
                    Look {
                        hide_amounts,
                        ..look
                    },
                    if hide_amounts { desk::ON } else { desk::OFF },
                )
            }
            Self::TextSize => {
                let text_size = *TextSize::ALL.get(i)?;
                (Look { text_size, ..look }, words::text_size(text_size))
            }
            Self::Interface => {
                let interface_face = *InterfaceFace::ALL.get(i)?;
                (
                    Look {
                        interface_face,
                        ..look
                    },
                    words::interface_face(interface_face),
                )
            }
            Self::Numbers => {
                let numbers_face = *NumbersFace::ALL.get(i)?;
                (
                    Look {
                        numbers_face,
                        ..look
                    },
                    words::numbers_face(numbers_face),
                )
            }
            Self::Link => {
                let link_colour = *LinkColour::ALL.get(i)?;
                (
                    Look {
                        link_colour,
                        ..look
                    },
                    words::link_colour(link_colour),
                )
            }
        })
    }

    fn index(self) -> usize {
        Self::ALL.iter().position(|&p| p == self).unwrap_or(0)
    }
}

/// The Settings window's root view. The section it shows is kept on the
/// desk ([`Desk::settings_section`]), so the profile menu can open it on one.
pub struct SettingsView {
    desk: Entity<Desk>,
    copied: bool,
    /// The display name as typed.
    name: String,
    /// Moves when the name box should take [`Self::name`] again.
    name_reset: u64,
    /// What saving the name last said.
    name_note: Option<&'static str>,
    focus: FocusHandle,
    /// The System section's sign-in form and reading loop.
    system: SystemForm,
    /// What the Brokers section read, and its reading loop.
    brokers: BrokersRead,
    /// The broker sign-in or removal being done there.
    sign_in: Option<broker_sign_in::SignIn>,
    /// The account whose brokerage is shown there.
    brokerage: Option<brokerage::Rates>,
    /// The account whose sales are being approved there.
    approving: Option<approve::Approving>,
    /// What the Data section read, and its reading loop.
    data: DataRead,
    /// What was typed over the order limits in Risk and safety.
    risk: RiskForm,
    /// What was read and chosen for AI's Live permission.
    ai: AiForm,
    /// What was typed to turn the kill switch off.
    kill: KillForm,
    /// What is typed and answered in Security.
    security: SecurityForm,
    /// The same in Practice.
    practice: PracticeForm,
    /// What was read and typed in Backup, Updates and Problem reports.
    upkeep: UpkeepForm,
    /// The shortcut whose new keys are waited for.
    catching: Option<String>,
    /// Hears the keys before anything else does, while they are waited for.
    catcher: Option<Subscription>,
    /// Why the last keys were not taken.
    keys_note: Option<String>,
    /// What was read and typed in AI models.
    models: ModelsForm,
    /// Its NSH surface, made on the first draw.
    mount: Option<Mount>,
    _subs: Vec<Subscription>,
}

impl SettingsView {
    /// The Settings window on the running desk, opening on the section the
    /// desk asks for.
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let appearance = desk.read(cx).appearance.clone();
        let desk_lock = desk.read(cx).desk_lock.clone();
        let engine = desk.read(cx).engine.clone();
        let practice = desk.read(cx).practice.clone();
        let account = desk.read(cx).account.clone();
        let subs = vec![
            cx.observe(&practice, |this, _, cx| {
                this.sync_risk(cx);
                cx.notify();
            }),
            cx.observe(&desk, |this, _, cx| {
                this.sync_system_poll(cx);
                this.sync_brokers_poll(cx);
                this.sync_data_poll(cx);
                this.sync_ai(cx);
                this.sync_risk(cx);
                this.sync_security(cx);
                this.sync_practice(cx);
                this.sync_upkeep(cx);
                this.sync_models(cx);
                cx.notify();
            }),
            cx.observe(&account, |_, _, cx| cx.notify()),
            cx.observe(&engine, |this, _, cx| {
                this.follow_security(cx);
                this.follow_brokers(cx);
                this.follow_ai(cx);
                this.follow_data(cx);
                this.follow_upkeep(cx);
                this.follow_models(cx);
                cx.notify();
            }),
            cx.observe(&appearance, |_, _, cx| cx.notify()),
            cx.observe(&desk_lock, |this, _, cx| {
                this.lock_sign_in(cx);
                this.lock_upkeep(cx);
                this.lock_models(cx);
                cx.notify();
            }),
        ];
        let name = desk.read(cx).prefs.display_name.clone();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut this = Self {
            desk,
            copied: false,
            name,
            name_reset: 0,
            name_note: None,
            focus,
            system: SystemForm::new(),
            brokers: BrokersRead::default(),
            sign_in: None,
            brokerage: None,
            approving: None,
            data: DataRead::default(),
            risk: RiskForm::new(),
            ai: AiForm::new(),
            kill: KillForm::new(),
            security: SecurityForm::new(),
            practice: PracticeForm::default(),
            upkeep: UpkeepForm::new(),
            catching: None,
            catcher: None,
            keys_note: None,
            models: ModelsForm::new(),
            mount: None,
            _subs: subs
                .into_iter()
                .chain(crate::practice_frame::follow(cx))
                .collect(),
        };
        this.sync_system_poll(cx);
        this.sync_brokers_poll(cx);
        this.sync_data_poll(cx);
        this.sync_ai(cx);
        this.sync_risk(cx);
        this.sync_security(cx);
        this.sync_practice(cx);
        this.sync_upkeep(cx);
        this.sync_models(cx);
        this
    }

    /// Waits for the new keys of the shortcut `name`.
    fn catch_keys(&mut self, name: &str, cx: &mut Context<'_, Self>) {
        self.keys_note = None;
        self.catching = Some(name.to_owned());
        let this = cx.entity().downgrade();
        self.catcher = Some(cx.intercept_keystrokes(move |event, _, cx| {
            let keystroke = event.keystroke.clone();
            let taken = this.update(cx, |this, cx| this.caught(&keystroke, cx));
            // The keys do nothing else, above all not what they were for.
            if taken.is_ok_and(|taken| taken) {
                cx.stop_propagation();
            }
        }));
        cx.notify();
    }

    fn stop_catching(&mut self) {
        self.catching = None;
        self.catcher = None;
    }

    /// Takes the keys pressed while they are waited for; `true` when they
    /// were.
    fn caught(&mut self, pressed: &Keystroke, cx: &mut Context<'_, Self>) -> bool {
        let Some(name) = self.catching.clone() else {
            return false;
        };
        let Some(keys) = shortcuts::keys_of(pressed) else {
            return true;
        };
        if keys == "escape" {
            self.stop_catching();
            cx.notify();
            return true;
        }
        let mut prefs = self.desk.read(cx).prefs.clone();
        self.keys_note = shortcuts::problem(&keys, &name, &prefs.shortcuts);
        if self.keys_note.is_none() {
            self.stop_catching();
            prefs.shortcuts.insert(name, keys);
            self.desk.update(cx, |d, cx| d.set_prefs(prefs, cx));
        }
        cx.notify();
        true
    }

    fn section(&self, cx: &App) -> Section {
        self.desk.read(cx).settings_section
    }

    fn show(&mut self, section: Section, cx: &mut Context<'_, Self>) {
        self.copied = false;
        self.name_note = None;
        self.stop_catching();
        self.keys_note = None;
        self.desk.update(cx, |d, cx| {
            d.settings_section = section;
            cx.notify();
        });
        self.sync_system_poll(cx);
        self.sync_brokers_poll(cx);
        self.sync_data_poll(cx);
        self.sync_ai(cx);
        self.sync_risk(cx);
        self.sync_security(cx);
        self.sync_practice(cx);
        self.sync_upkeep(cx);
        self.sync_models(cx);
        cx.notify();
    }

    /// Saves the typed display name, tidied, or says why not.
    fn save_name(&mut self, cx: &mut Context<'_, Self>) {
        let prefs = self.desk.read(cx).prefs.clone();
        self.name_note = match settings_panel::edit_name(&prefs, &self.name) {
            NameEdit::Save(next) => {
                let tidied = next.display_name.clone();
                self.desk.update(cx, |d, cx| d.set_prefs(next, cx));
                self.name = tidied;
                self.name_reset += 1;
                Some(w::NAME_SAVED)
            }
            NameEdit::Unchanged => None,
            NameEdit::Refused(why) => Some(why),
        };
        cx.notify();
    }

    fn set_prefs(&self, next: impl FnOnce(Prefs) -> Prefs, cx: &mut Context<'_, Self>) {
        self.desk.update(cx, |d, cx| {
            let prefs = next(d.prefs.clone());
            d.set_prefs(prefs, cx);
        });
    }

    fn set_idle(&self, minutes: u16, cx: &mut Context<'_, Self>) {
        self.set_prefs(
            |prefs| Prefs {
                idle_lock_minutes: minutes,
                ..prefs
            },
            cx,
        );
    }

    fn copy_log_path(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(path) = self.desk.read(cx).log_path() {
            cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string()));
            self.copied = true;
            cx.notify();
        }
    }

    fn open_log_folder(&self, cx: &mut Context<'_, Self>) {
        let folder = self
            .desk
            .read(cx)
            .log_path()
            .and_then(|p| p.parent().map(std::path::Path::to_path_buf));
        if let Some(folder) = folder {
            logbook::note(&format!("settings: opening {}", folder.display()));
            cx.open_with_system(&folder);
        }
    }
}

/// A heading and the quiet line under it, if there is one.
fn section_heading(b: &mut Builder, id: &str, label: &str) {
    b.heading(id, label, None);
}

/// A row of choices, the one chosen shown so.
fn choices(items: impl IntoIterator<Item = (String, &'static str, bool)>) -> Vec<Control> {
    items
        .into_iter()
        .map(|(id, label, chosen)| {
            button(
                &id,
                label,
                if chosen {
                    ButtonLook::Primary
                } else {
                    ButtonLook::Outline
                },
                false,
            )
        })
        .collect()
}

/// A pair of choices for one of the desk's settings, the first meaning on.
fn pair(pref: Pref, on: bool, labels: (&'static str, &'static str)) -> Vec<Control> {
    choices([(true, labels.0), (false, labels.1)].map(|(value, label)| {
        (
            format!("{}{}:{}", press::PREF, pref.index(), u8::from(value)),
            label,
            value == on,
        )
    }))
}

/// Read-only lines: a label and its value.
fn rows(b: &mut Builder, id: &str, rows: &[Row]) {
    b.table(
        id,
        Table {
            columns: vec![column("", 240.0, false), column("", 200.0, true)],
            rows: rows
                .iter()
                .map(|r| {
                    vec![
                        Cell::toned(r.label, Tone::Muted),
                        Cell::plain(r.value.clone()),
                    ]
                })
                .collect(),
        },
    );
}

/// An engine section's settings, each marked as kept by the engine,
/// under the note that says nothing here changes them yet.
/// The menu down the window's side, with `current` shown.
fn menu(current: Section) -> Vec<MenuGroup> {
    settings_panel::grouped()
        .into_iter()
        .map(|(group, sections)| MenuGroup {
            title: group.name().to_owned(),
            items: sections
                .into_iter()
                .map(|section| MenuItem {
                    id: format!(
                        "{}{}",
                        press::SECTION,
                        Section::ALL.iter().position(|&s| s == section).unwrap_or(0)
                    ),
                    label: section.name().to_owned(),
                    chosen: section == current,
                })
                .collect(),
        })
        .collect()
}

fn engine_part(b: &mut Builder, section: Section) {
    let id = format!("engine-{}", section.name());
    if let Some(heading) = section.engine_heading() {
        b.heading(&format!("{id}-heading"), heading, None);
    }
    b.quiet(&format!("{id}-note"), w::ENGINE_NOTE).table(
        &id,
        Table {
            columns: vec![column("", 300.0, true), column("", 200.0, false)],
            rows: section
                .engine_settings()
                .iter()
                .map(|&label| {
                    vec![
                        Cell::plain(label),
                        Cell::toned(w::IN_THE_ENGINE, Tone::Muted),
                    ]
                })
                .collect(),
        },
    );
}

/// What stays in the terminal for now, listed so nobody looks for it here.
fn later(b: &mut Builder, id: &str, heading: &str, detail: &str, items: &[&str]) {
    b.heading(&format!("{id}-heading"), heading, None)
        .quiet(&format!("{id}-detail"), detail)
        .table(
            id,
            Table {
                columns: vec![column("", 300.0, true)],
                rows: items.iter().map(|&i| vec![Cell::plain(i)]).collect(),
            },
        );
}

impl SettingsView {
    fn profile(&self, b: &mut Builder, cx: &App) {
        let d = self.desk.read(cx);
        let profile = settings_panel::profile(&d.prefs, d.practice.read(cx).mode());
        let has_pin = d.desk_lock.read(cx).has_pin();
        b.heading("identity", &profile.name, None)
            .quiet("identity-status", profile.status_line());
        section_heading(b, "display-name", w::DISPLAY_NAME);
        b.field(
            press::NAME,
            Field {
                hint: w::DEFAULT_NAME.to_owned(),
                value: Some(self.name.clone()),
                submit: Some(press::SAVE_NAME.to_owned()),
                reset: self.name_reset,
                width: Some(260.0),
                ..Field::default()
            },
        )
        .controls(
            "save-name",
            vec![button(
                press::SAVE_NAME,
                w::SAVE_NAME,
                ButtonLook::Outline,
                false,
            )],
        );
        if let Some(text) = self.name_note {
            b.quiet("name-note", text);
        }
        b.quiet("display-name-detail", w::DISPLAY_NAME_DETAIL);
        section_heading(b, "mode", w::MODE);
        b.text("mode-chip", profile.mode, Tone::Warn)
            .quiet("mode-meaning", profile.mode_detail)
            .quiet("mode-detail", w::MODE_DETAIL);
        // Shown, never offered: there is no control that opens Live here.
        section_heading(b, "live", w::LIVE_ORDERS);
        b.text("live-lock", profile.live_lock, Tone::Plain)
            .quiet("live-detail", w::LIVE_LOCKED_DETAIL);
        section_heading(b, "session", w::SESSION);
        b.controls(
            "lock",
            vec![button(
                press::LOCK,
                desk::LOCK,
                ButtonLook::Outline,
                !has_pin,
            )],
        )
        .quiet("lock-detail", desk::LOCK_DETAIL);
        if !has_pin {
            b.quiet("session-no-pin", w::SESSION_NO_PIN);
        }
    }

    fn pin_lock(&self, b: &mut Builder, cx: &App) {
        let d = self.desk.read(cx);
        let minutes = d.prefs.idle_lock_minutes;
        let has_pin = d.desk_lock.read(cx).has_pin();
        let less = clamp_idle_minutes(i32::from(minutes) - 1);
        let more = clamp_idle_minutes(i32::from(minutes) + 1);
        section_heading(b, "idle", desk::IDLE_LOCK);
        b.controls(
            "idle-step",
            vec![
                button(
                    press::IDLE_LESS,
                    desk::LESS,
                    ButtonLook::Outline,
                    less == minutes,
                ),
                note(words::minutes(minutes), Tone::Plain),
                button(
                    press::IDLE_MORE,
                    desk::MORE,
                    ButtonLook::Outline,
                    more == minutes,
                ),
            ],
        )
        .controls(
            "idle-presets",
            IDLE_PRESETS
                .iter()
                .map(|&m| {
                    button(
                        &format!("{}{m}", press::IDLE),
                        &words::minutes(m),
                        if m == minutes {
                            ButtonLook::Primary
                        } else {
                            ButtonLook::Outline
                        },
                        false,
                    )
                })
                .collect(),
        )
        .quiet("idle-detail", desk::IDLE_LOCK_DETAIL);
        if !has_pin {
            b.quiet("idle-no-pin", desk::IDLE_LOCK_NO_PIN);
        }
    }

    fn appearance(&self, b: &mut Builder, cx: &App) {
        let look = self.desk.read(cx).appearance.read(cx).look;
        let row = |part: LookPart| {
            choices((0..part.len()).filter_map(|i| {
                part.choice(look, i).map(|(next, name)| {
                    (
                        format!("{}{}:{i}", press::LOOK, part.index()),
                        name,
                        next == look,
                    )
                })
            }))
        };
        for (part, id, label, detail) in [
            (LookPart::Theme, "theme", desk::THEME, None),
            (
                LookPart::Moves,
                "move-colours",
                desk::MOVE_COLOURS,
                Some(desk::MOVE_COLOURS_DETAIL),
            ),
            (LookPart::TextSize, "text-size", desk::TEXT_SIZE, None),
            (
                LookPart::Interface,
                "interface-face",
                desk::INTERFACE_TEXT,
                None,
            ),
            (
                LookPart::Numbers,
                "numbers-face",
                desk::NUMBERS_TEXT,
                Some(desk::TYPEFACE_DETAIL),
            ),
            (
                LookPart::Link,
                "link-colour",
                desk::LINK_COLOUR,
                Some(desk::LINK_COLOUR_DETAIL),
            ),
            (
                LookPart::Amounts,
                "hide-amounts",
                desk::HIDE_AMOUNTS,
                Some(desk::HIDE_AMOUNTS_DETAIL),
            ),
        ] {
            section_heading(b, &format!("{id}-heading"), label);
            b.controls(id, row(part));
            if let Some(detail) = detail {
                b.quiet(&format!("{id}-detail"), detail);
            }
        }
        b.quiet("appearance-detail", desk::APPEARANCE_DETAIL);
    }

    fn shortcuts(&self, b: &mut Builder, cx: &App) {
        let mac = cfg!(target_os = "macos");
        let hotkeys = self.desk.read(cx).prefs.scalper_hotkeys;
        let own = &self.desk.read(cx).prefs.shortcuts;
        section_heading(b, "scalper-hotkeys", desk::SCALPER_HOTKEYS);
        b.controls(
            "scalper-hotkeys-switch",
            pair(Pref::ScalperHotkeys, hotkeys, (desk::ON, desk::OFF)),
        )
        .quiet("scalper-hotkeys-detail", desk::SCALPER_HOTKEYS_DETAIL);
        // Over the list, which is longer than the window.
        section_heading(b, "change-keys", desk::SHORTCUTS);
        b.quiet("change-keys-detail", desk::CHANGE_KEYS_DETAIL);
        if let Some(note) = &self.keys_note {
            b.quiet("keys-note", note);
        }
        b.controls(
            "usual-keys",
            vec![button(
                press::USUAL_KEYS,
                desk::USUAL_KEYS,
                ButtonLook::Outline,
                own.is_empty(),
            )],
        );
        b.table(
            "shortcut-list",
            Table {
                columns: vec![
                    Column {
                        numbers: true,
                        ..column(desk::KEYS, 180.0, false)
                    },
                    column(desk::ACTION, 260.0, true),
                    column("", 150.0, false),
                ],
                rows: shortcuts::SHORTCUTS
                    .iter()
                    .map(|s| {
                        vec![
                            Cell::plain(shortcuts::display(s.keys_in(own), mac)),
                            Cell::plain(s.what),
                            s.name()
                                .filter(|_| s.editable())
                                .map_or_else(Cell::default, |name| {
                                    let waiting = self.catching.as_deref() == Some(name);
                                    Cell {
                                        press: Some(format!("{}{name}", press::KEYS)),
                                        ..Cell::plain(if waiting {
                                            desk::PRESS_KEYS
                                        } else {
                                            desk::CHANGE_KEYS
                                        })
                                    }
                                }),
                        ]
                    })
                    .collect(),
            },
        );
    }

    fn sounds(&self, b: &mut Builder, cx: &App) {
        let d = self.desk.read(cx);
        let on = d.prefs.sounds;
        let available = d.sounds_available();
        section_heading(b, "sound-effects", desk::SOUND_EFFECTS);
        b.controls("sounds", pair(Pref::Sounds, on, (desk::ON, desk::OFF)))
            .quiet("sounds-detail", desk::SOUNDS_DETAIL)
            .quiet("safety-sound-detail", desk::SAFETY_SOUND_DETAIL);
        if !available {
            b.quiet("sounds-unavailable", desk::SOUNDS_UNAVAILABLE);
        }
        section_heading(b, "sound-preview", desk::SOUND_PREVIEW);
        b.controls(
            "sound-previews",
            Cue::ALL
                .iter()
                .enumerate()
                .map(|(i, cue)| {
                    button(
                        &format!("{}{i}", press::SOUND),
                        cue.name(),
                        ButtonLook::Outline,
                        !available,
                    )
                })
                .collect(),
        );
        section_heading(b, "aloud", voice::HEADING);
        b.controls(
            "aloud-choice",
            choices(Aloud::ALL.iter().enumerate().map(|(i, &choice)| {
                let name = match choice {
                    Aloud::Off => voice::OFF,
                    Aloud::Notices => voice::NOTICES,
                    Aloud::Everything => voice::EVERYTHING,
                };
                (
                    format!("{}{i}", press::ALOUD),
                    name,
                    choice == d.prefs.aloud,
                )
            })),
        )
        .quiet("aloud-detail", voice::DETAIL);
        let found = d.voice_available();
        if !found {
            b.quiet("aloud-unavailable", voice::UNAVAILABLE);
        }
        b.controls(
            "aloud-try",
            vec![button(press::HEAR, voice::TRY, ButtonLook::Outline, !found)],
        );
    }

    fn logs(&self, b: &mut Builder, cx: &App) {
        let d = self.desk.read(cx);
        let has_pin = d.desk_lock.read(cx).has_pin();
        let idle = d.prefs.idle_lock_minutes;
        section_heading(b, "log-file", desk::LOG_FILE);
        match d.log_path() {
            Some(path) => {
                let mut actions = vec![
                    button(
                        press::COPY_PATH,
                        desk::COPY_PATH,
                        ButtonLook::Outline,
                        false,
                    ),
                    button(
                        press::OPEN_FOLDER,
                        desk::OPEN_FOLDER,
                        ButtonLook::Outline,
                        path.parent().is_none(),
                    ),
                ];
                if self.copied {
                    actions.push(note(desk::PATH_COPIED, Tone::Muted));
                }
                b.add(
                    "log-path",
                    flinttrade_screens::tracking::page::Part::Text {
                        text: path.display().to_string(),
                        tone: Tone::Plain,
                        small: false,
                        mono: true,
                    },
                )
                .controls("log-actions", actions)
                .quiet("log-detail", desk::LOG_DETAIL);
            }
            None => {
                b.quiet("log-unavailable", desk::LOG_UNAVAILABLE);
            }
        }
        section_heading(b, "idle", desk::IDLE_LOCK);
        b.text("idle-minutes", words::minutes(idle), Tone::Plain);
        if !has_pin {
            b.quiet("idle-no-pin", desk::IDLE_LOCK_NO_PIN);
        }
    }

    fn window_section(&self, b: &mut Builder, cx: &App) {
        let d = self.desk.read(cx);
        let to_tray = d.prefs.close_to_tray;
        let tray = d.tray_shown();
        section_heading(b, "on-close", w::ON_CLOSE);
        b.controls(
            "close-to-tray",
            pair(
                Pref::CloseToTray,
                to_tray,
                (w::HIDE_TO_TRAY, w::ASK_TO_QUIT),
            ),
        )
        .quiet("on-close-detail", w::ON_CLOSE_DETAIL);
        if !tray {
            b.quiet("no-tray", w::NO_TRAY);
        }
        section_heading(b, "awake", w::AWAKE);
        b.controls(
            "keep-awake",
            pair(
                Pref::KeepAwake,
                d.prefs.keep_awake,
                (w::AWAKE_ON, w::AWAKE_OFF),
            ),
        )
        .quiet("awake-detail", w::AWAKE_DETAIL);
    }

    /// The desk's own files, then what the engine keeps, read only.
    fn data(&self, b: &mut Builder, cx: &App) {
        let layout = self.desk.read(cx).options.layout.clone();
        section_heading(b, "desk-files", w::DESK_FILES);
        b.table(
            "desk-files-rows",
            Table {
                columns: vec![
                    column("", 170.0, false),
                    Column {
                        numbers: true,
                        small: true,
                        ..column("", 300.0, true)
                    },
                ],
                rows: settings_panel::desk_files(&layout)
                    .into_iter()
                    .map(|(label, path)| {
                        vec![
                            Cell::plain(label),
                            Cell::toned(path.display().to_string(), Tone::Muted),
                        ]
                    })
                    .collect(),
            },
        )
        .quiet("desk-files-detail", w::DESK_FILES_DETAIL);
        self.data_page(b, cx);
    }

    fn about(b: &mut Builder) {
        b.heading("app-name", desk::APP_NAME, None);
        rows(b, "about-rows", &settings_panel::about());
        b.quiet("about-detail", w::ABOUT_DETAIL).controls(
            "maker-row",
            vec![button(press::MAKER, w::MAKER, ButtonLook::Outline, false)],
        );
    }

    /// The window's page: the groups' sections down its side, and the
    /// section shown.
    fn page(&self, cx: &App) -> Page {
        let current = self.section(cx);
        let mut b = Builder::window();
        b.place(current.name());
        b.menu(menu(current)).title("title", current.name());
        // The other sections of the engine's say how they stand themselves.
        let says = matches!(
            current,
            Section::Security
                | Section::Practice
                | Section::Risk
                | Section::Brokers
                | Section::Models
                | Section::Data
                | Section::System
                | Section::Backup
                | Section::Updates
                | Section::Reports
                | Section::Erase
        );
        if current.owner() == Owner::Engine && !says {
            b.quiet("in-the-engine", w::IN_THE_ENGINE);
        }
        match current {
            Section::Profile => self.profile(&mut b, cx),
            Section::PinLock => self.pin_lock(&mut b, cx),
            Section::Security => self.security_page(&mut b, cx),
            Section::Practice => self.practice_page(&mut b, cx),
            Section::Brokers => self.brokers_page(&mut b, cx),
            Section::Models => self.models_page(&mut b, cx),
            Section::Appearance => self.appearance(&mut b, cx),
            Section::Shortcuts => self.shortcuts(&mut b, cx),
            Section::Sounds => self.sounds(&mut b, cx),
            Section::Window => self.window_section(&mut b, cx),
            Section::Risk => self.risk_page(&mut b, cx),
            Section::Data => self.data(&mut b, cx),
            Section::System => self.system_page(&mut b, cx),
            Section::Backup | Section::Updates | Section::Reports | Section::Erase => {
                self.upkeep_page(&mut b, cx);
            }
            Section::Logs => self.logs(&mut b, cx),
            Section::About => Self::about(&mut b),
        }
        b.finish()
    }

    fn press(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        let parse = |rest: &str| rest.parse::<usize>().ok();
        if let Some(i) = id.strip_prefix(press::SECTION) {
            if let Some(&s) = parse(i).and_then(|i| Section::ALL.get(i)) {
                self.show(s, cx);
            }
        } else if let Some(rest) = id.strip_prefix(press::LOOK) {
            let mut parts = rest.split(':');
            let part = parts
                .next()
                .and_then(parse)
                .and_then(|i| LookPart::ALL.get(i));
            let choice = parts.next().and_then(parse);
            if let (Some(&part), Some(i)) = (part, choice) {
                let look = self.desk.read(cx).appearance.read(cx).look;
                if let Some((next, _)) = part.choice(look, i) {
                    self.desk.update(cx, |d, cx| d.set_look(next, cx));
                }
            }
        } else if let Some(name) = id.strip_prefix(press::KEYS) {
            if self.catching.as_deref() == Some(name) {
                self.stop_catching();
                cx.notify();
            } else {
                self.catch_keys(name, cx);
            }
        } else if id == press::USUAL_KEYS {
            self.stop_catching();
            self.keys_note = None;
            self.set_prefs(
                |prefs| Prefs {
                    shortcuts: shortcuts::OwnKeys::new(),
                    ..prefs
                },
                cx,
            );
            cx.notify();
        } else if let Some(rest) = id.strip_prefix(press::PREF) {
            let mut parts = rest.split(':');
            let pref = parts.next().and_then(parse).and_then(|i| Pref::ALL.get(i));
            let on = parts.next().map(|v| v == "1");
            if let (Some(&pref), Some(on)) = (pref, on)
                && pref.get(&self.desk.read(cx).prefs) != on
            {
                self.set_prefs(|prefs| pref.set(prefs, on), cx);
            }
        } else if let Some(m) = id.strip_prefix(press::IDLE) {
            if let Some(&m) = m
                .parse::<u16>()
                .ok()
                .and_then(|m| IDLE_PRESETS.iter().find(|&&p| p == m))
            {
                self.set_idle(m, cx);
            }
        } else if let Some(id) = id.strip_prefix(press::BROKER) {
            self.press_broker(id, cx);
        } else if let Some(id) = id.strip_prefix(press::BROKERAGE) {
            self.press_brokerage(id, cx);
        } else if let Some(id) = id.strip_prefix(press::APPROVE) {
            self.press_approve(id, cx);
        } else if let Some(id) = id.strip_prefix(press::UPKEEP) {
            self.press_upkeep(id, cx);
        } else if let Some(id) = id.strip_prefix(press::MODELS) {
            self.press_models(id, cx);
        } else if let Some(id) = id.strip_prefix(press::RECORDER) {
            self.press_recorder(id, cx);
        } else if let Some(choice) = id.strip_prefix(press::AI) {
            self.choose_ai(choice, cx);
        } else if let Some(i) = id.strip_prefix(press::ALOUD) {
            if let Some(&aloud) = parse(i).and_then(|i| Aloud::ALL.get(i)) {
                self.desk.update(cx, |d, cx| {
                    let prefs = Prefs {
                        aloud,
                        ..d.prefs.clone()
                    };
                    d.set_prefs(prefs, cx);
                });
            }
        } else if id.starts_with(press::SECURITY) {
            self.press_security(id, cx);
        } else if id.starts_with(press::PRACTICE) {
            self.press_practice(id, cx);
        } else if let Some(account) = id.strip_prefix(press::PAUSE) {
            self.pause_account(account.to_owned(), true, cx);
        } else if let Some(account) = id.strip_prefix(press::RESUME) {
            self.pause_account(account.to_owned(), false, cx);
        } else if let Some(i) = id.strip_prefix(press::SOUND) {
            if let Some(&cue) = parse(i).and_then(|i| Cue::ALL.get(i))
                && self.desk.read(cx).sounds_available()
            {
                self.desk.read(cx).preview(cue);
            }
        } else {
            let minutes = self.desk.read(cx).prefs.idle_lock_minutes;
            match id {
                press::HEAR => self.desk.read(cx).hear(),
                press::SAVE_NAME => self.save_name(cx),
                press::LOCK => {
                    if self.desk.read(cx).desk_lock.read(cx).has_pin() {
                        self.desk.update(cx, |d, cx| d.lock(cx));
                    }
                }
                press::IDLE_LESS => self.set_idle(clamp_idle_minutes(i32::from(minutes) - 1), cx),
                press::IDLE_MORE => self.set_idle(clamp_idle_minutes(i32::from(minutes) + 1), cx),
                press::COPY_PATH => self.copy_log_path(cx),
                press::OPEN_FOLDER => self.open_log_folder(cx),
                press::OPEN_SYSTEM => self.show(Section::System, cx),
                press::BROKERS_REFRESH => self.refresh_brokers(cx),
                press::DATA_REFRESH => self.refresh_data(cx),
                press::SAVE_LIMITS => self.save_limits(cx),
                press::AI_GIVE => self.give_ai(cx),
                press::AI_STOP => self.stop_ai(cx),
                press::KILL_OFF => self.turn_kill_off(cx),
                sign_in_window::press::SIGN_IN => self.submit_sign_in(cx),
                press::MAKER => cx.open_url(w::MAKER_SITE),
                press::SET_UP => self.desk.update(cx, |d, cx| d.open_first_run(cx)),
                press::ENGINE_SIGN_OUT => self.sign_out_engine(cx),
                press::ENGINE_REFRESH => {
                    let link = self.engine_link(cx);
                    if !link.read(cx).busy() {
                        link.update(cx, |l, cx| l.refresh(cx));
                    }
                }
                _ => {}
            }
        }
    }
}

impl ScreenPanel for SettingsView {
    fn screen(&self, cx: &App) -> Screen {
        Screen::Page(Box::new(self.page(cx)))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Field { id, mut text } => match id.as_str() {
                press::NAME => {
                    self.name = text;
                    if self.name_note.take().is_some() {
                        cx.notify();
                    }
                }
                sign_in_window::press::PASSWORD | sign_in_window::press::CODE => {
                    self.system.sign_in.typed(&id, &mut text);
                    // Sign in's rule follows what is typed.
                    cx.notify();
                }
                press::LIMITS_PIN => self.limits_pin_typed(text, cx),
                press::RESUME_PIN => self.resume_pin_typed(text, cx),
                press::AI_PIN => self.ai_pin_typed(text, cx),
                press::KILL_PIN => self.kill_pin_typed(text, cx),
                press::PRACTICE_MONEY => self.practice_money_typed(text, cx),
                id if id.starts_with(press::SECURITY_FIELD) => self.security_typed(id, text, cx),
                id => {
                    if let Some(name) = id.strip_prefix(press::LIMIT) {
                        self.limit_typed(name, &text, cx);
                    } else if let Some(name) = id.strip_prefix(press::BROKER_FIELD) {
                        self.broker_typed(name, text, cx);
                    } else if let Some(name) = id.strip_prefix(press::BROKERAGE_FIELD) {
                        self.brokerage_typed(name, text, cx);
                    } else if let Some(name) = id.strip_prefix(press::UPKEEP_FIELD) {
                        self.upkeep_typed(name, text, cx);
                    } else if let Some(name) = id.strip_prefix(press::MODELS_FIELD) {
                        self.models_typed(name, text, cx);
                    }
                }
            },
            Action::Press { id } => self.press(&id, cx),
            _ => {}
        }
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

impl Focusable for SettingsView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let appearance = self.desk.read(cx).appearance.clone();
        let theme = appearance.read(cx).look.theme;
        let look = crate::practice_frame::current(theme, cx);
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(self, &mut mount, &appearance, desk::SETTINGS, window, cx);
        self.mount = mount;
        let content = div()
            .id("settings")
            .key_context(SETTINGS_CONTEXT)
            .track_focus(&self.focus)
            .on_action(|_: &CloseSettings, window, _| window.remove_window())
            .size_full()
            .child(shown)
            .into_any_element();
        crate::practice_frame::frame(content, look)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_screens::tracking::page::Part as Block;

    #[::core::prelude::v1::test]
    fn the_window_opens_on_appearance_and_lists_every_section() {
        assert_eq!(Section::FIRST.name(), desk::APPEARANCE);
        let listed: usize = settings_panel::grouped().iter().map(|(_, s)| s.len()).sum();
        assert_eq!(listed, Section::ALL.len());
        for shown in Section::ALL {
            let chosen: Vec<String> = menu(shown)
                .into_iter()
                .flat_map(|group| group.items)
                .filter(|item| item.chosen)
                .map(|item| item.label)
                .collect();
            assert_eq!(chosen, [shown.name()]);
        }
    }

    #[::core::prelude::v1::test]
    fn about_links_to_who_makes_it() {
        let mut b = Builder::window();
        SettingsView::about(&mut b);
        let page = serde_json::to_value(b.finish()).expect("json");
        let row = page["blocks"]
            .as_array()
            .and_then(|blocks| blocks.last())
            .expect("a block")
            .to_string();
        assert!(row.contains(press::MAKER) && row.contains("by churtlabs"));
        assert!(w::MAKER_SITE.starts_with("https://"));
    }

    #[::core::prelude::v1::test]
    fn the_presets_sit_inside_the_idle_bounds() {
        for m in IDLE_PRESETS {
            assert_eq!(clamp_idle_minutes(i32::from(m)), m);
        }
        assert!(IDLE_PRESETS.contains(&crate::settings::IDLE_LOCK_DEFAULT));
        assert!(IDLE_PRESETS.windows(2).all(|w| w[0] < w[1]));
    }

    #[::core::prelude::v1::test]
    fn every_look_choice_sets_only_its_own_part() {
        let look = Look::default();
        for part in LookPart::ALL {
            for i in 0..part.len() {
                let (next, name) = part.choice(look, i).expect("a choice");
                assert!(!name.is_empty());
                let same = |a: Look, b: Look| match part {
                    LookPart::Theme => {
                        Look {
                            theme: b.theme,
                            ..a
                        } == b
                    }
                    LookPart::Moves => {
                        Look {
                            move_colours: b.move_colours,
                            ..a
                        } == b
                    }
                    LookPart::Amounts => {
                        Look {
                            hide_amounts: b.hide_amounts,
                            ..a
                        } == b
                    }
                    LookPart::TextSize => {
                        Look {
                            text_size: b.text_size,
                            ..a
                        } == b
                    }
                    LookPart::Interface => {
                        Look {
                            interface_face: b.interface_face,
                            ..a
                        } == b
                    }
                    LookPart::Numbers => {
                        Look {
                            numbers_face: b.numbers_face,
                            ..a
                        } == b
                    }
                    LookPart::Link => {
                        Look {
                            link_colour: b.link_colour,
                            ..a
                        } == b
                    }
                };
                assert!(same(look, next));
            }
            assert!(part.choice(look, part.len()).is_none());
        }
    }

    #[::core::prelude::v1::test]
    fn each_switch_sets_only_its_own_setting() {
        let prefs = Prefs::default();
        for pref in Pref::ALL {
            for on in [true, false] {
                let next = pref.set(prefs.clone(), on);
                assert_eq!(pref.get(&next), on);
                for other in Pref::ALL.into_iter().filter(|&p| p != pref) {
                    assert_eq!(other.get(&next), other.get(&prefs));
                }
            }
        }
    }

    #[::core::prelude::v1::test]
    fn an_engine_section_marks_each_setting_and_changes_nothing() {
        let mut b = Builder::window();
        engine_part(&mut b, Section::Risk);
        let page = b.finish();
        let table = page
            .blocks
            .iter()
            .find_map(|b| match &b.part {
                Block::Table { table } => Some(table),
                _ => None,
            })
            .expect("the settings");
        assert_eq!(table.rows.len(), Section::Risk.engine_settings().len());
        assert!(table.rows.iter().all(|r| r[1].text == w::IN_THE_ENGINE));
        assert!(table.rows.iter().flatten().all(|c| c.press.is_none()));
    }
}
