//! What the desk keeps between runs: the dock layout, the look and the
//! desk's own settings.
//!
//! All three live in the FlintTrade config folder: `desk-layout.json` holds
//! the dock (panels, splits, tabs and each panel's own state, such as the
//! chart's drawings, for each of up to five layouts; see [`crate::layouts`]),
//! `desk-look.json` beside it holds the theme, the text size, the link
//! colour and the typefaces, and `desk-settings.json` holds the idle lock,
//! the scalper hotkeys and the sounds switch. The sounds themselves are
//! written once into `desk-sounds/` beside them.
//! A file that cannot be read is ignored and the default used.

use std::{
    io,
    path::{Path, PathBuf},
};

use flinttrade_view::theme::{InterfaceFace, LinkColour, NumbersFace, TextSize, ThemeId};
use gpui_kit::component::dock::DockAreaState;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// The layout file's name.
pub const LAYOUT_FILE: &str = "desk-layout.json";
/// The look file's name, in the layout file's folder.
pub const LOOK_FILE: &str = "desk-look.json";
/// The settings file's name, in the layout file's folder.
pub const PREFS_FILE: &str = "desk-settings.json";
/// The folder the sounds are written into, in the layout file's folder.
pub const SOUNDS_DIR: &str = "desk-sounds";

/// The dock layout's format version, inside each saved layout. A saved
/// dock of another version is ignored.
pub const LAYOUT_VERSION: usize = 1;

/// The theme, the text size, the link colour and the typefaces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Look {
    /// The colour theme.
    #[serde(default)]
    pub theme: ThemeId,
    /// The text size.
    #[serde(default)]
    pub text_size: TextSize,
    /// The link colour new widgets start on. Widgets on one colour follow
    /// one instrument; each widget's own colour is kept in the layout.
    #[serde(default)]
    pub link_colour: LinkColour,
    /// The typeface for interface text. Looks saved before it was added
    /// read as the default, Barlow.
    #[serde(default)]
    pub interface_face: InterfaceFace,
    /// The typeface for numbers and tables. Looks saved before it was added
    /// read as the default, Geist Mono.
    #[serde(default)]
    pub numbers_face: NumbersFace,
}

/// The idle lock's default length, in minutes.
pub const IDLE_LOCK_DEFAULT: u16 = 15;
/// The shortest idle lock, in minutes.
pub const IDLE_LOCK_MIN: u16 = 1;
/// The longest idle lock, in minutes.
pub const IDLE_LOCK_MAX: u16 = 120;

/// The desk's own settings, apart from the look.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prefs {
    /// Minutes without input before the desk locks itself, from
    /// [`IDLE_LOCK_MIN`] to [`IDLE_LOCK_MAX`].
    #[serde(default = "default_idle_minutes")]
    pub idle_lock_minutes: u16,
    /// Whether Shift with an arrow key places Demo orders in the scalper.
    /// Off until turned on; settings saved before it read as off.
    #[serde(default)]
    pub scalper_hotkeys: bool,
    /// Whether the desk plays its sounds. On unless turned off; settings
    /// saved before it read as on.
    #[serde(default = "default_sounds")]
    pub sounds: bool,
}

const fn default_sounds() -> bool {
    true
}

const fn default_idle_minutes() -> u16 {
    IDLE_LOCK_DEFAULT
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            idle_lock_minutes: IDLE_LOCK_DEFAULT,
            scalper_hotkeys: false,
            sounds: true,
        }
    }
}

impl Prefs {
    /// These settings with every value inside its bounds.
    #[must_use]
    pub fn clamped(self) -> Self {
        Self {
            idle_lock_minutes: clamp_idle_minutes(i32::from(self.idle_lock_minutes)),
            ..self
        }
    }

    /// The idle lock as a duration.
    #[must_use]
    pub fn idle_lock(self) -> std::time::Duration {
        std::time::Duration::from_secs(u64::from(self.clamped().idle_lock_minutes) * 60)
    }
}

/// `minutes` held to [`IDLE_LOCK_MIN`]..=[`IDLE_LOCK_MAX`].
#[must_use]
pub fn clamp_idle_minutes(minutes: i32) -> u16 {
    let clamped = minutes.clamp(i32::from(IDLE_LOCK_MIN), i32::from(IDLE_LOCK_MAX));
    u16::try_from(clamped).unwrap_or(IDLE_LOCK_DEFAULT)
}

/// `<config folder>/FlintTrade`, by platform.
#[must_use]
pub fn config_dir() -> PathBuf {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(target_os = "macos") {
        env("HOME").map(|h| h.join("Library/Application Support"))
    } else if cfg!(target_os = "windows") {
        env("APPDATA")
    } else {
        env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")))
    };
    base.unwrap_or_else(std::env::temp_dir).join("FlintTrade")
}

/// The default layout file.
#[must_use]
pub fn default_layout_path() -> PathBuf {
    config_dir().join(LAYOUT_FILE)
}

/// The look file that goes with the layout file `layout`.
#[must_use]
pub fn look_path(layout: &Path) -> PathBuf {
    layout.with_file_name(LOOK_FILE)
}

/// Reads JSON from `path`; `None` when it is missing or unreadable.
#[must_use]
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Writes `value` to `path` as JSON, through a temporary file beside it so
/// a crash never leaves half a file.
///
/// # Errors
///
/// The error from encoding, creating the folder or writing.
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let json = serde_json::to_string_pretty(value).map_err(io::Error::other)?;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, json)?;
    std::fs::rename(&temporary, path)
}

/// The saved layout, if there is one of this version.
#[must_use]
pub fn read_layout(path: &Path) -> Option<DockAreaState> {
    read_json::<DockAreaState>(path).filter(|state| state.version == Some(LAYOUT_VERSION))
}

/// The saved look, or the default.
#[must_use]
pub fn read_look(layout: &Path) -> Look {
    read_json(&look_path(layout)).unwrap_or_default()
}

/// The sounds folder that goes with the layout file `layout`.
#[must_use]
pub fn sounds_dir(layout: &Path) -> PathBuf {
    layout.with_file_name(SOUNDS_DIR)
}

/// The settings file that goes with the layout file `layout`.
#[must_use]
pub fn prefs_path(layout: &Path) -> PathBuf {
    layout.with_file_name(PREFS_FILE)
}

/// The saved settings with every value inside its bounds, or the defaults.
#[must_use]
pub fn read_prefs(layout: &Path) -> Prefs {
    read_json::<Prefs>(&prefs_path(layout))
        .unwrap_or_default()
        .clamped()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::dock::{PanelInfo, PanelState};
    use gpui_kit::{Axis, px};
    use serde_json::json;

    /// A fresh folder under the system's temporary folder.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "flinttrade-desk-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn panel(name: &str, info: PanelInfo) -> PanelState {
        PanelState {
            panel_name: name.to_owned(),
            children: Vec::new(),
            info,
        }
    }

    #[::core::prelude::v1::test]
    fn layout_and_look_survive_a_round_trip() {
        let dir = scratch("round-trip");
        let layout = dir.join("nested").join(LAYOUT_FILE);
        let chart = panel(
            "Chart",
            PanelInfo::panel(
                json!({ "bar_w": 12.0, "drawings": { "version": 1, "drawings": [] } }),
            ),
        );
        let mut tabs = panel("TabPanel", PanelInfo::tabs(0));
        tabs.children.push(chart);
        let mut centre = panel(
            "StackPanel",
            PanelInfo::stack(vec![px(900.), px(300.)], Axis::Horizontal),
        );
        centre.children.push(tabs);
        let state = DockAreaState {
            version: Some(LAYOUT_VERSION),
            center: centre,
            left_dock: None,
            right_dock: None,
            bottom_dock: None,
        };
        write_json(&layout, &state).expect("write layout");
        assert_eq!(read_layout(&layout), Some(state.clone()));

        let look = Look {
            theme: ThemeId::Light,
            text_size: TextSize::Relaxed,
            link_colour: LinkColour::Orange,
            interface_face: InterfaceFace::System,
            numbers_face: NumbersFace::SystemMono,
        };
        write_json(&look_path(&layout), &look).expect("write look");
        assert_eq!(read_look(&layout), look);
        let text = std::fs::read_to_string(look_path(&layout)).expect("read");
        assert!(
            text.contains("\"light\"") && text.contains("\"xl\"") && text.contains("\"orange\""),
            "{text}"
        );
        assert!(
            text.contains("\"interface_face\": \"system\"")
                && text.contains("\"numbers_face\": \"system_mono\""),
            "{text}"
        );
        // The shipped faces, the defaults, round-trip too.
        let shipped = Look {
            interface_face: InterfaceFace::Barlow,
            numbers_face: NumbersFace::GeistMono,
            ..look
        };
        write_json(&look_path(&layout), &shipped).expect("write look");
        assert_eq!(read_look(&layout), shipped);

        // Another version's layout is ignored.
        write_json(
            &layout,
            &DockAreaState {
                version: Some(0),
                ..state
            },
        )
        .expect("write");
        assert_eq!(read_layout(&layout), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[::core::prelude::v1::test]
    fn missing_or_broken_files_fall_back_to_the_default() {
        let dir = scratch("broken");
        let layout = dir.join(LAYOUT_FILE);
        assert_eq!(read_layout(&layout), None);
        assert_eq!(read_look(&layout), Look::default());
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(look_path(&layout), "{ \"theme\": \"neon\" }").expect("write");
        assert_eq!(read_look(&layout), Look::default());
        std::fs::write(look_path(&layout), "{}").expect("write");
        assert_eq!(read_look(&layout), Look::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[::core::prelude::v1::test]
    fn a_look_saved_before_the_link_colour_still_reads() {
        let dir = scratch("old-look");
        let layout = dir.join(LAYOUT_FILE);
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(
            look_path(&layout),
            "{ \"theme\": \"dark\", \"text_size\": \"sm\" }",
        )
        .expect("write");
        let look = read_look(&layout);
        assert_eq!(look.theme, ThemeId::Dark);
        assert_eq!(look.text_size, TextSize::Dense);
        assert_eq!(look.link_colour, LinkColour::Unlinked);
        assert_eq!(look.interface_face, InterfaceFace::Barlow);
        assert_eq!(look.numbers_face, NumbersFace::GeistMono);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[::core::prelude::v1::test]
    fn a_look_saved_before_the_typefaces_still_reads() {
        let dir = scratch("pre-typeface-look");
        let layout = dir.join(LAYOUT_FILE);
        std::fs::create_dir_all(&dir).expect("dir");
        // Exactly what the previous version wrote.
        std::fs::write(
            look_path(&layout),
            "{\n  \"theme\": \"glass\",\n  \"text_size\": \"lg\",\n  \"link_colour\": \"green\"\n}",
        )
        .expect("write");
        assert_eq!(
            read_look(&layout),
            Look {
                theme: ThemeId::Glass,
                text_size: TextSize::Comfortable,
                link_colour: LinkColour::Green,
                interface_face: InterfaceFace::Barlow,
                numbers_face: NumbersFace::GeistMono,
            }
        );
        // One face set and the other missing: the missing one is the default.
        std::fs::write(look_path(&layout), "{ \"numbers_face\": \"system_mono\" }").expect("write");
        let look = read_look(&layout);
        assert_eq!(look.interface_face, InterfaceFace::Barlow);
        assert_eq!(look.numbers_face, NumbersFace::SystemMono);
        assert_eq!(look.theme, ThemeId::Matte);
        // An unknown face makes the file unreadable, so the default look is used.
        std::fs::write(look_path(&layout), "{ \"interface_face\": \"comic\" }").expect("write");
        assert_eq!(read_look(&layout), Look::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[::core::prelude::v1::test]
    fn the_idle_lock_is_saved_and_held_to_its_bounds() {
        let dir = scratch("prefs");
        let layout = dir.join(LAYOUT_FILE);
        assert_eq!(read_prefs(&layout), Prefs::default());
        assert_eq!(Prefs::default().idle_lock_minutes, 15);
        assert_eq!(
            Prefs::default().idle_lock(),
            std::time::Duration::from_secs(15 * 60)
        );
        let prefs = Prefs {
            idle_lock_minutes: 42,
            scalper_hotkeys: true,
            sounds: false,
        };
        write_json(&prefs_path(&layout), &prefs).expect("write");
        assert_eq!(read_prefs(&layout), prefs);
        assert!(prefs_path(&layout).ends_with(PREFS_FILE));
        // Out-of-range values on disk are pulled back inside the bounds.
        std::fs::write(prefs_path(&layout), "{ \"idle_lock_minutes\": 0 }").expect("write");
        assert_eq!(read_prefs(&layout).idle_lock_minutes, IDLE_LOCK_MIN);
        std::fs::write(prefs_path(&layout), "{ \"idle_lock_minutes\": 600 }").expect("write");
        assert_eq!(read_prefs(&layout).idle_lock_minutes, IDLE_LOCK_MAX);
        std::fs::write(prefs_path(&layout), "{}").expect("write");
        assert_eq!(read_prefs(&layout), Prefs::default());
        std::fs::write(prefs_path(&layout), "not json").expect("write");
        assert_eq!(read_prefs(&layout), Prefs::default());
        assert_eq!(clamp_idle_minutes(-5), 1);
        assert_eq!(clamp_idle_minutes(1), 1);
        assert_eq!(clamp_idle_minutes(120), 120);
        assert_eq!(clamp_idle_minutes(121), 120);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[::core::prelude::v1::test]
    fn settings_saved_before_hotkeys_and_sounds_still_read() {
        let dir = scratch("old-prefs");
        let layout = dir.join(LAYOUT_FILE);
        std::fs::create_dir_all(&dir).expect("dir");
        // Exactly what the previous version wrote.
        std::fs::write(prefs_path(&layout), "{\n  \"idle_lock_minutes\": 30\n}").expect("write");
        let prefs = read_prefs(&layout);
        assert_eq!(prefs.idle_lock_minutes, 30);
        // Hotkeys stay off and sounds on until changed.
        assert!(!prefs.scalper_hotkeys);
        assert!(prefs.sounds);
        assert_eq!(
            Prefs {
                idle_lock_minutes: 500,
                scalper_hotkeys: true,
                sounds: false,
            }
            .clamped(),
            Prefs {
                idle_lock_minutes: IDLE_LOCK_MAX,
                scalper_hotkeys: true,
                sounds: false,
            }
        );
        assert_eq!(sounds_dir(&layout), dir.join(SOUNDS_DIR));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[::core::prelude::v1::test]
    fn files_live_in_the_flinttrade_folder() {
        assert!(default_layout_path().ends_with("FlintTrade/desk-layout.json"));
        assert_eq!(
            look_path(Path::new("/a/b/desk-layout.json")),
            PathBuf::from("/a/b/desk-look.json")
        );
        assert_eq!(Look::default().theme, ThemeId::Matte);
    }
}
