//! The video widget. The desk has no web view and makes no network calls,
//! so it plays nothing: it keeps a list of the videos the user pastes, read
//! and checked by [`crate::video`], and opens one in the system's web
//! browser. The list lives in `desk-videos.json` beside the layout and is
//! shared by every video widget; the link a widget opens is always the one
//! the desk builds from the video's ID, never the pasted text.

use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Column, Table},
    page::{Field, Look, Page},
};
use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::{
    page::{Builder, button},
    screen_host::{self, Mount, ScreenPanel},
    video::{AddRefused, Video},
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Video";

/// The paste box's block, and Return's press.
const PASTE: &str = "paste";
/// Add's press.
const ADD: &str = "add";

/// The video panel.
pub struct VideoPanel {
    h: WidgetHandles,
    /// What is in the paste box.
    typed: String,
    /// How many times the box was emptied: its screen empties it when this
    /// moves.
    emptied: u64,
    /// Why the last paste was not added.
    refused: Option<AddRefused>,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl VideoPanel {
    /// A video widget.
    pub fn new(h: &WidgetHandles, cx: &mut Context<'_, Self>) -> Self {
        let subs = vec![
            cx.observe(&h.videos, |_, _, cx| cx.notify()),
            cx.observe(&h.appearance, |_, _, cx| cx.notify()),
        ];
        Self {
            h: h.clone(),
            typed: String::new(),
            emptied: 0,
            refused: None,
            mount: None,
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    /// Adds the pasted video; on success empties the box.
    fn add(&mut self, cx: &mut Context<'_, Self>) {
        let typed = self.typed.clone();
        let added = self
            .h
            .videos
            .update(cx, |s, cx| s.change(|v| v.add(&typed), Result::is_ok, cx));
        match added {
            Ok(_) => {
                self.refused = None;
                self.typed.clear();
                self.emptied += 1;
            }
            Err(why) => self.refused = Some(why),
        }
        cx.notify();
    }

    fn remove(&mut self, index: usize, cx: &mut Context<'_, Self>) {
        self.h
            .videos
            .update(cx, |s, cx| s.change(|v| v.remove(index), |r| *r, cx));
    }

    fn open(&self, index: usize, cx: &mut App) {
        let url = self
            .h
            .videos
            .read(cx)
            .list
            .videos
            .get(index)
            .map(Video::url);
        if let Some(url) = url {
            cx.open_url(&url);
        }
    }
}

/// The widget's page: the paste box and Add, why a paste was refused, the
/// saved videos with Open and Remove, or how to add one.
#[must_use]
pub fn page(videos: &[Video], refused: Option<AddRefused>, emptied: u64) -> Page {
    let mut b = Builder::widget();
    b.field(
        PASTE,
        Field {
            hint: desk::VIDEO_LINK_HINT.to_owned(),
            value: Some(String::new()),
            error: refused.map(|why| why.words().to_owned()),
            submit: Some(ADD.to_owned()),
            reset: emptied,
            ..Field::default()
        },
    )
    .controls(
        "add",
        vec![button(ADD, desk::VIDEO_ADD, Look::Primary, false)],
    );
    if videos.is_empty() {
        b.empty("none", desk::NO_VIDEOS, desk::NO_VIDEOS_DETAIL);
    } else {
        let rows = videos
            .iter()
            .enumerate()
            .map(|(i, v)| {
                vec![
                    Cell::plain(v.line()),
                    Cell::press(desk::VIDEO_OPEN, format!("open:{i}")),
                    Cell::press(desk::VIDEO_REMOVE, format!("remove:{i}")),
                ]
            })
            .collect();
        let numbers = Column {
            numbers: true,
            ..crate::page::column("", 140.0, true)
        };
        b.table(
            "videos",
            Table {
                columns: vec![
                    numbers,
                    crate::page::column("", 124.0, false),
                    crate::page::column("", 84.0, false),
                ],
                rows,
            },
        );
    }
    b.small("detail", desk::VIDEO_DETAIL, Tone::Muted);
    b.finish()
}

/// The video a press names after `prefix`.
fn pressed(id: &str, prefix: &str) -> Option<usize> {
    id.strip_prefix(prefix)?.parse().ok()
}

impl ScreenPanel for VideoPanel {
    fn screen(&self, cx: &App) -> Screen {
        let videos = &self.h.videos.read(cx).list.videos;
        Screen::Page(Box::new(page(videos, self.refused, self.emptied)))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Field { id, text } if id == PASTE => {
                self.typed = text;
                if self.refused.take().is_some() {
                    cx.notify();
                }
            }
            Action::Press { id } if id == ADD => self.add(cx),
            Action::Press { id } => {
                if let Some(i) = pressed(&id, "open:") {
                    self.open(i, cx);
                } else if let Some(i) = pressed(&id, "remove:") {
                    self.remove(i, cx);
                }
            }
            _ => {}
        }
    }
}

impl EventEmitter<PanelEvent> for VideoPanel {}
impl Focusable for VideoPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for VideoPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(Value::Null, LinkColour::Unlinked));
        state
    }
}
impl Panel for VideoPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_VIDEO,
            LinkColour::Unlinked,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_VIDEO.into())
    }
}

impl Render for VideoPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let appearance = self.h.appearance.clone();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &appearance,
            desk::WIDGET_VIDEO,
            window,
            cx,
        );
        self.mount = mount;
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_screens::tracking::page::Part;

    fn video(code: &str, start: u32) -> Video {
        Video {
            code: code.to_owned(),
            start,
        }
    }

    #[::core::prelude::v1::test]
    fn no_videos_say_how_to_add_one() {
        let shown = page(&[], None, 0);
        assert!(shown.dense);
        assert!(matches!(
            shown.blocks.iter().find(|b| b.id == "none").map(|b| &b.part),
            Some(Part::Empty { heading, .. }) if heading == desk::NO_VIDEOS
        ));
    }

    #[::core::prelude::v1::test]
    fn each_video_has_open_and_remove_by_its_place() {
        let shown = page(
            &[video("dQw4w9WgXcQ", 0), video("abcdefghijk", 80)],
            None,
            2,
        );
        let Some(Part::Table { table }) = shown
            .blocks
            .iter()
            .find(|b| b.id == "videos")
            .map(|b| &b.part)
        else {
            panic!("the list");
        };
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.rows[1][0].text, video("abcdefghijk", 80).line());
        assert_eq!(table.rows[1][1].press.as_deref(), Some("open:1"));
        assert_eq!(table.rows[1][2].press.as_deref(), Some("remove:1"));
        assert_eq!(pressed("remove:1", "remove:"), Some(1));
        assert_eq!(pressed("remove:x", "remove:"), None);
        assert_eq!(pressed("open:1", "remove:"), None);
    }

    #[::core::prelude::v1::test]
    fn a_refused_paste_says_why_under_the_box_and_the_box_follows_its_reset() {
        let shown = page(&[], Some(AddRefused::NotALink), 5);
        let Some(Part::Field { field }) = shown.blocks.first().map(|b| &b.part) else {
            panic!("the box");
        };
        assert_eq!(field.error.as_deref(), Some(AddRefused::NotALink.words()));
        assert_eq!(field.reset, 5);
        assert_eq!(field.submit.as_deref(), Some(ADD));
        assert!(!field.masked);
    }
}
