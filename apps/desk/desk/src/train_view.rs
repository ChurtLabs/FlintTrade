//! The Train tab's form and page: the boxes for the base model, the
//! dataset file and the settings, the method and the decision switch,
//! Start, Stop and Refresh, the run's progress and loss chart, the GPU and
//! the last runs.
//!
//! The Studio window owns one [`TrainForm`] and puts the tab on its NSH
//! page; the [`Training`] entity does the work. The form is kept in the
//! window, so closing it forgets what was typed but not the run, which
//! Studio keeps and the tab reads again. Every word comes from
//! [`flinttrade_view::words::training`].

use flinttrade_screens::tracking::{
    Tone,
    board::{Cell, Table},
    page::{BarRow, Field as TextBox, Look, Part},
    plot::{Axis, BarSet, Ink, Plot, Tick},
};
use flinttrade_view::training::{
    self as model, Field, Form, Hardware, LossChart, Method, RunInfo, TrainStatus,
};
use flinttrade_view::words::training as w;
use gpui_kit::{App, Entity};

use crate::page::{Builder, button, column, noted, state_tone};
use crate::studio::train::Training;

/// The most bars the loss chart draws; longer runs are sampled.
const BARS: usize = 120;
/// The loss chart's height.
const CHART_H: f32 = 96.0;

/// What the tab's boxes and buttons post.
pub mod press {
    /// The base model's box.
    pub const MODEL: &str = "train-model";
    /// The dataset file's box.
    pub const DATASET: &str = "train-dataset";
    /// A setting's box, by its place in `Field::ALL`.
    pub const SETTING: &str = "train-setting:";
    /// A method, by its place in `Method::ALL`.
    pub const METHOD: &str = "train-method:";
    /// The decision model switch.
    pub const DECISION: &str = "train-decision";
    /// Start.
    pub const START: &str = "train-start";
    /// Stop.
    pub const STOP: &str = "train-stop";
    /// Refresh.
    pub const REFRESH: &str = "train-refresh";
}

/// The Train tab's form, as typed.
pub struct TrainForm {
    /// The run it starts and shows.
    pub training: Entity<Training>,
    /// The base model.
    pub model: String,
    /// The dataset file's path.
    pub dataset: String,
    /// The settings, in [`Field::ALL`] order.
    pub fields: Vec<String>,
    /// The method chosen.
    pub method: Method,
    /// Whether it trains a decision model.
    pub decision: bool,
}

impl TrainForm {
    /// An empty form on `training`.
    #[must_use]
    pub fn new(training: Entity<Training>) -> Self {
        Self {
            training,
            model: String::new(),
            dataset: String::new(),
            fields: vec![String::new(); Field::ALL.len()],
            method: Method::default(),
            decision: false,
        }
    }

    /// The form as typed.
    #[must_use]
    pub fn form(&self) -> Form {
        let mut form = Form {
            model: self.model.clone(),
            dataset: self.dataset.clone(),
            method: self.method,
            decision: self.decision,
            ..Form::default()
        };
        for (field, text) in Field::ALL.iter().zip(&self.fields) {
            form.set(*field, text.clone());
        }
        form
    }

    /// Keeps what was typed in box `id`; false when the box is not this
    /// form's.
    pub fn typed(&mut self, id: &str, text: String) -> bool {
        match id {
            press::MODEL => self.model = text,
            press::DATASET => self.dataset = text,
            _ => {
                let Some(slot) = setting(id).and_then(|i| self.fields.get_mut(i)) else {
                    return false;
                };
                *slot = text;
            }
        }
        true
    }

    /// Chooses the method; QLoRA is refused for a decision model.
    pub fn set_method(&mut self, method: Method) {
        if method.allowed(self.decision) {
            self.method = method;
        }
    }

    /// Turns the decision switch, moving off QLoRA; the empty boxes show
    /// the decision recipe.
    pub fn set_decision(&mut self, decision: bool) {
        self.decision = decision;
        if !self.method.allowed(decision) {
            self.method = Method::Lora;
        }
    }

    /// The tab on `b`, from what the run reads now.
    pub fn draw(&self, b: &mut Builder, cx: &App) {
        let t = self.training.read(cx);
        tab(b, self, &t.status(), t.losses(), t.hardware(), t.runs());
    }
}

/// The place in [`Field::ALL`] of the setting box `id`.
fn setting(id: &str) -> Option<usize> {
    id.strip_prefix(press::SETTING)
        .and_then(|i| i.parse::<usize>().ok())
        .filter(|&i| i < Field::ALL.len())
}

/// A labelled box holding `value`.
fn labelled(label: &str, hint: &str, value: &str) -> TextBox {
    TextBox {
        label: Some(label.to_owned()),
        hint: hint.to_owned(),
        value: Some(value.to_owned()),
        width: Some(420.0),
        ..TextBox::default()
    }
}

/// The tab: the form, then the run, the GPU and the last runs.
fn tab(
    b: &mut Builder,
    form: &TrainForm,
    status: &TrainStatus,
    losses: &[f64],
    hardware: Option<&Hardware>,
    runs: &[RunInfo],
) {
    let buttons = model::buttons(status);
    let chosen = |on: bool| if on { Look::Primary } else { Look::Outline };
    b.quiet("train-about", w::ABOUT)
        .quiet("train-no-orders", w::NO_ORDERS)
        .heading("train-new-run", w::NEW_RUN, None)
        .field(press::MODEL, labelled(w::MODEL, w::MODEL_HINT, &form.model))
        .field(
            press::DATASET,
            labelled(w::DATASET, w::DATASET_HINT, &form.dataset),
        )
        .quiet("train-method-label", w::METHOD)
        .controls(
            "train-methods",
            Method::ALL
                .iter()
                .enumerate()
                .map(|(i, &m)| {
                    button(
                        &format!("{}{i}", press::METHOD),
                        m.name(),
                        chosen(form.method == m),
                        !buttons.edit || !m.allowed(form.decision),
                    )
                })
                .collect(),
        )
        .quiet("train-method-detail", w::METHOD_DETAIL)
        .controls(
            "train-decision",
            vec![button(
                press::DECISION,
                w::DECISION,
                chosen(form.decision),
                !buttons.edit,
            )],
        )
        .quiet("train-decision-detail", w::DECISION_DETAIL)
        .heading("train-settings", w::SETTINGS, None)
        .quiet("train-settings-detail", w::SETTINGS_DETAIL);
    for (i, (field, text)) in Field::ALL.iter().zip(&form.fields).enumerate() {
        if field.applies(form.method) {
            b.field(
                &format!("{}{i}", press::SETTING),
                TextBox {
                    width: Some(260.0),
                    ..labelled(field.label(), field.placeholder(form.decision), text)
                },
            );
        }
    }
    b.controls(
        "train-actions",
        vec![
            button(press::START, w::START, Look::Primary, !buttons.start),
            button(press::STOP, w::STOP, Look::Outline, !buttons.stop),
            button(press::REFRESH, w::REFRESH, Look::Outline, !buttons.refresh),
        ],
    )
    .quiet("train-key-note", w::KEY_NOTE)
    .rule("train-run-rule");

    let line = model::status_line(status);
    b.heading("train-run", w::RUN, None)
        .text("train-status", line.text, state_tone(line.tone));
    if let Some(progress) = &status.progress {
        b.add(
            "train-progress",
            Part::Bars {
                rows: vec![BarRow {
                    share: model::progress_fraction(progress),
                    value: model::progress_line(progress),
                    tone: Tone::Good,
                    ..BarRow::default()
                }],
            },
        );
    }
    let chart = model::loss_chart(losses);
    if !chart.points.is_empty() {
        b.quiet("train-loss-label", w::LOSS).add(
            "train-loss",
            Part::Plot {
                plot: Box::new(loss_plot(&chart)),
                height: CHART_H,
            },
        );
    }

    let hardware_lines = hardware.map(model::hardware_lines).unwrap_or_default();
    b.heading("train-hardware", w::HARDWARE, None);
    if !hardware_lines.is_empty() {
        b.line_list("train-hardware-lines", &hardware_lines);
    }

    let rows = model::run_rows(runs);
    b.heading("train-runs", w::RUNS, None);
    if rows.is_empty() {
        b.quiet("train-no-runs", w::NO_RUNS);
    } else {
        b.table(
            "train-runs-rows",
            Table {
                columns: vec![column("", 320.0, true), column("", 110.0, false)],
                rows: rows
                    .into_iter()
                    .map(|row| {
                        vec![
                            noted(row.title, Some(row.detail), Tone::Plain),
                            Cell::toned(row.state, state_tone(row.tone)),
                        ]
                    })
                    .collect(),
            },
        );
    }
}

/// The loss chart: one bar per loss, the highest tallest, sampled down to
/// [`BARS`], with the lowest and highest loss on its axis.
fn loss_plot(chart: &LossChart) -> Plot {
    let step = chart.points.len().div_ceil(BARS).max(1);
    // A floor under each bar, so the lowest loss still shows.
    let values: Vec<Option<f64>> = chart
        .points
        .iter()
        .step_by(step)
        .map(|(_, y)| Some(0.03 + 0.97 * f64::from(*y)))
        .collect();
    let ticks = [(0.0, &chart.low), (1.0, &chart.high)]
        .into_iter()
        .filter_map(|(at, words)| words.clone().map(|text| Tick { at, text }))
        .collect();
    Plot {
        slots: values.len(),
        bars: vec![BarSet {
            values,
            ink: Ink::Accent,
            below: Ink::Accent,
            faint_below: false,
        }],
        left: Some(Axis {
            lo: 0.0,
            hi: 1.0,
            ticks,
        }),
        ..Plot::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_form_only_drives_studio() {
        let source = include_str!("train_view.rs");
        let code = source.split("#[cfg(test)]").next().unwrap_or_default();
        for banned in [
            concat!("engine::", "client"),
            concat!("order_", "gate"),
            concat!("la", "ya_"),
        ] {
            assert!(!code.contains(banned), "{banned}");
        }
    }

    #[::core::prelude::v1::test]
    fn the_loss_chart_samples_long_runs_and_words_its_ends() {
        let losses: Vec<f64> = (0..500).map(|i| 2.0 - f64::from(i) / 500.0).collect();
        let plot = loss_plot(&model::loss_chart(&losses));
        assert!(plot.slots <= BARS);
        assert_eq!(plot.bars[0].values.len(), plot.slots);
        assert_eq!(plot.left.as_ref().expect("an axis").ticks.len(), 2);
        assert!(
            plot.bars[0]
                .values
                .iter()
                .all(|v| v.is_some_and(|v| v > 0.0 && v <= 1.0))
        );
    }

    #[::core::prelude::v1::test]
    fn a_setting_box_names_its_place_and_no_other_box_is_one() {
        assert_eq!(setting(&format!("{}1", press::SETTING)), Some(1));
        assert_eq!(
            setting(&format!("{}{}", press::SETTING, Field::ALL.len())),
            None
        );
        assert_eq!(setting(press::MODEL), None);
        assert_eq!(setting("elsewhere"), None);
    }
}
