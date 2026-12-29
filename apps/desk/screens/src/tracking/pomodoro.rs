//! The pomodoro widget: the period counted down around a ring, with start
//! or pause, reset and skip, the session of the round and the focus
//! sessions done, and its lengths and switches in a settings section.
//!
//! The host keeps the timer on its own clock and sends what it shows four
//! times a second while it runs; every button only posts what was pressed.

use std::f32::consts::{FRAC_PI_2, TAU};

use nsh_base::{button, theme};
use nsh_core::canvas::LineCap;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::{Action, labelled_switch, numbers, post, underline_tab};
use crate::chrome::token;
use crate::icons::{Glyph, icon_in};
use crate::look::LOOK_TOKENS;

/// The ring's box, in points.
const RING: f32 = 220.0;
/// The buttons' height under the ring.
const CONTROL: f32 = 36.0;
/// The ring's line.
const RING_LINE: f32 = 8.0;

/// What the widget draws.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pomodoro {
    /// The periods' names, in tab order.
    pub phases: Vec<String>,
    /// The index of the period shown.
    pub phase: usize,
    /// What the settings button says to screen readers.
    pub settings_label: String,
    /// The settings section, while it is open.
    pub settings: Option<SettingsSection>,
    /// The theme token of the period's colour.
    pub ink: String,
    /// The share of the period left, 0 to 1.
    pub share: f32,
    /// The period's name, over the time.
    pub phase_word: String,
    /// The time left: `24:59`.
    pub clock: String,
    /// `Session 2 of 4`.
    pub session: String,
    /// What the reset button says to screen readers.
    pub reset_label: String,
    /// What the main button says: Start, Pause.
    pub start_label: String,
    /// The period is running: the main button pauses it.
    #[serde(default)]
    pub running: bool,
    /// What the skip button says to screen readers.
    pub skip_label: String,
    /// `Focus sessions done: 3`.
    pub done: String,
    /// What the widget is for, at its foot.
    pub detail: String,
}

/// The settings section.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SettingsSection {
    /// The number settings, in order.
    pub fields: Vec<FieldRow>,
    /// The auto-start breaks switch's label.
    pub auto_breaks_label: String,
    /// Breaks start by themselves.
    pub auto_breaks: bool,
    /// The auto-start focus switch's label.
    pub auto_focus_label: String,
    /// Focus periods start by themselves.
    pub auto_focus: bool,
    /// The back-to-the-usual-times button's label.
    pub usual: String,
}

/// One number setting.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldRow {
    /// Its label.
    pub name: String,
    /// Its value.
    pub value: u32,
    /// It is at its least: the minus is off.
    pub least: bool,
    /// It is at its most: the plus is off.
    pub most: bool,
}

/// The pomodoro screen `pomo` holds, for the widget `key`.
pub(super) fn draw(key: String, pomo: Memo<Pomodoro>) -> AnyElement {
    let tabs = computed(move || pomo.with(|p| (p.phases.clone(), p.phase)));
    let settings = computed(move || pomo.with(|p| p.settings.clone()));
    let open = computed(move || pomo.with(|p| p.settings.is_some()));
    let tint = move || {
        let name = pomo.with(|p| p.ink.clone());
        theme().color(&name).unwrap_or(theme().primary)
    };
    let (k1, k2, k3, k4, k5, k6) = (
        key.clone(),
        key.clone(),
        key.clone(),
        key.clone(),
        key.clone(),
        key,
    );
    let phases = scroll().horizontal().flex_1().min_w_0().child(
        view()
            .test_id("pomodoro-phases")
            .flex_row()
            .gap_1()
            .child(dynamic(move || {
                let (names, chosen) = tabs.get();
                names
                    .into_iter()
                    .enumerate()
                    .map(|(index, name)| {
                        let key = k1.clone();
                        underline_tab(name, index == chosen, move || {
                            post(&key, Action::Phase { index });
                        })
                    })
                    .collect::<Vec<_>>()
            })),
    );
    let head = view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .child(phases)
        .child(icon_button(
            "timer-settings",
            Glyph::Sliders,
            move || pomo.with(|p| p.settings_label.clone()),
            move || open.get(),
            move || post(&k2, Action::Settings),
        ));
    let ring = canvas(move || {
        let (share, line) = (pomo.with(|p| p.share), color(tint()));
        let track = color(token(LOOK_TOKENS.pill));
        let (c, r) = (RING / 2.0, RING / 2.0 - RING_LINE);
        let start = -FRAC_PI_2;
        let painter = Painter::new()
            .line_width(RING_LINE)
            .line_cap(LineCap::Butt)
            .stroke_color(track)
            .begin_path()
            .arc(c, c, r, start, start + TAU)
            .stroke();
        if share > 0.0 {
            painter
                .stroke_color(line)
                .begin_path()
                .arc(c, c, r, start + TAU * (1.0 - share.min(1.0)), start + TAU)
                .stroke()
        } else {
            painter
        }
    })
    .size(px(RING));
    let readout = view()
        .items_center()
        .gap_0p5()
        .child(
            text(move || pomo.with(|p| p.phase_word.to_uppercase()))
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tint),
        )
        .child(
            text(move || pomo.with(|p| p.clock.clone()))
                .test_id("pomodoro-clock")
                .text_4xl()
                .font_weight(FontWeight::SEMIBOLD)
                .font_family(numbers)
                .tabular_nums()
                .text_color(move || theme().foreground),
        )
        .child(
            text(move || pomo.with(|p| p.session.clone()))
                .text_xs()
                .text_color(move || theme().muted_foreground),
        );
    let face = view()
        .relative()
        .size(px(RING))
        .flex_none()
        .child(ring)
        .child(
            view()
                .absolute()
                .inset_0()
                .items_center()
                .justify_center()
                .child(readout),
        );
    let controls = view()
        .flex_row()
        .gap_2()
        .child(icon_button(
            "timer-reset",
            Glyph::Stop,
            move || pomo.with(|p| p.reset_label.clone()),
            || false,
            move || post(&k3, Action::Reset),
        ))
        .child(
            button()
                .test_id("timer-start")
                .accessibility_label(move || {
                    Some(SharedString::from(pomo.with(|p| p.start_label.clone())))
                })
                .items_center()
                .justify_center()
                .w(px(104.0))
                .h(px(CONTROL))
                .rounded_full()
                .bg(tint)
                .hover(|s| s.opacity(0.9))
                .active(|s| s.opacity(0.8))
                .on_press(move || post(&k4, Action::StartPause))
                .child(dynamic(move || {
                    let glyph = if pomo.with(|p| p.running) {
                        Glyph::Pause
                    } else {
                        Glyph::Play
                    };
                    icon_in(glyph, 18.0, move || theme().background)
                })),
        )
        .child(icon_button(
            "timer-skip",
            Glyph::Skip,
            move || pomo.with(|p| p.skip_label.clone()),
            || false,
            move || post(&k5, Action::Skip),
        ));
    let body = scroll().test_id("pomodoro-body").flex_1().min_h_0().child(
        view()
            .min_h(relative(1.0))
            .items_center()
            .justify_center()
            .gap_4()
            .p_3()
            .child(dynamic(move || {
                let key = k6.clone();
                settings.get().map(|s| settings_section(&key, s))
            }))
            .child(face)
            .child(controls)
            .child(
                text(move || pomo.with(|p| p.done.clone()))
                    .text_xs()
                    .text_color(move || theme().muted_foreground),
            ),
    );
    view()
        .size_full()
        .flex_col()
        .child(head)
        .child(body)
        .child(
            text(move || pomo.with(|p| p.detail.clone()))
                .flex_none()
                .px_2()
                .py_1()
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
        .into_element()
}

/// A pill showing `glyph`, which screen readers call `label`.
fn icon_button(
    id: &str,
    glyph: Glyph,
    label: impl Fn() -> String + 'static,
    chosen: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    button()
        .test_id(id)
        .accessibility_label(move || Some(SharedString::from(label())))
        .selected(chosen)
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(if id == "timer-settings" { 32.0 } else { 52.0 }))
        .h(px(if id == "timer-settings" {
            32.0
        } else {
            CONTROL
        }))
        .rounded_full()
        .bg(move || {
            if chosen() {
                token(LOOK_TOKENS.pill_hover)
            } else {
                token(LOOK_TOKENS.pill)
            }
        })
        .hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
        .active(|s| s.bg(move || theme().accent))
        .on_press(on_press)
        .child(icon_in(glyph, 16.0, move || theme().foreground))
        .into_element()
}

/// The settings section.
fn settings_section(key: &str, s: SettingsSection) -> AnyElement {
    let rows = s.fields.into_iter().enumerate().map(|(field, row)| {
        let (less, more) = (key.to_owned(), key.to_owned());
        let step = |id: String, glyph: &'static str, off: bool, by: i32, key: String| {
            button()
                .test_id(&id)
                .disabled(off)
                .rounded_full()
                .px_2()
                .bg(move || token(LOOK_TOKENS.pill))
                .hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
                .active(|s| s.bg(move || theme().accent))
                .on_press(move || post(&key, Action::Step { field, by }))
                .child(text(glyph).text_sm().text_color(move || {
                    if off {
                        theme().muted_foreground
                    } else {
                        theme().foreground
                    }
                }))
        };
        view()
            .flex_row()
            .items_center()
            .gap_2()
            .child(
                text(row.name)
                    .flex_1()
                    .text_xs()
                    .text_color(move || theme().foreground),
            )
            .child(step(
                format!("less-{field}"),
                "\u{2212}",
                row.least,
                -1,
                less,
            ))
            .child(
                text(row.value.to_string())
                    .w(px(36.0))
                    .text_right()
                    .text_sm()
                    .font_family(numbers)
                    .text_color(move || theme().foreground),
            )
            .child(step(format!("more-{field}"), "+", row.most, 1, more))
    });
    let (breaks, focus, usual) = (key.to_owned(), key.to_owned(), key.to_owned());
    let (auto_breaks, auto_focus) = (s.auto_breaks, s.auto_focus);
    view()
        .test_id("timer-settings-section")
        .w_full()
        .max_w(px(320.0))
        .gap_1p5()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(move || token(LOOK_TOKENS.card_line))
        .bg(move || token(LOOK_TOKENS.card))
        .children(rows)
        .child(labelled_switch(
            s.auto_breaks_label,
            move || auto_breaks,
            move |on| post(&breaks, Action::AutoBreaks { on }),
        ))
        .child(labelled_switch(
            s.auto_focus_label,
            move || auto_focus,
            move |on| post(&focus, Action::AutoFocus { on }),
        ))
        .child(
            button()
                .test_id("usual-times")
                .self_start()
                .rounded_full()
                .px_3()
                .py_1()
                .bg(move || token(LOOK_TOKENS.pill))
                .active(|s| s.bg(move || theme().accent))
                .on_press(move || post(&usual, Action::UsualTimes))
                .child(
                    text(s.usual)
                        .text_xs()
                        .text_color(move || theme().foreground),
                ),
        )
        .into_element()
}
