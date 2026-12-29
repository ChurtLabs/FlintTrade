//! What the options widgets' screens share: a figure and its label, a row
//! of choices, a stepper, a key of a plot's colours, a plot or the words
//! that say why there is none, and the notice a widget shows in place of
//! its figures.
//!
//! Every press here names what it changes ([`Group`], [`Dial`]) and the
//! host does it; nothing here places an order.

use nsh_base::{button, theme};
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::plot::{self, Ink, Plot};
use super::{Action, Tone, empty_state, foot_note, ink, numbers, post, tab_button};

/// A row of choices a press picks from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    /// A widget's views.
    Tab,
    /// The straddle at the money or custom legs.
    Strategy,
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
                .map(|words| foot_note(move || words.clone()))
        }))
        .into_element()
}

/// A figure under its label.
pub(super) fn figure(f: Figure) -> AnyElement {
    let (tone, label) = (f.tone, f.label.clone());
    view()
        .test_id(&format!("figure-{label}"))
        .gap_0p5()
        .child(
            text(f.label)
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
        .child(
            text(f.value)
                .text_sm()
                .font_family(numbers)
                .tabular_nums()
                .text_color(move || ink(tone)),
        )
        .children(f.under.map(|(words, tone)| {
            text(words)
                .text_xs()
                .font_family(numbers)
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
        .px_2()
        .py_1()
        .child(each(
            move || list.get().into_iter().enumerate().collect::<Vec<_>>(),
            |(i, f): &(usize, Figure)| (*i, f.label.clone()),
            |f, _| dynamic(move || figure(f.with(|(_, f)| f.clone()))),
        ))
        .into_element()
}

/// A row of choices, each press posted with its group and place.
pub(super) fn choices(key: &str, row: Choices) -> AnyElement {
    let group = row.group;
    view()
        .flex_row()
        .flex_wrap()
        .gap_1()
        .children(row.choices.into_iter().enumerate().map(|(index, c)| {
            let key = key.to_owned();
            tab_button(c.label, c.chosen, move || {
                post(&key, Action::Choose { group, index });
            })
        }))
        .into_element()
}

/// A small button with one glyph, posting `action` when pressed.
pub(super) fn glyph_button(
    key: &str,
    glyph: &'static str,
    name: String,
    enabled: bool,
    action: Action,
) -> AnyElement {
    let key = key.to_owned();
    button()
        .accessibility_label(name.clone())
        .tooltip(text(name))
        .disabled(!enabled)
        .size(px(22.0))
        .items_center()
        .justify_center()
        .rounded_sm()
        .hover(|s| s.bg(move || theme().accent))
        .on_press(move || post(&key, action.clone()))
        .child(text(glyph).text_sm().text_color(move || {
            if enabled {
                theme().foreground
            } else {
                theme().muted_foreground
            }
        }))
        .into_element()
}

/// A stepper: its label, a minus, the figure and a plus.
pub(super) fn stepper(key: &str, s: Stepper) -> AnyElement {
    let dial = s.dial;
    let (less, more) = s
        .names
        .clone()
        .unwrap_or_else(|| (format!("{} −", s.label), format!("{} +", s.label)));
    view()
        .test_id(&format!("stepper-{}", dial.name()))
        .flex_row()
        .items_center()
        .gap_1()
        .child(
            text(s.label)
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
        .child(glyph_button(
            key,
            "\u{2212}",
            less,
            s.down,
            Action::Nudge { dial, by: -1 },
        ))
        .child(
            text(s.value)
                .text_xs()
                .font_family(numbers)
                .tabular_nums()
                .text_color(move || theme().foreground),
        )
        .child(glyph_button(
            key,
            "+",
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
                Swatch::Square => (8.0, 8.0),
                Swatch::None => (0.0, 0.0),
            };
            view()
                .flex_row()
                .items_center()
                .gap_1()
                .when(swatch != Swatch::None, |v| {
                    v.child(view().w(px(w)).h(px(h)).bg(move || plot::paint(colour)))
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

/// Notes at a widget's foot, one per line.
pub(super) fn notes(list: Memo<Vec<String>>) -> AnyElement {
    dynamic(move || {
        view()
            .flex_none()
            .children(
                list.get()
                    .into_iter()
                    .map(|words| foot_note(move || words.clone())),
            )
            .into_element()
    })
}

/// A strip of controls under a border.
pub(super) fn controls() -> View {
    view()
        .flex_none()
        .px_2()
        .py_1()
        .gap_1()
        .border_b_1()
        .border_color(move || theme().border)
}

/// A row that wraps.
pub(super) fn row() -> View {
    view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_x_3()
        .gap_y_1()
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
