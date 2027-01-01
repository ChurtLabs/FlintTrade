//! The dock layout file, read into GPUI Kit's dock state. The look, the
//! desk's settings and the files' places are plain data in the desk's core
//! ([`flinttrade_desk_core::settings`]), re-exported here.

use std::path::Path;

use gpui_kit::component::dock::DockAreaState;

pub use flinttrade_desk_core::settings::*;

/// The saved layout, if there is one of this version.
#[must_use]
pub fn read_layout(path: &Path) -> Option<DockAreaState> {
    read_json::<DockAreaState>(path).filter(|state| state.version == Some(LAYOUT_VERSION))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_view::theme::{InterfaceFace, LinkColour, NumbersFace, TextSize, ThemeId};
    use gpui_kit::component::dock::{PanelInfo, PanelState};
    use gpui_kit::{Axis, px};
    use serde_json::json;
    use std::path::PathBuf;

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
            move_colours: flinttrade_view::theme::MoveColours::BlueOrange,
            hide_amounts: true,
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
            numbers_face: NumbersFace::Barlow,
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
}
