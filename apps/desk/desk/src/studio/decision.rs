//! The decision model's picker: which model Unsloth Studio's Decision API
//! serves as the decision model.
//!
//! [`DecisionModels`] is one entity the desk keeps beside the Assistant and
//! training. It reads Studio's Decision API settings (`GET
//! /api/settings/systemone`, the models Studio can serve, the user's own
//! fine-tunes included) and, when the user presses Use this model, changes
//! the model in Studio (`PUT`, only what differs, guarded against a change
//! made meanwhile in Studio). Both go with the engine key: Studio refuses
//! an inference-only key on its settings.
//!
//! The core's rules decide: no change in market hours or in the half hour
//! before ([`flinttrade_core::safety::decision_model::plan_switch`]), the
//! model's own device (Laya on the processor), never a non-commercial
//! model chosen for the user, and a changed model always needs the Live
//! qualification again. The desk never changes the model by itself.
//!
//! What it never does: place, change or cancel an order, or decide one.
//! The order path asks the decision model with its own inference-only key,
//! in the engine ([`super::order_link`]); nothing here holds that key.

use std::time::Duration;

use flinttrade_core::safety::decision_model::{self as rules, Candidate, RunsOn, SwitchRefused};
use flinttrade_core::session::Calendar;
use flinttrade_studio::client::{self, AnswerError, Client, Request};
use flinttrade_studio::decision::{
    DecisionModel, DecisionSettings, DecisionSettingsUpdate, Device, ModelKind,
};
use flinttrade_studio::key::Access;
use flinttrade_view::assistant::{Problem, Reach};
use flinttrade_view::decision_model::{OrdersLink, PickerModel, PickerState};
use flinttrade_view::words::decision_model as w;
use gpui_kit::*;

use super::StudioRunner;
use super::chat::Conversation;
use super::train::Training;
use crate::engine::http::{self, Failure, Limits};
use crate::engine::now_ist;
use crate::logbook;

/// Reading and changing the settings. A change unloads the model, which
/// Studio does before it answers.
const QUICK: Limits = Limits {
    connect: Duration::from_millis(1500),
    total: Duration::from_secs(30),
    body: 1 << 20,
};

/// What the picker is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    /// Nothing.
    Idle,
    /// Reading Studio's settings.
    Reading,
    /// Changing the model.
    Switching,
}

/// The decision model's picker.
pub struct DecisionModels {
    runner: Entity<StudioRunner>,
    training: Entity<Training>,
    assistant: Entity<Conversation>,
    settings: Option<DecisionSettings>,
    activity: Activity,
    /// A problem reaching Studio.
    problem: Option<Problem>,
    /// Why the last change was refused, a whole sentence.
    refusal: Option<&'static str>,
    reach: Reach,
    _subs: Vec<Subscription>,
}

impl DecisionModels {
    /// The picker on `runner`'s Studio. It reads the list once the desk is
    /// connected.
    pub fn new(
        runner: Entity<StudioRunner>,
        training: Entity<Training>,
        assistant: Entity<Conversation>,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let subs = vec![
            cx.observe(&runner, |this, runner, cx| {
                let reach = runner.read(cx).reach();
                this.follow(reach, cx);
            }),
            cx.observe(&training, |_, _, cx| cx.notify()),
            cx.observe(&assistant, |_, _, cx| cx.notify()),
        ];
        let reach = runner.read(cx).reach();
        Self {
            runner,
            training,
            assistant,
            settings: None,
            activity: Activity::Idle,
            problem: None,
            refusal: None,
            reach,
            _subs: subs,
        }
    }

    fn follow(&mut self, reach: Reach, cx: &mut Context<'_, Self>) {
        if reach == self.reach {
            return;
        }
        let was = self.reach;
        self.reach = reach;
        match reach {
            Reach::Ready if was != Reach::Ready => {
                self.problem = None;
                self.refresh(cx);
            }
            // The next Studio may be another one.
            Reach::NotConnected => self.settings = None,
            _ => {}
        }
        cx.notify();
    }

    /// The models Studio listed last.
    pub fn models(&self) -> Vec<PickerModel> {
        self.settings
            .as_ref()
            .map(|s| s.models.iter().map(picker_model).collect())
            .unwrap_or_default()
    }

    /// Everything the rows and lines go by, at `now`'s market hours.
    pub fn state(&self, cx: &App) -> PickerState {
        let training = self.training.read(cx).status().phase.is_running();
        let chat_loaded = self.assistant.read(cx).models().iter().any(|m| m.loaded);
        let locked =
            rules::switch_allowed(&Calendar::default(), &rules::SWITCH_LOCK_VENUES, now_ist())
                .is_err();
        let settings = self.settings.as_ref();
        let configured = settings.and_then(|s| s.model.clone());
        PickerState {
            connected: self.reach == Reach::Ready && settings.is_some(),
            enabled: settings.is_some_and(|s| s.enabled),
            window_tokens: settings
                .zip(configured.as_deref())
                .and_then(|(s, name)| s.context_tokens(name)),
            configured,
            loaded: settings.and_then(|s| s.loaded_model.clone()),
            loading: settings.and_then(|s| s.loading_model.clone()),
            gpu_available: settings.is_some_and(|s| s.gpu_available),
            training,
            // A chat model's device is not known: with a GPU, take it as
            // on the GPU, so the warning shows rather than hides.
            chat_on_gpu: chat_loaded && settings.is_some_and(|s| s.gpu_available),
            switch_locked: locked,
            busy: self.activity != Activity::Idle,
            // The engine's word is not the picker's to know.
            orders: OrdersLink::Unknown,
        }
    }

    /// The decision model in use, when the Decision API is on.
    pub fn in_use(&self) -> Option<String> {
        self.settings
            .as_ref()
            .filter(|s| s.enabled)
            .and_then(|s| s.model.clone())
    }

    /// Whether the desk can reach Studio.
    pub fn reachable(&self) -> bool {
        self.reach == Reach::Ready
    }

    /// What the picker is doing.
    pub const fn activity(&self) -> Activity {
        self.activity
    }

    /// The problem or refusal to show, a whole sentence.
    pub fn problem(&self) -> Option<String> {
        self.refusal
            .map(str::to_owned)
            .or_else(|| self.problem.as_ref().map(Problem::sentence))
    }

    /// Asks Studio for its Decision API settings, with the engine key.
    pub fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        if self.reach != Reach::Ready || self.activity != Activity::Idle {
            return;
        }
        let Some(request) = self.build(cx, |client, key| client.decision_settings(key)) else {
            return;
        };
        self.activity = Activity::Reading;
        self.problem = None;
        cx.notify();
        self.exchange(request, cx, |this, answer, cx| {
            this.activity = Activity::Idle;
            match answer {
                Ok(settings) => this.settings = Some(settings),
                Err(error) => this.failed(&error, cx),
            }
        });
    }

    /// Makes `name` the decision model in Studio, when the core's rules
    /// allow it now. Writes only what differs.
    pub fn use_model(&mut self, name: &str, cx: &mut Context<'_, Self>) {
        if self.reach != Reach::Ready || self.activity != Activity::Idle {
            return;
        }
        let Some(settings) = self.settings.clone() else {
            return;
        };
        let Some(entry) = settings.find(name) else {
            return;
        };
        let current = settings.model.as_deref().filter(|_| settings.enabled);
        let target = Candidate {
            name,
            available: entry.available,
        };
        let planned = rules::plan_switch(
            &Calendar::default(),
            now_ist(),
            current,
            target,
            settings.gpu_available,
        );
        let device = match planned {
            Ok(plan) => plan.device,
            // The same model on another device is still a change, under
            // the same market-hours lock.
            Err(SwitchRefused::Unchanged) => {
                if let Err(refused) = rules::switch_allowed(
                    &Calendar::default(),
                    &rules::SWITCH_LOCK_VENUES,
                    now_ist(),
                ) {
                    self.refuse(refused, cx);
                    return;
                }
                rules::device_for(name, settings.gpu_available)
            }
            Err(refused) => {
                self.refuse(refused, cx);
                return;
            }
        };
        let device = match device {
            RunsOn::Cpu => Device::Cpu,
            RunsOn::Gpu => Device::Gpu,
        };
        let Some(update) = DecisionSettingsUpdate::switch(&settings, name, device) else {
            return;
        };
        let Some(request) = self.build(cx, |client, key| {
            client.decision_settings_update(key, &update)
        }) else {
            return;
        };
        logbook::note(&format!("decision model: change to {name} sent to Studio"));
        self.activity = Activity::Switching;
        self.problem = None;
        self.refusal = None;
        cx.notify();
        self.exchange(request, cx, |this, answer, cx| {
            this.activity = Activity::Idle;
            match answer {
                Ok(settings) => this.settings = Some(settings),
                Err(Exchange::Answer(AnswerError::Refused { status: 409, .. })) => {
                    this.refusal = Some(w::SWITCH_CHANGED);
                    this.refresh(cx);
                }
                Err(Exchange::Answer(AnswerError::Forbidden)) => {
                    this.refusal = Some(w::SWITCH_NOT_OWNER);
                }
                Err(error) => this.failed(&error, cx),
            }
        });
    }

    fn refuse(&mut self, refused: SwitchRefused, cx: &mut Context<'_, Self>) {
        self.refusal = match refused {
            SwitchRefused::MarketHours => Some(w::SWITCH_MARKET_HOURS),
            SwitchRefused::Unavailable => Some(w::SWITCH_UNAVAILABLE),
            SwitchRefused::Unchanged => None,
        };
        cx.notify();
    }

    fn build(
        &mut self,
        cx: &mut Context<'_, Self>,
        make: impl FnOnce(
            Client,
            &flinttrade_studio::key::ApiKey,
        ) -> Result<Request, client::BuildRefused>,
    ) -> Option<Request> {
        let runner = self.runner.read(cx);
        let client = Client::new(runner.address());
        match runner.key(Access::Full).map(|key| make(client, key)) {
            Some(Ok(request)) => Some(request),
            Some(Err(refused)) => {
                logbook::note(&format!("decision model: request not built: {refused:?}"));
                self.problem = Some(Problem::Forbidden);
                cx.notify();
                None
            }
            None => {
                self.problem = Some(Problem::NotConnected);
                cx.notify();
                None
            }
        }
    }

    /// Sends one request off the UI thread and reads the settings it
    /// answers with.
    fn exchange(
        &mut self,
        request: Request,
        cx: &mut Context<'_, Self>,
        then: impl FnOnce(&mut Self, Result<DecisionSettings, Exchange>, &mut Context<'_, Self>)
        + 'static,
    ) {
        let address = self.runner.read(cx).address();
        let answer = cx.background_executor().spawn(async move {
            match http::send_studio(&address, request, QUICK) {
                Ok(response) => client::read::<DecisionSettings>(response.status, &response.body)
                    .map_err(Exchange::Answer),
                Err(failure) => Err(Exchange::Failure(failure)),
            }
        });
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                then(this, answer, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn failed(&mut self, error: &Exchange, cx: &mut Context<'_, Self>) {
        let problem = problem_of(error);
        if problem == Problem::KeyRefused {
            self.runner.update(cx, |runner, cx| runner.key_refused(cx));
        }
        self.problem = Some(problem);
    }
}

/// How an exchange failed.
#[derive(Debug)]
enum Exchange {
    /// Studio answered with an error, or an answer that cannot be read.
    Answer(AnswerError),
    /// No answer.
    Failure(Failure),
}

fn problem_of(error: &Exchange) -> Problem {
    match error {
        Exchange::Answer(AnswerError::Unauthorized) => Problem::KeyRefused,
        Exchange::Answer(AnswerError::Forbidden) => Problem::Forbidden,
        Exchange::Answer(
            AnswerError::NotFound(detail)
            | AnswerError::Refused { detail, .. }
            | AnswerError::Failed { detail, .. },
        ) => Problem::StudioSaid(detail.clone()),
        Exchange::Answer(AnswerError::Unreadable(_) | AnswerError::WrongModel { .. }) => {
            Problem::Unreadable
        }
        Exchange::Failure(Failure::NotRunning | Failure::Secure) => Problem::NoAnswer,
        Exchange::Failure(Failure::TimedOut) => Problem::TimedOut,
        Exchange::Failure(Failure::Broken(_)) => Problem::Unreadable,
        Exchange::Failure(Failure::TooLarge) => Problem::TooLarge,
    }
}

fn picker_model(model: &DecisionModel) -> PickerModel {
    PickerModel {
        name: model.name.clone(),
        label: model.label.clone(),
        description: model.description.clone(),
        download_bytes: model.download_bytes,
        available: model.available,
        unavailable_reason: model.unavailable_reason.clone(),
        fine_tune: model.kind == ModelKind::FineTune,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn refusals_become_plain_problems() {
        assert_eq!(
            problem_of(&Exchange::Answer(AnswerError::Unauthorized)),
            Problem::KeyRefused
        );
        assert_eq!(
            problem_of(&Exchange::Failure(Failure::NotRunning)),
            Problem::NoAnswer
        );
        assert_eq!(
            problem_of(&Exchange::Answer(AnswerError::Refused {
                status: 400,
                detail: "Unknown decision model".to_owned()
            })),
            Problem::StudioSaid("Unknown decision model".to_owned())
        );
    }

    #[::core::prelude::v1::test]
    fn a_fine_tune_is_marked_as_the_users_own() {
        let model = DecisionModel {
            name: "laya-ft:journal-notes-dec".to_owned(),
            description: None,
            download_bytes: Some(846_000_000),
            kind: ModelKind::FineTune,
            label: None,
            available: true,
            unavailable_reason: None,
            llama_cpp_only: false,
        };
        let picked = picker_model(&model);
        assert!(picked.fine_tune);
        assert_eq!(picked.name, model.name);
    }

    #[::core::prelude::v1::test]
    fn the_picker_reaches_no_engine_route_and_never_decides_an_order() {
        let source = include_str!("decision.rs");
        let code = source.split("#[cfg(test)]").next().unwrap_or_default();
        for banned in [
            concat!("engine::", "client"),
            concat!("order_", "gate"),
            concat!("Engine", "Link"),
            concat!(".dec", "ide("),
            concat!("create_", "key"),
            concat!("std::fs", "::write"),
        ] {
            assert!(!code.contains(banned), "{banned}");
        }
        // Only the settings read and the settings change are built.
        assert_eq!(code.matches("|client, key|").count(), 2);
    }
}
