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

use nsh_base::{button, theme};
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::options::{self, Chart, Choices, Figure, Key, Stepper};
use super::plot::Plot;
use super::{Action, Tone, ink, numbers, post};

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
    /// Max profit and loss, breakevens, the chance of profit, the premium.
    pub figures: Vec<Figure>,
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
                .gap_x_4()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(move || theme().border)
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

/// The figures, the Greeks, the key and the plot of `body`.
fn body_view(test_id: &'static str, body: Memo<PayoffBody>) -> AnyElement {
    let figures = computed(move || body.with(|b| b.figures.clone()));
    let greeks = computed(move || body.with(|b| b.greeks.clone()));
    let heading = computed(move || body.with(|b| b.greeks_heading.clone()));
    let key = computed(move || body.with(|b| b.key.clone()));
    let plot = computed(move || body.with(|b| Chart::Plot(Box::new(b.plot.clone()))));
    view()
        .flex_1()
        .min_h_0()
        .flex_col()
        .child(options::figures(figures))
        .child(
            view()
                .flex_none()
                .flex_row()
                .flex_wrap()
                .items_end()
                .gap_x_4()
                .px_2()
                .child(
                    text(move || heading.get())
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || theme().foreground),
                )
                .child(options::figures(greeks)),
        )
        .child(dynamic(move || options::key_row(key.get())))
        .child(
            view()
                .flex_1()
                .min_h_0()
                .px_2()
                .child(options::chart(test_id, plot)),
        )
        .into_element()
}

/// The strategy builder `strategy` holds, for the widget `key`.
pub(super) fn draw_strategy(key: String, strategy: Memo<Strategy>) -> AnyElement {
    let (k1, k2) = (key.clone(), key);
    let controls = computed(move || strategy.with(|s| (s.rows.clone(), s.steppers.clone())));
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
            let (rows, steppers) = controls.get();
            let mut rows = rows.into_iter();
            let mut strip = options::controls();
            // The outlooks, then the strategies, each a row; the expiries
            // share the last row with the steppers.
            let expiries = if rows.len() > 2 {
                rows.next_back()
            } else {
                None
            };
            for r in rows {
                strip = strip.child(options::choices(&k1, r));
            }
            strip
                .child(
                    options::row()
                        .gap_x_4()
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
                .py_1()
                .child(
                    text(label)
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                )
                .children(legs.into_iter().map(|(words, tone)| {
                    text(words)
                        .text_sm()
                        .font_family(numbers)
                        .text_color(move || ink(tone))
                }))
                .child(view().flex_1())
                .child(
                    button()
                        .test_id("strategy-add")
                        .disabled(!can_add)
                        .rounded_md()
                        .px_3()
                        .py_1()
                        .bg(move || theme().primary)
                        .active(|s| s.opacity(0.8))
                        .on_press(move || post(&key, Action::AddToBasket))
                        .child(
                            text(add)
                                .text_sm()
                                .text_color(move || theme().primary_foreground),
                        ),
                )
                .into_element()
        }))
        .child(dynamic(move || {
            if !has_body.get() {
                return view().flex_1().into_element();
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
