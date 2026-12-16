//! The video widget. The desk has no web view and makes no network calls,
//! so it plays nothing: it keeps a list of the videos the user pastes, read
//! and checked by [`crate::video`], and opens one in the system's web
//! browser. The list lives in `desk-videos.json` beside the layout and is
//! shared by every video widget; the link a widget opens is always the one
//! the desk builds from the video's ID, never the pasted text.

use flinttrade_ui::widgets::numbers_family;
use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::Value;

use super::WidgetHandles;
use crate::video::AddRefused;

/// The name the layout knows this panel by.
pub const NAME: &str = "Video";

/// The video panel.
pub struct VideoPanel {
    h: WidgetHandles,
    /// The paste box, made on the first draw, when there is a window.
    input: Option<(Entity<InputState>, Subscription)>,
    /// Why the last paste was not added.
    refused: Option<AddRefused>,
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
            input: None,
            refused: None,
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    fn input(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> Entity<InputState> {
        if let Some((input, _)) = &self.input {
            return input.clone();
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(desk::VIDEO_LINK_HINT));
        let sub = cx.subscribe_in(
            &input,
            window,
            |this: &mut Self, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.add(window, cx),
                InputEvent::Change if this.refused.take().is_some() => cx.notify(),
                _ => {}
            },
        );
        self.input = Some((input.clone(), sub));
        input
    }

    /// Adds the pasted video; on success clears the box.
    fn add(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let input = self.input(window, cx);
        let typed = input.read(cx).value().to_string();
        let added = self
            .h
            .videos
            .update(cx, |s, cx| s.change(|v| v.add(&typed), Result::is_ok, cx));
        match added {
            Ok(_) => {
                self.refused = None;
                input.update(cx, |i, cx| i.set_value("", window, cx));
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
            .map(|v| v.url());
        if let Some(url) = url {
            cx.open_url(&url);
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
        let theme = cx.theme().clone();
        let numbers = numbers_family(cx);
        let input = self.input(window, cx);
        let videos = self.h.videos.read(cx).list.videos.clone();
        let paste = v_flex()
            .flex_none()
            .gap_1()
            .px_2()
            .py_1p5()
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_1()
                    .child(div().flex_1().child(Input::new(&input).small()))
                    .child(
                        Button::new("video-add")
                            .small()
                            .primary()
                            .icon(IconName::Plus)
                            .label(desk::VIDEO_ADD)
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.add(window, cx);
                            })),
                    ),
            )
            .when_some(self.refused, |d, why| {
                d.child(div().text_xs().text_color(theme.danger).child(why.words()))
            });
        let body = if videos.is_empty() {
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_1()
                .p_4()
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(desk::NO_VIDEOS),
                )
                .child(
                    div()
                        .max_w(px(360.))
                        .text_center()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(desk::NO_VIDEOS_DETAIL),
                )
                .into_any_element()
        } else {
            v_flex()
                .id("video-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(videos.iter().enumerate().map(|(i, video)| {
                    h_flex()
                        .flex_wrap()
                        .px_2()
                        .py_1()
                        .gap_1()
                        .items_center()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .flex_grow(1.)
                                .min_w_0()
                                .max_w_full()
                                .truncate()
                                .text_sm()
                                .font_family(numbers.clone())
                                .child(video.line()),
                        )
                        .child(
                            Button::new(("video-open", i))
                                .xsmall()
                                .outline()
                                .icon(IconName::ExternalLink)
                                .label(desk::VIDEO_OPEN)
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.open(i, cx);
                                })),
                        )
                        .child(
                            Button::new(("video-remove", i))
                                .xsmall()
                                .ghost()
                                .icon(IconName::Delete)
                                .tooltip(desk::VIDEO_REMOVE)
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.remove(i, cx);
                                })),
                        )
                }))
                .into_any_element()
        };
        v_flex().size_full().child(paste).child(body).child(
            div()
                .flex_none()
                .px_2()
                .py_1()
                .border_t_1()
                .border_color(theme.border)
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(desk::VIDEO_DETAIL),
        )
    }
}
