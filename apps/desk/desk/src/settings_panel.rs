//! The Settings panel as data: its groups and sections, who owns each one,
//! and what each section shows, with no UI code.
//!
//! This is FlintTrade's one settings panel, which takes over from the
//! 19-section Settings page and its profile manager. The desk owns the
//! sections it can keep in its own settings file (the profile's name, the
//! look, shortcuts and hotkeys, sounds, the window and tray, the idle lock
//! and the logs) and changes them here. The engine owns the rest (security,
//! risk limits, Practice, brokers, its data and its health): until the desk
//! reads them from the engine, those sections list what they will hold,
//! each marked as set in the engine for now, and change nothing. The Live
//! lock is shown locked, with no control to open it.
//!
//! The window that draws this is [`crate::settings_window`]; the profile
//! menu in the top bar opens it.

use std::path::{Path, PathBuf};

use flinttrade_core::codes::Mode;
use flinttrade_view::{
    en_in,
    words::{self, desk, settings as w, top_bar},
};

use crate::{gpu::GpuCheck, order_gate, safety_view::SafetyView, settings, video, watchlist};

/// The release this desk was built from, as the repository's `VERSION`
/// file says it, without its leading `v`.
pub const RELEASE: &str = {
    let text = include_str!("../../../../VERSION").as_bytes();
    // Trim a leading `v` and a trailing new line at compile time.
    let start = if !text.is_empty() && text[0] == b'v' {
        1
    } else {
        0
    };
    let mut end = text.len();
    while end > start && (text[end - 1] == b'\n' || text[end - 1] == b'\r' || text[end - 1] == b' ')
    {
        end -= 1;
    }
    match std::str::from_utf8(text.split_at(end).0.split_at(start).1) {
        Ok(s) => s,
        Err(_) => "",
    }
};

/// The section list's groups, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    /// The profile, the PIN lock and security.
    Account,
    /// The look, shortcuts, sounds and the window.
    Preferences,
    /// Risk and safety, Practice and brokers.
    Trading,
    /// Data, the system, logs and About.
    System,
}

impl Group {
    /// Every group, in the order the list shows them.
    pub const ALL: [Self; 4] = [
        Self::Account,
        Self::Preferences,
        Self::Trading,
        Self::System,
    ];

    /// The group's heading.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Account => w::GROUP_ACCOUNT,
            Self::Preferences => w::GROUP_PREFERENCES,
            Self::Trading => w::GROUP_TRADING,
            Self::System => w::GROUP_SYSTEM,
        }
    }
}

/// Who keeps a section's settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    /// The desk, in its own files; changed here.
    Desk,
    /// The engine; shown here read-only until the desk reads them from it.
    Engine,
}

/// The Settings sections, in the order the window lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    /// The display name, the mode, the Live lock and Lock.
    Profile,
    /// The idle lock.
    PinLock,
    /// The password, the PIN and the authenticator (the engine's).
    Security,
    /// Theme, text size, typefaces and link colour.
    Appearance,
    /// The scalper hotkeys and the keyboard shortcuts.
    Shortcuts,
    /// The sounds.
    Sounds,
    /// What closing the window does.
    Window,
    /// The desk order gate's limits and the engine's risk limits.
    Risk,
    /// Practice capital and data (the engine's).
    Practice,
    /// Broker accounts (the engine's).
    Brokers,
    /// AI providers, the AI of each job and what this computer can run.
    Models,
    /// The desk's files and the engine's stores.
    Data,
    /// The graphics check and the engine's health.
    System,
    /// Encrypted backups, and restoring one.
    Backup,
    /// New versions, and going back one.
    Updates,
    /// Reports of crashes and other problems.
    Reports,
    /// The log file.
    Logs,
    /// Deleting all FlintTrade keeps.
    Erase,
    /// The version, the licence and the credits.
    About,
}

impl Section {
    /// Every section, in list order: grouped, the groups in [`Group::ALL`]
    /// order.
    pub const ALL: [Self; 19] = [
        Self::Profile,
        Self::PinLock,
        Self::Security,
        Self::Appearance,
        Self::Shortcuts,
        Self::Sounds,
        Self::Window,
        Self::Risk,
        Self::Practice,
        Self::Brokers,
        Self::Models,
        Self::Data,
        Self::System,
        Self::Backup,
        Self::Updates,
        Self::Reports,
        Self::Logs,
        Self::Erase,
        Self::About,
    ];

    /// The section the window opens on when none was asked for.
    pub const FIRST: Self = Self::Appearance;

    /// The section's name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Profile => w::PROFILE,
            Self::PinLock => desk::PIN_LOCK,
            Self::Security => w::SECURITY,
            Self::Appearance => desk::APPEARANCE,
            Self::Shortcuts => desk::SHORTCUTS,
            Self::Sounds => desk::SOUNDS,
            Self::Window => w::WINDOW,
            Self::Risk => w::RISK,
            Self::Practice => w::PRACTICE,
            Self::Brokers => w::BROKERS,
            Self::Models => words::ai_models::TITLE,
            Self::Data => w::DATA,
            Self::System => w::SYSTEM,
            Self::Backup => words::upkeep::BACKUP,
            Self::Updates => words::upkeep::UPDATES,
            Self::Reports => words::upkeep::REPORTS,
            Self::Logs => desk::LOGS,
            Self::Erase => words::upkeep::ERASE,
            Self::About => w::ABOUT,
        }
    }

    /// The group the section is listed under.
    #[must_use]
    pub const fn group(self) -> Group {
        match self {
            Self::Profile | Self::PinLock | Self::Security => Group::Account,
            Self::Appearance | Self::Shortcuts | Self::Sounds | Self::Window => Group::Preferences,
            Self::Risk | Self::Practice | Self::Brokers | Self::Models => Group::Trading,
            Self::Data
            | Self::System
            | Self::Backup
            | Self::Updates
            | Self::Reports
            | Self::Logs
            | Self::Erase
            | Self::About => Group::System,
        }
    }

    /// Who keeps the section's settings. A section the desk shows facts
    /// in beside the engine's (Risk, Data and System) is the engine's, since
    /// nothing in it can be changed here.
    #[must_use]
    pub const fn owner(self) -> Owner {
        match self {
            Self::Security
            | Self::Risk
            | Self::Practice
            | Self::Brokers
            | Self::Models
            | Self::Data
            | Self::System
            | Self::Backup
            | Self::Updates
            | Self::Reports
            | Self::Erase => Owner::Engine,
            Self::Profile
            | Self::PinLock
            | Self::Appearance
            | Self::Shortcuts
            | Self::Sounds
            | Self::Window
            | Self::Logs
            | Self::About => Owner::Desk,
        }
    }

    /// The engine's settings the section will hold, each shown as set in
    /// the engine for now; empty for a section the desk owns, or one that
    /// changes all of its settings through the engine already.
    #[must_use]
    pub const fn engine_settings(self) -> &'static [&'static str] {
        match self {
            Self::Security => &[
                w::ACCOUNT_PASSWORD,
                w::CHANGE_PIN,
                w::AUTHENTICATOR,
                w::DELETE_ACCOUNT,
            ],
            Self::Risk => &[
                w::DAILY_LOSS_PAUSE,
                w::DAILY_LOSS_STOP,
                w::MTM_STOP,
                w::MTM_TARGET,
                w::RISK_CAPITAL,
                w::MAX_POSITIONS,
                w::MAX_MARGIN,
                w::MAX_NET_DELTA,
                w::MAX_NET_VEGA,
            ],
            Self::Practice => &[
                w::PRACTICE_CAPITAL,
                w::PRACTICE_RESET,
                w::PRACTICE_EXPORT,
                w::PRACTICE_EXIT_FEED,
            ],
            Self::Brokers => &[w::BROKER_ACCOUNTS, w::BROKER_LIMITS],
            Self::Data => &[
                w::STORAGE_FOLDERS,
                w::HISTORY_DOWNLOADS,
                w::DOWNLOAD_LIST,
                w::TICK_RETENTION,
            ],
            Self::System => &[w::HEALTH_FIGURES, w::ORDER_LATENCY],
            Self::Profile
            | Self::PinLock
            | Self::Appearance
            | Self::Shortcuts
            | Self::Sounds
            | Self::Window
            | Self::Models
            | Self::Backup
            | Self::Updates
            | Self::Reports
            | Self::Logs
            | Self::Erase
            | Self::About => &[],
        }
    }

    /// The heading over [`Self::engine_settings`] in a section that shows
    /// the desk's own facts first, if it has one.
    #[must_use]
    pub const fn engine_heading(self) -> Option<&'static str> {
        match self {
            Self::Risk => Some(w::ENGINE_LIMITS),
            Self::Data => Some(w::ENGINE_DATA),
            Self::System => Some(w::ENGINE_HEALTH),
            _ => None,
        }
    }
}

/// The sections under each group, in list order.
#[must_use]
pub fn grouped() -> Vec<(Group, Vec<Section>)> {
    Group::ALL
        .iter()
        .map(|&group| {
            (
                group,
                Section::ALL
                    .iter()
                    .copied()
                    .filter(|s| s.group() == group)
                    .collect(),
            )
        })
        .collect()
}

/// A label and its value, one line of a read-only list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// What the value is.
    pub label: &'static str,
    /// The value, formatted for en-IN.
    pub value: String,
}

/// The profile section and the profile menu's head.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    /// The name shown: the saved one, or the default.
    pub name: String,
    /// The name's first letter, in capitals, for the round button.
    pub initial: String,
    /// The Mode chip's word.
    pub mode: &'static str,
    /// What the mode means.
    pub mode_detail: &'static str,
    /// Whether Live orders are locked; always, on this desk.
    pub live_locked: bool,
    /// The Live lock's word.
    pub live_lock: &'static str,
}

impl Profile {
    /// The line under the name in the profile menu: `Practice · Live
    /// locked`.
    #[must_use]
    pub fn status_line(&self) -> String {
        format!("{} · {}", self.mode, self.live_lock)
    }
}

/// The name shown for `saved`: the saved name, or the default when it is
/// empty.
#[must_use]
pub fn shown_name(saved: &str) -> String {
    let saved = saved.trim();
    if saved.is_empty() {
        w::DEFAULT_NAME.to_owned()
    } else {
        saved.to_owned()
    }
}

/// The first letter of `name`, in capitals.
#[must_use]
pub fn initial(name: &str) -> String {
    name.trim()
        .chars()
        .find(|c| c.is_alphanumeric())
        .map_or_else(|| initial(w::DEFAULT_NAME), |c| c.to_uppercase().collect())
}

/// The profile for the saved settings `prefs` with `mode` in effect, or
/// none. Live stays locked in every mode until the order path moves: the
/// Live lock is always shut, and nothing on this desk can open it.
#[must_use]
pub fn profile(prefs: &settings::Prefs, mode: Option<Mode>) -> Profile {
    let name = shown_name(&prefs.display_name);
    Profile {
        initial: initial(&name),
        name,
        mode: mode.map_or(top_bar::NO_MODE, words::mode),
        mode_detail: mode.map_or(top_bar::NO_MODE_DETAIL, words::mode_detail),
        live_locked: true,
        live_lock: top_bar::LIVE_LOCKED,
    }
}

/// What happened to a display name typed into the profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NameEdit {
    /// The settings to save, with the tidied name.
    Save(settings::Prefs),
    /// Nothing changed once tidied.
    Unchanged,
    /// The name was refused; the reason in words.
    Refused(&'static str),
}

/// The settings after `typed` is saved as the display name over `prefs`.
#[must_use]
pub fn edit_name(prefs: &settings::Prefs, typed: &str) -> NameEdit {
    match settings::clean_name(typed) {
        Err(settings::NameRefused::TooLong) => NameEdit::Refused(w::NAME_TOO_LONG),
        Ok(name) if name == prefs.display_name => NameEdit::Unchanged,
        Ok(display_name) => NameEdit::Save(settings::Prefs {
            display_name,
            ..prefs.clone()
        }),
    }
}

/// The desk order gate's own checks, as the Risk section lists them. Its
/// breaker is off when the engine `watches` the day's loss.
#[must_use]
pub fn desk_limits(watches: bool) -> Vec<Row> {
    let mut rows = vec![Row {
        label: w::LOTS_PER_ORDER,
        value: SafetyView::lots_text(),
    }];
    if !watches {
        rows.push(Row {
            label: w::BREAKER_LOSS,
            value: en_in::rupees(order_gate::MTM_LIMIT, 0),
        });
    }
    rows
}

/// The desk's own files for the layout file `layout`, as the Data section
/// lists them.
#[must_use]
pub fn desk_files(layout: &Path) -> Vec<(&'static str, PathBuf)> {
    vec![
        (w::FILE_LAYOUTS, layout.to_path_buf()),
        (w::FILE_LOOK, settings::look_path(layout)),
        (w::FILE_SETTINGS, settings::prefs_path(layout)),
        (w::FILE_WATCHLISTS, watchlist::watch_path(layout)),
        (w::FILE_VIDEOS, video::video_path(layout)),
        (w::FILE_SOUNDS, settings::sounds_dir(layout)),
    ]
}

/// What the graphics check found, as the System section says it: the kind
/// of rendering and, when one was named, the adapter and its driver.
#[must_use]
pub fn graphics(gpu: Option<&GpuCheck>) -> Row {
    let value = match gpu {
        None => w::GRAPHICS_NOT_CHECKED.to_owned(),
        Some(GpuCheck::Metal) => w::GRAPHICS_METAL.to_owned(),
        Some(GpuCheck::Unknown) => w::GRAPHICS_UNKNOWN.to_owned(),
        Some(GpuCheck::Hardware { device, driver }) => {
            with_adapter(w::GRAPHICS_CARD, device, driver)
        }
        Some(GpuCheck::Software { device, driver }) => {
            with_adapter(w::GRAPHICS_SOFTWARE, device, driver)
        }
    };
    Row {
        label: w::GRAPHICS,
        value,
    }
}

fn with_adapter(kind: &str, device: &str, driver: &str) -> String {
    match (device.trim(), driver.trim()) {
        ("", "") => kind.to_owned(),
        (device, "") => format!("{kind}: {device}"),
        ("", driver) => format!("{kind}: {driver}"),
        (device, driver) => format!("{kind}: {device} ({driver})"),
    }
}

/// The About section's lines.
#[must_use]
pub fn about() -> Vec<Row> {
    vec![
        Row {
            label: w::VERSION,
            value: RELEASE.to_owned(),
        },
        Row {
            label: w::LICENCE,
            value: w::LICENCE_NAME.to_owned(),
        },
        Row {
            label: w::TYPEFACES,
            value: w::TYPEFACES_CREDIT.to_owned(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Prefs;

    #[::core::prelude::v1::test]
    fn sections_are_listed_by_group_with_distinct_names() {
        let names: Vec<&str> = Section::ALL.iter().map(|s| s.name()).collect();
        assert!(
            names
                .iter()
                .enumerate()
                .all(|(i, a)| !names[i + 1..].contains(a))
        );
        // ALL runs group by group, so the list reads straight down.
        let flat: Vec<Section> = grouped().into_iter().flat_map(|(_, s)| s).collect();
        assert_eq!(flat, Section::ALL.to_vec());
        for (group, sections) in grouped() {
            assert!(!sections.is_empty(), "{}", group.name());
        }
        assert_eq!(Section::FIRST, Section::Appearance);
        // The sections the desk had are all still here.
        for kept in [
            desk::APPEARANCE,
            desk::SHORTCUTS,
            desk::SOUNDS,
            desk::LOGS,
            desk::PIN_LOCK,
        ] {
            assert!(names.contains(&kept), "{kept}");
        }
    }

    #[::core::prelude::v1::test]
    fn engine_sections_list_what_they_will_hold_and_desk_sections_none() {
        for section in Section::ALL {
            match section.owner() {
                Owner::Engine
                    if matches!(
                        section,
                        Section::Models
                            | Section::Backup
                            | Section::Updates
                            | Section::Reports
                            | Section::Erase
                    ) =>
                {
                    assert!(section.engine_settings().is_empty(), "{section:?}");
                }
                Owner::Engine => {
                    assert!(!section.engine_settings().is_empty(), "{section:?}");
                }
                Owner::Desk => {
                    assert!(section.engine_settings().is_empty(), "{section:?}");
                    assert_eq!(section.engine_heading(), None);
                }
            }
        }
        // The sections that show the desk's own facts first head the
        // engine's part apart.
        for section in [Section::Risk, Section::Data, Section::System] {
            assert!(section.engine_heading().is_some(), "{section:?}");
        }
        // The risk limits the React page sets are all listed for the engine.
        assert!(
            Section::Risk
                .engine_settings()
                .contains(&w::DAILY_LOSS_PAUSE)
        );
        assert!(Section::Risk.engine_settings().contains(&w::MAX_NET_VEGA));
        assert_eq!(Section::Security.owner(), Owner::Engine);
        assert_eq!(Section::Window.owner(), Owner::Desk);
    }

    #[::core::prelude::v1::test]
    fn the_profile_reads_no_mode_with_live_locked() {
        let profile = profile(&Prefs::default(), None);
        assert_eq!(profile.name, w::DEFAULT_NAME);
        assert_eq!(profile.initial, "T");
        assert_eq!(profile.mode, top_bar::NO_MODE);
        assert!(profile.live_locked);
        assert_eq!(profile.live_lock, top_bar::LIVE_LOCKED);
        assert_eq!(profile.status_line(), "No mode · Live locked");
        let practice = super::profile(&Prefs::default(), Some(Mode::Practice));
        assert_eq!(practice.status_line(), "Practice · Live locked");
        // Live stays locked whatever the mode reads.
        for &mode in Mode::ALL {
            let p = super::profile(&Prefs::default(), Some(mode));
            assert!(p.live_locked);
            assert_eq!(p.live_lock, top_bar::LIVE_LOCKED);
        }
        let named = Prefs {
            display_name: "kavya s".into(),
            ..Prefs::default()
        };
        assert_eq!(super::profile(&named, None).name, "kavya s");
        assert_eq!(super::profile(&named, None).initial, "K");
    }

    #[::core::prelude::v1::test]
    fn initials_skip_marks_and_fall_back_to_the_default() {
        assert_eq!(initial("asha"), "A");
        assert_eq!(initial("  (desk) two"), "D");
        assert_eq!(initial("ßeta"), "SS");
        assert_eq!(initial("தமிழ்"), "த");
        assert_eq!(initial(""), "T");
        assert_eq!(initial("—"), "T");
        assert_eq!(shown_name("   "), w::DEFAULT_NAME);
        assert_eq!(shown_name(" Ravi "), "Ravi");
    }

    #[::core::prelude::v1::test]
    fn names_are_saved_tidied_or_refused() {
        let prefs = Prefs::default();
        let NameEdit::Save(saved) = edit_name(&prefs, "  Meera   N ") else {
            panic!("saved");
        };
        assert_eq!(saved.display_name, "Meera N");
        // Everything else is kept.
        assert_eq!(
            Prefs {
                display_name: String::new(),
                ..saved.clone()
            },
            prefs
        );
        assert_eq!(edit_name(&saved, "Meera N"), NameEdit::Unchanged);
        assert_eq!(edit_name(&saved, " Meera  N "), NameEdit::Unchanged);
        assert_eq!(
            edit_name(&saved, &"x".repeat(settings::NAME_LIMIT + 1)),
            NameEdit::Refused(w::NAME_TOO_LONG)
        );
        // Clearing the name goes back to the default.
        let NameEdit::Save(cleared) = edit_name(&saved, "   ") else {
            panic!("cleared");
        };
        assert_eq!(cleared.display_name, "");
        assert_eq!(super::profile(&cleared, None).name, w::DEFAULT_NAME);
    }

    #[::core::prelude::v1::test]
    fn desk_limits_read_as_the_gate_enforces_them() {
        assert_eq!(desk_limits(true).len(), 1, "the engine watches the loss");
        let rows = desk_limits(false);
        assert_eq!(rows[0].label, w::LOTS_PER_ORDER);
        assert_eq!(rows[0].value, "1 to 5");
        assert_eq!(rows[1].label, w::BREAKER_LOSS);
        assert_eq!(rows[1].value, "₹25,000");
    }

    #[::core::prelude::v1::test]
    fn desk_files_sit_beside_the_layout() {
        let layout = Path::new("/cfg/FlintTrade/desk-layout.json");
        let files = desk_files(layout);
        let labels: Vec<&str> = files.iter().map(|(l, _)| *l).collect();
        assert!(
            labels
                .iter()
                .enumerate()
                .all(|(i, a)| !labels[i + 1..].contains(a))
        );
        for (_, path) in &files {
            assert_eq!(path.parent(), Some(Path::new("/cfg/FlintTrade")));
        }
        assert!(files.iter().any(|(_, p)| p.ends_with(settings::PREFS_FILE)));
        assert!(files.iter().any(|(_, p)| p.ends_with(settings::SOUNDS_DIR)));
    }

    #[::core::prelude::v1::test]
    fn graphics_say_what_draws_the_desk() {
        assert_eq!(graphics(None).value, w::GRAPHICS_NOT_CHECKED);
        assert_eq!(graphics(Some(&GpuCheck::Metal)).value, w::GRAPHICS_METAL);
        assert_eq!(
            graphics(Some(&GpuCheck::Unknown)).value,
            w::GRAPHICS_UNKNOWN
        );
        let card = GpuCheck::Hardware {
            device: "Radeon RX 7600".into(),
            driver: "radv".into(),
        };
        assert_eq!(
            graphics(Some(&card)).value,
            "Graphics card: Radeon RX 7600 (radv)"
        );
        let software = GpuCheck::Software {
            device: "llvmpipe".into(),
            driver: String::new(),
        };
        assert_eq!(
            graphics(Some(&software)).value,
            format!("{}: llvmpipe", w::GRAPHICS_SOFTWARE)
        );
        let bare = GpuCheck::Hardware {
            device: " ".into(),
            driver: String::new(),
        };
        assert_eq!(graphics(Some(&bare)).value, w::GRAPHICS_CARD);
    }

    #[::core::prelude::v1::test]
    fn about_reads_the_release_and_the_licence() {
        assert!(!RELEASE.is_empty());
        assert!(!RELEASE.starts_with('v'));
        assert!(!RELEASE.chars().any(char::is_whitespace), "{RELEASE}");
        let rows = about();
        assert_eq!(rows[0].value, RELEASE);
        assert_eq!(rows[1].value, w::LICENCE_NAME);
        assert!(rows[2].value.contains("Barlow"));
    }
}
