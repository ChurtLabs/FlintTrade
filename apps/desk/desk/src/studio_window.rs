//! The Studio window: the desk's connection to Unsloth Studio, its
//! Assistant and training.
//!
//! A window of its own, as the Journal and Automation are, opened from the
//! top bar's menu and the profile menu, or with its shortcut. It has three
//! tabs:
//!
//! - Connection: Studio's address and an API key made in Studio, with
//!   Connect, Disconnect and Open Studio in browser, and a status line (Not
//!   connected, Connected, Address refused with why, Key refused, Studio
//!   not reachable). The user installs and runs Studio with Studio's own
//!   installer; the desk only connects to it.
//! - Assistant: the models in Studio, loaded or not, with Load and Unload
//!   (sent with the engine key), and the chat with the model in use (sent
//!   with the Assistant's key), shared with every Assistant widget.
//! - Train: fine-tune a model, or a decision model, in Studio on a dataset
//!   file from this computer, with Start, Stop, the run's progress and
//!   loss, the GPU and the last runs (sent with the engine key). It drives
//!   Studio only; the Laya sidecar is untouched.
//!
//! The window only shows [`crate::studio::StudioRunner`], the Assistant's
//! [`crate::studio::chat::Conversation`] and [`crate::studio::train::Training`]
//! and presses their buttons; closing it changes nothing, and the desk stays
//! connected until Disconnect or until it quits. The key box is masked and
//! emptied as soon as Connect is pressed; the key is never saved. The
//! address is saved with the desk's settings. Nothing here places an order,
//! and the Assistant has no tools. Every word comes from
//! [`flinttrade_view::studio`], [`flinttrade_view::assistant`] and
//! [`flinttrade_view::training`].

use flinttrade_studio::address::SUGGESTED;
use flinttrade_view::assistant::{self as chat_model, ModelRow};
use flinttrade_view::studio::{self as model, Buttons};
use flinttrade_view::system::{Line, Tone};
use flinttrade_view::training::{self as train_model, Method};
use flinttrade_view::words::assistant as aw;
use flinttrade_view::words::studio as w;
use flinttrade_view::words::training as tw;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};

use crate::{
    app::Desk,
    assistant_view::ChatBox,
    settings::Prefs,
    shortcuts::{CloseStudio, STUDIO_CONTEXT},
    studio::StudioRunner,
    train_view::{self, TrainForm},
};

/// The window's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    /// The address, the key, Connect and Disconnect.
    Connection,
    /// The models and the chat.
    Assistant,
    /// Fine-tuning a model.
    Train,
}

impl Tab {
    const ALL: [Self; 3] = [Self::Connection, Self::Assistant, Self::Train];

    const fn name(self) -> &'static str {
        match self {
            Self::Connection => w::CONNECTION_TAB,
            Self::Assistant => aw::TAB,
            Self::Train => tw::TAB,
        }
    }
}

/// The Studio window's root view.
pub struct StudioView {
    desk: Entity<Desk>,
    focus: FocusHandle,
    tab: Tab,
    address_box: Entity<InputState>,
    key_box: Entity<InputState>,
    chat: ChatBox,
    train: TrainForm,
    _subs: Vec<Subscription>,
}

impl StudioView {
    /// The window on the running desk.
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let studio = desk.read(cx).studio.clone();
        let appearance = desk.read(cx).appearance.clone();
        let assistant = desk.read(cx).assistant.clone();
        let mut subs = vec![
            cx.observe(&studio, |_, _, cx| cx.notify()),
            cx.observe(&appearance, |_, _, cx| cx.notify()),
        ];
        let saved = studio.read(cx).address_text();
        let address_box = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder(SUGGESTED);
            state.set_value(saved, window, cx);
            state
        });
        let key_box = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(w::KEY_HINT)
                .masked(true)
        });
        for input in [&address_box, &key_box] {
            subs.push(cx.subscribe_in(
                input,
                window,
                |this: &mut Self, _, ev: &InputEvent, window, cx| {
                    if matches!(ev, InputEvent::PressEnter { .. }) {
                        this.connect(window, cx);
                    }
                },
            ));
        }
        let (chat, chat_subs) = ChatBox::new(assistant, window, cx);
        subs.extend(chat_subs);
        let training = desk.read(cx).training.clone();
        let (train, train_subs) = TrainForm::new(training, window, cx);
        subs.extend(train_subs);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            desk,
            focus,
            tab: Tab::Connection,
            address_box,
            key_box,
            chat,
            train,
            _subs: subs
                .into_iter()
                .chain(crate::practice_frame::follow(cx))
                .collect(),
        }
    }

    fn studio(&self, cx: &App) -> Entity<StudioRunner> {
        self.desk.read(cx).studio.clone()
    }

    fn header(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let tabs = h_flex()
            .gap_1()
            .children(Tab::ALL.iter().enumerate().map(|(i, &tab)| {
                Button::new(("studio-tab", i))
                    .small()
                    .when(tab == self.tab, |b| b.primary())
                    .when(tab != self.tab, |b| b.outline())
                    .selected(tab == self.tab)
                    .label(tab.name())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tab = tab;
                        if tab == Tab::Train {
                            this.train.training.update(cx, |t, cx| t.refresh(cx));
                        }
                        cx.notify();
                    }))
            }));
        v_flex()
            .gap_2()
            .p_4()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(w::TITLE),
            )
            .child(quiet(w::ABOUT, cx))
            .child(tabs)
            .into_any_element()
    }

    fn connection_tab(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let status = self.studio(cx).read(cx).status();
        let buttons = model::buttons(status.connection);
        let lines = model::connection_lines(&status);
        v_flex()
            .gap_4()
            .child(quiet(w::SAFETY_NOTE, cx))
            .child(field(w::ADDRESS_BOX, &self.address_box, None, cx))
            .child(field(
                w::KEY_BOX,
                &self.key_box,
                Some(w::KEY_BOX_DETAIL),
                cx,
            ))
            .child(self.actions(buttons, cx))
            .child(lines_list(&lines, cx))
            .child(quiet(w::ANOTHER_MACHINE, cx))
            .into_any_element()
    }

    /// Connect: the typed key is taken out of its box at once, and the
    /// address, when it passes its rules, is saved with the settings.
    fn connect(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let studio = self.studio(cx);
        if !model::buttons(studio.read(cx).connection()).connect {
            return;
        }
        let address = self.address_box.read(cx).value().to_string();
        let key = self.key_box.read(cx).value().to_string();
        self.key_box
            .update(cx, |state, cx| state.set_value("", window, cx));
        let Some(address) = studio.update(cx, |s, cx| s.connect(&address, key, cx)) else {
            return;
        };
        let url = address.base_url();
        self.address_box
            .update(cx, |state, cx| state.set_value(url.clone(), window, cx));
        let prefs = self.desk.read(cx).prefs.clone();
        if prefs.studio_url != url {
            self.desk.update(cx, |desk, cx| {
                desk.set_prefs(
                    Prefs {
                        studio_url: url,
                        ..prefs
                    },
                    cx,
                );
            });
        }
    }

    fn assistant_tab(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let conversation = self.chat.conversation.clone();
        let (status, models) = {
            let c = conversation.read(cx);
            (c.status(), c.models().to_vec())
        };
        let rows = chat_model::model_rows(&models, &status);
        let refresh = chat_model::chat_buttons(&status, false, false).refresh;
        let theme = cx.theme().clone();
        let picker = v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(aw::MODELS),
                    )
                    .child(
                        Button::new("assistant-refresh")
                            .small()
                            .outline()
                            .label(aw::REFRESH)
                            .disabled(!refresh)
                            .on_click({
                                let conversation = conversation.clone();
                                move |_, _, cx| conversation.update(cx, |c, cx| c.refresh(cx))
                            }),
                    ),
            )
            .when(rows.is_empty(), |this| this.child(quiet(aw::NO_MODELS, cx)))
            .children(
                rows.into_iter()
                    .enumerate()
                    .map(|(i, row)| model_row(i, row, &conversation, cx)),
            )
            .child(quiet(aw::MODELS_DETAIL, cx));
        v_flex()
            .size_full()
            .min_h_0()
            .gap_4()
            .child(picker)
            .child(
                div()
                    .flex_1()
                    .min_h(px(320.))
                    .border_1()
                    .border_color(theme.border)
                    .rounded_md()
                    .child(self.chat.render("studio-assistant-chat", false, cx)),
            )
            .into_any_element()
    }

    fn train_tab(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let training = self.train.training.clone();
        let (status, losses, hardware, runs) = {
            let t = training.read(cx);
            (
                t.status(),
                t.losses().to_vec(),
                t.hardware().cloned(),
                t.runs().to_vec(),
            )
        };
        let buttons = train_model::buttons(&status);
        let line = train_model::status_line(&status);
        let theme = cx.theme().clone();

        let methods = h_flex()
            .gap_1()
            .children(Method::ALL.iter().enumerate().map(|(i, &m)| {
                let chosen = self.train.method == m;
                Button::new(("train-method", i))
                    .small()
                    .when(chosen, |b| b.primary())
                    .when(!chosen, |b| b.outline())
                    .selected(chosen)
                    .label(m.name())
                    .disabled(!buttons.edit || !m.allowed(self.train.decision))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.train.set_method(m);
                        cx.notify();
                    }))
            }));
        let decision = self.train.decision;
        let toggle = Button::new("train-decision")
            .small()
            .when(decision, |b| b.primary())
            .when(!decision, |b| b.outline())
            .selected(decision)
            .label(tw::DECISION)
            .disabled(!buttons.edit)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.train.set_decision(!decision, window, cx);
                cx.notify();
            }));
        let form = v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tw::NEW_RUN),
            )
            .child(train_view::labelled(tw::MODEL, &self.train.model, cx))
            .child(train_view::labelled(tw::DATASET, &self.train.dataset, cx))
            .child(
                v_flex()
                    .gap_1()
                    .child(quiet(tw::METHOD, cx))
                    .child(methods)
                    .child(quiet(tw::METHOD_DETAIL, cx)),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(h_flex().child(toggle))
                    .child(quiet(tw::DECISION_DETAIL, cx)),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(tw::SETTINGS),
                    )
                    .child(quiet(tw::SETTINGS_DETAIL, cx))
                    .child(train_view::settings(&self.train, cx)),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("train-start")
                            .small()
                            .primary()
                            .label(tw::START)
                            .disabled(!buttons.start)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let form = this.train.form(cx);
                                this.train.training.update(cx, |t, cx| t.start(&form, cx));
                            })),
                    )
                    .child(
                        Button::new("train-stop")
                            .small()
                            .outline()
                            .label(tw::STOP)
                            .disabled(!buttons.stop)
                            .on_click({
                                let training = training.clone();
                                move |_, _, cx| training.update(cx, |t, cx| t.stop(cx))
                            }),
                    )
                    .child(
                        Button::new("train-refresh")
                            .small()
                            .outline()
                            .label(tw::REFRESH)
                            .disabled(!buttons.refresh)
                            .on_click({
                                let training = training.clone();
                                move |_, _, cx| training.update(cx, |t, cx| t.refresh(cx))
                            }),
                    ),
            )
            .child(quiet(tw::KEY_NOTE, cx));

        let chart = train_model::loss_chart(&losses);
        let run = v_flex()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tw::RUN),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(tone_colour(line.tone, cx))
                    .child(line.text),
            )
            .when_some(status.progress, |this, progress| {
                this.child(train_view::progress_bar(
                    train_model::progress_fraction(&progress),
                    cx,
                ))
                .child(quiet(train_model::progress_line(&progress), cx))
            })
            .when(!chart.points.is_empty(), |this| {
                this.child(train_view::loss_chart(&chart, cx))
            });

        let hardware_lines = hardware
            .as_ref()
            .map(train_model::hardware_lines)
            .unwrap_or_default();
        let hardware = v_flex()
            .gap_1()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tw::HARDWARE),
            )
            .child(lines_list(&hardware_lines, cx));

        let rows = train_model::run_rows(&runs);
        let past = v_flex()
            .gap_1()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tw::RUNS),
            )
            .when(rows.is_empty(), |this| this.child(quiet(tw::NO_RUNS, cx)))
            .children(rows.into_iter().map(|row| {
                h_flex()
                    .py_1()
                    .gap_3()
                    .items_start()
                    .border_b_1()
                    .border_color(theme.border)
                    .text_sm()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().child(row.title))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(row.detail),
                            ),
                    )
                    .child(
                        div()
                            .w(px(96.))
                            .flex_none()
                            .text_color(tone_colour(row.tone, cx))
                            .child(row.state),
                    )
            }));

        v_flex()
            .gap_4()
            .child(quiet(tw::ABOUT, cx))
            .child(quiet(tw::NO_ORDERS, cx))
            .child(
                h_flex()
                    .gap_6()
                    .items_start()
                    .child(div().flex_1().min_w_0().child(form))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_4()
                            .child(run)
                            .child(hardware),
                    ),
            )
            .child(past)
            .into_any_element()
    }

    fn actions(&self, buttons: Buttons, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let studio = self.studio(cx);
        h_flex()
            .gap_2()
            .flex_wrap()
            .child(
                Button::new("studio-connect")
                    .small()
                    .when(!buttons.disconnect, |b| b.primary())
                    .when(buttons.disconnect, |b| b.outline())
                    .label(w::CONNECT)
                    .disabled(!buttons.connect)
                    .on_click(cx.listener(|this, _, window, cx| this.connect(window, cx))),
            )
            .child(
                Button::new("studio-disconnect")
                    .small()
                    .outline()
                    .label(w::DISCONNECT)
                    .disabled(!buttons.disconnect)
                    .on_click({
                        let studio = studio.clone();
                        move |_, _, cx| studio.update(cx, |s, cx| s.disconnect(cx))
                    }),
            )
            .child(
                Button::new("studio-open")
                    .small()
                    .when(buttons.open, |b| b.primary())
                    .when(!buttons.open, |b| b.outline())
                    .label(w::OPEN)
                    .disabled(!buttons.open)
                    .on_click(move |_, _, cx| {
                        if let Some(url) = studio.read(cx).browser_url() {
                            cx.open_url(&url);
                        }
                    }),
            )
    }
}

/// A labelled text box, with a quiet line under it.
fn field(
    label: &'static str,
    input: &Entity<InputState>,
    detail: Option<&'static str>,
    cx: &App,
) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(label),
        )
        .child(div().w(px(420.)).child(Input::new(input).small()))
        .when_some(detail, |this, detail| this.child(quiet(detail, cx)))
}

fn model_row(
    i: usize,
    row: ModelRow,
    conversation: &Entity<crate::studio::chat::Conversation>,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let id = row.id.clone();
    let button = |n: usize, label: &'static str, live: bool| {
        Button::new(("assistant-model", i * 3 + n))
            .small()
            .outline()
            .label(label)
            .disabled(!live)
    };
    h_flex()
        .py_1()
        .gap_3()
        .items_center()
        .border_b_1()
        .border_color(theme.border)
        .text_sm()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().child(row.id.clone()))
                .when_some(row.detail.clone(), |this, detail| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(detail),
                    )
                }),
        )
        .child(
            div()
                .w(px(96.))
                .flex_none()
                .text_color(tone_colour(row.tone, cx))
                .child(if row.chosen { aw::CHOSEN } else { row.state }),
        )
        .child(button(0, aw::CHOOSE, row.can_choose).on_click({
            let (conversation, id) = (conversation.clone(), id.clone());
            move |_, _, cx| conversation.update(cx, |c, cx| c.choose(&id, cx))
        }))
        .child(button(1, aw::LOAD, row.can_load).on_click({
            let (conversation, id) = (conversation.clone(), id.clone());
            move |_, _, cx| conversation.update(cx, |c, cx| c.load(&id, cx))
        }))
        .child(button(2, aw::UNLOAD, row.can_unload).on_click({
            let conversation = conversation.clone();
            move |_, _, cx| conversation.update(cx, |c, cx| c.unload(&id, cx))
        }))
}

fn quiet(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

fn tone_colour(tone: Tone, cx: &App) -> Hsla {
    let theme = cx.theme();
    match tone {
        Tone::Plain => theme.foreground,
        Tone::Good => theme.success,
        Tone::Warn => theme.warning,
        Tone::Bad => theme.danger,
    }
}

fn lines_list(lines: &[Line], cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    v_flex()
        .id("studio-lines")
        .children(lines.iter().map(|line| {
            h_flex()
                .py_1()
                .gap_3()
                .items_start()
                .border_b_1()
                .border_color(theme.border)
                .text_sm()
                .child(
                    div()
                        .w(px(180.))
                        .flex_none()
                        .text_color(theme.muted_foreground)
                        .child(line.label),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_color(tone_colour(line.tone, cx))
                                .child(line.value.clone()),
                        )
                        .when_some(line.detail.clone(), |this, detail| {
                            this.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(detail),
                            )
                        }),
                )
        }))
}

impl StudioView {
    /// The window's contents, which [`Render::render`] frames in Practice.
    fn content(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let appearance = *self.desk.read(cx).appearance.read(cx);
        let page = flinttrade_ui::colour::background(appearance.palette().page);
        let theme = cx.theme().clone();
        let header = self.header(cx);
        let body = match self.tab {
            Tab::Connection => self.connection_tab(cx),
            Tab::Assistant => self.assistant_tab(cx),
            Tab::Train => self.train_tab(cx),
        };
        v_flex()
            .id("studio")
            .key_context(STUDIO_CONTEXT)
            .track_focus(&self.focus)
            .on_action(|_: &CloseStudio, window, _| window.remove_window())
            .size_full()
            .bg(page)
            .text_color(theme.foreground)
            .child(header)
            .child(
                v_flex()
                    .id("studio-body")
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .overflow_y_scroll()
                    .p_4()
                    .child(body),
            )
    }
}

impl Render for StudioView {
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
    fn the_window_has_the_connection_assistant_and_train_tabs() {
        let names: Vec<&str> = Tab::ALL.iter().map(|t| t.name()).collect();
        assert_eq!(names, [w::CONNECTION_TAB, aw::TAB, tw::TAB]);
    }

    #[::core::prelude::v1::test]
    fn the_key_box_is_masked_and_emptied_on_connect() {
        let source = include_str!("studio_window.rs");
        assert!(source.contains(".placeholder(w::KEY_HINT).masked(true)"));
        assert!(source.contains("state.set_value(\"\", window, cx)"));
    }

    #[::core::prelude::v1::test]
    fn the_studio_code_reaches_no_engine_route() {
        // The Studio window and runner talk to Studio only: never the
        // engine's client, so they cannot place an order.
        for source in [
            include_str!("studio_window.rs"),
            include_str!("studio/mod.rs"),
            include_str!("../../core/src/studio/mod.rs"),
            include_str!("../../core/src/studio/net.rs"),
            include_str!("../../core/src/studio/stream.rs"),
            include_str!("studio/chat.rs"),
            include_str!("studio/train.rs"),
            include_str!("train_view.rs"),
            include_str!("assistant_view.rs"),
            include_str!("panels/assistant.rs"),
        ] {
            assert!(!source.contains(concat!("engine::", "client")));
            assert!(!source.contains(concat!("Engine", "Link")));
            assert!(!source.contains(concat!("0.0.0", ".0")));
        }
    }
}
