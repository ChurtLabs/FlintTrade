//! The open interest widget: its views (OI by strike, its change, GEX with
//! the gamma flip, gamma density, and the tracker of the change by strike
//! through the day), the strikes either side of the money, a strip of the
//! chain's figures (PCR, max pain, net GEX, the flip), the plot or the
//! tracker, and notes on where the figures come from.
//!
//! The host works the figures out at most once a second on the live
//! prices; each part here follows its own, so a new figure changes its
//! words in place and the plot keeps its canvases. Nothing here places an
//! order.

use nsh_base::theme;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::options::{self, Chart, Choices, Figure, Key, Stepper};
use super::{Tone, ink, numbers};

/// What the widget draws.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OpenInterest {
    /// What the options are written on.
    #[serde(default)]
    pub underlyings: Option<Choices>,
    /// The views.
    pub tabs: Choices,
    /// Strikes either side of the money.
    pub strikes: Stepper,
    /// The chain's figures.
    pub figures: Vec<Figure>,
    /// The bars' key, on the views with bars of calls and puts.
    pub key: Vec<Key>,
    /// The plot or the tracker.
    pub body: OiBody,
    /// The notes at the foot.
    pub notes: Vec<String>,
}

/// The plot or the tracker.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "body", rename_all = "snake_case")]
pub enum OiBody {
    /// A plot, or why there is none.
    Chart(Chart),
    /// The change by strike through the day.
    Tracker(Tracker),
}

/// The change by strike through the day, calls then puts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tracker {
    /// The strikes across the top.
    pub strikes: Vec<String>,
    /// The calls' rows, then the puts'.
    pub sections: Vec<TrackerSection>,
    /// The note under it.
    pub note: String,
}

/// One side's rows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackerSection {
    /// Its heading.
    pub heading: String,
    /// One row per time, the newest first.
    pub rows: Vec<TrackerRow>,
}

/// One time's changes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackerRow {
    /// The time.
    pub time: String,
    /// The change at each strike, with its colour.
    pub cells: Vec<(String, Tone)>,
}

/// Which body is shown, without its figures.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Chart,
    Tracker,
}

/// The widget `oi` holds, for the widget `key`.
pub(super) fn draw(key: String, oi: Memo<OpenInterest>) -> AnyElement {
    let tabs = computed(move || oi.with(|o| o.tabs.clone()));
    let controls = computed(move || oi.with(|o| (o.underlyings.clone(), o.strikes.clone())));
    let k_tabs = key.clone();
    let figures = computed(move || oi.with(|o| o.figures.clone()));
    let keys = computed(move || oi.with(|o| o.key.clone()));
    let shape = computed(move || {
        oi.with(|o| match o.body {
            OiBody::Chart(_) => Shape::Chart,
            OiBody::Tracker(_) => Shape::Tracker,
        })
    });
    view()
        .size_full()
        .flex_col()
        .child(dynamic(move || {
            view()
                .flex_none()
                .px_2()
                .border_b_1()
                .border_color(move || theme().border)
                .child(options::choices(&k_tabs, tabs.get()))
                .into_element()
        }))
        .child(dynamic(move || {
            let (underlyings, strikes) = controls.get();
            let first = underlyings.map(|row| options::choices(&key, row));
            options::controls()
                .child(
                    options::row()
                        .children(first)
                        .child(options::stepper(&key, strikes)),
                )
                .into_element()
        }))
        .child(view().flex_none().child(options::figures(figures)))
        .child(
            // In a short widget the notes give way, not the plot: at its
            // least height they would be drawn over it.
            view()
                .flex_1()
                .min_h(px(136.0))
                .child(dynamic(move || match shape.get() {
                    Shape::Chart => options::chart(
                        "oi-plot",
                        computed(move || match oi.with(|o| o.body.clone()) {
                            OiBody::Chart(c) => c,
                            OiBody::Tracker(_) => Chart::default(),
                        }),
                    ),
                    Shape::Tracker => {
                        tracker(computed(move || match oi.with(|o| o.body.clone()) {
                            OiBody::Tracker(t) => t,
                            OiBody::Chart(_) => Tracker::default(),
                        }))
                    }
                })),
        )
        .child(dynamic(move || {
            let keys = keys.get();
            (!keys.is_empty()).then(|| {
                view()
                    .flex_none()
                    .flex_row()
                    .justify_center()
                    .pb_1()
                    .child(options::key_row(keys))
            })
        }))
        .child(options::notes(computed(move || {
            oi.with(|o| o.notes.clone())
        })))
        .into_element()
}

/// A cell of the tracker.
fn tracker_cell(words: String, tone: Tone) -> Text {
    text(words)
        .flex_1()
        .min_w(px(56.0))
        .text_right()
        .text_xs()
        .font_family(numbers)
        .tabular_nums()
        .text_color(move || ink(tone))
}

/// The tracker: strikes across, times down, calls then puts.
fn tracker(t: Memo<Tracker>) -> AnyElement {
    scroll()
        .test_id("oi-tracker")
        .flex_1()
        .child(dynamic(move || {
            let t = t.get();
            let header = view()
                .flex_row()
                .gap_2()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(move || theme().border)
                .child(view().w(px(48.0)))
                .children(t.strikes.into_iter().map(|s| tracker_cell(s, Tone::Muted)));
            view()
                .child(header)
                .children(t.sections.into_iter().map(|section| {
                    view()
                        .child(
                            text(section.heading)
                                .px_2()
                                .pt_1()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(move || theme().foreground),
                        )
                        .children(section.rows.into_iter().map(|r| {
                            view()
                                .flex_row()
                                .gap_2()
                                .px_2()
                                .child(
                                    text(r.time)
                                        .w(px(48.0))
                                        .text_xs()
                                        .font_family(numbers)
                                        .text_color(move || theme().foreground),
                                )
                                .children(
                                    r.cells
                                        .into_iter()
                                        .map(|(words, tone)| tracker_cell(words, tone)),
                                )
                        }))
                }))
                .child(
                    text(t.note)
                        .px_2()
                        .py_1()
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                )
                .into_element()
        }))
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tracking::options::{Choice, Dial, Group};

    #[test]
    fn the_widget_round_trips_through_json() {
        let oi = OpenInterest {
            underlyings: Some(Choices {
                group: Group::Underlying,
                choices: vec![Choice {
                    label: "BANKNIFTY".into(),
                    chosen: true,
                }],
            }),
            tabs: Choices {
                group: Group::Tab,
                choices: Vec::new(),
            },
            strikes: Stepper {
                dial: Dial::Strikes,
                label: String::new(),
                value: "10 strikes each side".into(),
                down: true,
                up: true,
                names: Some(("Fewer strikes".into(), "More strikes".into())),
            },
            figures: vec![Figure::new("PCR", "1.12")],
            key: Vec::new(),
            body: OiBody::Tracker(Tracker {
                strikes: vec!["24,000".into()],
                sections: vec![TrackerSection {
                    heading: "Calls".into(),
                    rows: vec![TrackerRow {
                        time: "10:30".into(),
                        cells: vec![("+1,500".into(), Tone::Up)],
                    }],
                }],
                note: String::new(),
            }),
            notes: Vec::new(),
        };
        let json = serde_json::to_value(&oi).unwrap();
        assert_eq!(json["body"]["body"], "tracker");
        assert_eq!(json["underlyings"]["group"], "underlying");
        assert_eq!(serde_json::from_value::<OpenInterest>(json).unwrap(), oi);
    }
}
