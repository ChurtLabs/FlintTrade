//! What the options widgets' screens share: a figure and its label, a row
//! of choices, a stepper, a key of a plot's colours, a plot or the words
//! that say why there is none, and the notice a widget shows in place of
//! its figures.
//!
//! Every press here names what it changes ([`Group`], [`Dial`]) and the
//! host does it; nothing here places an order.

use nsh_base::{PopoverEvent, button, popover, theme};
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::plot::{self, Ink, Plot};
use super::{Action, Tone, empty_state, ink, numbers, post, underline_tab};
use crate::chrome::{MENU_CLASS, token};
use crate::icons::{Glyph, icon_in};
use crate::look::{LOOK_TOKENS, size};
use flinttrade_view::words::desk;

/// A row of choices a press picks from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    /// A widget's views.
    Tab,
    /// The straddle at the money or custom legs.
    Strategy,
    /// The lines a plot can show beside its own, each on or off.
    Line,
    /// Short or long.
    Side,
    /// The strategy builder's outlooks.
    Outlook,
    /// The strategy builder's strategies.
    Preset,
    /// An expiry.
    Expiry,
    /// The depth widget's instrument.
    Instrument,
    /// What a chain's options are written on.
    Underlying,
    /// The broker account a widget reads.
    Account,
    /// The product an order goes in.
    Product,
    /// How much one row of the order ladder spans.
    Span,
}

/// A figure a stepper moves one step at a time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dial {
    /// The payoff's target day.
    TargetDay,
    /// The payoff's IV change.
    IvChange,
    /// Lots.
    #[default]
    Lots,
    /// The strategy builder's strike gap.
    Gap,
    /// The custom straddle's call strike.
    CallStrike,
    /// The custom straddle's put strike.
    PutStrike,
    /// Strikes either side of the money.
    Strikes,
    /// The basket's multiplier.
    Multiplier,
}

impl Group {
    /// Its name, as a press names it in words.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Tab => "tab",
            Self::Strategy => "strategy",
            Self::Line => "line",
            Self::Side => "side",
            Self::Outlook => "outlook",
            Self::Preset => "preset",
            Self::Expiry => "expiry",
            Self::Instrument => "instrument",
            Self::Underlying => "underlying",
            Self::Account => "account",
            Self::Product => "product",
            Self::Span => "span",
        }
    }
}

impl Dial {
    /// Its name, as a press names it in words.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::TargetDay => "target_day",
            Self::IvChange => "iv_change",
            Self::Lots => "lots",
            Self::Gap => "gap",
            Self::CallStrike => "call_strike",
            Self::PutStrike => "put_strike",
            Self::Strikes => "strikes",
            Self::Multiplier => "multiplier",
        }
    }
}

/// What a press on a basket leg changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "edit", rename_all = "snake_case")]
pub enum LegEdit {
    /// Buy to sell, or back.
    FlipSide,
    /// Call, put, future, round again.
    NextKind,
    /// A strike up or down.
    Strike {
        /// `-1` or `1`.
        by: i32,
    },
    /// On to the next expiry, round to the first.
    NextExpiry,
    /// A lot more or fewer.
    Lots {
        /// `-1` or `1`.
        by: i32,
    },
    /// Out of the basket.
    Remove,
}

/// A figure under its label.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Figure {
    /// The label.
    pub label: String,
    /// The figure, formatted.
    pub value: String,
    /// Its colour.
    #[serde(default)]
    pub tone: Tone,
    /// A smaller line under it, in its own colour.
    #[serde(default)]
    pub under: Option<(String, Tone)>,
}

impl Figure {
    /// `value` under `label`, in main text.
    #[must_use]
    pub fn new(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            ..Self::default()
        }
    }

    /// The same, in `tone`.
    #[must_use]
    pub fn toned(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }
}

/// A choice of a row.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    /// Its words.
    pub label: String,
    /// It is the one chosen.
    pub chosen: bool,
}

/// A row of choices.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choices {
    /// What a press picks.
    pub group: Group,
    /// The choices, in order.
    pub choices: Vec<Choice>,
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            group: Group::Tab,
            choices: Vec::new(),
        }
    }
}

/// A figure with a minus and a plus.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stepper {
    /// What it moves.
    pub dial: Dial,
    /// The words before it.
    pub label: String,
    /// The figure, formatted.
    pub value: String,
    /// The minus can be pressed.
    pub down: bool,
    /// The plus can be pressed.
    pub up: bool,
    /// What the minus and the plus do, in words, when they need saying.
    #[serde(default)]
    pub names: Option<(String, String)>,
}

/// One entry of a plot's key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Key {
    /// Its words.
    pub label: String,
    /// The colour it stands for.
    pub ink: Ink,
    /// What stands before its words.
    #[serde(default)]
    pub swatch: Swatch,
}

/// What stands before a key's words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Swatch {
    /// A short line of the colour (lines).
    #[default]
    Line,
    /// A square of the colour (bars).
    Square,
    /// Nothing: the words are in the colour.
    None,
}

/// A plot, or the words that say why there is none.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "chart", rename_all = "snake_case")]
pub enum Chart {
    /// The plot.
    Plot(Box<Plot>),
    /// None: a heading and, when there is one, why.
    Unavailable {
        /// The heading.
        heading: String,
        /// Why.
        detail: Option<String>,
    },
}

impl Default for Chart {
    fn default() -> Self {
        Self::Plot(Box::default())
    }
}

/// What a widget shows in place of its figures: a heading and how to fill
/// it, under the Practice banner when there is one, over its note.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    /// The Practice banner.
    #[serde(default)]
    pub banner: Option<String>,
    /// The heading.
    pub heading: String,
    /// How to fill the widget.
    pub detail: String,
    /// The note at the foot.
    #[serde(default)]
    pub foot: Option<String>,
}

/// The Practice banner across the top.
pub(super) fn banner(words: String) -> AnyElement {
    text(words)
        .test_id("practice-banner")
        .flex_none()
        .px_2()
        .py_1()
        .text_xs()
        .border_b_1()
        .border_color(move || theme().border)
        .text_color(move || ink(Tone::Warn))
        .into_element()
}

/// The notice `notice` holds.
pub(super) fn notice(notice: Memo<Notice>) -> AnyElement {
    view()
        .size_full()
        .flex_col()
        .child(dynamic(move || {
            notice.with(|n| n.banner.clone()).map(banner)
        }))
        .child(empty_state(
            move || notice.with(|n| n.heading.clone()),
            move || notice.with(|n| n.detail.clone()),
        ))
        .child(dynamic(move || {
            notice
                .with(|n| n.foot.clone())
                .map(|words| about(vec![words]))
        }))
        .into_element()
}

/// A figure beside its label, on one line.
pub(super) fn figure(f: Figure) -> AnyElement {
    let (tone, label) = (f.tone, f.label.clone());
    view()
        .test_id(&format!("figure-{label}"))
        .flex_none()
        .flex_row()
        .items_baseline()
        .gap_1p5()
        .child(super::explained(
            &label,
            text(f.label)
                .text_xs()
                .text_color(move || theme().muted_foreground),
        ))
        .child(
            text(f.value)
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .font_family(numbers)
                .tabular_nums()
                .text_color(move || ink(tone)),
        )
        .children(f.under.map(|(words, tone)| {
            text(words)
                .text_xs()
                .font_family(numbers)
                .tabular_nums()
                .text_color(move || ink(tone))
        }))
        .into_element()
}

/// Figures in a row that wraps, each following its own words by place.
pub(super) fn figures(list: Memo<Vec<Figure>>) -> AnyElement {
    view()
        .flex_row()
        .flex_wrap()
        .gap_x_4()
        .gap_y_1()
        .px_3()
        .py_1p5()
        .child(each(
            move || list.get().into_iter().enumerate().collect::<Vec<_>>(),
            |(i, f): &(usize, Figure)| (*i, f.label.clone()),
            |f, _| dynamic(move || figure(f.with(|(_, f)| f.clone()))),
        ))
        .into_element()
}

/// A row of choices, each press posted with its group and place. A
/// widget's views are tabs over a line, a choice of two or three sides is
/// one pill in parts, and a list to pick one from is a pill that opens.
pub(super) fn choices(key: &str, row: Choices) -> AnyElement {
    let group = row.group;
    if row.choices.is_empty() {
        return view().into_element();
    }
    match group {
        // No wider than its panel, or the last of five would be cut off.
        Group::Tab => view()
            .max_w_full()
            .flex_row()
            .flex_wrap()
            .children(row.choices.into_iter().enumerate().map(|(index, c)| {
                let key = key.to_owned();
                underline_tab(c.label, c.chosen, move || {
                    post(&key, Action::Choose { group, index });
                })
            }))
            .into_element(),
        Group::Side | Group::Outlook | Group::Line | Group::Product => segments(key, row),
        Group::Strategy
        | Group::Preset
        | Group::Expiry
        | Group::Instrument
        | Group::Underlying
        | Group::Account
        | Group::Span => pick(key, row),
    }
}

/// A choice of a few as one pill in parts, the chosen part raised.
fn segments(key: &str, row: Choices) -> AnyElement {
    let (key, group) = (key.to_owned(), row.group);
    segmented(row.choices, move |index| {
        post(&key, Action::Choose { group, index });
    })
}

/// A choice of a few as one pill in parts, telling `on_press` which part
/// was pressed.
pub(super) fn segmented(
    choices: Vec<Choice>,
    on_press: impl Fn(usize) + Clone + 'static,
) -> AnyElement {
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .h(px(size::PILL))
        .p_0p5()
        .gap_0p5()
        .rounded_full()
        .bg(move || token(LOOK_TOKENS.pill))
        .children(choices.into_iter().enumerate().map(|(index, c)| {
            let (on_press, chosen) = (on_press.clone(), c.chosen);
            button()
                .selected(chosen)
                .h_full()
                .flex_row()
                .items_center()
                .px_2p5()
                .rounded_full()
                .when(chosen, |b| b.bg(move || token(LOOK_TOKENS.pill_hover)))
                .hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
                .on_press(move || on_press(index))
                .child(pill_words(c.label, move || {
                    if chosen {
                        theme().foreground
                    } else {
                        theme().muted_foreground
                    }
                }))
        }))
        .into_element()
}

/// The words on a pill.
pub(super) fn pill_words(
    words: impl Into<String>,
    colour: impl Fn() -> AdaptiveColor + 'static,
) -> Text {
    let words = words.into();
    live_words(move || words.clone(), colour)
}

/// The same, following `words`.
pub(super) fn live_words(
    words: impl Fn() -> String + 'static,
    colour: impl Fn() -> AdaptiveColor + 'static,
) -> Text {
    text(words)
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .font_family(numbers)
        .tabular_nums()
        .text_color(colour)
}

/// A pill showing the chosen one of a list; the list opens under it. With
/// one choice only there is nothing to open.
pub(super) fn pick(key: &str, row: Choices) -> AnyElement {
    if row.choices.is_empty() {
        return view().into_element();
    }
    let group = row.group;
    let chosen = row
        .choices
        .iter()
        .find(|c| c.chosen)
        .or(row.choices.first())
        .map(|c| c.label.clone())
        .unwrap_or_default();
    let many = row.choices.len() > 1;
    let face = view()
        .test_id(&format!("pick-{}", group.name()))
        .flex_none()
        .flex_row()
        .items_center()
        .h(px(size::PILL))
        .px_3()
        .gap_1()
        .rounded_full()
        .bg(move || token(LOOK_TOKENS.pill))
        .child(pill_words(chosen.clone(), move || theme().foreground));
    if !many {
        return face.into_element();
    }
    let face = face
        .focusable(true)
        .role(AccessibilityRole::Button)
        .label(SharedString::from(chosen))
        .hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
        .child(icon_in(Glyph::Down, 12.0, move || theme().foreground))
        .into_element();
    let open = signal(false);
    let rows = row.choices.into_iter().enumerate().map(|(index, c)| {
        let (key, chosen) = (key.to_owned(), c.chosen);
        button()
            .test_id(&format!("choice-{}-{index}", group.name()))
            .selected(chosen)
            .flex_row()
            .items_center()
            .min_h(px(size::MENU_ROW))
            .px_3()
            .gap_4()
            .rounded_md()
            .hover(|s| s.bg(move || token(LOOK_TOKENS.menu_hover)))
            .on_press(move || {
                open.set(false);
                post(&key, Action::Choose { group, index });
            })
            .child(pill_words(c.label, move || theme().foreground).flex_1())
            .children(
                chosen.then(|| icon_in(Glyph::Check, 14.0, move || ink(Tone::Good)).into_element()),
            )
    });
    popover()
        .open(move || Some(open.get()))
        .on_open_change(move |event: &PopoverEvent| {
            if let PopoverEvent::OpenChange(next, _) = event {
                open.set(*next);
            }
        })
        .placement(Placement::Bottom)
        .align(Align::Start)
        .offset(px(4.0))
        .margin(px(8.0))
        .popup_class(MENU_CLASS)
        .trigger(face)
        .child(view().flex_col().children(rows))
        .into_element()
}

/// A pill that is on or off, its small switch after its words.
pub(super) fn toggle_pill(
    test_id: &str,
    label: String,
    on: bool,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    button()
        .test_id(test_id)
        .selected(on)
        .accessibility_label(label.clone())
        .flex_none()
        .flex_row()
        .items_center()
        .h(px(size::PILL))
        .px_3()
        .gap_2()
        .rounded_full()
        .bg(move || token(LOOK_TOKENS.pill))
        .hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
        .on_press(on_press)
        .child(pill_words(label, move || theme().foreground))
        .child(knob(on))
        .into_element()
}

/// The small switch a [`toggle_pill`] shows: white and to the right while
/// on, an outline and to the left while off.
fn knob(on: bool) -> AnyElement {
    let dot = view().size(px(8.0)).rounded_full().bg(move || {
        if on {
            theme().background
        } else {
            theme().foreground
        }
    });
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .w(px(20.0))
        .h(px(12.0))
        .px_0p5()
        .rounded_full()
        .border_1()
        .border_color(move || theme().foreground)
        .when(on, |v| v.bg(move || theme().foreground))
        .when(on, |v| v.child(view().flex_1()))
        .child(dot)
        .into_element()
}

/// A small button with one icon, posting `action` when pressed.
pub(super) fn glyph_button(
    key: &str,
    glyph: Glyph,
    name: String,
    enabled: bool,
    action: Action,
) -> AnyElement {
    let key = key.to_owned();
    button()
        .accessibility_label(name.clone())
        .tooltip(text(name))
        .disabled(!enabled)
        .flex_none()
        .size(px(22.0))
        .items_center()
        .justify_center()
        .rounded_full()
        .hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
        .on_press(move || post(&key, action.clone()))
        .child(icon_in(glyph, 12.0, move || {
            if enabled {
                theme().foreground
            } else {
                token(LOOK_TOKENS.faint)
            }
        }))
        .into_element()
}

/// The one press a widget is for, as a tall pill: white while it can be
/// pressed, a quiet pill while it cannot.
pub(super) fn main_pill(
    test_id: &str,
    words: String,
    enabled: bool,
    on_press: impl Fn() + 'static,
) -> nsh_base::ButtonElement {
    button()
        .test_id(test_id)
        .disabled(!enabled)
        .flex_row()
        .items_center()
        .justify_center()
        .h(px(size::BAR_PILL))
        .px_4()
        .rounded_full()
        .bg(move || {
            if enabled {
                theme().foreground
            } else {
                token(LOOK_TOKENS.pill)
            }
        })
        .when(enabled, |b| {
            b.hover(|s| s.opacity(0.9)).active(|s| s.opacity(0.8))
        })
        .on_press(on_press)
        .child(pill_words(words, move || {
            if enabled {
                theme().background
            } else {
                theme().muted_foreground
            }
        }))
}

/// Figures in three columns, each under its label.
pub(super) fn figure_grid(list: Memo<Vec<Figure>>) -> AnyElement {
    const COLUMNS: usize = 3;
    let rows = computed(move || list.with(Vec::len).div_ceil(COLUMNS));
    view()
        .flex_none()
        .flex_col()
        .gap_3()
        .px_3()
        .py_2()
        .child(dynamic(move || {
            view()
                .flex_col()
                .gap_3()
                .children((0..rows.get()).map(|row| {
                    view()
                        .flex_row()
                        .gap_4()
                        .children((0..COLUMNS).map(|column| {
                            dynamic(move || {
                                let f = list.with(|l| l.get(row * COLUMNS + column).cloned());
                                f.map_or_else(
                                    || view().flex_1().into_element(),
                                    |f| labelled(f).into_element(),
                                )
                            })
                        }))
                }))
                .into_element()
        }))
        .into_element()
}

/// A figure under its label.
fn labelled(f: Figure) -> View {
    let tone = f.tone;
    view()
        .test_id(&format!("figure-{}", f.label))
        .flex_1()
        .min_w_0()
        .gap_0p5()
        .child(
            text(f.label)
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
        .child(pill_words(f.value, move || ink(tone)))
        .children(f.under.map(|(words, tone)| {
            text(words)
                .text_xs()
                .font_family(numbers)
                .tabular_nums()
                .text_color(move || ink(tone))
        }))
}

/// A stepper as one pill: a minus, the figure with its label, and a plus.
pub(super) fn stepper(key: &str, s: Stepper) -> AnyElement {
    let dial = s.dial;
    let (less, more) = s
        .names
        .clone()
        .unwrap_or_else(|| (format!("{} \u{2212}", s.label), format!("{} +", s.label)));
    view()
        .test_id(&format!("stepper-{}", dial.name()))
        .flex_none()
        .flex_row()
        .items_center()
        .h(px(size::PILL))
        .px_1()
        .gap_1()
        .rounded_full()
        .bg(move || token(LOOK_TOKENS.pill))
        .child(glyph_button(
            key,
            Glyph::Minus,
            less,
            s.down,
            Action::Nudge { dial, by: -1 },
        ))
        .children((!s.label.is_empty()).then(|| {
            text(s.label)
                .text_xs()
                .text_color(move || theme().muted_foreground)
        }))
        .child(pill_words(s.value, move || theme().foreground))
        .child(glyph_button(
            key,
            Glyph::Plus,
            more,
            s.up,
            Action::Nudge { dial, by: 1 },
        ))
        .into_element()
}

/// A plot's key: a swatch and words per colour.
pub(super) fn key_row(keys: Vec<Key>) -> AnyElement {
    view()
        .flex_none()
        .flex_row()
        .flex_wrap()
        .gap_3()
        .px_2()
        .pt_1()
        .children(keys.into_iter().map(|k| {
            let (colour, swatch) = (k.ink, k.swatch);
            let (w, h) = match swatch {
                Swatch::Line => (12.0, 2.0),
                Swatch::Square => (6.0, 6.0),
                Swatch::None => (0.0, 0.0),
            };
            view()
                .flex_row()
                .items_center()
                .gap_1()
                .when(swatch != Swatch::None, |v| {
                    v.child(
                        view()
                            .w(px(w))
                            .h(px(h))
                            .rounded_full()
                            .bg(move || plot::paint(colour)),
                    )
                })
                .child(text(k.label).text_xs().text_color(move || {
                    if swatch == Swatch::None {
                        plot::paint(colour)
                    } else {
                        theme().muted_foreground
                    }
                }))
        }))
        .into_element()
}

/// The plot `chart` holds, or the words that say why there is none. Drawn
/// again only when it goes from one to the other; a plot follows its own
/// figures.
pub(super) fn chart(test_id: &'static str, chart: Memo<Chart>) -> AnyElement {
    let shown = computed(move || chart.with(|c| matches!(c, Chart::Plot(_))));
    dynamic(move || {
        if shown.get() {
            return plot::draw(
                test_id,
                computed(move || match chart.with(Clone::clone) {
                    Chart::Plot(p) => *p,
                    Chart::Unavailable { .. } => Plot::default(),
                }),
            );
        }
        let words = move || match chart.with(Clone::clone) {
            Chart::Unavailable { heading, detail } => (heading, detail.unwrap_or_default()),
            Chart::Plot(_) => (String::new(), String::new()),
        };
        empty_state(move || words().0, move || words().1)
            .test_id("chart-unavailable")
            .into_element()
    })
}

/// What a widget's figures mean and where they come from: one quiet button
/// at its foot, with the notes in a sheet over it. Nothing when there are
/// none.
pub(super) fn notes(list: Memo<Vec<String>>) -> AnyElement {
    dynamic(move || {
        let words = list.get();
        if words.is_empty() {
            return view().into_element();
        }
        about(words)
    })
}

/// The button at a widget's foot that opens `notes`.
fn about(notes: Vec<String>) -> AnyElement {
    let face = view()
        .test_id("notes")
        .focusable(true)
        .role(AccessibilityRole::Button)
        .label(SharedString::from(desk::ABOUT_FIGURES))
        .flex_none()
        .flex_row()
        .items_center()
        .h(px(20.0))
        .px_1p5()
        .gap_1()
        .rounded_full()
        .hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
        .child(icon_in(Glyph::Info, 12.0, move || theme().muted_foreground))
        .child(
            text(desk::ABOUT_FIGURES)
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
        .into_element();
    view()
        .flex_none()
        .flex_row()
        .px_1p5()
        .py_0p5()
        .child(
            popover()
                .placement(Placement::Top)
                .align(Align::Start)
                .offset(px(4.0))
                .margin(px(8.0))
                .popup_class(MENU_CLASS)
                .trigger(face)
                .child(
                    view()
                        .test_id("notes-sheet")
                        .flex_col()
                        .gap_2()
                        .p_2()
                        .max_w(px(320.0))
                        .children(notes.into_iter().map(|words| {
                            text(words)
                                .text_xs()
                                .text_color(move || theme().foreground)
                                .into_element()
                        })),
                ),
        )
        .into_element()
}

/// A strip of controls under a border.
pub(super) fn controls() -> View {
    view()
        .flex_none()
        .px_2()
        .py_1p5()
        .gap_1p5()
        .border_b_1()
        .border_color(move || theme().border)
}

/// A row that wraps.
pub(super) fn row() -> View {
    view().flex_row().flex_wrap().items_center().gap_1p5()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn presses_name_what_they_change_in_words() {
        assert_eq!(
            serde_json::to_value(Action::Choose {
                group: Group::Preset,
                index: 2
            })
            .unwrap(),
            json!({ "action": "choose", "group": "preset", "index": 2 })
        );
        assert_eq!(
            serde_json::to_value(Action::Nudge {
                dial: Dial::IvChange,
                by: -1
            })
            .unwrap(),
            json!({ "action": "nudge", "dial": "iv_change", "by": -1 })
        );
        let edit = Action::EditLeg {
            id: 7,
            edit: LegEdit::Strike { by: 1 },
        };
        let json = serde_json::to_value(&edit).unwrap();
        assert_eq!(json["edit"]["edit"], "strike");
        assert_eq!(serde_json::from_value::<Action>(json).unwrap(), edit);
    }

    #[test]
    fn a_chart_crosses_as_a_plot_or_why_not() {
        let none = Chart::Unavailable {
            heading: "Not available".into(),
            detail: None,
        };
        let json = serde_json::to_value(&none).unwrap();
        assert_eq!(json["chart"], "unavailable");
        assert_eq!(serde_json::from_value::<Chart>(json).unwrap(), none);
    }
}
