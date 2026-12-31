//! The payoff widget and the strategy builder: a basket's profit or loss at
//! the first expiry among its legs and on a day before it, with its
//! figures, net Greeks and the key of the two curves.
//!
//! The payoff follows the basket the options tools share; the strategy
//! builder shows the legs of the strategy chosen around the money, and its
//! one press that adds them asks the host to put them in that basket.
//! Neither places an order.
//!
//! The plot's curves and breakevens change only when the legs or the
//! prices of the strikes do; the forward's mark moves with every tick, and
//! is drawn on a canvas of its own ([`super::plot`]).

use nsh_base::theme;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::options::{self, Chart, Choice, Choices, Figure, Key, Stepper};
use super::plot::Plot;
use super::{Action, Tone, ink, post};
use flinttrade_view::words::desk;

/// The payoff widget.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Payoff {
    /// The target day's and the IV change's steppers.
    pub steppers: Vec<Stepper>,
    /// The figures and the plot.
    pub body: PayoffBody,
    /// The notes at the foot.
    pub notes: Vec<String>,
}

/// The figures, the key and the plot of a payoff.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PayoffBody {
    /// Max profit and loss, the chance of profit, reward for risk and
    /// breakevens.
    pub figures: Vec<Figure>,
    /// What the legs cost or bring in.
    #[serde(default)]
    pub premium: Figure,
    /// The words over the net Greeks.
    pub greeks_heading: String,
    /// The net Greeks.
    pub greeks: Vec<Figure>,
    /// The two curves' key.
    pub key: Vec<Key>,
    /// The plot.
    pub plot: Plot,
}

/// The strategy builder.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Strategy {
    /// What the options are written on.
    #[serde(default)]
    pub underlyings: Option<Choices>,
    /// The outlooks, the strategies of the one chosen and the expiries.
    pub rows: Vec<Choices>,
    /// The strike gap's and the lots' steppers.
    pub steppers: Vec<Stepper>,
    /// The words before the legs.
    pub legs_label: String,
    /// Each leg in words, bought up, sold down.
    pub legs: Vec<(String, Tone)>,
    /// The words on the add button.
    pub add: String,
    /// There are legs to add.
    pub can_add: bool,
    /// The payoff of the legs.
    pub body: Option<PayoffBody>,
    /// Why there is no payoff: a heading and the words under it.
    #[serde(default)]
    pub missing: Option<(String, String)>,
    /// The notes at the foot.
    pub notes: Vec<String>,
}

/// The payoff `payoff` holds, for the widget `key`.
pub(super) fn draw(key: String, payoff: Memo<Payoff>) -> AnyElement {
    let steppers = computed(move || payoff.with(|p| p.steppers.clone()));
    let body = computed(move || payoff.with(|p| p.body.clone()));
    view()
        .size_full()
        .flex_col()
        .child(dynamic(move || {
            options::row()
                .flex_none()
                .gap_x_2()
                .px_2()
                .py_2()
                .children(
                    steppers
                        .get()
                        .into_iter()
                        .map(|s| options::stepper(&key, s)),
                )
                .into_element()
        }))
        .child(body_view("payoff-plot", body))
        .child(options::notes(computed(move || {
            payoff.with(|p| p.notes.clone())
        })))
        .into_element()
}

/// The least height of the plot with its axis. In a shorter widget the plot,
/// its key and the figures scroll, rather than run over each other.
const PLOT_H: f32 = 170.0;

/// The plot and its key of `body`, over its figures or its Greeks,
/// whichever is chosen, beside the premium.
fn body_view(test_id: &'static str, body: Memo<PayoffBody>) -> AnyElement {
    let greeks = signal(false);
    let shown = computed(move || {
        body.with(|b| {
            if greeks.get() {
                b.greeks.clone()
            } else {
                b.figures.clone()
            }
        })
    });
    let heading = computed(move || body.with(|b| b.greeks_heading.clone()));
    let premium = computed(move || body.with(|b| b.premium.clone()));
    let key = computed(move || body.with(|b| b.key.clone()));
    let plot = computed(move || body.with(|b| Chart::Plot(Box::new(b.plot.clone()))));
    let page = view()
        .w_full()
        .min_h(relative(1.0))
        .flex_col()
        .child(
            view()
                .flex_1()
                .min_h(px(PLOT_H))
                .px_2()
                .child(options::chart(test_id, plot)),
        )
        .child(
            view()
                .flex_none()
                .flex_row()
                .justify_center()
                .child(dynamic(move || options::key_row(key.get()))),
        )
        .child(
            options::row()
                .flex_none()
                .px_3()
                .pt_2()
                .child(dynamic(move || {
                    let on = greeks.get();
                    let part = |label: String, chosen| Choice { label, chosen };
                    options::segmented(
                        vec![part(desk::STATS.to_owned(), !on), part(heading.get(), on)],
                        move |i| greeks.set(i == 1),
                    )
                }))
                .child(view().flex_1())
                .child(dynamic(move || options::figure(premium.get()))),
        )
        .child(options::figure_grid(shown));
    scroll().flex_1().min_h_0().child(page).into_element()
}

/// The strategy builder `strategy` holds, for the widget `key`.
pub(super) fn draw_strategy(key: String, strategy: Memo<Strategy>) -> AnyElement {
    let (k1, k2) = (key.clone(), key);
    let controls = computed(move || {
        strategy.with(|s| (s.underlyings.clone(), s.rows.clone(), s.steppers.clone()))
    });
    let legs = computed(move || {
        strategy.with(|s| {
            (
                s.legs_label.clone(),
                s.legs.clone(),
                s.add.clone(),
                s.can_add,
            )
        })
    });
    let has_body = computed(move || strategy.with(|s| s.body.is_some()));
    view()
        .size_full()
        .flex_col()
        .child(dynamic(move || {
            let (underlyings, rows, steppers) = controls.get();
            let mut rows = rows.into_iter();
            let mut strip = options::controls();
            // The outlooks beside the strategies; the underlying and the
            // expiries share the next row with the steppers.
            let expiries = if rows.len() > 2 {
                rows.next_back()
            } else {
                None
            };
            strip = strip.child(options::row().children(rows.map(|r| options::choices(&k1, r))));
            strip
                .child(
                    options::row()
                        .gap_x_4()
                        .children(underlyings.map(|r| options::choices(&k1, r)))
                        .children(expiries.map(|r| options::choices(&k1, r)))
                        .children(steppers.into_iter().map(|s| options::stepper(&k1, s))),
                )
                .into_element()
        }))
        .child(dynamic(move || {
            let (label, legs, add, can_add) = legs.get();
            let key = k2.clone();
            options::row()
                .flex_none()
                .px_2()
                .py_2()
                .child(
                    text(label)
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                )
                .children(
                    legs.into_iter()
                        .map(|(words, tone)| options::pill_words(words, move || ink(tone))),
                )
                .child(view().flex_1())
                .child(options::main_pill(
                    "strategy-add",
                    add,
                    can_add,
                    move || {
                        post(&key, Action::AddToBasket);
                    },
                ))
                .into_element()
        }))
        .child(dynamic(move || {
            if !has_body.get() {
                let why = computed(move || {
                    let (heading, detail) =
                        strategy.with(|s| s.missing.clone()).unwrap_or_default();
                    Chart::Unavailable {
                        heading,
                        detail: Some(detail),
                    }
                });
                return view()
                    .flex_1()
                    .min_h_0()
                    .child(options::chart("strategy-plot", why))
                    .into_element();
            }
            body_view(
                "strategy-plot",
                computed(move || strategy.with(|s| s.body.clone().unwrap_or_default())),
            )
        }))
        .child(options::notes(computed(move || {
            strategy.with(|s| s.notes.clone())
        })))
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tracking::options::{Dial, Group};

    #[test]
    fn a_payoff_and_a_strategy_round_trip_through_json() {
        let payoff = Payoff {
            steppers: vec![Stepper {
                dial: Dial::TargetDay,
                label: "Target day".into(),
                value: "Now".into(),
                down: false,
                up: true,
                names: None,
            }],
            body: PayoffBody {
                figures: vec![Figure::new("Max profit", "₹4,250.00").toned(Tone::Up)],
                ..PayoffBody::default()
            },
            notes: vec!["Not advice.".into()],
        };
        let json = serde_json::to_value(&payoff).unwrap();
        assert_eq!(json["steppers"][0]["dial"], "target_day");
        assert_eq!(serde_json::from_value::<Payoff>(json).unwrap(), payoff);
        let strategy = Strategy {
            underlyings: Some(Choices::default()),
            missing: Some(("No prices".into(), "Not yet.".into())),
            rows: vec![Choices {
                group: Group::Outlook,
                choices: Vec::new(),
            }],
            steppers: Vec::new(),
            legs_label: "Legs".into(),
            legs: vec![("Sell 1 × 24,000 CE".into(), Tone::Down)],
            add: "Add to basket".into(),
            can_add: true,
            body: None,
            notes: Vec::new(),
        };
        let json = serde_json::to_value(&strategy).unwrap();
        assert_eq!(serde_json::from_value::<Strategy>(json).unwrap(), strategy);
    }
}
