//! The Train tab's form and drawings: the boxes for the base model, the
//! dataset file and the settings, the loss chart and the progress bar.
//!
//! The Studio window owns one [`TrainForm`] and lays the tab out; the
//! [`Training`] entity does the work. The form is kept in the window, so
//! closing it forgets what was typed but not the run, which Studio keeps
//! and the tab reads again. Every word comes from
//! [`flinttrade_view::words::training`].

use flinttrade_view::training::{Field, Form, LossChart, Method};
use flinttrade_view::words::training as w;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};

use crate::studio::train::Training;

/// The most bars the loss chart draws; longer runs are sampled.
const BARS: usize = 120;

/// The Train tab's form.
pub struct TrainForm {
    /// The run it starts and shows.
    pub training: Entity<Training>,
    /// The base model.
    pub model: Entity<InputState>,
    /// The dataset file's path.
    pub dataset: Entity<InputState>,
    /// The settings, in [`Field::ALL`] order.
    pub fields: Vec<Entity<InputState>>,
    /// The method chosen.
    pub method: Method,
    /// Whether it trains a decision model.
    pub decision: bool,
}

impl TrainForm {
    /// An empty form on `training`, for the view `V` that owns it: typing
    /// redraws the buttons.
    pub fn new<V: 'static>(
        training: Entity<Training>,
        window: &mut Window,
        cx: &mut Context<'_, V>,
    ) -> (Self, Vec<Subscription>) {
        let make = |hint: &'static str, window: &mut Window, cx: &mut Context<'_, V>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(hint))
        };
        let model = make(w::MODEL_HINT, window, cx);
        let dataset = make(w::DATASET_HINT, window, cx);
        let fields: Vec<Entity<InputState>> = Field::ALL
            .iter()
            .map(|field| make(field.placeholder(false), window, cx))
            .collect();
        let mut subs = vec![cx.observe(&training, |_: &mut V, _, cx| cx.notify())];
        for input in std::iter::once(&model)
            .chain(std::iter::once(&dataset))
            .chain(fields.iter())
        {
            subs.push(cx.subscribe(input, |_: &mut V, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }));
        }
        (
            Self {
                training,
                model,
                dataset,
                fields,
                method: Method::default(),
                decision: false,
            },
            subs,
        )
    }

    /// The form as typed.
    pub fn form(&self, cx: &App) -> Form {
        let mut form = Form {
            model: self.model.read(cx).value().to_string(),
            dataset: self.dataset.read(cx).value().to_string(),
            method: self.method,
            decision: self.decision,
            ..Form::default()
        };
        for (field, input) in Field::ALL.iter().zip(&self.fields) {
            form.set(*field, input.read(cx).value().to_string());
        }
        form
    }

    /// Chooses the method; QLoRA is refused for a decision model.
    pub fn set_method(&mut self, method: Method) {
        if method.allowed(self.decision) {
            self.method = method;
        }
    }

    /// Turns the decision toggle, moving off QLoRA and showing the recipe
    /// in the empty boxes.
    pub fn set_decision(&mut self, decision: bool, window: &mut Window, cx: &mut App) {
        self.decision = decision;
        if !self.method.allowed(decision) {
            self.method = Method::Lora;
        }
        for (field, input) in Field::ALL.iter().zip(&self.fields) {
            let hint = field.placeholder(decision);
            input.update(cx, |state, cx| state.set_placeholder(hint, window, cx));
        }
    }
}

/// One labelled box.
pub fn labelled(label: &'static str, input: &Entity<InputState>, cx: &App) -> Div {
    v_flex()
        .gap_0p5()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(Input::new(input).small())
}

/// The settings boxes, two to a row, without the LoRA ones for a full
/// fine-tune.
pub fn settings(form: &TrainForm, cx: &App) -> impl IntoElement {
    let shown: Vec<(Field, &Entity<InputState>)> = Field::ALL
        .iter()
        .copied()
        .zip(&form.fields)
        .filter(|(field, _)| field.applies(form.method))
        .collect();
    v_flex().gap_2().children(shown.chunks(2).map(|pair| {
        h_flex().gap_3().children(
            pair.iter()
                .map(|(field, input)| labelled(field.label(), input, cx).flex_1()),
        )
    }))
}

/// The loss chart: one bar per loss, the highest tallest, sampled down to
/// [`BARS`].
pub fn loss_chart(chart: &LossChart, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let step = chart.points.len().div_ceil(BARS).max(1);
    let bars: Vec<f32> = chart.points.iter().step_by(step).map(|(_, y)| *y).collect();
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .justify_between()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(w::LOSS)
                .when_some(chart.high.clone(), |this, high| {
                    this.child(format!(
                        "{} – {}",
                        chart.low.clone().unwrap_or_default(),
                        high
                    ))
                }),
        )
        .child(
            h_flex()
                .h(px(64.))
                .items_end()
                .gap(px(1.))
                .border_b_1()
                .border_color(theme.border)
                .children(bars.into_iter().map(|y| {
                    div()
                        .flex_1()
                        .h(px(2. + y * 60.))
                        .bg(theme.primary)
                        .rounded_t(px(1.))
                })),
        )
}

/// A thin bar filled to `fraction`.
pub fn progress_bar(fraction: f32, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div()
        .h(px(6.))
        .w_full()
        .rounded_full()
        .bg(theme.border)
        .child(
            div()
                .h_full()
                .w(relative(fraction.clamp(0., 1.)))
                .rounded_full()
                .bg(theme.primary),
        )
}

#[cfg(test)]
mod tests {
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
}
