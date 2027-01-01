//! Asking the AI that helps, from any window: the whole question and who it
//! goes to are shown first, and only a press on Send sends it.
//!
//! A window gives the question ([`HelperAsk::look`]), shows [`HelperAsk::blocks`]
//! and reads the answer itself ([`HelperAsk::told`]).

use std::collections::BTreeSet;

use flinttrade_desk_core::{
    helper::{self, NoteAct, Standing},
    upkeep::sentence,
};
use flinttrade_screens::tracking::{
    Tone,
    page::{Look, Part},
};
use flinttrade_view::{
    ai_models::{provider_name, reason},
    helper::{AiNote, AiTo, HelpQuestion},
    words::helper as w,
};
use gpui_kit::*;

use crate::{
    app::Desk,
    engine::client::Local,
    page::{Builder, button},
    settings_panel::Section,
};

/// What its buttons post.
mod press {
    /// Before each of them.
    pub const MINE: &str = "helper:";
    pub const SEND: &str = "helper:send";
    pub const BACK: &str = "helper:back";
    pub const STOP: &str = "helper:stop";
    pub const MODELS: &str = "helper:models";
}

/// An answer, as it came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Told {
    pub text: String,
    /// The model that wrote it.
    pub model: String,
}

/// How far the question is.
#[derive(Debug, Default)]
enum Step {
    #[default]
    Nothing,
    /// Reading who would answer.
    Looking,
    /// This is what would be sent.
    Ready(Box<(HelpQuestion, Standing)>),
    /// It was sent.
    Answering,
    Told(Told),
}

/// One question at a time to the AI that helps.
pub struct HelperAsk {
    desk: Entity<Desk>,
    step: Step,
    fault: Option<String>,
    /// What was kept from the answer shown.
    kept: BTreeSet<String>,
    work: Option<Task<()>>,
    keeping: Option<Task<()>>,
}

impl HelperAsk {
    pub fn new(desk: Entity<Desk>) -> Self {
        Self {
            desk,
            step: Step::Nothing,
            fault: None,
            kept: BTreeSet::new(),
            work: None,
            keeping: None,
        }
    }

    /// Forgets the question and the answer. One that was sent is no longer
    /// waited for.
    pub fn clear(&mut self, cx: &mut Context<'_, Self>) {
        self.step = Step::Nothing;
        self.fault = None;
        self.kept.clear();
        self.work = None;
        cx.notify();
    }

    /// Whether a question is being put together, shown or answered.
    pub const fn open(&self) -> bool {
        matches!(self.step, Step::Looking | Step::Ready(_) | Step::Answering)
    }

    /// The answer, once there is one.
    pub const fn told(&self) -> Option<&Told> {
        match &self.step {
            Step::Told(told) => Some(told),
            _ => None,
        }
    }

    /// Whether `text` was kept from this answer.
    pub fn is_kept(&self, text: &str) -> bool {
        self.kept.contains(text)
    }

    /// Reads who would answer and what it remembers, then shows the question
    /// `made` with that. Sends nothing.
    pub fn look(
        &mut self,
        made: impl FnOnce(&[AiNote]) -> Option<HelpQuestion> + 'static,
        cx: &mut Context<'_, Self>,
    ) {
        let link = self.desk.read(cx).engine.clone();
        let Some(reader) = link.read(cx).reader() else {
            link.update(cx, |link, cx| link.refresh(cx));
            return;
        };
        self.clear(cx);
        self.step = Step::Looking;
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { helper::standing(&reader.client, &reader.session) });
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.step = Step::Nothing;
                match result {
                    Ok(Local::Told(standing)) => {
                        if let Some(question) = made(&standing.memory.notes) {
                            this.step = Step::Ready(Box::new((question, standing)));
                        }
                    }
                    Ok(Local::Refused { why, .. }) => this.fault = Some(sentence(&why)),
                    Ok(Local::NotThere) => this.fault = Some(w::NOT_THERE.to_owned()),
                    Err(error) => {
                        this.fault = Some(w::NO_ANSWER.to_owned());
                        link.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn send(&mut self, cx: &mut Context<'_, Self>) {
        let link = self.desk.read(cx).engine.clone();
        let Some(reader) = link.read(cx).reader() else {
            link.update(cx, |link, cx| link.refresh(cx));
            return;
        };
        let Step::Ready(shown) = std::mem::replace(&mut self.step, Step::Answering) else {
            return;
        };
        self.fault = None;
        let to = AiTo::helper(shown.1.seat.as_ref());
        let asked = shown.0.clone();
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { helper::send(&reader.client, &reader.session, &asked, &to) });
        self.work = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let why = match result {
                    Ok(Local::Told(answer)) => {
                        this.step = Step::Told(Told {
                            text: answer.text,
                            model: answer.model,
                        });
                        cx.notify();
                        return;
                    }
                    Ok(Local::Refused { why, .. }) => sentence(&why),
                    Ok(Local::NotThere) => w::NOT_THERE.to_owned(),
                    Err(error) => {
                        link.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                        w::NO_ANSWER.to_owned()
                    }
                };
                this.fault = Some(why);
                this.step = Step::Ready(shown);
                cx.notify();
            });
        }));
    }

    /// Lets the AIs remember `text` of the answer shown.
    pub fn keep(&mut self, text: String, cx: &mut Context<'_, Self>) {
        let link = self.desk.read(cx).engine.clone();
        let Some(reader) = link.read(cx).reader() else {
            return;
        };
        if self.keeping.is_some() || self.is_kept(&text) {
            return;
        }
        self.fault = None;
        let act = NoteAct::Add {
            text: text.clone(),
            from_ai: true,
        };
        let job = cx
            .background_executor()
            .spawn(async move { helper::memory(&reader.client, &reader.session, &act) });
        self.keeping = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.keeping = None;
                match result {
                    Ok(Local::Told(_)) => {
                        this.kept.insert(text);
                    }
                    Ok(Local::Refused { why, .. }) => this.fault = Some(sentence(&why)),
                    _ => this.fault = Some(w::NO_ANSWER.to_owned()),
                }
                cx.notify();
            });
        }));
    }

    /// Takes a press; `false` when it is not one of its own.
    pub fn press(&mut self, id: &str, cx: &mut Context<'_, Self>) -> bool {
        match id {
            press::SEND => self.send(cx),
            press::BACK | press::STOP => self.clear(cx),
            press::MODELS => {
                self.clear(cx);
                let desk = self.desk.clone();
                // After this press: the desk may look at this window.
                cx.defer(move |cx| {
                    desk.update(cx, |d, cx| d.open_settings_at(Section::Models, cx));
                });
            }
            id => return id.starts_with(press::MINE),
        }
        cx.notify();
        true
    }

    /// The question as it would be sent, where to, and its buttons; what went
    /// wrong, if anything did.
    pub fn blocks(&self, b: &mut Builder) {
        if let Some(fault) = &self.fault {
            b.warning("helper-fault", fault.clone());
        }
        match &self.step {
            Step::Nothing | Step::Told(_) => {}
            Step::Looking => {
                b.quiet("helper-looking", w::SEARCHING);
            }
            Step::Answering => {
                b.quiet("helper-answering", w::ANSWERING).controls(
                    "helper-wait",
                    vec![button(press::STOP, w::STOP_WAITING, Look::Ghost, false)],
                );
            }
            Step::Ready(shown) => ready(b, &shown.0, &shown.1),
        }
    }
}

fn ready(b: &mut Builder, question: &HelpQuestion, standing: &Standing) {
    b.heading("helper-sent", w::SENT, None);
    let able = standing
        .seat
        .as_ref()
        .is_none_or(|seat| seat.state == "ready");
    match &standing.seat {
        None => b.text("helper-to", w::TO_STUDIO, Tone::Plain),
        Some(seat) if !able => b.warning("helper-to", reason(&seat.state)),
        Some(seat) => {
            let provider = provider_name(&seat.provider);
            if standing.own {
                b.text("helper-to", w::to_own(&seat.model), Tone::Plain)
            } else {
                b.warning("helper-to", w::to_company(&seat.model, provider))
            }
        }
    };
    b.controls(
        "helper-go",
        vec![
            button(press::SEND, w::SEND, Look::Primary, !able),
            button(press::BACK, w::DONT_SEND, Look::Outline, false),
            button(press::MODELS, w::CHOOSE_AI, Look::Ghost, false),
        ],
    )
    .quiet("helper-detail", w::SENT_DETAIL)
    .add(
        "helper-text",
        Part::Text {
            text: question.shown(),
            tone: Tone::Muted,
            small: true,
            mono: false,
        },
    );
}

#[cfg(test)]
mod tests {
    use flinttrade_screens::tracking::page::Control;
    use flinttrade_view::ai_models::AiSeat;

    use super::*;

    fn drawn(seat: Option<(&str, &str)>, own: bool) -> (String, bool) {
        let question = HelpQuestion {
            rules: "Coach.".to_owned(),
            question: "Win rate: 50%".to_owned(),
            schema: serde_json::Value::Null,
        };
        let standing = Standing {
            seat: seat.map(|(provider, state)| AiSeat {
                provider: provider.to_owned(),
                model: "model-1".to_owned(),
                state: state.to_owned(),
                ..AiSeat::default()
            }),
            own,
            ..Standing::default()
        };
        let mut b = Builder::window();
        ready(&mut b, &question, &standing);
        let page = b.finish();
        let text = serde_json::to_string(&page).expect("page");
        let sends = page.blocks.iter().any(|block| {
            match &block.part {
            Part::Controls { controls } => controls.iter().any(|one| {
                matches!(one, Control::Button { id, disabled: false, .. } if id == press::SEND)
            }),
            _ => false,
        }
        });
        (text, sends)
    }

    #[::core::prelude::v1::test]
    fn the_whole_question_and_who_gets_it_are_shown_before_send() {
        let (text, sends) = drawn(None, true);
        assert!(sends && text.contains("Coach.") && text.contains("Win rate: 50%"));
        assert!(text.contains(w::TO_STUDIO));
        let (text, sends) = drawn(Some(("open_ai", "ready")), false);
        assert!(sends && text.contains("over the internet to OpenAI"));
        let (text, sends) = drawn(Some(("own_server", "ready")), true);
        assert!(sends && text.contains("your own computer"));
        let (text, sends) = drawn(Some(("open_ai", "no_key")), false);
        assert!(!sends && !text.contains("over the internet"));
    }
}
