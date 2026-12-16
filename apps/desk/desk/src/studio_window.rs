//! The Studio window: Unsloth Studio, FlintTrade's local AI engine, as the
//! desk installs, runs and signs in to it.
//!
//! A window of its own, as the Journal and Automation are, opened from the
//! top bar's menu and the profile menu, or with its shortcut. This first
//! version has one tab, Engine: whether Studio is installed, the pinned
//! version, what the install includes, where its process stands, its
//! restarts, its address, the keys and the log files, with Install, Start,
//! Stop, Open Studio in the browser and Get new keys. Later tabs add the
//! Assistant, datasets, training and evaluation.
//!
//! The window only shows [`crate::studio::StudioRunner`] and presses its
//! buttons; closing it changes nothing, and Studio keeps running until
//! Stop or until the desk quits. Nothing here places an order. Every word
//! comes from [`flinttrade_view::studio`].

use flinttrade_studio::install::Profile;
use flinttrade_view::studio::{self as model, Buttons, Engine};
use flinttrade_view::system::{Line, Tone};
use flinttrade_view::words::studio as w;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};

use crate::{
    app::Desk,
    shortcuts::{CloseStudio, STUDIO_CONTEXT},
    studio::StudioRunner,
};

/// The window's tabs. Later PRs add the Assistant, Datasets, Training and
/// Evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    /// Install, start and stop.
    Engine,
}

impl Tab {
    const ALL: [Self; 1] = [Self::Engine];

    const fn name(self) -> &'static str {
        match self {
            Self::Engine => w::ENGINE_TAB,
        }
    }
}

/// The Studio window's root view.
pub struct StudioView {
    desk: Entity<Desk>,
    focus: FocusHandle,
    tab: Tab,
    _subs: Vec<Subscription>,
}

impl StudioView {
    /// The window on the running desk.
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let studio = desk.read(cx).studio.clone();
        let appearance = desk.read(cx).appearance.clone();
        let subs = vec![
            cx.observe(&studio, |_, _, cx| cx.notify()),
            cx.observe(&appearance, |_, _, cx| cx.notify()),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            desk,
            focus,
            tab: Tab::Engine,
            _subs: subs,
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

    fn engine_tab(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let studio = self.studio(cx);
        let (status, profile) = studio.update(cx, |s, _| (s.status(), s.profile()));
        let buttons = model::buttons(&status);
        let lines = model::engine_lines(&status);
        let installed = matches!(status.installed, model::Installed::Yes);
        v_flex()
            .gap_4()
            .child(quiet(w::SAFETY_NOTE, cx))
            .child(self.actions(buttons, installed, status.engine, cx))
            .child(self.profile_choice(profile, buttons.install, cx))
            .child(lines_list(&lines, cx))
            .into_any_element()
    }

    fn actions(
        &self,
        buttons: Buttons,
        installed: bool,
        engine: Engine,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let studio = self.studio(cx);
        let running = engine.is_running();
        h_flex()
            .gap_2()
            .flex_wrap()
            .child(
                Button::new("studio-install")
                    .small()
                    .outline()
                    .label(if installed { w::REINSTALL } else { w::INSTALL })
                    .disabled(!buttons.install)
                    .on_click({
                        let studio = studio.clone();
                        move |_, _, cx| studio.update(cx, |s, cx| s.install(cx))
                    }),
            )
            .child(
                Button::new("studio-start")
                    .small()
                    .when(!running, |b| b.primary())
                    .when(running, |b| b.outline())
                    .label(w::START)
                    .disabled(!buttons.start)
                    .on_click({
                        let studio = studio.clone();
                        move |_, _, cx| studio.update(cx, |s, cx| s.start(cx))
                    }),
            )
            .child(
                Button::new("studio-stop")
                    .small()
                    .outline()
                    .label(w::STOP)
                    .disabled(!buttons.stop)
                    .on_click({
                        let studio = studio.clone();
                        move |_, _, cx| studio.update(cx, |s, cx| s.stop(cx))
                    }),
            )
            .child(
                Button::new("studio-open")
                    .small()
                    .when(running, |b| b.primary())
                    .when(!running, |b| b.outline())
                    .label(w::OPEN)
                    .disabled(!buttons.open)
                    .on_click({
                        let studio = studio.clone();
                        move |_, _, cx| {
                            if let Some(url) = studio.read(cx).browser_url() {
                                cx.open_url(&url);
                            }
                        }
                    }),
            )
            .child(
                Button::new("studio-new-keys")
                    .small()
                    .outline()
                    .label(w::NEW_KEYS)
                    .disabled(!buttons.new_keys)
                    .on_click(move |_, _, cx| studio.update(cx, |s, cx| s.new_keys(cx))),
            )
    }

    fn profile_choice(
        &self,
        profile: Profile,
        enabled: bool,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let studio = self.studio(cx);
        let choice = |id: &'static str, label: &'static str, this: Profile| {
            let studio = studio.clone();
            Button::new(id)
                .small()
                .when(profile == this, |b| b.primary())
                .when(profile != this, |b| b.outline())
                .selected(profile == this)
                .label(label)
                .disabled(!enabled)
                .on_click(move |_, _, cx| studio.update(cx, |s, cx| s.set_profile(this, cx)))
        };
        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .gap_1()
                    .child(choice(
                        "studio-profile-chat",
                        w::PROFILE_CHAT,
                        Profile::ChatOnly,
                    ))
                    .child(choice(
                        "studio-profile-training",
                        w::PROFILE_TRAINING,
                        Profile::Training,
                    )),
            )
            .child(quiet(w::PROFILE_DETAIL, cx))
    }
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
        .id("studio-engine")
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

impl Render for StudioView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let appearance = *self.desk.read(cx).appearance.read(cx);
        let page = flinttrade_ui::colour::background(appearance.palette().page);
        let theme = cx.theme().clone();
        let header = self.header(cx);
        let body = match self.tab {
            Tab::Engine => self.engine_tab(cx),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_first_version_has_the_engine_tab_only() {
        let names: Vec<&str> = Tab::ALL.iter().map(|t| t.name()).collect();
        assert_eq!(names, [w::ENGINE_TAB]);
    }

    #[::core::prelude::v1::test]
    fn the_studio_code_reaches_no_engine_route() {
        // The Studio window and runner talk to Studio only: never the
        // engine's client, so they cannot place an order.
        for source in [
            include_str!("studio_window.rs"),
            include_str!("studio/mod.rs"),
            include_str!("studio/driver.rs"),
            include_str!("studio/install.rs"),
            include_str!("studio/keys.rs"),
            include_str!("studio/process.rs"),
        ] {
            assert!(!source.contains(concat!("engine::", "client")));
            assert!(!source.contains(concat!("Engine", "Link")));
            assert!(!source.contains(concat!("0.0.0", ".0")));
        }
    }
}
