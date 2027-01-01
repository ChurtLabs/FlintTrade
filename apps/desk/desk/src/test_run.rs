//! A test the engine runs in the background: started, asked how far it is
//! until it ends, and stopped. The test pages of the Strategies window share
//! it ([`crate::strategy_tester`], [`crate::option_tester`]).

use std::time::Duration;

use flinttrade_screens::tracking::{
    Tone,
    page::{BarRow, Look, Part},
};
use flinttrade_view::engine::{StrategyTest, TestRefusal, TestState};
use flinttrade_view::words::strategy_test as w;
use gpui_kit::*;
use serde::de::DeserializeOwned;

use crate::{
    engine::{
        Reader,
        client::{LinkError, Tested},
    },
    page::{Builder, button},
};

/// How often a running test is asked how far it is.
pub const BEAT: Duration = Duration::from_millis(500);
/// The answers in a row that may be lost before the page gives up.
const MOST_LOST: u32 = 5;

/// Where a test is; `R` is what it finds.
#[derive(Debug)]
pub enum Stage<R> {
    /// The form is filled in.
    Asking,
    Starting,
    Going(StrategyTest<R>),
    Done(Box<R>),
    /// No result, and why.
    Ended(Vec<String>),
}

/// A page that runs such a test.
pub trait Tests: Sized + 'static {
    /// What its tests find.
    type Found: DeserializeOwned + Send + 'static;

    /// Where its test is.
    fn stage(&mut self) -> &mut Stage<Self::Found>;
    /// Why one was refused or failed, a line each.
    fn why(refusal: &TestRefusal) -> Vec<String>;
    /// The link could not answer.
    fn failed(&self, generation: u64, error: &LinkError, cx: &mut Context<'_, Self>);
}

/// Starts a test with `start` and follows it to its end.
pub fn run<P: Tests>(
    reader: Reader,
    start: impl FnOnce(&Reader) -> Result<Tested<StrategyTest<P::Found>>, LinkError> + Send + 'static,
    cx: &Context<'_, P>,
) -> Task<()> {
    let generation = reader.generation;
    cx.spawn(async move |this, cx| {
        let mut answer = {
            let reader = reader.clone();
            cx.background_executor()
                .spawn(async move { start(&reader) })
                .await
        };
        let mut lost = 0;
        loop {
            // One lost answer is not the end of a test that goes on.
            let may_ask_again =
                matches!(answer, Err(LinkError::Unreadable(_))) && lost > 0 && lost < MOST_LOST;
            let going = this.update(cx, |this, cx| {
                if !may_ask_again {
                    if let Err(error) = &answer {
                        this.failed(generation, error, cx);
                    }
                    *this.stage() = stage_of(answer, P::why);
                    cx.notify();
                }
                match this.stage() {
                    Stage::Going(test) => Some(test.id),
                    _ => None,
                }
            });
            let Ok(Some(test)) = going else { return };
            cx.background_executor().timer(BEAT).await;
            let reader = reader.clone();
            answer = cx
                .background_executor()
                .spawn(async move { reader.client.strategy_test(&reader.session, test) })
                .await;
            lost = if answer.is_err() { lost + 1 } else { 0 };
        }
    })
}

/// Asks the engine to stop the test that runs, if one does. The page hears
/// of it as it hears of any end.
pub fn stop<R>(stage: &Stage<R>, reader: Option<Reader>, cx: &App) {
    let (Stage::Going(test), Some(reader)) = (stage, reader) else {
        return;
    };
    let test = test.id;
    cx.background_executor()
        .spawn(async move { reader.client.stop_strategy_test(&reader.session, test) })
        .detach();
}

/// Where a test is, by the engine's answer.
pub fn stage_of<R>(
    answer: Result<Tested<StrategyTest<R>>, LinkError>,
    why: impl Fn(&TestRefusal) -> Vec<String>,
) -> Stage<R> {
    let test = match answer {
        Ok(Tested::Told(test)) => test,
        Ok(Tested::Refused(refusal)) => return Stage::Ended(why(&refusal)),
        Ok(Tested::NotThere) => return Stage::Ended(vec![w::NOT_THERE.to_owned()]),
        Err(_) => return Stage::Ended(vec![w::LOST.to_owned()]),
    };
    match (test.state, test.result) {
        (TestState::Prices | TestState::Running, result) => {
            Stage::Going(StrategyTest { result, ..test })
        }
        (TestState::Done, Some(result)) => Stage::Done(result),
        (TestState::Done, None) => Stage::Ended(vec![w::LOST.to_owned()]),
        (TestState::Stopped, _) => Stage::Ended(vec![w::STOPPED.to_owned()]),
        (TestState::Failed, _) => Stage::Ended(why(&TestRefusal {
            error: test.error.unwrap_or_default(),
            message: test.message,
            ..TestRefusal::default()
        })),
    }
}

/// How long a bar is: `done` of `of`.
#[expect(clippy::cast_precision_loss, reason = "a bar's length")]
pub fn share(done: u64, of: u64) -> f32 {
    done as f32 / of.max(1) as f32
}

/// How far a running test is, what it does in `running`, and the button
/// that stops it.
pub fn going<R>(b: &mut Builder, test: &StrategyTest<R>, running: &str, stop: &str) {
    let prices = test.state == TestState::Prices;
    let far = test.done.zip(test.of);
    b.add(
        "far",
        Part::Bars {
            rows: vec![BarRow {
                label: if prices { w::PRICES } else { running }.to_owned(),
                share: far.map_or(0.0, |(done, of)| share(done, of)),
                value: far
                    .map(|(done, of)| format!("{}%", done * 100 / of.max(1)))
                    .unwrap_or_default(),
                ..BarRow::default()
            }],
        },
    )
    .controls("stop", vec![button(stop, w::STOP, Look::Outline, false)]);
}

/// Why there is no result, and the way back to what was asked.
pub fn ended(b: &mut Builder, why: &[String], change: &str) {
    b.heading("ended", w::NO_RESULT, None);
    for (i, words) in why.iter().enumerate() {
        b.small(&format!("ended-{i}"), words, Tone::Warn);
    }
    b.controls(
        "again",
        vec![button(change, w::CHANGE, Look::Outline, false)],
    );
}
