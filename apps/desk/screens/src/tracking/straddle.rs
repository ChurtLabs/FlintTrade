//! The straddle widget: the straddle at the money or on custom strikes,
//! its views (the premium beside the future and the synthetic future, the
//! IV at the money over the session, the basis, the IV smile now), short
//! or long on a number of lots for the day P&L, its figures, the key, the
//! plot and a note.
//!
//! Each part follows its own figures, so a tick changes the figures and
//! redraws the plot's canvases in place. Nothing here places an order.

use nsh_base::theme;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::foot_note;
use super::options::{self, Chart, Choices, Figure, Key, Stepper};

/// What the widget draws.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Straddle {
    /// The straddle at the money or custom.
    pub strategies: Choices,
    /// The views.
    pub tabs: Choices,
    /// The custom legs' strikes; none at the money.
    pub legs: Vec<Stepper>,
    /// Short or long.
    pub sides: Choices,
    /// The lots.
    pub lots: Stepper,
    /// The figures of the view shown.
    pub figures: Vec<Figure>,
    /// The plot's key.
    pub key: Vec<Key>,
    /// The plot, or why there is none.
    pub chart: Chart,
    /// The note at the foot.
    pub note: String,
}

/// The straddle `straddle` holds, for the widget `key`.
pub(super) fn draw(key: String, straddle: Memo<Straddle>) -> AnyElement {
    let controls = computed(move || {
        straddle.with(|s| {
            (
                s.strategies.clone(),
                s.tabs.clone(),
                s.legs.clone(),
                s.sides.clone(),
                s.lots.clone(),
            )
        })
    });
    let figures = computed(move || straddle.with(|s| s.figures.clone()));
    let keys = computed(move || straddle.with(|s| s.key.clone()));
    let chart = computed(move || straddle.with(|s| s.chart.clone()));
    view()
        .size_full()
        .flex_col()
        .child(dynamic(move || {
            let (strategies, tabs, legs, sides, lots) = controls.get();
            options::controls()
                .child(
                    options::row()
                        .child(options::choices(&key, strategies))
                        .child(view().flex_1())
                        .child(options::choices(&key, tabs)),
                )
                .child(
                    options::row()
                        .children(legs.into_iter().map(|s| options::stepper(&key, s)))
                        .child(view().flex_1())
                        .child(options::choices(&key, sides))
                        .child(options::stepper(&key, lots)),
                )
                .into_element()
        }))
        .child(
            view()
                .flex_none()
                .border_b_1()
                .border_color(move || theme().border)
                .child(options::figures(figures)),
        )
        .child(dynamic(move || options::key_row(keys.get())))
        .child(
            view()
                .flex_1()
                .min_h_0()
                .px_2()
                .child(options::chart("straddle-plot", chart)),
        )
        .child(foot_note(move || straddle.with(|s| s.note.clone())))
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tracking::options::{Choice, Dial, Group};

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
            key: Vec::new(),
            chart: Chart::Unavailable {
                heading: "Not available".into(),
                detail: Some("No IV yet.".into()),
            },
            note: String::new(),
        };
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(serde_json::from_value::<Straddle>(json).unwrap(), s);
    }
}
