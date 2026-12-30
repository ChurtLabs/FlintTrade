//! The straddle widget: a strip of pills (the straddle at the money or on
//! custom strikes, the view, the expiry, short or long on a number of lots
//! for the day P&L), the plot over the pane with its name and change on it
//! and its lines' chips along its foot, then the view's figures.
//!
//! Each part follows its own figures, so a tick changes the figures and
//! redraws the plot's canvases in place. Nothing here places an order.

use nsh_base::{button, theme};
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::options::{self, Chart, Choices, Figure, Group, Stepper};
use super::plot::{self, Ink};
use super::{Action, Tone, ink, numbers, post};
use crate::chrome::token;
use crate::look::LOOK_TOKENS;

/// What the widget draws.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Straddle {
    /// What the options are written on.
    #[serde(default)]
    pub underlyings: Option<Choices>,
    /// The straddle at the money or custom.
    pub strategies: Choices,
    /// The views.
    pub tabs: Choices,
    /// The options' expiry.
    #[serde(default)]
    pub expiry: Option<Choices>,
    /// The custom legs' strikes; none at the money.
    pub legs: Vec<Stepper>,
    /// Short or long.
    pub sides: Choices,
    /// The lots.
    pub lots: Stepper,
    /// What is followed, over the plot.
    pub title: String,
    /// Its change, beside the title.
    pub change: Option<(String, Tone)>,
    /// The figures of the view shown.
    pub figures: Vec<Figure>,
    /// The plot's lines.
    pub lines: Vec<Line>,
    /// The plot, or why there is none.
    pub chart: Chart,
    /// What the figures mean.
    pub notes: Vec<String>,
}

/// A line of the plot, as a chip on it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    /// Its words.
    pub label: String,
    /// Its colour.
    pub ink: Ink,
    /// It is drawn.
    pub on: bool,
    /// Its place among [`Group::Line`]'s choices, when a press shows or
    /// hides it; none for a line that always stays.
    #[serde(default)]
    pub press: Option<usize>,
}

/// The straddle `straddle` holds, for the widget `key`.
pub(super) fn draw(key: String, straddle: Memo<Straddle>) -> AnyElement {
    let controls = computed(move || {
        straddle.with(|s| {
            (
                s.underlyings.clone(),
                s.strategies.clone(),
                s.tabs.clone(),
                s.expiry.clone(),
                s.legs.clone(),
                s.sides.clone(),
                s.lots.clone(),
            )
        })
    });
    let figures = computed(move || straddle.with(|s| s.figures.clone()));
    let title = computed(move || straddle.with(|s| (s.title.clone(), s.change.clone())));
    let lines = computed(move || straddle.with(|s| s.lines.clone()));
    let chart = computed(move || straddle.with(|s| s.chart.clone()));
    let line_key = key.clone();
    view()
        .size_full()
        .flex_col()
        .child(dynamic(move || {
            let (underlyings, strategies, tabs, expiry, legs, sides, lots) = controls.get();
            options::controls()
                .child(
                    options::row()
                        .children(underlyings.map(|u| options::choices(&key, u)))
                        .child(options::choices(&key, strategies))
                        .child(options::pick(&key, tabs))
                        .children(expiry.map(|e| options::choices(&key, e)))
                        .children(legs.into_iter().map(|s| options::stepper(&key, s)))
                        .child(view().flex_1())
                        .child(options::choices(&key, sides))
                        // No lots to set while there are no prices.
                        .children((!lots.label.is_empty()).then(|| options::stepper(&key, lots))),
                )
                .into_element()
        }))
        .child(
            view()
                .flex_1()
                .min_h_0()
                .relative()
                .child(options::chart("straddle-plot", chart))
                .child(dynamic(move || {
                    let (title, change) = title.get();
                    heading(title, change)
                }))
                .child(dynamic(move || chips(&line_key, lines.get()))),
        )
        .child(
            view()
                .flex_none()
                .border_t_1()
                .border_color(move || theme().border)
                .child(options::figures(figures)),
        )
        .child(options::notes(computed(move || {
            straddle.with(|s| s.notes.clone())
        })))
        .into_element()
}

/// What is followed and its change, over the plot's top left.
fn heading(title: String, change: Option<(String, Tone)>) -> AnyElement {
    view()
        .test_id("straddle-title")
        .absolute()
        .left(px(12.0))
        .top(px(8.0))
        .flex_row()
        .items_baseline()
        .gap_2()
        .pointer_events(PointerEvents::None)
        .child(
            text(title)
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().foreground),
        )
        .children(change.map(|(words, tone)| {
            text(words)
                .text_sm()
                .font_family(numbers)
                .tabular_nums()
                .text_color(move || ink(tone))
        }))
        .into_element()
}

/// The lines' chips, centred over the plot's foot.
fn chips(key: &str, lines: Vec<Line>) -> AnyElement {
    if lines.is_empty() {
        return view().into_element();
    }
    view()
        .absolute()
        .left(px(0.0))
        .bottom(px(26.0))
        .w_full()
        .flex_row()
        .flex_wrap()
        .justify_center()
        .gap_1p5()
        .pointer_events(PointerEvents::BoxNone)
        .children(lines.into_iter().map(|line| chip(key, line)))
        .into_element()
}

/// One line's chip: ringed in its colour while drawn, quiet while not.
fn chip(key: &str, line: Line) -> AnyElement {
    let Line {
        label,
        ink: colour,
        on,
        press,
    } = line;
    let face = view()
        .flex_row()
        .items_center()
        .h(px(22.0))
        .px_2()
        .gap_1p5()
        .rounded_md()
        .border_1()
        .border_color(move || {
            if on {
                plot::paint(colour)
            } else {
                theme().border
            }
        })
        .bg(move || token(LOOK_TOKENS.menu))
        .child(
            view()
                .w(px(12.0))
                .h(px(2.0))
                .rounded_full()
                .bg(move || plot::paint(colour)),
        )
        .child(text(label.clone()).text_xs().text_color(move || {
            if on {
                theme().foreground
            } else {
                theme().muted_foreground
            }
        }));
    let Some(index) = press else {
        return face.into_element();
    };
    let key = key.to_owned();
    button()
        .test_id(&format!("line-{index}"))
        .selected(on)
        .accessibility_label(label)
        .on_press(move || {
            post(
                &key,
                Action::Choose {
                    group: Group::Line,
                    index,
                },
            );
        })
        .child(face)
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tracking::options::{Choice, Dial};

    #[test]
    fn the_widget_round_trips_through_json() {
        let choices = |group| Choices {
            group,
            choices: vec![Choice {
                label: "Premium".into(),
                chosen: true,
            }],
        };
        let s = Straddle {
            underlyings: Some(Choices::default()),
            strategies: choices(Group::Strategy),
            tabs: choices(Group::Tab),
            legs: Vec::new(),
            sides: choices(Group::Side),
            lots: Stepper {
                dial: Dial::Lots,
                label: "Lots".into(),
                value: "1".into(),
                down: false,
                up: true,
                names: None,
            },
            figures: Vec::new(),
            title: "ATM straddle 24,000".into(),
            change: Some(("-4.00 (2.35%)".into(), Tone::Down)),
            expiry: None,
            lines: vec![Line {
                label: "Future".into(),
                press: Some(0),
                ..Line::default()
            }],
            chart: Chart::Unavailable {
                heading: "Not available".into(),
                detail: Some("No IV yet.".into()),
            },
            notes: Vec::new(),
        };
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(serde_json::from_value::<Straddle>(json).unwrap(), s);
    }
}
