//! What the desk keeps between runs: the dock layout and the look.
//!
//! Both live in the FlintTrade config folder: `desk-layout.json` holds the
//! dock (panels, splits, tabs and each panel's own state, such as the
//! chart's drawings) and `desk-look.json` beside it holds the theme and the
//! text size. A file that cannot be read is ignored and the default used.

use std::{
    io,
    path::{Path, PathBuf},
};

use flinttrade_view::theme::{TextSize, ThemeId};
use gpui_kit::component::dock::DockAreaState;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// The layout file's name.
pub const LAYOUT_FILE: &str = "desk-layout.json";
/// The look file's name, in the layout file's folder.
pub const LOOK_FILE: &str = "desk-look.json";

/// The dock layout's format version. A saved layout of another version is
/// ignored.
pub const LAYOUT_VERSION: usize = 1;

/// The theme and the text size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Look {
    /// The colour theme.
    #[serde(default)]
    pub theme: ThemeId,
    /// The text size.
    #[serde(default)]
    pub text_size: TextSize,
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
        };
        write_json(&look_path(&layout), &look).expect("write look");
        assert_eq!(read_look(&layout), look);
        let text = std::fs::read_to_string(look_path(&layout)).expect("read");
        assert!(
            text.contains("\"light\"") && text.contains("\"xl\""),
            "{text}"
        );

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
    fn files_live_in_the_flinttrade_folder() {
        assert!(default_layout_path().ends_with("FlintTrade/desk-layout.json"));
        assert_eq!(
            look_path(Path::new("/a/b/desk-layout.json")),
            PathBuf::from("/a/b/desk-look.json")
        );
        assert_eq!(Look::default().theme, ThemeId::Matte);
    }
}
